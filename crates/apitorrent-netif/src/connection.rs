//! Closing a connection without leaving the end of it to the system.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use socket2::SockRef;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::TcpStream;

use crate::Net;

/// How long the other side has to close too.
const CLOSING: Duration = Duration::from_secs(10);

/// A TCP connection that closes through its own socket.
///
/// When a program closes a connection first, the system answers the rest of it alone. Linux
/// routes some of those answers as if the socket had never been pinned: the last ACK over
/// IPv6, and a reset for data that was on its way. They are empty, but they show the peer's
/// address to the ordinary network. So on a bound [`Net`], dropping this says goodbye and
/// keeps the socket until the other side has closed as well. A connection cut short, by a
/// slow peer or the end of the program, is reset instead, which goes through the pin too.
#[derive(Debug)]
pub struct Connection {
    /// `None` once dropped.
    stream: Option<TcpStream>,
    /// The network it lives on and its generation; `None` when unbound.
    net: Option<(Net, u64)>,
}

impl Connection {
    /// Take over `stream`, which `net` opened or accepted.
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
            let closed = tokio::time::timeout(CLOSING, net.hold_from(generation, goodbye)).await;
            if let Ok(Ok(Ok(()))) = closed {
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
