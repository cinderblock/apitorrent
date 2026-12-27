//! WebSocket trackers against a small one on this machine that passes messages on as the
//! `bittorrent-tracker` package does.

use std::sync::Arc;
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::Net;
use apitorrent_tracker::ws::{Introduction, Seek, WebSocketTrackers};
use apitorrent_tracker::{AnnounceEvent, AnnounceRequest, TrackerError};
use apitorrent_wire::PeerId;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[path = "../src/testing.rs"]
mod testing;
use testing::WebSocketTracker;

const HASH: Sha1Hash = Sha1Hash([0xab; 20]);

fn trackers() -> WebSocketTrackers {
    WebSocketTrackers::new(Net::unbound(), "test/1", Duration::from_secs(5)).unwrap()
}

fn request(peer: u8, event: AnnounceEvent) -> AnnounceRequest {
    AnnounceRequest {
        info_hash: HASH,
        peer_id: PeerId([peer; 20]),
        port: 1,
        uploaded: 0,
        downloaded: 0,
        left: 10,
        event,
        num_want: None,
        key: 0,
        tracker_id: None,
    }
}

async fn wait_for(what: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("in time");
}

#[tokio::test]
async fn brings_two_peers_together() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let url = tracker.url();
    let (a, b) = (trackers(), trackers());
    let (a_tx, mut a_rx) = mpsc::channel(4);
    let (b_tx, mut b_rx) = mpsc::channel(4);
    let ends = a.open(&url, PeerId([200; 20])).await.unwrap();
    assert_eq!(ends.tracker, tracker.addr());
    let got = a
        .announce(&url, request(200, AnnounceEvent::Started), Seek::new(a_tx))
        .await
        .unwrap();
    assert_eq!((got.seeders, got.leechers), (Some(1), Some(2)));
    let seek = Seek {
        offers: vec![([0xfe; 20], "the offer".to_owned())],
        between: Some(b.open(&url, PeerId([201; 20])).await.unwrap()),
        ..Seek::new(b_tx)
    };
    b.announce(&url, request(201, AnnounceEvent::Started), seek)
        .await
        .unwrap();

    let Some(Introduction::Offer {
        peer,
        sdp,
        ends,
        reply,
    }) = a_rx.recv().await
    else {
        panic!("an offer")
    };
    assert_eq!((peer, sdp.as_str()), (PeerId([201; 20]), "the offer"));
    assert_eq!(ends.tracker, tracker.addr());
    reply.send("the answer".into());
    let Some(Introduction::Answer { peer, offer, sdp }) = b_rx.recv().await else {
        panic!("an answer")
    };
    assert_eq!((peer, offer), (PeerId([200; 20]), [0xfe; 20]));
    assert_eq!(sdp, "the answer");
    assert_eq!(tracker.connections(), 2);

    // Once stopped, the connection goes.
    let stopped = request(200, AnnounceEvent::Stopped);
    a.announce(&url, stopped, Seek::nobody()).await.unwrap();
    wait_for(|| a.connections() == 0).await;
    assert_eq!(b.connections(), 1);
    wait_for(|| tracker.log().last().unwrap()["event"] == "stopped").await;
}

#[tokio::test]
async fn failures_are_the_trackers_own_words() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (tx, _rx) = mpsc::channel(4);
    let mut bad = request(1, AnnounceEvent::Started);
    bad.left = 666;
    let got = trackers()
        .announce(&tracker.url(), bad, Seek::new(tx.clone()))
        .await;
    assert!(matches!(got, Err(TrackerError::Failure(r)) if r == "go away"));

    // Nobody there.
    let url = "ws://127.0.0.1:1/";
    let t = trackers();
    let got = t
        .announce(url, request(1, AnnounceEvent::Started), Seek::new(tx))
        .await;
    assert!(matches!(got, Err(TrackerError::Network(_))), "{got:?}");
    wait_for(|| t.connections() == 0).await;
}

#[tokio::test]
async fn says_goodbye_for_a_torrent_nobody_listens_for() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (tx, rx) = mpsc::channel(4);
    let t = trackers();
    t.announce(
        &tracker.url(),
        request(1, AnnounceEvent::Started),
        Seek::new(tx),
    )
    .await
    .unwrap();
    drop(rx);
    wait_for(|| t.connections() == 0).await;
    wait_for(|| tracker.log().last().unwrap()["event"] == "stopped").await;
}

#[tokio::test]
async fn comes_back_after_the_connection_breaks() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (tx, _rx) = mpsc::channel(4);
    let t = trackers();
    let mut plain = request(1, AnnounceEvent::None);
    plain.uploaded = 77;
    t.announce(&tracker.url(), plain, Seek::new(tx))
        .await
        .unwrap();
    // From here on, time runs by itself while nothing else does. Not before: it would run out
    // while the connection is being made, which takes real time.
    tokio::time::pause();
    tracker.hang_up();
    tokio::time::timeout(Duration::from_mins(5), async {
        while tracker.log().len() < 2 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .expect("announces again");
    let log = tracker.log();
    assert_eq!(
        (&log[1]["event"], &log[1]["uploaded"]),
        (&json!("started"), &json!(77))
    );
    assert_eq!(tracker.connections(), 2);
}

/// One that was opened for an announce that never came doesn't stay.
#[tokio::test]
async fn an_unused_connection_closes() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let t = trackers();
    t.open(&tracker.url(), PeerId([1; 20])).await.unwrap();
    assert_eq!(t.connections(), 1);
    // Only now: connecting takes real time.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(t.connections(), 0);
}

/// Off is off at once, for connections that are open and for new ones.
#[tokio::test]
async fn turned_off_nothing_is_connected() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (url, t) = (tracker.url(), trackers());
    let (tx, mut rx) = mpsc::channel(4);
    let started = || request(1, AnnounceEvent::Started);
    t.announce(&url, started(), Seek::new(tx.clone()))
        .await
        .unwrap();
    t.set_on(false);
    assert_eq!(t.connections(), 0);
    let got = t.announce(&url, started(), Seek::new(tx.clone())).await;
    assert!(matches!(got, Err(TrackerError::Network(_))), "{got:?}");
    assert!(t.open(&url, PeerId([1; 20])).await.is_err());
    drop(tx);
    assert!(rx.recv().await.is_none(), "the connection is gone");
    assert_eq!(tracker.connections(), 1);

    t.set_on(true);
    t.open(&url, PeerId([1; 20])).await.unwrap();
}

/// A goodbye goes over the connection there is, and doesn't make one.
#[tokio::test]
async fn a_goodbye_alone_connects_to_nobody() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let t = trackers();
    let stopped = request(1, AnnounceEvent::Stopped);
    t.announce(&tracker.url(), stopped, Seek::nobody())
        .await
        .unwrap();
    assert_eq!(t.connections(), 0);
    assert_eq!(tracker.connections(), 0);
}

/// As for HTTPS trackers, nothing makes a bad certificate good.
#[tokio::test]
async fn wss_rejects_a_self_signed_certificate() {
    use tokio_rustls::rustls;
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        acceptor.accept(stream).await.is_ok()
    });
    let url = format!("wss://localhost:{port}/");
    let got = trackers().open(&url, PeerId([1; 20])).await;
    let Err(TrackerError::Network(e)) = got else {
        panic!("{got:?}")
    };
    assert!(e.to_string().contains("certificate"), "{e}");
    assert!(!accepted.await.unwrap());
}

/// What the tracker heard of a torrent, by the first byte of its hash.
fn heard_of(tracker: &WebSocketTracker, hash: u8) -> Vec<serde_json::Value> {
    let theirs = |m: &serde_json::Value| {
        m["info_hash"]
            .as_str()
            .unwrap()
            .starts_with(char::from(hash))
    };
    tracker.log().into_iter().filter(theirs).collect()
}

fn of(hash: u8, event: AnnounceEvent) -> AnnounceRequest {
    AnnounceRequest {
        info_hash: Sha1Hash([hash; 20]),
        ..request(1, event)
    }
}

/// Stopping a torrent overtakes an announce that is on its way.
#[tokio::test]
async fn a_torrent_that_was_stopped_is_not_announced() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (url, t) = (tracker.url(), trackers());
    let (tx, _rx) = mpsc::channel(4);
    let stopped = || {
        let seek = Seek::new(tx.clone());
        seek.wanted.end();
        seek
    };
    let started = AnnounceEvent::Started;
    // It isn't even connected to for that.
    assert!(t.announce(&url, of(1, started), stopped()).await.is_err());
    assert_eq!((t.connections(), tracker.connections()), (0, 0));

    // Nor when it is connected already.
    let seek = Seek::new(tx.clone());
    t.announce(&url, of(2, started), seek).await.unwrap();
    assert!(t.announce(&url, of(1, started), stopped()).await.is_err());
    // Nobody listens for this one.
    let deaf = Seek::nobody();
    assert!(t.announce(&url, of(1, started), deaf).await.is_err());
    t.announce(&url, of(3, started), Seek::new(tx.clone()))
        .await
        .unwrap();
    assert!(heard_of(&tracker, 1).is_empty());
}

/// Nobody has to say goodbye for a torrent that isn't wanted any more, and it brings no more
/// peers.
#[tokio::test]
async fn an_unwanted_torrent_leaves_by_itself() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (url, t) = (tracker.url(), trackers());
    let (tx, mut rx) = mpsc::channel(4);
    let seek = Seek::new(tx);
    let wanted = seek.wanted.clone();
    t.announce(&url, of(1, AnnounceEvent::Started), seek)
        .await
        .unwrap();
    wanted.end();
    let other = trackers();
    let (other_tx, _other_rx) = mpsc::channel(4);
    let offer = Seek {
        offers: vec![([9; 20], "an offer".to_owned())],
        ..Seek::new(other_tx)
    };
    let their_request = AnnounceRequest {
        info_hash: Sha1Hash([1; 20]),
        ..request(2, AnnounceEvent::Started)
    };
    other.announce(&url, their_request, offer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        assert!(rx.recv().await.is_none(), "an introduction");
    })
    .await
    .expect("it is let go of");
    wait_for(|| t.connections() == 0).await;
    wait_for(|| tracker.log().last().unwrap()["event"] == "stopped").await;
}

/// Offers name addresses that only the tracker they were written for may learn.
#[tokio::test]
async fn offers_stay_here_when_the_tracker_is_another() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (url, t) = (tracker.url(), trackers());
    let ends = t.open(&url, PeerId([1; 20])).await.unwrap();
    let (tx, _rx) = mpsc::channel(4);
    let mut elsewhere = ends;
    elsewhere.tracker.set_ip([127, 0, 0, 9].into());
    let mut before = ends;
    before.ours.set_ip([127, 0, 0, 9].into());
    let mut another_port = ends;
    another_port.ours.set_port(1);
    for (hash, between) in [(1, elsewhere), (2, before), (3, another_port)] {
        let seek = Seek {
            offers: vec![([hash; 20], "an offer".to_owned())],
            between: Some(between),
            ..Seek::new(tx.clone())
        };
        t.announce(&url, of(hash, AnnounceEvent::Started), seek)
            .await
            .unwrap();
        let sent = heard_of(&tracker, hash);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].get("offers").is_some(), hash == 3, "{hash}");
    }
}

/// While the tracker is away, stopping needs no tracker, and nothing is announced for a torrent
/// that was stopped once it is back.
#[tokio::test]
async fn nothing_comes_back_for_a_torrent_stopped_meanwhile() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (url, t) = (tracker.url(), trackers());
    let (tx, _rx) = mpsc::channel(4);
    let seek = Seek::new(tx.clone());
    let wanted = seek.wanted.clone();
    t.announce(&url, of(1, AnnounceEvent::Started), seek)
        .await
        .unwrap();
    t.announce(&url, of(2, AnnounceEvent::Started), Seek::new(tx))
        .await
        .unwrap();
    // Only now: connecting takes real time.
    tokio::time::pause();
    tracker.hang_up();
    wanted.end();
    // Time runs by itself while nothing else does.
    tokio::time::timeout(Duration::from_mins(5), async {
        while heard_of(&tracker, 2).len() < 2 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .expect("announces the other again");
    let first = heard_of(&tracker, 1);
    assert!(
        first[1..].iter().all(|m| m["event"] == "stopped"),
        "{first:?}"
    );
}
