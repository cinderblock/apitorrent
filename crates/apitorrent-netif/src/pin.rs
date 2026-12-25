//! Pinning a socket to an interface, so the system can't route it any other way.

use std::io;

use socket2::Socket;

use crate::Link;

/// Pin `socket` to the link's interface. `v6`: an IPv6 socket.
#[cfg(target_os = "linux")]
pub(crate) fn pin(socket: &Socket, _v6: bool, link: &Link) -> io::Result<()> {
    // `SO_BINDTODEVICE`: routing looks only at this device, and a listener takes only
    // what arrives on it. The socket holds the device's index, so a device that comes
    // back under the same name isn't the same one to it.
    socket
        .bind_device(Some(link.device.as_bytes()))
        .map_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied {
                io::Error::new(
                    e.kind(),
                    format!(
                        "the system doesn't let apitorrent bind to {}: that takes Linux 5.7 or \
                         newer, or the CAP_NET_RAW capability",
                        link.interface
                    ),
                )
            } else {
                e
            }
        })
}

/// Pin `socket` to the link's interface. `v6`: an IPv6 socket.
#[cfg(target_os = "macos")]
pub(crate) fn pin(socket: &Socket, v6: bool, link: &Link) -> io::Result<()> {
    let index = std::num::NonZeroU32::new(link.index);
    if index.is_none() {
        // `None` would remove the pin instead of failing.
        return Err(io::Error::other(apitorrent_text::text!(
            "the interface has no index"
        )));
    }
    if v6 {
        socket.bind_device_by_index_v6(index)?;
    } else {
        socket.bind_device_by_index_v4(index)?;
    }
    multicast(socket, v6, link)
}

/// Send multicast through the interface too. Only datagram sockets can be told.
#[cfg(any(target_os = "macos", windows))]
fn multicast(socket: &Socket, v6: bool, link: &Link) -> io::Result<()> {
    if socket.r#type()? != socket2::Type::DGRAM {
        Ok(())
    } else if v6 {
        socket.set_multicast_if_v6(link.index)
    } else if let Some(a) = link.v4 {
        socket.set_multicast_if_v4(&a)
    } else {
        Ok(())
    }
}

/// Pin `socket` to the link's interface. `v6`: an IPv6 socket.
///
/// `IP_UNICAST_IF` picks the interface for sending. Windows also keeps to the interface
/// that owns the address a socket is bound to, in both directions (the strong host model).
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn pin(socket: &Socket, v6: bool, link: &Link) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, setsockopt,
    };
    if link.index == 0 {
        // Zero would remove the pin instead of failing.
        return Err(io::Error::other(apitorrent_text::text!(
            "the interface has no index"
        )));
    }
    // IPv4 takes the index in network byte order, IPv6 in host byte order.
    let (level, option, value) = if v6 {
        (IPPROTO_IPV6, IPV6_UNICAST_IF, link.index)
    } else {
        (IPPROTO_IP, IP_UNICAST_IF, link.index.to_be())
    };
    let raw = usize::try_from(socket.as_raw_socket()).expect("sockets are pointer-sized");
    let len = i32::try_from(size_of::<u32>()).expect("four");
    // SAFETY: the socket is open for the whole call, and `value` is a live u32 whose size
    // is the length given.
    let failed = unsafe { setsockopt(raw, level, option, (&raw const value).cast(), len) };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    multicast(socket, v6, link)
}

/// Other systems have no way to pin a socket here, so nothing is sent at all.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn pin(_: &Socket, _: bool, _: &Link) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        apitorrent_text::text!("binding to a network interface isn't supported on this system"),
    ))
}
