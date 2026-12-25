//! Removing torrents with their files, to the trash and for good: only a torrent's own files
//! go, a trash that can't be used keeps the torrent, and a stop halfway loses nothing.

use apitorrent_text::Text;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_core::trash::{FOLDER, RemovedFiles, SystemTrash};
use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::{CreateSpaceRequest, DEFAULT_SPACE, SpaceSettings};
use apitorrent_types::trash::TrashItem;
use apitorrent_types::{AddSource, AddTorrentRequest, RootMarker, TorrentState};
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

/// The files of the torrent `Show`, and their bytes.
fn show() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (A, data(100_000, 1)),
        (C, data(70_000, 3)),
        (NFO, data(500, 2)),
    ]
}

/// `piece` tells torrents of the same files apart.
fn request(files: &[(&str, Vec<u8>)], piece: u64) -> AddTorrentRequest {
    let mut b = TorrentBuilder::new("Show", Version::V1).piece_length(piece * 1024);
    for (path, bytes) in files {
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        b = b.file(FileSource::from_bytes(&parts, bytes.clone()));
    }
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(b.build().unwrap()),
    })
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

async fn seeds(core: &Core, key: &Key) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(key).unwrap();
        if s.state == TorrentState::Seeding {
            assert_eq!(s.pieces_have, s.pieces_total);
            assert_eq!(s.downloaded, 0);
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "not seeding: {s:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Start a server that seeds the torrent from its download folder, where there is also a file
/// of someone's own.
async fn seeding(cfg: &CoreConfig) -> (Core, String) {
    let files = show();
    for (path, bytes) in &files {
        write(&cfg.download_dir.join(path), bytes);
    }
    write(&cfg.download_dir.join("mine.txt"), b"mine");
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core.add(DEFAULT_SPACE, request(&files, 16)).await.unwrap();
    seeds(&core, &k(&id)).await;
    (core, id)
}

/// Every file below `dir`, with `/`, but for the marker of a storage folder.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), root, out);
            } else {
                let p = e.path();
                let below = p.strip_prefix(root).unwrap().to_string_lossy();
                out.push(below.replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.retain(|p| p != RootMarker::FILE_NAME);
    out.sort();
    out
}

/// The same, with the name of each item in the trash left out.
fn tidy(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = tree(dir)
        .into_iter()
        .map(|p| match p.strip_prefix(&format!("{FOLDER}/")) {
            Some(rest) => format!("trash/{}", rest.split_once('/').unwrap().1),
            None => p,
        })
        .collect();
    all.sort();
    all
}

fn assert_all_there(dir: &Path) {
    for (name, bytes) in show() {
        let at = dir.join(name);
        assert!(
            std::fs::read(&at).is_ok_and(|b| b == bytes),
            "{name}; there are {:?}",
            tree(dir)
        );
    }
}

async fn items(core: &Core) -> Vec<TrashItem> {
    core.trash_status().await.unwrap().items
}

async fn remove(core: &Core, id: &str, how: RemovedFiles) -> Result<(), CoreError> {
    core.remove_with(&k(id), how).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn to_the_trash_and_back() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let dir = &cfg.download_dir;
    remove(&core, &id, RemovedFiles::Trash).await.unwrap();
    assert!(core.store().get(&k(&id)).is_none());
    assert_eq!(
        tidy(dir),
        [
            "mine.txt",
            "trash/Show/a.mkv",
            "trash/Show/extras/c.jpg",
            "trash/Show/info.nfo"
        ]
    );
    assert!(!dir.join("Show").exists(), "its empty folders go too");
    let there = items(&core).await;
    assert_eq!(there.len(), 1);
    let item = &there[0];
    assert_eq!((&*item.name, item.files, item.bytes), ("Show", 3, 170_500));
    assert_eq!(item.space, Some(DEFAULT_SPACE));
    assert_eq!(
        item.expires_at,
        Some(item.trashed_at + 30 * 24 * 60 * 60 * 1000)
    );

    // Still known after a restart, and not a torrent any more.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    assert!(core.store().get(&k(&id)).is_none());
    assert_eq!(items(&core).await, there);

    // Something new took the place of one of them. It stays.
    write(&dir.join(NFO), b"new");
    let r = core.put_back(item.id).await.unwrap();
    assert_eq!((r.files, r.problems.len()), (2, 1), "{r:?}");
    assert_eq!(std::fs::read(dir.join(NFO)).unwrap(), b"new");
    assert_eq!(items(&core).await[0].files, 1);
    std::fs::remove_file(dir.join(NFO)).unwrap();
    let r = core.put_back(item.id).await.unwrap();
    assert_eq!((r.files, r.problems.len()), (1, 0), "{r:?}");
    assert_all_there(dir);
    assert!(items(&core).await.is_empty());
    assert!(!dir.join(FOLDER).exists());
    assert!(matches!(
        core.put_back(item.id).await,
        Err(CoreError::NotFound)
    ));

    // It seeds again once it is added again, and this time the trash is emptied.
    core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    seeds(&core, &k(&id)).await;
    remove(&core, &id, RemovedFiles::Trash).await.unwrap();
    let ids: Vec<i64> = items(&core).await.iter().map(|i| i.id).collect();
    let r = core.empty_trash(&ids).await.unwrap();
    assert_eq!((r.files, r.bytes), (3, 170_500));
    assert_eq!(tree(dir), ["mine.txt"]);
    assert!(items(&core).await.is_empty());
    core.shutdown().await.unwrap();
}

/// What removing with files means when nobody says is the setting's to say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setting_says_what_removing_means() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    core.remove(&k(&id), false).await.unwrap();
    assert_all_there(&cfg.download_dir);
    core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    seeds(&core, &k(&id)).await;
    let mut settings = core.settings();
    settings.trash.by_default = true;
    core.set_settings(settings.clone()).await.unwrap();
    core.remove(&k(&id), true).await.unwrap();
    assert_eq!(items(&core).await.len(), 1);
    settings.trash.keep_days = 100_000;
    assert!(core.set_settings(settings).await.is_err());
    core.shutdown().await.unwrap();
}

/// Two torrents of the same files, as from two trackers: removing one, either way, leaves the
/// files the other one seeds. One of the two has a file more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_another_torrent_uses_stay() {
    for how in [RemovedFiles::Trash, RemovedFiles::Delete] {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        let dir = &cfg.download_dir;
        let mut more = show();
        more.push(("Show/more.txt", data(900, 9)));
        write(&dir.join("Show/more.txt"), &data(900, 9));
        let other = core.add(DEFAULT_SPACE, request(&more, 32)).await.unwrap();
        assert_ne!(other, id);
        seeds(&core, &k(&other)).await;

        remove(&core, &other, how).await.unwrap();
        assert_all_there(dir);
        assert!(!dir.join("Show/more.txt").exists());
        // Its files are there for a check, not only in memory.
        core.recheck(&k(&id)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        seeds(&core, &k(&id)).await;
        remove(&core, &id, how).await.unwrap();
        assert!(!dir.join("Show").exists());
        assert!(dir.join("mine.txt").exists());
        core.shutdown().await.unwrap();
    }
}

/// The same torrent in two spaces: each has files of its own, and the other goes on seeding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_space_keeps_its_files() {
    // The one that runs the swarm goes first, then the other way round.
    for first in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        let theirs = root.path().join("theirs");
        let space = core
            .create_space(CreateSpaceRequest {
                slug: "theirs".into(),
                name: "Theirs".into(),
                description: String::new(),
                settings: SpaceSettings {
                    storage_roots: vec![theirs.to_string_lossy().into_owned()],
                    ..SpaceSettings::default()
                },
            })
            .await
            .unwrap();
        core.add(space.id, request(&show(), 16)).await.unwrap();
        let key = Key::new(space.id, id.as_str());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !(tree(&theirs).len() == 3 && show().iter().all(|(p, _)| theirs.join(p).exists())) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{:?}",
                tree(&theirs)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (gone, kept) = if first {
            (k(&id), key.clone())
        } else {
            (key.clone(), k(&id))
        };
        let (gone_dir, kept_dir) = if first {
            (&cfg.download_dir, &theirs)
        } else {
            (&theirs, &cfg.download_dir)
        };
        core.remove_with(&gone, RemovedFiles::Trash).await.unwrap();
        assert!(!gone_dir.join("Show").exists());
        assert!(
            gone_dir.join(FOLDER).exists(),
            "the trash of its own folder"
        );
        assert_all_there(kept_dir);
        seeds(&core, &kept).await;
        // It has its files after a restart too.
        core.shutdown().await.unwrap();
        drop(core);
        let core = Core::start(cfg.clone()).await.unwrap();
        seeds(&core, &kept).await;
        assert!(core.store().get(&gone).is_none());
        assert_eq!(items(&core).await[0].space, Some(gone.space));
        core.shutdown().await.unwrap();
    }
}

/// A trash that can't be used: nothing is removed, and nothing is deleted instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_trash_the_torrent_stays() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    // A file has the name of the trash, in every folder it could be in.
    for at in ["", "Show", "Show/extras"] {
        write(&cfg.download_dir.join(at).join(FOLDER), b"not a folder");
    }
    let e = remove(&core, &id, RemovedFiles::Trash).await.unwrap_err();
    assert!(matches!(e, CoreError::Trash(_)), "{e:?}");
    assert!(
        e.to_string()
            .contains("neither they nor the torrent were removed"),
        "{e}"
    );
    seeds(&core, &k(&id)).await;
    assert_all_there(&cfg.download_dir);
    assert!(items(&core).await.is_empty());
    // It can still be paused, removed, and so on.
    remove(&core, &id, RemovedFiles::Keep).await.unwrap();
    assert_all_there(&cfg.download_dir);
    core.shutdown().await.unwrap();
}

/// A server that died with some of the files moved puts them back before it seeds them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_halfway_puts_everything_back() {
    for done in 0..=3 {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        core.shutdown().await.unwrap();
        drop(core);
        let dir = cfg.download_dir.clone();
        let folder = dir.join(FOLDER).join("item");
        let files: Vec<(PathBuf, PathBuf)> = [A, C, NFO]
            .iter()
            .map(|p| (dir.join(p), folder.join(p)))
            .collect();
        let json: Vec<_> = files
            .iter()
            .map(|(from, at)| json!({ "from": from, "at": at, "bytes": 1, "frees": 1 }))
            .collect();
        rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db"))
            .unwrap()
            .execute(
                "INSERT INTO trash (name, reason, source, folders, files, file_count, bytes,
                     frees, trashed_at)
                 VALUES ('Show', 0, '', ?1, ?2, 3, 3, 3, 1)",
                [json!([folder]).to_string(), json!(json).to_string()],
            )
            .unwrap();
        for (from, at) in files.iter().take(done) {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::rename(from, at).unwrap();
        }
        let core = Core::start(cfg.clone()).await.unwrap();
        seeds(&core, &k(&id)).await;
        assert_all_there(&dir);
        assert!(items(&core).await.is_empty(), "{done}");
        assert!(!dir.join(FOLDER).exists(), "{done}");
        core.shutdown().await.unwrap();
    }
}

const CHILD: &str = "APITORRENT_TEST_TRASH";

/// Not a test of its own: the server [`killed_while_removing`] kills.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_that_removes() {
    let Ok(args) = std::env::var(CHILD) else {
        return;
    };
    let [root, id]: [String; 2] = serde_json::from_str(&args).unwrap();
    let core = Core::start(config(Path::new(&root))).await.unwrap();
    println!("\nremoving");
    loop {
        remove(&core, &id, RemovedFiles::Trash).await.unwrap();
        let item = items(&core).await[0].id;
        core.put_back(item).await.unwrap();
        core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    }
}

/// Killed at any moment, each file is where it was or in the trash, whole, and the server
/// knows which.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_while_removing() {
    for after in [1u64, 8, 15, 22, 35, 50, 75, 110] {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        core.shutdown().await.unwrap();
        drop(core);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_that_removes", "--nocapture"])
            .env(CHILD, json!([root.path(), id]).to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|l| l.unwrap() == "removing"), "it got that far");
        std::thread::sleep(Duration::from_millis(after));
        child.kill().unwrap();
        child.wait().unwrap();

        let core = Core::start(cfg.clone()).await.unwrap();
        for item in items(&core).await {
            assert!(
                core.store().get(&k(&id)).is_none(),
                "{after} ms: a torrent and its files in the trash"
            );
            let r = core.put_back(item.id).await.unwrap();
            assert!(r.problems.is_empty(), "{after} ms: {r:?}");
        }
        assert_all_there(&cfg.download_dir);
        if core.store().get(&k(&id)).is_some() {
            seeds(&core, &k(&id)).await;
        }
        assert!(!cfg.download_dir.join(FOLDER).exists(), "{after} ms");
        core.shutdown().await.unwrap();
    }
}

fn backdate(cfg: &CoreConfig, days: i64) {
    rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db"))
        .unwrap()
        .execute(
            "UPDATE trash SET trashed_at = trashed_at - ?1",
            [days * 24 * 60 * 60 * 1000],
        )
        .unwrap();
}

/// Items go when their time is up, but not while their drive is away, and not when nothing
/// expires.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_items_are_deleted() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let trash = cfg.download_dir.join(FOLDER);
    let away = root.path().join("away");
    remove(&core, &id, RemovedFiles::Trash).await.unwrap();
    // Someone's own file in there isn't ours to delete.
    write(&trash.join("theirs"), b"t");
    core.shutdown().await.unwrap();
    drop(core);

    let run = |expect: usize| {
        let cfg = cfg.clone();
        async move {
            let core = Core::start(cfg).await.unwrap();
            // The first look is at the start.
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                if items(&core).await.len() != 1 {
                    break;
                }
            }
            assert_eq!(items(&core).await.len(), expect);
            core
        }
    };
    let stop = |core: Core| async move {
        core.shutdown().await.unwrap();
        drop(core);
    };
    backdate(&cfg, 29);
    let core = run(1).await;
    let mut settings = core.settings();
    settings.trash.keep_days = 0;
    core.set_settings(settings.clone()).await.unwrap();
    stop(core).await;
    backdate(&cfg, 500);
    let core = run(1).await;
    settings.trash.keep_days = 30;
    core.set_settings(settings).await.unwrap();
    stop(core).await;

    std::fs::rename(&trash, &away).unwrap();
    stop(run(1).await).await;
    std::fs::rename(&away, &trash).unwrap();
    stop(run(0).await).await;
    assert_eq!(
        tree(&cfg.download_dir),
        [&format!("{FOLDER}/theirs"), "mine.txt"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_saved_in_a_trash() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut req = request(&show(), 16);
    req.save_path = Some(
        cfg.download_dir
            .join(FOLDER)
            .join("x")
            .to_string_lossy()
            .into_owned(),
    );
    let e = core.add(DEFAULT_SPACE, req).await.unwrap_err();
    assert!(e.to_string().contains("in the trash"), "{e}");
    core.shutdown().await.unwrap();
}

/// A system trash that keeps what it gets in a folder, or refuses.
#[derive(Debug, Default)]
struct Fake {
    refuse: Mutex<bool>,
    got: Mutex<Vec<PathBuf>>,
}

impl SystemTrash for Fake {
    fn trash(&self, paths: &[PathBuf]) -> Result<(), Text> {
        if *self.refuse.lock().unwrap() {
            return Err(Text::raw("it is full"));
        }
        for p in paths {
            if p.is_dir() {
                std::fs::remove_dir_all(p).unwrap();
            } else {
                std::fs::remove_file(p).unwrap();
            }
        }
        self.got.lock().unwrap().extend_from_slice(paths);
        Ok(())
    }
}

/// With a system trash, a folder that is all the torrent's goes as one, one with anything
/// else in it file by file, and a refusal keeps the torrent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_systems_own_trash() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let dir = &cfg.download_dir;
    let system = Arc::new(Fake::default());
    core.use_system_trash(system.clone());
    assert!(core.trash_status().await.unwrap().system);

    *system.refuse.lock().unwrap() = true;
    let e = remove(&core, &id, RemovedFiles::Trash).await.unwrap_err();
    assert!(e.to_string().contains("it is full"), "{e}");
    seeds(&core, &k(&id)).await;
    assert_all_there(dir);

    *system.refuse.lock().unwrap() = false;
    write(&dir.join("Show/mine too"), b"m");
    remove(&core, &id, RemovedFiles::Trash).await.unwrap();
    let mut got = std::mem::take(&mut *system.got.lock().unwrap());
    got.sort();
    let show = dir.join("Show");
    assert_eq!(
        got,
        [
            show.join("a.mkv"),
            show.join("extras"),
            show.join("info.nfo")
        ]
    );
    assert_eq!(tree(dir), ["Show/mine too", "mine.txt"]);
    assert!(core.store().get(&k(&id)).is_none());
    // Nothing of ours to list or empty.
    assert!(items(&core).await.is_empty());
    core.shutdown().await.unwrap();
}
