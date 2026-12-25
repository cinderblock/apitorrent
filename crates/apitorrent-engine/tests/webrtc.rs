//! Peers over WebRTC between sessions, brought together by a WebSocket tracker on this
//! machine: who gets the data, what the tracker is told, and when nothing connects at all.

use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::{
    AddTorrent, EntryParams, PeerHost, ProxySettings, Session, SessionConfig, TorrentHandle,
    Transport, Via, Way, WebRtc,
};
use apitorrent_metainfo::{FileSource, Magnet, Torrent, TorrentBuilder, Version};
use apitorrent_proxy::testing::TestProxy;
use apitorrent_tracker::testing::WebSocketTracker;

#[allow(dead_code)]
mod publisher;
use publisher::Publisher;

const NAME: &str = "file.bin";

fn config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

/// Slow enough to look at while it runs.
fn slow() -> SessionConfig {
    SessionConfig {
        upload_rate: 150_000,
        ..config()
    }
}

fn data() -> Vec<u8> {
    (0..300_000u32)
        .map(|i| u8::try_from((i * 7 + i / 255) % 251).unwrap())
        .collect()
}

#[derive(Default)]
struct Kind<'a> {
    private: bool,
    root: Option<&'a str>,
}

fn torrent(tracker: &WebSocketTracker, version: Version, kind: &Kind<'_>) -> Arc<Torrent> {
    let mut torrent = TorrentBuilder::new(NAME, version)
        .piece_length(32 * 1024)
        .tracker_tier(vec![tracker.url()])
        .private(kind.private)
        .file(FileSource::from_bytes(&[], data()));
    if let Some(root) = kind.root {
        torrent = torrent.ssl_cert(root);
    }
    Arc::new(Torrent::from_bytes(&torrent.build().unwrap()).unwrap())
}

struct Peer {
    session: Session,
    handle: TorrentHandle,
    dir: tempfile::TempDir,
}

impl Peer {
    async fn start(config: SessionConfig, torrent: &Arc<Torrent>, seeds: bool) -> Self {
        let session = Session::start(config).await.unwrap();
        Self::on(session, torrent, seeds).await
    }

    async fn on(session: Session, torrent: &Arc<Torrent>, seeds: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        if seeds {
            std::fs::write(dir.path().join(NAME), data()).unwrap();
        }
        let handle = session
            .add_torrent(AddTorrent::new(torrent.clone(), dir.path()))
            .unwrap();
        eventually("the check", || handle.checked().is_some()).await;
        Self {
            session,
            handle,
            dir,
        }
    }

    async fn finish(&self) {
        let done = tokio::time::timeout(Duration::from_secs(40), self.handle.wait_finished());
        done.await
            .unwrap_or_else(|_| panic!("download timed out: {:?}", self.handle.stats()));
        assert_eq!(std::fs::read(self.dir.path().join(NAME)).unwrap(), data());
    }

    async fn unused(&self) -> bool {
        self.handle.trackers().await[0].unused
    }
}

/// Long enough for a peer to notice that the other one is gone without a word.
async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..1200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// The seeder is known to the tracker before the leecher asks for peers.
async fn known(tracker: &WebSocketTracker) {
    eventually("the seeder's announce", || !tracker.log().is_empty()).await;
}

async fn connected(peer: &Peer) {
    for _ in 0..400 {
        if !peer.handle.peers().await.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nobody connected");
}

/// Long enough for something that shouldn't happen to have happened.
async fn a_while() {
    tokio::time::sleep(Duration::from_secs(2)).await;
}

async fn transfers(utp: bool, version: Version, private: bool) {
    let tracker = WebSocketTracker::start().await.unwrap();
    let kind = Kind {
        private,
        ..Kind::default()
    };
    let torrent = torrent(&tracker, version, &kind);
    let seeder = Peer::start(SessionConfig { utp, ..slow() }, &torrent, true).await;
    known(&tracker).await;
    let leecher = Peer::start(SessionConfig { utp, ..config() }, &torrent, false).await;
    connected(&leecher).await;
    for (peer, offered) in [(&leecher, true), (&seeder, false)] {
        connected(peer).await;
        let peers = peer.handle.peers().await;
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].transport, Transport::WebRtc);
        assert!(peers[0].encrypted);
        assert_eq!(peers[0].outbound, offered);
        assert_eq!(peer.session.connections(), 1);
    }
    leecher.finish().await;
    assert_eq!(tracker.connections(), 2);

    // Both told the tracker one address: the one they have on this machine, with the peer port.
    let log = tracker.log();
    let sdps = |key: &str| -> Vec<String> {
        let one = |v: &serde_json::Value| v["sdp"].as_str().unwrap().to_owned();
        log.iter()
            .flat_map(|m| match &m[key] {
                serde_json::Value::Array(all) => all.iter().map(|o| one(&o["offer"])).collect(),
                serde_json::Value::Null => Vec::new(),
                v => vec![one(v)],
            })
            .collect()
    };
    let offers = sdps("offers");
    // Five with each of its announces; a slow machine sees a second one.
    assert!(!offers.is_empty() && offers.len() % 5 == 0);
    for (texts, peer) in [(offers, &leecher), (sdps("answer"), &seeder)] {
        assert!(!texts.is_empty());
        let port = peer.session.listen_port();
        for sdp in texts {
            let candidates: Vec<&str> = sdp.lines().filter(|l| l.contains("candidate:")).collect();
            assert_eq!(candidates.len(), 1, "{sdp}");
            let here = format!(" 127.0.0.1 {port} typ host");
            assert!(candidates[0].contains(&here), "{sdp}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfers_beside_utp() {
    transfers(true, Version::V1, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfers_without_utp() {
    transfers(false, Version::Hybrid, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_torrents_own_tracker_works() {
    transfers(true, Version::V2, true).await;
}

/// The metadata and then the data, with the tracker hearing of one peer throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_link_works() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let _seeder = Peer::start(config(), &torrent, true).await;
    known(&tracker).await;
    let session = Session::start(config()).await.unwrap();
    let magnet = Magnet {
        info_hashes: torrent.info.info_hashes(),
        display_name: None,
        trackers: vec![tracker.url()],
        web_seeds: Vec::new(),
        peers: Vec::new(),
        select_only: None,
    };
    let mut fetch = session.fetch_metadata(&magnet, None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait());
    let fetched = fetched.await.expect("in time").expect("metadata");
    assert_eq!(fetched.info[..], torrent.info.raw().unwrap()[..]);
    assert!(fetched.peers.is_empty(), "nobody that could be dialed");

    // The torrent carries on: the offers that are still out there are its to take up.
    let dir = tempfile::tempdir().unwrap();
    let handle = session
        .add_torrent(AddTorrent {
            tracker_session: Some(fetched.trackers),
            ..AddTorrent::new(torrent.clone(), dir.path())
        })
        .unwrap();
    a_while().await;
    let ours = |m: &&serde_json::Value| m["left"].as_u64().is_some_and(|left| left > 0);
    let log = tracker.log();
    let events: Vec<&serde_json::Value> = log.iter().filter(ours).map(|m| &m["event"]).collect();
    assert_eq!(events, ["started"], "one session: {log:?}");
    assert!(!handle.trackers().await[0].unused);
}

/// Neither the tracker nor any peer hears from us, before or after.
async fn stays_away(session: Session, tracker: &WebSocketTracker, torrent: &Arc<Torrent>) {
    let peer = Peer::on(session, torrent, false).await;
    a_while().await;
    assert_eq!(tracker.connections(), 0);
    assert!(peer.unused().await);
    assert!(peer.handle.peers().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_means_off() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let off = WebRtc {
        on: false,
        stun: None,
    };
    let config = SessionConfig {
        webrtc: off,
        ..config()
    };
    let session = Session::start(config).await.unwrap();
    assert!(!session.webrtc_active());
    stays_away(session, &tracker, &torrent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proxy_is_never_gone_around() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let proxy = TestProxy::socks5(None).await.unwrap();
    for (peers, trackers, force) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let session = Session::start(config()).await.unwrap();
        let settings = ProxySettings {
            proxy: proxy.proxy(),
            way: Way::AsTorrents,
            peers,
            trackers,
            force,
        };
        session.set_proxy(Some(settings)).unwrap();
        assert!(session.webrtc().on && !session.webrtc_active());
        stays_away(session, &tracker, &torrent).await;
    }
    assert!(proxy.requests().is_empty());
}

/// Turned off while in use, by the setting or by a proxy, what there is ends at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_it_off_closes_what_is_open() {
    let proxy = TestProxy::socks5(None).await.unwrap();
    for by_proxy in [false, true] {
        let tracker = WebSocketTracker::start().await.unwrap();
        let torrent = torrent(&tracker, Version::V1, &Kind::default());
        let very_slow = SessionConfig {
            upload_rate: 20_000,
            ..config()
        };
        let seeder = Peer::start(very_slow, &torrent, true).await;
        known(&tracker).await;
        let leecher = Peer::start(config(), &torrent, false).await;
        connected(&leecher).await;
        let turn = |on: bool| {
            if by_proxy {
                let settings = ProxySettings {
                    proxy: proxy.proxy(),
                    way: Way::AsTorrents,
                    peers: false,
                    trackers: true,
                    force: false,
                };
                leecher.session.set_proxy((!on).then_some(settings))
            } else {
                leecher.session.set_webrtc(WebRtc { on, stun: None })
            }
        };
        turn(false).unwrap();
        eventually("the leecher's end", || leecher.session.connections() == 0).await;
        eventually("the seeder's end", || seeder.session.connections() == 0).await;
        a_while().await;
        assert!(leecher.unused().await && !seeder.unused().await);
        assert_eq!(leecher.session.connections(), 0);
        assert_eq!(tracker.connections(), 2, "nobody came back");

        turn(true).unwrap();
        connected(&leecher).await;
        assert!(!leecher.unused().await);
    }
    assert!(proxy.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ssl_torrent_doesnt_use_it() {
    let publisher = Publisher::new();
    let tracker = WebSocketTracker::start().await.unwrap();
    let kind = Kind {
        root: Some(&publisher.root),
        ..Kind::default()
    };
    let torrent = torrent(&tracker, Version::V1, &kind);
    let session = Session::start(config()).await.unwrap();
    stays_away(session, &tracker, &torrent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_banned_address_isnt_met() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let seeder = Peer::start(slow(), &torrent, true).await;
    known(&tracker).await;
    let here = PeerHost::Ip("127.0.0.1".parse().unwrap());
    let session = Session::start(config()).await.unwrap();
    session.ban(&here);
    let leecher = Peer::on(session, &torrent, false).await;
    let answered = || tracker.log().iter().any(|m| m.get("answer").is_some());
    eventually("the seeder's answer", answered).await;
    a_while().await;
    assert!(leecher.handle.peers().await.is_empty());
    assert!(seeder.handle.peers().await.is_empty());

    // One that is connected already goes.
    let other = Peer::start(config(), &torrent, false).await;
    connected(&other).await;
    seeder.session.ban(&here);
    eventually("the banned peer's end", || {
        seeder.session.connections() == 0
    })
    .await;
}

/// One that was taken off the list, after it had refused the torrent, isn't talked to any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_tracker_that_refused_is_left() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = TorrentBuilder::new(NAME, Version::V1)
        .piece_length(32 * 1024)
        .tracker_tier(vec![tracker.url()])
        // It refuses whoever has this much left.
        .file(FileSource::from_bytes(&[], vec![7; 666]));
    let torrent = Arc::new(Torrent::from_bytes(&torrent.build().unwrap()).unwrap());
    let peer = Peer::start(config(), &torrent, false).await;
    for _ in 0..400 {
        if peer.handle.trackers().await[0].error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let error = peer.handle.trackers().await[0].error.clone();
    assert!(error.unwrap().to_string().contains("go away"));
    peer.handle.set_trackers(0, Vec::new()).await;
    let left = || tracker.log().last().unwrap()["event"] == "stopped";
    eventually("the goodbye", left).await;
}

/// The tracker takes two entries of a torrent for one peer, and one's goodbye for the other's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_stays_announced_when_another_leaves() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let peer = Peer::start(config(), &torrent, false).await;
    let events = || -> Vec<String> {
        let log = tracker.log();
        let event = |m: &serde_json::Value| m["event"].as_str().unwrap_or_default().to_owned();
        log.iter().map(event).collect()
    };
    let count = |event: &str| events().iter().filter(|e| *e == event).count();
    eventually("the first entry", || count("started") == 1).await;
    peer.handle.pause_entry(0).await;
    eventually("its goodbye", || count("stopped") == 1).await;
    peer.handle.add_entry(EntryParams::new(1)).await;
    eventually("the second entry", || count("started") == 2).await;
    // The older one takes over, and then the newer one leaves.
    peer.handle.resume_entry(0).await;
    eventually("the first again", || count("started") == 3).await;
    peer.handle.pause_entry(1).await;
    eventually("the second's goodbye", || count("stopped") == 2).await;
    let announced = || events().last().is_some_and(|e| e != "stopped");
    eventually("the first after that", announced).await;
}

/// Paused and resumed while its first announce is under way, a torrent ends up announced, and
/// the announce that was given up isn't taken for a failure of the tracker's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quick_resume_is_announced() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let torrent = torrent(&tracker, Version::V1, &Kind::default());
    let peer = Peer::start(config(), &torrent, false).await;
    for _ in 0..5 {
        peer.handle.pause().await;
        peer.handle.resume().await;
    }
    let announced = || {
        tracker
            .log()
            .last()
            .is_some_and(|m| m["event"] != "stopped")
    };
    eventually("the announce", announced).await;
    a_while().await;
    assert!(announced());
    let status = peer.handle.trackers().await.remove(0);
    assert_eq!(status.error, None);
    assert!(status.seeders.is_some(), "{status:?}");
}
