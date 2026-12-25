//! Moving a uTP download to TCP, when [`crate::held_back`] says that may be faster.
//!
//! The peer never sees two connections that have shaken hands, since clients refuse the second:
//!
//! 1. A TCP connection opens, and nothing is said on it. If it can't, the peer stays on uTP.
//! 2. Nothing more is asked for over uTP, and what was asked for arrives.
//! 3. The uTP connection closes, and the peer acknowledges that.
//! 4. We shake hands over TCP. If that fails, it is dialed again at once, uTP first. If the peer
//!    closes before it sends anything, it may have taken us for a second connection: it gets one
//!    more try over TCP at once, and then uTP.
//! 5. TCP's rate is compared with uTP's, and the [`Outcome`] is remembered for the address.

use std::time::{Duration, Instant};

use apitorrent_text::Text;

use super::{ActorMsg, MAX_UTP_HINTS, Peer, TorrentActor};
use crate::address::{PeerAddr, Transport};
use crate::peer::{self, BoxIo};
use crate::picker::PeerKey;
use crate::route::Lease;

/// How long blocks may take to arrive before uTP closes without them. The torrent looks once a
/// second, so it is 2 s at most.
const DRAIN: Duration = Duration::from_secs(1);

/// How long the peer may take to acknowledge the close, looked at once a second too.
const CLOSE: Duration = Duration::from_secs(2);

/// How long the peer may send over TCP before its rate counts, for TCP to get up to speed.
const WARM_UP: Duration = Duration::from_secs(5);

/// How long its rate is measured.
const MEASURE: Duration = Duration::from_secs(5);

/// How moving the peer at an address to TCP went. A network change forgets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// By a quarter or more. The next dial tries TCP first.
    Faster,
    NoFaster,
    /// No TCP connection, no handshake on it, or the peer closed it before it sent anything, twice.
    Unreachable,
    /// The peer closed it once before it sent anything. The next dial tries TCP once more.
    Refused {
        /// The rate over uTP, in bytes a second.
        before: u64,
        /// When the uTP connection closed.
        closed: Instant,
    },
}

/// Compares a moved peer's rate with the one it had over uTP.
#[derive(Debug)]
pub(super) struct Trial {
    /// The rate over uTP, in bytes a second.
    before: u64,
    /// What the peer had sent when it moved.
    downloaded: u64,
    /// The network's generation it moved on.
    generation: u64,
    /// When its uTP connection closed.
    closed: Instant,
    /// Whether this is the second try.
    again: bool,
    /// Since when it could send as fast as it can.
    since: Option<Instant>,
    /// When measuring began, and what the peer had sent by then.
    start: Option<(Instant, u64)>,
}

impl Trial {
    fn new(before: u64, downloaded: u64, generation: u64) -> Self {
        Self {
            before,
            downloaded,
            generation,
            closed: Instant::now(),
            again: false,
            since: None,
            start: None,
        }
    }

    /// Look at what the peer has sent. `free` when it may send as fast as it can.
    fn look(&mut self, now: Instant, downloaded: u64, free: bool) -> Option<Outcome> {
        if !free {
            (self.since, self.start) = (None, None);
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < WARM_UP {
            return None;
        }
        let (start, had) = *self.start.get_or_insert((now, downloaded));
        let took = now.saturating_duration_since(start);
        if took < MEASURE {
            return None;
        }
        let bytes = u128::from(downloaded.saturating_sub(had));
        // bytes / took >= before * 5 / 4
        let faster = bytes * 4000 >= u128::from(self.before) * 5 * took.as_millis();
        Some(if faster {
            Outcome::Faster
        } else {
            Outcome::NoFaster
        })
    }
}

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
    /// Its rate over that.
    rate: u64,
    stage: Stage,
    /// When the stage began.
    since: Instant,
}

impl Move {
    fn new(key: PeerKey, rate: u64, stage: Stage) -> Self {
        Self {
            key,
            rate,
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
    /// Start to move a peer to TCP, which sends at `rate` over uTP. False when it can't be now:
    /// another one is on its way or waits for its unchoke, a limit on connecting is reached, a
    /// proxy is in use, or no more outcomes can be remembered.
    pub(super) fn move_to_tcp(&mut self, key: PeerKey, rate: u64) -> bool {
        if self.tcp_tries.len() >= MAX_UTP_HINTS {
            return false;
        }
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
                // The uTP connection ends too, and the move with it.
                Err(_changed) => return,
            };
            let _ = tx.send(ActorMsg::TcpOpened { peer: key, result }).await;
        });
        self.to_tcp = Some(Move::new(key, rate, Stage::Opening));
        true
    }

    pub(super) fn on_tcp_opened(&mut self, key: PeerKey, result: Result<Box<OpenTcp>, Text>) {
        let opening = |m: &mut Move| m.key == key && matches!(m.stage, Stage::Opening);
        let Some(Move { rate, .. }) = self.to_tcp.take_if(opening) else {
            return;
        };
        match result {
            Ok(tcp) => {
                self.to_tcp = Some(Move::new(key, rate, Stage::Draining(tcp)));
                self.continue_move();
            }
            Err(reason) => {
                tracing::debug!(key, %reason, "no TCP connection; the peer stays on uTP");
                if let Some(peer) = self.peers.get(&key) {
                    self.tcp_tries
                        .insert(peer.addr.clone(), Outcome::Unreachable);
                }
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
                    rate,
                    stage: Stage::Draining(tcp),
                    ..
                }) = self.to_tcp.take()
                {
                    self.to_tcp = Some(Move::new(key, rate, Stage::Closing(tcp)));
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
    /// connection that waits. False when it wasn't, or when the torrent stopped or the network
    /// changed meanwhile.
    pub(super) fn finish_move(&mut self, key: PeerKey) -> bool {
        let closing = |m: &mut Move| m.key == key && matches!(m.stage, Stage::Closing(_));
        let Some(Move {
            rate,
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
        if lease.uplink.net.generation() != lease.generation {
            return false;
        }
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
        peer.trial = Some(Trial::new(rate, downloaded, lease.generation));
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

    /// A connection is ready. If it is a moved peer's, but not over TCP, the handshake there
    /// failed.
    pub(super) fn move_answered(&mut self, key: PeerKey) {
        if let Some(peer) = self.peers.get_mut(&key)
            && peer.link.transport != Transport::Tcp
            && peer.trial.take().is_some()
        {
            self.tcp_tries
                .insert(peer.addr.clone(), Outcome::Unreachable);
        }
    }

    /// Whether to dial an address over TCP first, for a download. `peer` is the new connection,
    /// and goes on trial if TCP was refused there before.
    pub(super) fn dials_tcp_first(&mut self, addr: &PeerAddr, peer: &mut Peer) -> bool {
        match self.tcp_tries.get(addr) {
            Some(Outcome::Faster) => true,
            Some(&Outcome::Refused { before, closed }) => {
                self.tcp_tries.remove(addr);
                peer.moved = true;
                peer.trial = Some(Trial {
                    closed,
                    again: true,
                    ..Trial::new(before, 0, peer.on.uplink.net.generation())
                });
                true
            }
            _ => false,
        }
    }

    /// A connection closed. If it is a moved peer's on trial, remember how that went. True when
    /// the peer shook hands over TCP and closed before it sent anything: it may have taken us for
    /// a second connection.
    pub(super) fn move_failed(&mut self, key: PeerKey, reason: &Text) -> bool {
        let Some(peer) = self.peers.get_mut(&key) else {
            return false;
        };
        let Some(trial) = peer.trial.take() else {
            return false;
        };
        // Neither says anything about TCP.
        if self.finished || peer.on.uplink.net.generation() != trial.generation {
            return false;
        }
        let sent = peer.downloaded > trial.downloaded;
        let shook_hands = peer.tx.is_some();
        let refused = !sent && shook_hands;
        let outcome = if sent {
            Outcome::NoFaster
        } else if refused && !trial.again {
            Outcome::Refused {
                before: trial.before,
                closed: trial.closed,
            }
        } else {
            Outcome::Unreachable
        };
        tracing::debug!(
            addr = %peer.addr,
            %reason,
            sent,
            shook_hands,
            again = trial.again,
            after_utp = ?trial.closed.elapsed(),
            "a peer that moved to TCP closed"
        );
        self.tcp_tries.insert(peer.addr.clone(), outcome);
        refused
    }

    /// See whether TCP is faster for the peers that moved.
    pub(super) fn judge_moves(&mut self) {
        if self.finished {
            return;
        }
        let now = Instant::now();
        let holding = self.asks_for_nothing();
        for peer in self.peers.values_mut() {
            let Some(trial) = &mut peer.trial else {
                continue;
            };
            let limited = self
                .entries
                .iter()
                .any(|e| e.key == peer.entry && e.throttle.limits_download());
            let free = !peer.peer_choking && !holding && !limited;
            if let Some(outcome) = trial.look(now, peer.downloaded, free) {
                tracing::debug!(addr = %peer.addr, before = trial.before, ?outcome, "tried TCP");
                peer.trial = None;
                self.tcp_tries.insert(peer.addr.clone(), outcome);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;

    use super::super::{ActorMsg, Command, RECONNECT_AFTER, TorrentActor, TorrentHandle};
    use super::{Outcome, Stage, Trial};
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
        from: SocketAddr,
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

    async fn until<F>(what: &str, handle: &TorrentHandle, ok: F)
    where
        F: Fn(&mut TorrentActor) -> bool + Copy + Send + 'static,
    {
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
        key.is_some_and(|k| actor.move_to_tcp(k, 1_000_000))
    }

    fn outcome(actor: &mut TorrentActor) -> Option<Outcome> {
        assert!(actor.tcp_tries.len() <= 1);
        actor.tcp_tries.values().next().copied()
    }

    /// The seeder `behind` an address that passes uTP on to it, and counts the connections. What
    /// comes over TCP is for the caller to answer.
    async fn front(behind: SocketAddr) -> (SocketAddr, TcpListener, Arc<AtomicUsize>) {
        let (utp, tcp) = loop {
            let local = "127.0.0.1:0".parse().unwrap();
            let utp = apitorrent_utp::UtpSocket::bind(local).await.unwrap();
            // Something else may have the TCP port of that number.
            if let Ok(tcp) = TcpListener::bind(utp.local_addr()).await {
                break (utp, tcp);
            }
        };
        let addr = utp.local_addr();
        let came = Arc::new(AtomicUsize::new(0));
        let count = came.clone();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = utp.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                let mut to = TcpStream::connect(behind).await.unwrap();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                });
            }
        });
        (addr, tcp, came)
    }

    /// The peer is back on uTP, over a second connection, and won't be moved again.
    async fn back_on_utp(leech: &TorrentHandle, came: &AtomicUsize) {
        until("uTP again", leech, |actor| {
            outcome(actor) == Some(Outcome::Unreachable)
                && (actor.peers.values()).any(|p| p.link.utp.is_some() && p.rate_down > 0)
        })
        .await;
        assert!(!leech.stats().finished, "too late to show anything");
        assert_eq!(came.load(Ordering::Relaxed), 2);
        let watched = |actor: &mut TorrentActor| actor.peers.values().any(|p| p.watch.is_some());
        assert!(!ask(leech, watched).await);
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

        let (addr, tcp, came) = front(seeder.listen_addr()).await;
        drop(tcp);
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
        assert_eq!(ask(&leech, outcome).await, Some(Outcome::Unreachable));

        finish(&leech, to.path(), &bytes).await;
        assert_eq!(ask(&seed, |actor| actor.uploaded).await, LEN as u64);
        assert_eq!(
            came.load(Ordering::Relaxed),
            1,
            "the same connection all along"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_handshake_goes_back_to_utp() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, seed) = seeding(from.path(), &torrent, &bytes).await;
        let (addr, tcp, came) = front(seeder.listen_addr()).await;
        tokio::spawn(async move { while tcp.accept().await.is_ok() {} });
        let (_leecher, leech) = leeching(to.path(), &torrent, addr).await;

        until("the start of the move", &leech, start).await;
        back_on_utp(&leech, &came).await;
        finish(&leech, to.path(), &bytes).await;
        assert_eq!(ask(&seed, |actor| actor.uploaded).await, LEN as u64);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_that_always_takes_us_for_a_duplicate_gets_utp_again_at_once() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, seed) = seeding(from.path(), &torrent, &bytes).await;
        let (addr, tcp, came) = front(seeder.listen_addr()).await;
        let refused = Arc::new(AtomicUsize::new(0));
        let count = refused.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = tcp.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                refuse(stream).await;
            }
        });
        let (leecher, leech) = leeching(to.path(), &torrent, addr).await;

        until("a download over uTP", &leech, |actor| {
            actor.peers.values().any(|p| p.downloaded > 0)
        })
        .await;
        // The answer above is in plain BitTorrent.
        leecher.set_encryption(apitorrent_mse::Policy::Disabled);
        until("the start of the move", &leech, start).await;
        let began = Instant::now();
        back_on_utp(&leech, &came).await;
        assert!(began.elapsed() < RECONNECT_AFTER, "it waited");
        assert_eq!(refused.load(Ordering::Relaxed), 2, "TCP twice, no more");
        finish(&leech, to.path(), &bytes).await;
        assert_eq!(ask(&seed, |actor| actor.uploaded).await, LEN as u64);
    }

    /// Answer the handshake, as another peer than us, and close.
    async fn refuse(mut stream: TcpStream) {
        let mut handshake = [0; apitorrent_wire::HANDSHAKE_LEN];
        if stream.read_exact(&mut handshake).await.is_ok() {
            handshake[48..].fill(b'x');
            let _ = stream.write_all(&handshake).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_that_takes_us_for_a_duplicate_once_moves_all_the_same() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, _seed) = seeding(from.path(), &torrent, &bytes).await;
        let behind = seeder.listen_addr();
        let (addr, tcp, came) = front(behind).await;
        tokio::spawn(async move {
            let (first, _) = tcp.accept().await.unwrap();
            refuse(first).await;
            while let Ok((mut from, _)) = tcp.accept().await {
                let mut to = TcpStream::connect(behind).await.unwrap();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                });
            }
        });
        let (leecher, leech) = leeching(to.path(), &torrent, addr).await;

        until("a download over uTP", &leech, |actor| {
            actor.peers.values().any(|p| p.downloaded > 0)
        })
        .await;
        // The first answer over TCP is in plain BitTorrent.
        leecher.set_encryption(apitorrent_mse::Policy::Disabled);
        until("the start of the move", &leech, start).await;
        let began = Instant::now();
        until("a download over TCP", &leech, |actor| {
            assert!(actor.peers.len() <= 1, "never two connections");
            (actor.peers.values()).any(|p| {
                let over_tcp = p.link.transport == Transport::Tcp && p.downloaded > 0;
                over_tcp && p.trial.as_ref().is_some_and(|t| t.again)
            })
        })
        .await;
        assert!(began.elapsed() < RECONNECT_AFTER, "it waited");
        assert_eq!(ask(&leech, outcome).await, None, "still on trial");
        assert_eq!(came.load(Ordering::Relaxed), 1, "never back on uTP");
        finish(&leech, to.path(), &bytes).await;
    }

    /// Interrupt a move as it begins, and in another download once TCP is open. Either way the
    /// download ends well, and nothing is held against the address.
    async fn interrupted(
        interrupt: fn(&mut TorrentActor),
        seeder_after: fn(&mut TorrentActor),
        go_on: fn(&mut TorrentActor),
    ) {
        for at_once in [true, false] {
            let (torrent, bytes) = torrent();
            let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let (seeder, seed) = seeding(from.path(), &torrent, &bytes).await;
            let (_leecher, leech) = leeching(to.path(), &torrent, seeder.listen_addr()).await;

            until("the start of the move", &leech, move |actor| {
                let started = start(actor);
                if started && at_once {
                    interrupt(actor);
                }
                started
            })
            .await;
            if !at_once {
                until("an open TCP connection", &leech, move |actor| {
                    let opening =
                        (actor.to_tcp.as_ref()).is_some_and(|m| matches!(m.stage, Stage::Opening));
                    if !opening {
                        interrupt(actor);
                    }
                    !opening
                })
                .await;
            }
            until("the end of the move", &leech, |actor| {
                actor.to_tcp.is_none() && actor.peers.values().all(|p| p.trial.is_none())
            })
            .await;
            assert!(!leech.stats().finished, "too late to show anything");
            ask(&seed, seeder_after).await;
            ask(&leech, go_on).await;
            until("the rest", &leech, |actor| actor.finished).await;
            assert_eq!(ask(&leech, outcome).await, None);
            finish(&leech, to.path(), &bytes).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_torrent_stopped_midway_goes_on_later() {
        fn entries(actor: &TorrentActor) -> Vec<super::super::EntryKey> {
            actor.entries.iter().map(|e| e.key).collect()
        }
        interrupted(
            |actor| {
                for key in entries(actor) {
                    actor.pause_entry(key);
                }
                assert!(actor.to_tcp.is_none() && actor.peers.is_empty());
            },
            |_| {},
            |actor| {
                for key in entries(actor) {
                    actor.entry_mut(key).expect("just listed").resume();
                }
                actor.claim();
                actor.connect_more();
            },
        )
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_network_change_midway_ends_the_move() {
        interrupted(
            |actor| {
                let peer = actor.peers.values().next().expect("the seeder");
                peer.on.uplink.net.renew();
            },
            // Its uTP connection only fell silent, and we come back from the same address, so
            // it would take us for a duplicate.
            TorrentActor::shutdown_peers,
            // As when the session tells of a new network.
            |actor| {
                actor.retry_at.clear();
                actor.connect_more();
            },
        )
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_address_that_was_faster_over_tcp_gets_it_first() {
        let (torrent, bytes) = torrent();
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seeder, _seed) = seeding(from.path(), &torrent, &bytes).await;
        let addr = seeder.listen_addr();
        let (_leecher, leech) = leeching(to.path(), &torrent, addr).await;

        until("a download over uTP", &leech, |actor| {
            (actor.peers.values()).any(|p| p.link.utp.is_some() && p.downloaded > 0)
        })
        .await;
        ask(&leech, move |actor| {
            actor.tcp_tries.insert(addr.into(), Outcome::Faster);
            actor.shutdown_peers();
            actor.connect_more();
        })
        .await;
        until("a download over TCP", &leech, |actor| {
            let mut peers = actor.peers.values();
            peers.any(|p| p.link.transport == Transport::Tcp && p.downloaded > 0)
        })
        .await;
        finish(&leech, to.path(), &bytes).await;
    }

    /// What a trial says of a peer that sends `rate` bytes a second after 1 MB/s over uTP, and in
    /// which second.
    fn tried(trial: &mut Trial, from: Instant, rate: u64) -> Option<(u64, Outcome)> {
        (0..=30).find_map(|s| {
            let answer = trial.look(from + Duration::from_secs(s), s * rate, true);
            answer.map(|outcome| (s, outcome))
        })
    }

    #[test]
    fn a_quarter_faster_counts_as_faster() {
        let now = Instant::now();
        let trial = || Trial::new(1_000_000, 0, 0);
        let (faster, no_faster) = (Outcome::Faster, Outcome::NoFaster);
        assert_eq!(tried(&mut trial(), now, 1_250_000), Some((10, faster)));
        assert_eq!(tried(&mut trial(), now, 1_240_000), Some((10, no_faster)));
        assert_eq!(tried(&mut trial(), now, 0), Some((10, no_faster)));
    }

    #[test]
    fn a_trial_starts_over_when_the_peer_may_not_send_freely() {
        let now = Instant::now();
        let mut trial = Trial::new(1_000_000, 0, 0);
        for s in 0..9 {
            let at = now + Duration::from_secs(s);
            assert_eq!(trial.look(at, s * 2_000_000, true), None);
        }
        let choked = now + Duration::from_secs(9);
        assert_eq!(trial.look(choked, 18_000_000, false), None);
        let again = now + Duration::from_secs(100);
        let answer = tried(&mut trial, again, 2_000_000);
        assert_eq!(answer, Some((10, Outcome::Faster)));
    }
}
