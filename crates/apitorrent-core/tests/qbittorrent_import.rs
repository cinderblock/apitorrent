//! Importing from a qBittorrent that isn't running: what comes over with its files, and
//! what happens to them here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use apitorrent_bencode::OwnedValue;
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{ClientKind, TorrentState};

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

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 7 + usize::from(seed)) % 251).unwrap())
        .collect()
}

/// A qBittorrent folder with one complete torrent of two files saved under `save`: `a.bin`,
/// and `b.bin`, whose name still has the ending of an unfinished file. Returns the folder
/// and the torrent's id.
fn qbittorrent(root: &Path, save: &Path) -> (PathBuf, String) {
    with_torrent(root, save, "Show", true)
}

/// [`qbittorrent`], with the torrent called `name`, running there or stopped. Adds it to the
/// folder if that is there.
fn with_torrent(root: &Path, save: &Path, name: &str, runs: bool) -> (PathBuf, String) {
    let dir = root.join("qBittorrent");
    let backup = dir.join("BT_backup");
    std::fs::create_dir_all(&backup).unwrap();
    std::fs::write(dir.join("qBittorrent.conf"), "").unwrap();
    let (a, b) = (data(40_000, 1), data(30_000, 2));
    let bytes = TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["a.bin"], a.clone()))
        .file(FileSource::from_bytes(&["b.bin"], b.clone()))
        .build()
        .unwrap();
    std::fs::create_dir_all(save.join(name)).unwrap();
    std::fs::write(save.join(name).join("a.bin"), a).unwrap();
    std::fs::write(save.join(name).join("b.bin.!qB"), b).unwrap();
    let t = Torrent::from_bytes(&bytes).unwrap();
    let id = t.info.info_hashes().get_v1().unwrap().to_hex();
    let resume = OwnedValue::dict()
        .insert("save_path", save.to_string_lossy().as_ref())
        .insert(
            "pieces",
            vec![1u8; usize::try_from(t.info.piece_count()).unwrap()],
        )
        .insert("sequential_download", 1i64)
        .insert("auto_managed", i64::from(runs))
        .insert("paused", i64::from(!runs))
        .insert(
            "mapped_files",
            vec![
                OwnedValue::from(""),
                format!("{name}/b.bin.!qB").as_str().into(),
            ],
        );
    std::fs::write(backup.join(format!("{id}.torrent")), &bytes).unwrap();
    std::fs::write(backup.join(format!("{id}.fastresume")), resume.to_bytes()).unwrap();
    (dir, id)
}

/// Import everything in `dir`, paused.
async fn import_paused(core: &Core, dir: &Path) -> apitorrent_types::ImportReport {
    core.import_client(
        DEFAULT_SPACE,
        ClientKind::Qbittorrent,
        apitorrent_types::ImportRequest {
            config_dir: dir.to_string_lossy().into_owned(),
            path_map: Vec::new(),
            options: apitorrent_types::ImportOptions::default(),
            paused: true,
            filter: apitorrent_types::ImportFilter::default(),
            login: None,
        },
    )
    .await
    .unwrap()
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// While the files are still the other client's, they keep their names, across a restart
/// too. Once the torrent is taken over, the complete one gets its own name, which is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_files_get_their_names_once_taken_over() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let save = root.path().join("torrents");
    let (dir, id) = qbittorrent(root.path(), &save);
    let key = Key::new(DEFAULT_SPACE, id);
    let (marked, named) = (save.join("Show/b.bin.!qB"), save.join("Show/b.bin"));

    let core = Core::start(cfg.clone()).await.unwrap();
    let report = import_paused(&core, &dir).await;
    assert_eq!(report.imported, ["Show"], "{report:?}");
    core.shutdown().await.unwrap();
    drop(core);

    // Starting looks at every torrent's files.
    let core = Core::start(cfg.clone()).await.unwrap();
    let files = core.detail(&key).await.unwrap().files;
    assert!(
        files.iter().all(|f| f.sequential),
        "file options are kept: {files:?}"
    );
    assert!(core.store().get(&key).unwrap().waiting_in.is_some());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        marked.exists() && !named.exists(),
        "still the other client's"
    );

    core.resume(&key).await.unwrap();
    until("the new name", || named.exists() && !marked.exists()).await;
    until("seeding", || {
        core.store().get(&key).unwrap().state == TorrentState::Seeding
    })
    .await;
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(cfg).await.unwrap();
    until("seeding again", || {
        core.store().get(&key).unwrap().state == TorrentState::Seeding
    })
    .await;
    core.remove(&key, true).await.unwrap();
    assert!(!named.exists(), "known under its own name");
    core.shutdown().await.unwrap();
}

/// Moving everything over starts what ran in the other client, and leaves stopped what was
/// stopped there, when it moves: a torrent can be stopped or started there after the import.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn torrents_stopped_there_stay_stopped() {
    let root = tempfile::tempdir().unwrap();
    let save = root.path().join("torrents");
    let add = |name, runs| with_torrent(root.path(), &save, name, runs);
    let (dir, running) = add("running", true);
    let stopped = add("stopped", false).1;
    let stopped_since = add("stopped since", true).1;
    let started_since = add("started since", false).1;

    let core = Core::start(config(root.path())).await.unwrap();
    let report = import_paused(&core, &dir).await;
    assert_eq!(report.imported.len(), 4, "{report:?}");
    add("stopped since", false);
    add("started since", true);
    let report = core
        .take_over(DEFAULT_SPACE, &apitorrent_types::TakeOverRequest::default())
        .await
        .unwrap();
    assert_eq!(
        (report.taken_over, report.left_stopped),
        (2, 2),
        "{report:?}"
    );
    assert!(report.skipped.is_empty(), "{report:?}");
    let state = |id: &str| {
        let t = core.store().get(&Key::new(DEFAULT_SPACE, id)).unwrap();
        assert_eq!(t.waiting_in, None, "{} is apitorrent's now", t.name);
        t.state
    };
    for id in [&running, &started_since] {
        until("seeding", || state(id) == TorrentState::Seeding).await;
    }
    for id in [&stopped, &stopped_since] {
        assert_eq!(state(id), TorrentState::Paused);
    }

    // By hand it starts as any other does.
    let key = Key::new(DEFAULT_SPACE, stopped.as_str());
    core.resume(&key).await.unwrap();
    until("started by hand", || {
        state(&stopped) == TorrentState::Seeding
    })
    .await;
    core.shutdown().await.unwrap();
}
