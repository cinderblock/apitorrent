//! Peers find each other through a tracker, with no other peer source.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

type Swarms = Arc<Mutex<HashMap<Vec<u8>, HashSet<SocketAddr>>>>;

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

/// A minimal HTTP tracker: remembers each announcer as 127.0.0.1:<port> per info-hash and
/// answers with every peer it knows for that hash, in compact form.
async fn run_tracker(listener: TcpListener, swarms: Swarms, events: Arc<Mutex<Vec<String>>>) {
    run_tracker_logging(listener, swarms, events, Arc::default()).await;
}

/// [`run_tracker`], also recording each request's head (request line and headers).
async fn run_tracker_logging(
    listener: TcpListener,
    swarms: Swarms,
    events: Arc<Mutex<Vec<String>>>,
    heads: Arc<Mutex<Vec<String>>>,
) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let swarms = swarms.clone();
        let events = events.clone();
        let heads = heads.clone();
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
            heads.lock().unwrap().push(head.clone());
            let target = head.split_whitespace().nth(1).unwrap().to_owned();
            let query = target.split_once('?').map_or("", |(_, q)| q);
            let mut hash = Vec::new();
            let mut port = 0u16;
            for pair in query.split('&') {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                match k {
                    "info_hash" => hash = percent_decode(v),
                    "port" => port = v.parse().unwrap(),
                    "event" => events.lock().unwrap().push(v.to_owned()),
                    _ => {}
                }
            }
            let peers: Vec<u8> = {
                let mut map = swarms.lock().unwrap();
                let swarm = map.entry(hash).or_default();
                swarm.insert(SocketAddr::from(([127, 0, 0, 1], port)));
                swarm
                    .iter()
                    .flat_map(|a| {
                        let SocketAddr::V4(v4) = a else {
                            unreachable!()
                        };
                        let mut e = v4.ip().octets().to_vec();
                        e.extend_from_slice(&a.port().to_be_bytes());
                        e
                    })
                    .collect()
            };
            let mut body = format!("d8:intervali60e5:peers{}:", peers.len()).into_bytes();
            body.extend_from_slice(&peers);
            body.push(b'e');
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        });
    }
}

fn config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peers_meet_through_a_tracker() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    let swarms = Swarms::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_tracker(listener, swarms.clone(), events.clone()));

    let data: Vec<u8> = (0..500_000u32)
        .map(|i| u8::try_from(i % 253).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("file.bin", Version::Hybrid)
        .piece_length(32 * 1024)
        .tracker_tier(vec![url])
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());

    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::write(seed_dir.path().join("file.bin"), &data).unwrap();
    let seeder = Session::start(config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    seed.wait_finished().await;

    let leech_dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(config()).await.unwrap();
    let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    // The seeder announced as soon as its check finished, so the leecher's first announce
    // returns the seeder's address.
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download via tracker timed out: {:?}", leech.stats()));
    assert_eq!(
        std::fs::read(leech_dir.path().join("file.bin")).unwrap(),
        data
    );

    // The tracker saw `started` from both, and `completed` from the leecher.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seen = events.lock().unwrap().clone();
    assert!(
        seen.iter().filter(|e| *e == "started").count() >= 2,
        "{seen:?}"
    );
    assert!(seen.iter().any(|e| e == "completed"), "{seen:?}");
    let trackers = leech.trackers().await;
    assert_eq!(trackers.len(), 1);
    assert!(trackers[0].error.is_none(), "{trackers:?}");

    // Stopping sends `stopped`.
    leech.shutdown().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(events.lock().unwrap().iter().any(|e| e == "stopped"));
    seed.shutdown().await;
}

/// One announce as the tracker saw it.
#[derive(Debug)]
struct Seen {
    info_hash: Vec<u8>,
    peer_id: Vec<u8>,
    event: String,
    uploaded: u64,
    downloaded: u64,
}

fn parse_heads(heads: &[String]) -> Vec<Seen> {
    heads
        .iter()
        .map(|h| {
            let target = h.split_whitespace().nth(1).unwrap();
            let query = target.split_once('?').map_or("", |(_, q)| q);
            let param = |name: &str| {
                query
                    .split('&')
                    .find_map(|p| p.strip_prefix(name).and_then(|v| v.strip_prefix('=')))
                    .unwrap_or("")
                    .to_owned()
            };
            Seen {
                info_hash: percent_decode(&param("info_hash")),
                peer_id: percent_decode(&param("peer_id")),
                event: param("event"),
                uploaded: param("uploaded").parse().unwrap_or(0),
                downloaded: param("downloaded").parse().unwrap_or(0),
            }
        })
        .collect()
}

/// What a ratio tracker credits each peer id, summed over every hash it heard: per
/// (hash, peer id) session, what the client reports minus what it reported last. A tracker
/// that registers both hashes of a hybrid as torrents of one account credits this.
fn credited(seen: &[Seen], peer_id: &[u8]) -> (u64, u64) {
    let mut last: HashMap<&[u8], (u64, u64)> = HashMap::new();
    let (mut up, mut down) = (0, 0);
    for s in seen.iter().filter(|s| s.peer_id == peer_id) {
        if s.event == "started" {
            last.remove(s.info_hash.as_slice());
        }
        let (u, d) = last
            .get(s.info_hash.as_slice())
            .copied()
            .unwrap_or_default();
        up += s.uploaded.saturating_sub(u);
        down += s.downloaded.saturating_sub(d);
        if s.event == "stopped" {
            last.remove(s.info_hash.as_slice());
        } else {
            last.insert(&s.info_hash, (s.uploaded, s.downloaded));
        }
    }
    (up, down)
}

/// A hybrid joins both swarms on a tracker, and a tracker that registers both hashes and
/// credits them to one account counts each byte once: the sums over both hashes equal what
/// each side really sent and received. Only the v1 hash carries the numbers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hybrid_reports_each_byte_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    let heads = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_tracker_logging(
        listener,
        Swarms::default(),
        Arc::default(),
        heads.clone(),
    ));

    let data: Vec<u8> = (0..300_000u32)
        .map(|i| u8::try_from(i % 241).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("file.bin", Version::Hybrid)
        .piece_length(32 * 1024)
        .tracker_tier(vec![url])
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());

    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::write(seed_dir.path().join("file.bin"), &data).unwrap();
    let seeder = Session::start(config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;
    let hashes = seed.info_hashes();
    let v1 = hashes.get_v1().unwrap().0.to_vec();
    let v2 = hashes.get_v2().unwrap().truncated().0.to_vec();

    let leech_dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(config()).await.unwrap();
    let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            ..AddTorrent::new(torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download via tracker timed out: {:?}", leech.stats()));
    // Two seeds have nothing to send each other; wait for the last blocks under way and
    // for the published stats to catch up (they refresh every second).
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let (seed_stats, leech_stats) = (seed.stats(), leech.stats());
    assert!(
        leech_stats.downloaded >= data.len() as u64,
        "{leech_stats:?}"
    );
    assert!(seed_stats.uploaded >= data.len() as u64, "{seed_stats:?}");

    // Stopping reports the rest under each hash.
    leech.shutdown().await;
    seed.shutdown().await;
    let ids = [seeder.peer_id().0, leecher.peer_id().0];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let seen = loop {
        let seen = parse_heads(&heads.lock().unwrap());
        let stopped = |id: &[u8], hash: &[u8]| {
            seen.iter()
                .any(|s| s.peer_id == id && s.info_hash == hash && s.event == "stopped")
        };
        if ids.iter().all(|id| stopped(id, &v1) && stopped(id, &v2)) {
            break seen;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no `stopped` under both hashes: {seen:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    for s in seen.iter().filter(|s| s.info_hash == v2) {
        assert_eq!((s.uploaded, s.downloaded), (0, 0), "{s:?}");
    }
    let (_, down) = credited(&seen, &leecher.peer_id().0);
    assert_eq!(down, leech_stats.downloaded, "{seen:?}");
    let (up, _) = credited(&seen, &seeder.peer_id().0);
    assert_eq!(up, seed_stats.uploaded, "{seen:?}");
}

/// A private hybrid is announced under its v1 hash only: a ratio tracker hears one
/// session per client, however it maps the two hashes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_hybrid_announces_its_v1_hash_only() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    let heads = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(run_tracker_logging(
        listener,
        Swarms::default(),
        Arc::default(),
        heads.clone(),
    ));
    let data = vec![7u8; 100_000];
    let bytes = TorrentBuilder::new("file.bin", Version::Hybrid)
        .piece_length(32 * 1024)
        .private(true)
        .tracker_tier(vec![url])
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file.bin"), &data).unwrap();
    let session = Session::start(config()).await.unwrap();
    let seed = session
        .add_torrent(AddTorrent::new(torrent.clone(), dir.path().to_path_buf()))
        .unwrap();
    seed.wait_finished().await;
    let v1 = seed.info_hashes().get_v1().unwrap().0.to_vec();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while heads.lock().unwrap().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "no announce");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    seed.shutdown().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seen = parse_heads(&heads.lock().unwrap());
    assert!(seen.iter().any(|s| s.event == "stopped"), "{seen:?}");
    assert!(seen.iter().all(|s| s.info_hash == v1), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracker_gets_the_announces_of_many_seeds_a_few_at_a_time() {
    const SEEDS: usize = 120;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    // How many it is answering now, the most there were, and the torrents it heard of.
    let seen = Arc::new(Mutex::new((0usize, 0usize, HashSet::new())));
    let heard = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = heard.clone();
            tokio::spawn(async move {
                let mut head = vec![0u8; 4096];
                let n = stream.read(&mut head).await.unwrap();
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                {
                    let mut s = seen.lock().unwrap();
                    s.0 += 1;
                    s.1 = s.1.max(s.0);
                    s.2.insert(parse_heads(&[head])[0].info_hash.clone());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                seen.lock().unwrap().0 -= 1;
                let body = "d8:intervali1800e5:peers0:e";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let session = Session::start(config()).await.unwrap();
    let mut seeds = Vec::new();
    for i in 0..SEEDS {
        let (name, data) = (format!("{i}.bin"), i.to_string().into_bytes());
        std::fs::write(dir.path().join(&name), &data).unwrap();
        let bytes = TorrentBuilder::new(&name, Version::V1)
            .tracker_tier(vec![url.clone()])
            .file(FileSource::from_bytes(&[], data))
            .build()
            .unwrap();
        let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
        // They are there, as after a restart.
        let mut have = Bitfield::new(1);
        have.set(0);
        seeds.push(
            session
                .add_torrent(AddTorrent {
                    have: Some(have),
                    ..AddTorrent::new(torrent, dir.path().to_path_buf())
                })
                .unwrap(),
        );
    }
    let all = async {
        while seen.lock().unwrap().2.len() < SEEDS {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let timed = tokio::time::timeout(Duration::from_secs(60), all).await;
    let (_, most, heard) = &*seen.lock().unwrap();
    assert!(timed.is_ok(), "it heard of {} torrents", heard.len());
    assert!(*most <= 50, "{most} at once");
}
