//! Unfinished files in a folder of their own, with an ending, or both: they get to their
//! final place once the torrent is complete, whatever stops the server on the way.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::moves::{Mark, copying_path};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::files::Reservation;
use apitorrent_types::files::{MoveCompleted, UnfinishedFiles};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{
    AddSource, AddTorrentRequest, FilePriority, TorrentDetail, TorrentState, TorrentSummary,
};
use base64::Engine as _;
use serde_json::json;

const A: &str = "Show/a.mkv";
const C: &str = "Show/extras/c.jpg";
const NFO: &str = "Show/info.nfo";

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
    session: Session,
    _dir: tempfile::TempDir,
    torrent: Vec<u8>,
    handle: TorrentHandle,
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
            session,
            _dir: dir,
            torrent,
            handle,
        }
    }

    /// Send the rest as fast as it goes. A test that looks at a torrent on the way starts
    /// with a slow one, so that a busy machine isn't done before it looks.
    fn hurry(&self) {
        self.session.set_rate_limits(0, 0);
    }

    fn request(&self, paused: bool) -> AddTorrentRequest {
        let mut r = AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&self.torrent),
        });
        r.paused = paused;
        r
    }
}

async fn set(core: &Core, folder: &Path, ending: bool) {
    let mut s = core.settings();
    s.unfinished = UnfinishedFiles {
        folder: folder.to_string_lossy().into_owned(),
        ending,
    };
    core.set_settings(s).await.unwrap();
}

async fn wait(
    core: &Core,
    id: &str,
    what: &str,
    ok: impl Fn(&TorrentSummary, &TorrentDetail) -> bool,
) -> TorrentDetail {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(&k(id)).unwrap();
        let d = core.detail(&k(id)).await.unwrap();
        if ok(&s, &d) {
            return d;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {s:?} {:?}; there are {:?}",
            d.files,
            tree(Path::new(&s.save_path))
                .iter()
                .map(|p| (p, p.metadata().map(|m| m.len()).ok()))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn assert_there(dir: &Path, files: &Files) {
    for (path, bytes) in files {
        match std::fs::read(dir.join(path)) {
            Ok(read) => assert!(read == *bytes, "{path}: other bytes"),
            Err(e) => panic!("{path}: {e}; there are {:?}", tree(dir)),
        }
    }
}

/// Every file and folder below `dir`.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        all.push(entry.path());
        all.extend(tree(&entry.path()));
    }
    all
}

/// Every file below `dir`, without the one that marks a download folder.
fn data_files(dir: &Path) -> Vec<PathBuf> {
    tree(dir)
        .into_iter()
        .filter(|p| p.is_file() && !p.ends_with(".apitorrent-root"))
        .collect()
}

fn finished(s: &TorrentSummary) -> bool {
    s.state == TorrentState::Seeding && s.completed_at.is_some()
}

/// No file is at its final place before all of them are complete. (The details take the places
/// before the progress, so this holds at any moment.)
fn none_early(d: &TorrentDetail) {
    if d.files.iter().any(|f| f.unfinished_path.is_none()) {
        assert!(d.files.iter().all(|f| f.progress >= 1.0), "{:?}", d.files);
    }
}

fn db(cfg: &CoreConfig) -> rusqlite::Connection {
    rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db")).unwrap()
}

fn under_way(cfg: &CoreConfig) -> i64 {
    db(cfg)
        .query_row("SELECT COUNT(*) FROM file_moves", [], |r| r.get(0))
        .unwrap()
}

/// Wait until every move is done with: its record is closed last, a moment after the files
/// are at their new place.
async fn moves_done(cfg: &CoreConfig) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while under_way(cfg) > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a move is still written down as under way"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_are_in_the_folder_until_all_are_complete() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let folder = root.path().join("unfinished");
    let files = show(600_000);
    let seed = Seed::new(&files, 100_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, &folder, true).await;
    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();

    let d = wait(&core, &id, "some of it", |s, d| {
        none_early(d);
        s.downloaded > 50_000
    })
    .await;
    assert_eq!(d.summary.completed_at, None);
    for (f, (path, _)) in d.files.iter().zip(&files) {
        assert_eq!(f.path, *path, "shown without the ending");
        let at = Path::new(f.unfinished_path.as_deref().unwrap());
        assert!(at.starts_with(&folder), "{}", at.display());
    }
    assert_eq!(data_files(&cfg.download_dir), Vec::<PathBuf>::new());
    assert!(
        tree(&folder)
            .iter()
            .any(|p| p.is_file() && p.extension().is_some_and(|e| e == "part"))
    );

    // Renamed on the way, it arrives under the new name.
    core.rename_path(&k(&id), A, "Show/b.mkv").await.unwrap();
    seed.hurry();
    let d = wait(&core, &id, "the end", |s, d| {
        none_early(d);
        finished(s)
    })
    .await;
    let mut renamed = files.clone();
    renamed[0].0 = "Show/b.mkv";
    // Finished is when they are there, not before.
    assert_there(&cfg.download_dir, &renamed);
    assert!(d.files.iter().all(|f| f.unfinished_path.is_none()));
    assert_eq!(d.files[0].path, "Show/b.mkv");
    moves_done(&cfg).await;
    assert_eq!(tree(&folder), Vec::<PathBuf>::new());

    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    let d = wait(&core, &id, "seeding again", |s, _| finished(s)).await;
    assert_eq!(d.summary.pieces_have, d.summary.pieces_total);
    assert_there(&cfg.download_dir, &renamed);
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
}

/// With their space reserved, files have their whole size in the folder, also under a new name
/// and after a restart. The torrent keeps to that when the setting is off again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserved_files_go_the_same_way() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let folder = root.path().join("unfinished");
    let files = show(600_000);
    let seed = Seed::new(&files, 100_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, &folder, true).await;
    let mut s = core.settings();
    s.reserve_space = true;
    core.set_settings(s.clone()).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();

    let whole = |d: &TorrentDetail| {
        assert_eq!(d.summary.state, TorrentState::Downloading);
        for (f, (_, bytes)) in d.files.iter().zip(&files) {
            let at = Path::new(f.unfinished_path.as_deref().unwrap());
            assert!(at.starts_with(&folder), "{}", at.display());
            assert_eq!(std::fs::metadata(at).unwrap().len(), bytes.len() as u64);
        }
    };
    let reserved = |s: &TorrentSummary| s.reservation == Some(Reservation::Reserved);
    let d = wait(&core, &id, "some of it", |s, _| {
        s.downloaded > 50_000 && reserved(s)
    })
    .await;
    whole(&d);

    s.reserve_space = false;
    core.set_settings(s).await.unwrap();
    core.rename_path(&k(&id), A, "Show/b.mkv").await.unwrap();
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    let d = wait(&core, &id, "its space again", |s, _| reserved(s)).await;
    whole(&d);

    seed.hurry();
    let d = wait(&core, &id, "the end", |s, _| finished(s)).await;
    assert_eq!(d.summary.reservation, None);
    let mut renamed = files.clone();
    renamed[0].0 = "Show/b.mkv";
    assert_there(&cfg.download_dir, &renamed);
    moves_done(&cfg).await;
    assert_eq!(tree(&folder), Vec::<PathBuf>::new());
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ending_alone() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let files = show(600_000);
    let seed = Seed::new(&files, 100_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, Path::new(""), true).await;
    let id = core.add(DEFAULT_SPACE, seed.request(false)).await.unwrap();
    wait(&core, &id, "some of it", |s, _| s.downloaded > 50_000).await;
    assert!(!cfg.download_dir.join(A).exists());
    seed.hurry();
    wait(&core, &id, "the end", |s, _| finished(s)).await;
    assert_there(&cfg.download_dir, &files);
    let there = data_files(&cfg.download_dir);
    assert_eq!(there.len(), 3, "{there:?}");
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
}

/// Torrents from before the setting, and files that are there when a torrent is added, stay
/// where they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_there_already_stays() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let folder = root.path().join("unfinished");
    let files = show(100_000);
    let seed = Seed::new(&files, 0).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(true)).await.unwrap();
    set(&core, &folder, true).await;
    core.resume(&k(&id)).await.unwrap();
    let d = wait(&core, &id, "the end", |s, _| finished(s)).await;
    assert!(d.files.iter().all(|f| f.unfinished_path.is_none()));
    assert_there(&cfg.download_dir, &files);
    assert!(!folder.exists());

    // Added again, with one file gone: only that one is unfinished.
    core.remove(&k(&id), false).await.unwrap();
    std::fs::remove_file(cfg.download_dir.join(C)).unwrap();
    core.add(DEFAULT_SPACE, seed.request(true)).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    let away: Vec<bool> = d
        .files
        .iter()
        .map(|f| f.unfinished_path.is_some())
        .collect();
    assert_eq!(away, [false, true, false]);
    core.resume(&k(&id)).await.unwrap();
    wait(&core, &id, "the end", |s, _| finished(s)).await;
    assert_there(&cfg.download_dir, &files);
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
}

/// A file with a place of its own to go to goes straight there, and what isn't wanted any
/// more holds up nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn straight_to_where_completed_files_go() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (folder, public) = (root.path().join("unfinished"), root.path().join("public"));
    let files = show(3_000_000);
    let seed = Seed::new(&files, 300_000).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, &folder, true).await;
    let mut s = core.settings();
    s.move_completed = MoveCompleted {
        enabled: true,
        to: public.to_string_lossy().into_owned(),
        ..MoveCompleted::default()
    };
    core.set_settings(s).await.unwrap();
    let id = core.add(DEFAULT_SPACE, seed.request(true)).await.unwrap();
    core.set_file_priorities(
        &k(&id),
        &[
            FilePriority {
                index: 1,
                priority: 7,
            },
            FilePriority {
                index: 2,
                priority: 7,
            },
        ],
    )
    .await
    .unwrap();
    core.resume(&k(&id)).await.unwrap();
    wait(&core, &id, "the small ones", |_, d| {
        d.files[1].moved_to.is_some() && d.files[2].moved_to.is_some()
    })
    .await;
    assert_there(&public, &files[1..].to_vec());
    assert_eq!(core.store().get(&k(&id)).unwrap().completed_at, None);
    core.set_file_priorities(
        &k(&id),
        &[FilePriority {
            index: 0,
            priority: 0,
        }],
    )
    .await
    .unwrap();
    wait(&core, &id, "the end", |s, _| s.completed_at.is_some()).await;
    core.remove(&k(&id), true).await.unwrap();
    // The last to leave may still be about to remove what it left empty.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !tree(&folder).is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{:?}",
            tree(&folder)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(tree(&public).iter().all(|p| !p.is_file()));
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
}

/// A folder on another volume than the temporary one, where the system has one.
fn another_volume() -> Option<tempfile::TempDir> {
    let here = tempfile::tempdir().ok()?;
    let there = tempfile::tempdir_in("/dev/shm").ok()?;
    let volume = |p: &Path| apitorrent_engine::fileid::identity(p).unwrap().volume;
    (volume(here.path()) != volume(there.path())).then_some(there)
}

/// A complete torrent whose files couldn't leave the folder, since others are in the way.
/// They stay where they are, and so do the others.
async fn held_up(cfg: &CoreConfig, folder: &Path, files: &Files) -> (String, Vec<PathBuf>) {
    let seed = Seed::new(files, 0).await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, folder, true).await;
    let id = core.add(DEFAULT_SPACE, seed.request(true)).await.unwrap();
    for (path, _) in files {
        write(&cfg.download_dir.join(path), b"theirs");
    }
    core.resume(&k(&id)).await.unwrap();
    let d = wait(&core, &id, "the errors", |_, d| {
        d.files.iter().all(|f| f.move_error.is_some())
    })
    .await;
    for (path, _) in files {
        let at = cfg.download_dir.join(path);
        assert_eq!(std::fs::read(&at).unwrap(), b"theirs", "{path}");
        std::fs::remove_file(&at).unwrap();
    }
    let at: Vec<PathBuf> = d
        .files
        .iter()
        .map(|f| PathBuf::from(f.unfinished_path.as_deref().unwrap()))
        .collect();
    for (at, (path, bytes)) in at.iter().zip(files) {
        assert!(std::fs::read(at).unwrap() == *bytes, "{path}");
    }
    core.shutdown().await.unwrap();
    seed.handle.shutdown().await;
    (id, at)
}

/// A server that died at each point of the way out: after the next start it seeds without
/// fetching anything again, and the files are at their final place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_cut_short_is_finished_after_the_next_start() {
    type Crash = fn(&[PathBuf], &Path, &Files);
    let cases: [(&str, Crash); 6] = [
        ("before anything moved", |_, _, _| {}),
        ("after one file", |from, home, files| {
            let to = home.join(files[0].0);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::rename(&from[0], to).unwrap();
        }),
        ("while copying a file", |_, home, files| {
            write(&copying_path(&home.join(files[0].0)), &files[0].1[..1000]);
        }),
        (
            "after copying one, before deleting it",
            |from, home, files| {
                let to = home.join(files[0].0);
                write(&to, &files[0].1);
                let time = std::fs::metadata(&from[0]).unwrap().modified().unwrap();
                let copy = std::fs::File::options().write(true).open(to).unwrap();
                copy.set_modified(time).unwrap();
            },
        ),
        ("after the last file", |from, home, files| {
            for (from, (path, _)) in from.iter().zip(files) {
                let to = home.join(path);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::rename(from, to).unwrap();
            }
        }),
        ("while removing the empty folders", |from, home, files| {
            for (from, (path, _)) in from.iter().zip(files) {
                let to = home.join(path);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::rename(from, to).unwrap();
            }
            // The inner ones are gone, and the torrent's own isn't yet.
            std::fs::remove_dir(from[1].parent().unwrap()).unwrap();
            std::fs::remove_dir(from[0].parent().unwrap()).unwrap();
        }),
    ];
    for (when, crash) in cases {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let folder = root.path().join("unfinished");
        let files = show(100_000);
        let (id, from) = held_up(&cfg, &folder, &files).await;
        let moves: Vec<_> = from
            .iter()
            .zip(&files)
            .enumerate()
            .map(|(i, (from, (path, _)))| {
                json!({
                    "file": i,
                    "from": from,
                    "to": cfg.download_dir.join(path),
                    "place": "home",
                    // It may not have lost its ending yet.
                    "name": path.split('/').collect::<Vec<_>>(),
                    "mark": Mark::of(from).unwrap(),
                })
            })
            .collect();
        db(&cfg)
            .execute(
                "INSERT INTO file_moves (space_id, torrent, record) VALUES (?1, ?2, ?3)",
                rusqlite::params![DEFAULT_SPACE, id, json!({ "files": moves }).to_string()],
            )
            .unwrap();
        crash(&from, &cfg.download_dir, &files);

        let core = Core::start(cfg.clone()).await.unwrap();
        let d = wait(&core, &id, when, |s, d| {
            finished(s)
                && from.iter().all(|p| !p.exists())
                && d.files.iter().all(|f| f.unfinished_path.is_none())
        })
        .await;
        assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{when}");
        assert_there(&cfg.download_dir, &files);
        assert!(!copying_path(&cfg.download_dir.join(A)).exists(), "{when}");
        core.shutdown().await.unwrap();
        assert_eq!(tree(&folder), Vec::<PathBuf>::new(), "{when}");
        assert_eq!(under_way(&cfg), 0, "{when}");
    }
}

const CHILD: &str = "APITORRENT_TEST_UNFINISHED";

/// Not a test of its own: the server [`killed_on_the_way`] kills.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_that_leaves() {
    let Ok(root) = std::env::var(CHILD) else {
        return;
    };
    let _core = Core::start(config(Path::new(&root))).await.unwrap();
    println!("\nleaving");
    tokio::time::sleep(Duration::from_secs(60)).await;
}

/// The server killed, for real, at moments spread over the files' way to their final place:
/// on one volume, and between two where the system has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_on_the_way() {
    let elsewhere = another_volume();
    for other_volume in [false, true] {
        for after in [0u64, 3, 8, 15, 30, 60] {
            let root = tempfile::tempdir().unwrap();
            let cfg = config(root.path());
            let folder = match (&elsewhere, other_volume) {
                (_, false) => root.path().join("unfinished"),
                (Some(dir), true) => dir.path().join(format!("unfinished{after}")),
                (None, true) => return,
            };
            let files = show(16 << 20);
            let (id, from) = held_up(&cfg, &folder, &files).await;
            // Nothing is in the way any more, so it goes on as it starts.
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "child_that_leaves", "--nocapture"])
                .env(CHILD, root.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(lines.any(|l| l.unwrap() == "leaving"), "it got that far");
            std::thread::sleep(Duration::from_millis(after));
            child.kill().unwrap();
            child.wait().unwrap();

            let what = format!("{after} ms, other volume: {other_volume}");
            let core = Core::start(cfg.clone()).await.unwrap();
            let d = wait(&core, &id, &what, |s, d| {
                finished(s)
                    && from.iter().all(|p| !p.exists())
                    && d.files.iter().all(|f| f.unfinished_path.is_none())
            })
            .await;
            assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{what}");
            assert_there(&cfg.download_dir, &files);
            assert!(!copying_path(&cfg.download_dir.join(A)).exists(), "{what}");
            core.shutdown().await.unwrap();
            assert_eq!(tree(&folder), Vec::<PathBuf>::new(), "{what}");
        }
    }
}
