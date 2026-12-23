//! The free-space floor: downloads wait while their disk is too full, and go on when there
//! is room. Seeding goes on.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::files::Reservation;
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState, TorrentSummary};
use base64::Engine as _;

const A: &str = "Show/a.mkv";
const C: &str = "Show/extras/c.jpg";
const NFO: &str = "Show/info.nfo";
/// More than any disk has.
const TOO_MUCH: u64 = 1 << 60;

fn config(root: &Path) -> CoreConfig {
    CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    }
}

fn k(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id)
}

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 7 + usize::from(seed)) % 251).unwrap())
        .collect()
}

type Files = Vec<(&'static str, Vec<u8>)>;

fn show(big: usize) -> Files {
    vec![(A, data(big, 1)), (C, data(70_000, 3)), (NFO, data(500, 2))]
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A tracker that hands out one peer (an IPv4 address) to everyone.
async fn tracker_with_peer(peer: std::net::SocketAddr) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let std::net::SocketAddr::V4(v4) = peer else {
        panic!("IPv4 only")
    };
    let mut body = b"d8:intervali60e5:peers6:".to_vec();
    body.extend_from_slice(&v4.ip().octets());
    body.extend_from_slice(&v4.port().to_be_bytes());
    body.push(b'e');
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let _ = sock.read(&mut [0u8; 4096]).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}/announce")
}

/// Someone who has the whole torrent.
struct Seed {
    _session: Session,
    _dir: tempfile::TempDir,
    torrent: Vec<u8>,
}

impl Seed {
    async fn new(files: &Files, upload_rate: u64) -> Self {
        let session = Session::start(SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            upload_rate,
            ..SessionConfig::default()
        })
        .await
        .unwrap();
        let tracker = tracker_with_peer(session.listen_addr()).await;
        let mut b = TorrentBuilder::new("Show", Version::V1)
            .piece_length(16 * 1024)
            .tracker_tier(vec![tracker]);
        let dir = tempfile::tempdir().unwrap();
        for (path, bytes) in files {
            write(&dir.path().join(path), bytes);
            let parts: Vec<&str> = path.split('/').skip(1).collect();
            b = b.file(FileSource::from_bytes(&parts, bytes.clone()));
        }
        let torrent = b.build().unwrap();
        let handle = session
            .add_torrent(AddTorrent::new(
                Arc::new(Torrent::from_bytes(&torrent).unwrap()),
                dir.path().to_path_buf(),
            ))
            .unwrap();
        handle.wait_finished().await;
        Self {
            _session: session,
            _dir: dir,
            torrent,
        }
    }

    fn request(&self, paused: bool) -> AddTorrentRequest {
        let mut r = AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&self.torrent),
        });
        r.paused = paused;
        r
    }
}

async fn floor(core: &Core, bytes: u64) {
    let mut s = core.settings();
    s.min_free_space = bytes;
    core.set_settings(s).await.unwrap();
}

async fn wait(
    core: &Core,
    id: &str,
    what: &str,
    ok: impl Fn(&TorrentSummary) -> bool,
) -> TorrentSummary {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(&k(id)).unwrap();
        if ok(&s) {
            return s;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {s:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn waits(s: &TorrentSummary) -> bool {
    s.state == TorrentState::Downloading && s.low_space_on.is_some()
}

fn finished(s: &TorrentSummary) -> bool {
    s.state == TorrentState::Seeding && s.completed_at.is_some()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_wait_for_room_and_seeding_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let files = show(20_000_000);
    let seed = Seed::new(&files, 2_000_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();

    // One that is complete already.
    let mine = TorrentBuilder::new("mine", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["mine.bin"], data(200_000, 9)))
        .build()
        .unwrap();
    write(
        &cfg.download_dir.join("mine").join("mine.bin"),
        &data(200_000, 9),
    );
    let have = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(&mine),
            }),
        )
        .await
        .unwrap();
    wait(&core, &have, "it to be seeded", finished).await;

    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();
    wait(&core, &id, "some of it", |s| s.downloaded > 50_000).await;
    floor(&core, TOO_MUCH).await;
    let s = wait(&core, &id, "it to wait", waits).await;
    assert_eq!(
        s.low_space_on.as_deref(),
        Some(&*cfg.download_dir.to_string_lossy())
    );
    assert_eq!(s.error, None);

    // What was asked for before may still arrive. Then nothing does, by force or not.
    core.force_start(&k(&id), true).await.unwrap();
    let mut before = wait(&core, &id, "the force", |s| waits(s) && s.forced).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let now = wait(&core, &id, "it to wait", waits).await;
        if now.downloaded == before.downloaded {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never stops: {now:?}"
        );
        before = now;
    }
    assert!(before.progress < 1.0, "{before:?}");
    assert!(before.peers > 0, "still connected");

    // Someone gets the complete one meanwhile.
    let s = core.store().get(&k(&have)).unwrap();
    assert_eq!((s.state, s.low_space_on), (TorrentState::Seeding, None));
    let other = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let got = other
        .add_torrent(AddTorrent {
            peers: vec![std::net::SocketAddr::from(([127, 0, 0, 1], core.peer_port())).into()],
            ..AddTorrent::new(
                Arc::new(Torrent::from_bytes(&mine).unwrap()),
                dir.path().to_path_buf(),
            )
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), got.wait_finished())
        .await
        .expect("seeding stopped");

    // It still waits after a restart.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    wait(&core, &id, "it to wait after a restart", waits).await;

    // With a floor there is room above, it goes on.
    floor(&core, 1).await;
    let s = wait(&core, &id, "the end", finished).await;
    assert_eq!(s.low_space_on, None);
    for (path, bytes) in &files {
        assert!(std::fs::read(cfg.download_dir.join(path)).unwrap() == *bytes);
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_added_while_the_disk_is_full_waits_until_the_floor_is_off() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let files = show(600_000);
    let seed = Seed::new(&files, 100_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    // The disk that counts is the one it downloads to for now.
    let folder = root.path().join("unfinished");
    let mut s = core.settings();
    s.unfinished.folder = folder.to_string_lossy().into_owned();
    s.min_free_space = TOO_MUCH;
    core.set_settings(s).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();
    let s = wait(&core, &id, "it to wait", waits).await;
    assert_eq!(s.low_space_on.as_deref(), Some(&*folder.to_string_lossy()));
    // Paused, it doesn't wait for anything.
    core.pause(&k(&id)).await.unwrap();
    wait(&core, &id, "the pause", |s| {
        s.state == TorrentState::Paused && s.low_space_on.is_none()
    })
    .await;
    core.resume(&k(&id)).await.unwrap();
    wait(&core, &id, "it to wait again", waits).await;
    floor(&core, 0).await;
    wait(&core, &id, "the end", finished).await;
    core.shutdown().await.unwrap();
}

/// One that reserves its space waits until all of it fits above the floor. Once it has it, the
/// floor doesn't stop it any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_reserves_waits_for_all_of_its_room() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let files = show(2_000_000);
    let seed = Seed::new(&files, 400_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut s = core.settings();
    s.reserve_space = true;
    s.min_free_space = TOO_MUCH;
    core.set_settings(s).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();
    let s = wait(&core, &id, "it to wait", waits).await;
    assert_eq!(
        s.low_space_on.as_deref(),
        Some(&*cfg.download_dir.to_string_lossy())
    );
    assert_eq!((s.reservation, s.error), (None, None));
    assert!(!cfg.download_dir.join("Show").exists());

    // It still waits after a restart.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    wait(&core, &id, "it to wait after a restart", waits).await;

    floor(&core, 1).await;
    wait(&core, &id, "its space", |s| {
        s.reservation == Some(Reservation::Reserved) && s.low_space_on.is_none()
    })
    .await;
    floor(&core, TOO_MUCH).await;
    let s = wait(&core, &id, "the end", |s| {
        assert_eq!(s.low_space_on, None);
        finished(s)
    })
    .await;
    assert_eq!(s.reservation, None);
    for (path, bytes) in &files {
        assert!(std::fs::read(cfg.download_dir.join(path)).unwrap() == *bytes);
    }
    core.shutdown().await.unwrap();
}

/// The setting is for new torrents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_was_there_before_reserves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let seed = Seed::new(&show(600_000), 200_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(true)).await.unwrap();
    let mut s = core.settings();
    s.reserve_space = true;
    core.set_settings(s).await.unwrap();
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg).await.unwrap();
    core.resume(&k(&id)).await.unwrap();
    wait(&core, &id, "the end", |s| {
        assert_eq!(s.reservation, None);
        finished(s)
    })
    .await;
    core.shutdown().await.unwrap();
}
