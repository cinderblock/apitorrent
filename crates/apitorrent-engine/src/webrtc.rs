//! Peers in web browsers, over WebRTC data channels.
//!
//! WebSocket trackers bring them (see [`apitorrent_tracker::ws`]). An announce carries offers,
//! which the tracker passes to other peers, and other peers' offers arrive at any time. Once
//! both sides have what the other wrote, they connect ([`apitorrent_rtc`]), exchange BitTorrent
//! handshakes, and the connection is the torrent's like any other.
//!
//! # What the other side learns
//!
//! An offer and an answer name addresses of ours, and both the tracker and the peer read them.
//! They name what other trackers and peers know already: the public address of the interface the
//! announce goes over, with the peer port ([`reach`]). An address in the local network is named
//! only when the tracker itself is there. No server is asked for our address unless the user
//! chose one ([`WebRtc::stun`]).
//!
//! WebRTC is UDP straight to the peer, so with a proxy in use it is off, whatever the proxy is
//! for ([`Shared::webrtc`]). Then nothing goes to a WebSocket tracker either.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::{Datagrams, Net, is_public};
use apitorrent_rtc::{Channel, Hub, Port, Reach, Sending, TheirOffer};
use apitorrent_tracker::ws::{
    Ends, Introduction, MAX_OFFERS, OfferId, Reply, Seek, Wanted, WebSocketTrackers,
};
use apitorrent_tracker::{AnnounceEvent, AnnounceRequest};
use apitorrent_utp::UtpSocket;
use apitorrent_wire::PeerId;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{mpsc, oneshot};

use crate::address::{PeerAddr, Transport};
use crate::limits::{Bucket, Counter, Slot};
use crate::peer::{self, BoxIo, Link};
use crate::reachability::Reachability;
use crate::route::Lease;
use crate::session::{CameIn, Shared};
use crate::torrent::{ActorMsg, EntryKey, Incoming};
use crate::uplink::{Told, Uplink};
use crate::voices::{Outgoing, Voices};

/// How long an offer can be answered.
const OFFER_LIVES: Duration = Duration::from_secs(50);

/// How long two peers have to connect once both have the other's text.
const CONNECT_WITHIN: Duration = Duration::from_secs(25);

/// Offers waiting for an answer, in the whole session. Each holds some 20 KiB.
const MAX_PENDING: usize = 100;

/// The same for the whole session, and how many of those that made us an offer in a second.
/// Strangers decide how many come, so they have a budget of their own,
/// and don't use up the one for connections we open ourselves.
const MAX_MEETING_IN_ALL: usize = 24;
const OFFERS_TAKEN_PER_SECOND: u64 = 10;

/// The same for one entry, whose trackers and peers can't use up what the others need. It may
/// take what comes in this long at once.
const OFFERS_TAKEN_EACH: u64 = 4;
const OFFERS_TAKEN_BURST: Duration = Duration::from_secs(2);

/// Peers one entry connects to at once this way, of those that made us an offer, and as many
/// again of those that took ours.
const MAX_MEETING: usize = 8;

/// Introductions that wait for a torrent to look at them.
const INTRODUCTIONS: usize = 16;

/// How long what a STUN server said is used.
const SEEN_FOR: Duration = Duration::from_secs(30);

/// How long an announce waits for the peer port to open on a new network, to be able to offer.
const PORT_WITHIN: Duration = Duration::from_secs(5);

/// How the session meets peers in web browsers (see [`crate::Session::set_webrtc`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRtc {
    pub on: bool,
    /// A server to ask how the internet sees the peer port. It helps peers reach us when the
    /// port isn't open, and learns our address. `None`: no server is asked.
    pub stun: Option<StunServer>,
}

impl Default for WebRtc {
    fn default() -> Self {
        Self {
            on: true,
            stun: None,
        }
    }
}

/// A STUN server, written `stun.example.org` or `stun.example.org:3478`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StunServer {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a STUN server is a host name or an IP address, and a port if it isn't 3478")]
pub struct BadStunServer;

impl FromStr for StunServer {
    type Err = BadStunServer;

    fn from_str(s: &str) -> Result<Self, BadStunServer> {
        let s = s.trim();
        // As browsers write it.
        let s = s.strip_prefix("stun:").unwrap_or(s);
        if s.contains("://") || s.contains(['/', '?', '@']) {
            return Err(BadStunServer);
        }
        if let Ok(ip) = s.trim_matches(['[', ']']).parse::<IpAddr>() {
            return Ok(Self {
                host: ip.to_string(),
                port: 3478,
            });
        }
        let url = url::Url::parse(&format!("stun://{s}")).map_err(|_| BadStunServer)?;
        let host = url.host_str().filter(|h| !h.is_empty());
        Ok(Self {
            host: host
                .ok_or(BadStunServer)?
                .trim_matches(['[', ']'])
                .to_owned(),
            port: url.port().unwrap_or(3478),
        })
    }
}

impl std::fmt::Display for StunServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

/// What the whole session has for this.
#[derive(Debug)]
pub(crate) struct Budget {
    /// Offers nobody has answered yet.
    offers: Arc<Counter>,
    /// Peers we connect to that made us an offer. Apart from those that took ours, so that
    /// however many come, nobody we asked for is turned away.
    taking: Arc<Counter>,
    taken: Arc<Counter>,
    take_rate: Bucket,
    /// Held while everything is turned on or off, so that whoever does it last decides.
    turning: Mutex<()>,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Self {
            offers: Counter::new(MAX_PENDING),
            taking: Counter::new(MAX_MEETING_IN_ALL),
            taken: Counter::new(MAX_MEETING_IN_ALL),
            take_rate: Bucket::with_burst(OFFERS_TAKEN_PER_SECOND, Duration::from_secs(1)),
            turning: Mutex::new(()),
        }
    }
}

impl Shared {
    /// Whether peers may be met over WebRTC now. It can't go through a proxy, so with one, it
    /// is off.
    pub(crate) fn webrtc(&self) -> bool {
        self.webrtc_settings().on && !self.forced() && !self.has_proxy()
    }

    pub(crate) fn webrtc_settings(&self) -> WebRtc {
        self.webrtc
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Bring everything in line after the settings or the proxy changed. When it returns with
    /// WebRTC off, no WebSocket tracker is connected, and no peer is over it.
    pub(crate) fn follow_webrtc(&self) -> io::Result<Vec<Arc<Uplink>>> {
        for uplink in self.uplinks() {
            self.turn(&uplink);
        }
        // Tells the torrents.
        self.replan(None)
    }

    /// Turn an uplink's side of it on or off, as it should be now.
    pub(crate) fn turn(&self, uplink: &Uplink) {
        let turning = &self.meeting.turning;
        let _turn = turning.lock().unwrap_or_else(PoisonError::into_inner);
        let on = self.webrtc();
        // Before the hub, which isn't made any more once this is off.
        uplink.rtc.trackers.set_on(on);
        if let Some(hub) = uplink.online().rtc.as_ref() {
            hub.set_on(on);
        }
    }
}

/// What an uplink has for this, whatever its network.
#[derive(Debug)]
pub(crate) struct Side {
    pub(crate) trackers: WebSocketTrackers,
    /// What a STUN server last said.
    seen: tokio::sync::Mutex<Option<Seen>>,
}

#[derive(Debug)]
struct Seen {
    at: Instant,
    generation: u64,
    sources: [Option<IpAddr>; 2],
    server: StunServer,
    addresses: Vec<SocketAddr>,
}

impl Side {
    pub(crate) fn new(trackers: WebSocketTrackers) -> Self {
        Self {
            trackers,
            seen: tokio::sync::Mutex::new(None),
        }
    }
}

// ----- the port ------------------------------------------------------------------------------

/// The peer port's UDP side.
#[derive(Debug)]
pub(crate) struct PeerPort {
    pub(crate) sockets: Sockets,
    pub(crate) reach: Arc<Reachability>,
}

#[derive(Debug)]
pub(crate) enum Sockets {
    /// Shared with uTP.
    Utp(Vec<UtpSocket>),
    /// Of its own, with uTP off. The tasks that read them own them, so that the port is free
    /// once those end.
    Own(Vec<(SocketAddr, Weak<Datagrams>)>),
}

impl Port for PeerPort {
    fn send<'a>(&'a self, datagram: &'a [u8], to: SocketAddr) -> Sending<'a> {
        Box::pin(async move {
            // A check opens the way for whatever comes from there, as a uTP dial does.
            if matches!(datagram, [0, 1, ..]) {
                self.reach.dialed_utp(to.ip(), Instant::now());
            }
            let same = |local: SocketAddr| local.is_ipv4() == to.is_ipv4();
            let none = || io::Error::from(io::ErrorKind::AddrNotAvailable);
            match &self.sockets {
                Sockets::Utp(all) => {
                    let socket = all.iter().find(|s| same(s.local_addr())).ok_or_else(none)?;
                    socket.send_to(datagram, to).await?;
                }
                Sockets::Own(all) => {
                    let socket = all.iter().find(|(local, _)| same(*local));
                    let socket = socket.and_then(|(_, s)| s.upgrade()).ok_or_else(none)?;
                    socket.send_to(datagram, to).await?;
                }
            }
            Ok(())
        })
    }

    fn carries(&self, v6: bool) -> bool {
        match &self.sockets {
            Sockets::Utp(all) => all.iter().any(|s| s.local_addr().is_ipv6() == v6),
            Sockets::Own(all) => all.iter().any(|(local, _)| local.is_ipv6() == v6),
        }
    }
}

/// The uplink's hub, waiting a moment for its port to open.
async fn hub_soon(shared: &Arc<Shared>, uplink: &Uplink) -> Option<Hub> {
    let since = Instant::now();
    loop {
        if let Some(hub) = crate::online::hub(shared, uplink) {
            return Some(hub);
        }
        if since.elapsed() > PORT_WITHIN || !uplink.rtc.trackers.is_on() {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The address packets to the internet leave from.
pub(crate) fn source(net: &Net, v6: bool) -> Option<IpAddr> {
    if let Some(link) = net.state().link().ok()? {
        return link.source(v6);
    }
    // The system says which when a socket is "connected", which sends nothing. These are
    // addresses for documentation, which nobody has.
    let (any, far): (IpAddr, IpAddr) = if v6 {
        let far = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
        (Ipv6Addr::UNSPECIFIED.into(), far.into())
    } else {
        let far = Ipv4Addr::new(192, 0, 2, 1);
        (Ipv4Addr::UNSPECIFIED.into(), far.into())
    };
    let socket = std::net::UdpSocket::bind((any, 0)).ok()?;
    socket.connect((far, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Our addresses to tell a peer that a tracker brings, and which of its own to try.
///
/// For each family the peer port has: the public address the internet sees, and the interface's
/// own if that is public. For a tracker in the local network, also the address we have there.
async fn reach(shared: &Shared, uplink: &Uplink, hub: &Hub, ends: Ends) -> Reach {
    // First: what was learned of our public address may be of another network.
    let sources = uplink.sources();
    let port = crate::session::port_view(uplink);
    let local = !is_public(ends.tracker.ip());
    let mut addresses: Vec<SocketAddr> = Vec::new();
    let mut add = |ip: IpAddr, port: u16| {
        let addr = SocketAddr::new(ip.to_canonical(), port);
        if !addresses.contains(&addr) {
            addresses.push(addr);
        }
    };
    for listen in &port.listen {
        let own = if listen.ip().is_unspecified() {
            sources[usize::from(listen.is_ipv6())]
        } else {
            Some(listen.ip())
        };
        let internet = port.external[usize::from(listen.is_ipv6())];
        for ip in [internet, own].into_iter().flatten() {
            if is_public(ip) {
                add(ip, listen.port());
            }
        }
        let here = ends.ours.ip().to_canonical();
        if local && here.is_ipv6() == listen.is_ipv6() {
            add(here, listen.port());
        }
    }
    if let Some(server) = shared.webrtc_settings().stun {
        for addr in seen_by(uplink, hub, server, sources).await {
            if is_public(addr.ip()) || local {
                add(addr.ip(), addr.port());
            }
        }
    }
    Reach { addresses, local }
}

/// What [`reach`] goes by: where the port is, and the public address of each family.
pub(crate) struct PortView {
    pub(crate) listen: Vec<SocketAddr>,
    pub(crate) external: [Option<IpAddr>; 2],
}

/// How a STUN server sees the port. Asked again after [`SEEN_FOR`].
async fn seen_by(
    uplink: &Uplink,
    hub: &Hub,
    server: StunServer,
    sources: [Option<IpAddr>; 2],
) -> Vec<SocketAddr> {
    let generation = uplink.net.generation();
    let mut seen = uplink.rtc.seen.lock().await;
    if let Some(s) = &*seen
        && s.at.elapsed() < SEEN_FOR
        && s.generation == generation
        && s.sources == sources
        && s.server == server
    {
        return s.addresses.clone();
    }
    let ask = async {
        let found = uplink.net.resolve(&server.host, server.port).await?;
        let of = |v6: bool| found.iter().copied().find(|a| a.is_ipv6() == v6);
        let ask = |to: Option<SocketAddr>| async move { hub.ask(to?).await.ok() };
        let (v4, v6) = tokio::join!(ask(of(false)), ask(of(true)));
        Ok::<_, io::Error>([v4, v6].into_iter().flatten().collect::<Vec<_>>())
    };
    let answer = tokio::time::timeout(Duration::from_secs(10), ask).await;
    let addresses = match answer {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => {
            tracing::warn!(%server, %error, "the STUN server's name could not be looked up");
            Vec::new()
        }
        Err(_) => Vec::new(),
    };
    if addresses.is_empty() {
        tracing::warn!(%server, "no answer from the STUN server");
    }
    *seen = Some(Seen {
        at: Instant::now(),
        generation,
        sources,
        server,
        addresses: addresses.clone(),
    });
    addresses
}

// ----- who peers are for ---------------------------------------------------------------------

/// Who gets the peers that are met.
pub(crate) enum Target {
    /// An entry of a torrent.
    Torrent {
        tx: mpsc::Sender<ActorMsg>,
        entry: EntryKey,
    },
    /// A magnet link's metadata fetch.
    Fetch(mpsc::UnboundedSender<Box<Incoming>>),
    /// Nobody at the moment.
    Nobody,
}

/// Where the peers of an entry's WebSocket trackers go. It moves from a magnet link to its
/// torrent with the tracker sessions. Dropped, nobody is met any more.
#[derive(Clone)]
pub(crate) struct Post(Arc<Mutex<State>>);

struct State {
    target: Target,
    offers: HashMap<OfferId, Pending>,
    /// Peers we are connecting to, and whether they took our offer.
    meeting: HashMap<PeerId, bool>,
    /// Where it was announced and not stopped.
    announced: HashMap<Place, Wanted>,
    /// How many offers are taken.
    take_rate: Bucket,
}

/// An announce's tracker and hash, and who it is from: the uplink, and the peer id there.
pub(crate) type Place = (u32, PeerId, String, Sha1Hash);

impl State {
    fn stop_all(&mut self) {
        for (_, wanted) in self.announced.drain() {
            wanted.end();
        }
        self.offers.clear();
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// An offer that wasn't answered yet.
struct Pending {
    offer: apitorrent_rtc::Offer,
    side: Arc<OurSide>,
    _slot: Slot,
}

impl Post {
    pub(crate) fn new(target: Target) -> Self {
        Self(Arc::new(Mutex::new(State {
            target,
            offers: HashMap::new(),
            meeting: HashMap::new(),
            announced: HashMap::new(),
            take_rate: Bucket::with_burst(OFFERS_TAKEN_EACH, OFFERS_TAKEN_BURST),
        })))
    }

    /// Note an announce that is about to be sent, which can take a while: what comes after it
    /// may overtake it. With a `stopped`, no earlier one is sent any more. Returns whether the
    /// announce itself is still wanted, from now on.
    pub(crate) fn note(&self, out: &Outgoing) -> Wanted {
        let job = &out.job;
        let peer_id = out.identity.peer_id;
        let place = (out.uplink.id, peer_id, job.url.clone(), job.info_hash);
        let mut state = self.state();
        if job.event != AnnounceEvent::Stopped {
            let wanted = state.announced.entry(place).or_insert_with(Wanted::new);
            return wanted.clone();
        }
        let wanted = state.announced.remove(&place);
        let wanted = wanted.unwrap_or_else(Wanted::new);
        wanted.end();
        wanted
    }

    /// Where it is announced now.
    pub(crate) fn urls(&self) -> Vec<String> {
        let state = self.state();
        state.announced.keys().map(|p| p.2.clone()).collect()
    }

    /// It isn't announced anywhere else any more. Where a tracker refused it, or didn't answer,
    /// there is no `stopped` to say so.
    pub(crate) fn only_at(&self, voices: &Voices) {
        let mut state = self.state();
        let elsewhere = state.announced.extract_if(|place, _| !voices.are_at(place));
        for (_, wanted) in elsewhere {
            wanted.end();
        }
    }

    /// Nothing that was announced is wanted any more, and no offer can be answered.
    pub(crate) fn stop_all(&self) {
        self.state().stop_all();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn redirect(&self, target: Target) {
        self.state().target = target;
    }

    /// Start to meet a peer, unless we are meeting it already or have our hands full.
    fn begin(&self, peer: PeerId, offered: bool) -> Option<Meeting> {
        let mut state = self.state();
        if state.meeting.values().filter(|o| **o == offered).count() >= MAX_MEETING {
            return None;
        }
        let Entry::Vacant(place) = state.meeting.entry(peer) else {
            return None;
        };
        place.insert(offered);
        Some(Meeting {
            post: self.clone(),
            peer,
        })
    }

    /// Whether one more offer may be taken now.
    fn may_take(&self) -> bool {
        self.state().take_rate.try_take(1)
    }

    /// Whether the peer is wanted. A torrent knows whether it runs, has room, and is connected
    /// to it already.
    async fn wants(&self, peer: PeerId) -> bool {
        let (tx, entry) = match &self.state().target {
            Target::Torrent { tx, entry } => (tx.clone(), *entry),
            Target::Fetch(tx) => return !tx.is_closed(),
            Target::Nobody => return false,
        };
        let (reply, answer) = oneshot::channel();
        let asked = ActorMsg::Introduced { entry, peer, reply };
        tx.send(asked).await.is_ok() && answer.await.unwrap_or(false)
    }

    async fn deliver(&self, incoming: Box<Incoming>) {
        let tx = match &self.state().target {
            Target::Torrent { tx, .. } => tx.clone(),
            Target::Fetch(tx) => {
                let _ = tx.send(incoming);
                return;
            }
            Target::Nobody => return,
        };
        let _ = tx.send(ActorMsg::Incoming(incoming)).await;
    }

    fn entry(&self) -> Option<EntryKey> {
        match &self.state().target {
            Target::Torrent { entry, .. } => Some(*entry),
            Target::Fetch(_) | Target::Nobody => None,
        }
    }
}

/// A peer we are connecting to; no longer, once dropped.
struct Meeting {
    post: Post,
    peer: PeerId,
}

impl Drop for Meeting {
    fn drop(&mut self) {
        self.post.state().meeting.remove(&self.peer);
    }
}

/// How an entry's peer was met.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Met {
    /// `None` for a magnet link's.
    pub(crate) entry: Option<EntryKey>,
    /// Who we said we are. The handshakes are over.
    pub(crate) our_id: PeerId,
    /// It took our offer, rather than we its.
    pub(crate) offered: bool,
}

// ----- announcing ----------------------------------------------------------------------------

/// What an announce needs beyond what goes to any tracker.
pub(crate) struct Seeking {
    pub(crate) post: Post,
    /// What [`Post::note`] said.
    pub(crate) wanted: Wanted,
    /// How many more peers there is room for.
    pub(crate) room: usize,
    pub(crate) v2: bool,
    /// The truncated v2 hash of a hybrid torrent (see [`peer::check_answer`]).
    pub(crate) upgrade: Option<Sha1Hash>,
}

/// Our side of the connections an announce leads to.
struct OurSide {
    shared: Weak<Shared>,
    lease: Lease,
    peer_id: PeerId,
    hash: Sha1Hash,
    v2: bool,
    upgrade: Option<Sha1Hash>,
    /// Whether the torrent is still announced there. Peers it met are kept; those it is only
    /// meeting aren't.
    wanted: Wanted,
}

/// Announce to a WebSocket tracker, with offers when more peers are wanted. The peers it brings
/// go to the post, until the torrent is stopped there or the lease ends.
pub(crate) async fn announce(
    shared: Arc<Shared>,
    lease: Lease,
    seeking: Option<Seeking>,
    url: &str,
    req: AnnounceRequest,
) -> Result<Told, String> {
    let uplink = lease.uplink.clone();
    let trackers = &uplink.rtc.trackers;
    let failed = |e: apitorrent_tracker::TrackerError| e.to_string();
    let Some(seeking) = seeking.filter(|_| req.event != AnnounceEvent::Stopped) else {
        return uplink.say_goodbye(url, req).await;
    };
    if !seeking.wanted.holds() {
        return Err("stopped before it was announced".to_owned());
    }
    let ends = trackers.open(url, req.peer_id).await.map_err(failed)?;
    let side = Arc::new(OurSide {
        shared: Arc::downgrade(&shared),
        lease,
        peer_id: req.peer_id,
        hash: req.info_hash,
        v2: seeking.v2,
        upgrade: seeking.upgrade,
        wanted: seeking.wanted.clone(),
    });
    let post = seeking.post;
    let wanted = req.num_want.unwrap_or(0) as usize;
    let count = match req.event {
        AnnounceEvent::Completed => 0,
        _ => wanted.min(seeking.room).min(MAX_OFFERS),
    };
    let offers = make_offers(&shared, &side, &post, ends, count).await;
    drop(shared);
    let (tx, introductions) = mpsc::channel(INTRODUCTIONS);
    tokio::spawn(meet(side, Arc::downgrade(&post.0), introductions));
    drop(post);
    let seek = Seek {
        offers,
        between: Some(ends),
        introductions: tx,
        wanted: seeking.wanted,
    };
    let told = trackers.announce(url, req, seek).await;
    told.map(Told::from).map_err(failed)
}

async fn make_offers(
    shared: &Arc<Shared>,
    side: &Arc<OurSide>,
    post: &Post,
    ends: Ends,
    count: usize,
) -> Vec<(OfferId, String)> {
    let mut out = Vec::new();
    if count == 0 {
        return out;
    }
    let uplink = &side.lease.uplink;
    let Some(hub) = hub_soon(shared, uplink).await else {
        return out;
    };
    let reach = reach(shared, uplink, &hub, ends).await;
    for _ in 0..count {
        let Some(slot) = shared.meeting.offers.try_acquire() else {
            break;
        };
        let (sdp, offer) = match hub.offer(&reach) {
            Ok(made) => made,
            Err(error) => {
                tracing::debug!(%error, "no WebRTC offer");
                break;
            }
        };
        let id: OfferId = rand::random();
        let pending = Pending {
            offer,
            side: side.clone(),
            _slot: slot,
        };
        post.state().offers.insert(id, pending);
        out.push((id, sdp));
    }
    let ids: Vec<OfferId> = out.iter().map(|(id, _)| *id).collect();
    let post = Arc::downgrade(&post.0);
    tokio::spawn(async move {
        tokio::time::sleep(OFFER_LIVES).await;
        if let Some(post) = post.upgrade().map(Post) {
            let mut state = post.state();
            for id in &ids {
                state.offers.remove(id);
            }
        }
    });
    out
}

/// Meet the peers a tracker brings, until it brings no more.
async fn meet(
    side: Arc<OurSide>,
    post: Weak<Mutex<State>>,
    mut introductions: mpsc::Receiver<Introduction>,
) {
    let meeting = async {
        while let Some(introduction) = introductions.recv().await {
            let (Some(shared), Some(post)) = (side.shared.upgrade(), post.upgrade()) else {
                return;
            };
            introduce(&shared, &side, &Post(post), introduction);
        }
    };
    // Without the lease the sender is left closed, and the tracker is told goodbye.
    let _ = side.lease.hold(meeting).await;
}

fn introduce(shared: &Arc<Shared>, side: &Arc<OurSide>, post: &Post, introduction: Introduction) {
    let (peer, offered) = match &introduction {
        Introduction::Offer { peer, .. } => (*peer, false),
        Introduction::Answer { peer, offer, .. } => {
            if !post.state().offers.contains_key(offer) {
                return;
            }
            (*peer, true)
        }
    };
    let Some(meeting) = post.begin(peer, offered) else {
        return;
    };
    let (shared, side) = (shared.clone(), side.clone());
    tokio::spawn(async move {
        let lease = side.lease.clone();
        let work = async {
            // Before it costs us anything: most aren't, once the torrent has its peers.
            if !meeting.post.wants(peer).await {
                return Ok(());
            }
            let budget = &shared.meeting;
            let slots = if offered {
                &budget.taken
            } else {
                &budget.taking
            };
            let Some(_slot) = slots.try_acquire() else {
                return Err("meeting enough peers already".to_owned());
            };
            match introduction {
                Introduction::Offer {
                    sdp, ends, reply, ..
                } => {
                    // One that can't be read takes nobody's turn.
                    let offer = TheirOffer::read(&sdp).map_err(|e| e.to_string())?;
                    // Anyone can make offers, as fast as they like.
                    if !meeting.post.may_take() || !budget.take_rate.try_take(1) {
                        return Err("too many offers at once".to_owned());
                    }
                    take_offer(&shared, &side, &meeting, offer, ends, reply).await
                }
                Introduction::Answer { offer, sdp, .. } => {
                    let pending = meeting.post.state().offers.remove(&offer);
                    let Some(pending) = pending else {
                        return Ok(());
                    };
                    let channel = pending.offer.accept(&sdp, CONNECT_WITHIN).await;
                    let channel = channel.map_err(|e| e.to_string())?;
                    shake_hands(&shared, &pending.side, &meeting, channel, true).await
                }
            }
        };
        tokio::select! {
            biased;
            () = side.wanted.ended() => tracing::debug!("stopped while meeting a WebRTC peer"),
            met = lease.hold(Box::pin(work)) => report(met),
        }
    });
}

fn report(result: Result<Result<(), String>, apitorrent_netif::Changed>) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => tracing::debug!(%reason, "WebRTC peer not reached"),
        Err(changed) => tracing::debug!(reason = %changed, "WebRTC peer not reached"),
    }
}

async fn take_offer(
    shared: &Arc<Shared>,
    side: &OurSide,
    meeting: &Meeting,
    offer: TheirOffer,
    ends: Ends,
    reply: Reply,
) -> Result<(), String> {
    let uplink = &side.lease.uplink;
    let hub = hub_soon(shared, uplink).await;
    let hub = hub.ok_or("the peer port isn't open")?;
    let reach = reach(shared, uplink, &hub, ends).await;
    let (ours, answer) = hub.answer(offer, &reach).map_err(|e| e.to_string())?;
    reply.send(ours);
    let channel = answer.connect(CONNECT_WITHIN).await;
    let channel = channel.map_err(|e| e.to_string())?;
    shake_hands(shared, side, meeting, channel, false).await
}

/// Exchange handshakes, which both sides send at once, and hand the connection over.
async fn shake_hands(
    shared: &Shared,
    side: &OurSide,
    meeting: &Meeting,
    channel: Channel,
    offered: bool,
) -> Result<(), String> {
    let uplink = &side.lease.uplink;
    let mut stream: BoxIo = Box::new(channel.stream);
    let dht = shared.config.dht.is_some();
    let ours = peer::our_handshake(side.hash, side.peer_id, side.v2, dht);
    let transport = Transport::WebRtc;
    let sent = async {
        stream.write_all(&ours.encode()).await?;
        stream.flush().await
    };
    sent.await
        .map_err(|e| format!("handshake write failed: {e}"))?;
    let theirs = peer::read_handshake(&mut stream, transport.handshake_timeout()).await?;
    peer::check_answer(&ours, &theirs, side.upgrade)?;
    if uplink.dialer.is_ours(&theirs.peer_id) {
        return Err("connected to ourselves".to_owned());
    }
    let incoming = Incoming {
        stream,
        handshake: theirs,
        link: Link {
            transport,
            encrypted: true,
            utp: None,
        },
        tls: None,
        addr: PeerAddr::WebRtc(Arc::new(channel.remote)),
        way: CameIn {
            uplink: uplink.clone(),
            generation: side.lease.generation,
        },
        met: Some(Met {
            entry: meeting.post.entry(),
            our_id: side.peer_id,
            offered,
        }),
    };
    meeting.post.deliver(Box::new(incoming)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::announce::{Job, Totals};

    #[test]
    fn stun_servers() {
        for (text, host, port) in [
            ("stun.example.org", "stun.example.org", 3478),
            ("stun:stun.example.org:19302", "stun.example.org", 19302),
            (" 192.0.2.7:1 ", "192.0.2.7", 1),
            ("2001:db8::7", "2001:db8::7", 3478),
            ("[2001:db8::7]:5", "2001:db8::7", 5),
        ] {
            let server: StunServer = text.parse().unwrap();
            assert_eq!((server.host.as_str(), server.port), (host, port), "{text}");
            assert_eq!(server.to_string().parse(), Ok(server));
        }
        for bad in ["", "stun:", "https://a", "a/b", "user@a", "a:99999", "a b"] {
            assert!(bad.parse::<StunServer>().is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn the_source_address_is_found_without_sending() {
        // Whatever it is, it is an address of this machine's.
        if let Some(ip) = source(&Net::unbound(), false) {
            assert!(ip.is_ipv4() && !ip.is_unspecified());
            assert!(std::net::UdpSocket::bind((ip, 0)).is_ok());
        }
    }

    /// A torrent stopped while its announce is under way isn't announced after all, and one
    /// started again is.
    #[tokio::test]
    async fn a_stop_overtakes_the_announces_before_it() {
        let uplink = Uplink::for_test(0);
        let out = |url: &str, event| Outgoing {
            voice: None,
            identity: uplink.identity,
            uplink: uplink.clone(),
            job: Job {
                id: 0,
                url: url.to_owned(),
                info_hash: Sha1Hash([7; 20]),
                event,
                tracker_id: None,
                report: Totals::default(),
            },
        };
        let post = Post::new(Target::Nobody);
        let first = post.note(&out("wss://a", AnnounceEvent::Started));
        let other = post.note(&out("wss://b", AnnounceEvent::Started));
        let again = post.note(&out("wss://a", AnnounceEvent::None));
        assert!(first.holds() && again.holds());
        assert!(!post.note(&out("wss://a", AnnounceEvent::Stopped)).holds());
        assert!(!first.holds() && !again.holds() && other.holds());
        let resumed = post.note(&out("wss://a", AnnounceEvent::Started));
        assert!(resumed.holds() && !first.holds());
        // With whoever they were for gone, so are they all.
        drop(post);
        assert!(!resumed.holds() && !other.holds());
    }

    /// One torrent's strangers leave the session's places to the others.
    #[tokio::test]
    async fn an_entry_takes_offers_at_a_rate_of_its_own() {
        let (one, other) = (Post::new(Target::Nobody), Post::new(Target::Nobody));
        let taken = (0..100).filter(|_| one.may_take()).count();
        assert!((8..20).contains(&taken), "{taken}");
        assert!(other.may_take());
    }

    /// However many strangers come, one that took our offer still finds a place.
    #[tokio::test]
    async fn those_who_took_our_offers_have_places_of_their_own() {
        let post = Post::new(Target::Nobody);
        let peer = |n: usize| PeerId([u8::try_from(n).unwrap(); 20]);
        let theirs: Vec<_> = (0..20).filter_map(|n| post.begin(peer(n), false)).collect();
        assert_eq!(theirs.len(), MAX_MEETING);
        let ours = post.begin(peer(100), true).unwrap();
        assert!(post.begin(peer(100), true).is_none(), "one at a time");
        drop((theirs, ours));
        assert!(post.begin(peer(100), false).is_some());
    }
}
