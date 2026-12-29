//! `auto`: which network interface is the home network's, so that one config file works on any
//! machine there.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use apitorrent_netif::Interface;

/// The setting that means it, in place of an interface's name.
pub const AUTO: &str = "auto";

/// The interface that this machine reaches its router by. Only one with a private address: a media
/// server without a sign-in doesn't get onto the internet unasked. VPNs and the bridges of
/// containers have no router. `current` is the one from before, which stays while it can.
///
/// It reads the system's tables, so call it off the async threads.
pub fn find(current: Option<&str>) -> Option<String> {
    pick(&apitorrent_netif::interfaces(), current, usual())
}

/// The address that this machine reaches the internet from. Nothing is sent for it.
fn usual() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

fn pick(all: &[Interface], current: Option<&str>, usual: Option<Ipv4Addr>) -> Option<String> {
    let at_home: Vec<&Interface> = all
        .iter()
        .filter(|i| i.up && !i.loopback && i.gateway.is_some())
        .filter(|i| i.pick_v4(None).is_some_and(|ip| ip.is_private()))
        .collect();
    let same = at_home.iter().find(|i| current.is_some_and(|c| i.is(c)));
    let used = || {
        let mut all = at_home.iter();
        all.find(|i| usual.is_some_and(|ip| i.ipv4.contains(&ip)))
    };
    let chosen = same.or_else(used).or_else(|| at_home.first());
    chosen.map(|i| i.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(name: &str, ip: [u8; 4], router: Option<[u8; 4]>) -> Interface {
        Interface {
            name: name.to_owned(),
            device: name.to_owned(),
            index: 1,
            up: true,
            loopback: name == "lo",
            ipv4: vec![ip.into()],
            ipv6: Vec::new(),
            gateway: router.map(Into::into),
            dns: Vec::new(),
        }
    }

    #[test]
    fn it_is_the_one_with_a_router_and_a_private_address() {
        let router = Some([192, 168, 1, 1]);
        let mut all = vec![
            interface("lo", [127, 0, 0, 1], None),
            interface("docker0", [172, 17, 0, 1], None),
            interface("wg0", [10, 8, 0, 2], None),
            interface("public0", [203, 0, 113, 5], Some([203, 0, 113, 1])),
        ];
        assert_eq!(pick(&all, None, Some([203, 0, 113, 5].into())), None);
        all.push(interface("wlan0", [192, 168, 1, 5], router));
        all.push(interface("eth0", [192, 168, 1, 6], router));
        let chosen = |all: &[Interface], current: Option<&str>, usual: [u8; 4]| {
            pick(all, current, Some(usual.into())).unwrap()
        };
        assert_eq!(chosen(&all, None, [192, 168, 1, 6]), "eth0");
        // Over a VPN the internet is reached from an address that isn't the home network's.
        assert_eq!(chosen(&all, None, [10, 8, 0, 2]), "wlan0");
        // It stays the same one until that is gone.
        assert_eq!(chosen(&all, Some("wlan0"), [192, 168, 1, 6]), "wlan0");
        all[4].up = false;
        assert_eq!(chosen(&all, Some("wlan0"), [192, 168, 1, 6]), "eth0");
    }
}
