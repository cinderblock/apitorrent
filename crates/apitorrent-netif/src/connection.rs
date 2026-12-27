//! Closing sockets without leaving the end of them to the system.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
use tokio::sync::oneshot;

use crate::Net;
use crate::gather::Gather;

/// How long the other side has to close too, and a connection nobody waits for any more to
/// open, so that it can be closed.
const CLOSING: Duration = Duration::from_secs(10);

/// How long a UDP socket stays for what comes late.
const LATE: Duration = Duration::from_secs(5);

/// How often one of those is read, if it answers.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The answer to a datagram that comes once its socket was dropped, if it needs one.
pub type LateAnswer = fn(&[u8]) -> Option<Vec<u8>>;

/// Sockets that were dropped and stay a little, with their ports.
type Late = HashMap<u64, (u16, std::net::UdpSocket)>;

/// Those of the whole process, which shares its ports.
static KEPT: LazyLock<Mutex<Late>> = LazyLock::new(Mutex::default);

/// A TCP connection that closes through its own socket.
///
/// When a program closes a connection first, the system answers the rest of it alone. Linux
/// routes some of those answers as if the socket had never been pinned: the last ACK over
/// IPv6, and a reset for whatever comes once the socket is gone. They are empty, but they
/// show the peer's address to the ordinary network. So on a bound [`Net`], dropping this says
/// goodbye and keeps the socket until the other side has closed as well. A connection cut
/// short, by a slow peer or the end of the program, is reset instead, which goes through the
/// pin too, and leaves the other side nothing to send again.
#[derive(Debug)]
pub struct Connection {
    /// `None` once dropped.
    stream: Option<TcpStream>,
    /// The network it lives on and its generation; `None` when unbound.
    net: Option<(Net, u64)>,
    gather: Gather,
}

impl Connection {
    /// Take over `stream`, which a listener of `net` accepted.
    pub fn new(net: &Net, stream: TcpStream) -> Self {
        let net = net.is_bound().then(|| (net.clone(), net.generation()));
        if net.is_some() {
            reset_on_close(&stream, true);
        }
        Self {
            stream: Some(stream),
            net,
            gather: Gather::default(),
        }
    }

    /// Connect `socket`, pinned and bound by `net`, to `to`. Giving up on this leaves the
    /// attempt to a task that sees it through and closes it: the answer to a connection
    /// request whose socket is gone would be reset by the system.
    pub(crate) async fn open(net: &Net, socket: TcpSocket, to: SocketAddr) -> io::Result<Self> {
        // From the start: the program may end before anything here runs again.
        let _ = SockRef::from(&socket).set_linger(Some(Duration::ZERO));
        let net = net.clone();
        let (mut done, opened) = oneshot::channel();
        tokio::spawn(async move {
            let connecting = socket.connect(to);
            tokio::pin!(connecting);
            let result = tokio::select! {
                result = &mut connecting => result,
                () = done.closed() => match tokio::time::timeout(CLOSING, connecting).await {
                    Ok(result) => result,
                    Err(_) => return,
                },
            };
            // Unwanted, it comes back in the error, and is dropped here.
            let _ = done.send(result.map(|stream| Self::new(&net, stream)));
        });
        opened
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::ConnectionAborted.into()))
    }

    /// A connection of a network that isn't bound, which needs none of this.
    pub(crate) fn unbound(stream: TcpStream) -> Self {
        Self {
            stream: Some(stream),
            net: None,
            gather: Gather::default(),
        }
    }

    fn get(&self) -> &TcpStream {
        self.stream.as_ref().expect("only dropping takes it")
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.get().local_addr()
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.get().peer_addr()
    }

    pub fn set_nodelay(&self, yes: bool) -> io::Result<()> {
        self.get().set_nodelay(yes)
    }

    /// Notice when the other end is gone without a word, though nothing is sent: in about two
    /// minutes. The system decides how many times it asks.
    pub fn keep_alive(&self) -> io::Result<()> {
        let every = TcpKeepalive::new()
            .with_time(Duration::from_secs(30))
            .with_interval(Duration::from_secs(10));
        SockRef::from(self.get()).set_tcp_keepalive(&every)
    }

    fn stream(&mut self) -> Pin<&mut TcpStream> {
        Pin::new(self.stream.as_mut().expect("only dropping takes it"))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let (Some(mut stream), Some((net, generation))) = (self.stream.take(), self.net.take())
        else {
            return;
        };
        // Outside a runtime, it is reset.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            let goodbye = async {
                let _ = stream.shutdown().await;
                let mut rest = vec![0; 16 * 1024];
                while stream.read(&mut rest).await? > 0 {}
                io::Result::Ok(())
            };
            let goodbye = tokio::time::timeout(CLOSING, goodbye);
            // On Linux the goodbye goes on after the network changed, which may have been a
            // second address for the same interface. The socket can't use another one.
            // Elsewhere the system doesn't answer the wrong way, so the port is freed at once.
            let closed = if cfg!(target_os = "linux") {
                goodbye.await.ok()
            } else {
                net.hold_from(generation, goodbye)
                    .await
                    .ok()
                    .and_then(Result::ok)
            };
            if let Some(Ok(())) = closed {
                reset_on_close(&stream, false);
            }
        });
    }
}

/// Whether closing the socket resets the connection, leaving nothing behind.
fn reset_on_close(stream: &TcpStream, yes: bool) {
    // It fails only on a connection that is over.
    let _ = SockRef::from(stream).set_linger(yes.then_some(Duration::ZERO));
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        loop {
            let read = self.stream().poll_read(cx, buf);
            let Self { stream, gather, .. } = &mut *self;
            let stream = stream.as_ref().expect("only dropping takes it");
            if read.is_ready() {
                gather.read(stream, buf.filled().len() - before);
            } else if gather.poll_give_up(stream, cx) {
                continue;
            }
            return read;
        }
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.stream().poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.stream().poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.stream().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.stream().poll_shutdown(cx)
    }
}

/// A UDP socket. On a bound [`Net`] it stays open a little after it is dropped: Linux answers a
/// datagram for a closed port with "unreachable", by whatever route it likes, and that packet
/// quotes the datagram: who sent it, and what it says. Whoever opens a socket on the same port
/// through a [`Net`] gets the port at once.
#[derive(Debug)]
pub struct Datagrams {
    /// `None` once dropped.
    socket: Option<UdpSocket>,
    bound: bool,
    answer: Option<LateAnswer>,
}

impl Datagrams {
    pub(crate) fn new(socket: UdpSocket, bound: bool) -> Self {
        Self {
            socket: Some(socket),
            bound,
            answer: None,
        }
    }

    /// The socket, no longer watched by the runtime, and what [`keep`] needs to know.
    #[cfg(unix)]
    pub(crate) fn into_parts(
        mut self,
    ) -> io::Result<(std::net::UdpSocket, bool, Option<LateAnswer>)> {
        let socket = self.socket.take().expect("only dropping takes it");
        Ok((socket.into_std()?, self.bound, self.answer))
    }

    /// What to say to whoever still sends once this is dropped, so that they stop.
    pub fn answer_late(&mut self, answer: LateAnswer) {
        self.answer = Some(answer);
    }
}

impl Deref for Datagrams {
    type Target = UdpSocket;

    fn deref(&self) -> &UdpSocket {
        self.socket.as_ref().expect("only dropping takes it")
    }
}

impl Drop for Datagrams {
    fn drop(&mut self) {
        if self.bound
            && let Some(socket) = self.socket.take()
            && let Ok(socket) = socket.into_std()
        {
            keep(socket, self.answer);
        }
    }
}

/// Hold a dropped socket for [`LATE`], if there is a runtime to do it.
pub(crate) fn keep(socket: std::net::UdpSocket, answer: Option<LateAnswer>) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(kept) = Kept::new(socket) else {
        return;
    };
    runtime.spawn(async move {
        let end = tokio::time::Instant::now() + LATE;
        if let Some(answer) = answer {
            while tokio::time::Instant::now() < end && kept.answer(answer) {
                tokio::time::sleep(LOOK_EVERY).await;
            }
        }
        tokio::time::sleep_until(end).await;
        drop(kept);
    });
}

/// An entry of [`KEPT`]. It goes when this does, if it is still there.
struct Kept(u64);

impl Kept {
    /// The socket is read only if it answers. Otherwise what comes stays in its buffer, or is lost
    /// once that is full. Either way the system has nothing to refuse.
    fn new(socket: std::net::UdpSocket) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let port = socket.local_addr().ok()?.port();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        kept().insert(id, (port, socket));
        Some(Self(id))
    }

    /// Answer what has come. Returns whether the socket is still there.
    fn answer(&self, answer: LateAnswer) -> bool {
        const AT_ONCE: usize = 1_000;
        let kept = kept();
        let Some((_, socket)) = kept.get(&self.0) else {
            return false;
        };
        let mut buf = [0; 2048];
        for _ in 0..AT_ONCE {
            match socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if let Some(reply) = answer(&buf[..n]) {
                        // It fails when the network is gone, and then nobody waits for it.
                        let _ = socket.send_to(&reply, from);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                // An error of an earlier send, or a datagram too long for the buffer.
                Err(_) => {}
            }
        }
        true
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        kept().remove(&self.0);
    }
}

fn kept() -> MutexGuard<'static, Late> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Close the dropped sockets on `port`, for one that needs it now. Returns whether there were any.
pub(crate) fn release(port: u16) -> bool {
    let mut kept = kept();
    let before = kept.len();
    kept.retain(|_, (p, _)| *p != port);
    kept.len() < before
}
