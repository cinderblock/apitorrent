//! Unpacking the archives in torrents: when they finish and by hand, where to, what is never
//! touched, and what becomes of the files when the torrent is removed.

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use apitorrent_core::trash::{FOLDER, RemovedFiles};
use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::unpack::{ArchiveState, TorrentArchive, Unpack, UnpackReport, UnpackRequest};
use apitorrent_types::{
    AddSource, AddTorrentRequest, JobKind, JobOutcome, RootMarker, TorrentState,
};
use base64::Engine as _;
use zip::write::SimpleFileOptions;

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

fn on(to: &str) -> Unpack {
    Unpack {
        enabled: true,
        to: to.to_owned(),
    }
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        out.start_file(*name, SimpleFileOptions::default()).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// The torrent `Show`: an archive, one in a folder, and a file that isn't one.
fn show() -> Vec<(&'static str, Vec<u8>)> {
    let film = vec![7; 200_000];
    vec![
        (
            "Show/film.zip",
            zipped(&[("film.mkv", &film), ("extras/cover.jpg", b"cover")]),
        ),
        (
            "Show/Subs/subs.zip",
            zipped(&[("en.srt", b"hello"), ("de.srt", b"hallo")]),
        ),
        ("Show/info.nfo", b"info".to_vec()),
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

/// A server whose download folder has the files of the torrent already.
async fn server(root: &Path, setting: Unpack) -> Core {
    let cfg = config(root);
    for (path, bytes) in show() {
        write(&cfg.download_dir.join(path), &bytes);
    }
    let core = Core::start(cfg).await.unwrap();
    let mut settings = core.settings();
    settings.unpack = setting;
    core.set_settings(settings).await.unwrap();
    core
}

async fn finished(core: &Core, id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(&k(id)).unwrap();
        if s.state == TorrentState::Seeding && s.completed_at.is_some() {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "not done: {s:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The torrent's archives by path, once nothing is left to do for them.
async fn settled(core: &Core, id: &str) -> Vec<TorrentArchive> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let mut all = core.detail(&k(id)).await.unwrap().archives;
        all.sort_by(|a, b| a.path.cmp(&b.path));
        let busy =
            |a: &TorrentArchive| matches!(a.state, ArchiveState::Waiting | ArchiveState::Unpacking);
        if !all.iter().any(busy) {
            return all;
        }
        assert!(tokio::time::Instant::now() < deadline, "not done: {all:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn states(archives: &[TorrentArchive]) -> Vec<(&str, ArchiveState)> {
    let states = archives.iter().map(|a| (a.path.as_str(), a.state));
    states.collect()
}

async fn report(core: &Core) -> UnpackReport {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let jobs = core.jobs(DEFAULT_SPACE);
        let job = jobs.into_iter().rfind(|j| j.kind == JobKind::Unpack);
        if let Some(JobOutcome::Unpack { report }) = job.and_then(|j| j.outcome) {
            return report;
        }
        assert!(tokio::time::Instant::now() < deadline, "no report");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Every file below `dir`, with `/`, but for the marker of a storage folder. Items in the trash
/// are told by `trash/`.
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
    for p in &mut out {
        if let Some(rest) = p.strip_prefix(&format!("{FOLDER}/")) {
            *p = format!("trash/{}", rest.split_once('/').unwrap().1);
        }
    }
    out.sort();
    out
}

const UNPACKED: [&str; 7] = [
    "Show/Subs/subs.zip",
    "Show/Subs/subs/de.srt",
    "Show/Subs/subs/en.srt",
    "Show/film.zip",
    "Show/film/extras/cover.jpg",
    "Show/film/film.mkv",
    "Show/info.nfo",
];
const PACKED: [&str; 3] = ["Show/Subs/subs.zip", "Show/film.zip", "Show/info.nfo"];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_torrent_is_unpacked_and_its_files_go_with_it() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = server(root.path(), on("")).await;
    let id = core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    finished(&core, &id).await;
    let archives = settled(&core, &id).await;
    let unpacked = ArchiveState::Unpacked;
    assert_eq!(
        states(&archives),
        [
            ("Show/Subs/subs.zip", unpacked),
            ("Show/film.zip", unpacked)
        ]
    );
    assert_eq!(archives[1].files, 2);
    assert_eq!(archives[1].bytes, 200_005);
    assert_eq!(
        archives[1].folder.as_deref().map(PathBuf::from),
        Some(downloads.join("Show").join("film"))
    );
    assert_eq!(tree(&downloads), UNPACKED);
    let done = report(&core).await;
    assert_eq!((done.unpacked, done.files, done.bytes), (2, 4, 200_015));
    assert_eq!((done.torrent.as_str(), done.name.as_str()), (&*id, "Show"));
    assert!(done.problems.is_empty());

    // It goes on seeding, and is still known after a restart.
    let state = core.store().get(&k(&id)).unwrap().state;
    assert_eq!(state, TorrentState::Seeding);
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(config(root.path())).await.unwrap();
    finished(&core, &id).await;
    assert_eq!(settled(&core, &id).await, archives);
    let again = core.unpack_now(&k(&id), UnpackRequest::default()).await;
    assert!(matches!(again, Err(CoreError::InvalidRequest(_))));

    // A file that someone changed is theirs.
    write(&downloads.join("Show/film/extras/cover.jpg"), b"another");
    core.remove_with(&k(&id), RemovedFiles::Delete)
        .await
        .unwrap();
    assert_eq!(tree(&downloads), ["Show/film/extras/cover.jpg"]);
    assert!(!downloads.join("Show/Subs").exists());
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_to_the_trash_takes_them_along_and_keeping_leaves_them() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = server(root.path(), on("")).await;
    let id = core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    finished(&core, &id).await;
    settled(&core, &id).await;
    core.remove_with(&k(&id), RemovedFiles::Trash)
        .await
        .unwrap();
    assert_eq!(tree(&downloads), UNPACKED.map(|p| format!("trash/{p}")));
    assert!(!downloads.join("Show").exists());
    let item = core.trash_status().await.unwrap().items[0].id;
    core.put_back(item).await.unwrap();
    assert_eq!(tree(&downloads), UNPACKED);

    // Added again, it finds them. They aren't this torrent's: they stay when it goes.
    let id = core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    finished(&core, &id).await;
    let there = ArchiveState::AlreadyThere;
    assert_eq!(
        states(&settled(&core, &id).await),
        [("Show/Subs/subs.zip", there), ("Show/film.zip", there)]
    );
    core.remove_with(&k(&id), RemovedFiles::Delete)
        .await
        .unwrap();
    let left: Vec<&str> = UNPACKED
        .into_iter()
        .filter(|p| !PACKED.contains(p))
        .collect();
    assert_eq!(tree(&downloads), left);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_torrents_can_share_what_was_unpacked() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let to = root.path().join("unpacked");
    let core = server(root.path(), on(to.to_str().unwrap())).await;
    let mut ids = Vec::new();
    for piece in [16, 32] {
        let id = core
            .add(DEFAULT_SPACE, request(&show(), piece))
            .await
            .unwrap();
        finished(&core, &id).await;
        assert!(
            settled(&core, &id)
                .await
                .iter()
                .all(|a| a.state == ArchiveState::Unpacked)
        );
        ids.push(id);
    }
    let there = [
        "Show/Subs/subs/de.srt",
        "Show/Subs/subs/en.srt",
        "Show/film/extras/cover.jpg",
        "Show/film/film.mkv",
    ];
    assert_eq!(tree(&downloads), PACKED);
    assert_eq!(tree(&to), there);
    core.remove_with(&k(&ids[0]), RemovedFiles::Delete)
        .await
        .unwrap();
    assert_eq!(tree(&downloads), PACKED);
    assert_eq!(tree(&to), there);
    core.remove_with(&k(&ids[1]), RemovedFiles::Delete)
        .await
        .unwrap();
    assert_eq!(tree(&downloads), [""; 0]);
    // The chosen folder stays, and nothing is left in it.
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_hand_and_never_over_what_is_there() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = server(root.path(), Unpack::default()).await;
    let id = core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    finished(&core, &id).await;
    let untouched = ArchiveState::NotUnpacked;
    assert_eq!(
        states(&settled(&core, &id).await),
        [
            ("Show/Subs/subs.zip", untouched),
            ("Show/film.zip", untouched)
        ]
    );
    assert_eq!(tree(&downloads), PACKED);

    // Too little room: nothing is left behind.
    let mut settings = core.settings();
    settings.min_free_space = u64::MAX / 2;
    core.set_settings(settings.clone()).await.unwrap();
    core.unpack_now(&k(&id), UnpackRequest::default())
        .await
        .unwrap();
    for a in settled(&core, &id).await {
        assert_eq!(a.state, ArchiveState::Failed);
        assert!(a.problem.unwrap().to_string().contains("free space"));
    }
    assert_eq!(tree(&downloads), PACKED);
    assert_eq!(report(&core).await.problems.len(), 2);

    // Someone's own files where one of them would go.
    settings.min_free_space = 0;
    core.set_settings(settings).await.unwrap();
    write(&downloads.join("Show/film/film.mkv"), b"mine");
    core.unpack_now(&k(&id), UnpackRequest::default())
        .await
        .unwrap();
    let archives = settled(&core, &id).await;
    assert_eq!(archives[0].state, ArchiveState::Unpacked);
    assert_eq!(archives[1].state, ArchiveState::Failed);
    assert!(
        archives[1]
            .problem
            .as_ref()
            .unwrap()
            .to_string()
            .contains("already")
    );
    let mine = std::fs::read(downloads.join("Show/film/film.mkv")).unwrap();
    assert_eq!(mine, b"mine");
    core.shutdown().await.unwrap();
}

/// What was being unpacked when the server stopped starts again, and what it left is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_halfway_starts_again() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = server(root.path(), Unpack::default()).await;
    let id = core.add(DEFAULT_SPACE, request(&show(), 16)).await.unwrap();
    finished(&core, &id).await;
    core.shutdown().await.unwrap();
    drop(core);

    let half = downloads.join("Show/.apitorrent-unpack-0123abcd");
    write(&half.join("film.mkv"), b"half");
    let record = serde_json::json!({
        "archive": "Show/film.zip",
        "state": "unpacking",
        "folder": downloads.join("Show/film"),
        "base": downloads.join("Show"),
        "working": half,
        "at": 1,
    });
    let db = rusqlite::Connection::open(root.path().join("data/apitorrent.db")).unwrap();
    db.execute(
        "INSERT INTO unpacks (space_id, torrent, archive, record) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![DEFAULT_SPACE, id, "Show/film.zip", record.to_string()],
    )
    .unwrap();
    drop(db);

    let core = Core::start(config(root.path())).await.unwrap();
    let archives = settled(&core, &id).await;
    assert_eq!(archives[0].state, ArchiveState::NotUnpacked);
    assert_eq!(archives[1].state, ArchiveState::Unpacked);
    assert!(!half.exists());
    let expected: Vec<&str> = UNPACKED
        .into_iter()
        .filter(|p| !p.starts_with("Show/Subs/subs/"))
        .collect();
    assert_eq!(tree(&downloads), expected);
    core.shutdown().await.unwrap();
}
