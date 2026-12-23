//! WebSocket trackers against a small one on this machine that passes messages on as the
//! `bittorrent-tracker` package does.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::Net;
use apitorrent_tracker::ws::{Introduction, WebSocketTrackers};
use apitorrent_tracker::{AnnounceEvent, AnnounceRequest, TrackerError};
use apitorrent_wire::PeerId;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const HASH: Sha1Hash = Sha1Hash([0xab; 20]);

#[derive(Default)]
struct State {
    /// Every message, in order.
    log: Vec<Value>,
    /// Peers by id.
    peers: HashMap<String, mpsc::UnboundedSender<Message>>,
    connections: usize,
}

#[derive(Clone)]
struct Tracker {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl Tracker {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let this = Self {
            addr: listener.local_addr().unwrap(),
            state: Arc::default(),
        };
        let tracker = this.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tracker.state.lock().unwrap().connections += 1;
                tokio::spawn(tracker.clone().serve(stream));
            }
        });
        this
    }

    async fn serve(self, stream: tokio::net::TcpStream) {
        let (mut write, mut read) = tokio_tungstenite::accept_async(stream)
            .await
            .unwrap()
            .split();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let writer = tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                let last = matches!(m, Message::Close(_));
                if write.send(m).await.is_err() || last {
                    return;
                }
            }
        });
        while let Some(Ok(Message::Text(text))) = read.next().await {
            let m: Value = serde_json::from_str(&text).unwrap();
            self.on_message(&m, &tx);
        }
        writer.abort();
    }

    fn on_message(&self, m: &Value, from: &mpsc::UnboundedSender<Message>) {
        let mut state = self.state.lock().unwrap();
        state.log.push(m.clone());
        let send = |to: &mpsc::UnboundedSender<Message>, m: Value| {
            let _ = to.send(Message::Text(m.to_string().into()));
        };
        let me = m["peer_id"].as_str().unwrap().to_owned();
        state.peers.insert(me.clone(), from.clone());
        if let Some(answer) = m.get("answer") {
            let to = &state.peers[m["to_peer_id"].as_str().unwrap()];
            let hash = &m["info_hash"];
            send(
                to,
                json!({"action": "announce", "answer": answer, "offer_id": m["offer_id"], "peer_id": me, "info_hash": hash}),
            );
            return;
        }
        if m["left"] == 666 {
            send(from, json!({"failure reason": "go away"}));
            return;
        }
        send(
            from,
            json!({"action": "announce", "info_hash": m["info_hash"], "complete": 1, "incomplete": 2, "interval": 120}),
        );
        let others = state.peers.iter().filter(|(id, _)| **id != me);
        for (offer, (_, to)) in m["offers"].as_array().into_iter().flatten().zip(others) {
            send(
                to,
                json!({"action": "announce", "offer": offer["offer"], "offer_id": offer["offer_id"], "peer_id": me, "info_hash": m["info_hash"]}),
            );
        }
    }

    fn url(&self) -> String {
        format!("ws://{}/announce", self.addr)
    }

    fn log(&self) -> Vec<Value> {
        self.state.lock().unwrap().log.clone()
    }

    /// Hang up on everyone.
    fn hang_up(&self) {
        for (_, peer) in self.state.lock().unwrap().peers.drain() {
            let _ = peer.send(Message::Close(None));
        }
    }
}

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
    let tracker = Tracker::start().await;
    let url = tracker.url();
    let (a, b) = (trackers(), trackers());
    let (a_tx, mut a_rx) = mpsc::channel(4);
    let (b_tx, mut b_rx) = mpsc::channel(4);
    let ends = a.open(&url, PeerId([200; 20])).await.unwrap();
    assert_eq!(ends.tracker, tracker.addr);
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
    assert_eq!(ends.tracker, tracker.addr);
    reply.send("the answer".into());
    let Some(Introduction::Answer { peer, offer, sdp }) = b_rx.recv().await else {
        panic!("an answer")
    };
    assert_eq!((peer, offer), (PeerId([200; 20]), [0xfe; 20]));
    assert_eq!(sdp, "the answer");
    assert_eq!(tracker.state.lock().unwrap().connections, 2);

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
    let tracker = Tracker::start().await;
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
    let tracker = Tracker::start().await;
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
    let tracker = Tracker::start().await;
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
    assert_eq!(tracker.state.lock().unwrap().connections, 2);
}

/// One that was opened for an announce that never came doesn't stay.
#[tokio::test(start_paused = true)]
async fn an_unused_connection_closes() {
    let tracker = Tracker::start().await;
    let t = trackers();
    t.open(&tracker.url(), PeerId([1; 20])).await.unwrap();
    assert_eq!(t.connections(), 1);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(t.connections(), 0);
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
