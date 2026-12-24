//! Puts the network interfaces in and out of use, as the sets and the interfaces change, and
//! publishes what each set uses (see [`crate::route`]). Also what a proxy or an I2P router is
//! reached over, when that isn't what the torrents use ([`Way`]).

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use apitorrent_netif::{Binding, Interface, Net, WATCH_EVERY, interfaces};

use crate::i2p::I2pAddress;
use crate::route::{Choice, Name, NetworkSet, Networks, Route, Routes, Via, Ways, choose};
use crate::session::Shared;
use crate::uplink::{Identity, Uplink};

/// How long an interface that is still in a set stays in use after nothing needs it, for the
/// torrents to say goodbye to their trackers over it.
const GOODBYE: Duration = Duration::from_secs(10);

/// The network a proxy or an I2P router is reached over: the first hop of what goes through it,
/// and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Way {
    /// The network of what goes through it: for a proxy, whichever the torrent (or other
    /// request) uses; for the I2P router, the server's.
    #[default]
    AsTorrents,
    /// A network interface of its own, which nothing falls back from.
    Own(Binding),
    /// Whatever the system would use.
    Direct,
}

/// The networks of those that have a way of their own. They are kept for as long as the session
/// lives: connections outlast a change of the settings, and still have to end with their
/// interface.
#[derive(Debug, Default)]
pub(crate) struct OwnWays {
    direct: Net,
    bound: Mutex<Vec<(Binding, Net)>>,
}

impl OwnWays {
    /// `None`: there is none of its own. The same way always gives the same network. The first
    /// use of an interface reads the system's tables.
    pub(crate) fn of(&self, way: &Way) -> Option<Net> {
        let binding = match way {
            Way::AsTorrents => return None,
            Way::Direct => return Some(self.direct.clone()),
            Way::Own(binding) => binding,
        };
        let mut bound = self.bound();
        if let Some((_, net)) = bound.iter().find(|(b, _)| b == binding) {
            return Some(net.clone());
        }
        let net = Net::bound(binding.clone());
        bound.push((binding.clone(), net.clone()));
        Some(net)
    }

    fn bound(&self) -> MutexGuard<'_, Vec<(Binding, Net)>> {
        self.bound.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn none_bound(&self) -> bool {
        self.bound().is_empty()
    }

    fn refresh_from(&self, all: &[Interface]) {
        for (_, net) in &*self.bound() {
            net.refresh_from(all);
        }
    }
}

/// Whose set it is: a space's, or the server's (`None`).
type Owner = Option<String>;

/// What a set keeps while its interfaces come and go.
#[derive(Debug)]
struct Kept {
    choice: Choice,
    identity: Identity,
    net: Net,
}

/// The state behind [`Shared::replan`].
#[derive(Debug, Default)]
pub(crate) struct Planner {
    networks: Networks,
    kept: HashMap<Owner, Kept>,
    /// Since when each interface has been up.
    up_since: HashMap<u32, Instant>,
    /// Uplinks nothing needs any more, and when to put them on standby.
    leaving: HashMap<u32, Instant>,
    /// The peer port the sets ask for on each uplink.
    ports: HashMap<u32, Option<u16>>,
}

/// An interface the sets name: how to bind to it, and the peer port on it.
struct Wanted {
    name: Name,
    dns: Vec<std::net::IpAddr>,
    port: Option<u16>,
}

/// Each set with its owner, the server's first.
fn sets(networks: &Networks) -> Vec<(Owner, &NetworkSet)> {
    let mut spaces: Vec<(Owner, &NetworkSet)> = networks
        .spaces
        .iter()
        .map(|(s, set)| (Some(s.clone()), set))
        .collect();
    spaces.sort_by(|a, b| a.0.cmp(&b.0));
    std::iter::once((None, &networks.server))
        .chain(spaces)
        .collect()
}

/// Every interface the sets name, once.
fn wanted(networks: &Networks) -> Vec<Wanted> {
    let mut out: Vec<Wanted> = Vec::new();
    for (_, set) in sets(networks) {
        if set.members.is_empty() && out.iter().all(|w| w.name.is_some()) {
            out.push(Wanted {
                name: None,
                dns: Vec::new(),
                port: None,
            });
        }
        for m in &set.members {
            let name = Some(m.binding.interface.clone());
            if let Some(w) = out.iter_mut().find(|w| w.name == name) {
                let new = m.binding.dns.iter().filter(|d| !w.dns.contains(d));
                let new: Vec<_> = new.copied().collect();
                w.dns.extend(new);
                w.port = w.port.or(m.port);
            } else {
                out.push(Wanted {
                    name,
                    dns: m.binding.dns.clone(),
                    port: m.port,
                });
            }
        }
    }
    out
}

fn binding(name: &Name, dns: &[std::net::IpAddr]) -> Option<Binding> {
    name.as_ref().map(|interface| Binding {
        interface: interface.clone(),
        dns: dns.to_vec(),
    })
}

impl Shared {
    fn uplink_named(&self, name: &Name) -> Option<Arc<Uplink>> {
        self.uplinks().into_iter().find(|u| u.interface == *name)
    }

    /// Use these sets from now on, or look again at the ones there are. Returns the uplinks
    /// that are new. In force when it returns. Reads the system's tables.
    pub(crate) fn replan(&self, networks: Option<Networks>) -> io::Result<Vec<Arc<Uplink>>> {
        let mut planner = self.planner.lock().unwrap_or_else(PoisonError::into_inner);
        let planner = &mut *planner;
        if let Some(networks) = networks {
            // A changed set starts afresh, without waiting for anything to settle.
            for (owner, set) in sets(&networks) {
                let before = match &owner {
                    None => Some(&planner.networks.server),
                    Some(s) => planner.networks.spaces.get(s),
                };
                if before != Some(set)
                    && let Some(kept) = planner.kept.get_mut(&owner)
                {
                    kept.choice = Choice::default();
                }
            }
            planner.networks = networks;
        }
        let named = wanted(&planner.networks);
        let all = if named.iter().any(|w| w.name.is_some()) || !self.own_ways.none_bound() {
            interfaces()
        } else {
            Vec::new()
        };
        self.own_ways.refresh_from(&all);
        let new = self.make_uplinks(planner, &named, &all)?;
        self.put_in_use(planner, &named, &all, Instant::now());
        Ok(new)
    }

    /// Close every way out over a network interface for good. Returns whether something may still
    /// arrive on one.
    pub(crate) fn stop_networks(&self) -> bool {
        let planner = self.planner.lock().unwrap_or_else(PoisonError::into_inner);
        let uplinks = self.uplinks();
        let nets = uplinks.iter().map(|u| &u.net);
        let nets = nets.chain(planner.kept.values().map(|k| &k.net));
        let own = self.own_ways.bound();
        let nets = nets.chain(own.iter().map(|(_, net)| net));
        let mut reachable = false;
        for net in nets.filter(|n| n.is_bound()) {
            reachable |= net.seen().is_up();
            net.stop();
        }
        reachable
    }

    /// An uplink for each interface named, bound as the sets say.
    fn make_uplinks(
        &self,
        planner: &mut Planner,
        named: &[Wanted],
        all: &[Interface],
    ) -> io::Result<Vec<Arc<Uplink>>> {
        let mut new = Vec::new();
        for w in named {
            let binding = binding(&w.name, &w.dns);
            let usual = || match self.config.listen_port() {
                0 => self.listen_port(),
                port => port,
            };
            if let Some(uplink) = self.uplink_named(&w.name) {
                uplink.net.set_from(binding, all);
                if planner.ports.insert(uplink.id, w.port) != Some(w.port) {
                    let port = w.port.unwrap_or_else(usual);
                    if port != uplink.port() {
                        uplink.set_port(port);
                        uplink.net.renew();
                    }
                }
                continue;
            }
            let net = Net::unbound();
            net.set_in_use(false);
            net.set_from(binding, all);
            let uplink = self.new_uplink(w.name.clone(), net, w.port.unwrap_or_else(usual))?;
            planner.ports.insert(uplink.id, w.port);
            new.push(uplink);
        }
        Ok(new)
    }

    /// Choose what each set uses, open the way for it, tell the torrents, and close the rest.
    fn put_in_use(&self, planner: &mut Planner, named: &[Wanted], all: &[Interface], now: Instant) {
        let uplinks = self.uplinks();
        for u in &uplinks {
            if u.net.seen().is_up() {
                planner.up_since.entry(u.id).or_insert(now);
            } else {
                planner.up_since.remove(&u.id);
            }
        }
        let find = |name: &Name| uplinks.iter().find(|u| u.interface == *name);
        let up_since = &planner.up_since;
        let up_for = |name: &Name| {
            let at = up_since.get(&find(name)?.id)?;
            Some(now.saturating_duration_since(*at))
        };
        let sets = sets(&planner.networks);
        planner
            .kept
            .retain(|owner, _| sets.iter().any(|(o, _)| o == owner));
        for (owner, set) in &sets {
            let kept = planner
                .kept
                .entry(owner.clone())
                .or_insert_with(|| self.keep(owner));
            kept.choice = choose(set, up_for, &kept.choice, self.config.network_settle);
        }

        let needed: HashSet<u32> = planner
            .kept
            .values()
            .flat_map(|k| &k.choice.using)
            .filter_map(|n| find(n).map(|u| u.id))
            .collect();
        for u in uplinks.iter().filter(|u| needed.contains(&u.id)) {
            planner.leaving.remove(&u.id);
            u.net.set_in_use(true);
        }

        let before = self.routes.borrow().clone();
        // The one there was, when nothing about it is new.
        let settle = |route: Route, space: Option<&str>, via: Via| {
            let old = before
                .as_ref()
                .filter(|b| space.is_none_or(|s| b.spaces.contains_key(s)));
            match old.map(|b| b.of(space, via)) {
                Some(old) if old.same(&route) => old.clone(),
                _ => Arc::new(route),
            }
        };
        let i2p = self.i2p();
        let mixed = i2p.uplink(I2pAddress::Mixed);
        let webrtc = self.webrtc();
        let ways = |owner: &Owner, set: &NetworkSet| {
            let kept = &planner.kept[owner];
            let using: Vec<Arc<Uplink>> =
                kept.choice.using.iter().filter_map(find).cloned().collect();
            // With nothing to use, its requests wait for the first one, and so does this.
            let first = set
                .members
                .first()
                .map(|m| Some(m.binding.interface.clone()));
            let name = kept.choice.single.clone().or(first).unwrap_or_default();
            let dns = named.iter().find(|w| w.name == name).map(|w| &w.dns);
            kept.net
                .set_from(binding(&name, dns.map_or(&[], |d| d.as_slice())), all);
            let single = kept.choice.single.as_ref().and_then(find).cloned();
            let route = Route {
                generations: using.iter().map(|u| u.net.generation()).collect(),
                one: single.iter().cloned().collect(),
                single,
                using,
                backups: set
                    .members
                    .iter()
                    .filter(|m| m.backup)
                    .filter_map(|m| find(&Some(m.binding.interface.clone())))
                    .cloned()
                    .collect(),
                private_on_all: set.private_on_all,
                identity: kept.identity,
                net: kept.net.clone(),
                webrtc,
            };
            let space = owner.as_deref();
            Ways {
                both: settle(route.with(mixed), space, Via::Both),
                internet: settle(route, space, Via::Internet),
            }
        };
        let mut server = None;
        let mut spaces = HashMap::new();
        for (owner, set) in &sets {
            let ways = ways(owner, set);
            match owner {
                None => server = Some(ways),
                Some(s) => {
                    spaces.insert(s.clone(), ways);
                }
            }
        }
        let routes = Routes {
            server: server.expect("the server always has a set"),
            spaces,
            i2p: settle(Route::only(i2p.uplink(I2pAddress::Alone)), None, Via::I2p),
            apart: settle(Route::only(mixed), None, Via::I2pApart),
        };
        let same = before.as_ref().is_some_and(|b| {
            b.spaces.len() == routes.spaces.len()
                && routes.spaces.keys().all(|s| b.spaces.contains_key(s))
                && routes.all().all(|r| b.all().any(|b| Arc::ptr_eq(b, r)))
        });
        if !same {
            self.routes.send_replace(Some(Arc::new(routes)));
        }

        for u in uplinks.iter().filter(|u| !needed.contains(&u.id)) {
            // Only one that is still in a set, and works, gets to say goodbye.
            let stays = u.net.is_up() && named.iter().any(|w| w.name == u.interface);
            if stays && *planner.leaving.entry(u.id).or_insert(now + GOODBYE) > now {
                continue;
            }
            planner.leaving.remove(&u.id);
            u.net.set_in_use(false);
        }
        self.reclaim_ports(&needed, named);
    }

    /// Give an uplink the peer port it should have, once no other of ours is in the way: it
    /// had to take a free one (`bind_peer_port`).
    fn reclaim_ports(&self, needed: &HashSet<u32>, named: &[Wanted]) {
        let used: Vec<Arc<Uplink>> = self
            .uplinks()
            .into_iter()
            .filter(|u| needed.contains(&u.id))
            .collect();
        for u in &used {
            let Some(wanted) = named.iter().find(|w| w.name == u.interface) else {
                continue;
            };
            let port = wanted.port.unwrap_or_else(|| self.config.listen_port());
            let in_the_way = |o: &Arc<Uplink>| {
                o.id != u.id && o.port() == port && (o.interface.is_none() || u.interface.is_none())
            };
            if port != 0 && u.port() != port && !used.iter().any(in_the_way) {
                u.set_port(port);
                u.net.renew();
            }
        }
    }

    /// The parts of a new set that stay. The server's identity is its first uplink's, so
    /// with one interface everything has the same.
    fn keep(&self, owner: &Owner) -> Kept {
        let first = self.uplinks().into_iter().next();
        Kept {
            choice: Choice::default(),
            identity: match (owner, first) {
                (None, Some(first)) => first.identity,
                _ => self.new_identity(),
            },
            net: Net::unbound(),
        }
    }
}

/// Look at the interfaces for as long as the session lives.
pub(crate) async fn watch(weak: Weak<Shared>) {
    let mut every = tokio::time::interval(WATCH_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let Some(shared) = weak.upgrade() else { return };
        let unbound = shared.uplinks().iter().all(|u| u.interface.is_none());
        if unbound && shared.own_ways.none_bound() {
            continue;
        }
        let looked = tokio::task::spawn_blocking(move || shared.replan(None)).await;
        if let Ok(Err(e)) = looked {
            tracing::warn!(error = %e, "could not follow the network interfaces");
        }
    }
}
