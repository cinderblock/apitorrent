//! The machine's network interfaces, and which of their addresses to use.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A network interface as the system reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// What the setting holds and people see: `wg0`, `en0`, or on Windows the adapter's
    /// name (`Ethernet`).
    pub name: String,
    /// The name the system uses in its own calls; on Windows the adapter's GUID.
    pub device: String,
    pub index: u32,
    pub up: bool,
    pub loopback: bool,
    pub ipv4: Vec<Ipv4Addr>,
    pub ipv6: Vec<V6>,
    /// The router on this interface, where NAT-PMP requests go.
    pub gateway: Option<Ipv4Addr>,
    /// The DNS servers the system has for this interface.
    pub dns: Vec<IpAddr>,
}

/// An IPv6 address, and what makes it a better or worse choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V6 {
    pub addr: Ipv6Addr,
    /// A privacy address, replaced about once a day.
    pub temporary: bool,
    /// On its way out, or not usable yet.
    pub unusable: bool,
}

impl Interface {
    /// Whether the setting `wanted` means this interface.
    pub fn is(&self, wanted: &str) -> bool {
        // Windows compares adapter names without case; Linux and macOS don't.
        if cfg!(windows) {
            self.name.eq_ignore_ascii_case(wanted) || self.device.eq_ignore_ascii_case(wanted)
        } else {
            self.name == wanted
        }
    }

    /// The addresses that can be used, IPv4 first.
    pub fn usable_addresses(&self) -> Vec<IpAddr> {
        let v4 = self.ipv4.iter().copied().filter(|a| usable_v4(*a));
        let v6 = self.ipv6.iter().filter(|a| usable_v6(a));
        v4.map(IpAddr::V4)
            .chain(v6.map(|a| IpAddr::V6(a.addr)))
            .collect()
    }

    /// The IPv4 address to use: `current` while the interface still has it, else the first.
    pub fn pick_v4(&self, current: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
        current
            .filter(|c| self.ipv4.contains(c) && usable_v4(*c))
            .or_else(|| self.ipv4.iter().copied().find(|a| usable_v4(*a)))
    }

    /// The IPv6 address to use: `current` while the interface still has it, else the best:
    /// public before private (ULA), and lasting before temporary.
    pub fn pick_v6(&self, current: Option<Ipv6Addr>) -> Option<Ipv6Addr> {
        let usable = || self.ipv6.iter().filter(|a| usable_v6(a));
        if let Some(c) = current
            && usable().any(|a| a.addr == c)
        {
            return current;
        }
        usable()
            .min_by_key(|a| (a.addr.is_unique_local(), a.temporary))
            .map(|a| a.addr)
    }
}

fn usable_v4(a: Ipv4Addr) -> bool {
    !a.is_link_local() && !a.is_unspecified()
}

fn usable_v6(a: &V6) -> bool {
    !a.unusable && !a.addr.is_unicast_link_local() && !a.addr.is_unspecified()
}

/// Every interface on this machine. Reads the system's tables, so call it off the async
/// threads.
pub fn interfaces() -> Vec<Interface> {
    with_networks().into_iter().map(|(i, _)| i).collect()
}

/// Every interface, and its own IPv4 networks: each address it has, with the length of the
/// prefix it shares with the others there. For telling who is on an interface's network from
/// who only reaches it. As [`interfaces`], call it off the async threads.
pub fn with_networks() -> Vec<(Interface, Vec<(Ipv4Addr, u8)>)> {
    netdev::get_interfaces()
        .into_iter()
        .map(|i| {
            let dns = dns_servers(&i);
            let networks = i.ipv4.iter().map(|n| (n.addr(), n.prefix_len())).collect();
            let interface = Interface {
                name: match &i.friendly_name {
                    Some(f) if cfg!(windows) => f.clone(),
                    _ => i.name.clone(),
                },
                device: i.name.clone(),
                index: i.index,
                up: i.is_up() && i.oper_state != netdev::interface::state::OperState::Down,
                loopback: i.is_loopback(),
                ipv4: i.ipv4.iter().map(netdev::ipnet::Ipv4Net::addr).collect(),
                ipv6: i
                    .ipv6
                    .iter()
                    .enumerate()
                    .map(|(n, a)| {
                        let f = i.ipv6_addr_flags.get(n).copied().unwrap_or_default();
                        V6 {
                            addr: a.addr(),
                            temporary: f.temporary,
                            unusable: f.deprecated || f.tentative || f.duplicated,
                        }
                    })
                    .collect(),
                gateway: i.gateway.as_ref().and_then(|g| g.ipv4.first().copied()),
                dns,
            };
            (interface, networks)
        })
        .collect()
}

/// The DNS servers for an interface. Windows knows them per interface. Linux does when
/// systemd-resolved runs; otherwise, as on macOS, the system's list is all there is.
fn dns_servers(i: &netdev::Interface) -> Vec<IpAddr> {
    #[cfg(target_os = "linux")]
    let found = std::fs::read_to_string(format!("/run/systemd/resolve/netif/{}", i.index))
        .ok()
        .map(|s| parse_resolved(&s))
        .filter(|v| !v.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/resolv.conf")
                .ok()
                .map(|s| parse_resolv_conf(&s))
        })
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    let found = if i.dns_servers.is_empty() {
        std::fs::read_to_string("/etc/resolv.conf")
            .map(|s| parse_resolv_conf(&s))
            .unwrap_or_default()
    } else {
        i.dns_servers.clone()
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let found = i.dns_servers.clone();
    let mut out: Vec<IpAddr> = Vec::new();
    for ip in found {
        if usable_server(ip, i.is_loopback()) && !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

/// Whether a DNS server can be asked through an interface: one on this machine (the
/// systemd-resolved stub, say) can only be asked through loopback.
fn usable_server(ip: IpAddr, through_loopback: bool) -> bool {
    let site_local = match ip {
        // Windows lists `fec0:0:0:ffff::1` to `::3` on adapters without an IPv6 server.
        IpAddr::V6(a) => a.segments()[0] & 0xffc0 == 0xfec0,
        IpAddr::V4(_) => false,
    };
    !ip.is_unspecified() && !site_local && (through_loopback || !ip.is_loopback())
}

/// The `nameserver` lines of `resolv.conf`.
#[cfg(any(unix, test))]
fn parse_resolv_conf(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|v| v.trim().parse().ok())
        .collect()
}

/// The `DNS=` line of systemd-resolved's state for a link: addresses separated by spaces,
/// each maybe with an interface or a server name after it.
#[cfg(any(target_os = "linux", test))]
fn parse_resolved(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| l.strip_prefix("DNS="))
        .flat_map(str::split_whitespace)
        .filter_map(|s| s.split(['%', '#']).next()?.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wg0() -> Interface {
        Interface {
            name: "wg0".into(),
            device: "wg0".into(),
            index: 7,
            up: true,
            loopback: false,
            ipv4: vec![],
            ipv6: vec![],
            gateway: None,
            dns: vec![],
        }
    }

    fn v6(addr: &str, temporary: bool) -> V6 {
        V6 {
            addr: addr.parse().unwrap(),
            temporary,
            unusable: false,
        }
    }

    #[test]
    fn link_local_addresses_are_no_address() {
        let mut i = wg0();
        i.ipv4 = vec!["169.254.3.4".parse().unwrap()];
        i.ipv6 = vec![v6("fe80::1", false)];
        assert_eq!(i.pick_v4(None), None);
        assert_eq!(i.pick_v6(None), None);
    }

    #[test]
    fn the_address_in_use_stays_while_it_is_there() {
        let mut i = wg0();
        i.ipv4 = vec!["10.2.0.2".parse().unwrap(), "10.2.0.3".parse().unwrap()];
        let second = Some("10.2.0.3".parse().unwrap());
        assert_eq!(i.pick_v4(second), second);
        assert_eq!(
            i.pick_v4(Some("10.9.9.9".parse().unwrap())),
            Some("10.2.0.2".parse().unwrap())
        );
    }

    #[test]
    fn a_public_lasting_ipv6_address_wins() {
        let mut i = wg0();
        i.ipv6 = vec![
            v6("fd00::2", false),
            v6("2001:db8::aaaa", true),
            v6("2001:db8::2", false),
        ];
        assert_eq!(i.pick_v6(None), Some("2001:db8::2".parse().unwrap()));
        // A private one does when it is all there is: some VPNs translate it.
        i.ipv6.truncate(1);
        assert_eq!(i.pick_v6(None), Some("fd00::2".parse().unwrap()));
        i.ipv6[0].unusable = true;
        assert_eq!(i.pick_v6(Some("fd00::2".parse().unwrap())), None);
    }

    #[test]
    fn reads_resolver_files() {
        let want: Vec<IpAddr> = vec!["10.2.0.1".parse().unwrap(), "fd00::1".parse().unwrap()];
        assert_eq!(
            parse_resolv_conf("# x\nnameserver 10.2.0.1\nsearch a.b\nnameserver fd00::1\n"),
            want
        );
        assert_eq!(
            parse_resolved("LLMNR=yes\nDNS=10.2.0.1 fd00::1#dns.example\nDOMAINS=~.\n"),
            want
        );
        assert!(!usable_server("127.0.0.53".parse().unwrap(), false));
        assert!(!usable_server("fec0:0:0:ffff::1".parse().unwrap(), false));
        assert!(usable_server("10.2.0.1".parse().unwrap(), false));
    }

    #[test]
    fn this_machine_has_a_loopback_interface() {
        let all = interfaces();
        assert!(
            all.iter()
                .any(|i| i.loopback && i.up && i.pick_v4(None) == Some(Ipv4Addr::LOCALHOST)),
            "{all:#?}"
        );
    }
}
