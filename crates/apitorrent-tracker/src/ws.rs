//! WebSocket trackers (`ws://`, `wss://`), as `WebTorrent` has them.
//!
//! Such a tracker names no addresses. It passes messages between peers: an announce carries
//! offers, each of which goes to some other peer of the swarm, whose answer comes back the
//! same way. The two then connect over WebRTC. The wire format is that of the
//! [`bittorrent-tracker`] package, which defines it.
//!
//! [`WebSocketTrackers`] keeps one connection per tracker and peer id, for every torrent
//! announced there, because offers from others arrive on it at any time. The connection
//! lasts while a torrent is announced on it. When it breaks, it is opened again after a
//! while, and the torrents are announced anew.
//!
//! What arrives was written by strangers and passed on by another. Messages are limited in
//! size ([`MAX_MESSAGE`]), and those a torrent has no time for are dropped.
//!
//! Certificates are checked as for HTTPS trackers (see the `tls` module). There is no proxy
//! support: callers with a proxy don't use these trackers, since the peers they lead to can't
//! be reached through it.
//!
//! [`bittorrent-tracker`]: https://github.com/webtorrent/bittorrent-tracker

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::Net;
use apitorrent_wire::PeerId;
use futures_util::{SinkExt as _, StreamExt as _};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use url::{Host, Url};

use crate::error::TrackerError;
use crate::tls::strict_tls;
use crate::types::{AnnounceEvent, AnnounceRequest, AnnounceResponse};

/// The largest message read. One carries a single offer or answer, of 1 to 2 KiB.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// The most offers in one announce. Each costs the tracker a message to another peer.
pub const MAX_OFFERS: usize = 5;

/// How long a tracker has to answer an announce.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// How long closing a connection properly may take.
const CLOSE_WITHIN: Duration = Duration::from_secs(5);

/// How often we make sure that a quiet connection still works, and how long it may say
/// nothing at all.
const PING_EVERY: Duration = Duration::from_secs(60);
const SILENCE: Duration = Duration::from_secs(150);

/// How often waiting announces and torrents nobody listens for any more are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// How long a connection waits for its first announce: one is opened a moment before, to
/// see which addresses it runs between.
const FIRST_ANNOUNCE_WITHIN: Duration = Duration::from_secs(10);

/// The first wait before a lost connection is opened again, up to twice as long by chance:
/// a tracker that restarts shouldn't hear from everyone at once. Doubled with each failure.
const RETRY_FIRST: Duration = Duration::from_secs(10);
const RETRY_MOST: Duration = Duration::from_hours(1);

/// What a tracker is assumed to want when it doesn't say: the package's own default.
const DEFAULT_INTERVAL: Duration = Duration::from_mins(2);

/// Names an offer, to its answer.
pub type OfferId = [u8; 20];

/// Whether an announce URL is a WebSocket tracker's.
pub fn is_websocket(url: &str) -> bool {
    let scheme = url.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|s| s.eq_ignore_ascii_case("ws") || s.eq_ignore_ascii_case("wss"))
}

/// The two ends of a connection to a tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ends {
    pub ours: SocketAddr,
    pub tracker: SocketAddr,
}

impl Ends {
    /// Whether what was written for one may go over the other. Each connection has a port of
    /// its own at our end.
    fn like(&self, other: &Self) -> bool {
        self.tracker == other.tracker && self.ours.ip() == other.ours.ip()
    }
}

/// A peer that the tracker brings to us. The text is a stranger's.
#[derive(Debug)]
pub enum Introduction {
    /// It would like to connect.
    Offer {
        peer: PeerId,
        sdp: String,
        ends: Ends,
        reply: Reply,
    },
    /// It took an offer of ours.
    Answer {
        peer: PeerId,
        offer: OfferId,
        sdp: String,
    },
}

/// Whether a torrent still wants to be on a tracker. An announce takes a while to get there,
/// and whoever stops the torrent meanwhile says so here, which takes no time. Clones are the
/// same one.
#[derive(Debug, Clone)]
pub struct Wanted(Arc<watch::Sender<bool>>);

impl Wanted {
    #[expect(clippy::new_without_default, reason = "it says which way it starts")]
    pub fn new() -> Self {
        Self(Arc::new(watch::Sender::new(true)))
    }

    /// Not any more, for good. An announce that hasn't been sent yet won't be.
    pub fn end(&self) {
        self.0.send_replace(false);
    }

    pub fn holds(&self) -> bool {
        *self.0.borrow()
    }

    /// Returns once it isn't.
    pub async fn ended(&self) {
        let mut wanted = self.0.subscribe();
        let _ = wanted.wait_for(|wanted| !wanted).await;
    }
}

/// What an announce brings along to meet peers.
#[derive(Debug)]
pub struct Seek {
    /// For other peers, at most [`MAX_OFFERS`].
    pub offers: Vec<(OfferId, String)>,
    /// The connection the offers were written for (see [`WebSocketTrackers::open`]). They name
    /// addresses of ours that are for this tracker only, so when the announce goes over a
    /// connection between others, they stay here. `None`: they may go anywhere.
    pub between: Option<Ends>,
    /// Where the peers that the tracker brings go.
    pub introductions: mpsc::Sender<Introduction>,
    pub wanted: Wanted,
}

impl Seek {
    /// Take the peers that come, and offer nothing.
    pub fn new(introductions: mpsc::Sender<Introduction>) -> Self {
        Self {
            offers: Vec::new(),
            between: None,
            introductions,
            wanted: Wanted::new(),
        }
    }

    /// Meet nobody: for a goodbye.
    pub fn nobody() -> Self {
        Self::new(mpsc::channel(1).0)
    }
}

/// The way back to a peer that made an offer.
#[derive(Debug)]
pub struct Reply {
    commands: mpsc::UnboundedSender<Command>,
    /// The connection the offer came over. The answer is written for it.
    ends: Ends,
    hash: Sha1Hash,
    to: PeerId,
    offer: String,
}

impl Reply {
    /// Answer. Nothing comes back: the peer connects, or doesn't.
    pub fn send(self, sdp: String) {
        let commands = self.commands.clone();
        let _ = commands.send(Command::Answer { reply: self, sdp });
    }
}

#[derive(Debug)]
enum Command {
    Open(oneshot::Sender<Result<Ends, TrackerError>>),
    Announce(Box<Announce>),
    Answer { reply: Reply, sdp: String },
}

#[derive(Debug)]
struct Announce {
    request: AnnounceRequest,
    seek: Seek,
    done: oneshot::Sender<Result<AnnounceResponse, TrackerError>>,
}

impl Announce {
    fn is_goodbye(&self) -> bool {
        self.request.event == AnnounceEvent::Stopped
    }

    /// Whether anyone still wants it sent. A goodbye always is.
    fn is_wanted(&self) -> bool {
        let heard = !self.done.is_closed() && !self.seek.introductions.is_closed();
        self.is_goodbye() || (heard && self.seek.wanted.holds())
    }
}

type Key = (String, PeerId);
type Connections = HashMap<Key, mpsc::UnboundedSender<Command>>;

#[derive(Debug)]
struct Inner {
    net: Net,
    connect_timeout: Duration,
    user_agent: HeaderValue,
    connections: Mutex<Connections>,
    /// Changed while `connections` is locked.
    on: watch::Sender<bool>,
}

/// The WebSocket trackers in use on one network interface. Clones share the connections.
#[derive(Debug, Clone)]
pub struct WebSocketTrackers {
    inner: Arc<Inner>,
}

impl WebSocketTrackers {
    /// Connections go where `net` says, and end when it changes. Nothing is opened yet.
    pub fn new(
        net: Net,
        user_agent: &str,
        connect_timeout: Duration,
    ) -> Result<Self, TrackerError> {
        Ok(Self {
            inner: Arc::new(Inner {
                net,
                connect_timeout,
                user_agent: HeaderValue::from_str(user_agent).map_err(TrackerError::network)?,
                connections: Mutex::default(),
                on: watch::Sender::new(true),
            }),
        })
    }

    /// Turn all of it on or off. Off, every connection ends, and none is made: the trackers
    /// notice that we are gone. It starts on.
    pub fn set_on(&self, on: bool) {
        let mut table = self.table();
        self.inner
            .on
            .send_if_modified(|now| std::mem::replace(now, on) != on);
        if !on {
            table.clear();
        }
    }

    pub fn is_on(&self) -> bool {
        *self.inner.on.borrow()
    }

    /// How many connections there are, open or to be opened again.
    pub fn connections(&self) -> usize {
        self.table().len()
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Connections> {
        self.inner
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hand a command to the tracker's connection, which is made if there is none, except to
    /// say goodbye: a tracker that lost us knows we are gone.
    fn command(&self, url: &str, peer_id: PeerId, command: Command) -> Result<(), TrackerError> {
        let key = (url.to_owned(), peer_id);
        let mut table = self.table();
        let command = match table.get(&key) {
            Some(connection) => match connection.send(command) {
                Ok(()) => return Ok(()),
                // It has just ended.
                Err(unsent) => unsent.0,
            },
            None => command,
        };
        if !*self.inner.on.borrow() {
            return Err(TrackerError::network("WebSocket trackers are off"));
        }
        let command = match command {
            Command::Announce(a) if a.is_goodbye() => {
                let _ = a.done.send(Ok(no_news()));
                return Ok(());
            }
            Command::Announce(a) if !a.is_wanted() => return Err(unwanted()),
            other => other,
        };
        let server = Server::parse(url)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let connection = Connection {
            trackers: self.clone(),
            key: key.clone(),
            server,
            commands: tx.downgrade(),
            swarms: HashMap::new(),
            failures: 0,
            expecting: None,
        };
        let _ = tx.send(command);
        table.insert(key, tx);
        tokio::spawn(connection.run(rx));
        Ok(())
    }

    /// Connect to a tracker, unless we are, and tell from where to where.
    pub async fn open(&self, url: &str, peer_id: PeerId) -> Result<Ends, TrackerError> {
        let (tx, rx) = oneshot::channel();
        self.command(url, peer_id, Command::Open(tx))?;
        rx.await.unwrap_or_else(|_| Err(gone()))
    }

    /// Announce. From now until the torrent is announced as stopped, peers that the tracker
    /// brings go to [`Seek::introductions`], in place of an earlier announce's. When nobody
    /// listens there any more, or it isn't [`Wanted`], the torrent is stopped by itself.
    pub async fn announce(
        &self,
        url: &str,
        request: AnnounceRequest,
        seek: Seek,
    ) -> Result<AnnounceResponse, TrackerError> {
        let (done, rx) = oneshot::channel();
        let peer_id = request.peer_id;
        let announce = Box::new(Announce {
            request,
            seek,
            done,
        });
        self.command(url, peer_id, Command::Announce(announce))?;
        rx.await.unwrap_or_else(|_| Err(gone()))
    }
}

fn unwanted() -> TrackerError {
    TrackerError::network("the torrent was stopped before it was announced")
}

fn gone() -> TrackerError {
    TrackerError::network("the connection to the tracker ended")
}

/// Where to connect.
#[derive(Debug)]
struct Server {
    url: String,
    host: String,
    port: u16,
    secure: bool,
}

impl Server {
    fn parse(url: &str) -> Result<Self, TrackerError> {
        let parsed = Url::parse(url).map_err(|e| TrackerError::InvalidUrl(e.to_string()))?;
        let secure = match parsed.scheme() {
            "ws" => false,
            "wss" => true,
            other => return Err(TrackerError::UnsupportedScheme(other.into())),
        };
        let host = match parsed.host() {
            Some(Host::Domain(name)) if !name.is_empty() => name.to_owned(),
            Some(Host::Ipv4(ip)) => ip.to_string(),
            Some(Host::Ipv6(ip)) => ip.to_string(),
            _ => return Err(TrackerError::InvalidUrl("missing host".into())),
        };
        let port = parsed.port().unwrap_or(if secure { 443 } else { 80 });
        Ok(Self {
            url: parsed.into(),
            host,
            port,
            secure,
        })
    }
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

type Socket = WebSocketStream<Box<dyn Io>>;

/// A torrent announced on a connection.
struct Swarm {
    /// The last announce, to repeat after the connection was lost.
    last: AnnounceRequest,
    introductions: mpsc::Sender<Introduction>,
    wanted: Wanted,
    /// When we saw that it isn't.
    unwanted: Option<Instant>,
    waiting: Option<Waiting>,
}

/// An announce the tracker hasn't answered yet.
struct Waiting {
    since: Instant,
    done: oneshot::Sender<Result<AnnounceResponse, TrackerError>>,
}

/// Runs one connection to one tracker, for as long as a torrent is announced there.
struct Connection {
    trackers: WebSocketTrackers,
    key: Key,
    server: Server,
    /// For the replies it gives out. Weak, or it would never see the last sender go.
    commands: mpsc::WeakUnboundedSender<Command>,
    swarms: HashMap<Sha1Hash, Swarm>,
    failures: u32,
    /// When it was last opened for an announce that hasn't come yet.
    expecting: Option<Instant>,
}

impl Connection {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let net = self.trackers.inner.net.clone();
        let mut on = self.trackers.inner.on.subscribe();
        loop {
            // A change of network ends it. The caller announces again there, by itself.
            let serving = async {
                tokio::select! {
                    biased;
                    _ = on.wait_for(|on| !on) => false,
                    () = self.serve(&mut commands) => true,
                }
            };
            let done = net.hold(serving).await == Ok(true);
            let mut table = self.trackers.table();
            // Commands are sent under this lock, so none is missed between here and the end.
            if done && !commands.is_empty() {
                continue;
            }
            commands.close();
            if table
                .get(&self.key)
                .is_some_and(mpsc::UnboundedSender::is_closed)
            {
                table.remove(&self.key);
            }
            return;
        }
    }

    async fn serve(&mut self, commands: &mut mpsc::UnboundedReceiver<Command>) {
        let mut first = commands.recv().await;
        loop {
            // Whoever this was for may have left meanwhile.
            self.forget_unheard(Duration::ZERO);
            first = first.and_then(|c| self.without_tracker(c));
            while first.is_none()
                && let Ok(c) = commands.try_recv()
            {
                first = self.without_tracker(c);
            }
            if first.is_none() && self.swarms.is_empty() {
                return;
            }
            match self.connect().await {
                Ok((socket, ends)) => {
                    self.failures = 0;
                    match self.talk(socket, ends, first.take(), commands).await {
                        Ok(()) => return,
                        Err(e) => self.lost(&e),
                    }
                }
                Err(e) => {
                    self.failures += 1;
                    let text = e.to_string();
                    tracing::debug!(tracker = %self.server.host, error = %text, "WebSocket tracker unreachable");
                    if let Some(c) = first.take().and_then(|c| self.without_tracker(c)) {
                        refuse(c, e);
                    }
                    // Those that came while we tried would fare no better.
                    while let Ok(c) = commands.try_recv() {
                        if let Some(c) = self.without_tracker(c) {
                            refuse(c, TrackerError::network(text.clone()));
                        }
                    }
                }
            }
            self.forget_unheard(Duration::ZERO);
            if self.swarms.is_empty() {
                return;
            }
            let wait = RETRY_FIRST * 2_u32.saturating_pow(self.failures.min(12));
            let wait = wait.min(RETRY_MOST).mul_f64(rand::random_range(1.0..2.0));
            let until = Instant::now() + wait;
            while first.is_none() && !self.swarms.is_empty() {
                tokio::select! {
                    // Someone asks now, and has limits of its own on how often.
                    c = commands.recv() => match c {
                        Some(c) => first = self.without_tracker(c),
                        None => return,
                    },
                    () = tokio::time::sleep_until(until) => break,
                }
            }
        }
    }

    /// Do what needs no connection, while there is none. Returns what does need one.
    fn without_tracker(&mut self, command: Command) -> Option<Command> {
        match command {
            // A tracker that lost us knows we are gone.
            Command::Announce(a) if a.is_goodbye() => {
                self.swarms.remove(&a.request.info_hash);
                let _ = a.done.send(Ok(no_news()));
                None
            }
            Command::Announce(a) if !a.is_wanted() => {
                let _ = a.done.send(Err(unwanted()));
                None
            }
            // The peer's offer went with the connection it came over.
            Command::Answer { .. } => None,
            c => Some(c),
        }
    }

    async fn connect(&self) -> Result<(Socket, Ends), TrackerError> {
        let inner = &self.trackers.inner;
        let within = inner.connect_timeout;
        let server = &self.server;
        let connecting = async {
            let addrs = inner.net.resolve(&server.host, server.port).await;
            let addrs = addrs.map_err(TrackerError::network)?;
            let tcp = inner.net.connect_any(&addrs, within).await;
            let tcp = tcp.map_err(TrackerError::network)?;
            let _ = tcp.set_nodelay(true);
            let ends = Ends {
                ours: tcp.local_addr().map_err(TrackerError::network)?,
                tracker: tcp.peer_addr().map_err(TrackerError::network)?,
            };
            let io: Box<dyn Io> = if server.secure {
                let mut tls = strict_tls(inner.net.is_bound())?;
                tls.alpn_protocols = vec![b"http/1.1".to_vec()];
                let name =
                    ServerName::try_from(server.host.clone()).map_err(TrackerError::network)?;
                let connector = tokio_rustls::TlsConnector::from(Arc::new(tls));
                let tls = connector.connect(name, tcp).await;
                Box::new(tls.map_err(TrackerError::network)?)
            } else {
                Box::new(tcp)
            };
            let mut request = server.url.as_str().into_client_request().map_err(failed)?;
            request
                .headers_mut()
                .insert("user-agent", inner.user_agent.clone());
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_MESSAGE))
                .max_frame_size(Some(MAX_MESSAGE));
            let opening = tokio_tungstenite::client_async_with_config(request, io, Some(config));
            let (socket, _) = opening.await.map_err(failed)?;
            Ok((socket, ends))
        };
        // Every step has its share: a name to look up, a connection, and two handshakes.
        tokio::time::timeout(within * 2, connecting)
            .await
            .map_err(|_| TrackerError::Timeout)?
    }

    /// Every announce under way fails; the torrents stay, to be announced again.
    fn lost(&mut self, error: &TrackerError) {
        tracing::debug!(tracker = %self.server.host, %error, "WebSocket tracker lost");
        let text = error.to_string();
        for swarm in self.swarms.values_mut() {
            if let Some(waiting) = swarm.waiting.take() {
                let _ = waiting.done.send(Err(TrackerError::network(text.clone())));
            }
        }
    }

    /// Torrents nobody listens for any more, and those that aren't wanted. The latter have
    /// `grace` to say goodbye themselves, with their last numbers.
    fn forget_unheard(&mut self, grace: Duration) -> Vec<AnnounceRequest> {
        let over = |s: &mut Swarm| {
            if s.wanted.holds() {
                return s.introductions.is_closed() && s.waiting.is_none();
            }
            s.unwanted.get_or_insert_with(Instant::now).elapsed() >= grace
        };
        self.swarms
            .extract_if(|_, s| over(s))
            .map(|(_, s)| s.last)
            .collect()
    }

    /// Talk to the tracker until nothing is announced there (`Ok`) or the connection breaks.
    async fn talk(
        &mut self,
        mut socket: Socket,
        ends: Ends,
        first: Option<Command>,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), TrackerError> {
        self.forget_unheard(Duration::ZERO);
        // It forgot us with the last connection. Offers wait for the next announce.
        for swarm in self.swarms.values() {
            let again = AnnounceRequest {
                event: AnnounceEvent::Started,
                ..swarm.last.clone()
            };
            send(&mut socket, &announce_message(&again, &[])).await?;
        }
        if let Some(command) = first {
            self.obey(&mut socket, ends, command).await?;
        }
        let mut heard = Instant::now();
        let mut pinged = Instant::now();
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            self.expecting
                .take_if(|since| since.elapsed() > FIRST_ANNOUNCE_WITHIN);
            if self.swarms.is_empty() && commands.is_empty() && self.expecting.is_none() {
                let _ = tokio::time::timeout(CLOSE_WITHIN, socket.close(None)).await;
                return Ok(());
            }
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => self.obey(&mut socket, ends, command).await?,
                    None => return Ok(()),
                },
                message = socket.next() => {
                    let message = message.ok_or_else(gone)?.map_err(failed)?;
                    heard = Instant::now();
                    match message {
                        Message::Text(text) => self.hear(text.as_bytes(), ends),
                        Message::Binary(bytes) => self.hear(&bytes, ends),
                        Message::Close(_) => return Err(gone()),
                        _ => {}
                    }
                }
                _ = look.tick() => {
                    if heard.elapsed() > SILENCE {
                        return Err(TrackerError::Timeout);
                    }
                    if pinged.elapsed() > PING_EVERY {
                        pinged = Instant::now();
                        push(&mut socket, Message::Ping(Vec::new().into())).await?;
                    }
                    for swarm in self.swarms.values_mut() {
                        if let Some(w) = swarm.waiting.take_if(|w| w.since.elapsed() > ANSWER_WITHIN) {
                            let _ = w.done.send(Err(TrackerError::Timeout));
                        }
                    }
                    for last in self.forget_unheard(LOOK_EVERY) {
                        let bye = AnnounceRequest { event: AnnounceEvent::Stopped, ..last };
                        send(&mut socket, &announce_message(&bye, &[])).await?;
                    }
                }
            }
        }
    }

    async fn obey(
        &mut self,
        socket: &mut Socket,
        ends: Ends,
        command: Command,
    ) -> Result<(), TrackerError> {
        match command {
            Command::Open(tx) => {
                let _ = tx.send(Ok(ends));
                self.expecting = Some(Instant::now());
                Ok(())
            }
            Command::Answer { reply, sdp } => {
                let swarm = self.swarms.get(&reply.hash);
                let Some(swarm) = swarm.filter(|s| s.wanted.holds()) else {
                    return Ok(());
                };
                if !reply.ends.like(&ends) {
                    return Ok(());
                }
                let answer = answer_message(&reply, &sdp, &swarm.last);
                send(socket, &answer).await
            }
            Command::Announce(a) if !a.is_wanted() => {
                let _ = a.done.send(Err(unwanted()));
                Ok(())
            }
            Command::Announce(announce) => {
                let Announce {
                    request,
                    seek,
                    done,
                } = *announce;
                self.expecting = None;
                let mut offers = seek.offers;
                offers.truncate(MAX_OFFERS);
                if seek.between.is_some_and(|b| !b.like(&ends)) {
                    offers.clear();
                }
                let hash = request.info_hash;
                let message = announce_message(&request, &offers);
                if request.event == AnnounceEvent::Stopped {
                    self.swarms.remove(&hash);
                    let sent = send(socket, &message).await;
                    // The answer says nothing, and there may be nobody left to hear it.
                    let _ = done.send(Ok(no_news()));
                    return sent;
                }
                let waiting = Waiting {
                    since: Instant::now(),
                    done,
                };
                self.swarms.insert(
                    hash,
                    Swarm {
                        last: request,
                        introductions: seek.introductions,
                        wanted: seek.wanted,
                        unwanted: None,
                        waiting: Some(waiting),
                    },
                );
                send(socket, &message).await
            }
        }
    }

    fn hear(&mut self, message: &[u8], ends: Ends) {
        let Some(heard) = read_message(message) else {
            tracing::debug!(tracker = %self.server.host, "WebSocket tracker sent something unreadable");
            return;
        };
        let swarm = match &heard.hash {
            Some(hash) => self.swarms.get_mut(hash),
            // A complaint about a message it couldn't read. The first one waiting, likely.
            None => self
                .swarms
                .values_mut()
                .filter(|s| s.waiting.is_some())
                .min_by_key(|s| s.waiting.as_ref().map(|w| w.since)),
        };
        let Some(swarm) = swarm else { return };
        let introduction = match heard.news {
            News::Answered(answer) => {
                if let Some(waiting) = swarm.waiting.take() {
                    let _ = waiting.done.send(answer);
                }
                return;
            }
            News::Offer { peer, offer, sdp } => {
                let (Some(commands), Some(hash)) = (self.commands.upgrade(), heard.hash) else {
                    return;
                };
                Introduction::Offer {
                    peer,
                    sdp,
                    ends,
                    reply: Reply {
                        commands,
                        ends,
                        hash,
                        to: peer,
                        offer,
                    },
                }
            }
            News::Answer { peer, offer, sdp } => Introduction::Answer { peer, offer, sdp },
        };
        let (Introduction::Offer { peer, .. } | Introduction::Answer { peer, .. }) = &introduction;
        if *peer != swarm.last.peer_id && swarm.wanted.holds() {
            // A torrent that has its hands full misses it.
            let _ = swarm.introductions.try_send(introduction);
        }
    }
}

/// Fail what a command waits for.
fn refuse(command: Command, error: TrackerError) {
    match command {
        Command::Open(tx) => {
            let _ = tx.send(Err(error));
        }
        Command::Announce(a) => {
            let _ = a.done.send(Err(error));
        }
        Command::Answer { .. } => {}
    }
}

fn failed(e: tungstenite::Error) -> TrackerError {
    match e {
        tungstenite::Error::Http(response) => TrackerError::HttpStatus(response.status().as_u16()),
        tungstenite::Error::Capacity(_) => TrackerError::ResponseTooLarge { limit: MAX_MESSAGE },
        e => TrackerError::network(e),
    }
}

async fn send(socket: &mut Socket, message: &Value) -> Result<(), TrackerError> {
    push(socket, Message::Text(message.to_string().into())).await
}

/// Send within a time: a tracker that takes nothing any more isn't waited for.
async fn push(socket: &mut Socket, message: Message) -> Result<(), TrackerError> {
    tokio::time::timeout(ANSWER_WITHIN, socket.send(message))
        .await
        .map_err(|_| TrackerError::Timeout)?
        .map_err(failed)
}

fn no_news() -> AnnounceResponse {
    AnnounceResponse {
        interval: DEFAULT_INTERVAL,
        min_interval: None,
        peers: Vec::new(),
        seeders: None,
        leechers: None,
        tracker_id: None,
        warning: None,
        external_ip: None,
        quirks: Vec::new(),
    }
}

// ----- the messages --------------------------------------------------------------------------

/// Bytes as the protocol writes them: a string with one character for each.
fn binary(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn from_binary(value: &Value) -> Option<[u8; 20]> {
    let mut out = [0; 20];
    let mut chars = value.as_str()?.chars();
    for byte in &mut out {
        *byte = u8::try_from(chars.next()?).ok()?;
    }
    chars.next().is_none().then_some(out)
}

fn announce_message(r: &AnnounceRequest, offers: &[(OfferId, String)]) -> Value {
    let mut out = json!({
        "action": "announce",
        "info_hash": binary(r.info_hash.as_bytes()),
        "peer_id": binary(&r.peer_id.0),
        "uploaded": r.uploaded,
        "downloaded": r.downloaded,
        "left": r.left,
        // How many offers it may pass on, which is how many there are.
        "numwant": offers.len(),
    });
    if let Some(event) = r.event.http_name() {
        out["event"] = event.into();
    }
    if let Some(id) = &r.tracker_id {
        out["trackerid"] = id.as_str().into();
    }
    if !offers.is_empty() {
        out["offers"] = offers
            .iter()
            .map(|(id, sdp)| {
                json!({ "offer_id": binary(id), "offer": { "type": "offer", "sdp": sdp } })
            })
            .collect();
    }
    out
}

fn answer_message(reply: &Reply, sdp: &str, last: &AnnounceRequest) -> Value {
    let mut out = json!({
        "action": "announce",
        "info_hash": binary(reply.hash.as_bytes()),
        "peer_id": binary(&last.peer_id.0),
        "to_peer_id": binary(&reply.to.0),
        "offer_id": reply.offer,
        "answer": { "type": "answer", "sdp": sdp },
    });
    if let Some(id) = &last.tracker_id {
        out["trackerid"] = id.as_str().into();
    }
    out
}

/// A message, read.
struct Heard {
    hash: Option<Sha1Hash>,
    news: News,
}

enum News {
    Answered(Result<AnnounceResponse, TrackerError>),
    Offer {
        peer: PeerId,
        /// As the peer wrote it: only it has to understand it.
        offer: String,
        sdp: String,
    },
    Answer {
        peer: PeerId,
        offer: OfferId,
        sdp: String,
    },
}

/// Read a message of the tracker's. `None` for one that isn't about an announce.
fn read_message(message: &[u8]) -> Option<Heard> {
    let value: Value = serde_json::from_slice(message).ok()?;
    let hash = value.get("info_hash").and_then(from_binary).map(Sha1Hash);
    if let Some(reason) = value.get("failure reason") {
        let reason = reason.as_str().unwrap_or("it didn't say why").to_owned();
        let news = News::Answered(Err(TrackerError::Failure(reason)));
        return Some(Heard { hash, news });
    }
    if value.get("action")?.as_str()? != "announce" {
        return None;
    }
    hash?;
    let sdp = |v: &Value, kind: &str| {
        let sdp = v.get("sdp")?.as_str()?.to_owned();
        (v.get("type")?.as_str()? == kind).then_some(sdp)
    };
    let peer = || value.get("peer_id").and_then(from_binary).map(PeerId);
    let news = if let Some(offer) = value.get("offer") {
        News::Offer {
            peer: peer()?,
            offer: value
                .get("offer_id")?
                .as_str()
                .filter(|s| s.len() <= 256)?
                .to_owned(),
            sdp: sdp(offer, "offer")?,
        }
    } else if let Some(answer) = value.get("answer") {
        News::Answer {
            peer: peer()?,
            offer: value.get("offer_id").and_then(from_binary)?,
            sdp: sdp(answer, "answer")?,
        }
    } else {
        let count = |k: &str| value.get(k)?.as_u64().and_then(|n| u32::try_from(n).ok());
        let seconds = |k: &str| {
            let s = value.get(k)?.as_f64()?;
            // Beyond a day it is nonsense, and is cut to a day.
            (s > 0.0).then(|| Duration::from_secs_f64(s.min(86_400.0)))
        };
        let text = |k: &str| value.get(k)?.as_str().map(str::to_owned);
        News::Answered(Ok(AnnounceResponse {
            interval: seconds("interval").unwrap_or(DEFAULT_INTERVAL),
            min_interval: seconds("min interval"),
            seeders: count("complete"),
            leechers: count("incomplete"),
            tracker_id: text("tracker id").filter(|s| s.len() <= 1024),
            warning: text("warning message"),
            ..no_news()
        }))
    };
    Some(Heard { hash, news })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(event: AnnounceEvent) -> AnnounceRequest {
        AnnounceRequest {
            info_hash: Sha1Hash([0xe9; 20]),
            peer_id: PeerId(*b"-AT0400-\0\x7f\x80\xff56789012"),
            port: 6881,
            uploaded: 1,
            downloaded: 2,
            left: 3,
            event,
            num_want: Some(50),
            key: 9,
            tracker_id: None,
        }
    }

    #[test]
    fn urls() {
        for url in ["ws://a", "wss://a/x", "WSS://a"] {
            assert!(is_websocket(url), "{url}");
        }
        for url in ["http://a", "wss", "udp://ws://", ""] {
            assert!(!is_websocket(url), "{url}");
        }
        let s = Server::parse("wss://tracker.example/announce?x=1").unwrap();
        assert_eq!((s.host.as_str(), s.port), ("tracker.example", 443));
        let s = Server::parse("ws://[::1]:8000").unwrap();
        assert_eq!((s.host.as_str(), s.port, s.secure), ("::1", 8000, false));
        assert!(matches!(
            Server::parse("http://a"),
            Err(TrackerError::UnsupportedScheme(_))
        ));
    }

    /// Bytes above 127 are characters of their own, not UTF-8 of something else.
    #[test]
    fn an_announce_is_what_the_package_reads() {
        let m = announce_message(
            &request(AnnounceEvent::Started),
            &[([0xff; 20], "v=0".into())],
        );
        let hash = m["info_hash"].as_str().unwrap();
        assert_eq!(hash.chars().count(), 20);
        assert!(hash.chars().all(|c| c == '\u{e9}'));
        assert_eq!(
            from_binary(&m["peer_id"]).unwrap(),
            request(AnnounceEvent::None).peer_id.0
        );
        assert_eq!((&m["event"], &m["numwant"]), (&json!("started"), &json!(1)));
        assert_eq!(
            m["offers"][0]["offer"],
            json!({"type": "offer", "sdp": "v=0"})
        );
        // It says nothing of our port, which is not one the tracker could name.
        assert!(m.get("port").is_none());
        let plain = announce_message(&request(AnnounceEvent::None), &[]);
        assert!(plain.get("offers").is_none() && plain.get("event").is_none());
    }

    #[test]
    fn reads_the_answers() {
        let hash = binary(&[0xe9; 20]);
        let m = json!({"action": "announce", "info_hash": hash, "complete": 3, "incomplete": 4, "interval": 120});
        let heard = read_message(m.to_string().as_bytes()).unwrap();
        assert_eq!(heard.hash, Some(Sha1Hash([0xe9; 20])));
        let News::Answered(Ok(r)) = heard.news else {
            panic!("an answer")
        };
        assert_eq!((r.seeders, r.leechers), (Some(3), Some(4)));
        assert_eq!(r.interval, Duration::from_mins(2));

        let heard = read_message(br#"{"failure reason":"invalid info_hash"}"#).unwrap();
        assert!(heard.hash.is_none());
        assert!(matches!(
            heard.news,
            News::Answered(Err(TrackerError::Failure(r))) if r == "invalid info_hash"
        ));
        let odd = json!({"action": "announce", "info_hash": hash, "interval": 1e300});
        let News::Answered(Ok(r)) = read_message(odd.to_string().as_bytes()).unwrap().news else {
            panic!("an answer")
        };
        assert_eq!(r.interval, Duration::from_hours(24));
    }

    #[test]
    fn reads_introductions() {
        let id = |b: u8| binary(&[b; 20]);
        let offer = json!({
            "action": "announce", "info_hash": id(1), "peer_id": id(2), "offer_id": "any",
            "offer": {"type": "offer", "sdp": "v=0"},
        });
        let read = |v: &Value| read_message(v.to_string().as_bytes()).map(|h| h.news);
        assert!(matches!(
            read(&offer),
            Some(News::Offer { peer: PeerId(p), offer, sdp })
                if p == [2; 20] && offer == "any" && sdp == "v=0"
        ));
        let answer = json!({
            "action": "announce", "info_hash": id(1), "peer_id": id(2), "offer_id": id(0xf0),
            "answer": {"type": "answer", "sdp": "v=0"},
        });
        assert!(matches!(
            read(&answer),
            Some(News::Answer { offer, .. }) if offer == [0xf0; 20]
        ));
        for (field, bad) in [
            ("peer_id", json!("short")),
            ("peer_id", json!("\u{100}".repeat(20))),
            ("offer_id", json!(7)),
            ("offer", json!("v=0")),
            ("offer", json!({"type": "answer", "sdp": "v=0"})),
            ("info_hash", json!(null)),
            ("action", json!("scrape")),
        ] {
            let mut m = offer.clone();
            m[field] = bad;
            assert!(read(&m).is_none(), "{m}");
        }
        assert!(read_message(b"[]").is_none());
        assert!(read_message(b"\xff").is_none());
    }
}
