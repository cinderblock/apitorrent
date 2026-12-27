//! Listening sockets that stay open while the server restarts, so that who connects in between
//! waits a moment and isn't refused.
//!
//! systemd keeps them (its file descriptor store): each is handed over as soon as it is open,
//! and the next process gets them all when it starts. That takes `FileDescriptorStoreMax=` and
//! `NotifyAccess=main` in the unit. systemd lets go of them when the service is stopped and not
//! started again. Without systemd, or without those settings, nothing here does anything.
//!
//! **An address nobody listens on any more must not stay open**: who connects to it would wait
//! for good. So systemd is told to let go of what is closed ([`let_go`]), and what the last
//! process had open and this one doesn't want goes too ([`let_go_of_the_rest`]).

use std::net::{SocketAddr, TcpListener};
use std::sync::{Mutex, PoisonError};

/// Those of the last process that nobody has asked for yet.
static INHERITED: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());

fn inherited() -> std::sync::MutexGuard<'static, Vec<TcpListener>> {
    INHERITED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Take over what the last process had open. Once, when the program starts: it reads the
/// environment and removes what it read, so that no program started from here takes it for its own.
pub fn take_over() {
    #[cfg(target_os = "linux")]
    {
        let mut from = listenfd::ListenFd::from_env();
        for i in 0..from.len() {
            match from.take_tcp_listener(i) {
                Ok(Some(l)) => {
                    // Not for the programs started from here either.
                    let flags = rustix::io::FdFlags::CLOEXEC;
                    if let Err(e) = rustix::io::fcntl_setfd(&l, flags) {
                        tracing::warn!(error = %e, "couldn't keep a listening socket to this process");
                    }
                    inherited().push(l);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "systemd passed on something else than a listening socket");
                }
            }
        }
    }
}

/// The last process's socket for `addr`, if it had one.
pub(crate) fn take(addr: SocketAddr, only_v6: bool) -> Option<TcpListener> {
    let mut all = inherited();
    let fits = |l: &TcpListener| {
        l.local_addr().is_ok_and(|a| a == addr)
            // An IPv6 wildcard may take IPv4 too, or leave it to a socket of its own.
            && (!(addr.is_ipv6() && addr.ip().is_unspecified())
                || socket2::SockRef::from(l).only_v6().is_ok_and(|v| v == only_v6))
    };
    let at = all.iter().position(fits)?;
    let l = all.swap_remove(at);
    drop(all);
    l.set_nonblocking(true).ok()?;
    Some(l)
}

/// Close what the last process had open where it is in the way of `addr`. Whether anything was.
pub(crate) fn make_way(addr: SocketAddr) -> bool {
    let mut all = inherited();
    let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|l| {
        l.local_addr().is_ok_and(|a| {
            let either = a.ip().is_unspecified() || addr.ip().is_unspecified();
            a.port() == addr.port() && (either || a.ip() == addr.ip())
        })
    });
    *all = stay;
    drop(all);
    close(gone)
}

/// Close what nobody asked for. For when everything that listens has had the time to open.
pub fn let_go_of_the_rest() {
    let rest = std::mem::take(&mut *inherited());
    close(rest);
}

fn close(gone: Vec<TcpListener>) -> bool {
    for l in &gone {
        if let Ok(a) = l.local_addr() {
            tracing::info!(addr = %a, "no longer listening where the last process did");
            let_go(a);
        }
    }
    let any = !gone.is_empty();
    drop(gone);
    any
}

/// Have systemd keep the socket for the next process. One it has already isn't kept twice.
pub(crate) fn keep(l: &tokio::net::TcpListener, on: SocketAddr) {
    #[cfg(target_os = "linux")]
    if let Some(to) = systemd() {
        let message = format!("FDSTORE=1\nFDNAME={}", name(on));
        if let Err(e) = tell(&to, &message, Some(l)) {
            tracing::warn!(addr = %on, error = %e, "couldn't have systemd keep the listening socket open during a restart");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (l, on);
}

/// Have systemd close its copy.
pub(crate) fn let_go(on: SocketAddr) {
    #[cfg(target_os = "linux")]
    if let Some(to) = systemd() {
        let message = format!("FDSTOREREMOVE=1\nFDNAME={}", name(on));
        if let Err(e) = tell(&to, &message, None) {
            tracing::warn!(addr = %on, error = %e, "couldn't have systemd let go of a listening socket");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = on;
}

/// What the socket is called at systemd, where a name can't have a colon.
#[cfg(target_os = "linux")]
fn name(on: SocketAddr) -> String {
    on.to_string().replace(':', "_")
}

#[cfg(target_os = "linux")]
fn systemd() -> Option<std::ffi::OsString> {
    std::env::var_os("NOTIFY_SOCKET").filter(|s| !s.is_empty())
}

#[cfg(target_os = "linux")]
fn tell(
    to: &std::ffi::OsStr,
    message: &str,
    socket: Option<&tokio::net::TcpListener>,
) -> std::io::Result<()> {
    use std::io::IoSlice;
    use std::mem::MaybeUninit;
    use std::os::fd::AsFd as _;
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::net::{SocketAddr, UnixDatagram};

    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

    let to = match to.as_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name)?,
        _ => SocketAddr::from_pathname(to)?,
    };
    let from = UnixDatagram::unbound()?;
    from.connect_addr(&to)?;
    let fds: Vec<_> = socket.iter().map(|s| s.as_fd()).collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut with = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() {
        with.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let message = [IoSlice::new(message.as_bytes())];
    sendmsg(&from, &message, &mut with, SendFlags::NOSIGNAL)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_last_process_had_open_is_taken_or_makes_way() {
        let open = |a: &str| TcpListener::bind(a).unwrap();
        let (one, other, third) = (
            open("127.0.0.1:0"),
            open("127.0.0.1:0"),
            open("127.0.0.1:0"),
        );
        let at = |l: &TcpListener| l.local_addr().unwrap();
        let (a, b, c) = (at(&one), at(&other), at(&third));
        inherited().extend([one, other, third]);

        assert!(TcpListener::bind(a).is_err());
        assert_eq!(at(&take(a, false).unwrap()), a);
        assert!(take(a, false).is_none(), "only once");

        // Another address on its port, which can't be had beside it.
        let everywhere = SocketAddr::from(([0, 0, 0, 0], b.port()));
        assert!(take(everywhere, false).is_none());
        assert!(make_way(everywhere));
        assert!(!make_way(everywhere));
        TcpListener::bind(b).unwrap();

        let_go_of_the_rest();
        TcpListener::bind(c).unwrap();
    }
}
