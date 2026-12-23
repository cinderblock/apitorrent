//! A way out to the network: one interface, or any. Each has everything the session needs
//! there: the peer port, uTP, the DHT, LSD, port forwarding, and the tracker and web seed
//! clients. Torrents of different spaces share the uplink of an interface they both use.
//!
//! An uplink no set uses now is on standby: its [`Net`] refuses everything, and it has nothing
//! open.

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use apitorrent_netif::Net;
use apitorrent_proxy::Proxy;
use apitorrent_tracker::ws::{WebSocketTrackers, is_websocket};
use apitorrent_tracker::{
    AnnounceRequest, AnnounceResponse, Http, Strict, TrackerClient, TrackerConfig, TrackerError,
};
use apitorrent_wire::PeerId;

use crate::address::PeerAddr;
use crate::online::Online;
use crate::peer::Dialer;
use crate::reachability::Reachability;
use crate::session::SessionConfig;
use crate::webrtc;

/// Who we are to trackers and peers. Each uplink has its own, so nobody can tell from it that
/// two addresses are ours, and a tracker that goes by peer id lists both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) peer_id: PeerId,
    /// Sent with every announce so trackers can recognise us across IP changes.
    pub(crate) key: u32,
}

impl Identity {
    pub(crate) fn random() -> Self {
        let version = crate::session::version_digits();
        Self {
            peer_id: PeerId::azureus(*b"AT", version, rand::random()),
            key: rand::random(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Uplink {
    pub(crate) id: u32,
    /// `None`: any interface.
    pub(crate) interface: Option<String>,
    pub(crate) net: Net,
    pub(crate) identity: Identity,
    /// What is open now.
    online: Mutex<Online>,
    pub(crate) dialer: Arc<Dialer>,
    pub(crate) tracker: TrackerClient,
    /// For web seeds: verified TLS, no proxies from the environment, and the configured
    /// proxy when peers go through one. Replaced when that changes.
    http: RwLock<Http>,
    /// The peer port, kept across networks. 0 until one is chosen.
    port: AtomicU16,
    /// From just before the peer port is bound until its sockets are closed.
    holds_port: AtomicBool,
    /// What the DHT knew when its network last went away.
    saved_dht: Mutex<Option<Vec<u8>>>,
    /// Evidence of whether peers on the internet can reach us here.
    pub(crate) reach: Arc<Reachability>,
    /// WebSocket trackers, and what meeting the peers they bring needs.
    pub(crate) rtc: webrtc::Side,
}

/// What every uplink of a session has in common.
pub(crate) struct Common<'a> {
    pub(crate) config: &'a SessionConfig,
    pub(crate) encryption: Arc<Mutex<apitorrent_mse::Policy>>,
    pub(crate) peer_proxy: Arc<Mutex<Option<Arc<Proxy>>>>,
    pub(crate) tracker_proxy: Option<Proxy>,
    pub(crate) ours: Arc<RwLock<HashSet<PeerId>>>,
    /// Whether peers may be met over WebRTC now.
    pub(crate) webrtc: bool,
}

impl Uplink {
    pub(crate) fn new(
        id: u32,
        interface: Option<String>,
        net: Net,
        identity: Identity,
        port: u16,
        common: &Common<'_>,
    ) -> io::Result<Self> {
        let trackers = TrackerConfig::default();
        let websocket =
            WebSocketTrackers::new(net.clone(), &trackers.user_agent, trackers.connect_timeout)
                .map_err(io::Error::other)?;
        websocket.set_on(common.webrtc);
        let tracker = TrackerClient::on(net.clone(), trackers).map_err(io::Error::other)?;
        tracker
            .set_proxy(common.tracker_proxy.clone())
            .map_err(io::Error::other)?;
        let proxy = common
            .peer_proxy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            .cloned();
        let http = web_seed_http(&net, &common.config.client_name, proxy)?;
        let reach = Arc::new(Reachability::new(Instant::now()));
        let dialer = Arc::new(Dialer {
            utp: RwLock::default(),
            net: net.clone(),
            prefer_utp: common.config.prefer_utp,
            encryption: common.encryption.clone(),
            reach: reach.clone(),
            proxy: common.peer_proxy.clone(),
            ours: common.ours.clone(),
            overlay: None,
        });
        Ok(Self {
            id,
            interface,
            net,
            identity,
            online: Mutex::default(),
            dialer,
            tracker,
            http: RwLock::new(http),
            port: AtomicU16::new(port),
            holds_port: AtomicBool::new(false),
            saved_dht: Mutex::new(None),
            reach,
            rtc: webrtc::Side::new(websocket),
        })
    }

    /// What is open now.
    pub(crate) fn online(&self) -> std::sync::MutexGuard<'_, Online> {
        self.online.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Our peer port here.
    pub(crate) fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub(crate) fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    /// Whether the peer port may be bound here, also while it opens or closes.
    pub(crate) fn holds_port(&self) -> bool {
        self.holds_port.load(Ordering::SeqCst)
    }

    pub(crate) fn set_holds_port(&self, holds: bool) {
        self.holds_port.store(holds, Ordering::SeqCst);
    }

    /// The DHT, while it runs.
    pub(crate) fn dht(&self) -> Option<apitorrent_dht::Dht> {
        self.online().dht.clone()
    }

    pub(crate) fn saved_dht(&self) -> Option<Vec<u8>> {
        self.saved_dht
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn save_dht(&self, state: Vec<u8>) {
        *self
            .saved_dht
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(state);
    }

    /// The web seed HTTP client.
    pub(crate) fn http(&self) -> Http {
        self.http
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_http(&self, http: Http) {
        *self.http.write().unwrap_or_else(PoisonError::into_inner) = http;
    }

    /// Send a tracker a `stopped`.
    pub(crate) async fn say_goodbye(
        &self,
        url: &str,
        stopped: AnnounceRequest,
    ) -> Result<AnnounceResponse, TrackerError> {
        if !is_websocket(url) {
            return self.tracker.announce(url, &stopped).await;
        }
        let (nobody, _) = tokio::sync::mpsc::channel(1);
        let trackers = &self.rtc.trackers;
        trackers.announce(url, stopped, Vec::new(), nobody).await
    }

    /// Whether a peer can be reached this way now, going by its kind of address.
    pub(crate) fn reaches(&self, peer: &PeerAddr) -> bool {
        let state = self.net.state();
        let Ok(link) = state.link() else {
            return false;
        };
        match (peer, &self.dialer.overlay) {
            (PeerAddr::Ip(addr), None) => {
                link.is_none_or(|l| l.source(addr.is_ipv6()).is_some())
                    // The proxy reaches both families.
                    || self.dialer.proxy().is_some()
            }
            (PeerAddr::I2p(_), Some(_)) => true,
            _ => false,
        }
    }
}

/// The client web seeds are asked with.
pub(crate) fn web_seed_http(net: &Net, user_agent: &str, proxy: Option<Proxy>) -> io::Result<Http> {
    let strict = Strict {
        user_agent,
        timeout: Duration::from_secs(60),
        connect_timeout: Duration::from_secs(15),
    };
    Http::new(net.clone(), strict, proxy).map_err(io::Error::other)
}

#[cfg(test)]
impl Uplink {
    /// One that is up, with nothing open.
    pub(crate) fn for_test(id: u32) -> Arc<Self> {
        let common = Common {
            config: &SessionConfig::default(),
            encryption: Arc::default(),
            peer_proxy: Arc::default(),
            tracker_proxy: None,
            ours: Arc::default(),
            webrtc: true,
        };
        let name = Some(format!("test{id}"));
        let identity = Identity::random();
        Arc::new(Self::new(id, name, Net::unbound(), identity, 6881, &common).unwrap())
    }
}
