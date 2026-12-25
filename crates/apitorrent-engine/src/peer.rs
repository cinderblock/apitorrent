//! Peer connection tasks: socket I/O only.
//!
//! A connection does the handshake, then shuttles messages between the socket and its
//! torrent's actor. Every protocol decision is made by the actor.

use apitorrent_text::{Text, text};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::BytesMut;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_mse::{MseConfig, MseStream, Policy};
use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, Target};
use apitorrent_utp::{StatsHandle, UtpSocket};
use apitorrent_wire::{Decoder, HANDSHAKE_LEN, Handshake, Message, PeerId, Reserved};

use crate::address::{PeerAddr, Transport};
use crate::limits::{Direction, Throttle};
use crate::picker::PeerKey;
use crate::route::Lease;
use crate::ssl::{self, Tls};
use crate::uplink::Told;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A peer that sends nothing (not even a keep-alive) for this long is dropped.
const IDLE_TIMEOUT: Duration = Duration::from_secs(150);
/// We send a keep-alive after this long without sending anything.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(60);

/// Between a peer's acknowledging that our old connection closed and our handshake on a new one:
/// time for its torrent to let go of the old one, or it drops the new one as a second.
/// Transmission does that every 500 ms (`tr_peerMgr::reconnect_pulse`), libtorrent at once.
const SETTLE: Duration = Duration::from_millis(600);

/// From a connection to its torrent.
#[derive(Debug)]
pub(crate) enum PeerEvent {
    /// The handshake is done and the connection is ready for messages.
    Ready {
        reserved: Reserved,
        peer_id: PeerId,
        link: Link,
        tx: mpsc::UnboundedSender<PeerCmd>,
        buffers: Arc<Buffers>,
    },
    Message(Message),
    /// This many bytes of piece data went out on the socket, freeing that much of the
    /// peer's send budget.
    Sent {
        bytes: u64,
    },
    /// The connection is gone. Always the last event for a key.
    Closed {
        reason: Text,
    },
}

/// From a torrent to a connection.
#[derive(Debug)]
pub(crate) enum PeerCmd {
    Send(Message),
    Close,
}

pub(crate) type EventTx = mpsc::Sender<(PeerKey, PeerEvent)>;

/// The bytes a connection's task holds in its read and write buffers, for the memory
/// breakdown. The task writes them; the torrent reads them.
#[derive(Debug, Default)]
pub(crate) struct Buffers {
    read: AtomicU64,
    write: AtomicU64,
}

impl Buffers {
    pub(crate) fn bytes(&self) -> u64 {
        self.read.load(Ordering::Relaxed) + self.write.load(Ordering::Relaxed)
    }
}

fn another_network() -> Text {
    text!("this peer is on another network")
}

/// The write buffer's usual size. Batching grows it to several times this; a connection
/// that goes quiet gives the extra back.
const WRITE_BUFFER: usize = 64 * 1024;

/// Any byte stream a peer connection can run over: a [`Transport`]'s, or one wrapped in
/// encryption.
pub(crate) trait PeerIo: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> PeerIo for T {}

/// A connection's stream, whatever it is underneath.
pub(crate) type BoxIo = Box<dyn PeerIo>;

/// What a connection runs over, for the peer list.
#[derive(Debug, Clone, Default)]
pub(crate) struct Link {
    pub(crate) transport: Transport,
    /// The payload is encrypted: by the transport, with TLS, or with RC4 (MSE). An MSE connection that
    /// settled on plaintext only obfuscated its handshake, so it doesn't count.
    pub(crate) encrypted: bool,
    /// The state of a uTP connection we opened.
    pub(crate) utp: Option<StatsHandle>,
}

/// A connection an [`Overlay`] is opening.
pub(crate) type Connecting<'a> = Pin<Box<dyn Future<Output = Result<BoxIo, Text>> + Send + 'a>>;

/// An announce an [`Overlay`] is making.
pub(crate) type Announcing<'a> = Pin<Box<dyn Future<Output = Result<Told, Text>> + Send + 'a>>;

/// A network with addresses of its own, for peers that no socket of ours reaches.
pub(crate) trait Overlay: std::fmt::Debug + Send + Sync {
    /// Connect to a peer there. It gives up by itself.
    fn connect<'a>(&'a self, to: &'a PeerAddr) -> Connecting<'a>;

    /// Announce to a tracker there.
    fn announce<'a>(
        &'a self,
        url: &'a str,
        req: &'a apitorrent_tracker::AnnounceRequest,
    ) -> Announcing<'a>;
}

impl Transport {
    /// Whether it encrypts from end to end by itself. BitTorrent's own encryption (MSE) adds
    /// nothing there, and isn't used.
    pub(crate) fn encrypts(self) -> bool {
        match self {
            Self::Tcp | Self::Utp => false,
            Self::I2p | Self::WebRtc => true,
        }
    }

    /// How long a peer has to answer our handshake, or to send its own.
    pub(crate) fn handshake_timeout(self) -> Duration {
        match self {
            Self::Tcp | Self::Utp => HANDSHAKE_TIMEOUT,
            // A round trip takes seconds.
            Self::I2p => Duration::from_mins(1),
            Self::WebRtc => Duration::from_secs(25),
        }
    }
}

/// How outgoing connections are made: which transports, in which order, and whether to
/// encrypt.
#[derive(Debug)]
pub(crate) struct Dialer {
    /// The uTP sockets on the peer port, one per address family it listens on; none when
    /// uTP is off. Replaced when the network changes.
    pub(crate) utp: std::sync::RwLock<Vec<UtpSocket>>,
    /// Where connections go.
    pub(crate) net: Net,
    /// Try uTP before TCP. Either way the other is the fallback.
    pub(crate) prefer_utp: bool,
    /// Changeable while running; connections already open keep what they settled on. Shared by
    /// the session's dialers, as are the proxy and our peer ids.
    pub(crate) encryption: Arc<std::sync::Mutex<Policy>>,
    /// Told of every uTP dial, whose answers can't prove the port open.
    pub(crate) reach: std::sync::Arc<crate::reachability::Reachability>,
    /// Connect through this proxy, over TCP only. Changeable while running.
    pub(crate) proxy: Arc<std::sync::Mutex<Option<Arc<Proxy>>>>,
    /// Every peer id that is ours, on any uplink.
    pub(crate) ours: Arc<std::sync::RwLock<std::collections::HashSet<PeerId>>>,
    /// Where peers without an IP address are. With one, those are the only peers it dials.
    pub(crate) overlay: Option<Arc<dyn Overlay>>,
}

impl Dialer {
    /// The uTP socket that can reach `addr`: the one of its address family.
    pub(crate) fn utp_for(&self, addr: SocketAddr) -> Option<UtpSocket> {
        self.utp
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|s| reaches(s.local_addr(), addr))
            .cloned()
    }

    /// Use these uTP sockets from now on. Returns the ones before.
    pub(crate) fn set_utp(&self, sockets: Vec<UtpSocket>) -> Vec<UtpSocket> {
        let mut utp = self
            .utp
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::replace(&mut utp, sockets)
    }

    pub(crate) fn encryption(&self) -> Policy {
        *self
            .encryption
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The uTP sockets in use.
    pub(crate) fn sockets(&self) -> Vec<UtpSocket> {
        self.utp
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn is_ours(&self, id: &PeerId) -> bool {
        self.ours
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(id)
    }

    pub(crate) fn proxy(&self) -> Option<Arc<Proxy>> {
        self.proxy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The transports to try for `addr`, in order; none for a peer on another network. One that
    /// PEX says doesn't speak uTP gets TCP first, so it doesn't cost a uTP connect timeout.
    fn order(&self, addr: &PeerAddr, hint: UtpHint) -> &'static [Transport] {
        use Transport::{I2p, Tcp, Utp};
        let addr = match (addr, &self.overlay) {
            (PeerAddr::Ip(addr), None) => *addr,
            (PeerAddr::I2p(_), Some(_)) => return &[I2p],
            _ => return &[],
        };
        // uTP can't go through a proxy.
        let utp = self.proxy().is_none() && self.utp_for(addr).is_some();
        if hint == UtpHint::Only {
            return if utp { &[Utp] } else { &[] };
        }
        match (utp, self.prefer_utp && hint != UtpHint::No) {
            (false, _) => &[Tcp],
            (true, true) => &[Utp, Tcp],
            (true, false) => &[Tcp, Utp],
        }
    }

    /// Open the transport alone. A uTP connection comes with a handle to its state.
    pub(crate) async fn open(
        &self,
        addr: &PeerAddr,
        over: Transport,
    ) -> Result<(BoxIo, Option<StatsHandle>), Text> {
        let addr = match (addr, &self.overlay) {
            (PeerAddr::Ip(addr), None) => *addr,
            (PeerAddr::I2p(_), Some(overlay)) => {
                return Ok((overlay.connect(addr).await?, None));
            }
            _ => return Err(another_network()),
        };
        let utp = over == Transport::Utp;
        // Checked here too, so a proxy set since `order` was asked is never gone around.
        if let Some(proxy) = self.proxy() {
            if utp {
                return Err(text!("uTP is off while peers go through the proxy"));
            }
            let target = Target::Addr(addr);
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, proxy.connect(&self.net, &target))
                .await
                .map_err(|_| text!("connect through the proxy timed out"))?
                .map_err(|e| text!("connect through the proxy failed"; e))?;
            let _ = stream.set_nodelay(true);
            return Ok((Box::new(stream), None));
        }
        if utp {
            // The socket gives up on its own, after `SessionConfig::utp_connect_timeout`.
            let socket = self.utp_for(addr).ok_or_else(|| text!("uTP is off"))?;
            self.reach.dialed_utp(addr.ip(), std::time::Instant::now());
            let stream = socket
                .connect(addr)
                .await
                .map_err(|e| text!("connect failed"; e))?;
            let stats = stream.stats_handle();
            Ok((Box::new(stream), Some(stats)))
        } else {
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, self.net.connect(addr))
                .await
                .map_err(|_| text!("connect timed out"))?
                .map_err(|e| text!("connect failed"; e))?;
            let _ = stream.set_nodelay(true);
            Ok((Box::new(stream), None))
        }
    }

    /// Connect over one transport and exchange handshakes: through MSE when the policy says so,
    /// and again in plain BitTorrent when that fails and the policy allows it (some peers close
    /// a connection they can't read). With `tls`, through that and nothing else. `opened` is a
    /// connection to use rather than open one.
    async fn handshake_over(
        &self,
        addr: &PeerAddr,
        ours: &Handshake,
        transport: Transport,
        tls: Option<&Arc<Tls>>,
        opened: Option<BoxIo>,
    ) -> Result<(BoxIo, Handshake, Link), Text> {
        let policy = self.encryption();
        let patience = transport.handshake_timeout();
        let (mut io, mut utp) = match opened {
            Some(io) => (io, None),
            None => self.open(addr, transport).await?,
        };
        if let Some(tls) = tls {
            io = ssl::connect(io, patience, tls.client.clone(), ours.info_hash).await?;
        } else if policy.initiates_mse() && !transport.encrypts() {
            let config = MseConfig::new(policy);
            match MseStream::connect(io, ours.info_hash, &ours.encode(), config).await {
                Ok(mut stream) => {
                    let theirs = read_handshake(&mut stream, patience).await?;
                    let link = Link {
                        transport,
                        encrypted: stream.encryption().is_rc4(),
                        utp,
                    };
                    return Ok((Box::new(stream), theirs, link));
                }
                Err(e) if !policy.retry_plaintext() => {
                    return Err(text!("encryption handshake failed"; e));
                }
                Err(e) => {
                    tracing::trace!(%addr, error = %e, "encryption failed, retrying in plaintext");
                    (io, utp) = self.open(addr, transport).await?;
                }
            }
        }
        let sent = async {
            io.write_all(&ours.encode()).await?;
            io.flush().await
        };
        sent.await.map_err(|e| text!("handshake write failed"; e))?;
        let theirs = read_handshake(&mut io, patience).await?;
        let link = Link {
            transport,
            encrypted: transport.encrypts() || tls.is_some(),
            utp,
        };
        Ok((io, theirs, link))
    }

    /// Connect to `addr` and exchange handshakes, over each transport in turn until one
    /// works.
    async fn dial(
        &self,
        addr: &PeerAddr,
        ours: &Handshake,
        hint: UtpHint,
        tls: Option<&Arc<Tls>>,
    ) -> Result<(BoxIo, Handshake, Link), Text> {
        let order = self.order(addr, hint);
        if order.is_empty() {
            return Err(if hint == UtpHint::Only {
                text!("a holepunch needs uTP, which can't reach this address")
            } else {
                another_network()
            });
        }
        let mut errors = Vec::new();
        for &transport in order {
            match self.handshake_over(addr, ours, transport, tls, None).await {
                Ok(done) => return Ok(done),
                Err(e) => {
                    tracing::debug!(%addr, %transport, error = %e, "dial attempt failed");
                    errors.push(text!(
                        "{transport}: {why}",
                        transport = transport.to_string(),
                        why = e
                    ));
                }
            }
        }
        Err(apitorrent_text::in_a_row(errors))
    }
}

/// Whether a UDP socket bound to `local` can send to `remote`: the same address family,
/// and not from loopback to elsewhere. (TCP has no such limit, since outgoing TCP doesn't
/// use the listen socket.)
fn reaches(local: SocketAddr, remote: SocketAddr) -> bool {
    local.is_ipv4() == remote.is_ipv4() && (!local.ip().is_loopback() || remote.ip().is_loopback())
}

/// What PEX (BEP 11) said about a peer's uTP support.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum UtpHint {
    /// Nobody said (a tracker, the DHT, a magnet link).
    #[default]
    Unknown,
    /// The `0x04` flag was set.
    Yes,
    /// PEX listed the peer without the flag.
    No,
    /// uTP and nothing else: a holepunch (BEP 55), where the peer dials us at the same
    /// time, so each side's NAT lets the other's packets in.
    Only,
}

/// Whether the handshake a peer sent back answers ours. A hybrid torrent dialed under its
/// v1 hash with our v2 bit set may be answered under its truncated v2 hash (`upgrade`):
/// BEP 52's upgrade to the v2 swarm. libtorrent 2.x does this, and leaves the v2 bit out
/// of its own answer, so only ours is required.
pub(crate) fn check_answer(
    ours: &Handshake,
    theirs: &Handshake,
    upgrade: Option<Sha1Hash>,
) -> Result<(), Text> {
    let upgraded = ours.reserved.v2() && upgrade.is_some_and(|v2| v2 == theirs.info_hash);
    if theirs.info_hash != ours.info_hash && !upgraded {
        return Err(text!("peer answered for a different torrent"));
    }
    if theirs.peer_id == ours.peer_id {
        return Err(text!("connected to ourselves"));
    }
    Ok(())
}

/// Connect to `addr`, handshake, and run the connection until it closes. `upgrade` is the
/// truncated v2 hash of a hybrid torrent, which the peer may answer under (see
/// [`check_answer`]). An SSL torrent's peers are met with `tls`. `opened` is a TCP connection to
/// the peer to try first, on which nothing was said yet.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_outbound(
    addr: PeerAddr,
    opened: Option<BoxIo>,
    hint: UtpHint,
    ours: Handshake,
    upgrade: Option<Sha1Hash>,
    tls: Option<Arc<Tls>>,
    key: PeerKey,
    max_message: u32,
    events: EventTx,
    throttle: Arc<Throttle>,
    lease: Lease,
) {
    let dialer = &lease.uplink.dialer;
    let dial = async {
        let mut answer = None;
        if let Some(tcp) = opened {
            tokio::time::sleep(SETTLE).await;
            let over = Transport::Tcp;
            let tried = dialer.handshake_over(&addr, &ours, over, tls.as_ref(), Some(tcp));
            match tried.await {
                Ok(done) => answer = Some(done),
                Err(e) => tracing::debug!(%addr, error = %e, "the open TCP connection failed"),
            }
        }
        let (stream, theirs, link) = match answer {
            Some(done) => done,
            None => dialer.dial(&addr, &ours, hint, tls.as_ref()).await?,
        };
        check_answer(&ours, &theirs, upgrade)?;
        if dialer.is_ours(&theirs.peer_id) {
            return Err(text!("connected to ourselves"));
        }
        Ok((stream, theirs, link))
    };
    match lease
        .hold(dial)
        .await
        .unwrap_or_else(|changed| Err(Text::raw(changed)))
    {
        Ok((stream, theirs, link)) => {
            run_connected(
                stream,
                theirs.reserved,
                theirs.peer_id,
                link,
                key,
                max_message,
                events,
                throttle,
                &lease,
            )
            .await;
        }
        Err(reason) => {
            let _ = events.send((key, PeerEvent::Closed { reason })).await;
        }
    }
}

/// Run an accepted connection whose handshake has already been read; `ours` is sent here,
/// unless that is done too.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_inbound(
    mut stream: BoxIo,
    theirs: Handshake,
    link: Link,
    ours: Option<Handshake>,
    key: PeerKey,
    max_message: u32,
    events: EventTx,
    throttle: Arc<Throttle>,
    lease: Lease,
) {
    if lease.uplink.dialer.is_ours(&theirs.peer_id) {
        let reason = text!("connected to ourselves");
        let _ = events.send((key, PeerEvent::Closed { reason })).await;
        return;
    }
    let sent = async {
        let Some(ours) = ours else { return Ok(()) };
        stream.write_all(&ours.encode()).await?;
        stream.flush().await
    };
    if let Err(e) = sent.await {
        let reason = text!("handshake write failed"; e);
        let _ = events.send((key, PeerEvent::Closed { reason })).await;
        return;
    }
    run_connected(
        stream,
        theirs.reserved,
        theirs.peer_id,
        link,
        key,
        max_message,
        events,
        throttle,
        &lease,
    )
    .await;
}

/// Read a full handshake, waiting this long at most.
pub(crate) async fn read_handshake<S: AsyncRead + Unpin + ?Sized>(
    stream: &mut S,
    patience: Duration,
) -> Result<Handshake, Text> {
    let mut buf = [0u8; HANDSHAKE_LEN];
    tokio::time::timeout(patience, stream.read_exact(&mut buf))
        .await
        .map_err(|_| text!("handshake timed out"))?
        .map_err(|e| text!("handshake read failed"; e))?;
    Handshake::decode(&buf).map_err(|e| text!("bad handshake"; e))
}

#[allow(clippy::too_many_arguments)]
async fn run_connected(
    stream: BoxIo,
    reserved: Reserved,
    peer_id: PeerId,
    link: Link,
    key: PeerKey,
    max_message: u32,
    events: EventTx,
    throttle: Arc<Throttle>,
    lease: &Lease,
) {
    let (read, write) = tokio::io::split(stream);
    let (tx, rx) = mpsc::unbounded_channel();
    let buffers = Arc::new(Buffers::default());
    if events
        .send((
            key,
            PeerEvent::Ready {
                reserved,
                peer_id,
                link,
                tx,
                buffers: buffers.clone(),
            },
        ))
        .await
        .is_err()
    {
        return;
    }
    let mut writer = tokio::spawn(write_loop(
        write,
        rx,
        throttle.clone(),
        key,
        events.clone(),
        buffers.clone(),
    ));
    let reader = read_loop(read, key, max_message, &events, &throttle, &buffers);
    let reason = tokio::select! {
        r = lease.hold(reader) => {
            r.unwrap_or_else(Text::raw)
        }
        w = &mut writer => match w {
            Ok(Ok(())) => text!("closed by us"),
            Ok(Err(e)) => e,
            Err(e) => text!("the connection's writer failed"; e),
        },
    };
    writer.abort();
    let _ = events.send((key, PeerEvent::Closed { reason })).await;
}

async fn read_loop(
    mut read: ReadHalf<BoxIo>,
    key: PeerKey,
    max_message: u32,
    events: &EventTx,
    throttle: &Throttle,
    buffers: &Buffers,
) -> Text {
    let mut decoder = Decoder::new(max_message);
    loop {
        loop {
            match decoder.next() {
                Ok(Some(m)) => {
                    if events.send((key, PeerEvent::Message(m))).await.is_err() {
                        return text!("torrent stopped");
                    }
                }
                Ok(None) => break,
                Err(e) => return text!("protocol error"; e),
            }
        }
        let buf = decoder.buffer();
        if buf.capacity() - buf.len() < 16 * 1024 {
            buf.reserve(64 * 1024);
        }
        buffers.read.store(buf.capacity() as u64, Ordering::Relaxed);
        match tokio::time::timeout(IDLE_TIMEOUT, read.read_buf(buf)).await {
            Err(_) => return text!("peer went silent"),
            Ok(Ok(0)) => return text!("closed by peer"),
            Ok(Ok(n)) => throttle.take(Direction::Download, n as u64).await,
            Ok(Err(e)) => return text!("read failed"; e),
        }
    }
}

async fn write_loop(
    mut write: WriteHalf<BoxIo>,
    mut rx: mpsc::UnboundedReceiver<PeerCmd>,
    throttle: Arc<Throttle>,
    key: PeerKey,
    events: EventTx,
    buffers: Arc<Buffers>,
) -> Result<(), Text> {
    let mut out = BytesMut::with_capacity(WRITE_BUFFER);
    buffers
        .write
        .store(out.capacity() as u64, Ordering::Relaxed);
    // Piece data in `out`, reported once it is written.
    let mut piece_bytes = 0u64;
    let encode = |m: Message, out: &mut BytesMut, piece_bytes: &mut u64| {
        if let Message::Piece { data, .. } = &m {
            *piece_bytes += data.len() as u64;
        }
        m.encode(out);
    };
    loop {
        let cmd = match tokio::time::timeout(KEEPALIVE_INTERVAL, rx.recv()).await {
            Err(_) => PeerCmd::Send(Message::KeepAlive),
            Ok(None | Some(PeerCmd::Close)) => {
                let _ = write.shutdown().await;
                return Ok(());
            }
            Ok(Some(cmd)) => cmd,
        };
        let PeerCmd::Send(m) = cmd else {
            unreachable!()
        };
        encode(m, &mut out, &mut piece_bytes);
        // Batch whatever else is already queued into the same write.
        while out.len() < 256 * 1024 {
            match rx.try_recv() {
                Ok(PeerCmd::Send(m)) => encode(m, &mut out, &mut piece_bytes),
                Ok(PeerCmd::Close) => {
                    write
                        .write_all(&out)
                        .await
                        .map_err(|e| text!("write failed"; e))?;
                    let _ = write.shutdown().await;
                    return Ok(());
                }
                Err(_) => break,
            }
        }
        throttle.take(Direction::Upload, out.len() as u64).await;
        write
            .write_all(&out)
            .await
            .map_err(|e| text!("write failed"; e))?;
        // An encrypted stream holds the tail of a write it couldn't send at once until
        // it is flushed; plain TCP and uTP have nothing to flush.
        write.flush().await.map_err(|e| text!("write failed"; e))?;
        out.clear();
        // Nothing more to send: give back what batching grew the buffer to, rather than
        // hold it for the life of the connection.
        if out.capacity() > 2 * WRITE_BUFFER && rx.is_empty() {
            out = BytesMut::with_capacity(WRITE_BUFFER);
        }
        buffers
            .write
            .store(out.capacity() as u64, Ordering::Relaxed);
        if piece_bytes > 0 {
            let bytes = std::mem::take(&mut piece_bytes);
            if events.send((key, PeerEvent::Sent { bytes })).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// The handshake we send for a torrent.
pub(crate) fn our_handshake(
    info_hash: Sha1Hash,
    peer_id: PeerId,
    v2: bool,
    dht: bool,
) -> Handshake {
    Handshake {
        reserved: Reserved::default()
            .with_extension_protocol(true)
            .with_fast(true)
            .with_dht(dht)
            .with_v2(v2),
        info_hash,
        peer_id,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Announcing, BoxIo, Connecting, Dialer, Net, Overlay, PeerAddr, UtpHint, check_answer,
        our_handshake, reaches, read_handshake,
    };
    use crate::address::Transport::{I2p, Tcp, Utp};
    use apitorrent_i2p::DestHash;
    use apitorrent_metainfo::Sha1Hash;
    use apitorrent_wire::PeerId;

    /// A hybrid torrent dialed under its v1 hash with our v2 bit set may be answered under
    /// its truncated v2 hash (BEP 52), with or without their v2 bit, and under nothing else.
    #[test]
    fn a_hybrid_answer_may_upgrade_to_the_v2_hash() {
        let v1 = Sha1Hash([1; 20]);
        let v2 = Sha1Hash([2; 20]);
        let ours = our_handshake(v1, PeerId([7; 20]), true, false);
        let answer = |hash, v2_bit| our_handshake(hash, PeerId([8; 20]), v2_bit, false);
        assert!(check_answer(&ours, &answer(v1, false), Some(v2)).is_ok());
        assert!(check_answer(&ours, &answer(v2, true), Some(v2)).is_ok());
        // libtorrent 2.x answers the upgrade without the v2 bit.
        assert!(check_answer(&ours, &answer(v2, false), Some(v2)).is_ok());
        // Not for a torrent with no v2 hash, not under another hash.
        assert!(check_answer(&ours, &answer(v2, true), None).is_err());
        assert!(check_answer(&ours, &answer(Sha1Hash([3; 20]), true), Some(v2)).is_err());
        // Not without ours.
        let v1_only = our_handshake(v1, PeerId([7; 20]), false, false);
        assert!(check_answer(&v1_only, &answer(v2, true), Some(v2)).is_err());
        // Ourselves, under either hash.
        let me = our_handshake(v2, PeerId([7; 20]), true, false);
        assert!(check_answer(&ours, &me, Some(v2)).is_err());
    }

    /// PEX saying a peer has no uTP puts TCP first; it never stops uTP being tried, and
    /// never overrides a preference for TCP.
    #[tokio::test]
    async fn pex_hints_order_the_transports() {
        let socket = apitorrent_utp::UtpSocket::bind("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let mut d = Dialer {
            net: Net::unbound(),
            utp: std::sync::RwLock::new(vec![socket]),
            prefer_utp: true,
            encryption: std::sync::Mutex::new(apitorrent_mse::Policy::Disabled).into(),
            reach: std::sync::Arc::new(crate::reachability::Reachability::new(
                std::time::Instant::now(),
            )),
            proxy: std::sync::Arc::default(),
            ours: std::sync::Arc::default(),
            overlay: None,
        };
        let peer = &"127.0.0.1:7000".parse().unwrap();
        assert_eq!(d.order(peer, UtpHint::Unknown), [Utp, Tcp]);
        assert_eq!(d.order(peer, UtpHint::Yes), [Utp, Tcp]);
        assert_eq!(d.order(peer, UtpHint::No), [Tcp, Utp]);
        d.prefer_utp = false;
        assert_eq!(d.order(peer, UtpHint::Yes), [Tcp, Utp]);
        // A holepunch is uTP or nothing, whatever the preference.
        assert_eq!(d.order(peer, UtpHint::Only), [Utp]);
        let public = &"203.0.113.5:51413".parse().unwrap();
        assert!(d.order(public, UtpHint::Only).is_empty());
        // A loopback socket can't reach a public peer over uTP at all.
        assert_eq!(d.order(public, UtpHint::Yes), [Tcp]);
        // Through a proxy, TCP only.
        *d.proxy.lock().unwrap() = Some(std::sync::Arc::new(apitorrent_proxy::Proxy::new(
            apitorrent_proxy::ProxyKind::Socks5,
            "127.0.0.1",
            1080,
        )));
        d.prefer_utp = true;
        assert_eq!(d.order(peer, UtpHint::Yes), [Tcp]);
        // An address of another network isn't dialed at all.
        let other = DestHash([1; 32]).into();
        assert!(d.order(&other, UtpHint::Unknown).is_empty());
    }

    /// An overlay where every peer answers our handshake.
    #[derive(Debug)]
    struct Answering;

    impl Overlay for Answering {
        fn connect<'a>(&'a self, _to: &'a PeerAddr) -> Connecting<'a> {
            use tokio::io::AsyncWriteExt;
            let (ours, mut theirs) = tokio::io::duplex(1024);
            tokio::spawn(async move {
                let got = read_handshake(&mut theirs, super::HANDSHAKE_TIMEOUT).await;
                let answer = our_handshake(got.unwrap().info_hash, PeerId([8; 20]), false, false);
                theirs.write_all(&answer.encode()).await.unwrap();
            });
            Box::pin(async { Ok(Box::new(ours) as BoxIo) })
        }

        fn announce<'a>(
            &'a self,
            _url: &'a str,
            _req: &'a apitorrent_tracker::AnnounceRequest,
        ) -> Announcing<'a> {
            Box::pin(async { Err(apitorrent_text::Text::raw("no trackers here")) })
        }
    }

    /// Peers on an overlay are reached through it, without BitTorrent's encryption even when
    /// that is required. It is never used for an IP address, nor is anything else.
    #[tokio::test]
    async fn an_overlay_reaches_its_own_peers_only() {
        let d = Dialer {
            net: Net::unbound(),
            utp: std::sync::RwLock::default(),
            prefer_utp: true,
            encryption: std::sync::Mutex::new(apitorrent_mse::Policy::Required).into(),
            reach: std::sync::Arc::new(crate::reachability::Reachability::new(
                std::time::Instant::now(),
            )),
            proxy: std::sync::Arc::default(),
            ours: std::sync::Arc::default(),
            overlay: Some(std::sync::Arc::new(Answering)),
        };
        let ours = our_handshake(Sha1Hash([1; 20]), PeerId([7; 20]), false, false);
        let peer = DestHash([1; 32]).into();
        let dialed = d.dial(&peer, &ours, UtpHint::Unknown, None).await;
        let (_, theirs, link) = dialed.unwrap();
        assert_eq!(theirs.info_hash, ours.info_hash);
        assert_eq!((link.transport, link.encrypted), (I2p, true));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ip = listener.local_addr().unwrap().into();
        assert!(d.dial(&ip, &ours, UtpHint::Unknown, None).await.is_err());
        assert!(d.open(&ip, Tcp).await.is_err());
        let came = tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept());
        assert!(came.await.is_err(), "it dialed an IP address");
    }

    /// A uTP connection's state can still be read once its stream is boxed and handed over. A
    /// TCP connection has none.
    #[tokio::test]
    async fn a_dialed_utp_link_can_be_measured() {
        use tokio::io::AsyncWriteExt;
        let local = "127.0.0.1:0".parse().unwrap();
        let socket = apitorrent_utp::UtpSocket::bind(local).await.unwrap();
        let mut d = Dialer {
            net: Net::unbound(),
            utp: std::sync::RwLock::new(vec![socket]),
            prefer_utp: true,
            encryption: std::sync::Mutex::new(apitorrent_mse::Policy::Disabled).into(),
            reach: std::sync::Arc::new(crate::reachability::Reachability::new(
                std::time::Instant::now(),
            )),
            proxy: std::sync::Arc::default(),
            ours: std::sync::Arc::default(),
            overlay: None,
        };
        let ours = our_handshake(Sha1Hash([1; 20]), PeerId([7; 20]), false, false);
        let answer = our_handshake(Sha1Hash([1; 20]), PeerId([8; 20]), false, false).encode();

        let peer = apitorrent_utp::UtpSocket::bind(local).await.unwrap();
        let to = peer.local_addr().into();
        let accept = async {
            let (mut s, _) = peer.accept().await.unwrap();
            s.write_all(&answer).await.unwrap();
            s
        };
        let (dialed, _theirs) = tokio::join!(d.dial(&to, &ours, UtpHint::Unknown, None), accept);
        let (_io, _, link) = dialed.unwrap();
        assert_eq!(link.transport, Utp);
        let stats = link.utp.unwrap().stats().unwrap();
        assert!(stats.packets_sent > 0 && stats.packets_received > 0);

        d.prefer_utp = false;
        let peer = tokio::net::TcpListener::bind(local).await.unwrap();
        let to = peer.local_addr().unwrap().into();
        let accept = async {
            let (mut s, _) = peer.accept().await.unwrap();
            s.write_all(&answer).await.unwrap();
            s
        };
        let (dialed, _theirs) = tokio::join!(d.dial(&to, &ours, UtpHint::Unknown, None), accept);
        let (_io, _, link) = dialed.unwrap();
        assert_eq!(link.transport, Tcp);
        assert!(link.utp.is_none());
    }

    /// With a uTP socket per family, each peer is dialed on the socket of its own family.
    #[tokio::test]
    async fn utp_socket_per_family() {
        let v4 = apitorrent_utp::UtpSocket::bind("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let v6 = apitorrent_utp::UtpSocket::bind("[::1]:0".parse().unwrap())
            .await
            .unwrap();
        let (a4, a6) = (v4.local_addr(), v6.local_addr());
        let d = Dialer {
            net: Net::unbound(),
            utp: std::sync::RwLock::new(vec![v4, v6]),
            prefer_utp: true,
            encryption: std::sync::Mutex::new(apitorrent_mse::Policy::Disabled).into(),
            reach: std::sync::Arc::new(crate::reachability::Reachability::new(
                std::time::Instant::now(),
            )),
            proxy: std::sync::Arc::default(),
            ours: std::sync::Arc::default(),
            overlay: None,
        };
        let peer4 = "127.0.0.1:7000".parse().unwrap();
        let peer6: std::net::SocketAddr = "[::1]:7000".parse().unwrap();
        assert_eq!(d.utp_for(peer4).map(|s| s.local_addr()), Some(a4));
        assert_eq!(d.utp_for(peer6).map(|s| s.local_addr()), Some(a6));
        assert_eq!(d.order(&peer6.into(), UtpHint::Unknown), [Utp, Tcp]);
    }

    #[test]
    fn utp_reach() {
        let any4 = "0.0.0.0:6881".parse().unwrap();
        let lo4 = "127.0.0.1:6881".parse().unwrap();
        let any6 = "[::]:6881".parse().unwrap();
        let peer4 = "203.0.113.5:51413".parse().unwrap();
        let peer6 = "[2001:db8::5]:51413".parse().unwrap();
        let lo_peer = "127.0.0.1:7000".parse().unwrap();
        assert!(reaches(any4, peer4));
        assert!(!reaches(any4, peer6));
        assert!(reaches(any6, peer6));
        assert!(!reaches(any6, peer4));
        assert!(!reaches(lo4, peer4));
        assert!(reaches(lo4, lo_peer));
        assert!(reaches(any4, lo_peer));
    }
}
