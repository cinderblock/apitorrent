//! How TVs find the media server: they ask a multicast group on their network, which is also
//! told when the server comes and goes.
//!
//! Everything goes out on the chosen interface's own address and doesn't cross a router. Only
//! devices on the interface's network are answered, whatever else reaches the socket.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::net::UdpSocket;
use tokio::sync::{Semaphore, oneshot};

use apitorrent_dlna::ssdp::{GROUP, MAX_AGE, MAX_DATAGRAM, PORT, Search, Server};

use super::Place;

/// The group is told twice, this far apart: datagrams get lost.
const AGAIN_AFTER: Duration = Duration::from_millis(200);
/// How many answers may wait their time. More searches than that aren't answered.
const MOST_WAITING: usize = 32;

pub(super) struct Sockets {
    /// Hears the group.
    listens: UdpSocket,
    /// Has a port of its own; everything goes out here.
    sends: Arc<UdpSocket>,
}

impl Sockets {
    pub(super) fn open(own: Ipv4Addr) -> std::io::Result<Self> {
        use socket2::{Domain, Protocol, Socket, Type};
        let udp = || Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP));
        let listens = udp()?;
        // Other programs on this machine listen there too.
        listens.set_reuse_address(true)?;
        #[cfg(all(unix, not(target_os = "linux")))]
        listens.set_reuse_port(true)?;
        // Windows takes no group's address here, and hears a group only on the interface it
        // joined. Elsewhere the group's address keeps out what is sent to this machine alone.
        let on = if cfg!(windows) { own } else { GROUP };
        listens.bind(&SocketAddr::from((on, PORT)).into())?;
        // Or it would also hear what other programs joined the group for, on other interfaces.
        #[cfg(target_os = "linux")]
        listens.set_multicast_all_v4(false)?;
        listens.join_multicast_v4(&GROUP, &own)?;

        let sends = udp()?;
        sends.bind(&SocketAddr::from((own, 0)).into())?;
        sends.set_multicast_if_v4(&own)?;
        sends.set_multicast_ttl_v4(1)?;
        // A player on this machine finds it too.
        sends.set_multicast_loop_v4(true)?;
        for s in [&listens, &sends] {
            s.set_nonblocking(true)?;
        }
        Ok(Self {
            listens: UdpSocket::from_std(listens.into())?,
            sends: Arc::new(UdpSocket::from_std(sends.into())?),
        })
    }

    async fn tell(&self, notices: &[String]) {
        for again in [false, true] {
            if again {
                tokio::time::sleep(AGAIN_AFTER).await;
            }
            for n in notices {
                if let Err(e) = self.sends.send_to(n.as_bytes(), (GROUP, PORT)).await {
                    tracing::debug!(error = %e, "couldn't announce the media server for TVs");
                }
            }
        }
    }
}

/// Announce the server and answer searches, until told to leave.
pub(super) async fn run(
    sockets: Sockets,
    server: Server,
    place: Place,
    mut leave: oneshot::Receiver<()>,
) {
    let waiting = Arc::new(Semaphore::new(MOST_WAITING));
    let mut announce = tokio::time::interval(MAX_AGE / 2);
    // One byte more than a search has, to tell a longer datagram.
    let mut buf = vec![0; MAX_DATAGRAM + 1];
    loop {
        tokio::select! {
            _ = &mut leave => break,
            _ = announce.tick() => sockets.tell(&server.alive()).await,
            received = sockets.listens.recv_from(&mut buf) => {
                let (n, from) = match received {
                    Ok(r) => r,
                    Err(e) => {
                        // Windows reports here that an answer reached nobody.
                        tracing::debug!(error = %e, "couldn't hear a search for media servers");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let SocketAddr::V4(to) = from else { continue };
                if !place.has(*to.ip()) {
                    continue;
                }
                let Some(search) = Search::parse(&buf[..n]) else { continue };
                let answers = server.answers(&search, SystemTime::now());
                if answers.is_empty() {
                    continue;
                }
                let Ok(permit) = waiting.clone().try_acquire_owned() else { continue };
                let sends = sockets.sends.clone();
                // Not all servers at once: that is what the search asks for.
                let most = u64::from(search.within) * 500;
                tokio::spawn(async move {
                    let _permit = permit;
                    let wait = Duration::from_millis(rand(most));
                    tokio::time::sleep(wait).await;
                    for a in answers {
                        let _ = sends.send_to(a.as_bytes(), to).await;
                    }
                });
            }
        }
    }
    sockets.tell(&server.goodbye()).await;
}

/// A number below `most`; 0 when that is.
fn rand(most: u64) -> u64 {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    u64::from_le_bytes(bytes).checked_rem(most).unwrap_or(0)
}
