//! The session: our identity on the network, the listen socket, and the set of torrents.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::net::TcpListener;
use tokio::sync::mpsc;

use apitorrent_metainfo::{InfoHashes, Sha1Hash};
use apitorrent_netif::Net;
use apitorrent_proxy::Proxy;
use apitorrent_tracker::{Http, Strict, TrackerClient, TrackerConfig};
use apitorrent_wire::PeerId;

use crate::ban::{BanInfo, BanPolicy, BanReason, Blocklist, BlocklistSource, IpFilter};
use crate::filepool::FilePool;
use crate::limits::{Bucket, Counter, Group, GroupLimits, SpaceConnections};
use crate::online::{self, Online};
use crate::peer;
use crate::reachability::{Reachability, ReachabilityReport};
use crate::torrent::{ActorMsg, AddTorrent, TorrentActor, TorrentHandle};

#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Where to accept peer connections, TCP and (for uTP) UDP: one socket per address, all
    /// on the same port. Port 0 picks a port free on all of them. An address that can't be
    /// bound for a reason other than the port being taken (no IPv6 on this host, say) is
    /// left out with a warning, as long as another one binds.
    pub listen: Vec<SocketAddr>,
    pub max_peers_per_torrent: usize,
    /// The fewest block requests kept outstanding to a peer. Faster peers get more: three
    /// seconds of their rate, up to 500 or what the peer takes (its `reqq`).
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
    /// How long an outgoing uTP connection keeps retrying its SYN before the dialer falls
    /// back to TCP. The default, 5 s, is three tries with uTP's 1 s initial timeout
    /// doubling.
    pub utp_connect_timeout: std::time::Duration,
    /// Message stream encryption for peer connections, both directions.
    pub encryption: apitorrent_mse::Policy,
    /// Forward the peer port (TCP, and UDP for uTP) and the DHT's port on the router, by
    /// NAT-PMP or UPnP. Off unless set.
    pub port_mapping: Option<apitorrent_portmap::Config>,
    /// Where all of the session's traffic goes. Bound to a network interface, the session
    /// listens only there, connects and looks names up only through it, and has nothing
    /// open while it is down. The binding can change while the session runs.
    pub net: Net,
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
            lsd: None,
            dht: None,
            utp: true,
            prefer_utp: true,
            utp_connect_timeout: std::time::Duration::from_secs(5),
            encryption: apitorrent_mse::Policy::default(),
            port_mapping: None,
            net: Net::unbound(),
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

/// How the session uses a proxy (see [`Session::set_proxy`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySettings {
    pub proxy: Proxy,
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
    fn for_peers(&self) -> bool {
        self.peers || self.force
    }

    /// Whether trackers, and the daemon's other requests of their kind, use the proxy.
    pub fn for_trackers(&self) -> bool {
        self.trackers || self.force
    }
}

/// How web seeds are asked.
fn web_seed_client(user_agent: &str) -> Strict<'_> {
    Strict {
        user_agent,
        timeout: std::time::Duration::from_secs(60),
        connect_timeout: std::time::Duration::from_secs(15),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AddError {
    #[error("the torrent is already in the session")]
    Duplicate,
}

/// State shared between the session and its torrents.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) config: SessionConfig,
    /// Our peer id, the same for every torrent.
    pub(crate) peer_id: PeerId,
    pub(crate) tracker: TrackerClient,
    /// Sent with every announce so trackers can recognise us across IP changes.
    pub(crate) announce_key: u32,
    pub(crate) memory: MemoryBudget,
    /// The threads that read the blocks peers ask for.
    pub(crate) disk: crate::disk::DiskPool,
    /// Every torrent's open data files.
    pub(crate) open_files: Arc<FilePool>,
    pub(crate) filter: IpFilter,
    /// For web seeds: verified TLS, no proxies from the environment, and the configured
    /// proxy when peers go through one. Replaced when that changes.
    http: std::sync::RwLock<Http>,
    /// Where everything goes.
    pub(crate) net: Net,
    /// What is open on the network now.
    pub(crate) online: Mutex<Online>,
    /// What the DHT knew when its network last went away.
    saved_dht: Mutex<Option<Vec<u8>>>,
    /// The proxy settings, as last set.
    proxy: Mutex<Option<ProxySettings>>,
    /// Set once force proxy has closed the listener and stopped the DHT and LSD. They
    /// can't start again in this session, so it stays set until a restart.
    pub(crate) forced: tokio::sync::watch::Sender<bool>,
    pub(crate) dialer: Arc<peer::Dialer>,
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
    /// The peer port, kept across networks. 0 until one is chosen.
    listen_port: AtomicU16,
    next_key: AtomicU64,
    torrents: Mutex<HashMap<Sha1Hash, mpsc::Sender<ActorMsg>>>,
    /// The wire info-hashes in `torrents`, by `HASH('req2', info_hash)`: how an incoming
    /// encrypted connection names its torrent.
    skeys: Mutex<apitorrent_mse::SkeyTable>,
    /// Wire info-hashes of torrents that aren't private: the ones LSD and DHT may announce
    /// and find peers for.
    public: Mutex<HashSet<Sha1Hash>>,
    /// Every piece a torrent verifies (see [`Session::piece_events`]).
    pub(crate) pieces: tokio::sync::broadcast::Sender<crate::torrent::PieceEvent>,
    /// Every file a torrent completes (see [`Session::file_events`]).
    pub(crate) files: tokio::sync::broadcast::Sender<crate::torrent::FileEvent>,
    /// Evidence of whether peers on the internet can reach us (see [`Session::reachability`]).
    pub(crate) reach: Arc<Reachability>,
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

    pub(crate) fn listen_port(&self) -> u16 {
        self.listen_port.load(Ordering::Relaxed)
    }

    pub(crate) fn set_listen_port(&self, port: u16) {
        self.listen_port.store(port, Ordering::Relaxed);
    }

    /// The DHT, while it runs.
    pub(crate) fn dht(&self) -> Option<apitorrent_dht::Dht> {
        self.online().dht.clone()
    }

    pub(crate) fn saved_dht(&self) -> Option<Vec<u8>> {
        self.saved_dht.lock().expect("DHT state poisoned").clone()
    }

    pub(crate) fn save_dht(&self, state: Vec<u8>) {
        *self.saved_dht.lock().expect("DHT state poisoned") = Some(state);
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
        let mut public = self.public.lock().expect("public set poisoned");
        let mut skeys = self.skeys.lock().expect("skey table poisoned");
        if let Some(v1) = hashes.get_v1() {
            map.remove(&v1);
            public.remove(&v1);
            skeys.remove(&v1);
        }
        if let Some(v2) = hashes.get_v2() {
            map.remove(&v2.truncated());
            public.remove(&v2.truncated());
            skeys.remove(&v2.truncated());
        }
    }

    /// The web seed HTTP client.
    pub(crate) fn http(&self) -> Http {
        self.http
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether force proxy has turned off incoming connections, the DHT and LSD.
    pub(crate) fn forced(&self) -> bool {
        *self.forced.borrow()
    }

    /// The UDP port our DHT listens on, for PORT messages.
    pub(crate) fn dht_port(&self) -> Option<u16> {
        if self.forced() {
            return None;
        }
        dht_port(&self.dht()?)
    }

    pub(crate) fn public_hashes(&self) -> HashSet<Sha1Hash> {
        self.public.lock().expect("public set poisoned").clone()
    }

    /// Peers found by a discovery service (LSD, DHT) for a wire info-hash. Only public
    /// torrents get them.
    pub(crate) async fn discovered(&self, hash: &Sha1Hash, peers: Vec<SocketAddr>) {
        if !self
            .public
            .lock()
            .expect("public set poisoned")
            .contains(hash)
        {
            return;
        }
        let tx = self
            .torrents
            .lock()
            .expect("torrent map poisoned")
            .get(hash)
            .cloned();
        if let Some(tx) = tx {
            let _ = tx
                .send(ActorMsg::Command(crate::torrent::Command::AddPeers(peers)))
                .await;
        }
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
    /// Bind the listen socket and start accepting peers. Bound to a network interface that is
    /// down (see [`SessionConfig::net`]), it starts with nothing open, and opens once the
    /// interface is up.
    pub async fn start(config: SessionConfig) -> io::Result<Self> {
        check_listen(&config.listen)?;
        let net = config.net.clone();
        let network = net.state();
        let version = version_digits();
        let peer_id = PeerId::azureus(*b"AT", version, rand::random());
        let tracker =
            TrackerClient::on(net.clone(), TrackerConfig::default()).map_err(io::Error::other)?;
        let http = Http::new(net.clone(), web_seed_client(&config.client_name), None)
            .map_err(io::Error::other)?;
        let reach = Arc::new(Reachability::new(std::time::Instant::now()));
        let dialer = Arc::new(peer::Dialer {
            utp: std::sync::RwLock::default(),
            net: net.clone(),
            prefer_utp: config.prefer_utp,
            encryption: std::sync::Mutex::new(config.encryption),
            reach: reach.clone(),
            proxy: std::sync::Mutex::new(None),
        });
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
            public: Mutex::new(HashSet::new()),
            listen_port: AtomicU16::new(config.listen_port()),
            config,
            memory,
            disk: crate::disk::DiskPool::new()?,
            open_files,
            filter,
            http: std::sync::RwLock::new(http),
            proxy: Mutex::new(None),
            forced: tokio::sync::watch::channel(false).0,
            net: net.clone(),
            online: Mutex::default(),
            saved_dht: Mutex::new(None),
            dialer,
            peer_id,
            tracker,
            announce_key: rand::random(),
            next_key: AtomicU64::new(1),
            torrents: Mutex::new(HashMap::new()),
            skeys: Mutex::new(apitorrent_mse::SkeyTable::new()),
            pieces: tokio::sync::broadcast::channel(PIECE_EVENTS).0,
            files: tokio::sync::broadcast::channel(PIECE_EVENTS).0,
            reach,
        });
        let mut opened = Some(network.generation);
        if network.link().is_ok() {
            let opening = async {
                let sockets = bind_peer_port(&shared)?;
                online::open(&shared, network.generation, sockets).await
            };
            match opening.await {
                Ok(()) => {}
                // The user needs the web UI to pick another interface, so start without.
                Err(error) if net.is_bound() => {
                    online::failed(&shared, &error).await;
                    opened = None;
                }
                Err(error) => return Err(error),
            }
        } else {
            tracing::warn!(why = %network.path, "torrent traffic waits for the network interface");
        }
        if shared.config.dht.is_some() {
            tokio::spawn(dht_announcer(Arc::downgrade(&shared)));
        }
        net.watch();
        tokio::spawn(online::follow(Arc::downgrade(&shared), opened));
        Ok(Self {
            shared,
            port_checks: Arc::default(),
        })
    }

    /// Where the session's traffic goes, and whether it can.
    pub fn net(&self) -> &Net {
        &self.shared.net
    }

    /// Why nothing is open although the network is up; `None` when all is well. The session
    /// keeps trying.
    pub fn network_problem(&self) -> Option<String> {
        self.shared.online().problem.clone()
    }

    /// The peer port. It stays the same when the network changes.
    pub fn listen_port(&self) -> u16 {
        self.shared.listen_port()
    }

    /// The first peer listen address (IPv4 with the default addresses). While nothing is
    /// open, the unspecified address with the port.
    pub fn listen_addr(&self) -> SocketAddr {
        let first = self.shared.online().listen.first().copied();
        first.unwrap_or_else(|| {
            SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, self.listen_port()))
        })
    }

    /// Every address the peer port takes TCP connections on.
    pub fn listen_addrs(&self) -> Vec<SocketAddr> {
        self.shared.online().listen.clone()
    }

    /// Which families the TCP listeners take connections on: IPv4, IPv6.
    fn tcp_families(&self) -> [bool; 2] {
        families(&self.listen_addrs())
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

    /// The uTP sockets' addresses, one per family; empty when uTP is off.
    pub fn utp_addrs(&self) -> Vec<SocketAddr> {
        self.shared.online().utp.clone()
    }

    /// The router's port forwards, when port mapping is on.
    pub fn port_mapping(&self) -> Option<apitorrent_portmap::Status> {
        self.shared
            .online()
            .port_mapper
            .as_ref()
            .map(apitorrent_portmap::PortMapper::status)
    }

    /// Whether peers on the internet can connect to us, from what has happened so far, and
    /// what our public address is (see [`crate::reachability`]).
    pub fn reachability(&self) -> ReachabilityReport {
        let dht = self.shared.dht();
        let dht = dht.as_ref();
        let inputs = crate::reachability::Inputs {
            peer_port: self.shared.listen_port(),
            tcp_families: self.tcp_families(),
            utp_families: families(&self.utp_addrs()),
            dht_ports: [
                dht.and_then(apitorrent_dht::Dht::local_addr_v4)
                    .map(|a| a.port()),
                dht.and_then(apitorrent_dht::Dht::local_addr_v6)
                    .map(|a| a.port()),
            ],
            dht: dht.map(apitorrent_dht::Dht::stats),
            router_ip: self.port_mapping().and_then(|p| p.external_ip),
        };
        self.shared.reach.report(&inputs, std::time::Instant::now())
    }

    /// Ask `checker` to connect back to the TCP peer port, once for each family it listens
    /// on, and keep the answers as evidence (see [`crate::port_check`]). Per family (IPv4
    /// first): whether it got through, or why there's no answer; `None` where we don't
    /// listen.
    pub async fn check_port(
        &self,
        checker: crate::port_check::PortChecker,
    ) -> Result<[Option<Result<bool, String>>; 2], crate::port_check::PortCheckError> {
        use crate::port_check::PortCheckError;
        if self.shared.forced() {
            return Err(PortCheckError::ForceProxy);
        }
        let tcp_families = self.tcp_families();
        if !tcp_families.contains(&true) {
            return Err(PortCheckError::NotListening);
        }
        self.port_checks
            .take(checker, std::time::Instant::now())
            .map_err(|wait| PortCheckError::TooSoon {
                checker,
                secs: wait.as_secs().max(1),
            })?;
        let port = self.shared.listen_port();
        let name = &self.shared.config.client_name;
        let ask = |family: usize| async move {
            if !tcp_families[family] {
                return None;
            }
            let net = &self.shared.net;
            let answer = crate::port_check::check(net, checker, port, family, name).await;
            match &answer {
                Ok(open) => {
                    self.shared
                        .reach
                        .checked(family, checker, *open, std::time::Instant::now());
                }
                Err(e) => {
                    tracing::info!(checker = checker.host(), family, error = %e, "port check failed");
                }
            }
            Some(answer)
        };
        let (v4, v6) = tokio::join!(ask(0), ask(1));
        Ok([v4, v6])
    }

    /// Remove the router's port forwards, before shutting down.
    pub async fn stop_port_mapping(&self) {
        let mapper = self.shared.online().port_mapper.take();
        if let Some(m) = mapper {
            m.stop().await;
        }
    }

    /// The LSD socket's address, when LSD is on.
    pub fn lsd_addr(&self) -> Option<SocketAddr> {
        self.shared.online().lsd
    }

    /// Our peer id, the same for every torrent.
    pub fn peer_id(&self) -> PeerId {
        self.shared.peer_id
    }

    /// Bytes of piece data held in memory right now, across all torrents.
    pub fn memory_used(&self) -> u64 {
        self.shared.memory.used()
    }

    /// Heap memory the session holds outside its torrents.
    pub async fn heap(&self) -> SessionHeap {
        let sockets = self
            .shared
            .dialer
            .utp
            .read()
            .expect("uTP sockets poisoned")
            .clone();
        let mut utp = 0;
        for s in &sockets {
            utp += s.heap_bytes().await;
        }
        SessionHeap {
            utp,
            filter: self.shared.filter.heap_bytes(),
            dht: self.shared.dht().map(|d| d.stats().heap_bytes),
        }
    }

    /// Ban an address by hand. Its connections close within a second.
    pub fn ban(&self, ip: std::net::IpAddr) -> std::time::Duration {
        self.shared.filter.ban(ip, BanReason::Manual)
    }

    pub fn unban(&self, ip: std::net::IpAddr) -> bool {
        self.shared.filter.unban(ip)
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

    /// Use a proxy, or stop using one (`None`). New connections follow the change at once;
    /// open ones keep the path they have.
    ///
    /// Force proxy also closes the listen socket, shuts the DHT down, stops LSD, removes
    /// the router's port forwards, and refuses incoming uTP connections. Those can't start
    /// again while the session runs: turning force proxy off brings them back on the next
    /// start.
    pub fn set_proxy(&self, settings: Option<ProxySettings>) -> io::Result<()> {
        let shared = &self.shared;
        let peers = settings
            .as_ref()
            .filter(|p| p.for_peers())
            .map(|p| p.proxy.clone());
        let trackers = settings
            .as_ref()
            .filter(|p| p.for_trackers())
            .map(|p| p.proxy.clone());
        let http = Http::new(
            shared.net.clone(),
            web_seed_client(&shared.config.client_name),
            peers.clone(),
        )
        .map_err(io::Error::other)?;
        shared
            .tracker
            .set_proxy(trackers)
            .map_err(io::Error::other)?;
        *shared
            .http
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = http;
        shared.dialer.set_proxy(peers.map(Arc::new));
        let force = settings.as_ref().is_some_and(|p| p.force);
        if force && !shared.forced() {
            shared.forced.send_replace(true);
            let (dht, mapper) = {
                let mut online = shared.online();
                (online.dht.take(), online.port_mapper.take())
            };
            if let Some(dht) = dht {
                tokio::spawn(async move { dht.shutdown().await });
            }
            // Asking the router for forwards goes around the proxy, and nothing can come in.
            if let Some(m) = mapper {
                tokio::spawn(m.stop());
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
        Ok(())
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
        self.shared.dialer.set_encryption(policy);
    }

    /// The encryption policy new connections use.
    pub fn encryption(&self) -> apitorrent_mse::Policy {
        self.shared.dialer.encryption()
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
    /// (`x.pe`) and its trackers are used; more can be added to the returned fetch.
    pub fn fetch_metadata(
        &self,
        magnet: &apitorrent_metainfo::Magnet,
    ) -> crate::metadata::MetadataFetch {
        let peers = magnet
            .peers
            .iter()
            .filter_map(|p| p.parse::<SocketAddr>().ok())
            .collect();
        crate::metadata::start(
            self.shared.clone(),
            magnet.info_hashes,
            &magnet.trackers,
            peers,
        )
    }

    /// The DHT's state, to save and pass back in [`SessionConfig::dht`] next time.
    pub async fn dht_state(&self) -> Option<Vec<u8>> {
        match self.shared.dht() {
            Some(dht) => dht.export_state().await.ok(),
            None => self.shared.saved_dht(),
        }
    }

    /// The DHT's IPv4 socket address, when it runs.
    pub fn dht_addr(&self) -> Option<SocketAddr> {
        let dht = self.shared.dht()?;
        dht.local_addr_v4().or_else(|| dht.local_addr_v6())
    }

    /// Whether this session was set up with a DHT. It may still not run: under force
    /// proxy, or while the network is down.
    pub fn dht_enabled(&self) -> bool {
        self.shared.config.dht.is_some()
    }

    /// The DHT's bound IPv4 and IPv6 socket addresses, when it runs.
    pub fn dht_addrs(&self) -> (Option<SocketAddr>, Option<SocketAddr>) {
        if self.shared.forced() {
            return (None, None);
        }
        self.shared
            .dht()
            .map_or((None, None), |d| (d.local_addr_v4(), d.local_addr_v6()))
    }

    /// The DHT's routing table and store, when it runs.
    pub fn dht_stats(&self) -> Option<apitorrent_dht::DhtStats> {
        if self.shared.forced() {
            return None;
        }
        self.shared.dht().map(|dht| dht.stats())
    }

    /// Whether connections to and from `ip` are refused.
    pub fn is_blocked(&self, ip: std::net::IpAddr) -> bool {
        self.shared.filter.is_blocked(ip)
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
        let (handle, keys) = TorrentActor::spawn(params, self.shared.clone());
        let mut map = self.shared.torrents.lock().expect("torrent map poisoned");
        let mut public = self.shared.public.lock().expect("public set poisoned");
        let mut skeys = self.shared.skeys.lock().expect("skey table poisoned");
        for key in keys {
            map.insert(key, handle.tx.clone());
            skeys.insert(key);
            if !private {
                public.insert(key);
            }
        }
        Ok(handle)
    }
}

/// The crate version as four peer-id digits: `0.1.0` → `0100`.
fn version_digits() -> [u8; 4] {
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

/// Accept peers on a listener opened in network generation `generation`.
pub(crate) async fn accept_loop(listener: TcpListener, generation: u64, shared: Arc<Shared>) {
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
                if shared.filter.is_blocked(addr.ip()) {
                    tracing::debug!(%addr, "refused a blocked peer");
                    continue;
                }
                if let Err(e) = shared.net.accepted(&stream) {
                    tracing::debug!(%addr, error = %e, "refused a peer: the network changed");
                    continue;
                }
                let _ = stream.set_nodelay(true);
                // We dialed our own address (trackers sometimes list us): it proves nothing
                // about the way in from outside.
                let from_self = stream.local_addr().is_ok_and(|l| l.ip() == addr.ip());
                let stream = apitorrent_netif::Connection::new(&shared.net, stream);
                tokio::spawn(route_incoming(
                    Box::new(stream),
                    false,
                    from_self,
                    addr,
                    generation,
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
            "no address to listen for peers on",
        ));
    };
    if listen.iter().any(|a| a.port() != first.port()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the peer listen addresses must all have the same port: {listen:?}"),
        ));
    }
    Ok(())
}

/// Bind the peer port on every listen address, or on the network interface the session is
/// bound to: TCP, and the same port on UDP for uTP when it is on. While no port is chosen
/// (the configured one is 0), keep trying ports until one is free on all of them, TCP and
/// UDP, so they all match (peers reach uTP on the port they learn for TCP). A fixed port
/// whose UDP side is taken runs without uTP there.
pub(crate) fn bind_peer_port(shared: &Shared) -> io::Result<PeerSockets> {
    const ATTEMPTS: usize = 20;
    let (config, net) = (&shared.config, &shared.net);
    let port = shared.listen_port();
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
    let mut attempt = 0;
    loop {
        attempt += 1;
        let retry = port == 0 && attempt < ATTEMPTS;
        match try_bind_peer_port(config, net, &listen, retry) {
            Ok(sockets) => return Ok(sockets),
            Err(BindError::Taken(addr, e)) if retry => {
                tracing::debug!(%addr, error = %e, "port taken, trying another");
            }
            Err(BindError::Taken(_, e) | BindError::Failed(e)) => return Err(e),
        }
    }
}

/// One try of [`bind_peer_port`]. `retry`: a port taken on UDP is an error worth another
/// try, rather than running without uTP there.
fn try_bind_peer_port(
    config: &SessionConfig,
    net: &Net,
    listen: &[SocketAddr],
    retry: bool,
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
            io::Error::new(io::ErrorKind::InvalidInput, "no peer listen address")
        })));
    }
    let mut utp = Vec::new();
    if config.utp {
        let utp_config = apitorrent_utp::Config {
            connect_timeout: config.utp_connect_timeout,
            ..apitorrent_utp::Config::default()
        };
        for listener in &tcp {
            let addr = listener.local_addr().map_err(BindError::Failed)?;
            match apitorrent_utp::UtpSocket::bind_on(net, addr, utp_config) {
                Ok(socket) => utp.push(socket),
                Err(e) if retry => return Err(BindError::Taken(addr, e)),
                Err(e) => tracing::warn!(%addr, error = %e, "uTP is off here: could not bind"),
            }
        }
    }
    Ok((tcp, utp))
}

pub(crate) async fn utp_accept_loop(
    socket: apitorrent_utp::UtpSocket,
    generation: u64,
    shared: Arc<Shared>,
) {
    loop {
        match socket.accept().await {
            Ok((stream, addr)) => {
                if shared.filter.is_blocked(addr.ip()) {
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
                    Box::new(stream),
                    true,
                    false,
                    addr,
                    generation,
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
struct SkeyIndex(Arc<Shared>);

impl apitorrent_mse::SkeyLookup for SkeyIndex {
    fn lookup(&self, req2: &[u8; 20]) -> Option<Sha1Hash> {
        self.0
            .skeys
            .lock()
            .expect("skey table poisoned")
            .lookup(req2)
    }
}

/// Run the encryption handshake if the peer starts one, read its BitTorrent handshake,
/// and hand the connection to the torrent it names. `from_self`: the connection comes from
/// one of this machine's own addresses. `generation`: the network it came over.
async fn route_incoming(
    stream: peer::BoxIo,
    utp: bool,
    from_self: bool,
    addr: SocketAddr,
    generation: u64,
    shared: Arc<Shared>,
) {
    let net = shared.net.clone();
    let route =
        async move { read_incoming(stream, utp, from_self, addr, generation, shared).await };
    if net.hold_from(generation, route).await.is_err() {
        tracing::debug!(%addr, "incoming connection dropped: the network changed");
    }
}

async fn read_incoming(
    stream: peer::BoxIo,
    utp: bool,
    from_self: bool,
    addr: SocketAddr,
    generation: u64,
    shared: Arc<Shared>,
) {
    let policy = shared.dialer.encryption();
    let (mut stream, link, named): (peer::BoxIo, peer::Link, Option<Sha1Hash>) = if policy
        .accepts_mse()
    {
        let config = apitorrent_mse::MseConfig::new(policy);
        match apitorrent_mse::MseStream::accept(stream, SkeyIndex(shared.clone()), config).await {
            Ok(s) => {
                let link = peer::Link {
                    utp,
                    encrypted: s.encryption().is_rc4(),
                    generation,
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
            utp,
            encrypted: false,
            generation,
        };
        (stream, link, None)
    };
    let handshake = match peer::read_handshake(&mut stream).await {
        Ok(h) => h,
        Err(reason) => {
            tracing::debug!(%addr, %reason, "incoming connection rejected");
            return;
        }
    };
    // A peer got all the way here on its own, whichever torrent it asks for.
    if !from_self {
        shared.reach.incoming(utp, addr, std::time::Instant::now());
    }
    // An encrypted connection already named its torrent; the handshake must agree.
    if named.is_some_and(|h| h != handshake.info_hash) {
        tracing::debug!(%addr, "incoming connection rejected: handshake names another torrent");
        return;
    }
    let tx = shared
        .torrents
        .lock()
        .expect("torrent map poisoned")
        .get(&handshake.info_hash)
        .cloned();
    if let Some(tx) = tx {
        let _ = tx
            .send(ActorMsg::Incoming {
                stream,
                handshake,
                link,
                addr,
            })
            .await;
    }
}

/// How often each public torrent is announced on the DHT.
const DHT_ANNOUNCE_EVERY: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Announce every public torrent on the DHT (BEP 5) when it appears and every 15 minutes,
/// feeding the peers the lookups find to the torrent. Stops with the session.
async fn dht_announcer(weak: std::sync::Weak<Shared>) {
    use futures_util::StreamExt;
    let mut last: HashMap<Sha1Hash, std::time::Instant> = HashMap::new();
    let mut generation = None;
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
        let Some(shared) = weak.upgrade() else { return };
        if shared.forced() {
            return;
        }
        // None while the network interface is down.
        let Some(dht) = shared.dht() else {
            continue;
        };
        // On another network we are at another address: announce everything again.
        if generation.replace(shared.net.generation()) != Some(shared.net.generation()) {
            last.clear();
        }
        // An announce made while the routing table is empty (just after start) reaches
        // nobody and would wait 15 minutes to be retried. Wait for nodes first.
        let stats = dht.stats();
        let known = stats.ipv4.map_or(0, |t| t.nodes) + stats.ipv6.map_or(0, |t| t.nodes);
        if known == 0 {
            continue;
        }
        let now = std::time::Instant::now();
        let public = shared.public_hashes();
        last.retain(|h, _| public.contains(h));
        for hash in public {
            if last
                .get(&hash)
                .is_some_and(|t| now.duration_since(*t) < DHT_ANNOUNCE_EVERY)
            {
                continue;
            }
            last.insert(hash, now);
            let port = shared.listen_port();
            let weak = weak.clone();
            let mut stream = dht.announce(*hash.as_bytes(), Some(port));
            tokio::spawn(async move {
                while let Some(peer) = stream.next().await {
                    let Some(shared) = weak.upgrade() else { return };
                    shared.discovered(&hash, vec![peer]).await;
                }
                // The lookup is over and the announces are sent.
                if let Some(shared) = weak.upgrade() {
                    shared.reach.announced_on_dht(std::time::Instant::now());
                }
            });
        }
    }
}
