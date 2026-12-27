//! The session: our identity on the network, the listen socket, and the set of torrents.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

use apitorrent_metainfo::{InfoHashes, Sha1Hash};
use apitorrent_netif::Net;
use apitorrent_proxy::{Health, Proxy};
use apitorrent_wire::PeerId;

use crate::address::{PeerAddr, PeerHost, Transport};
use crate::ban::{BanInfo, BanPolicy, BanReason, Blocklist, BlocklistSource, IpFilter};
use crate::filepool::FilePool;
use crate::i2p::{I2p, I2pAddress, I2pConfig, I2pKeys, I2pReport, NewKeys};
use crate::limits::{
    Bucket, Counter, Group, GroupLimits, SpaceConnections, Throttle, TorrentLimits,
};
use crate::networks::{self, OwnWays, Planner, Way};
use crate::online;
use crate::peer;
use crate::reachability::ReachabilityReport;
use crate::route::{Lease, Name, Networks, Route, Routes, Tenant, Via};
use crate::ssl::{self, Tls};
use crate::torrent::{ActorMsg, AddTorrent, Incoming, TorrentActor, TorrentHandle};
use crate::uplink::{Common, Identity, Uplink, web_seed_http};
use crate::webrtc::{PortView, WebRtc};

#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Where to accept peer connections, TCP and (for uTP) UDP: one socket per address, all
    /// on the same port. Port 0 picks a port free on all of them. An address that can't be
    /// bound for a reason other than the port being taken (no IPv6 on this host, say) is
    /// left out with a warning, as long as another one binds.
    pub listen: Vec<SocketAddr>,
    pub max_peers_per_torrent: usize,
    /// The fewest block requests kept outstanding to a peer. Faster peers get more: three
    /// seconds of their rate, up to 500 or what the peer takes (its `reqq`). While someone
    /// reads a file that is still downloading, it is one second's worth.
    pub request_queue: usize,
    /// Peers we upload to at once, per torrent (one of them is the optimistic unchoke).
    pub upload_slots: usize,
    /// Sent to peers in the extension handshake.
    pub client_name: String,
    /// Most bytes of piece data held in memory at once, across all torrents: pieces being
    /// downloaded plus pieces waiting to be hashed and written. When it is reached, torrents
    /// finish the pieces they have started before starting new ones.
    pub memory_limit: u64,
    /// How long bans for bad data last.
    pub ban_policy: BanPolicy,
    /// Session-wide rates in bytes per second, protocol overhead included. 0 is unlimited.
    pub download_rate: u64,
    pub upload_rate: u64,
    /// Open peer connections across all torrents. 0 is unlimited.
    pub max_connections: usize,
    /// Outgoing connection attempts in progress at once. 0 is unlimited.
    pub max_half_open: usize,
    /// Most torrent data files open at once, across all torrents; opening one more closes
    /// the one used longest ago. 0 is no limit of its own. Either way at most a quarter
    /// of the process's open-file limit is used, leaving the rest for connections and the
    /// database.
    pub max_open_files: usize,
    /// New outgoing connection attempts per second. 0 is unlimited.
    pub connect_rate: u64,
    /// How often to send peer exchange messages. BEP 11 asks for at most once a minute.
    pub pex_interval: std::time::Duration,
    /// How long a [`FileReader`](crate::FileReader) waits while nothing of what it needs
    /// arrives.
    pub reader_patience: std::time::Duration,
    /// Local service discovery (BEP 14). Off unless set: listening on the LSD port makes
    /// some systems ask the user about firewall access.
    pub lsd: Option<crate::lsd::LsdConfig>,
    /// The Mainline DHT (BEP 5). Off unless set, for the same reason. Its UDP port is
    /// separate from the peer port (peers learn it from our PORT messages), which leaves
    /// the peer port's UDP side free for uTP.
    pub dht: Option<apitorrent_dht::DhtConfig>,
    /// Accept and make uTP (BEP 29) connections, on the UDP side of the peer port.
    pub utp: bool,
    /// Try uTP before TCP for outgoing connections. Either way the other is the fallback.
    /// uTP backs off when it sees queues building, so it keeps torrent traffic from
    /// slowing the rest of the network.
    pub prefer_utp: bool,
    /// Move a download from uTP to TCP when a window seems to hold it back while the link has
    /// room. Off: it also moves while another download is using the link, and then takes more of
    /// it than uTP would.
    pub utp_to_tcp: bool,
    /// Acknowledge every this many uTP data packets ([`apitorrent_utp::Config::ack_every`]). 4
    /// costs a fifth to a quarter less CPU than 1, and slowed no sender we measured.
    pub utp_ack_every: u32,
    /// How long an outgoing uTP connection keeps retrying its SYN before the dialer falls
    /// back to TCP. The default, 5 s, is three tries with uTP's 1 s initial timeout
    /// doubling.
    pub utp_connect_timeout: std::time::Duration,
    /// Message stream encryption for peer connections, both directions.
    pub encryption: apitorrent_mse::Policy,
    /// Forward the peer port (TCP, and UDP for uTP) and the DHT's port on the router, by
    /// NAT-PMP or UPnP. Off unless set.
    pub port_mapping: Option<apitorrent_portmap::Config>,
    /// Where the session's traffic goes: the network interfaces the server's torrents use,
    /// and each space's of its own. On an interface, the session listens only there, connects
    /// and looks names up only through it, and has nothing open while it is down. They can
    /// change while the session runs (see [`Session::set_networks`]).
    pub networks: Networks,
    /// How long an interface that comes back has to stay up before it takes over again from
    /// the one that stood in for it.
    pub network_settle: std::time::Duration,
    /// Peers in web browsers (see [`Session::set_webrtc`]).
    pub webrtc: WebRtc,
    /// The I2P router for torrents on I2P. `None`: I2P is off, and they wait. It can change while
    /// the session runs (see [`Session::set_i2p`]).
    pub i2p: Option<I2pConfig>,
    /// Where the keys of our I2P addresses are kept.
    pub i2p_keys: Arc<dyn I2pKeys>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            listen: listen_everywhere(6881),
            max_peers_per_torrent: 60,
            request_queue: 64,
            upload_slots: 8,
            client_name: concat!("apitorrent ", env!("CARGO_PKG_VERSION")).to_owned(),
            memory_limit: 256 * 1024 * 1024,
            ban_policy: BanPolicy::default(),
            download_rate: 0,
            upload_rate: 0,
            max_connections: 500,
            max_half_open: 64,
            max_open_files: 512,
            connect_rate: 30,
            pex_interval: std::time::Duration::from_secs(60),
            reader_patience: std::time::Duration::from_secs(30),
            lsd: None,
            dht: None,
            utp: true,
            prefer_utp: true,
            utp_to_tcp: false,
            utp_ack_every: 4,
            utp_connect_timeout: std::time::Duration::from_secs(5),
            encryption: apitorrent_mse::Policy::default(),
            port_mapping: None,
            networks: Networks::default(),
            network_settle: std::time::Duration::from_secs(30),
            webrtc: WebRtc::default(),
            i2p: None,
            i2p_keys: Arc::new(NewKeys),
        }
    }
}

/// How many data files to keep open: `wanted` (0: no limit of its own), or a quarter of
/// the process's open-file limit if that is less.
fn open_file_budget(wanted: usize) -> usize {
    let wanted = if wanted == 0 { usize::MAX } else { wanted };
    let Some(limit) = crate::filepool::open_file_limit() else {
        return wanted;
    };
    let share = usize::try_from(limit / 4).unwrap_or(usize::MAX).max(16);
    if share < wanted && wanted != usize::MAX {
        tracing::info!(
            limit,
            open_files = share,
            "the open-file limit is low; keeping fewer data files open"
        );
    }
    wanted.min(share)
}

/// Every IPv4 and every IPv6 address, on `port`: the usual peer listen addresses.
pub fn listen_everywhere(port: u16) -> Vec<SocketAddr> {
    vec![
        SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port)),
        SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)),
    ]
}

impl SessionConfig {
    /// The peer port the listen addresses name (0: pick one). Checked to be the same on
    /// every address when the session starts.
    pub fn listen_port(&self) -> u16 {
        self.listen.first().map_or(0, SocketAddr::port)
    }

    /// Set the peer port on every listen address.
    pub fn set_listen_port(&mut self, port: u16) {
        for a in &mut self.listen {
            a.set_port(port);
        }
    }
}

/// How many piece events a slow receiver may fall behind by.
const PIECE_EVENTS: usize = 4096;

/// How long [`Session::stop`] waits for what was sent to us before we closed. DNS servers and
/// trackers mostly answer within a second.
const LAST_ANSWERS: std::time::Duration = std::time::Duration::from_millis(1500);

/// How the session uses a proxy (see [`Session::set_proxy`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySettings {
    /// Its [`Proxy::way`] is the session's to fill in, from `way`.
    pub proxy: Proxy,
    /// How the proxy itself is reached.
    pub way: Way,
    /// Peer connections (and web seeds) go through the proxy. They are TCP only then:
    /// uTP can't go through a proxy.
    pub peers: bool,
    /// Tracker announces and scrapes go through the proxy.
    pub trackers: bool,
    /// Everything that can go through the proxy does, and everything that can't is off:
    /// no incoming connections, no DHT, no LSD, no uTP. Implies `peers` and `trackers`.
    pub force: bool,
}

impl ProxySettings {
    /// Whether peers and web seeds use the proxy.
    pub fn for_peers(&self) -> bool {
        self.peers || self.force
    }

    /// Whether trackers, and the daemon's other requests of their kind, use the proxy.
    pub fn for_trackers(&self) -> bool {
        self.trackers || self.force
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum AddError {
    Duplicate,
}

impl AddError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Duplicate => text!("the torrent is already in the session"),
        }
    }
}

apitorrent_text::told!(AddError);

/// State shared between the session and its torrents.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) config: SessionConfig,
    /// Every interface used so far, the server's first one first. They are kept when nothing
    /// uses them any more, on standby.
    uplinks: RwLock<Vec<Arc<Uplink>>>,
    /// The way to I2P. Its uplinks aren't among `uplinks`: what is done on every interface isn't
    /// done there. Set when the session starts.
    i2p: std::sync::OnceLock<I2p>,
    pub(crate) planner: Mutex<Planner>,
    /// What a proxy or I2P router with a way of its own is reached over.
    pub(crate) own_ways: OwnWays,
    /// What each set of interfaces uses now. `None` only until the session has started.
    pub(crate) routes: watch::Sender<Option<Arc<Routes>>>,
    /// Every peer id that is ours, to tell when we connect to ourselves.
    ours: Arc<RwLock<HashSet<PeerId>>>,
    /// Marks our LSD announces, which come back to us.
    pub(crate) lsd_cookie: String,
    pub(crate) memory: MemoryBudget,
    /// The threads that read the blocks peers ask for.
    pub(crate) disk: crate::disk::DiskPool,
    /// Every torrent's open data files.
    pub(crate) open_files: Arc<FilePool>,
    pub(crate) filter: IpFilter,
    /// The proxy settings, as last set.
    proxy: Mutex<Option<ProxySettings>>,
    /// The WebRTC settings, as last set. Whether it is on: [`Shared::webrtc`].
    pub(crate) webrtc: Mutex<WebRtc>,
    pub(crate) meeting: crate::webrtc::Budget,
    /// Set once force proxy has closed the listener and stopped the DHT and LSD. They
    /// can't start again in this session, so it stays set until a restart.
    pub(crate) forced: tokio::sync::watch::Sender<bool>,
    /// The encryption policy, which every dialer shares.
    encryption: Arc<Mutex<apitorrent_mse::Policy>>,
    /// The proxy peers go through, which every dialer shares.
    peer_proxy: Arc<Mutex<Option<Arc<Proxy>>>>,
    pub(crate) download: Arc<Bucket>,
    pub(crate) upload: Arc<Bucket>,
    /// Connection slots: open connections plus ones still connecting. `max_connections`
    /// applies here.
    pub(crate) connections: Arc<Counter>,
    /// Connections whose handshake has finished. Counted only, never limited.
    pub(crate) established: Arc<Counter>,
    pub(crate) half_open: Arc<Counter>,
    pub(crate) connect_rate: Bucket,
    groups: Mutex<HashMap<String, Arc<Group>>>,
    /// Each space's shared limits, by the name the core gives it.
    spaces: Mutex<HashMap<String, Arc<Group>>>,
    next_key: AtomicU64,
    /// Each torrent, by its wire info-hashes.
    torrents: Mutex<HashMap<Sha1Hash, Registered>>,
    /// How many of those hashes are an SSL torrent's. With none, nobody comes with TLS.
    ssl_hashes: AtomicUsize,
    /// The wire info-hashes in `torrents`, by `HASH('req2', info_hash)`: how an incoming
    /// encrypted connection names its torrent.
    skeys: Mutex<apitorrent_mse::SkeyTable>,
    /// Every piece a torrent verifies (see [`Session::piece_events`]).
    pub(crate) pieces: tokio::sync::broadcast::Sender<crate::torrent::PieceEvent>,
    /// Every file a torrent completes (see [`Session::file_events`]).
    pub(crate) files: tokio::sync::broadcast::Sender<crate::torrent::FileEvent>,
}

/// The entries of a torrent that run now. The torrent keeps it up to date.
pub(crate) type Claims = Arc<Mutex<Vec<Claim>>>;

#[derive(Debug)]
pub(crate) struct Claim {
    /// Where the torrent may be found.
    pub(crate) tenant: Arc<Tenant>,
    /// In an SSL torrent, how it meets its peers.
    pub(crate) tls: Option<Arc<Tls>>,
}

#[derive(Debug, Clone)]
struct Registered {
    tx: mpsc::Sender<ActorMsg>,
    private: bool,
    /// An SSL torrent, which ordinary connections don't reach.
    ssl: bool,
    claims: Claims,
}

/// The session's memory budget for piece data. Torrents reserve and release whole pieces;
/// the budget only says how much room is left, it never blocks.
#[derive(Debug)]
pub(crate) struct MemoryBudget {
    limit: u64,
    used: AtomicU64,
}

impl MemoryBudget {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            limit,
            used: AtomicU64::new(0),
        }
    }

    pub(crate) fn available(&self) -> u64 {
        self.limit.saturating_sub(self.used())
    }

    pub(crate) fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    pub(crate) fn add(&self, bytes: u64) {
        self.used.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn sub(&self, bytes: u64) {
        self.used.fetch_sub(bytes, Ordering::Relaxed);
    }
}

impl Shared {
    pub(crate) fn next_key(&self) -> u64 {
        self.next_key.fetch_add(1, Ordering::Relaxed)
    }

    /// Every interface used so far.
    pub(crate) fn uplinks(&self) -> Vec<Arc<Uplink>> {
        self.uplinks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn common(&self) -> Common<'_> {
        // Before the proxy's lock is held below: it takes that too.
        let webrtc = self.webrtc();
        Common {
            config: &self.config,
            encryption: self.encryption.clone(),
            peer_proxy: self.peer_proxy.clone(),
            tracker_proxy: self
                .proxy
                .lock()
                .expect("proxy settings poisoned")
                .as_ref()
                .filter(|p| p.for_trackers())
                .map(|p| p.proxy.clone()),
            ours: self.ours.clone(),
            webrtc,
        }
    }

    pub(crate) fn i2p(&self) -> &I2p {
        self.i2p.get().expect("made when the session starts")
    }

    fn make_i2p(&self) -> io::Result<()> {
        // No proxy of ours is on the way there, and no browser.
        let common = Common {
            tracker_proxy: None,
            peer_proxy: Arc::default(),
            webrtc: false,
            ..self.common()
        };
        let (config, keys) = (self.config.i2p.clone(), self.config.i2p_keys.clone());
        let i2p = I2p::new(config, keys, |which, net, overlay| {
            let n = match which {
                I2pAddress::Alone => 0,
                I2pAddress::Mixed => 1,
            };
            let identity = self.keep_identity(Identity::anonymous());
            Uplink::overlay(n, net, overlay, identity, &common).map(Arc::new)
        })?;
        self.i2p.set(i2p).expect("made once");
        Ok(())
    }

    pub(crate) fn new_uplink(&self, name: Name, net: Net, port: u16) -> io::Result<Arc<Uplink>> {
        let common = self.common();
        let identity = self.new_identity();
        let mut all = self.uplinks.write().unwrap_or_else(PoisonError::into_inner);
        let id = u32::try_from(all.len()).expect("few interfaces");
        let made = Arc::new(Uplink::new(id, name, net, identity, port, &common)?);
        all.push(made.clone());
        drop(all);
        // It may have been turned off since we looked, by someone who didn't see this one yet.
        self.turn(&made);
        Ok(made)
    }

    pub(crate) fn new_identity(&self) -> Identity {
        self.keep_identity(Identity::random())
    }

    /// Know it as ours from now on.
    fn keep_identity(&self, identity: Identity) -> Identity {
        self.ours
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(identity.peer_id);
        identity
    }

    /// What each set of interfaces uses now.
    pub(crate) fn routes(&self) -> Arc<Routes> {
        self.routes
            .borrow()
            .clone()
            .expect("the session has started")
    }

    /// What `space`, or the server, uses now on the ordinary network.
    pub(crate) fn route(&self, space: Option<&str>) -> Arc<Route> {
        self.routes().of(space, Via::Internet).clone()
    }

    /// The server's first interface that is up: where the session is, when it can only be in
    /// one place.
    fn main_uplink(&self) -> Option<Arc<Uplink>> {
        let route = self
            .routes
            .borrow()
            .as_ref()
            .map(|r| r.server.internet.clone());
        route
            .and_then(|r| r.single.clone())
            .or_else(|| self.uplinks().into_iter().next())
    }

    /// Have every [`Lease`] look whether it still holds.
    pub(crate) fn recheck_leases(&self) {
        self.routes.send_modify(|_| {});
    }

    /// The right to use `uplink` for a torrent, as it is now.
    pub(crate) fn lease(&self, uplink: &Arc<Uplink>, tenant: &Arc<Tenant>, private: bool) -> Lease {
        Lease {
            uplink: uplink.clone(),
            generation: uplink.net.generation(),
            tenant: tenant.clone(),
            private,
            webrtc: false,
            routes: self.routes.subscribe(),
        }
    }

    pub(crate) fn listen_port(&self) -> u16 {
        self.main_uplink().map_or(0, |u| u.port())
    }

    pub(crate) fn group(&self, name: &str) -> Option<Arc<Group>> {
        self.groups
            .lock()
            .expect("groups poisoned")
            .get(name)
            .cloned()
    }

    pub(crate) fn space(&self, name: &str) -> Option<Arc<Group>> {
        self.spaces
            .lock()
            .expect("spaces poisoned")
            .get(name)
            .cloned()
    }

    pub(crate) fn unregister(&self, hashes: &InfoHashes) {
        let mut map = self.torrents.lock().expect("torrent map poisoned");
        let mut skeys = self.skeys.lock().expect("skey table poisoned");
        for hash in crate::torrent::announce_hashes(hashes) {
            if map.remove(&hash).is_some_and(|t| t.ssl) {
                self.ssl_hashes.fetch_sub(1, Ordering::Relaxed);
            }
            skeys.remove(&hash);
        }
    }

    /// What is known about a proxy that is in use already, reached the same way.
    fn health_of(&self, proxy: &Proxy, way: &Way) -> Option<Health> {
        let same = |p: &Proxy, by: &Way| {
            let p = Proxy {
                way: proxy.way.clone(),
                ..p.clone()
            };
            (p == *proxy && by == way).then_some(p.health)
        };
        let set = self.proxy.lock().expect("proxy settings poisoned");
        if let Some(health) = set.as_ref().and_then(|s| same(&s.proxy, &s.way)) {
            return Some(health);
        }
        let i2p = self.i2p.get()?.config()?;
        i2p.proxy.and_then(|(p, by)| same(&p, &by))
    }

    /// Whether anything goes through a proxy.
    pub(crate) fn has_proxy(&self) -> bool {
        self.proxy
            .lock()
            .expect("proxy settings poisoned")
            .is_some()
    }

    /// Whether force proxy has turned off incoming connections, the DHT and LSD.
    pub(crate) fn forced(&self) -> bool {
        *self.forced.borrow()
    }

    /// The torrent on `uplink` with this wire info-hash. One that isn't used there is as good
    /// as absent, so nobody learns of it from the wrong interface.
    fn registered_on(&self, uplink: &Uplink, hash: &Sha1Hash) -> Option<Registered> {
        let torrent = self
            .torrents
            .lock()
            .expect("torrent map poisoned")
            .get(hash)
            .cloned()?;
        let routes = self.routes();
        torrent.on(&routes, uplink.id).then_some(torrent)
    }

    /// The same, for a connection that is TLS or isn't. A torrent it can't be for is as good as
    /// absent, too.
    fn reached_on(&self, uplink: &Uplink, hash: &Sha1Hash, tls: bool) -> Option<Registered> {
        self.registered_on(uplink, hash).filter(|t| t.ssl == tls)
    }

    /// How the SSL torrent with this wire info-hash meets the peers that come on `uplink`.
    fn tls_on(&self, uplink: &Uplink, hash: &Sha1Hash) -> Option<Arc<Tls>> {
        let torrent = self.reached_on(uplink, hash, true)?;
        let routes = self.routes();
        let claims = torrent.claims.lock().expect("claims poisoned");
        let allowed = |c: &&Claim| c.on(&routes, uplink.id, torrent.private);
        claims.iter().find(allowed)?.tls.clone()
    }

    /// Wire info-hashes of the torrents that run on `uplink` and aren't private: the ones LSD
    /// and the DHT may announce there.
    pub(crate) fn public_hashes(&self, uplink: &Uplink) -> HashSet<Sha1Hash> {
        let routes = self.routes();
        self.torrents
            .lock()
            .expect("torrent map poisoned")
            .iter()
            .filter(|(_, t)| !t.private && t.on(&routes, uplink.id))
            .map(|(h, _)| *h)
            .collect()
    }

    /// Peers found by a discovery service (LSD, DHT) on `uplink` for a wire info-hash. Only
    /// public torrents get them.
    pub(crate) async fn discovered(
        &self,
        uplink: &Uplink,
        hash: &Sha1Hash,
        peers: Vec<SocketAddr>,
    ) {
        if let Some(t) = self.registered_on(uplink, hash).filter(|t| !t.private) {
            let peers = peers.into_iter().map(PeerAddr::from).collect();
            let _ =
                t.tx.send(ActorMsg::Command(crate::torrent::Command::AddPeers(peers)))
                    .await;
        }
    }
}

impl Registered {
    /// Whether some entry of it that runs uses the uplink.
    fn on(&self, routes: &Routes, uplink: u32) -> bool {
        self.claims
            .lock()
            .expect("claims poisoned")
            .iter()
            .any(|c| c.on(routes, uplink, self.private))
    }
}

impl Claim {
    fn on(&self, routes: &Routes, uplink: u32, private: bool) -> bool {
        self.tenant.route(routes).allows(uplink, private)
    }
}

/// A running engine.
#[derive(Debug, Clone)]
pub struct Session {
    shared: Arc<Shared>,
    /// When each port check service was last asked.
    port_checks: Arc<crate::port_check::Cooldown>,
}

impl Session {
    /// Bind the listen socket and start accepting peers. On network interfaces that are down
    /// (see [`SessionConfig::networks`]) it starts with nothing open, and opens once they are
    /// up.
    pub async fn start(config: SessionConfig) -> io::Result<Self> {
        check_listen(&config.listen)?;
        let memory = MemoryBudget::new(config.memory_limit);
        let open_files = Arc::new(FilePool::new(open_file_budget(config.max_open_files)));
        let filter = IpFilter::new(config.ban_policy);
        let shared = Arc::new(Shared {
            download: Arc::new(Bucket::new(config.download_rate)),
            upload: Arc::new(Bucket::new(config.upload_rate)),
            connections: Counter::new(config.max_connections),
            established: Counter::new(0),
            half_open: Counter::new(config.max_half_open),
            // Torrents try connecting once a tick, so the bucket holds a tick's worth.
            // With a quarter second, torrents added together (ticking together) got a
            // quarter of the rate: 100 torrents at once took twice as long to download.
            connect_rate: Bucket::with_burst(config.connect_rate, crate::torrent::TICK),
            groups: Mutex::new(HashMap::new()),
            spaces: Mutex::new(HashMap::new()),
            uplinks: RwLock::default(),
            i2p: std::sync::OnceLock::new(),
            planner: Mutex::default(),
            own_ways: OwnWays::default(),
            routes: watch::Sender::new(None),
            ours: Arc::default(),
            lsd_cookie: format!("{:08x}", rand::random::<u32>()),
            encryption: Arc::new(Mutex::new(config.encryption)),
            peer_proxy: Arc::default(),
            webrtc: Mutex::new(config.webrtc.clone()),
            meeting: crate::webrtc::Budget::new(),
            config,
            memory,
            disk: crate::disk::DiskPool::new()?,
            open_files,
            filter,
            proxy: Mutex::new(None),
            forced: tokio::sync::watch::channel(false).0,
            next_key: AtomicU64::new(1),
            torrents: Mutex::new(HashMap::new()),
            ssl_hashes: AtomicUsize::new(0),
            skeys: Mutex::new(apitorrent_mse::SkeyTable::new()),
            pieces: tokio::sync::broadcast::channel(PIECE_EVENTS).0,
            files: tokio::sync::broadcast::channel(PIECE_EVENTS).0,
        });
        shared.make_i2p()?;
        let networks = shared.config.networks.clone();
        let planned = {
            let shared = shared.clone();
            tokio::task::spawn_blocking(move || shared.replan(Some(networks)))
        };
        for uplink in planned.await.map_err(io::Error::other)?? {
            let opened = online::open_first(&shared, &uplink).await?;
            tokio::spawn(online::follow(Arc::downgrade(&shared), uplink, opened));
        }
        if shared.config.dht.is_some() {
            tokio::spawn(dht_announcer(Arc::downgrade(&shared)));
        }
        tokio::spawn(networks::watch(Arc::downgrade(&shared)));
        crate::i2p::start(&shared);
        Ok(Self {
            shared,
            port_checks: Arc::default(),
        })
    }

    /// Use other network interfaces: the server's, and each space's of its own. In force when
    /// it returns: connections over an interface that is no longer used are gone. Reads the
    /// system's tables.
    pub fn set_networks(&self, networks: Networks) -> io::Result<()> {
        for uplink in self.shared.replan(Some(networks))? {
            tokio::spawn(online::follow(Arc::downgrade(&self.shared), uplink, None));
        }
        Ok(())
    }

    /// Use another I2P router, or none. What was open over the one before is closed.
    pub fn set_i2p(&self, mut config: Option<I2pConfig>) {
        if let Some((proxy, way)) = config.as_mut().and_then(|c| c.proxy.as_mut())
            && let Some(health) = self.shared.health_of(proxy, way)
        {
            proxy.health = health;
        }
        self.shared.i2p().configure(config);
    }

    /// The network interface of a [`Way::Own`], as it is now.
    pub fn own_path(&self, way: &Way) -> Option<apitorrent_netif::Path> {
        self.shared.own_ways.of(way).map(|net| net.seen())
    }

    /// The I2P router in use.
    pub fn i2p_config(&self) -> Option<I2pConfig> {
        self.shared.i2p().config()
    }

    /// How our I2P addresses are doing.
    pub fn i2p(&self) -> I2pReport {
        self.shared.i2p().report()
    }

    /// Where the server's own requests go, and whether they can: over the first of its network
    /// interfaces that is up. It follows them.
    pub fn net(&self) -> Net {
        self.net_of(None)
    }

    /// [`net`](Self::net) for a space's requests.
    pub fn net_of(&self, space: Option<&str>) -> Net {
        self.shared.route(space).net.clone()
    }

    /// The network interfaces of the server's set (or `space`'s), the main ones first, and how
    /// each is doing.
    pub fn uplinks(&self, space: Option<&str>) -> Vec<UplinkReport> {
        let route = self.shared.route(space);
        let single = route.single.as_ref().map(|u| u.id);
        let is_backup = |u: &Uplink| route.backups.iter().any(|b| b.id == u.id);
        route
            .using
            .iter()
            .filter(|u| !is_backup(u))
            .chain(&route.backups)
            .map(|u| {
                let dht = u.dht().filter(|_| !self.shared.forced());
                let online = u.online();
                UplinkReport {
                    interface: u.interface.clone(),
                    path: u.net.seen(),
                    backup: is_backup(u),
                    in_use: route.allows(u.id, false),
                    problem: online.problem.clone(),
                    peer_port: u.port(),
                    single: single == Some(u.id),
                    port_mapping: online
                        .port_mapper
                        .as_ref()
                        .map(apitorrent_portmap::PortMapper::status),
                    reachability: reachability(u, &online, dht.as_ref()),
                    dht: dht.map(|d| DhtReport {
                        stats: d.stats(),
                        ports: [d.local_addr_v4(), d.local_addr_v6()].map(|a| Some(a?.port())),
                    }),
                }
            })
            .collect()
    }

    /// Why nothing is open although the network is up; `None` when all is well. The session
    /// keeps trying.
    pub fn network_problem(&self) -> Option<Text> {
        self.open_uplinks()
            .iter()
            .find_map(|u| u.online().problem.clone())
    }

    /// Every interface in use.
    fn open_uplinks(&self) -> Vec<Arc<Uplink>> {
        let mut all = self.shared.uplinks();
        all.retain(|u| u.net.is_up());
        all
    }

    /// The peer port, on the first of the server's interfaces that is up. It stays the same
    /// when the network changes.
    pub fn listen_port(&self) -> u16 {
        self.shared.listen_port()
    }

    /// The first peer listen address (IPv4 with the default addresses). While nothing is
    /// open, the unspecified address with the port.
    pub fn listen_addr(&self) -> SocketAddr {
        self.listen_addrs().first().copied().unwrap_or_else(|| {
            SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, self.listen_port()))
        })
    }

    /// Every address the peer port takes TCP connections on.
    pub fn listen_addrs(&self) -> Vec<SocketAddr> {
        let uplinks = self.shared.uplinks();
        uplinks
            .iter()
            .flat_map(|u| u.online().listen.clone())
            .collect()
    }

    /// Every piece any torrent verifies from now on: downloaded, offered, or found in an
    /// adopted file. A receiver that falls behind gets `Lagged` and should look at the
    /// torrents' bitfields instead.
    pub fn piece_events(&self) -> tokio::sync::broadcast::Receiver<crate::torrent::PieceEvent> {
        self.shared.pieces.subscribe()
    }

    /// Every file any torrent completes from now on: each piece holding its bytes is
    /// verified and written, and flushed to disk. Files complete when added aren't
    /// reported. A receiver that falls behind gets `Lagged` and should look at the
    /// torrents' bitfields instead.
    pub fn file_events(&self) -> tokio::sync::broadcast::Receiver<crate::torrent::FileEvent> {
        self.shared.files.subscribe()
    }

    /// The uTP sockets' addresses, one per family and interface; empty when uTP is off.
    pub fn utp_addrs(&self) -> Vec<SocketAddr> {
        let uplinks = self.shared.uplinks();
        uplinks
            .iter()
            .flat_map(|u| u.online().utp.clone())
            .collect()
    }

    /// The router's port forwards on the server's first interface that is up, when port
    /// mapping is on.
    pub fn port_mapping(&self) -> Option<apitorrent_portmap::Status> {
        self.shared
            .main_uplink()?
            .online()
            .port_mapper
            .as_ref()
            .map(apitorrent_portmap::PortMapper::status)
    }

    /// Whether peers on the internet can connect to us, from what has happened so far, and
    /// what our public address is (see [`crate::reachability`]), on the server's first
    /// interface that is up. [`uplinks`](Self::uplinks) has every one's.
    pub fn reachability(&self) -> ReachabilityReport {
        let uplink = self.shared.main_uplink().expect("the session has started");
        let dht = uplink.dht();
        let online = uplink.online();
        reachability(&uplink, &online, dht.as_ref())
    }

    /// Ask `checker` to connect back to the TCP peer port on each interface of the server's set
    /// (or `space`'s) that is up, once for each family it listens on, and keep the answers as
    /// evidence (see [`crate::port_check`]). Per family (IPv4 first): whether it got through,
    /// or why there's no answer; `None` where we don't listen.
    pub async fn check_port(
        &self,
        checker: crate::port_check::PortChecker,
        space: Option<&str>,
    ) -> Result<Vec<PortAnswers>, crate::port_check::PortCheckError> {
        use crate::port_check::PortCheckError;
        if self.shared.forced() {
            return Err(PortCheckError::ForceProxy);
        }
        let listening: Vec<(Arc<Uplink>, [bool; 2])> = self
            .shared
            .route(space)
            .using
            .iter()
            .map(|u| (u.clone(), families(&u.online().listen)))
            .filter(|(_, f)| f.contains(&true))
            .collect();
        if listening.is_empty() {
            return Err(PortCheckError::NotListening);
        }
        self.port_checks
            .take(checker, std::time::Instant::now())
            .map_err(|wait| PortCheckError::TooSoon {
                checker,
                secs: wait.as_secs().max(1),
            })?;
        let name = &self.shared.config.client_name;
        let ask = |uplink: Arc<Uplink>, listens: bool, family: usize| async move {
            if !listens {
                return None;
            }
            let port = uplink.port();
            let answer = crate::port_check::check(&uplink.net, checker, port, family, name).await;
            match &answer {
                Ok(open) => {
                    uplink
                        .reach
                        .checked(family, checker, *open, std::time::Instant::now());
                }
                Err(e) => {
                    tracing::info!(checker = checker.host(), family, error = %e, "port check failed");
                }
            }
            Some(answer)
        };
        let each = listening.into_iter().map(|(u, listens)| async move {
            let (v4, v6) =
                tokio::join!(ask(u.clone(), listens[0], 0), ask(u.clone(), listens[1], 1));
            PortAnswers {
                interface: u.interface.clone(),
                families: [v4, v6],
            }
        });
        Ok(futures_util::future::join_all(each).await)
    }

    /// Go off the network, before the program ends: remove the router's port forwards, and close
    /// what is bound to a network interface. Nothing opens there again.
    ///
    /// Linux answers a datagram for a port that nobody has any more over whatever interface it
    /// likes, quoting it, so the ordinary network would see who we talked to and what they said. So
    /// on Linux this waits a moment, while the sockets take what is still on its way.
    pub async fn stop(&self) {
        self.stop_port_mapping().await;
        let shared = self.shared.clone();
        let stopping = tokio::task::spawn_blocking(move || shared.stop_networks()).await;
        if stopping.unwrap_or(true) && cfg!(target_os = "linux") {
            tokio::time::sleep(LAST_ANSWERS).await;
        }
    }

    async fn stop_port_mapping(&self) {
        let mappers = self.shared.uplinks();
        let mappers = mappers.iter().map(|u| u.online().port_mapper.take());
        let mappers: Vec<_> = mappers.flatten().collect();
        futures_util::future::join_all(
            mappers
                .into_iter()
                .map(apitorrent_portmap::PortMapper::stop),
        )
        .await;
    }

    /// The LSD socket's address, when LSD is on.
    pub fn lsd_addr(&self) -> Option<SocketAddr> {
        self.shared.main_uplink()?.online().lsd
    }

    /// The peer id of the server's torrents that keep to one address. With one interface,
    /// every torrent's.
    pub fn peer_id(&self) -> PeerId {
        self.shared.route(None).identity.peer_id
    }

    /// Bytes set aside right now for the pieces being downloaded, across all torrents.
    pub fn memory_used(&self) -> u64 {
        self.shared.memory.used()
    }

    /// Heap memory the session holds outside its torrents.
    pub async fn heap(&self) -> SessionHeap {
        let (mut utp, mut dht) = (0, None);
        for uplink in self.shared.uplinks() {
            for s in uplink.dialer.sockets() {
                utp += s.heap_bytes().await;
            }
            if let Some(d) = uplink.dht() {
                dht = Some(dht.unwrap_or(0) + d.stats().heap_bytes);
            }
        }
        SessionHeap {
            utp,
            filter: self.shared.filter.heap_bytes(),
            dht,
        }
    }

    /// Ban an address by hand. Its connections close within a second.
    pub fn ban(&self, host: &PeerHost) -> std::time::Duration {
        self.shared.filter.ban(host, BanReason::Manual)
    }

    pub fn unban(&self, host: &PeerHost) -> bool {
        self.shared.filter.unban(host)
    }

    /// Addresses banned right now.
    pub fn bans(&self) -> Vec<BanInfo> {
        self.shared.filter.bans()
    }

    /// Replace the IP blocklist from `source`; an empty one removes it. Connections from
    /// listed addresses close within a second.
    pub fn set_blocklist(&self, source: BlocklistSource, list: Blocklist) {
        self.shared.filter.set_blocklist(source, list);
    }

    /// The number of ranges in the blocklist from `source`.
    pub fn blocklist_len(&self, source: &BlocklistSource) -> usize {
        self.shared.filter.blocklist_len(source)
    }

    /// Change the session-wide rates (bytes per second, 0 unlimited).
    pub fn set_rate_limits(&self, download: u64, upload: u64) {
        self.shared.download.set_rate(download);
        self.shared.upload.set_rate(upload);
    }

    /// Change the connection limits (0 unlimited). Existing connections are kept; new
    /// ones wait for room.
    pub fn set_connection_limits(
        &self,
        max_connections: usize,
        max_half_open: usize,
        connect_rate: u64,
    ) {
        self.shared.connections.set_limit(max_connections);
        self.shared.half_open.set_limit(max_half_open);
        self.shared.connect_rate.set_rate(connect_rate);
    }

    /// Change [`SessionConfig::max_open_files`]. Past the new limit, the files used
    /// longest ago close at once.
    pub fn set_max_open_files(&self, max_open_files: usize) {
        self.shared
            .open_files
            .set_capacity(open_file_budget(max_open_files));
    }

    /// Bytes to leave free on a disk where torrents reserve space (see
    /// [`AddTorrent::reserve_space`]). 0 is no floor.
    pub fn set_min_free_space(&self, bytes: u64) {
        self.shared.open_files.reserves.set_floor(bytes);
    }

    /// Use a proxy, or stop using one (`None`). New connections follow the change at once;
    /// open ones keep the path they have.
    ///
    /// Force proxy also closes the listen socket, shuts the DHT down, stops LSD, removes
    /// the router's port forwards, and refuses incoming uTP connections. Those can't start
    /// again while the session runs: turning force proxy off brings them back on the next
    /// start.
    ///
    /// The connection to the I2P router has its own settings, proxy included (see
    /// [`I2pConfig::proxy`]), and doesn't follow this.
    pub fn set_proxy(&self, settings: Option<ProxySettings>) -> io::Result<()> {
        let shared = &self.shared;
        let settings = settings.map(|mut new| {
            if let Some(health) = shared.health_of(&new.proxy, &new.way) {
                new.proxy.health = health;
            }
            new.proxy.way = shared.own_ways.of(&new.way);
            new
        });
        let peers = settings
            .as_ref()
            .filter(|p| p.for_peers())
            .map(|p| p.proxy.clone());
        let trackers = settings
            .as_ref()
            .filter(|p| p.for_trackers())
            .map(|p| p.proxy.clone());
        let uplinks = shared.uplinks();
        let mut clients = Vec::new();
        for u in &uplinks {
            clients.push(web_seed_http(
                &u.net,
                &shared.config.client_name,
                peers.clone(),
            )?);
            u.tracker
                .set_proxy(trackers.clone())
                .map_err(io::Error::other)?;
        }
        for (u, http) in uplinks.iter().zip(clients) {
            u.set_http(http);
        }
        *shared
            .peer_proxy
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = peers.map(Arc::new);
        let force = settings.as_ref().is_some_and(|p| p.force);
        if force && !shared.forced() {
            shared.forced.send_replace(true);
            for uplink in &uplinks {
                let (dht, mapper) = {
                    let mut online = uplink.online();
                    (online.dht.take(), online.port_mapper.take())
                };
                if let Some(dht) = dht {
                    tokio::spawn(async move { dht.shutdown().await });
                }
                // Asking the router for forwards goes around the proxy, and nothing can come
                // in.
                if let Some(m) = mapper {
                    tokio::spawn(m.stop());
                }
            }
            tracing::info!(
                "force proxy: incoming connections, DHT, LSD, uTP and port forwarding are off"
            );
        } else if !force && shared.forced() {
            tracing::info!(
                "force proxy is off: incoming connections, DHT, LSD, uTP and port forwarding come back on the \
                 next start"
            );
        }
        *shared.proxy.lock().expect("proxy settings poisoned") = settings;
        self.follow_webrtc()
    }

    /// Meet peers in web browsers, or don't. They come from WebSocket trackers (`wss://`), and
    /// connect over WebRTC, on the UDP side of the peer port. In force when it returns:
    /// turned off, those connections are gone.
    ///
    /// WebRTC can't go through a proxy, so while one is set it is off, whatever this says (see
    /// [`webrtc_active`](Self::webrtc_active)).
    pub fn set_webrtc(&self, settings: WebRtc) -> io::Result<()> {
        *self
            .shared
            .webrtc
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = settings;
        self.follow_webrtc()
    }

    fn follow_webrtc(&self) -> io::Result<()> {
        for uplink in self.shared.follow_webrtc()? {
            tokio::spawn(online::follow(Arc::downgrade(&self.shared), uplink, None));
        }
        Ok(())
    }

    /// The WebRTC settings, as last set.
    pub fn webrtc(&self) -> WebRtc {
        self.shared.webrtc_settings()
    }

    /// Whether peers may be met over WebRTC now.
    pub fn webrtc_active(&self) -> bool {
        self.shared.webrtc()
    }

    /// The proxy settings, as last set.
    pub fn proxy(&self) -> Option<ProxySettings> {
        self.shared
            .proxy
            .lock()
            .expect("proxy settings poisoned")
            .clone()
    }

    /// Whether force proxy has turned off incoming connections, the DHT and LSD in this
    /// session (they stay off until a restart, even after force proxy is turned off).
    pub fn forced(&self) -> bool {
        self.shared.forced()
    }

    /// Change the encryption policy. New connections use it; open ones keep theirs.
    pub fn set_encryption(&self, policy: apitorrent_mse::Policy) {
        *self
            .shared
            .encryption
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = policy;
    }

    /// The encryption policy new connections use.
    pub fn encryption(&self) -> apitorrent_mse::Policy {
        *self
            .shared
            .encryption
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The session-wide memory budget for piece data.
    pub fn memory_limit(&self) -> u64 {
        self.shared.config.memory_limit
    }

    /// Peer connections whose handshake has finished, across all torrents.
    pub fn connections(&self) -> usize {
        self.shared.established.used()
    }

    /// Connection slots in use across all torrents: open connections plus ones still
    /// connecting, outgoing or incoming. This is what [`Self::max_connections`] limits.
    pub fn connection_slots(&self) -> usize {
        self.shared.connections.used()
    }

    /// Maximum connection slots across all torrents (0 is unlimited).
    pub fn max_connections(&self) -> usize {
        self.shared.connections.limit()
    }

    /// Outgoing peer connection attempts in progress right now.
    pub fn half_open(&self) -> usize {
        self.shared.half_open.used()
    }

    /// Maximum outgoing peer connection attempts at once (0 is unlimited).
    pub fn max_half_open(&self) -> usize {
        self.shared.half_open.limit()
    }

    /// New outgoing connection attempts allowed per second (0 is unlimited).
    pub fn connect_rate(&self) -> u64 {
        self.shared.connect_rate.rate()
    }

    /// One space's connections: finished handshakes, slots in use (those plus ones still
    /// connecting) and its slot limit (0 is no limit of its own).
    pub fn space_connections(&self, name: &str) -> SpaceConnections {
        self.shared
            .spaces
            .lock()
            .expect("spaces poisoned")
            .get(name)
            .map_or_else(SpaceConnections::default, |g| SpaceConnections {
                established: g.established.used(),
                slots: g.connections.used(),
                limit: g.connections.limit(),
            })
    }

    /// Bytes of torrents' data a space downloaded and uploaded since the session started, or
    /// since the space was added if that was later. Protocol overhead isn't counted.
    pub fn space_transferred(&self, name: &str) -> (u64, u64) {
        self.shared
            .spaces
            .lock()
            .expect("spaces poisoned")
            .get(name)
            .map_or((0, 0), |g| g.transferred())
    }

    /// Whether uTP sockets are active for peer connections.
    pub fn utp_enabled(&self) -> bool {
        !self.utp_addrs().is_empty() && !self.shared.forced()
    }

    /// Create a group, or change its limits. Torrents join with
    /// [`TorrentHandle::set_group`] or [`AddTorrent::group`].
    pub fn set_group(&self, name: &str, limits: GroupLimits) {
        let mut groups = self.shared.groups.lock().expect("groups poisoned");
        match groups.get(name) {
            Some(g) => g.set(limits),
            None => {
                groups.insert(name.to_owned(), Group::new(limits));
            }
        }
    }

    /// Remove a group. Its torrents keep its limits until they leave it.
    pub fn remove_group(&self, name: &str) -> bool {
        self.shared
            .groups
            .lock()
            .expect("groups poisoned")
            .remove(name)
            .is_some()
    }

    /// Create a space's limits, or change them. Every entry of the space draws from them
    /// (see [`crate::EntryParams::space`]), across all of its torrents.
    pub fn set_space(&self, name: &str, limits: GroupLimits) {
        let mut spaces = self.shared.spaces.lock().expect("spaces poisoned");
        match spaces.get(name) {
            Some(g) => g.set(limits),
            None => {
                spaces.insert(name.to_owned(), Group::new(limits));
            }
        }
    }

    /// Remove a space's limits. Entries already in it keep them until they go.
    pub fn remove_space(&self, name: &str) -> bool {
        self.shared
            .spaces
            .lock()
            .expect("spaces poisoned")
            .remove(name)
            .is_some()
    }

    /// The limits for a download that isn't a torrent: the session's, its space's, a group's,
    /// and its own. It draws from the same buckets as the torrents there.
    pub fn download_throttle(
        &self,
        space: Option<&str>,
        group: Option<&str>,
        limits: TorrentLimits,
    ) -> Throttle {
        let space = space.and_then(|name| {
            let spaces = self.shared.spaces.lock().expect("spaces poisoned");
            spaces.get(name).cloned()
        });
        Throttle::new(
            self.shared.download.clone(),
            self.shared.upload.clone(),
            space,
            group.and_then(|name| self.group(name)),
            limits,
        )
    }

    /// A group's limits, to put a download in it (see [`Throttle::set_group`]).
    pub fn group(&self, name: &str) -> Option<Arc<Group>> {
        self.shared.group(name)
    }

    pub fn groups(&self) -> Vec<(String, GroupLimits)> {
        let mut out: Vec<(String, GroupLimits)> = self
            .shared
            .groups
            .lock()
            .expect("groups poisoned")
            .iter()
            .map(|(n, g)| (n.clone(), g.limits()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Start fetching the info dictionary for a magnet link (BEP 9). The peers in the link
    /// (`x.pe`) and its trackers are used; more can be added to the returned fetch. `space` is
    /// the one it is for, whose network interfaces it uses. `via`: the networks to find it on.
    pub fn fetch_metadata(
        &self,
        magnet: &apitorrent_metainfo::Magnet,
        space: Option<&str>,
        via: Via,
    ) -> crate::metadata::MetadataFetch {
        let peers = magnet
            .peers
            .iter()
            .filter_map(|p| p.parse::<PeerAddr>().ok())
            .collect();
        crate::metadata::start(
            self.shared.clone(),
            space,
            via,
            magnet.info_hashes,
            &magnet.trackers,
            peers,
        )
    }

    /// The DHT's state on the server's first interface that is up, to save and pass back in
    /// [`SessionConfig::dht`] next time.
    pub async fn dht_state(&self) -> Option<Vec<u8>> {
        let uplink = self.shared.main_uplink()?;
        match uplink.dht() {
            Some(dht) => dht.export_state().await.ok(),
            None => uplink.saved_dht(),
        }
    }

    /// The DHT's IPv4 socket address, when it runs.
    pub fn dht_addr(&self) -> Option<SocketAddr> {
        let dht = self.shared.main_uplink()?.dht()?;
        dht.local_addr_v4().or_else(|| dht.local_addr_v6())
    }

    /// Whether this session was set up with a DHT. It may still not run: under force
    /// proxy, or while the network is down.
    pub fn dht_enabled(&self) -> bool {
        self.shared.config.dht.is_some()
    }

    /// Whether connections to and from `host` are refused.
    pub fn is_blocked(&self, host: &PeerHost) -> bool {
        self.shared.filter.is_blocked(host)
    }

    /// The same, with why.
    pub fn blocked(&self, host: &PeerHost) -> Option<crate::ban::Blocked> {
        self.shared.filter.blocked(host)
    }

    pub fn add_torrent(&self, params: AddTorrent) -> Result<TorrentHandle, AddError> {
        let hashes = params.torrent.info.info_hashes();
        {
            let map = self.shared.torrents.lock().expect("torrent map poisoned");
            let taken = hashes.get_v1().is_some_and(|h| map.contains_key(&h))
                || hashes
                    .get_v2()
                    .is_some_and(|h| map.contains_key(&h.truncated()));
            if taken {
                return Err(AddError::Duplicate);
            }
        }
        let private = params.torrent.info.private;
        let ssl = params.torrent.info.ssl_cert.is_some();
        let claims = Claims::default();
        let (handle, keys) = TorrentActor::spawn(params, self.shared.clone(), claims.clone());
        let mut map = self.shared.torrents.lock().expect("torrent map poisoned");
        let mut skeys = self.shared.skeys.lock().expect("skey table poisoned");
        for key in keys {
            map.insert(
                key,
                Registered {
                    tx: handle.tx.clone(),
                    private,
                    ssl,
                    claims: claims.clone(),
                },
            );
            skeys.insert(key);
            if ssl {
                self.shared.ssl_hashes.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(handle)
    }
}

/// The crate version as four peer-id digits: `0.1.0` → `0100`.
pub(crate) fn version_digits() -> [u8; 4] {
    let mut out = [b'0'; 4];
    let parts = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ];
    for (slot, part) in out.iter_mut().zip(parts) {
        let n: u32 = part.parse().unwrap_or(0);
        *slot = char::from_digit(n.min(35), 36).map_or(b'0', |c| {
            u8::try_from(c.to_ascii_uppercase()).unwrap_or(b'0')
        });
    }
    out
}

/// The port of the DHT's IPv4 socket, or its IPv6 one.
pub(crate) fn dht_port(dht: &apitorrent_dht::Dht) -> Option<u16> {
    dht.local_addr_v4()
        .or_else(|| dht.local_addr_v6())
        .map(|a| a.port())
}

/// Wait until force proxy turns off what can't go through the proxy (or the session is
/// gone).
pub(crate) async fn until_forced(forced: &mut tokio::sync::watch::Receiver<bool>) {
    // The guard `wait_for` returns isn't `Send`; drop it here, not across an await.
    let _ = forced.wait_for(|f| *f).await.map(|_| ());
}

/// The way a connection came in: the uplink, and its network's generation.
#[derive(Debug, Clone)]
pub(crate) struct CameIn {
    pub(crate) uplink: Arc<Uplink>,
    pub(crate) generation: u64,
}

/// Accept peers on a listener of an uplink's.
pub(crate) async fn accept_loop(listener: TcpListener, way: CameIn, shared: Arc<Shared>) {
    let net = way.uplink.net.clone();
    let mut forced = shared.forced.subscribe();
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            // Force proxy: no incoming connections. Dropping the listener closes the port.
            () = until_forced(&mut forced) => {
                tracing::debug!("listener closed: force proxy");
                return;
            }
        };
        match accepted {
            Ok((stream, addr)) => {
                if shared.filter.is_blocked(&addr.ip().into()) {
                    tracing::debug!(%addr, "refused a blocked peer");
                    continue;
                }
                if let Err(e) = net.accepted(&stream) {
                    tracing::debug!(%addr, error = %e, "refused a peer: the network changed");
                    continue;
                }
                let _ = stream.set_nodelay(true);
                // We dialed our own address (trackers sometimes list us): it proves nothing
                // about the way in from outside.
                let from_self = stream.local_addr().is_ok_and(|l| l.ip() == addr.ip());
                let stream = apitorrent_netif::Connection::new(&net, stream);
                tokio::spawn(route_incoming(
                    Arrival {
                        stream: Box::new(stream),
                        transport: Transport::Tcp,
                        addr: addr.into(),
                        from_self,
                        way: way.clone(),
                    },
                    shared.clone(),
                ));
            }
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// Which families sockets bound to `addrs` take connections on: IPv4, IPv6. Every IPv6
/// socket on the peer port is IPv6-only (see [`bind_tcp`]).
fn families(addrs: &[SocketAddr]) -> [bool; 2] {
    [
        addrs.iter().any(SocketAddr::is_ipv4),
        addrs.iter().any(SocketAddr::is_ipv6),
    ]
}

/// A TCP listener on `addr`. An IPv6 one is IPv6-only, the same on every OS (Linux defaults
/// to dual-stack), so an IPv4 listener can share its port, and IPv4 peers never show up as
/// `::ffff:a.b.c.d`.
fn bind_tcp(net: &Net, addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = peer_socket(net, addr, socket2::Type::STREAM)?;
    socket.set_nonblocking(true)?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
}

/// A socket bound to `addr` the way the peer port binds it: an IPv6 one IPv6-only.
fn peer_socket(net: &Net, addr: SocketAddr, kind: socket2::Type) -> io::Result<socket2::Socket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let protocol = if kind == Type::STREAM {
        Protocol::TCP
    } else {
        Protocol::UDP
    };
    let socket = Socket::new(Domain::for_address(addr), kind, Some(protocol))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    // As tokio's `TcpListener::bind` does: a restart can take the port back while old
    // connections sit in TIME_WAIT. (On Windows the option means something else.)
    #[cfg(not(windows))]
    if kind == Type::STREAM {
        socket.set_reuse_address(true)?;
    }
    net.pin(&socket, addr.is_ipv6())?;
    socket.bind(&addr.into())?;
    Ok(socket)
}

/// Whether the peer port can bind `port` on every one of `ips` right now: TCP, and UDP as
/// well when `utp` is set, the way [`Session::start`] binds it. An address this host can't
/// listen on at all (no IPv6, say) doesn't count against the port.
pub fn peer_port_free(ips: &[std::net::IpAddr], port: u16, utp: bool) -> bool {
    let mut held = Vec::new();
    for &ip in ips {
        let addr = SocketAddr::new(ip, port);
        let kinds: &[socket2::Type] = if utp {
            &[socket2::Type::STREAM, socket2::Type::DGRAM]
        } else {
            &[socket2::Type::STREAM]
        };
        for &kind in kinds {
            match peer_socket(&Net::unbound(), addr, kind) {
                Ok(s) => held.push(s),
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => return false,
                // Windows refuses ports in its excluded ranges (Hyper-V reserves some) as
                // access denied.
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return false,
                Err(_) => {}
            }
        }
    }
    !held.is_empty()
}

/// The peer port's sockets: TCP listeners, and uTP sockets on the same addresses.
/// Heap memory the session holds outside its torrents (see [`Session::heap`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionHeap {
    /// The uTP sockets' connections: their send, receive and reorder buffers. A uTP
    /// connection's buffers are counted here rather than with its torrent.
    pub utp: u64,
    /// Bans and blocklists.
    pub filter: u64,
    /// The DHT's routing tables, stored peers and lookups, while it runs.
    pub dht: Option<u64>,
}

pub(crate) type PeerSockets = (Vec<TcpListener>, Vec<apitorrent_utp::UtpSocket>);

/// Why binding the peer port failed.
enum BindError {
    /// The port is taken on one of the addresses: worth another try with another port.
    Taken(SocketAddr, io::Error),
    Failed(io::Error),
}

/// Check the configured listen addresses: at least one, all on one port.
fn check_listen(listen: &[SocketAddr]) -> io::Result<()> {
    let Some(first) = listen.first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            text!("no address to listen for peers on"),
        ));
    };
    if listen.iter().any(|a| a.port() != first.port()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            text!(
                "the peer listen addresses must all have the same port: {listen}",
                listen = format!("{listen:?}")
            ),
        ));
    }
    Ok(())
}

/// Bind the peer port on every listen address, or on the network interface the session is
/// bound to: TCP, and the same port on UDP for uTP when it is on. While no port is chosen
/// (the configured one is 0), keep trying ports until one is free on all of them, TCP and
/// UDP, so they all match (peers reach uTP on the port they learn for TCP). A fixed port
/// whose UDP side is taken by another program runs without uTP there. Taken by another uplink
/// of ours, which may be closing just now, it is an error, and tried again.
///
/// "Any interface" and a single one can't share a port on every system. When another uplink of
/// ours keeps the port that way, this one gets a free one, until the port is free again
/// (`Shared::replan`).
pub(crate) fn bind_peer_port(shared: &Shared, uplink: &Uplink) -> io::Result<PeerSockets> {
    uplink.set_holds_port(true);
    let error = match bind_port(shared, uplink, uplink.port()) {
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => e,
        done => return done,
    };
    let ours = |o: &Arc<Uplink>| {
        o.id != uplink.id
            && o.port() == uplink.port()
            && !o.online().listen.is_empty()
            && (o.interface.is_none() || uplink.interface.is_none())
            && o.net.is_up()
    };
    // A change of sets in progress may be about to close it.
    let kept = {
        let _settled = shared
            .planner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        shared.uplinks().iter().any(ours)
    };
    if kept {
        bind_port(shared, uplink, 0)
    } else {
        Err(error)
    }
}

fn bind_port(shared: &Shared, uplink: &Uplink, port: u16) -> io::Result<PeerSockets> {
    const ATTEMPTS: usize = 20;
    let (config, net) = (&shared.config, &uplink.net);
    let wanted: Vec<SocketAddr> = config
        .listen
        .iter()
        .map(|a| SocketAddr::new(a.ip(), port))
        .collect();
    let listen = net.listen_on(&wanted)?;
    if listen.is_empty() {
        tracing::warn!(
            ?wanted,
            "not listening for peers: the network interface has none of these addresses"
        );
        return Ok((Vec::new(), Vec::new()));
    }
    // Looked at before binding: it may let go of the port in between.
    let ours = |o: &Arc<Uplink>| o.id != uplink.id && o.port() == port && o.holds_port();
    let ours = port != 0 && shared.uplinks().iter().any(ours);
    let mut attempt = 0;
    loop {
        attempt += 1;
        let retry = port == 0 && attempt < ATTEMPTS;
        match try_bind_peer_port(config, net, &listen, retry || ours) {
            Ok(sockets) => return Ok(sockets),
            Err(BindError::Taken(addr, e)) if retry => {
                tracing::debug!(%addr, error = %e, "port taken, trying another");
            }
            Err(BindError::Taken(_, e) | BindError::Failed(e)) => return Err(e),
        }
    }
}

/// One try of [`bind_peer_port`]. `need_udp`: a port taken on UDP is an error, rather than
/// running without uTP there.
fn try_bind_peer_port(
    config: &SessionConfig,
    net: &Net,
    listen: &[SocketAddr],
    need_udp: bool,
) -> Result<PeerSockets, BindError> {
    let mut port = listen.first().map_or(0, SocketAddr::port);
    let mut tcp = Vec::new();
    let mut failed = None;
    for addr in listen {
        let addr = SocketAddr::new(addr.ip(), port);
        match bind_tcp(net, addr) {
            Ok(listener) => {
                if port == 0 {
                    port = listener.local_addr().map_err(BindError::Failed)?.port();
                }
                tcp.push(listener);
            }
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                return Err(BindError::Taken(addr, e));
            }
            Err(e) => {
                tracing::warn!(%addr, error = %e, "not listening for peers on this address");
                failed = Some(e);
            }
        }
    }
    if tcp.is_empty() {
        return Err(BindError::Failed(failed.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, text!("no peer listen address"))
        })));
    }
    let mut utp = Vec::new();
    if config.utp {
        let utp_config = apitorrent_utp::Config {
            connect_timeout: config.utp_connect_timeout,
            ack_every: config.utp_ack_every,
            ..apitorrent_utp::Config::default()
        };
        for listener in &tcp {
            let addr = listener.local_addr().map_err(BindError::Failed)?;
            match apitorrent_utp::UtpSocket::bind_on(net, addr, utp_config) {
                Ok(socket) => utp.push(socket),
                Err(e) if need_udp => return Err(BindError::Taken(addr, e)),
                Err(e) => tracing::warn!(%addr, error = %e, "uTP is off here: could not bind"),
            }
        }
    }
    Ok((tcp, utp))
}

pub(crate) async fn utp_accept_loop(
    socket: apitorrent_utp::UtpSocket,
    way: CameIn,
    shared: Arc<Shared>,
) {
    loop {
        match socket.accept().await {
            Ok((stream, addr)) => {
                if shared.filter.is_blocked(&addr.ip().into()) {
                    tracing::debug!(%addr, "refused a blocked peer");
                    continue;
                }
                // Connections already open keep the socket; under force proxy new ones are
                // dropped as they arrive, until the next start.
                if shared.forced() {
                    tracing::debug!(%addr, "refused an incoming uTP peer: force proxy");
                    continue;
                }
                tokio::spawn(route_incoming(
                    Arrival {
                        stream: Box::new(stream),
                        transport: Transport::Utp,
                        addr: addr.into(),
                        from_self: false,
                        way: way.clone(),
                    },
                    shared.clone(),
                ));
            }
            // The socket only fails like this once it has shut down.
            Err(e) => {
                tracing::debug!(error = %e, "uTP accept stopped");
                return;
            }
        }
    }
}

/// Finds a torrent for an incoming encrypted connection.
struct SkeyIndex(Arc<Shared>, Arc<Uplink>);

impl apitorrent_mse::SkeyLookup for SkeyIndex {
    fn lookup(&self, req2: &[u8; 20]) -> Option<Sha1Hash> {
        // A statement of its own, so the table is free again before the torrent map is locked:
        // adding and removing a torrent lock them the other way around.
        let hash = self
            .0
            .skeys
            .lock()
            .expect("skey table poisoned")
            .lookup(req2)?;
        // Answering for a torrent that isn't used here would tell that it exists.
        self.0
            .reached_on(&self.1, &hash, false)
            .is_some()
            .then_some(hash)
    }
}

/// A connection a peer opened to us.
pub(crate) struct Arrival {
    pub stream: peer::BoxIo,
    pub transport: Transport,
    pub addr: PeerAddr,
    /// It comes from one of this machine's own addresses.
    pub from_self: bool,
    /// The network it came over.
    pub way: CameIn,
}

/// Run the TLS or encryption handshake if the peer starts one, read its BitTorrent handshake,
/// and hand the connection to the torrent it names.
pub(crate) async fn route_incoming(arrival: Arrival, shared: Arc<Shared>) {
    let (net, generation) = (arrival.way.uplink.net.clone(), arrival.way.generation);
    let addr = arrival.addr.clone();
    let route = read_incoming(arrival, shared);
    if net.hold_from(generation, route).await.is_err() {
        tracing::debug!(%addr, "incoming connection dropped: the network changed");
    }
}

async fn read_incoming(arrival: Arrival, shared: Arc<Shared>) {
    let Arrival {
        stream,
        transport,
        addr,
        from_self,
        way,
    } = arrival;
    let policy = way.uplink.dialer.encryption();
    let patience = transport.handshake_timeout();
    let (stream, is_tls) = if shared.ssl_hashes.load(Ordering::Relaxed) == 0 {
        (stream, false)
    } else {
        match ssl::sniff(stream, patience).await {
            Ok(looked) => looked,
            Err(e) => {
                tracing::debug!(%addr, error = %e, "incoming connection rejected");
                return;
            }
        }
    };
    let mut tls: Option<Arc<Tls>> = None;
    let (mut stream, link, named): (peer::BoxIo, peer::Link, Option<Sha1Hash>) = if is_tls {
        let find = |hash: &Sha1Hash| shared.tls_on(&way.uplink, hash);
        match ssl::accept(stream, patience, find).await {
            Ok((stream, named, with)) => {
                tls = Some(with);
                let link = peer::Link {
                    transport,
                    encrypted: true,
                    utp: None,
                };
                (stream, link, Some(named))
            }
            Err(reason) => {
                tracing::debug!(%addr, %reason, "incoming connection rejected");
                return;
            }
        }
    } else if policy.accepts_mse() && !transport.encrypts() {
        let config = apitorrent_mse::MseConfig::new(policy);
        match apitorrent_mse::MseStream::accept(
            stream,
            SkeyIndex(shared.clone(), way.uplink.clone()),
            config,
        )
        .await
        {
            Ok(s) => {
                let link = peer::Link {
                    transport,
                    encrypted: s.encryption().is_rc4(),
                    utp: None,
                };
                let named = s.info_hash();
                (Box::new(s), link, named)
            }
            Err(e) => {
                tracing::debug!(%addr, error = %e, "incoming connection rejected");
                return;
            }
        }
    } else {
        let link = peer::Link {
            transport,
            encrypted: transport.encrypts(),
            utp: None,
        };
        (stream, link, None)
    };
    let handshake = match peer::read_handshake(&mut stream, patience).await {
        Ok(h) => h,
        Err(reason) => {
            tracing::debug!(%addr, %reason, "incoming connection rejected");
            return;
        }
    };
    // A peer got all the way here on its own, whichever torrent it asks for.
    if let (false, Some(addr)) = (from_self, addr.socket()) {
        let utp = transport == Transport::Utp;
        way.uplink
            .reach
            .incoming(utp, addr, std::time::Instant::now());
    }
    let torrent = shared.reached_on(&way.uplink, &handshake.info_hash, is_tls);
    // An encrypted connection already named its torrent; the handshake must agree. A TLS one
    // may have named a hybrid torrent by its other hash.
    let agrees = |named: Sha1Hash| {
        let other = || shared.reached_on(&way.uplink, &named, true);
        named == handshake.info_hash
            || is_tls
                && (torrent.as_ref().zip(other())).is_some_and(|(a, b)| a.tx.same_channel(&b.tx))
    };
    if !named.is_none_or(agrees) {
        tracing::debug!(%addr, "incoming connection rejected: handshake names another torrent");
        return;
    }
    if let Some(torrent) = torrent {
        let _ = torrent
            .tx
            .send(ActorMsg::Incoming(Box::new(Incoming {
                stream,
                handshake,
                link,
                tls,
                addr,
                way,
                met: None,
            })))
            .await;
    }
}

/// How often each public torrent is announced on the DHT.
const DHT_ANNOUNCE_EVERY: std::time::Duration = std::time::Duration::from_mins(15);

/// Announce every public torrent on the DHT (BEP 5) of each interface it uses, when it appears
/// there and every 15 minutes, feeding the peers the lookups find to the torrent. Stops with
/// the session.
async fn dht_announcer(weak: std::sync::Weak<Shared>) {
    let mut last: HashMap<u32, Announced> = HashMap::new();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
        let Some(shared) = weak.upgrade() else { return };
        if shared.forced() {
            return;
        }
        for uplink in shared.uplinks() {
            // None while the network interface is down.
            if let Some(dht) = uplink.dht() {
                let last = last.entry(uplink.id).or_default();
                announce_on_dht(&shared, &uplink, &dht, last);
            }
        }
    }
}

/// When each torrent was last announced on an uplink's DHT.
#[derive(Default)]
struct Announced {
    generation: u64,
    at: HashMap<Sha1Hash, std::time::Instant>,
}

fn announce_on_dht(
    shared: &Arc<Shared>,
    uplink: &Arc<Uplink>,
    dht: &apitorrent_dht::Dht,
    last: &mut Announced,
) {
    use futures_util::StreamExt;
    // On another network we are at another address: announce everything again.
    let generation = uplink.net.generation();
    if std::mem::replace(&mut last.generation, generation) != generation {
        last.at.clear();
    }
    // An announce made while the routing table is empty (just after start) reaches nobody and
    // would wait 15 minutes to be retried. Wait for nodes first.
    let stats = dht.stats();
    let known = stats.ipv4.map_or(0, |t| t.nodes) + stats.ipv6.map_or(0, |t| t.nodes);
    if known == 0 {
        return;
    }
    let now = std::time::Instant::now();
    let public = shared.public_hashes(uplink);
    last.at.retain(|h, _| public.contains(h));
    for hash in public {
        let recent = |t: &std::time::Instant| now.duration_since(*t) < DHT_ANNOUNCE_EVERY;
        if last.at.get(&hash).is_some_and(recent) {
            continue;
        }
        last.at.insert(hash, now);
        let (weak, uplink) = (Arc::downgrade(shared), uplink.clone());
        let mut stream = dht.announce(*hash.as_bytes(), Some(uplink.port()));
        tokio::spawn(async move {
            while let Some(peer) = stream.next().await {
                let Some(shared) = weak.upgrade() else { return };
                shared.discovered(&uplink, &hash, vec![peer]).await;
            }
            // The lookup is over and the announces are sent.
            uplink.reach.announced_on_dht(std::time::Instant::now());
        });
    }
}

/// One of the network interfaces in use (see [`Session::uplinks`]).
#[derive(Debug, Clone)]
pub struct UplinkReport {
    /// `None`: any interface.
    pub interface: Option<String>,
    /// How the interface is, whether it is in use or not.
    pub path: apitorrent_netif::Path,
    pub backup: bool,
    /// Always, for a main one. A backup only while no main one is up.
    pub in_use: bool,
    /// Why nothing is open there although it is up. It is tried again.
    pub problem: Option<Text>,
    pub peer_port: u16,
    /// It is the one for what must come from a single address: private torrents, usually, and
    /// requests that aren't a torrent's.
    pub single: bool,
    pub port_mapping: Option<apitorrent_portmap::Status>,
    pub reachability: ReachabilityReport,
    /// Its DHT node, while that runs.
    pub dht: Option<DhtReport>,
}

/// The DHT node of one interface.
#[derive(Debug, Clone)]
pub struct DhtReport {
    pub stats: apitorrent_dht::DhtStats,
    /// The ports it is on, IPv4 and IPv6.
    pub ports: [Option<u16>; 2],
}

/// What a port check found on one interface (see [`Session::check_port`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortAnswers {
    /// `None`: any interface.
    pub interface: Option<String>,
    /// IPv4, then IPv6.
    pub families: [Option<Result<bool, Text>>; 2],
}

/// Where the peer port is, and how the internet sees it, for WebRTC's offers.
pub(crate) fn port_view(uplink: &Uplink) -> PortView {
    let dht = uplink.dht();
    let online = uplink.online();
    let report = reachability(uplink, &online, dht.as_ref());
    let roamed = uplink.reach.roamed();
    let external = |of: &crate::reachability::FamilyReport, roamed: bool| {
        // The DHT's nodes don't say when they saw us there.
        let recent = of.from_peers.or(of.from_tracker);
        if roamed { recent } else { of.external_ip }
    };
    PortView {
        listen: online.listen.clone(),
        external: [
            external(&report.ipv4, roamed[0]),
            external(&report.ipv6, roamed[1]),
        ],
    }
}

fn reachability(
    uplink: &Uplink,
    online: &online::Online,
    dht: Option<&apitorrent_dht::Dht>,
) -> ReachabilityReport {
    let port = |a: Option<SocketAddr>| a.map(|a| a.port());
    let inputs = crate::reachability::Inputs {
        peer_port: uplink.port(),
        tcp_families: families(&online.listen),
        utp_families: families(&online.utp),
        dht_ports: [
            port(dht.and_then(apitorrent_dht::Dht::local_addr_v4)),
            port(dht.and_then(apitorrent_dht::Dht::local_addr_v6)),
        ],
        dht: dht.map(apitorrent_dht::Dht::stats),
        router_ip: online
            .port_mapper
            .as_ref()
            .and_then(|m| m.status().external_ip),
    };
    uplink.reach.report(&inputs, std::time::Instant::now())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use apitorrent_mse::SkeyLookup as _;

    use super::*;

    /// Adding a torrent locks the torrents and then the keys. An encrypted peer that arrives
    /// meanwhile must not hold the keys while it waits for the torrents, or both wait forever.
    #[tokio::test]
    async fn an_encrypted_peer_and_a_new_torrent_dont_wait_for_each_other() {
        let session = Session::start(SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        })
        .await
        .unwrap();
        let shared = session.shared.clone();
        let hash = Sha1Hash([7; 20]);
        shared.skeys.lock().unwrap().insert(hash);
        let index = SkeyIndex(shared.clone(), shared.main_uplink().unwrap());

        let torrents = shared.torrents.lock().unwrap();
        let (started, starts) = std::sync::mpsc::channel();
        let lookup = std::thread::spawn(move || {
            started.send(()).unwrap();
            index.lookup(&apitorrent_mse::req2(&hash))
        });
        starts.recv().unwrap();
        // Long enough for the lookup to be waiting for the torrents.
        std::thread::sleep(Duration::from_millis(200));
        assert!(!lookup.is_finished(), "it looks at the torrents too");
        let end = Instant::now() + Duration::from_secs(5);
        let free = loop {
            if shared.skeys.try_lock().is_ok() {
                break true;
            }
            if Instant::now() > end {
                break false;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        drop(torrents);
        assert_eq!(lookup.join().unwrap(), None, "no such torrent");
        assert!(free, "the keys were held while waiting for the torrents");
    }
}
