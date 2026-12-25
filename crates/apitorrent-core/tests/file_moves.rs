//! Moves that are cut short: whatever the moment, no file is lost, none of anyone else's is
//! touched, and the files get to their new place after the next start.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_engine::moves::{Mark, copying_path};
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentDetail, TorrentState, TorrentSummary};
use base64::Engine as _;
use serde_json::json;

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

/// A folder of three files: their paths in the save path, and their bytes.
fn show(big: usize) -> Vec<(PathBuf, Vec<u8>)> {
    let dir = Path::new("Show");
    vec![
        (dir.join("a.mkv"), data(big, 1)),
        (dir.join("extras").join("c.jpg"), data(70_000, 3)),
        (dir.join("info.nfo"), data(500, 2)),
    ]
}

fn torrent(files: &[(PathBuf, Vec<u8>)]) -> Vec<u8> {
    let mut b = TorrentBuilder::new("Show", Version::V1).piece_length(16 * 1024);
    for (path, bytes) in files {
        let parts: Vec<&str> = path.iter().skip(1).map(|c| c.to_str().unwrap()).collect();
        b = b.file(FileSource::from_bytes(&parts, bytes.clone()));
    }
    b.build().unwrap()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Poll the torrent until `ok` holds.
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
            "timed out waiting for {what}: {s:?} {:?}",
            d.files
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Add the torrent with its files in the download folder, let it check them, and stop.
async fn seeded(cfg: &CoreConfig, files: &[(PathBuf, Vec<u8>)]) -> String {
    for (path, bytes) in files {
        write(&cfg.download_dir.join(path), bytes);
    }
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(torrent(files)),
            }),
        )
        .await
        .unwrap();
    wait(&core, &id, "the check", |s, _| {
        s.state == TorrentState::Seeding
    })
    .await;
    core.shutdown().await.unwrap();
    id
}

fn db(cfg: &CoreConfig) -> rusqlite::Connection {
    rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db")).unwrap()
}

/// How many moves are written down as under way.
fn under_way(cfg: &CoreConfig) -> i64 {
    db(cfg)
        .query_row("SELECT COUNT(*) FROM file_moves", [], |r| r.get(0))
        .unwrap()
}

/// What a move of all of them from `from` to `to` writes down first.
fn write_down(cfg: &CoreConfig, id: &str, files: &[(PathBuf, Vec<u8>)], from: &Path, to: &Path) {
    let moves: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(i, (path, _))| {
            json!({
                "file": i,
                "from": from.join(path),
                "to": to.join(path),
                "place": "home",
                "mark": Mark::of(&from.join(path)).unwrap(),
            })
        })
        .collect();
    db(cfg)
        .execute(
            "INSERT INTO file_moves (space_id, torrent, record) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                DEFAULT_SPACE,
                id,
                json!({"files": moves, "savePath": to}).to_string()
            ],
        )
        .unwrap();
}

fn assert_there(dir: &Path, files: &[(PathBuf, Vec<u8>)]) {
    for (path, bytes) in files {
        assert!(
            std::fs::read(dir.join(path)).unwrap() == *bytes,
            "{}",
            path.display()
        );
    }
}

/// A server that died at each point of a move to another folder: it starts, seeds
/// everything straight away, and finishes the move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_cut_short_is_finished_after_the_next_start() {
    type Crash = fn(&Path, &Path, &[(PathBuf, Vec<u8>)]);
    let cases: [(&str, Crash); 5] = [
        ("before anything moved", |_, _, _| {}),
        ("after one file", |old, new, files| {
            let path = &files[0].0;
            std::fs::create_dir_all(new.join(path).parent().unwrap()).unwrap();
            std::fs::rename(old.join(path), new.join(path)).unwrap();
        }),
        ("while copying a file", |_, new, files| {
            let (path, bytes) = &files[0];
            write(&copying_path(&new.join(path)), &bytes[..1000]);
        }),
        (
            "after copying one, before deleting it",
            |old, new, files| {
                let (path, bytes) = &files[0];
                write(&new.join(path), bytes);
                let time = std::fs::metadata(old.join(path)).unwrap().modified();
                std::fs::File::options()
                    .write(true)
                    .open(new.join(path))
                    .unwrap()
                    .set_modified(time.unwrap())
                    .unwrap();
            },
        ),
        ("after the last file", |old, new, files| {
            for (path, _) in files {
                std::fs::create_dir_all(new.join(path).parent().unwrap()).unwrap();
                std::fs::rename(old.join(path), new.join(path)).unwrap();
            }
        }),
    ];
    for (when, crash) in cases {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let files = show(100_000);
        let id = seeded(&cfg, &files).await;
        let (old, new) = (cfg.download_dir.clone(), cfg.download_dir.join("new"));
        write(&old.join("Show").join("theirs.txt"), b"not the torrent's");
        write_down(&cfg, &id, &files, &old, &new);
        crash(&old, &new, &files);

        let core = Core::start(cfg.clone()).await.unwrap();
        let d = wait(&core, &id, when, |s, _| {
            s.state == TorrentState::Seeding && files.iter().all(|(p, _)| !old.join(p).exists())
        })
        .await;
        assert_eq!(Path::new(&d.summary.save_path), new, "{when}");
        assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{when}");
        assert_eq!(d.summary.downloaded, 0, "{when}");
        assert_there(&new, &files);
        assert!(!copying_path(&new.join(&files[0].0)).exists(), "{when}");
        assert_eq!(
            std::fs::read(old.join("Show").join("theirs.txt")).unwrap(),
            b"not the torrent's",
            "{when}"
        );
        // It stays there.
        core.shutdown().await.unwrap();
        drop(core);
        assert_eq!(under_way(&cfg), 0, "{when}");
        let core = Core::start(cfg.clone()).await.unwrap();
        wait(&core, &id, when, |s, _| s.state == TorrentState::Seeding).await;
        assert_there(&new, &files);
        core.shutdown().await.unwrap();
    }
}

/// Someone else's file where one of ours was going: ours is used where it is, theirs is
/// left alone, and the reason shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_in_the_way_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let files = show(100_000);
    let id = seeded(&cfg, &files).await;
    let (old, new) = (cfg.download_dir.clone(), cfg.download_dir.join("new"));
    write_down(&cfg, &id, &files, &old, &new);
    let (a, _) = &files[0];
    write(&new.join(a), b"theirs");

    let core = Core::start(cfg.clone()).await.unwrap();
    let d = wait(&core, &id, "the others", |s, d| {
        s.state == TorrentState::Seeding
            && !old.join(&files[2].0).exists()
            && d.files[0].move_error.is_some()
    })
    .await;
    assert!(
        d.files[0]
            .move_error
            .as_ref()
            .unwrap()
            .to_string()
            .ends_with("already exists")
    );
    assert_eq!(std::fs::read(new.join(a)).unwrap(), b"theirs");
    assert!(std::fs::read(old.join(a)).unwrap() == files[0].1);
    assert_eq!(d.summary.pieces_have, d.summary.pieces_total);
    core.shutdown().await.unwrap();
    drop(core);

    // Once it is out of the way, ours gets there.
    std::fs::remove_file(new.join(a)).unwrap();
    let core = Core::start(cfg.clone()).await.unwrap();
    wait(&core, &id, "the last one", |_, _| !old.join(a).exists()).await;
    assert_there(&new, &files);
    // Removing it with its data deletes what is its own, and nothing else.
    write(&new.join("Show").join("theirs.txt"), b"theirs");
    core.remove(&k(&id), true).await.unwrap();
    assert!(files.iter().all(|(p, _)| !new.join(p).exists()));
    assert!(new.join("Show").join("theirs.txt").exists());
    core.shutdown().await.unwrap();
}

/// A folder on another volume than the temporary one, where the system has one.
fn another_volume() -> Option<tempfile::TempDir> {
    let dir = Path::new("/dev/shm");
    let here = tempfile::tempdir().ok()?;
    let there = tempfile::tempdir_in(dir).ok()?;
    let volume = |p: &Path| apitorrent_engine::fileid::identity(p).unwrap().volume;
    (volume(here.path()) != volume(there.path())).then_some(there)
}

const CHILD: &str = "APITORRENT_TEST_MOVE";

/// Not a test of its own: the server [`killed_while_moving`] kills.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_that_moves() {
    let Ok(args) = std::env::var(CHILD) else {
        return;
    };
    let [root, id, to]: [String; 3] = serde_json::from_str(&args).unwrap();
    let core = Core::start(config(Path::new(&root))).await.unwrap();
    println!("\nmoving");
    core.move_storage(&k(&id), &to).await.unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
}

/// The server killed at moments spread over a move, for real: on one volume, and between
/// two where the system has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_while_moving() {
    let elsewhere = another_volume();
    for other_volume in [false, true] {
        for after in [0u64, 2, 5, 10, 20, 40, 80] {
            let root = tempfile::tempdir().unwrap();
            let cfg = config(root.path());
            let files = show(24 << 20);
            let id = seeded(&cfg, &files).await;
            let old = cfg.download_dir.clone();
            let new = match (&elsewhere, other_volume) {
                (_, false) => old.join("new"),
                (Some(dir), true) => dir.path().join(format!("new{after}")),
                (None, true) => return,
            };
            if other_volume {
                let db = db(&cfg);
                let roots = json!([old.parent().unwrap(), new.parent().unwrap()]);
                db.execute(
                    "UPDATE spaces SET settings = json_set(settings, '$.storageRoots', json(?1))",
                    [roots.to_string()],
                )
                .unwrap();
            }
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "child_that_moves", "--nocapture"])
                .env(CHILD, json!([root.path(), id, new]).to_string())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(lines.any(|l| l.unwrap() == "moving"), "it got that far");
            std::thread::sleep(Duration::from_millis(after));
            child.kill().unwrap();
            child.wait().unwrap();

            let what = format!("{after} ms, other volume: {other_volume}");
            let core = Core::start(cfg.clone()).await.unwrap();
            let d = wait(&core, &id, &what, |s, _| {
                // It died before it began, or the files are all at one place.
                let save = PathBuf::from(&s.save_path);
                let other = if save == old { &new } else { &old };
                s.state == TorrentState::Seeding
                    && files.iter().all(|(p, _)| !other.join(p).exists())
            })
            .await;
            assert_there(Path::new(&d.summary.save_path), &files);
            assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{what}");
            assert_eq!(d.summary.downloaded, 0, "{what}");
            assert!(!copying_path(&new.join(&files[0].0)).exists(), "{what}");
            core.shutdown().await.unwrap();
        }
    }
}
