//! WebSocket trackers against a small one on this machine that passes messages on as the
//! `bittorrent-tracker` package does.

use std::sync::Arc;
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::Net;
use apitorrent_tracker::ws::{Introduction, WebSocketTrackers};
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
        .announce(&url, request(200, AnnounceEvent::Started), vec![], a_tx)
        .await
        .unwrap();
    assert_eq!((got.seeders, got.leechers), (Some(1), Some(2)));
    let offers = vec![([0xfe; 20], "the offer".to_owned())];
    b.announce(&url, request(201, AnnounceEvent::Started), offers, b_tx)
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
    a.announce(&url, stopped, vec![], mpsc::channel(1).0)
        .await
        .unwrap();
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
        .announce(&tracker.url(), bad, vec![], tx.clone())
        .await;
    assert!(matches!(got, Err(TrackerError::Failure(r)) if r == "go away"));

    // Nobody there.
    let url = "ws://127.0.0.1:1/";
    let t = trackers();
    let got = t
        .announce(url, request(1, AnnounceEvent::Started), vec![], tx)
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
        vec![],
        tx,
    )
    .await
    .unwrap();
    drop(rx);
    wait_for(|| t.connections() == 0).await;
    wait_for(|| tracker.log().last().unwrap()["event"] == "stopped").await;
}

#[tokio::test(start_paused = true)]
async fn comes_back_after_the_connection_breaks() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let (tx, _rx) = mpsc::channel(4);
    let t = trackers();
    let mut plain = request(1, AnnounceEvent::None);
    plain.uploaded = 77;
    t.announce(&tracker.url(), plain, vec![], tx).await.unwrap();
    tracker.hang_up();
    // Time runs by itself while nothing else does.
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
#[tokio::test(start_paused = true)]
async fn an_unused_connection_closes() {
    let tracker = WebSocketTracker::start().await.unwrap();
    let t = trackers();
    t.open(&tracker.url(), PeerId([1; 20])).await.unwrap();
    assert_eq!(t.connections(), 1);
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
    t.announce(&url, started(), vec![], tx.clone())
        .await
        .unwrap();
    t.set_on(false);
    assert_eq!(t.connections(), 0);
    let got = t.announce(&url, started(), vec![], tx.clone()).await;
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
    t.announce(&tracker.url(), stopped, vec![], mpsc::channel(1).0)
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
