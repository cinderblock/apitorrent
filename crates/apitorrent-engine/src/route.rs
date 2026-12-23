//! Which network interfaces torrents use now.
//!
//! The server has a set of interfaces ([`NetworkSet`]), and a space may have its own. Each
//! interface is a main one or a backup. Every main one that is up is used; a backup only
//! while none is. An empty set means any interface: the system decides.
//!
//! What a set uses now is its [`Route`], published to every torrent. Whatever a torrent opens
//! holds a [`Lease`], which ends when the route no longer has its interface.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;

use apitorrent_netif::{Binding, Changed, Net};

use crate::address::PeerAddr;
use crate::uplink::{Identity, Uplink};

/// A network interface in a [`NetworkSet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkMember {
    /// The interface, and the DNS servers to ask through it. When several sets have the same
    /// interface, all the servers they name are asked.
    pub binding: Binding,
    /// The peer port on it. `None`: the session's.
    pub port: Option<u16>,
    /// Used only while no main interface of the set is up.
    pub backup: bool,
}

/// The network interfaces some torrents may use, in order of preference.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkSet {
    /// Empty: any interface.
    pub members: Vec<NetworkMember>,
    /// Private torrents use every main interface too, rather than one at a time. Their
    /// trackers then see the account at several addresses.
    pub private_on_all: bool,
}

impl NetworkSet {
    /// One interface, and nothing else.
    pub fn only(binding: Binding) -> Self {
        Self {
            members: vec![NetworkMember {
                binding,
                port: None,
                backup: false,
            }],
            private_on_all: false,
        }
    }
}

/// Every set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Networks {
    pub server: NetworkSet,
    /// Spaces with a set of their own, by the name in [`crate::EntryParams::space`]. The
    /// others follow the server's.
    pub spaces: HashMap<String, NetworkSet>,
}

/// The networks an entry of a torrent is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Via {
    /// The ordinary network, over the interfaces of its space.
    #[default]
    Internet,
    /// I2P, and nothing else.
    I2p,
    /// The same, for a torrent we have been on the ordinary network with. It goes by the I2P
    /// address for torrents that are in both places: at the other one, it would link that
    /// address, and every torrent there, to us. An entry that is [`Via::I2p`] becomes this once
    /// another entry of the torrent isn't, and stays it.
    I2pApart,
    /// Both. Whoever meets us in both places can tell that we are the same client.
    Both,
}

impl Via {
    /// What it is for a torrent that has been `before`.
    pub(crate) fn after(self, before: Self) -> Self {
        if self == Self::I2p && before != Self::I2p {
            Self::I2pApart
        } else {
            self
        }
    }
}

/// What decides an entry's route: its space, and the networks it is on. Shared with what the
/// entry has open, whose [`Lease`]s end when it moves.
#[derive(Debug, Default)]
pub(crate) struct Tenant(Mutex<(Option<Arc<str>>, Via)>);

impl Tenant {
    pub(crate) fn new(space: Option<&str>, via: Via) -> Arc<Self> {
        Arc::new(Self(Mutex::new((space.map(Arc::from), via))))
    }

    fn now(&self) -> MutexGuard<'_, (Option<Arc<str>>, Via)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn via(&self) -> Via {
        self.now().1
    }

    /// The leases notice at the next [`recheck_leases`], as after [`Self::set_space`].
    ///
    /// [`recheck_leases`]: crate::session::Shared::recheck_leases
    pub(crate) fn set_via(&self, via: Via) {
        self.now().1 = via;
    }

    pub(crate) fn set_space(&self, space: Option<&str>) {
        self.now().0 = space.map(Arc::from);
    }

    /// Be where `other` is, in its place.
    pub(crate) fn replace(&self, other: &Self) {
        let there = other.now().clone();
        *self.now() = there;
    }

    pub(crate) fn route<'a>(&self, routes: &'a Routes) -> &'a Arc<Route> {
        let now = self.now();
        routes.of(now.0.as_deref(), now.1)
    }
}

/// An interface's name; `None` is any interface.
pub(crate) type Name = Option<String>;

/// What a set uses now, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Choice {
    /// Every main interface, up or not, and the backup in use.
    pub(crate) using: Vec<Name>,
    /// The one for what must come from a single address.
    pub(crate) single: Option<Name>,
}

/// What `set` uses now. `up_for`: how long an interface has been up, `None` while it isn't.
///
/// One that comes up again gets its place back only after `settle`, so one that comes and goes
/// doesn't drop every connection each time.
pub(crate) fn choose(
    set: &NetworkSet,
    up_for: impl Fn(&Name) -> Option<Duration>,
    before: &Choice,
    settle: Duration,
) -> Choice {
    let named = |backup: bool| -> Vec<Name> {
        set.members
            .iter()
            .filter(|m| m.backup == backup)
            .map(|m| Some(m.binding.interface.clone()))
            .collect()
    };
    let mains = if set.members.is_empty() {
        vec![None]
    } else {
        named(false)
    };
    let backups = named(true);
    let up = |n: &Name| up_for(n).is_some();
    let settled = |n: &Name| up_for(n).is_some_and(|d| d >= settle);
    // The first of `all` that is up, unless `held` is too and the first isn't settled.
    let pick = |all: &[Name], held: Option<&Name>| -> Option<Name> {
        let first = all.iter().find(|n| up(n))?;
        let held = held.filter(|h| all.contains(h) && up(h) && !settled(first));
        Some(held.unwrap_or(first).clone())
    };
    let held = before.using.iter().find(|n| backups.contains(n));
    let backup = if mains.iter().any(settled) {
        None
    } else if mains.iter().any(up) {
        held.filter(|h| up(h)).cloned()
    } else {
        pick(&backups, held)
    };
    let using: Vec<Name> = mains.into_iter().chain(backup).collect();
    let single = pick(&using, before.single.as_ref())
        .or_else(|| before.single.clone().filter(|s| using.contains(s)))
        .or_else(|| using.first().cloned());
    Choice { using, single }
}

/// What a set uses now.
#[derive(Debug)]
pub(crate) struct Route {
    /// Every main interface, up or not, and the backup in use; then the overlay.
    pub(crate) using: Vec<Arc<Uplink>>,
    /// The interface for what must come from a single IP address. `None` for a set of backups
    /// that are all down, and for a route that has only an overlay: nothing of its torrents
    /// may come from an IP address.
    pub(crate) single: Option<Arc<Uplink>>,
    /// What a torrent that keeps to one address uses: `single`, and the overlay.
    pub(crate) one: Vec<Arc<Uplink>>,
    /// The set's backups, in use or not.
    pub(crate) backups: Vec<Arc<Uplink>>,
    pub(crate) private_on_all: bool,
    /// Who we are to trackers of what comes from a single address, kept when it moves.
    pub(crate) identity: Identity,
    /// Follows `single`, for requests that aren't a torrent's.
    pub(crate) net: Net,
    /// Whether peers may be met over WebRTC (see [`crate::webrtc`]).
    pub(crate) webrtc: bool,
    /// The networks' generations when this was published, so that a new one is news.
    pub(crate) generations: Vec<u64>,
}

impl Route {
    /// An overlay, and nothing else.
    pub(crate) fn only(overlay: &Arc<Uplink>) -> Self {
        Self {
            using: vec![overlay.clone()],
            single: None,
            one: vec![overlay.clone()],
            backups: Vec::new(),
            private_on_all: false,
            identity: overlay.identity,
            net: overlay.net.clone(),
            // That is IP, straight to the peer.
            webrtc: false,
            generations: vec![overlay.net.generation()],
        }
    }

    /// This route, and an overlay beside it.
    pub(crate) fn with(&self, overlay: &Arc<Uplink>) -> Self {
        let and = |all: &[Arc<Uplink>]| all.iter().chain([overlay]).cloned().collect();
        let mut generations = self.generations.clone();
        generations.push(overlay.net.generation());
        Self {
            using: and(&self.using),
            single: self.single.clone(),
            one: and(self.single.as_slice()),
            backups: self.backups.clone(),
            private_on_all: self.private_on_all,
            identity: self.identity,
            net: self.net.clone(),
            webrtc: self.webrtc,
            generations,
        }
    }

    /// Whether its torrents are on the ordinary network, up or not.
    pub(crate) fn on_internet(&self) -> bool {
        !self.backups.is_empty() || self.using.iter().any(|u| !u.is_overlay())
    }

    /// Whether peers with this kind of address are a torrent's here, up or not.
    pub(crate) fn speaks(&self, peer: &PeerAddr, private: bool) -> bool {
        self.uplinks(private).iter().any(|u| u.speaks(peer))
    }

    /// Whether they are, or would be once its interfaces are up.
    pub(crate) fn may_speak(&self, peer: &PeerAddr, private: bool) -> bool {
        self.speaks(peer, private) || (peer.socket().is_some() && self.on_internet())
    }

    /// Whether a torrent keeps to one address at a time.
    pub(crate) fn one_address(&self, private: bool) -> bool {
        private && !self.private_on_all
    }

    /// The uplinks a torrent uses, up or not.
    pub(crate) fn uplinks(&self, private: bool) -> &[Arc<Uplink>] {
        if self.one_address(private) {
            &self.one
        } else {
            &self.using
        }
    }

    pub(crate) fn allows(&self, uplink: u32, private: bool) -> bool {
        self.uplinks(private).iter().any(|u| u.id == uplink)
    }

    /// Who we are to a torrent's peers on `uplink`.
    pub(crate) fn identity_on(&self, uplink: &Uplink, private: bool) -> Identity {
        if self.one_address(private) && !uplink.is_overlay() {
            self.identity
        } else {
            uplink.identity
        }
    }

    /// Whether this is the same as `other`, networks and all.
    pub(crate) fn same(&self, other: &Route) -> bool {
        let ids = |all: &[Arc<Uplink>]| all.iter().map(|u| u.id).collect::<Vec<_>>();
        ids(&self.using) == ids(&other.using)
            && ids(&self.backups) == ids(&other.backups)
            && self.single.as_ref().map(|u| u.id) == other.single.as_ref().map(|u| u.id)
            && self.private_on_all == other.private_on_all
            && self.webrtc == other.webrtc
            && self.generations == other.generations
    }
}

/// A set's routes: its own, and with I2P beside it.
#[derive(Debug, Clone)]
pub(crate) struct Ways {
    pub(crate) internet: Arc<Route>,
    pub(crate) both: Arc<Route>,
}

/// Every set's routes, and those over I2P only, which are the same for all.
#[derive(Debug, Clone)]
pub(crate) struct Routes {
    pub(crate) server: Ways,
    pub(crate) spaces: HashMap<String, Ways>,
    pub(crate) i2p: Arc<Route>,
    pub(crate) apart: Arc<Route>,
}

impl Routes {
    /// The route of `space`'s torrents that are on these networks.
    pub(crate) fn of(&self, space: Option<&str>, via: Via) -> &Arc<Route> {
        let set = || {
            let own = space.and_then(|s| self.spaces.get(s));
            own.unwrap_or(&self.server)
        };
        match via {
            Via::Internet => &set().internet,
            Via::Both => &set().both,
            Via::I2p => &self.i2p,
            Via::I2pApart => &self.apart,
        }
    }

    /// Every route there is.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Arc<Route>> {
        let sets = std::iter::once(&self.server).chain(self.spaces.values());
        let sets = sets.flat_map(|w| [&w.internet, &w.both]);
        sets.chain([&self.i2p, &self.apart])
    }
}

/// The right to use an uplink for a torrent. It ends when the uplink's network changes, or
/// when the torrent's route no longer has the uplink: its space uses others now, or the torrent
/// moved to other networks.
#[derive(Debug, Clone)]
pub(crate) struct Lease {
    pub(crate) uplink: Arc<Uplink>,
    /// The network's generation it is for.
    pub(crate) generation: u64,
    pub(crate) tenant: Arc<Tenant>,
    pub(crate) private: bool,
    /// It is for WebRTC, and ends when that is turned off.
    pub(crate) webrtc: bool,
    pub(crate) routes: watch::Receiver<Option<Arc<Routes>>>,
}

impl Lease {
    /// Run `work`, unless the lease ends first: then it is dropped, with whatever
    /// connections it holds.
    pub(crate) async fn hold<F: Future>(&self, work: F) -> Result<F::Output, Changed> {
        tokio::select! {
            // The end first, so work that finished after it doesn't count.
            biased;
            () = self.uplink.net.left(self.generation) => Err(Changed),
            () = self.revoked() => Err(Changed),
            out = work => Ok(out),
        }
    }

    async fn revoked(&self) {
        let mut routes = self.routes.clone();
        let gone = |r: &Option<Arc<Routes>>| {
            r.as_ref().is_some_and(|r| {
                let route = self.tenant.route(r);
                !route.allows(self.uplink.id, self.private) || (self.webrtc && !route.webrtc)
            })
        };
        if routes.wait_for(gone).await.is_err() {
            // The session is gone, and what is left ends by itself.
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTLE: Duration = Duration::from_secs(30);

    fn set(mains: &[&str], backups: &[&str]) -> NetworkSet {
        let member = |name: &&str, backup| NetworkMember {
            binding: Binding {
                interface: (*name).to_owned(),
                dns: Vec::new(),
            },
            port: None,
            backup,
        };
        NetworkSet {
            members: mains
                .iter()
                .map(|n| member(n, false))
                .chain(backups.iter().map(|n| member(n, true)))
                .collect(),
            private_on_all: false,
        }
    }

    /// Choose with these interfaces up, each for so many seconds.
    fn at(set: &NetworkSet, up: &[(&str, u64)], before: &Choice) -> Choice {
        let up_for = |n: &Name| {
            up.iter()
                .find(|(name, _)| n.as_deref() == Some(name))
                .map(|(_, secs)| Duration::from_secs(*secs))
        };
        choose(set, up_for, before, SETTLE)
    }

    fn names(c: &Choice) -> (Vec<&str>, &str) {
        (
            c.using.iter().map(|n| n.as_deref().unwrap()).collect(),
            c.single.as_ref().unwrap().as_deref().unwrap(),
        )
    }

    #[test]
    fn an_empty_set_is_any_interface() {
        let c = choose(
            &NetworkSet::default(),
            |_| Some(Duration::ZERO),
            &Choice::default(),
            SETTLE,
        );
        assert_eq!(c.using, [None]);
        assert_eq!(c.single, Some(None));
    }

    #[test]
    fn every_main_interface_is_used_and_a_single_address_is_the_first_up() {
        let s = set(&["a", "b"], &["z"]);
        let c = at(&s, &[("a", 0), ("b", 0), ("z", 99)], &Choice::default());
        assert_eq!(names(&c), (vec!["a", "b"], "a"));
        let c = at(&s, &[("b", 50), ("z", 99)], &c);
        assert_eq!(names(&c), (vec!["a", "b"], "b"), "one main one is enough");
    }

    #[test]
    fn a_backup_is_used_alone_while_no_main_one_is_up() {
        let s = set(&["a"], &["y", "z"]);
        let c = at(&s, &[("z", 5)], &Choice::default());
        assert_eq!(names(&c), (vec!["a", "z"], "z"));
        // An earlier backup takes over once it has settled.
        let c = at(&s, &[("y", 1), ("z", 9)], &c);
        assert_eq!(names(&c), (vec!["a", "z"], "z"));
        let c = at(&s, &[("y", 30), ("z", 38)], &c);
        assert_eq!(names(&c), (vec!["a", "y"], "y"));
        // At once when the one in use goes.
        let c = at(&s, &[("z", 40)], &c);
        assert_eq!(names(&c), (vec!["a", "z"], "z"));
    }

    #[test]
    fn a_returning_main_one_is_used_at_once_and_the_backup_goes_when_it_settles() {
        let s = set(&["a"], &["z"]);
        let on_backup = at(&s, &[("z", 100)], &Choice::default());
        let c = at(&s, &[("a", 2), ("z", 102)], &on_backup);
        assert_eq!(names(&c), (vec!["a", "z"], "z"));
        // It goes again: nothing was lost.
        let c = at(&s, &[("z", 104)], &c);
        assert_eq!(names(&c), (vec!["a", "z"], "z"));
        let c = at(&s, &[("a", 30), ("z", 140)], &c);
        assert_eq!(names(&c), (vec!["a"], "a"));
    }

    #[test]
    fn with_nothing_up_the_last_address_waits() {
        let s = set(&["a", "b"], &["z"]);
        let c = at(&s, &[("b", 40)], &Choice::default());
        let c = at(&s, &[], &c);
        assert_eq!(names(&c), (vec!["a", "b"], "b"));
        // Only interfaces of the set, ever.
        let c = at(&s, &[("eth0", 1000)], &c);
        assert_eq!(names(&c), (vec!["a", "b"], "b"));
        let only_backups = at(&set(&[], &["z"]), &[], &c);
        assert_eq!(only_backups, Choice::default());
    }
}
