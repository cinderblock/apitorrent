//! TLS on a peer connection.
//!
//! Peers of SSL torrents come to the ordinary peer port, and are told apart by the first bytes
//! they send. Whoever connects names the torrent it wants in the TLS handshake (SNI), by its
//! info hash in hex, so the other side knows which certificate to show.

use apitorrent_text::{Text, text};
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use rustls::server::Acceptor;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf};
use tokio::time::timeout;
use tokio_rustls::{LazyConfigAcceptor, TlsConnector};

use super::Tls;
use crate::peer::BoxIo;

/// How many bytes tell a TLS handshake.
const FIRST: usize = 6;

/// A stream whose first bytes were looked at, and are read again.
struct Replay {
    first: [u8; FIRST],
    /// How many of them there are, and how many were read again.
    len: usize,
    read: usize,
    io: BoxIo,
}

/// Whether a connection that begins with `first` may be TLS: a handshake record with a
/// `ClientHello`. A BitTorrent handshake begins with byte 19. An encrypted one (MSE) begins with
/// a random number, which looks like this about once in 2^32 times.
fn may_be_tls(first: &[u8]) -> bool {
    let fits = |(i, b): (usize, &u8)| match i {
        0 => *b == 0x16,
        1 => *b == 3,
        2 => (1..=3).contains(b),
        // The record's length: at most 2^14.
        3 => *b <= 0x40,
        5 => *b == 1,
        _ => true,
    };
    first.iter().enumerate().all(fits)
}

/// Look at what a peer sends first: the stream, as if nobody had, and whether it is TLS.
pub(crate) async fn sniff(mut io: BoxIo, patience: Duration) -> io::Result<(BoxIo, bool)> {
    let mut first = [0; FIRST];
    let mut len = 0;
    let look = async {
        while len < FIRST && may_be_tls(&first[..len]) {
            match io.read(&mut first[len..]).await? {
                0 => break,
                n => len += n,
            }
        }
        io::Result::Ok(())
    };
    timeout(patience, look)
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
    let tls = len == FIRST && may_be_tls(&first);
    let replay = Replay {
        first,
        len,
        read: 0,
        io,
    };
    Ok((Box::new(replay), tls))
}

/// Do the TLS handshake with a peer that connected to us. `find` has the way to meet the peers
/// of the torrent it names, if that is here and is an SSL torrent. Returns both.
pub(crate) async fn accept(
    io: BoxIo,
    patience: Duration,
    find: impl FnOnce(&Sha1Hash) -> Option<Arc<Tls>>,
) -> Result<(BoxIo, Sha1Hash, Arc<Tls>), Text> {
    let handshake = async {
        let hello = LazyConfigAcceptor::new(Acceptor::default(), io)
            .await
            .map_err(|e| text!("TLS handshake failed"; e))?;
        let hash = hello
            .client_hello()
            .server_name()
            .and_then(named)
            .ok_or_else(|| text!("the TLS handshake names no torrent"))?;
        // The same silence for one that isn't here and one that isn't an SSL torrent.
        let tls =
            find(&hash).ok_or_else(|| text!("the TLS handshake names no SSL torrent of ours"))?;
        let stream = hello
            .into_stream(tls.server.clone())
            .await
            .map_err(|e| text!("TLS handshake failed"; e))?;
        Ok((Box::new(stream) as BoxIo, hash, tls))
    };
    timeout(patience, handshake)
        .await
        .map_err(|_| text!("TLS handshake timed out"))?
}

/// The torrent a server name stands for. More after the hash is ignored, as libtorrent does: a
/// v2 hash goes by its first 20 bytes.
fn named(server_name: &str) -> Option<Sha1Hash> {
    let mut hash = [0; 20];
    hex::decode_to_slice(server_name.get(..40)?, &mut hash).ok()?;
    Some(Sha1Hash(hash))
}

/// Do the TLS handshake with a peer we connected to, for this torrent.
pub(crate) async fn connect(
    io: BoxIo,
    patience: Duration,
    config: Arc<ClientConfig>,
    torrent: Sha1Hash,
) -> Result<BoxIo, Text> {
    let name = ServerName::try_from(torrent.to_hex()).map_err(|e| text!("TLS is impossible"; e))?;
    let stream = timeout(patience, TlsConnector::from(config).connect(name, io))
        .await
        .map_err(|_| text!("TLS handshake timed out"))?
        .map_err(|e| text!("TLS handshake failed"; e))?;
    Ok(Box::new(stream))
}

impl AsyncRead for Replay {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.read < self.len {
            let n = buf.remaining().min(self.len - self.read);
            buf.put_slice(&self.first[self.read..self.read + n]);
            self.read += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Replay {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::{may_be_tls, named, sniff};
    use crate::peer::BoxIo;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    #[test]
    fn only_a_client_hello_looks_like_tls() {
        assert!(may_be_tls(&[0x16, 3, 1, 2, 0, 1]));
        assert!(may_be_tls(&[0x16, 3, 3, 6, 0xff, 1]));
        assert!(!may_be_tls(b"\x13BitTo"));
        assert!(!may_be_tls(b"GET / "));
        // A server's hello, SSL 2, and a record too long.
        assert!(!may_be_tls(&[0x16, 3, 3, 0, 90, 2]));
        assert!(!may_be_tls(&[0x16, 2, 0, 0, 90, 1]));
        assert!(!may_be_tls(&[0x16, 3, 3, 0x41, 0, 1]));
    }

    #[test]
    fn a_server_name_is_an_info_hash() {
        let hash = "0123456789abcdef0123456789ABCDEF01234567";
        assert_eq!(named(hash).unwrap().to_hex(), hash.to_lowercase());
        // A whole v2 hash goes by its first 20 bytes.
        assert_eq!(named(&format!("{hash}{}", &hash[..24])), named(hash));
        assert_eq!(named(&hash[1..]), None);
        assert_eq!(named("tracker.example.org"), None);
        assert_eq!(named(&"ä".repeat(40)), None);
    }

    /// Whatever comes, in whatever portions, is read in full afterwards.
    #[tokio::test]
    async fn sniffing_loses_nothing() {
        for (sent, tls) in [
            (&b"\x13BitTorrent protocol"[..], false),
            (&[0x16, 3, 1, 2, 0, 1, 9, 9, 9][..], true),
            (&[0x16, 3, 1][..], false),
            (&b""[..], false),
        ] {
            let (ours, mut theirs) = tokio::io::duplex(2);
            let send = tokio::spawn(async move {
                theirs.write_all(sent).await.unwrap();
            });
            let io: BoxIo = Box::new(ours);
            let (mut io, was_tls) = sniff(io, Duration::from_secs(5)).await.unwrap();
            assert_eq!(was_tls, tls, "{sent:?}");
            let mut got = Vec::new();
            io.read_to_end(&mut got).await.unwrap();
            assert_eq!(got, sent);
            send.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_silent_peer_is_given_up_on() {
        let (ours, _theirs) = tokio::io::duplex(16);
        let gave_up = sniff(Box::new(ours), Duration::from_millis(20)).await;
        assert_eq!(gave_up.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
    }
}
