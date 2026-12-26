//! [`Datagrams`] in two halves, for a socket that receives a lot.

use std::io;
use std::net::SocketAddr;
use std::task::{Context, Poll};

use crate::Datagrams;

#[cfg(unix)]
pub use unix::{ReceiveHalf, SendHalf};
#[cfg(not(unix))]
pub use whole::{ReceiveHalf, SendHalf};

#[cfg(unix)]
mod unix {
    use std::net::UdpSocket;

    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    use super::{Context, Poll, SocketAddr, io};
    use crate::LateAnswer;

    /// Sends. It stays open a little after it is dropped, as [`Datagrams`] does.
    #[derive(Debug)]
    pub struct SendHalf {
        /// `None` once dropped.
        socket: Option<AsyncFd<UdpSocket>>,
        bound: bool,
        answer: Option<LateAnswer>,
    }

    /// Receives. While it [rests](Self::rest), what arrives waits in the socket's buffer and wakes
    /// nobody. A socket the runtime watches wakes a thread for every datagram, wanted or not.
    #[derive(Debug)]
    pub struct ReceiveHalf(Watched);

    #[derive(Debug)]
    enum Watched {
        Yes(AsyncFd<UdpSocket>),
        No(UdpSocket),
        /// Only while changing from one to the other, or after that failed.
        Lost,
    }

    pub(super) fn split(
        socket: UdpSocket,
        bound: bool,
        answer: Option<LateAnswer>,
    ) -> io::Result<(SendHalf, ReceiveHalf)> {
        let receive = ReceiveHalf(Watched::No(socket.try_clone()?));
        let send = SendHalf {
            socket: Some(watch(socket, Interest::WRITABLE)?),
            bound,
            answer,
        };
        Ok((send, receive))
    }

    impl SendHalf {
        fn socket(&self) -> &AsyncFd<UdpSocket> {
            self.socket.as_ref().expect("only dropping takes it")
        }

        pub fn poll_send_to(
            &self,
            cx: &mut Context<'_>,
            buf: &[u8],
            target: SocketAddr,
        ) -> Poll<io::Result<usize>> {
            loop {
                let mut ready = std::task::ready!(self.socket().poll_write_ready(cx))?;
                if let Ok(sent) = ready.try_io(|s| s.get_ref().send_to(buf, target)) {
                    return Poll::Ready(sent);
                }
            }
        }

        pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
            self.socket()
                .async_io(Interest::WRITABLE, |s| s.send_to(buf, target))
                .await
        }
    }

    impl Drop for SendHalf {
        fn drop(&mut self) {
            if self.bound
                && let Some(socket) = self.socket.take()
            {
                crate::connection::keep(socket.into_inner(), self.answer);
            }
        }
    }

    impl ReceiveHalf {
        /// Wait until there may be something to receive.
        pub async fn readable(&mut self) -> io::Result<()> {
            if let Watched::No(_) = self.0
                && let Watched::No(socket) = std::mem::replace(&mut self.0, Watched::Lost)
            {
                self.0 = Watched::Yes(watch(socket, Interest::READABLE)?);
            }
            match &self.0 {
                Watched::Yes(socket) => {
                    // Reading finds out whether it is, and says so to the runtime.
                    socket.readable().await?.retain_ready();
                    Ok(())
                }
                _ => Err(lost()),
            }
        }

        /// Don't wake anyone for what arrives, until the next [`readable`](Self::readable).
        pub fn rest(&mut self) {
            if let Watched::Yes(_) = self.0
                && let Watched::Yes(socket) = std::mem::replace(&mut self.0, Watched::Lost)
            {
                self.0 = Watched::No(socket.into_inner());
            }
        }

        /// What has arrived, or `WouldBlock`. It works while resting too.
        pub fn try_recv_from(&mut self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
            match &self.0 {
                Watched::Yes(s) => s.try_io(Interest::READABLE, |s| s.recv_from(buf)),
                Watched::No(s) => s.recv_from(buf),
                Watched::Lost => Err(lost()),
            }
        }
    }

    /// Have the runtime watch `socket`, until [`AsyncFd::into_inner`] or dropping ends it.
    #[allow(unsafe_code)]
    fn watch(socket: UdpSocket, interest: Interest) -> io::Result<AsyncFd<UdpSocket>> {
        // SAFETY: the `AsyncFd` owns the socket, which keeps its descriptor open and the same, and
        // nothing here takes it out or replaces it (`get_mut`) while it is watched.
        Ok(unsafe { AsyncFd::register_with_interest(socket, interest) }?)
    }

    fn lost() -> io::Error {
        io::Error::other("the runtime could not watch the socket")
    }
}

/// Where the runtime isn't woken for a socket nobody waits for (Windows), so resting is free.
#[cfg(not(unix))]
mod whole {
    use std::sync::Arc;

    use super::{Context, Datagrams, Poll, SocketAddr, io};

    /// Sends.
    #[derive(Debug)]
    pub struct SendHalf(Arc<Datagrams>);

    /// Receives.
    #[derive(Debug)]
    pub struct ReceiveHalf(Arc<Datagrams>);

    pub(super) fn split(socket: Datagrams) -> (SendHalf, ReceiveHalf) {
        let socket = Arc::new(socket);
        (SendHalf(socket.clone()), ReceiveHalf(socket))
    }

    impl SendHalf {
        pub fn poll_send_to(
            &self,
            cx: &mut Context<'_>,
            buf: &[u8],
            target: SocketAddr,
        ) -> Poll<io::Result<usize>> {
            self.0.poll_send_to(cx, buf, target)
        }

        pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
            self.0.send_to(buf, target).await
        }
    }

    impl ReceiveHalf {
        /// Wait until there may be something to receive.
        pub async fn readable(&mut self) -> io::Result<()> {
            self.0.readable().await
        }

        /// Don't wake anyone for what arrives, until the next [`readable`](Self::readable).
        pub fn rest(&mut self) {}

        /// What has arrived, or `WouldBlock`.
        pub fn try_recv_from(&mut self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
            self.0.try_recv_from(buf)
        }
    }
}

impl Datagrams {
    /// Split it in a half that sends and one that receives. The port is taken until both are gone.
    pub fn into_halves(self) -> io::Result<(SendHalf, ReceiveHalf)> {
        #[cfg(unix)]
        {
            let (socket, bound, answer) = self.into_parts()?;
            unix::split(socket, bound, answer)
        }
        #[cfg(not(unix))]
        Ok(whole::split(self))
    }
}
