//! Moving a uTP download to TCP, when [`crate::held_back`] says that may be faster.
//!
//! The peer never sees two connections that have shaken hands, since clients refuse the second:
//!
//! 1. A TCP connection opens, and nothing is said on it. If it can't, the peer stays on uTP.
//! 2. Nothing more is asked for over uTP, and what was asked for arrives.
//! 3. The uTP connection closes, and the peer acknowledges that.
//! 4. We shake hands over TCP. If that fails, the peer is dialed again at once, uTP first.

use std::time::{Duration, Instant};

use super::{ActorMsg, Peer, TorrentActor};
use crate::address::Transport;
use crate::peer::{self, BoxIo};
use crate::picker::PeerKey;
use crate::route::Lease;

/// How long blocks may take to arrive before uTP closes without them. The torrent looks once a
/// second, so it is 2 s at most.
const DRAIN: Duration = Duration::from_secs(1);

/// How long the peer may take to acknowledge the close, looked at once a second too.
const CLOSE: Duration = Duration::from_secs(2);

/// A TCP connection on which nothing was said yet, and the right to use it.
pub(crate) struct OpenTcp {
    stream: BoxIo,
    lease: Lease,
}

enum Stage {
    Opening,
    Draining(Box<OpenTcp>),
    Closing(Box<OpenTcp>),
}

/// A peer on its way from uTP to TCP.
pub(super) struct Move {
    /// Its uTP connection.
    key: PeerKey,
    stage: Stage,
    /// When the stage began.
    since: Instant,
}

impl Move {
    fn new(key: PeerKey, stage: Stage) -> Self {
        Self {
            key,
            stage,
            since: Instant::now(),
        }
    }

    pub(super) fn key(&self) -> PeerKey {
        self.key
    }

    /// Whether nothing more is asked for over the uTP connection.
    pub(super) fn holds(&self, key: PeerKey) -> bool {
        self.key == key && !matches!(self.stage, Stage::Opening)
    }
}

impl TorrentActor {
    /// Start to move a peer to TCP. False when it can't be now: another one is on its way or
    /// waits for its unchoke, a limit on connecting is reached, or a proxy is in use.
    pub(super) fn move_to_tcp(&mut self, key: PeerKey) -> bool {
        if self.to_tcp.is_some() || self.peers.values().any(|p| p.moved && p.peer_choking) {
            return false;
        }
        let Some(peer) = self.peers.get(&key) else {
            return false;
        };
        let (addr, entry, uplink) = (peer.addr.clone(), peer.entry, peer.on.uplink.clone());
        if uplink.dialer.proxy().is_some() {
            return false;
        }
        let Some(half_open) = self.shared.half_open.try_acquire() else {
            return false;
        };
        if !self.shared.connect_rate.try_take(1) {
            return false;
        }
        let lease = self.lease(entry, &uplink);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _half_open = half_open;
            let open = uplink.dialer.open(&addr, Transport::Tcp);
            let result = match lease.hold(open).await {
                Ok(Ok((stream, _))) => Ok(Box::new(OpenTcp { stream, lease })),
                Ok(Err(e)) => Err(e),
                Err(changed) => Err(changed.to_string()),
            };
            let _ = tx.send(ActorMsg::TcpOpened { peer: key, result }).await;
        });
        self.to_tcp = Some(Move::new(key, Stage::Opening));
        true
    }

    pub(super) fn on_tcp_opened(&mut self, key: PeerKey, result: Result<Box<OpenTcp>, String>) {
        let opening = |m: &mut Move| m.key == key && matches!(m.stage, Stage::Opening);
        if self.to_tcp.take_if(opening).is_none() {
            return;
        }
        match result {
            Ok(tcp) => {
                self.to_tcp = Some(Move::new(key, Stage::Draining(tcp)));
                self.continue_move();
            }
            Err(reason) => {
                tracing::debug!(key, %reason, "no TCP connection; the peer stays on uTP");
            }
        }
    }

    /// Go on with the move, if what it waits for has come or took too long.
    pub(super) fn continue_move(&mut self) {
        let Some(moving) = &self.to_tcp else {
            return;
        };
        let (key, waited) = (moving.key, moving.since.elapsed());
        let Some(peer) = self.peers.get(&key) else {
            self.to_tcp = None;
            return;
        };
        match moving.stage {
            // Nothing is left to speed up.
            Stage::Draining(_) if self.finished => self.to_tcp = None,
            Stage::Draining(_) if peer.requests.is_empty() || waited >= DRAIN => {
                peer.close();
                if let Some(Move {
                    stage: Stage::Draining(tcp),
                    ..
                }) = self.to_tcp.take()
                {
                    self.to_tcp = Some(Move::new(key, Stage::Closing(tcp)));
                }
            }
            Stage::Closing(_) if waited >= CLOSE => {
                // It isn't waited for any longer.
                if let Some(task) = &peer.task {
                    task.abort();
                }
                if !self.finish_move(key) {
                    self.close_peers(&[key]);
                }
            }
            _ => {}
        }
    }

    /// The uTP connection `key` is closed: if that was to move the peer, shake hands on the TCP
    /// connection that waits. False when it wasn't, or when the torrent stopped meanwhile.
    pub(super) fn finish_move(&mut self, key: PeerKey) -> bool {
        let closing = |m: &mut Move| m.key == key && matches!(m.stage, Stage::Closing(_));
        let Some(Move {
            stage: Stage::Closing(tcp),
            ..
        }) = self.to_tcp.take_if(closing)
        else {
            return false;
        };
        if !self.running() || self.picker.is_none() || self.stopping.is_some() {
            return false;
        }
        let Some(old) = self.peers.get_mut(&key) else {
            return false;
        };
        let OpenTcp { stream, lease } = *tcp;
        let (addr, entry) = (old.addr.clone(), old.entry);
        // It keeps its place under the connection limits, and its totals.
        let slots = std::mem::take(&mut old.slots);
        let (downloaded, uploaded) = (old.downloaded, old.uploaded);
        self.drop_peer(key);

        let key = self.shared.next_key();
        let on = self.on_uplink(entry, &lease.uplink);
        let ours = self.our_handshake(&on);
        let pieces = self.layout.piece_count();
        let mut peer = Peer::new(addr.clone(), entry, on, pieces, true, slots);
        peer.moved = true;
        (peer.downloaded, peer.last_down) = (downloaded, downloaded);
        (peer.uploaded, peer.last_up) = (uploaded, uploaded);
        let throttle = self.entry(entry).expect("it has a peer").throttle.clone();
        let task = tokio::spawn(peer::run_outbound(
            addr,
            Some(stream),
            peer::UtpHint::Yes,
            ours,
            self.info_hashes.get_v2().map(|v2| v2.truncated()),
            None,
            key,
            self.max_message,
            self.peer_tx.clone(),
            throttle,
            lease,
        ));
        peer.task = Some(task.abort_handle());
        self.peers.insert(key, peer);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
    use tokio::sync::oneshot;

    use super::super::{ActorMsg, Command, TorrentActor, TorrentHandle};
    use crate::bitfield::Bitfield;
    use crate::limits::TorrentLimits;
    use crate::{AddTorrent, Session, SessionConfig, Transport};

    const LEN: usize = 3_000_000;

    fn config() -> SessionConfig {
        SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            // Under load, a dial that gave up on uTP would start on TCP.
            utp_connect_timeout: Duration::from_secs(30),
            ..SessionConfig::default()
        }
    }

    fn torrent() -> (Arc<Torrent>, Vec<u8>) {
        let bytes: Vec<u8> = (0..LEN as u64)
            .map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_be_bytes()[0])
            .collect();
        let built = TorrentBuilder::new("f.bin", Version::V1)
            .piece_length(64 * 1024)
            .file(FileSource::from_bytes(&[], bytes.clone()))
            .build()
            .unwrap();
        (Arc::new(Torrent::from_bytes(&built).unwrap()), bytes)
    }

    /// A seeder that takes a few seconds for the whole torrent.
    async fn seeding(dir: &Path, torrent: &Arc<Torrent>, bytes: &[u8]) -> (Session, TorrentHandle) {
        std::fs::write(dir.join("f.bin"), bytes).unwrap();
        let session = Session::start(SessionConfig {
            upload_rate: 1_000_000,
            ..config()
        })
        .await
        .unwrap();
        let handle = session
            .add_torrent(AddTorrent::new(torrent.clone(), dir.to_path_buf()))
            .unwrap();
        handle.wait_finished().await;
        (session, handle)
    }

    async fn leeching(
        dir: &Path,
        torrent: &Arc<Torrent>,
        from: std::net::SocketAddr,
    ) -> (Session, TorrentHandle) {
        let session = Session::start(config()).await.unwrap();
        let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
        let handle = session
            .add_torrent(AddTorrent {
                have: Some(Bitfield::new(pieces)),
                peers: vec![from.into()],
                // Two pieces at a time, so that what was asked for arrives well within `DRAIN`.
                limits: TorrentLimits {
                    memory: Some(128 * 1024),
                    ..TorrentLimits::default()
                },
                ..AddTorrent::new(torrent.clone(), dir.to_path_buf())
            })
            .unwrap();
        (session, handle)
    }

    async fn ask<T: Send + 'static>(
        handle: &TorrentHandle,
        f: impl FnOnce(&mut TorrentActor) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = oneshot::channel();
        let run = Command::Test(Box::new(move |actor| {
            let _ = tx.send(f(actor));
        }));
        assert!(handle.tx.send(ActorMsg::Command(run)).await.is_ok());
        rx.await.unwrap()
    }

    async fn until(what: &str, handle: &TorrentHandle, ok: fn(&mut TorrentActor) -> bool) {
        let wait = async {
            while !ask(handle, ok).await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(30), wait).await;
        assert!(waited.is_ok(), "{what}: {:?}", handle.stats());
    }

    /// Move the one peer, once it has sent us something over uTP.
    fn start(actor: &mut TorrentActor) -> bool {
        let mut peers = actor.peers.iter();
        let sending = peers.find(|(_, p)| p.link.utp.is_some() && p.downloaded > 0);
        let key = sending.map(|(k, _)| *k);
        key.is_some_and(|k| actor.move_to_tcp(k))
    }

    async fn finish(leech: &TorrentHandle, dir: &Path, bytes: &[u8]) {
        let done = tokio::time::timeout(Duration::from_secs(60), leech.wait_finished()).await;
        let stats = done.expect("the download timed out");
        assert_eq!(stats.downloaded, LEN as u64, "every block once");
        assert!(leech.shutdown().await.unwrap().is_full());
        assert!(std::fs::read(dir.join("f.bin")).unwrap() == bytes);
    }

    #[test]
    fn off_unless_asked_for() {
        assert!(!SessionConfig::default().utp_to_tcp);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_download_goes_on_over_tcp() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, seed) = seeding(from.path(), &torrent, &bytes).await;
        let (_leecher, leech) = leeching(to.path(), &torrent, seeder.listen_addr()).await;

        until("the start of the move", &leech, start).await;
        until("a download over TCP", &leech, |actor| {
            assert!(actor.peers.len() <= 1, "never two connections");
            let mut peers = actor.peers.values();
            peers.any(|p| p.moved && p.link.transport == Transport::Tcp && p.rate_down > 0)
        })
        .await;
        assert!(
            !leech.stats().finished,
            "it moved too late to show anything"
        );
        let peers = leech.peers().await;
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].transport, Transport::Tcp);

        finish(&leech, to.path(), &bytes).await;
        assert_eq!(
            ask(&seed, |actor| actor.uploaded).await,
            LEN as u64,
            "no block was sent twice"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_tcp_connection_changes_nothing() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, seed) = seeding(from.path(), &torrent, &bytes).await;

        // The seeder behind an address that only speaks uTP.
        let local = "127.0.0.1:0".parse().unwrap();
        let front = apitorrent_utp::UtpSocket::bind(local).await.unwrap();
        let addr = front.local_addr();
        let came = Arc::new(AtomicUsize::new(0));
        let (count, behind) = (came.clone(), seeder.listen_addr());
        tokio::spawn(async move {
            while let Ok((mut utp, _)) = front.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                let mut tcp = tokio::net::TcpStream::connect(behind).await.unwrap();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut utp, &mut tcp).await;
                });
            }
        });
        let (_leecher, leech) = leeching(to.path(), &torrent, addr).await;

        until("the start of the move", &leech, start).await;
        until("the end of the move", &leech, |actor| {
            actor.to_tcp.is_none()
        })
        .await;
        assert!(
            !leech.stats().finished,
            "it moved too late to show anything"
        );
        let peers = leech.peers().await;
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].transport, Transport::Utp);

        finish(&leech, to.path(), &bytes).await;
        assert_eq!(ask(&seed, |actor| actor.uploaded).await, LEN as u64);
        assert_eq!(
            came.load(Ordering::Relaxed),
            1,
            "the same connection all along"
        );
    }
}
