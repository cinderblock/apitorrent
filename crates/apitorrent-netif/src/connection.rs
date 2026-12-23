//! Closing sockets without leaving the end of them to the system.

use std::io;
use std::net::SocketAddr;
use std::ops::Deref;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
use tokio::sync::oneshot;

use crate::Net;

/// How long the other side has to close too, and a connection nobody waits for any more to
/// open, so that it can be closed.
const CLOSING: Duration = Duration::from_secs(10);

/// How long a UDP socket stays for answers that come late.
const LATE: Duration = Duration::from_secs(5);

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

    /// Notice when the other end is gone without a word, though nothing is sent: in about a
    /// minute, or two on Windows, which decides itself how often to ask.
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
        self.stream().poll_read(cx, buf)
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

/// A UDP socket for asking something. On a bound [`Net`] it stays open a little after it is
/// dropped: the system answers a datagram for a closed port with "unreachable", by whatever
/// route it likes, and that packet quotes who was asked.
#[derive(Debug)]
pub struct Datagrams {
    /// `None` once dropped.
    socket: Option<UdpSocket>,
    bound: bool,
}

impl Datagrams {
    pub(crate) fn new(socket: UdpSocket, bound: bool) -> Self {
        Self {
            socket: Some(socket),
            bound,
        }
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
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                tokio::time::sleep(LATE).await;
                drop(socket);
            });
        }
    }
}
