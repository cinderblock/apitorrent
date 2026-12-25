//! Which way each kind of traffic goes, for the picture of it in the settings. It says what the
//! engine does, from the engine's own state, so that the two can't disagree.

use apitorrent_text::Text;
use std::net::SocketAddr;

use apitorrent_engine as engine;
use apitorrent_engine::{I2pState, Reached, Session, is_this_machine};
use apitorrent_types::ProxyType;
use apitorrent_types::network::{
    NetworkInterface, NetworkRoutes, NetworkState, RoutePath, RouteProblem, RouteProblemKind,
    RouteStop, Traffic, TrafficOff, TrafficOffReason, WebNetwork,
};

/// A network interface as something goes over it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Interface {
    /// `None`: wherever the system routes it.
    name: Option<String>,
    state: NetworkState,
    addresses: Vec<String>,
    backup: bool,
}

impl Interface {
    fn any() -> Self {
        Self {
            name: None,
            state: NetworkState::Up,
            addresses: Vec::new(),
            backup: false,
        }
    }

    fn up(&self) -> bool {
        self.state == NetworkState::Up
    }

    fn stop(&self) -> RouteStop {
        RouteStop::Interface {
            name: self.name.clone(),
            state: self.state,
            addresses: self.addresses.clone(),
            backup: self.backup,
        }
    }
}

/// A proxy, and how it is reached.
#[derive(Debug, Clone)]
struct Proxy {
    for_i2p: bool,
    protocol: ProxyType,
    host: String,
    port: u16,
    reached: Reached,
    /// `None`: over the interface of what goes through it.
    way: Option<Interface>,
}

impl Proxy {
    fn new(p: &engine::Proxy, for_i2p: bool, way: Option<Interface>) -> Self {
        Self {
            for_i2p,
            protocol: match p.kind {
                engine::ProxyKind::Socks4 => ProxyType::Socks4,
                engine::ProxyKind::Socks5 => ProxyType::Socks5,
                engine::ProxyKind::Http => ProxyType::Http,
            },
            host: p.host.clone(),
            port: p.port,
            reached: p.health.get(),
            way,
        }
    }

    fn here(&self) -> bool {
        is_this_machine(&self.host)
    }

    fn stop(&self) -> RouteStop {
        RouteStop::Proxy {
            for_i2p: self.for_i2p,
            protocol: self.protocol,
            host: self.host.clone(),
            port: self.port,
            here: self.here(),
            reached: match self.reached {
                Reached::Unknown => None,
                Reached::Yes => Some(true),
                Reached::No(_) => Some(false),
            },
        }
    }
}

/// The connection to the I2P router.
#[derive(Debug, Clone)]
struct Router {
    host: String,
    port: u16,
    /// `None`: over the server's interface for requests.
    way: Option<Interface>,
    proxy: Option<Proxy>,
    /// Why torrents there wait.
    problem: Option<Text>,
}

/// What torrents of a space, or of the server, go over.
#[derive(Debug, Clone)]
struct Torrents {
    /// Those in use, or that would be if they were up.
    using: Vec<Interface>,
    /// The one for what keeps to one address.
    single: Interface,
}

#[derive(Debug, Clone, Default)]
struct Through {
    proxy: Option<Proxy>,
    peers: bool,
    trackers: bool,
    forced: bool,
}

#[derive(Default)]
struct Drawing(NetworkRoutes);

impl Drawing {
    /// The place of a stop. An interface or proxy that is there already is that one.
    fn place(&mut self, stop: RouteStop) -> u32 {
        let same = |s: &RouteStop| match (s, &stop) {
            (RouteStop::Interface { name: a, .. }, RouteStop::Interface { name: b, .. }) => a == b,
            (a, b) => a == b,
        };
        let stops = &mut self.0.stops;
        let at = stops.iter().position(same).unwrap_or_else(|| {
            stops.push(stop);
            stops.len() - 1
        });
        u32::try_from(at).expect("few stops")
    }

    /// One way of `traffic`: through the proxy, over the interface, to the end. `waits_for` are
    /// the interfaces it belongs to, when it doesn't go over them.
    fn path(
        &mut self,
        traffic: Traffic,
        proxy: Option<&Proxy>,
        over: &Interface,
        end: RouteStop,
        waits_for: &[Interface],
    ) {
        let problem = |at: usize, why, detail: Option<&Text>| RouteProblem {
            at: u32::try_from(at).expect("few stops"),
            why,
            detail: detail.cloned(),
        };
        let own = proxy.and_then(|p| p.way.as_ref());
        let interface = own.unwrap_or(over);
        let at_interface = usize::from(proxy.is_some());
        let problem = if own.is_some() && !waits_for.iter().any(Interface::up) {
            Some(problem(0, RouteProblemKind::TorrentsWait, None))
        } else if !interface.up() {
            Some(problem(at_interface, RouteProblemKind::InterfaceDown, None))
        } else {
            proxy.and_then(|p| match &p.reached {
                _ if p.here() && interface.name.is_some() => {
                    Some(problem(0, RouteProblemKind::OnThisMachine, None))
                }
                Reached::No(why) => Some(problem(0, RouteProblemKind::Unreachable, Some(why))),
                _ => None,
            })
        };
        let bound = interface.name.is_some();
        let stops = proxy
            .map(Proxy::stop)
            .into_iter()
            .chain([interface.stop(), end]);
        let path = RoutePath {
            traffic,
            stops: stops.map(|s| self.place(s)).collect(),
            bound,
            problem,
        };
        if !self.0.paths.contains(&path) {
            self.0.paths.push(path);
        }
    }

    fn off(&mut self, traffic: Traffic, why: TrafficOffReason) {
        self.0.off.push(TrafficOff { traffic, why });
    }

    /// What every torrent does.
    fn torrents(&mut self, of: &Torrents, through: &Through) {
        let proxy = through.proxy.as_ref();
        for (traffic, proxied) in [
            (Traffic::Peers, through.peers),
            (Traffic::Trackers, through.trackers),
        ] {
            let proxy = proxy.filter(|_| proxied);
            for over in &of.using {
                self.path(traffic, proxy, over, RouteStop::Internet, &of.using);
            }
        }
        if through.forced {
            self.off(Traffic::Incoming, TrafficOffReason::ForceProxy);
        } else {
            for over in &of.using {
                self.path(Traffic::Incoming, None, over, RouteStop::Internet, &[]);
            }
        }
    }

    /// What isn't a torrent's, over one of the interfaces.
    fn requests(&mut self, traffic: Traffic, of: &Torrents, through: &Through) {
        let proxy = through.proxy.as_ref().filter(|_| through.trackers);
        let waits_for = std::slice::from_ref(&of.single);
        self.path(traffic, proxy, &of.single, RouteStop::Internet, waits_for);
    }

    fn i2p(&mut self, router: Option<&Router>, server: &Torrents) {
        let Some(r) = router else {
            self.off(Traffic::I2p, TrafficOffReason::TurnedOff);
            return;
        };
        let here = is_this_machine(&r.host);
        let stop = RouteStop::Router {
            host: r.host.clone(),
            port: r.port,
            here,
        };
        if here {
            let stops = [stop, RouteStop::I2p].map(|s| self.place(s)).to_vec();
            self.0.paths.push(RoutePath {
                traffic: Traffic::I2p,
                stops,
                bound: false,
                problem: r.problem.clone().map(|detail| RouteProblem {
                    at: 0,
                    why: RouteProblemKind::Unreachable,
                    detail: Some(detail),
                }),
            });
            return;
        }
        let over = r.way.as_ref().unwrap_or(&server.single);
        let waits_for = std::slice::from_ref(over);
        self.path(Traffic::I2p, r.proxy.as_ref(), over, stop, waits_for);
        let path = self.0.paths.last_mut().expect("just added");
        if let (None, Some(detail)) = (&path.problem, &r.problem) {
            path.problem = Some(RouteProblem {
                at: u32::try_from(path.stops.len() - 1).expect("few stops"),
                why: RouteProblemKind::Unreachable,
                detail: Some(detail.clone()),
            });
        }
    }
}

/// The interface of a way of its own; `None` for the torrents'.
fn own(session: &Session, way: &engine::Way) -> Option<Interface> {
    let engine::Way::Own(binding) = way else {
        return (*way == engine::Way::Direct).then(Interface::any);
    };
    let path = session.own_path(way)?;
    let (link, state) = crate::settings::link_and_state(path)?;
    Some(Interface {
        name: Some(binding.interface.clone()),
        state,
        addresses: link.as_ref().map(addresses).unwrap_or_default(),
        backup: false,
    })
}

fn addresses(link: &engine::netif::Link) -> Vec<String> {
    let both = [false, true].map(|v6| link.source(v6));
    both.into_iter()
        .flatten()
        .map(|ip| ip.to_string())
        .collect()
}

fn torrents(session: &Session, space: Option<&str>) -> Torrents {
    let all: Vec<(Interface, bool, bool)> = session
        .uplinks(space)
        .into_iter()
        .filter_map(|u| {
            let interface = match u.interface {
                None => Interface::any(),
                Some(name) => {
                    let (link, state) = crate::settings::link_and_state(u.path)?;
                    Interface {
                        name: Some(name),
                        state,
                        addresses: link.as_ref().map(addresses).unwrap_or_default(),
                        backup: u.backup,
                    }
                }
            };
            Some((interface, u.in_use, u.single))
        })
        .collect();
    let single = all.iter().find(|(.., single)| *single);
    let single = single
        .or(all.first())
        .map_or_else(Interface::any, |(i, ..)| i.clone());
    let mut using: Vec<Interface> = all
        .iter()
        .filter(|(_, in_use, _)| *in_use)
        .map(|(i, ..)| i.clone())
        .collect();
    if using.is_empty() {
        // All of them are down. What there is waits for the first.
        using.push(single.clone());
    }
    Torrents { using, single }
}

fn through(session: &Session) -> Through {
    let forced = session.forced();
    session.proxy().map_or_else(
        || Through {
            forced,
            ..Through::default()
        },
        |p| Through {
            proxy: Some(Proxy::new(&p.proxy, false, own(session, &p.way))),
            peers: p.for_peers(),
            trackers: p.for_trackers(),
            forced,
        },
    )
}

fn router(session: &Session, through: &Through) -> Option<Router> {
    let config = session.i2p_config()?;
    let way = own(session, &config.way);
    let report = session.i2p();
    let problem = [report.alone, report.mixed]
        .into_iter()
        .find_map(|s| match s {
            I2pState::Problem(why) => Some(why),
            _ => None,
        });
    let proxy = config.proxy.map(|(proxy, by)| {
        let peers = through.proxy.as_ref().filter(|_| through.peers);
        let for_i2p = config.way != engine::Way::AsTorrents || peers.is_none();
        Proxy::new(&proxy, for_i2p, own(session, &by))
    });
    Some(Router {
        host: config.router.host,
        port: config.router.port,
        way,
        proxy,
        problem,
    })
}

/// What goes on with the server's settings, but for the web UI and updates, which aren't the
/// engine's.
pub(crate) fn of_server(session: &Session) -> NetworkRoutes {
    let (torrents, through) = (torrents(session, None), through(session));
    let mut d = Drawing::default();
    d.torrents(&torrents, &through);
    d.requests(Traffic::Links, &torrents, &through);
    d.requests(Traffic::Requests, &torrents, &through);
    d.i2p(router(session, &through).as_ref(), &torrents);
    d.0
}

/// What the torrents and downloads of a space do that has network interfaces of its own.
pub(crate) fn of_space(session: &Session, space: &str) -> NetworkRoutes {
    let mut d = Drawing::default();
    let (torrents, through) = (torrents(session, Some(space)), through(session));
    d.torrents(&torrents, &through);
    d.requests(Traffic::Links, &torrents, &through);
    d.0
}

/// Add what the server does beside torrents: answer browsers, and look for updates. Neither
/// follows the settings for torrents. `all` are the machine's interfaces.
pub fn add_the_servers_own(
    routes: &mut NetworkRoutes,
    web: Option<&WebNetwork>,
    updates: bool,
    all: &[NetworkInterface],
) {
    let mut d = Drawing(std::mem::take(routes));
    let chosen = web.is_some_and(|w| w.interfaces.is_some());
    for over in answers_on(web, all) {
        let bound = chosen && over.as_ref().is_some_and(|i| i.name.is_some());
        let stops = over.iter().map(Interface::stop).chain([RouteStop::Browser]);
        let path = RoutePath {
            traffic: Traffic::Web,
            stops: stops.map(|s| d.place(s)).collect(),
            bound,
            problem: None,
        };
        if !d.0.paths.contains(&path) {
            d.0.paths.push(path);
        }
    }
    if updates {
        let any = Interface::any();
        d.path(Traffic::Updates, None, &any, RouteStop::Internet, &[]);
    }
    *routes = d.0;
}

/// The interfaces the web UI answers on; `None` for one that doesn't leave this machine.
fn answers_on(web: Option<&WebNetwork>, all: &[NetworkInterface]) -> Vec<Option<Interface>> {
    let Some(web) = web else {
        return vec![Some(Interface::any())];
    };
    let listening = web.listening.iter().filter_map(|a| a.parse().ok());
    let ips: Vec<_> = listening
        .map(|a: SocketAddr| a.ip().to_canonical())
        .collect();
    let mut over: Vec<Option<Interface>> = Vec::new();
    for ip in ips.iter().filter(|ip| !ip.is_loopback()) {
        let named = all
            .iter()
            .find(|i| i.addresses.iter().any(|a| a.parse() == Ok(*ip)));
        let interface = match named {
            Some(i) if !ip.is_unspecified() => Interface {
                name: Some(i.name.clone()),
                addresses: i.addresses.clone(),
                ..Interface::any()
            },
            _ => Interface::any(),
        };
        if !over.contains(&Some(interface.clone())) {
            over.push(Some(interface));
        }
    }
    if over.is_empty() {
        over.push(None);
    }
    over
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(name: &str, state: NetworkState) -> Interface {
        Interface {
            name: Some(name.to_owned()),
            state,
            ..Interface::any()
        }
    }

    fn on(using: &[Interface]) -> Torrents {
        Torrents {
            using: using.to_vec(),
            single: using[0].clone(),
        }
    }

    fn proxy(host: &str, way: Option<Interface>) -> Proxy {
        Proxy {
            for_i2p: false,
            protocol: ProxyType::Socks5,
            host: host.to_owned(),
            port: 1080,
            reached: Reached::Unknown,
            way,
        }
    }

    fn all_through(proxy: Proxy) -> Through {
        Through {
            proxy: Some(proxy),
            peers: true,
            trackers: true,
            forced: false,
        }
    }

    /// Each path in words, with a `!` before what doesn't work.
    fn words(r: &NetworkRoutes, traffic: Traffic) -> Vec<String> {
        let name = |s: &RouteStop| match s {
            RouteStop::Proxy { host, .. } => host.clone(),
            RouteStop::Interface { name, .. } => name.clone().unwrap_or_else(|| "any".into()),
            RouteStop::Router { .. } => "router".into(),
            RouteStop::Internet => "internet".into(),
            RouteStop::I2p => "i2p".into(),
            RouteStop::Browser => "browser".into(),
        };
        let paths = r.paths.iter().filter(|p| p.traffic == traffic);
        paths
            .map(|p| {
                let bad = p.problem.as_ref().map(|p| p.at as usize);
                let stops = p.stops.iter().enumerate().map(|(n, s)| {
                    let mark = if bad == Some(n) { "!" } else { "" };
                    format!("{mark}{}", name(&r.stops[*s as usize]))
                });
                stops.collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    #[test]
    fn torrents_use_every_interface_and_the_proxy_on_each() {
        let using = [
            interface("wg0", NetworkState::Up),
            interface("wg1", NetworkState::Off),
        ];
        let mut d = Drawing::default();
        let mut through = all_through(proxy("proxy.example", None));
        through.trackers = false;
        d.torrents(&on(&using), &through);
        let r = d.0;
        assert_eq!(
            words(&r, Traffic::Peers),
            ["proxy.example wg0 internet", "proxy.example !wg1 internet"]
        );
        assert_eq!(
            words(&r, Traffic::Trackers),
            ["wg0 internet", "!wg1 internet"]
        );
        assert_eq!(words(&r, Traffic::Incoming).len(), 2);
        assert!(r.paths.iter().all(|p| p.bound));
        assert_eq!(r.stops.len(), 4, "each once: {:?}", r.stops);
    }

    #[test]
    fn a_proxy_with_a_way_of_its_own_waits_with_the_torrents() {
        let draw = |state, way: Option<Interface>, host| {
            let mut d = Drawing::default();
            let mut through = all_through(proxy(host, way));
            through.forced = true;
            d.torrents(&on(&[interface("wg0", state)]), &through);
            d.0
        };
        let any = Some(Interface::any());
        let r = draw(NetworkState::Up, any.clone(), "127.0.0.1");
        assert_eq!(words(&r, Traffic::Peers), ["127.0.0.1 any internet"]);
        assert!(r.paths.iter().all(|p| !p.bound));
        assert_eq!(r.off[0].traffic, Traffic::Incoming);
        let r = draw(NetworkState::Missing, any, "proxy.example");
        assert_eq!(words(&r, Traffic::Peers), ["!proxy.example any internet"]);
        let why = r.paths[0].problem.as_ref().unwrap().why;
        assert_eq!(why, RouteProblemKind::TorrentsWait);
        // Kept to an interface, one on this machine is out of reach, tried or not.
        let r = draw(NetworkState::Up, None, "localhost");
        let why = r.paths[0].problem.as_ref().unwrap().why;
        assert_eq!(why, RouteProblemKind::OnThisMachine);
    }

    #[test]
    fn requests_use_one_interface_and_the_trackers_proxy() {
        let using = [
            interface("wg0", NetworkState::Up),
            interface("wg1", NetworkState::Up),
        ];
        let draw = |trackers| {
            let mut d = Drawing::default();
            let mut through = all_through(proxy("proxy.example", None));
            through.trackers = trackers;
            d.requests(Traffic::Links, &on(&using), &through);
            words(&d.0, Traffic::Links)
        };
        assert_eq!(draw(true), ["proxy.example wg0 internet"]);
        assert_eq!(draw(false), ["wg0 internet"]);
    }

    #[test]
    fn the_router_goes_its_way() {
        let server = on(&[interface("wg0", NetworkState::Up)]);
        let draw = |r: Option<Router>| {
            let mut d = Drawing::default();
            d.i2p(r.as_ref(), &server);
            d.0
        };
        let far = Router {
            host: "192.0.2.9".into(),
            port: 7656,
            way: None,
            proxy: Some(proxy("proxy.example", None)),
            problem: Some(Text::raw("no answer")),
        };
        let r = draw(Some(far.clone()));
        assert_eq!(words(&r, Traffic::I2p), ["proxy.example wg0 !router"]);
        let r = draw(Some(Router {
            way: Some(Interface::any()),
            proxy: None,
            problem: None,
            ..far.clone()
        }));
        assert_eq!(words(&r, Traffic::I2p), ["any router"]);
        assert!(!r.paths[0].bound);
        let r = draw(Some(Router {
            host: "127.0.0.1".into(),
            ..far
        }));
        assert_eq!(words(&r, Traffic::I2p), ["!router i2p"]);
        let r = draw(None);
        assert!(r.paths.is_empty());
        assert_eq!(r.off[0].why, TrafficOffReason::TurnedOff);
    }

    #[test]
    fn the_web_ui_is_where_it_listens() {
        let all = [("eth0", "192.0.2.4"), ("wg0", "10.2.0.2")].map(|(name, a)| NetworkInterface {
            name: name.into(),
            up: true,
            addresses: vec![a.into()],
        });
        let draw = |listening: &[&str]| {
            let web = WebNetwork {
                https: true,
                port: 8742,
                this_machine_only: false,
                interfaces: None,
                started: Vec::new(),
                listening: listening.iter().map(|a| (*a).to_owned()).collect(),
                problems: Vec::new(),
                trial: None,
            };
            let mut r = NetworkRoutes::default();
            add_the_servers_own(&mut r, Some(&web), true, &all);
            r
        };
        let r = draw(&["127.0.0.1:8742", "192.0.2.4:8742"]);
        assert_eq!(words(&r, Traffic::Web), ["eth0 browser"]);
        assert_eq!(words(&r, Traffic::Updates), ["any internet"]);
        let r = draw(&["[::]:8742", "0.0.0.0:8742"]);
        assert_eq!(words(&r, Traffic::Web), ["any browser"]);
        assert_eq!(words(&draw(&["[::1]:8742"]), Traffic::Web), ["browser"]);
    }
}
