//! The tokio driver: one task per socket multiplexes every connection over one UDP port.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use apitorrent_netif::{Datagrams, Net, ReceiveHalf, SendHalf};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};

use crate::config::Config;
use crate::conn::{Connection, State, Stats};
use crate::packet::{self, HEADER_LEN, Header, Packet, PacketType, looks_like_utp};

/// Datagrams queued between the receive path and the driver. When the driver falls this
/// far behind, more are dropped, as a full socket buffer would.
const DATAGRAM_QUEUE: usize = 4096;

/// Datagrams that aren't uTP, queued for [`UtpSocket::take_unrecognized`].
const UNRECOGNIZED_QUEUE: usize = 1024;

/// How many datagrams the driver takes at once before it answers.
const AT_ONCE: usize = 64;

/// How many datagrams of one connection to handle, at most, before answering.
const ANSWER_EVERY: usize = 4;

/// The largest datagram we read.
const MAX_DATAGRAM: usize = 64 * 1024;

/// How long telling the peers that the socket closes may take. It is usually done at once.
const GOODBYE: std::time::Duration = std::time::Duration::from_millis(200);

/// The UDP socket buffer sizes we ask the OS for.
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;

/// How the driver sends datagrams. Implemented for tokio's [`UdpSocket`]; implement it to
/// run uTP over a socket that something else (such as the DHT) owns, and feed incoming
/// packets with [`UtpSocket::handle_datagram`].
pub trait Transport: Send + Sync + 'static {
    fn poll_send_to(
        &self,
        cx: &mut Context<'_>,
        buf: &[u8],
        target: SocketAddr,
    ) -> Poll<io::Result<usize>>;
}

impl Transport for UdpSocket {
    fn poll_send_to(
        &self,
        cx: &mut Context<'_>,
        buf: &[u8],
        target: SocketAddr,
    ) -> Poll<io::Result<usize>> {
        UdpSocket::poll_send_to(self, cx, buf, target)
    }
}

/// A socket of our own. Its port is free once `_open` is gone, which [`UtpSocket::close`]
/// waits for: fields are dropped in order, so the socket is closed by then.
struct OwnSocket {
    udp: SendHalf,
    _open: watch::Sender<()>,
}

impl Transport for OwnSocket {
    fn poll_send_to(
        &self,
        cx: &mut Context<'_>,
        buf: &[u8],
        target: SocketAddr,
    ) -> Poll<io::Result<usize>> {
        self.udp.poll_send_to(cx, buf, target)
    }
}

type Key = (SocketAddr, u16);

/// Datagrams with their sources.
type DatagramRx = mpsc::Receiver<(Vec<u8>, SocketAddr)>;

#[derive(Debug)]
enum Control {
    Connect(SocketAddr, oneshot::Sender<io::Result<UtpStream>>),
    /// A stream has something for the driver: data to send, a window update, a close.
    Wake(Key),
    Abort,
    /// How many bytes of heap memory the connections hold.
    HeapBytes(oneshot::Sender<u64>),
}

/// A connection's state, shared between the driver and the stream.
#[derive(Debug)]
struct Shared {
    conn: Connection,
    read_waker: Option<Waker>,
    write_waker: Option<Waker>,
    shutdown_waker: Option<Waker>,
    /// The application dropped the stream.
    dropped: bool,
    /// Datagrams handled since we last sent what the connection has to say.
    unanswered: usize,
    /// A `Wake` for this connection is already queued.
    notified: bool,
}

type SharedRef = Arc<Mutex<Shared>>;

impl Shared {
    /// Fail the connection and tell its stream. Returns the packet that tells the peer.
    fn abandon(&mut self, now: Instant) -> Option<Vec<u8>> {
        let reset = self.conn.reset(now);
        let wakers = [
            self.read_waker.take(),
            self.write_waker.take(),
            self.shutdown_waker.take(),
        ];
        for waker in wakers.into_iter().flatten() {
            waker.wake();
        }
        reset
    }
}

fn lock(s: &SharedRef) -> MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A UDP socket carrying uTP connections.
///
/// Cloning gives another handle to the same socket. The socket keeps running, for the
/// streams already open, after the last handle is dropped.
#[derive(Clone)]
pub struct UtpSocket {
    inner: Arc<SocketInner>,
}

struct SocketInner {
    local_addr: SocketAddr,
    control: mpsc::UnboundedSender<Control>,
    datagrams: mpsc::Sender<(Vec<u8>, SocketAddr)>,
    accept: tokio::sync::Mutex<mpsc::Receiver<(UtpStream, SocketAddr)>>,
    own: Option<Own>,
    unrecognized: Mutex<Option<DatagramRx>>,
}

/// The socket we bound, as the handles know it: the driver owns it, so a handle
/// somewhere doesn't keep the port taken after [`UtpSocket::close`].
struct Own {
    socket: Weak<OwnSocket>,
    open: watch::Receiver<()>,
}

impl fmt::Debug for UtpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UtpSocket")
            .field("local_addr", &self.inner.local_addr)
            .finish_non_exhaustive()
    }
}

impl UtpSocket {
    /// Bind a UDP socket and start serving uTP on it, with the default configuration.
    pub async fn bind(addr: SocketAddr) -> io::Result<Self> {
        Self::bind_with_config(addr, Config::default()).await
    }

    /// Bind a UDP socket and start serving uTP on it.
    ///
    /// Datagrams that aren't uTP (a DHT sharing the port, say) go to
    /// [`take_unrecognized`](Self::take_unrecognized), and [`send_to`](Self::send_to)
    /// sends on the same socket.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)] // async like tokio's bind, and free to await later
    pub async fn bind_with_config(addr: SocketAddr, config: Config) -> io::Result<Self> {
        Self::bind_on(&Net::unbound(), addr, config)
    }

    /// [`bind_with_config`](Self::bind_with_config) on the network interface `net` is bound
    /// to, if it is.
    pub fn bind_on(net: &Net, addr: SocketAddr, config: Config) -> io::Result<Self> {
        let udp = bind_udp(net, addr)?;
        let local_addr = udp.local_addr()?;
        let (udp, socket) = udp.into_halves()?;
        let (other_tx, other_rx) = mpsc::channel(UNRECOGNIZED_QUEUE);
        let (opened, open) = watch::channel(());
        let udp = Arc::new(OwnSocket { udp, _open: opened });
        let own = Own {
            socket: Arc::downgrade(&udp),
            open,
        };
        let incoming = Incoming {
            socket,
            buf: vec![0; MAX_DATAGRAM].into_boxed_slice(),
            other: other_tx,
        };
        let socket = Self::start(udp, local_addr, config, Some((own, incoming)));
        *socket
            .inner
            .unrecognized
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(other_rx);
        Ok(socket)
    }

    /// Serve uTP over a transport owned elsewhere. The owner reads the datagrams and passes
    /// the uTP ones to [`handle_datagram`](Self::handle_datagram).
    pub fn with_transport(
        transport: Arc<dyn Transport>,
        local_addr: SocketAddr,
        config: Config,
    ) -> Self {
        Self::start(transport, local_addr, config, None)
    }

    fn start(
        transport: Arc<dyn Transport>,
        local_addr: SocketAddr,
        config: Config,
        own: Option<(Own, Incoming)>,
    ) -> Self {
        let config = config.sanitized();
        let (own, incoming) = own.unzip();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let (dgram_tx, dgram_rx) = mpsc::channel(DATAGRAM_QUEUE);
        let (accept_tx, accept_rx) = mpsc::channel(config.accept_backlog);
        let driver = Driver {
            epoch: Instant::now(),
            config,
            transport,
            local_addr,
            control_tx: control_tx.downgrade(),
            accept_tx,
            conns: HashMap::new(),
            connecting: HashMap::new(),
            timers: BinaryHeap::new(),
            scheduled: HashMap::new(),
            touched: Vec::new(),
            outbox: Vec::new(),
            aborted: false,
        };
        tokio::spawn(driver.run(control_rx, dgram_rx, incoming));
        Self {
            inner: Arc::new(SocketInner {
                local_addr,
                control: control_tx,
                datagrams: dgram_tx,
                accept: tokio::sync::Mutex::new(accept_rx),
                own,
                unrecognized: Mutex::new(None),
            }),
        }
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local_addr
    }

    /// Bytes of heap memory the socket's connections hold: their send, receive and reorder
    /// buffers. 0 once the socket has stopped.
    pub async fn heap_bytes(&self) -> u64 {
        let (tx, rx) = oneshot::channel();
        if self.inner.control.send(Control::HeapBytes(tx)).is_err() {
            return 0;
        }
        rx.await.unwrap_or(0)
    }

    /// Open a connection.
    pub async fn connect(&self, addr: SocketAddr) -> io::Result<UtpStream> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .control
            .send(Control::Connect(addr, tx))
            .map_err(|_| shut_down())?;
        rx.await.map_err(|_| shut_down())?
    }

    /// Stop at once, for when the network under the socket is gone. Open streams fail. When this
    /// returns, the port of a bound socket is free to bind again, even if other handles are left.
    /// (On a network interface only through a [`Net`] at first: see [`Datagrams`].)
    pub async fn close(&self) {
        let _ = self.inner.control.send(Control::Abort);
        if let Some(own) = &self.inner.own {
            let mut open = own.open.clone();
            // Nothing is ever sent, so this ends when the socket is gone.
            while open.changed().await.is_ok() {}
        }
    }

    /// Wait for an incoming connection.
    pub async fn accept(&self) -> io::Result<(UtpStream, SocketAddr)> {
        self.inner
            .accept
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(shut_down)
    }

    /// Pass in a datagram received on the shared port. Returns false (and ignores it) when
    /// it isn't uTP. A datagram that arrives while the driver is overloaded is dropped.
    pub fn handle_datagram(&self, datagram: &[u8], from: SocketAddr) -> bool {
        if !looks_like_utp(datagram) {
            return false;
        }
        let _ = self.inner.datagrams.try_send((datagram.to_vec(), from));
        true
    }

    /// The datagrams that arrived on a bound socket but aren't uTP, for another protocol
    /// on the same port. Returns `None` after the first call, and for a socket made with
    /// [`with_transport`](Self::with_transport). If nobody takes them, they are dropped.
    pub fn take_unrecognized(&self) -> Option<DatagramRx> {
        self.inner
            .unrecognized
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Send a datagram on a bound socket, for another protocol sharing the port.
    pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        match &self.inner.own {
            Some(own) => match own.socket.upgrade() {
                Some(socket) => socket.udp.send_to(buf, target).await,
                None => Err(shut_down()),
            },
            None => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the socket is owned by its transport",
            )),
        }
    }
}

fn shut_down() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the uTP socket has shut down")
}

/// IPv6 sockets are IPv6-only, so an IPv4 socket can share the port. A dual-stack one would
/// also see IPv4 peers as `::ffff:a.b.c.d`.
fn bind_udp(net: &Net, addr: SocketAddr) -> io::Result<Datagrams> {
    let mut udp = net.udp_at(addr)?;
    udp.answer_late(refusal);
    // Bulk transfers need more than the default buffers (64 KiB on Windows). The OS may
    // grant less; that only costs throughput.
    let socket = socket2::SockRef::from(&*udp);
    let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
    Ok(udp)
}

/// The reset that ends the connection a datagram belongs to, if it is uTP. A peer may have missed
/// that we closed it, and would go on sending what we never acknowledged.
fn refusal(datagram: &[u8]) -> Option<Vec<u8>> {
    if !looks_like_utp(datagram) {
        return None;
    }
    let h = Packet::decode(datagram).ok()?.header;
    (h.ty != PacketType::Reset).then(|| reset(h.connection_id, h.seq_nr, 0))
}

/// `ack_nr` is the number of the packet it answers, which tells the peer which connection it is
/// about.
fn reset(connection_id: u16, ack_nr: u16, timestamp: u32) -> Vec<u8> {
    let h = Header {
        ty: PacketType::Reset,
        connection_id,
        timestamp,
        timestamp_diff: 0,
        wnd_size: 0,
        seq_nr: rand::random(),
        ack_nr,
    };
    let mut out = Vec::with_capacity(HEADER_LEN);
    packet::encode(&h, None, &[], &mut out);
    out
}

/// Our own socket, as the driver reads it.
struct Incoming {
    socket: ReceiveHalf,
    buf: Box<[u8]>,
    /// Where datagrams go that aren't uTP.
    other: mpsc::Sender<(Vec<u8>, SocketAddr)>,
}

impl Incoming {
    /// The next datagram that has arrived, or `None` when there is no more for now.
    fn next(&mut self) -> Option<io::Result<(&[u8], SocketAddr)>> {
        match self.socket.try_recv_from(&mut self.buf) {
            Ok((n, from)) => Some(Ok((&self.buf[..n], from))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
            Err(e) => Some(Err(e)),
        }
    }
}

/// Decides when to let datagrams gather before reading more. In a fast transfer they come one
/// or two at a time, and waking for each costs more than handling it, and answers it by itself.
struct Pace {
    since: Instant,
    seen: u64,
    fast: bool,
}

impl Pace {
    /// How long each look at the rate lasts.
    const LOOK: std::time::Duration = std::time::Duration::from_millis(5);
    /// Datagrams in a look that make it fast: about 45 Mbit/s of full ones.
    const FAST: u64 = 20;
    /// Short next to the delay uTP aims for (100 ms), and the shortest a timer can do.
    const REST: std::time::Duration = std::time::Duration::from_millis(1);

    fn new(now: Instant) -> Self {
        Self {
            since: now,
            seen: 0,
            fast: false,
        }
    }

    /// After reading `n` datagrams: until when to leave the next ones in the socket's buffer.
    fn after(&mut self, n: usize, now: Instant) -> Option<Instant> {
        self.seen += n as u64;
        let looked = now.saturating_duration_since(self.since);
        if looked >= Self::LOOK {
            // Over a longer look the same count is a slower rate.
            self.fast = u128::from(self.seen) * Self::LOOK.as_micros()
                >= u128::from(Self::FAST) * looked.as_micros();
            self.since = now;
            self.seen = 0;
        }
        // A full batch means more is waiting already.
        let rest = if n == AT_ONCE {
            std::time::Duration::ZERO
        } else {
            Self::REST
        };
        (self.fast && n > 0).then(|| now + rest)
    }
}

/// Ends when `incoming` may have something, and never without it.
async fn readable(incoming: Option<&mut Incoming>) -> io::Result<()> {
    match incoming {
        Some(i) => i.socket.readable().await,
        None => std::future::pending().await,
    }
}

/// Ends when it is time to read: after the rest, if there is one, and else once `incoming` may
/// have something.
async fn until_worth_reading(
    incoming: Option<&mut Incoming>,
    rest: Option<Instant>,
) -> io::Result<()> {
    match rest {
        // A timer would round even this up to a whole millisecond.
        Some(end) if end <= Instant::now() => tokio::task::consume_budget().await,
        Some(_) => sleep_until(rest).await,
        None => return readable(incoming).await,
    }
    Ok(())
}

struct Driver {
    epoch: Instant,
    config: Config,
    transport: Arc<dyn Transport>,
    local_addr: SocketAddr,
    /// Weak, so the driver doesn't keep its own control channel open.
    control_tx: mpsc::WeakUnboundedSender<Control>,
    accept_tx: mpsc::Sender<(UtpStream, SocketAddr)>,
    conns: HashMap<Key, SharedRef>,
    connecting: HashMap<Key, oneshot::Sender<io::Result<UtpStream>>>,
    timers: BinaryHeap<Reverse<(Instant, Key)>>,
    scheduled: HashMap<Key, Instant>,
    touched: Vec<Key>,
    outbox: Vec<(Vec<u8>, SocketAddr)>,
    aborted: bool,
}

impl Driver {
    async fn run(
        mut self,
        mut control: mpsc::UnboundedReceiver<Control>,
        mut datagrams: DatagramRx,
        mut incoming: Option<Incoming>,
    ) {
        let mut control_open = true;
        let mut pace = Pace::new(Instant::now());
        let mut rest = None;
        loop {
            if !control_open && self.conns.is_empty() {
                return;
            }
            let deadline = self.timers.peek().map(|Reverse((t, _))| *t);
            tokio::select! {
                d = datagrams.recv() => {
                    let Some((d, from)) = d else { return };
                    self.on_datagram(&d, from);
                    // Take what else has arrived before answering, so ACKs coalesce.
                    for _ in 0..AT_ONCE {
                        match datagrams.try_recv() {
                            Ok((d, from)) => self.on_datagram(&d, from),
                            Err(_) => break,
                        }
                    }
                }
                r = until_worth_reading(incoming.as_mut(), rest) => {
                    rest = None;
                    let failed = match (r, &mut incoming) {
                        (Ok(()), Some(i)) => match self.receive(i) {
                            Ok(n) => {
                                rest = pace.after(n, Instant::now());
                                if rest.is_some() {
                                    i.socket.rest();
                                }
                                None
                            }
                            Err(e) => Some(e),
                        },
                        (Err(e), _) => Some(e),
                        (Ok(()), None) => None,
                    };
                    if let Some(e) = failed {
                        tracing::debug!(error = %e, "uTP socket receive failed");
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }
                c = control.recv(), if control_open => match c {
                    Some(c) => {
                        self.on_control(c);
                        while let Ok(c) = control.try_recv() {
                            self.on_control(c);
                        }
                    }
                    None => control_open = false,
                },
                () = sleep_until(deadline) => self.on_timers(),
            }
            if self.aborted {
                let _ = tokio::time::timeout(GOODBYE, self.send_out()).await;
                return;
            }
            self.flush().await;
        }
    }

    /// Take what has arrived on our own socket, before answering any of it, so ACKs coalesce.
    /// Returns how many there were.
    fn receive(&mut self, incoming: &mut Incoming) -> io::Result<usize> {
        for n in 0..AT_ONCE {
            match incoming.next() {
                Some(Ok((d, from))) if looks_like_utp(d) => self.on_datagram(d, from),
                Some(Ok((d, from))) => {
                    let d = (d.to_vec(), from);
                    let _ = incoming.other.try_send(d);
                }
                // Windows reports an ICMP "port unreachable" for an earlier send as a
                // ConnectionReset on the next receive. It says nothing about this socket.
                Some(Err(e)) if e.kind() == io::ErrorKind::ConnectionReset => {}
                Some(Err(e)) => return Err(e),
                None => return Ok(n),
            }
        }
        Ok(AT_ONCE)
    }

    fn on_control(&mut self, c: Control) {
        match c {
            Control::Abort => {
                self.aborted = true;
                let now = Instant::now();
                // Told, the peers don't go on sending to a port that is closed. Nothing arrives
                // when the network is gone, and then they notice by themselves.
                self.outbox.clear();
                for ((to, _), s) in &self.conns {
                    if let Some(reset) = lock(s).abandon(now) {
                        self.outbox.push((reset, *to));
                    }
                }
            }
            Control::HeapBytes(reply) => {
                let _ = reply.send(self.heap_bytes());
            }
            Control::Wake(key) => {
                if let Some(s) = self.conns.get(&key) {
                    lock(s).notified = false;
                    self.touched.push(key);
                }
            }
            Control::Connect(addr, reply) => {
                if self.conns.len() >= self.config.max_connections {
                    let _ = reply.send(Err(io::Error::other("too many uTP connections")));
                    return;
                }
                let mut recv_id: u16 = rand::random();
                while self.conns.contains_key(&(addr, recv_id)) {
                    recv_id = rand::random();
                }
                let now = Instant::now();
                let conn =
                    Connection::connect(&self.config, now, self.epoch, recv_id, rand::random());
                let key = (addr, recv_id);
                self.insert(key, conn);
                self.connecting.insert(key, reply);
                self.touched.push(key);
            }
        }
    }

    fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let shared = size_of::<Shared>() as u64;
        heap::map(&self.conns)
            + self
                .conns
                .values()
                .map(|s| shared + lock(s).conn.heap_bytes())
                .sum::<u64>()
            + heap::map(&self.connecting)
            + heap::map(&self.scheduled)
            + heap::vec(&self.touched)
            + heap::vec(&self.outbox)
            + self.outbox.iter().map(|(d, _)| heap::vec(d)).sum::<u64>()
    }

    fn insert(&mut self, key: Key, conn: Connection) -> SharedRef {
        let shared = Arc::new(Mutex::new(Shared {
            conn,
            read_waker: None,
            write_waker: None,
            shutdown_waker: None,
            dropped: false,
            unanswered: 0,
            notified: false,
        }));
        self.conns.insert(key, shared.clone());
        shared
    }

    fn stream(&self, key: Key, shared: SharedRef) -> Option<UtpStream> {
        let control = self.control_tx.upgrade()?;
        Some(UtpStream {
            inner: Arc::new(StreamInner {
                shared,
                key,
                control,
                local_addr: self.local_addr,
            }),
        })
    }

    fn on_datagram(&mut self, data: &[u8], from: SocketAddr) {
        let Ok(pkt) = Packet::decode(data) else {
            return;
        };
        let h = pkt.header;
        let now = Instant::now();
        if h.ty == PacketType::Syn {
            let key = (from, h.connection_id.wrapping_add(1));
            if let Some(s) = self.conns.get(&key) {
                let mut s = lock(s);
                match s.conn.syn_seq() {
                    // The same SYN again: our answer was lost.
                    Some(seq) if seq == h.seq_nr => {
                        s.conn.handle_packet(now, &pkt);
                        drop(s);
                        self.touched.push(key);
                        return;
                    }
                    // A new connection with the id of one we still hold. The peer picks
                    // ids it isn't using, so it has lost the old one: it restarted, say.
                    Some(_) => {
                        s.abandon(now);
                        drop(s);
                        self.conns.remove(&key);
                        self.scheduled.remove(&key);
                    }
                    // Its id clashes with that of a connection we opened, which goes on.
                    // Refused, it can try again at once with another.
                    None => {
                        drop(s);
                        self.send_reset(h.connection_id, h.seq_nr, from, now);
                        return;
                    }
                }
            }
            self.on_syn(&h, from, now);
            return;
        }
        let key = (from, h.connection_id);
        let key = if h.ty == PacketType::Reset {
            // A reset may carry either of the two ids, so it can fit several connections.
            [0, 1, u16::MAX]
                .into_iter()
                .map(|d| (from, h.connection_id.wrapping_add(d)))
                .find(|k| {
                    self.conns.get(k).is_some_and(|s| {
                        let conn = &lock(s).conn;
                        [conn.recv_id(), conn.send_id()].contains(&h.connection_id)
                            && conn.accepts_reset(h.ack_nr)
                    })
                })
        } else {
            self.conns.contains_key(&key).then_some(key)
        };
        match key {
            Some(key) => {
                let mut s = lock(&self.conns[&key]);
                s.conn.handle_packet(now, &pkt);
                s.unanswered += 1;
                // The peer paces itself by our ACKs, so one for a long batch would slow it down.
                if s.unanswered >= ANSWER_EVERY {
                    s.unanswered = 0;
                    while let Some(d) = s.conn.poll_transmit(now) {
                        self.outbox.push((d, from));
                    }
                }
                drop(s);
                self.touched.push(key);
            }
            None if h.ty != PacketType::Reset => {
                self.send_reset(h.connection_id, h.seq_nr, from, now);
            }
            None => {}
        }
    }

    fn on_syn(&mut self, h: &Header, from: SocketAddr, now: Instant) {
        if self.conns.len() >= self.config.max_connections || self.accept_tx.capacity() == 0 {
            self.send_reset(h.connection_id, h.seq_nr, from, now);
            return;
        }
        let conn = Connection::accept(&self.config, now, self.epoch, h, rand::random());
        let key = (from, conn.recv_id());
        let shared = self.insert(key, conn);
        let Some(stream) = self.stream(key, shared) else {
            self.conns.remove(&key);
            return;
        };
        if self.accept_tx.try_send((stream, from)).is_err() {
            // No one is accepting: the stream was dropped and will close itself.
            self.send_reset(h.connection_id, h.seq_nr, from, now);
            self.conns.remove(&key);
            return;
        }
        self.touched.push(key);
    }

    /// Answer a packet with a [`reset`].
    fn send_reset(&mut self, connection_id: u16, ack_nr: u16, to: SocketAddr, now: Instant) {
        let us = now.saturating_duration_since(self.epoch).as_micros();
        #[allow(clippy::cast_possible_truncation)]
        let timestamp = us as u32;
        self.outbox
            .push((reset(connection_id, ack_nr, timestamp), to));
    }

    fn on_timers(&mut self) {
        let now = Instant::now();
        while let Some(Reverse((t, key))) = self.timers.peek().copied() {
            if t > now {
                break;
            }
            self.timers.pop();
            if self.scheduled.get(&key) != Some(&t) {
                continue; // superseded
            }
            self.scheduled.remove(&key);
            if let Some(s) = self.conns.get(&key) {
                lock(s).conn.handle_timeout(now);
                self.touched.push(key);
            }
        }
    }

    /// Send what the touched connections have queued, update their timers and wake their
    /// streams.
    async fn flush(&mut self) {
        let now = Instant::now();
        let mut touched = std::mem::take(&mut self.touched);
        touched.sort_unstable();
        touched.dedup();
        for key in touched.drain(..) {
            self.service(key, now);
        }
        self.touched = touched;
        self.send_out().await;
    }

    async fn send_out(&mut self) {
        for (buf, to) in std::mem::take(&mut self.outbox) {
            let t = &self.transport;
            if let Err(e) = std::future::poll_fn(|cx| t.poll_send_to(cx, &buf, to)).await {
                tracing::trace!(error = %e, %to, "uTP send failed");
            }
        }
    }

    fn service(&mut self, key: Key, now: Instant) {
        let Some(shared) = self.conns.get(&key).cloned() else {
            return;
        };
        let mut s = lock(&shared);
        if s.dropped && !s.conn.is_finished() {
            s.conn.close();
        }
        s.unanswered = 0;
        while let Some(d) = s.conn.poll_transmit(now) {
            self.outbox.push((d, key.0));
        }

        if s.conn.is_readable()
            && let Some(w) = s.read_waker.take()
        {
            w.wake();
        }
        if (s.conn.send_capacity() > 0 || s.conn.is_finished())
            && let Some(w) = s.write_waker.take()
        {
            w.wake();
        }
        if (s.conn.is_write_closed() || s.conn.is_finished())
            && let Some(w) = s.shutdown_waker.take()
        {
            w.wake();
        }

        if self.connecting.contains_key(&key) {
            if s.conn.is_connected() {
                let reply = self.connecting.remove(&key).expect("checked");
                drop(s);
                match self.stream(key, shared.clone()) {
                    Some(stream) => {
                        if let Err(Ok(stream)) = reply.send(Ok(stream)) {
                            drop(stream); // the caller gave up; it will close itself
                        }
                    }
                    None => {
                        let _ = reply.send(Err(shut_down()));
                    }
                }
                s = lock(&shared);
            } else if let Some(e) = s.conn.error() {
                let reply = self.connecting.remove(&key).expect("checked");
                let _ = reply.send(Err(e.into()));
            }
        }

        // A dropped stream whose FIN is acknowledged is forgotten at once while the peer is
        // still sending (nobody will read it; the peer gets a reset). Once the peer's FIN
        // has arrived too, the connection is closed cleanly and lingers instead: our final
        // ACKs may have been lost, and its retransmissions must be answered with an ACK,
        // not a reset that fails its shutdown.
        let release = s.conn.can_release()
            || (s.dropped && s.conn.is_write_closed() && s.conn.state() != State::Closed);
        let timeout = s.conn.poll_timeout();
        drop(s);
        if release {
            self.conns.remove(&key);
            self.scheduled.remove(&key);
            if let Some(reply) = self.connecting.remove(&key) {
                let _ = reply.send(Err(shut_down()));
            }
            return;
        }
        if let Some(t) = timeout
            && self.scheduled.get(&key) != Some(&t)
        {
            self.scheduled.insert(key, t);
            self.timers.push(Reverse((t, key)));
        }
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(t) => tokio::time::sleep_until(t.into()).await,
        None => std::future::pending().await,
    }
}

struct StreamInner {
    shared: SharedRef,
    key: Key,
    control: mpsc::UnboundedSender<Control>,
    local_addr: SocketAddr,
}

impl StreamInner {
    fn notify(&self, s: &mut Shared) {
        if !s.notified {
            s.notified = true;
            let _ = self.control.send(Control::Wake(self.key));
        }
    }

    fn poll_read(&self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut s = lock(&self.shared);
        match s.conn.read(buf.initialize_unfilled()) {
            Ok(Some(n)) => {
                buf.advance(n);
                if s.conn.wants_transmit() {
                    self.notify(&mut s);
                }
                Poll::Ready(Ok(()))
            }
            Ok(None) => {
                s.read_waker = Some(cx.waker().clone());
                Poll::Pending
            }
            Err(e) => Poll::Ready(Err(e)),
        }
    }

    fn poll_write(&self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut s = lock(&self.shared);
        match s.conn.write(buf) {
            Ok(0) => {
                s.write_waker = Some(cx.waker().clone());
                Poll::Pending
            }
            Ok(n) => {
                self.notify(&mut s);
                Poll::Ready(Ok(n))
            }
            Err(e) => Poll::Ready(Err(e)),
        }
    }

    fn poll_shutdown(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut s = lock(&self.shared);
        if s.conn.is_write_closed() {
            return Poll::Ready(Ok(()));
        }
        if let Some(e) = s.conn.error() {
            return Poll::Ready(Err(e.into()));
        }
        s.conn.close();
        s.shutdown_waker = Some(cx.waker().clone());
        self.notify(&mut s);
        Poll::Pending
    }
}

impl Drop for StreamInner {
    fn drop(&mut self) {
        let mut s = lock(&self.shared);
        s.dropped = true;
        s.conn.close();
        let _ = self.control.send(Control::Wake(self.key));
    }
}

/// A uTP connection: an ordered, reliable byte stream, like a TCP stream.
///
/// `poll_shutdown` sends a FIN and completes once the peer has acknowledged everything.
/// Dropping the stream closes it gracefully in the background.
pub struct UtpStream {
    inner: Arc<StreamInner>,
}

impl fmt::Debug for UtpStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UtpStream")
            .field("local_addr", &self.inner.local_addr)
            .field("peer_addr", &self.inner.key.0)
            .finish_non_exhaustive()
    }
}

impl UtpStream {
    pub fn peer_addr(&self) -> SocketAddr {
        self.inner.key.0
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local_addr
    }

    /// The transport's current state: windows, round-trip time, queuing delay.
    pub fn stats(&self) -> Stats {
        lock(&self.inner.shared).conn.stats()
    }

    /// A handle that reads [`stats`](Self::stats) after the stream has been given away. It
    /// doesn't keep the connection open.
    pub fn stats_handle(&self) -> StatsHandle {
        StatsHandle {
            shared: Arc::downgrade(&self.inner.shared),
        }
    }

    /// Split into halves that can be used from different tasks. The connection closes
    /// once both are dropped.
    pub fn into_split(self) -> (UtpReadHalf, UtpWriteHalf) {
        (
            UtpReadHalf {
                inner: self.inner.clone(),
            },
            UtpWriteHalf { inner: self.inner },
        )
    }
}

/// Reads a connection's [`Stats`] from outside its stream. See [`UtpStream::stats_handle`].
#[derive(Clone)]
pub struct StatsHandle {
    shared: Weak<Mutex<Shared>>,
}

impl fmt::Debug for StatsHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatsHandle").finish_non_exhaustive()
    }
}

impl StatsHandle {
    /// The transport's current state, or `None` once the connection is gone.
    pub fn stats(&self) -> Option<Stats> {
        let shared = self.shared.upgrade()?;
        let stats = lock(&shared).conn.stats();
        Some(stats)
    }
}

impl AsyncRead for UtpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.inner.poll_read(cx, buf)
    }
}

impl AsyncWrite for UtpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.inner.poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Written bytes are already with the connection, which sends them as the window
        // allows; like TCP, there is nothing to flush.
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner.poll_shutdown(cx)
    }
}

/// The read half of a [`UtpStream`].
pub struct UtpReadHalf {
    inner: Arc<StreamInner>,
}

/// The write half of a [`UtpStream`].
pub struct UtpWriteHalf {
    inner: Arc<StreamInner>,
}

impl fmt::Debug for UtpReadHalf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UtpReadHalf")
            .field("peer_addr", &self.inner.key.0)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for UtpWriteHalf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UtpWriteHalf")
            .field("peer_addr", &self.inner.key.0)
            .finish_non_exhaustive()
    }
}

impl AsyncRead for UtpReadHalf {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.inner.poll_read(cx, buf)
    }
}

impl AsyncWrite for UtpWriteHalf {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.inner.poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner.poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rests_only_in_a_fast_transfer() {
        let start = Instant::now();
        let ms = |n| start + std::time::Duration::from_millis(n);
        let mut pace = Pace::new(start);
        assert_eq!(pace.after(3, ms(1)), None, "not known to be fast yet");
        assert_eq!(pace.after(30, ms(5)), Some(ms(6)));
        assert_eq!(pace.after(AT_ONCE, ms(6)), Some(ms(6)), "more is waiting");
        assert_eq!(pace.after(0, ms(7)), None, "nothing came");
        assert_eq!(pace.after(1, ms(40)), None, "slow again");
    }

    /// A full batch is followed by the next at once. With a timer, every one of them would take a
    /// millisecond, which caps the speed.
    #[tokio::test]
    async fn no_rest_takes_no_time() {
        let start = Instant::now();
        for _ in 0..1000 {
            until_worth_reading(None, Some(Instant::now()))
                .await
                .unwrap();
        }
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
    }
}
