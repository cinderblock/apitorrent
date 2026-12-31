//! Listeners that come and go while one server answers all their connections.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request};
use axum::serve::IncomingStream;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tower::Layer as _;

use crate::handover;

/// Most TLS handshakes in progress at once; connections beyond it are closed at once.
pub const MAX_HANDSHAKES: usize = 512;
/// A client that hasn't finished its handshake by then is dropped.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Why an address can't be listened on.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum ListenError {
    /// Windows keeps the port for something else.
    Reserved(SocketAddr),
    Bind(SocketAddr, #[source] io::Error),
    Io(#[from] io::Error),
}

impl ListenError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Reserved(on) => text!(
                "cannot listen on {address}: Windows has reserved the port (often for Hyper-V or WSL). List the reserved ranges with `netsh int ipv4 show excludedportrange protocol=tcp` and pick another port",
                address = on.to_string()
            ),
            Self::Bind(on, e) => {
                text!("cannot listen on {address}", address = on.to_string(); e)
            }
            Self::Io(e) => text!("I/O error"; e),
        }
    }
}

apitorrent_text::told!(ListenError);

/// How connections are encrypted.
#[derive(Clone)]
pub struct Tls {
    pub acceptor: TlsAcceptor,
    /// The protocol that is complete once the handshake is, and never speaks HTTP: ACME's
    /// TLS-ALPN-01 validation (RFC 8737 §3).
    pub ends_after_handshake: &'static [u8],
}

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tls").finish_non_exhaustive()
    }
}

/// The addresses a connection came from and to.
#[derive(Debug, Clone, Copy)]
pub struct Conn {
    pub peer: SocketAddr,
    /// This server's side, with IPv4 as IPv4 on a dual-stack socket.
    pub local: SocketAddr,
}

/// The address of this server a request came in on.
#[derive(Debug, Clone, Copy)]
pub struct Local(pub SocketAddr);

/// Whether something listening on `on` takes connections to `to`.
pub fn covers(on: SocketAddr, to: SocketAddr) -> bool {
    on.port() == to.port()
        && (on.ip() == to.ip()
            // An IPv6 wildcard takes IPv4 too on most systems.
            || (on.ip().is_unspecified() && (on.is_ipv6() || to.is_ipv4())))
}

fn plain(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// Listeners that hand their connections to one server.
pub struct Door {
    open: HashMap<SocketAddr, JoinHandle<()>>,
    /// Addresses that should be open and can't be, and why.
    problems: std::collections::BTreeMap<SocketAddr, Text>,
    tls: Option<Tls>,
    tx: mpsc::Sender<(Stream, Conn)>,
    handshakes: Arc<Semaphore>,
    /// The addresses connections may stay on.
    kept: watch::Sender<Arc<[SocketAddr]>>,
}

impl Door {
    pub fn new(tls: Option<Tls>) -> (Self, Incoming) {
        let (tx, rx) = mpsc::channel(64);
        let door = Self {
            open: HashMap::new(),
            problems: std::collections::BTreeMap::new(),
            tls,
            tx,
            handshakes: Arc::new(Semaphore::new(MAX_HANDSHAKES)),
            kept: watch::Sender::new(Arc::from([])),
        };
        (door, Incoming { rx })
    }

    /// Whether nothing is open.
    pub fn is_closed(&self) -> bool {
        self.open.is_empty()
    }

    /// Whether connections to `addr` are taken.
    pub fn takes(&self, addr: SocketAddr) -> bool {
        self.open.keys().any(|on| covers(*on, addr))
    }

    /// Why addresses that should be open aren't.
    pub fn problems(&self) -> impl Iterator<Item = &Text> {
        self.problems.values()
    }

    /// What is open, this machine's own first.
    pub fn addresses(&self) -> Vec<SocketAddr> {
        let mut all: Vec<SocketAddr> = self.open.keys().copied().collect();
        all.sort_by_key(|a| (!a.ip().is_loopback(), *a));
        all
    }

    /// Open `addr`; `beside` is what else will be. Returns the address with its port.
    pub fn open_now(
        &mut self,
        addr: SocketAddr,
        beside: &[SocketAddr],
    ) -> Result<SocketAddr, ListenError> {
        let listener = bind(addr, beside)?;
        let on = listener.local_addr()?;
        handover::keep(&listener, on);
        tracing::info!(addr = %on, https = self.tls.is_some(), "listening");
        self.accept(listener, on);
        Ok(on)
    }

    fn accept(&mut self, listener: TcpListener, on: SocketAddr) {
        // Before the first connection is taken, or that one would end at once.
        self.keep(self.open.keys().copied().chain([on]).collect());
        let task = tokio::spawn(accept_loop(
            listener,
            self.tls.clone(),
            self.tx.clone(),
            self.handshakes.clone(),
            self.kept.subscribe(),
        ));
        self.open.insert(on, task);
    }

    /// Accept nothing more. What systemd keeps stays open for the next process.
    pub fn close(&mut self) {
        for (_, task) in self.open.drain() {
            task.abort();
        }
    }

    /// Accept nothing more, now or after a restart.
    pub fn close_for_good(&mut self) {
        for on in self.open.keys() {
            handover::let_go(*on);
        }
        self.close();
    }

    /// End the connections on any other address than these.
    pub fn keep(&self, addresses: Vec<SocketAddr>) {
        self.kept.send_replace(Arc::from(addresses));
    }

    /// Have exactly `wanted` open. New ones open before old ones close, except where an old
    /// one is in their way.
    pub async fn arrange(&mut self, wanted: &[SocketAddr]) {
        let mut problems = std::collections::BTreeMap::new();
        let mut open = |door: &mut Self, blocked: bool| {
            let mut later = false;
            for a in wanted {
                if door.open.contains_key(a) {
                    continue;
                }
                match door.open_now(*a, wanted) {
                    Ok(_) => {
                        problems.remove(a);
                    }
                    // A wildcard of ours has the port, which takes these connections too.
                    Err(_) if blocked && door.open.keys().any(|on| covers(*on, *a)) => {
                        later = true;
                    }
                    Err(_)
                        if door
                            .open
                            .keys()
                            .any(|on| covers(*on, *a) && wanted.contains(on)) => {}
                    Err(e) => {
                        problems.insert(*a, text!("{address}", address = a.to_string(); e));
                    }
                }
            }
            later
        };
        // Connections on an address that stays wanted survive its listener being replaced.
        self.keep(
            wanted
                .iter()
                .copied()
                .chain(self.open.keys().copied())
                .collect(),
        );
        let later = open(self, true);
        let old: Vec<SocketAddr> = self
            .open
            .keys()
            .copied()
            .filter(|a| !wanted.contains(a))
            .collect();
        for a in old {
            if let Some(task) = self.open.remove(&a) {
                task.abort();
                // The socket closes with the task.
                let _ = task.await;
                handover::let_go(a);
                tracing::info!(addr = %a, "no longer listening");
            }
        }
        if later {
            open(self, false);
        }
        self.keep(wanted.to_vec());
        for (a, problem) in &problems {
            if self.problems.get(a) != Some(problem) {
                tracing::warn!(%problem, "can't listen; trying again");
            }
        }
        self.problems = problems;
    }
}

impl std::fmt::Debug for Door {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Door")
            .field("open", &self.addresses())
            .finish_non_exhaustive()
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.close();
    }
}

fn bind(addr: SocketAddr, beside: &[SocketAddr]) -> Result<TcpListener, ListenError> {
    // Both wildcards on one port: each takes its own family.
    let both = addr.ip().is_unspecified()
        && beside
            .iter()
            .any(|a| a.is_ipv4() && a.ip().is_unspecified() && a.port() == addr.port());
    if let Some(l) = handover::take(addr, both) {
        return TcpListener::from_std(l).map_err(|e| ListenError::Bind(addr, e));
    }
    let bound = || {
        let socket = if addr.is_ipv6() {
            TcpSocket::new_v6()?
        } else {
            TcpSocket::new_v4()?
        };
        // Elsewhere it lets another program take the port over.
        #[cfg(unix)]
        socket.set_reuseaddr(true)?;
        if addr.is_ipv6() && both {
            socket2::SockRef::from(&socket).set_only_v6(true)?;
        }
        socket.bind(addr)?;
        socket.listen(1024)
    };
    let mut opened = bound();
    if matches!(&opened, Err(e) if e.kind() == io::ErrorKind::AddrInUse) && handover::make_way(addr)
    {
        opened = bound();
    }
    match opened {
        Ok(l) => Ok(l),
        Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {
            Err(ListenError::Reserved(addr))
        }
        Err(e) => Err(ListenError::Bind(addr, e)),
    }
}

/// Accept connections, and run each TLS handshake in its own task so that a stalled client
/// can't hold up others.
async fn accept_loop(
    listener: TcpListener,
    tls: Option<Tls>,
    tx: mpsc::Sender<(Stream, Conn)>,
    handshakes: Arc<Semaphore>,
    kept: watch::Receiver<Arc<[SocketAddr]>>,
) {
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                use io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
                if !matches!(
                    e.kind(),
                    ConnectionAborted | ConnectionRefused | ConnectionReset
                ) {
                    // Out of file descriptors and the like: back off instead of spinning.
                    tracing::warn!(error = %e, "accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let Ok(local) = tcp.local_addr() else {
            continue;
        };
        let conn = Conn {
            peer,
            local: plain(local),
        };
        let _ = tcp.set_nodelay(true);
        let ended = ended(kept.clone(), conn.local);
        let Some(Tls {
            acceptor,
            ends_after_handshake,
        }) = tls.clone()
        else {
            let stream = Stream {
                io: Io::Plain(tcp),
                ended,
            };
            if tx.send((stream, conn)).await.is_err() {
                return;
            }
            continue;
        };
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            tracing::debug!(%peer, "too many TLS handshakes in progress; dropping a connection");
            continue;
        };
        let tx = tx.clone();
        tokio::spawn(async move {
            let stream = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    tracing::debug!(%peer, error = %e, "TLS handshake failed");
                    return;
                }
                Err(_) => {
                    tracing::debug!(%peer, "TLS handshake timed out");
                    return;
                }
            };
            drop(permit);
            if stream.get_ref().1.alpn_protocol() == Some(ends_after_handshake) {
                tracing::debug!(%peer, "answered a protocol that is only a handshake");
                return;
            }
            let stream = Stream {
                io: Io::Tls(Box::new(stream)),
                ended,
            };
            let _ = tx.send((stream, conn)).await;
        });
    }
}

/// Resolves once the server no longer listens on `local`.
fn ended(mut kept: watch::Receiver<Arc<[SocketAddr]>>, local: SocketAddr) -> Ended {
    Box::pin(async move {
        // Without a sender the server is stopping, which lets requests finish.
        if kept
            .wait_for(|k| !k.iter().any(|on| covers(*on, local)))
            .await
            .is_err()
        {
            std::future::pending::<()>().await;
        }
    })
}

type Ended = Pin<Box<dyn Future<Output = ()> + Send>>;

enum Io {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

/// A connection, which ends when the address it came in on is no longer listened on.
pub struct Stream {
    io: Io,
    ended: Ended,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream").finish_non_exhaustive()
    }
}

impl Stream {
    fn poll_ended(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        match self.ended.as_mut().poll(cx) {
            Poll::Ready(()) => Err(io::ErrorKind::ConnectionAborted.into()),
            Poll::Pending => Ok(()),
        }
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Io::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Io::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            Io::Tls(s) => Pin::new(s).poll_write_vectored(cx, bufs),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match &self.io {
            Io::Plain(s) => s.is_write_vectored(),
            Io::Tls(s) => s.is_write_vectored(),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_flush(cx),
            Io::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Io::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// The connections of a door, for axum.
#[derive(Debug)]
pub struct Incoming {
    rx: mpsc::Receiver<(Stream, Conn)>,
}

impl axum::serve::Listener for Incoming {
    type Io = Stream;
    type Addr = Conn;

    async fn accept(&mut self) -> (Stream, Conn) {
        match self.rx.recv().await {
            Some(conn) => conn,
            // Shutting down: nothing more comes.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Conn> {
        // Only asked for logging; there is no one address.
        let a = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        Ok(Conn { peer: a, local: a })
    }
}

impl Connected<IncomingStream<'_, Incoming>> for Conn {
    fn connect_info(stream: IncomingStream<'_, Incoming>) -> Self {
        *stream.remote_addr()
    }
}

/// Serve `app` on the connections until `stop` resolves, then let open requests finish.
/// Requests carry the peer's address (`ConnectInfo<SocketAddr>`) and [`Local`].
pub async fn serve(
    incoming: Incoming,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let app = tower::util::MapRequestLayer::new(|mut req: Request| {
        if let Some(ConnectInfo(conn)) = req.extensions().get::<ConnectInfo<Conn>>().copied() {
            req.extensions_mut().insert(ConnectInfo(conn.peer));
            req.extensions_mut().insert(Local(conn.local));
        }
        req
    })
    .layer(app);
    let app = Router::new().fallback_service(app);
    axum::serve(incoming, app.into_make_service_with_connect_info::<Conn>())
        .with_graceful_shutdown(stop)
        .await
}

#[cfg(test)]
mod tests {
    use axum::serve::Listener as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// One that waits already as its address opens isn't taken for one whose address is gone. It
    /// was, once in a while, so this looks more than once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_first_connection_stays() {
        for _ in 0..300 {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let on = listener.local_addr().unwrap();
            let mut waits = TcpStream::connect(on).await.unwrap();
            waits.write_all(b"!").await.unwrap();
            let (mut door, mut incoming) = Door::new(None);
            let first = tokio::spawn(async move {
                let (mut stream, _) = incoming.accept().await;
                stream.read_u8().await
            });
            door.accept(listener, on);
            assert_eq!(first.await.unwrap().unwrap(), b'!');
        }
    }

    #[test]
    fn a_wildcard_takes_its_family() {
        let covers = |on: &str, to: &str| covers(on.parse().unwrap(), to.parse().unwrap());
        assert!(covers("0.0.0.0:80", "10.0.0.1:80"));
        assert!(covers("[::]:80", "[2001:db8::1]:80"));
        assert!(covers("[::]:80", "10.0.0.1:80"));
        assert!(!covers("0.0.0.0:80", "[2001:db8::1]:80"));
        assert!(!covers("0.0.0.0:80", "10.0.0.1:81"));
        assert!(!covers("10.0.0.1:80", "10.0.0.2:80"));
    }
}
