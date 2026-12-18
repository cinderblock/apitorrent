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
    let dir = root.join("qBittorrent");
    let backup = dir.join("BT_backup");
    std::fs::create_dir_all(&backup).unwrap();
    std::fs::write(dir.join("qBittorrent.conf"), "").unwrap();
    let (a, b) = (data(40_000, 1), data(30_000, 2));
    let bytes = TorrentBuilder::new("Show", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["a.bin"], a.clone()))
        .file(FileSource::from_bytes(&["b.bin"], b.clone()))
        .build()
        .unwrap();
    std::fs::create_dir_all(save.join("Show")).unwrap();
    std::fs::write(save.join("Show/a.bin"), a).unwrap();
    std::fs::write(save.join("Show/b.bin.!qB"), b).unwrap();
    let t = Torrent::from_bytes(&bytes).unwrap();
    let id = t.info.info_hashes().get_v1().unwrap().to_hex();
    let resume = OwnedValue::dict()
        .insert("save_path", save.to_string_lossy().as_ref())
        .insert(
            "pieces",
            vec![1u8; usize::try_from(t.info.piece_count()).unwrap()],
        )
        .insert("sequential_download", 1i64)
        .insert("auto_managed", 1i64)
        .insert("paused", 0i64)
        .insert(
            "mapped_files",
            vec![OwnedValue::from(""), "Show/b.bin.!qB".into()],
        );
    std::fs::write(backup.join(format!("{id}.torrent")), &bytes).unwrap();
    std::fs::write(backup.join(format!("{id}.fastresume")), resume.to_bytes()).unwrap();
    (dir, id)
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
    let report = core
        .import_client(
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
        .unwrap();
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
