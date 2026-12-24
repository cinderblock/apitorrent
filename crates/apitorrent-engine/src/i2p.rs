//! Torrents over I2P, through a router the user runs (see [`apitorrent_i2p::sam`]).
//!
//! I2P is an [`Uplink`] like a network interface is, with an [`Overlay`] in its dialer and a
//! [`Net`] that refuses every socket. A torrent on I2P has a route with that uplink and nothing
//! else, so whatever it opens, announces, or is found by is on I2P. There is no fallback to
//! leave out: nothing here knows the way to the ordinary network.
//!
//! We are at two I2P addresses at most, each on the network only once a torrent needs it:
//! - *alone*, for torrents that are only on I2P;
//! - *mixed*, for torrents that are on the ordinary network too, or have been. Whoever meets one
//!   of those in both places can tell that they are the same client. That gives this address
//!   away, and says nothing about the other.

use std::fmt;
use std::io;
use std::sync::{Arc, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use apitorrent_i2p::sam::{self, Control, Keys, Refusal, Router, SamError, To, Tunnels};
use apitorrent_netif::Net;
use apitorrent_proxy::Proxy;
use apitorrent_tracker::AnnounceRequest;
use apitorrent_tracker::i2p::announce;

use crate::address::{PeerAddr, Transport};
use crate::limits::Counter;
use crate::networks::Way;
use crate::peer::{Announcing, BoxIo, Connecting, Overlay};
use crate::route::Via;
use crate::session::{Arrival, CameIn, Shared, route_incoming};
use crate::uplink::{Told, Uplink};

/// How long to wait before trying the router again, at first and at most.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_mins(2);
/// An address that stayed up this long starts over with short waits.
const SETTLED: Duration = Duration::from_mins(5);
/// Before asking again for an incoming connection, after a failure.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
/// How many incoming connections may arrive at the same moment.
const ACCEPTS: usize = 3;
/// Connections being opened at once. They take up to a minute and a half, so they don't count
/// with those on the ordinary network, which they would hold up.
const HALF_OPEN: usize = 32;
/// Of those, one torrent's. A swarm full of made-up addresses doesn't hold up the others.
pub(crate) const HALF_OPEN_EACH: usize = 16;
/// Incoming connections that haven't said yet which torrent they are for.
const ARRIVING: usize = 64;

/// How to reach the I2P router, and what it does for us.
///
/// A router on this machine is reached directly, whatever `way` and `proxy` say: what we tell it
/// doesn't leave the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I2pConfig {
    pub router: Router,
    pub tunnels: Tunnels,
    /// The network the router is reached over.
    pub way: Way,
    /// Reach it through this proxy, never around it, and the proxy this way. The proxy torrents
    /// use counts here only when it is given here too.
    pub proxy: Option<(Proxy, Way)>,
}

impl I2pConfig {
    /// Without what makes no difference, so changing that doesn't disturb the connection.
    fn settled(mut self) -> Self {
        if is_this_machine(&self.router.host) {
            self.way = Way::Direct;
            self.proxy = None;
        }
        self
    }
}

/// One of our two addresses on I2P.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum I2pAddress {
    /// For torrents that are only on I2P.
    Alone,
    /// For torrents that are on the ordinary network too, or have been.
    Mixed,
}

/// Where the keys of our addresses are kept. Whoever has them can be us on I2P.
pub trait I2pKeys: fmt::Debug + Send + Sync {
    fn load(&self, of: I2pAddress) -> io::Result<Option<String>>;
    fn save(&self, of: I2pAddress, keys: &str) -> io::Result<()>;
}

/// Keeps nothing: every session has new addresses.
#[derive(Debug, Clone, Copy)]
pub struct NewKeys;

impl I2pKeys for NewKeys {
    fn load(&self, _: I2pAddress) -> io::Result<Option<String>> {
        Ok(None)
    }

    fn save(&self, _: I2pAddress, _: &str) -> io::Result<()> {
        Ok(())
    }
}

/// How one of our addresses is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum I2pState {
    /// I2P is turned off.
    #[default]
    Off,
    /// No torrent needs it.
    Unused,
    /// On its way onto the network, which takes seconds to minutes.
    Connecting,
    Up {
        /// Our name there, ending in `.b32.i2p`.
        address: String,
    },
    /// Torrents there wait. It is tried again.
    Problem(String),
}

/// Both addresses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct I2pReport {
    pub alone: I2pState,
    pub mixed: I2pState,
}

/// The way to I2P peers: the session on the router, while there is one.
#[derive(Debug, Default)]
struct Dialing(RwLock<Option<Arc<sam::Session>>>);

impl Dialing {
    fn set(&self, session: Option<Arc<sam::Session>>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = session;
    }

    fn session(&self) -> Result<Arc<sam::Session>, String> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| "not connected to the I2P router".to_owned())
    }
}

impl Overlay for Dialing {
    fn connect<'a>(&'a self, to: &'a PeerAddr) -> Connecting<'a> {
        Box::pin(async move {
            let PeerAddr::I2p(to) = to else {
                return Err("this peer isn't on I2P".to_owned());
            };
            let session = self.session()?;
            if session.destination().hash() == **to {
                return Err("this is our own address".to_owned());
            }
            let stream = session.connect(&To::Hash(**to)).await;
            stream
                .map(|s| Box::new(s) as BoxIo)
                .map_err(|e| e.to_string())
        })
    }

    fn announce<'a>(&'a self, url: &'a str, req: &'a AnnounceRequest) -> Announcing<'a> {
        Box::pin(async move {
            let session = self.session()?;
            let connect = |to: To| {
                let session = session.clone();
                async move { session.connect(&to).await.map_err(io::Error::from) }
            };
            let told = announce(url, req, session.destination(), connect)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Told {
                response: told.response,
                elsewhere: told.peers.into_iter().map(PeerAddr::from).collect(),
            })
        })
    }
}

/// One of our addresses.
#[derive(Debug)]
struct Side {
    uplink: Arc<Uplink>,
    dialing: Arc<Dialing>,
    /// Set by the first torrent that needs it, and never cleared.
    wanted: watch::Sender<bool>,
    state: watch::Sender<I2pState>,
    // Not shared with the other address: whoever used up one and saw the other wait would know
    // that both are ours.
    half_open: Arc<Counter>,
    arriving: Arc<Counter>,
}

/// I2P, for a whole session.
#[derive(Debug)]
pub(crate) struct I2p {
    alone: Side,
    mixed: Side,
    config: watch::Sender<Option<I2pConfig>>,
    keys: Arc<dyn I2pKeys>,
}

impl I2p {
    /// Off the network. [`start`] takes it from there. `uplink` makes one of the two.
    pub(crate) fn new(
        config: Option<I2pConfig>,
        keys: Arc<dyn I2pKeys>,
        uplink: impl Fn(I2pAddress, Net, Arc<dyn Overlay>) -> io::Result<Arc<Uplink>>,
    ) -> io::Result<Self> {
        let config = config.map(I2pConfig::settled);
        let side = |which| -> io::Result<Side> {
            let net = Net::overlay();
            net.set_in_use(false);
            let dialing = Arc::new(Dialing::default());
            Ok(Side {
                uplink: uplink(which, net, dialing.clone())?,
                dialing,
                wanted: watch::Sender::new(false),
                state: watch::Sender::new(if config.is_some() {
                    I2pState::Unused
                } else {
                    I2pState::Off
                }),
                half_open: Counter::new(HALF_OPEN),
                arriving: Counter::new(ARRIVING),
            })
        };
        Ok(Self {
            alone: side(I2pAddress::Alone)?,
            mixed: side(I2pAddress::Mixed)?,
            config: watch::Sender::new(config),
            keys,
        })
    }

    fn side(&self, which: I2pAddress) -> &Side {
        match which {
            I2pAddress::Alone => &self.alone,
            I2pAddress::Mixed => &self.mixed,
        }
    }

    pub(crate) fn uplink(&self, which: I2pAddress) -> &Arc<Uplink> {
        &self.side(which).uplink
    }

    /// Connections being opened from the address `uplink` is.
    pub(crate) fn half_open(&self, uplink: &Uplink) -> &Arc<Counter> {
        let mixed = uplink.id == self.mixed.uplink.id;
        let side = if mixed { &self.mixed } else { &self.alone };
        &side.half_open
    }

    /// A torrent is on these networks now.
    pub(crate) fn want(&self, via: Via) {
        let side = match via {
            Via::Internet => return,
            Via::I2p => &self.alone,
            Via::I2pApart | Via::Both => &self.mixed,
        };
        side.wanted
            .send_if_modified(|w| !std::mem::replace(w, true));
    }

    pub(crate) fn configure(&self, config: Option<I2pConfig>) {
        let config = config.map(I2pConfig::settled);
        self.config.send_if_modified(|c| {
            let changed = *c != config;
            *c = config;
            changed
        });
    }

    pub(crate) fn config(&self) -> Option<I2pConfig> {
        self.config.borrow().clone()
    }

    pub(crate) fn report(&self) -> I2pReport {
        let state = |s: &Side| s.state.borrow().clone();
        I2pReport {
            alone: state(&self.alone),
            mixed: state(&self.mixed),
        }
    }
}

/// Put both addresses on the network whenever they should be, for as long as the session lives.
pub(crate) fn start(shared: &Arc<Shared>) {
    for which in [I2pAddress::Alone, I2pAddress::Mixed] {
        tokio::spawn(follow(Arc::downgrade(shared), which));
    }
}

async fn follow(weak: Weak<Shared>, which: I2pAddress) {
    let subscribed = weak.upgrade().map(|s| {
        let i2p = s.i2p();
        (i2p.config.subscribe(), i2p.side(which).wanted.subscribe())
    });
    let Some((mut config, mut wanted)) = subscribed else {
        return;
    };
    let say = |state: I2pState| {
        if let Some(shared) = weak.upgrade() {
            shared.i2p().side(which).state.send_replace(state);
        }
    };
    let mut wait = RETRY_FIRST;
    // Every wait here ends with the session, which has the senders.
    loop {
        let now = config.borrow_and_update().clone();
        let Some(now) = now else {
            say(I2pState::Off);
            if config.changed().await.is_err() {
                return;
            }
            continue;
        };
        if !*wanted.borrow_and_update() {
            say(I2pState::Unused);
            let changed = tokio::select! {
                c = config.changed() => c,
                c = wanted.changed() => c,
            };
            if changed.is_err() {
                return;
            }
            continue;
        }
        if wait == RETRY_FIRST {
            say(I2pState::Connecting);
        }
        let began = Instant::now();
        // `None`: the settings changed.
        let ended = tokio::select! {
            biased;
            changed = config.changed() => {
                if changed.is_err() {
                    return;
                }
                None
            }
            why = online(&weak, which, &now) => Some(why),
        };
        take_down(&weak, which).await;
        let Some(why) = ended else {
            wait = RETRY_FIRST;
            continue;
        };
        tracing::warn!(address = ?which, %why, "I2P: not on the network; trying again");
        say(I2pState::Problem(why));
        if began.elapsed() >= SETTLED {
            wait = RETRY_FIRST;
        }
        tokio::select! {
            () = tokio::time::sleep(wait) => wait = (wait * 2).min(RETRY_MOST),
            changed = config.changed() => {
                if changed.is_err() {
                    return;
                }
                wait = RETRY_FIRST;
            }
        }
    }
}

/// The way to the router, as the settings say. By default that is the way the server's torrents
/// go, so a network interface the user chose holds for it too.
fn way_to(shared: &Shared, config: &I2pConfig) -> sam::Way {
    let own = &shared.own_ways;
    sam::Way {
        net: own
            .of(&config.way)
            .unwrap_or_else(|| shared.route(None).net.clone()),
        proxy: config.proxy.clone().map(|(proxy, way)| Proxy {
            way: own.of(&way),
            ..proxy
        }),
    }
}

/// Whether a router or proxy is on this machine, by its address: a name that could be looked up as
/// something else isn't.
pub fn is_this_machine(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

/// Put an address on the network and keep it there. Returns why it isn't any more.
async fn online(weak: &Weak<Shared>, which: I2pAddress, config: &I2pConfig) -> String {
    let Some(shared) = weak.upgrade() else {
        return String::new();
    };
    let store = shared.i2p().keys.clone();
    let asked = config.clone();
    // It may read the system's tables.
    let way = match tokio::task::spawn_blocking(move || way_to(&shared, &asked)).await {
        Ok(way) => way,
        Err(e) => return e.to_string(),
    };
    let work = async {
        let keys = match keys(&way, config, store, which).await {
            Ok(keys) => keys,
            Err(why) => return why,
        };
        match sam::Session::create(&way, &config.router, &keys, config.tunnels).await {
            Ok((session, control)) => serve(weak, which, Arc::new(session), control).await,
            Err(e) => e.to_string(),
        }
    };
    way.net
        .hold(work)
        .await
        .unwrap_or_else(|changed| changed.to_string())
}

/// The keys of an address: those there are, or new ones, which are saved before anyone hears of
/// the address. Keys that can't be read are never replaced: others know the address they stand
/// for, and they may be readable tomorrow.
async fn keys(
    way: &sam::Way,
    config: &I2pConfig,
    store: Arc<dyn I2pKeys>,
    which: I2pAddress,
) -> Result<Keys, String> {
    let from = store.clone();
    let stored = tokio::task::spawn_blocking(move || from.load(which))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("could not read the keys of our I2P address: {e}"))?;
    if let Some(stored) = stored {
        return stored
            .parse()
            .map_err(|_| "the stored keys of our I2P address are damaged".to_owned());
    }
    let keys = sam::generate_keys(way, &config.router)
        .await
        .map_err(|e| e.to_string())?;
    let secret = keys.secret().to_owned();
    tokio::task::spawn_blocking(move || store.save(which, &secret))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("could not save the keys of our I2P address: {e}"))?;
    Ok(keys)
}

/// Let torrents use the session until it ends. Returns why it did.
async fn serve(
    weak: &Weak<Shared>,
    which: I2pAddress,
    session: Arc<sam::Session>,
    mut control: Control,
) -> String {
    let Some(shared) = weak.upgrade() else {
        return String::new();
    };
    let side = shared.i2p().side(which);
    let uplink = side.uplink.clone();
    side.dialing.set(Some(session.clone()));
    uplink.net.set_in_use(true);
    let address = session.destination().hash().to_string();
    tracing::info!(address = ?which, name = %address, "I2P: on the network");
    side.state.send_replace(I2pState::Up { address });
    replan(shared).await;
    let way = CameIn {
        generation: uplink.net.generation(),
        uplink,
    };
    let accepting = (0..ACCEPTS).map(|n| Box::pin(accept(weak, which, &session, &way, n)));
    tokio::select! {
        why = control.ended() => why.to_string(),
        (why, ..) = futures_util::future::select_all(accepting) => why,
    }
}

/// Take incoming connections, one at a time. Ends with the session, and says why.
async fn accept(
    weak: &Weak<Shared>,
    which: I2pAddress,
    session: &sam::Session,
    way: &CameIn,
    n: usize,
) -> String {
    loop {
        let taken = async { session.listen().await?.accept().await };
        match taken.await {
            Ok((stream, from)) => {
                let Some(shared) = weak.upgrade() else {
                    return String::new();
                };
                let addr = PeerAddr::from(from);
                if shared.filter.is_blocked(&addr.host()) {
                    tracing::debug!(%addr, "refused a blocked peer");
                    continue;
                }
                let Some(slot) = shared.i2p().side(which).arriving.try_acquire() else {
                    tracing::debug!(%addr, "refused a peer: too many are arriving");
                    continue;
                };
                let arrival = Arrival {
                    stream: Box::new(stream),
                    transport: Transport::I2p,
                    addr,
                    from_self: false,
                    way: way.clone(),
                };
                tokio::spawn(async move {
                    route_incoming(arrival, shared).await;
                    drop(slot);
                });
            }
            // An older router. The first one has it.
            Err(SamError::Refused {
                why: Refusal::AlreadyAccepting,
                ..
            }) if n > 0 => std::future::pending().await,
            // The router started again, and what was connected to it hasn't noticed.
            Err(
                error @ SamError::Refused {
                    why: Refusal::InvalidId,
                    ..
                },
            ) => return error.to_string(),
            Err(error) => {
                tracing::debug!(%error, "I2P: could not take a connection");
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// Take an address off the network: its connections are gone when this returns.
async fn take_down(weak: &Weak<Shared>, which: I2pAddress) {
    let Some(shared) = weak.upgrade() else { return };
    let side = shared.i2p().side(which);
    if side.uplink.net.is_up() {
        side.uplink.net.set_in_use(false);
        side.dialing.set(None);
        replan(shared).await;
    }
}

/// Tell the torrents that the way is open, or closed.
async fn replan(shared: Arc<Shared>) {
    let looked = tokio::task::spawn_blocking(move || shared.replan(None)).await;
    if let Ok(Err(error)) = looked {
        tracing::warn!(%error, "could not follow the network interfaces");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_router_on_this_machine_is_reached_around_the_interfaces() {
        for here in [
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
            "LocalHost",
        ] {
            assert!(is_this_machine(here), "{here}");
        }
        for elsewhere in [
            "192.168.1.2",
            "0.0.0.0",
            "fd00::1",
            "router",
            "localhost.example",
            "",
        ] {
            assert!(!is_this_machine(elsewhere), "{elsewhere}");
        }
    }
}
