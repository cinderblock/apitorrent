//! A magnet link is one client to its trackers, from the metadata fetch's first announce
//! through the torrent's own: one peer id, one `key`, one `started`, the tracker's
//! `trackerid` carried on, and `stopped` only when it really goes away.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::identity::{ClientProfile, HostPattern, IdentityRule, IdentityRules};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Magnet, Torrent, TorrentBuilder, Version};

/// The `tracker id` our fake tracker hands out.
const TRACKER_ID: &str = "T-42";

/// One announce as the tracker saw it.
#[derive(Debug, Clone)]
struct Announce {
    info_hash: Vec<u8>,
    peer_id: Vec<u8>,
    key: String,
    event: String,
    tracker_id: String,
    left: u64,
    port: u16,
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// A minimal HTTP tracker that records every announce, answers with every other peer it
/// has seen (compact form), and hands out a `tracker id`.
#[derive(Clone, Default)]
struct Tracker {
    seen: Arc<Mutex<Vec<Announce>>>,
    peers: Arc<Mutex<HashSet<SocketAddr>>>,
}

impl Tracker {
    async fn start(&self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/announce", listener.local_addr().unwrap());
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = stream.read(&mut chunk).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let target = head.split_whitespace().nth(1).unwrap().to_owned();
                    let query = target.split_once('?').map_or("", |(_, q)| q);
                    let q: HashMap<&str, &str> =
                        query.split('&').filter_map(|p| p.split_once('=')).collect();
                    let text = |k: &str| q.get(k).copied().unwrap_or("").to_owned();
                    let a = Announce {
                        info_hash: percent_decode(&text("info_hash")),
                        peer_id: percent_decode(&text("peer_id")),
                        key: text("key"),
                        event: text("event"),
                        tracker_id: String::from_utf8(percent_decode(&text("trackerid"))).unwrap(),
                        left: text("left").parse().unwrap(),
                        port: text("port").parse().unwrap(),
                    };
                    let me_addr = SocketAddr::from(([127, 0, 0, 1], a.port));
                    let stopped = a.event == "stopped";
                    me.seen.lock().unwrap().push(a);
                    let peers: Vec<u8> = {
                        let mut set = me.peers.lock().unwrap();
                        if stopped {
                            set.remove(&me_addr);
                        } else {
                            set.insert(me_addr);
                        }
                        set.iter()
                            .filter(|p| **p != me_addr)
                            .flat_map(|p| {
                                let SocketAddr::V4(v4) = p else {
                                    unreachable!()
                                };
                                let mut e = v4.ip().octets().to_vec();
                                e.extend_from_slice(&p.port().to_be_bytes());
                                e
                            })
                            .collect()
                    };
                    let mut body = format!("d8:intervali60e5:peers{}:", peers.len()).into_bytes();
                    body.extend_from_slice(&peers);
                    body.extend_from_slice(
                        format!("10:tracker id{}:{TRACKER_ID}e", TRACKER_ID.len()).as_bytes(),
                    );
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        url
    }

    /// Announces from the session listening on `port`.
    fn from(&self, port: u16) -> Vec<Announce> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.port == port)
            .cloned()
            .collect()
    }
}

fn events(seen: &[Announce]) -> Vec<&str> {
    seen.iter().map(|a| a.event.as_str()).collect()
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn config() -> SessionConfig {
    SessionConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        ..SessionConfig::default()
    }
}

/// A leecher that presents as Deluge to trackers on 127.0.0.1, so its peer id and `key`
/// are its own, not the session's.
async fn deluge_leecher() -> Session {
    let session = Session::start(config()).await.unwrap();
    session.set_identity_rules(IdentityRules {
        default: None,
        rules: vec![IdentityRule {
            host: HostPattern::parse("127.0.0.1").unwrap(),
            profile: Some(Arc::new(
                ClientProfile::deluge("2.1.1", "2.0.10.0").unwrap(),
            )),
        }],
    });
    session
}

fn magnet(hash_hex: &str, tracker: &str) -> Magnet {
    let tr: String = tracker
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'.' {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    Magnet::parse(&format!("magnet:?xt=urn:btih:{hash_hex}&tr={tr}")).unwrap()
}

/// Every announce came from one client session: one peer id (Deluge's) and one `key`, the
/// first is the only `started` (with `left` unknown), and each after it carries the
/// tracker's id.
fn assert_one_session(seen: &[Announce]) {
    let first = &seen[0];
    assert_eq!(first.event, "started", "{seen:#?}");
    assert_eq!(first.left, 16 * 1024, "left before metadata: {first:?}");
    assert!(first.peer_id.starts_with(b"-DE211s-"), "{first:?}");
    for a in seen {
        assert_eq!(a.peer_id, first.peer_id, "one peer id: {seen:#?}");
        assert_eq!(a.key, first.key, "one key: {seen:#?}");
        assert_eq!(a.info_hash, first.info_hash, "{seen:#?}");
    }
    for a in &seen[1..] {
        assert_ne!(a.event, "started", "one `started`: {seen:#?}");
        assert_eq!(a.tracker_id, TRACKER_ID, "trackerid carried on: {a:?}");
    }
}

struct Swarm {
    tracker: Tracker,
    url: String,
    torrent: Arc<Torrent>,
    _seeder: (Session, TorrentHandle),
}

/// A seeder announcing to a recording tracker: the only way the leecher finds it.
async fn swarm() -> Swarm {
    let tracker = Tracker::default();
    let url = tracker.start().await;
    let data: Vec<u8> = (0..300_000u32)
        .map(|i| u8::try_from((i * 7 + i / 255) % 251).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("file.bin", Version::V1)
        .piece_length(32 * 1024)
        .tracker_tier(vec![url.clone()])
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    let dir = tempfile::tempdir().unwrap().keep();
    std::fs::write(dir.join("file.bin"), &data).unwrap();
    let seeder = Session::start(config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(torrent.clone(), dir))
        .unwrap();
    seed.wait_finished().await;
    let port = seeder.listen_addr().port();
    eventually("the seeder's announce", || !tracker.from(port).is_empty()).await;
    Swarm {
        tracker,
        url,
        torrent,
        _seeder: (seeder, seed),
    }
}

/// Fetch the swarm's metadata through its tracker, then start the torrent with the fetch's
/// tracker sessions.
async fn fetch_then_add(s: &Swarm, leecher: &Session, paused: bool) -> TorrentHandle {
    let hash = s.torrent.info.info_hashes().get_v1().unwrap().to_hex();
    let mut fetch = leecher.fetch_metadata(&magnet(&hash, &s.url));
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait())
        .await
        .unwrap_or_else(|_| panic!("metadata fetch timed out: {:?}", fetch.status()))
        .expect("fetch finished");
    let bytes =
        apitorrent_engine::metadata::torrent_file(&fetched.info, std::slice::from_ref(&s.url), &[]);
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
    let dir = tempfile::tempdir().unwrap().keep();
    leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: fetched.peers,
            paused,
            tracker_session: Some(fetched.trackers),
            ..AddTorrent::new(torrent, dir)
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_link_is_one_tracker_session_from_fetch_to_torrent() {
    let s = swarm().await;
    let leecher = deluge_leecher().await;
    let port = leecher.listen_addr().port();
    let leech = fetch_then_add(&s, &leecher, false).await;
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download timed out: {:?}", leech.stats()));
    eventually("`completed`", || {
        events(&s.tracker.from(port)).contains(&"completed")
    })
    .await;
    leech.shutdown().await;
    eventually("`stopped`", || {
        events(&s.tracker.from(port)).contains(&"stopped")
    })
    .await;

    let seen = s.tracker.from(port);
    assert_eq!(
        events(&seen),
        ["started", "completed", "stopped"],
        "{seen:#?}"
    );
    assert_one_session(&seen);
    assert_eq!(seen[2].left, 0, "the torrent's own `left`: {seen:#?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_link_started_paused_tells_its_trackers_stopped() {
    let s = swarm().await;
    let leecher = deluge_leecher().await;
    let port = leecher.listen_addr().port();
    let leech = fetch_then_add(&s, &leecher, true).await;
    eventually("`stopped`", || {
        events(&s.tracker.from(port)).contains(&"stopped")
    })
    .await;
    // Nothing more: a paused torrent stays quiet.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let seen = s.tracker.from(port);
    assert_eq!(events(&seen), ["started", "stopped"], "{seen:#?}");
    assert_one_session(&seen);
    leech.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_fetch_tells_its_trackers_stopped() {
    let tracker = Tracker::default();
    let url = tracker.start().await;
    let leecher = deluge_leecher().await;
    let port = leecher.listen_addr().port();
    // Nobody has this torrent: the fetch waits for peers that never come.
    let fetch = leecher.fetch_metadata(&magnet(&"ab".repeat(20), &url));
    eventually("`started`", || !tracker.from(port).is_empty()).await;
    // Fetches don't hammer the tracker while alone: the next announce waits for its
    // interval.
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(events(&tracker.from(port)), ["started"]);
    // The magnet link is removed before its metadata arrives.
    drop(fetch);
    eventually("`stopped`", || {
        events(&tracker.from(port)).contains(&"stopped")
    })
    .await;
    let seen = tracker.from(port);
    assert_eq!(events(&seen), ["started", "stopped"], "{seen:#?}");
    assert_one_session(&seen);
}
