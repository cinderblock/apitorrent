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
            take_over: false,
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

/// A completed file that is moved goes under its own name, even when it couldn't be given
/// that where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_file_moves_under_its_own_name() {
    let root = tempfile::tempdir().unwrap();
    let save = root.path().join("torrents");
    let (dir, id) = qbittorrent(root.path(), &save);
    let key = Key::new(DEFAULT_SPACE, id);
    let core = Core::start(config(root.path())).await.unwrap();
    import_paused(&core, &dir).await;
    let finished = root.path().join("finished");
    let to = apitorrent_types::files::MoveCompleted {
        enabled: true,
        to: finished.to_string_lossy().into_owned(),
        ..Default::default()
    };
    core.set_move_completed(&key, Some(to)).await.unwrap();
    std::fs::write(save.join("Show/b.bin"), "something else").unwrap();

    core.resume(&key).await.unwrap();
    let moved = finished.join("Show");
    until("the move", || {
        moved.join("a.bin").exists()
            && (moved.join("b.bin").exists() || moved.join("b.bin.!qB").exists())
    })
    .await;
    assert_eq!(std::fs::read(moved.join("b.bin")).unwrap(), data(30_000, 2));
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

/// A torrent of one file, `film.bin`, that qBittorrent downloads while apitorrent waits to
/// take it over.
struct Film {
    root: tempfile::TempDir,
    bytes: Vec<u8>,
    data: Vec<u8>,
    id: String,
    pieces: usize,
}

const PIECE: usize = 16 * 1024;

impl Film {
    fn new() -> Self {
        let data = data(10 * PIECE, 3);
        let bytes = TorrentBuilder::new("film.bin", Version::V1)
            .piece_length(PIECE as u64)
            .file(FileSource::from_bytes(&[], data.clone()))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        Self {
            root: tempfile::tempdir().unwrap(),
            id: t.info.info_hashes().get_v1().unwrap().to_hex(),
            pieces: usize::try_from(t.info.piece_count()).unwrap(),
            bytes,
            data,
        }
    }

    fn dir(&self) -> PathBuf {
        self.root.path().join("qBittorrent")
    }

    fn folder(&self, name: &str) -> PathBuf {
        let dir = self.root.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key(&self) -> Key {
        Key::new(DEFAULT_SPACE, self.id.as_str())
    }

    /// The file at `path` with its first `done` pieces, and zeros after.
    fn write(&self, path: &Path, done: usize) {
        let mut data = self.data.clone();
        data[done * PIECE..].fill(0);
        std::fs::write(path, data).unwrap();
    }

    /// What qBittorrent saves: the first `saved` pieces are there, in `save`, with the file
    /// called `name`. Without the metadata when that is still a magnet link.
    fn save(&self, save: &Path, name: &str, saved: usize, downloaded: usize) {
        let backup = self.dir().join("BT_backup");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(self.dir().join("qBittorrent.conf"), "").unwrap();
        let pieces: Vec<u8> = (0..self.pieces).map(|p| u8::from(p < saved)).collect();
        let resume = OwnedValue::dict()
            .insert("save_path", save.to_string_lossy().as_ref())
            .insert("pieces", pieces)
            .insert("total_downloaded", i64::try_from(downloaded).unwrap())
            .insert("auto_managed", 1i64)
            .insert("paused", 0i64)
            .insert("mapped_files", vec![OwnedValue::from(name)]);
        std::fs::write(backup.join(format!("{}.torrent", self.id)), &self.bytes).unwrap();
        std::fs::write(
            backup.join(format!("{}.fastresume", self.id)),
            resume.to_bytes(),
        )
        .unwrap();
    }

    async fn take_over(&self, core: &Core) -> apitorrent_types::TakeOverReport {
        core.take_over(DEFAULT_SPACE, &apitorrent_types::TakeOverRequest::default())
            .await
            .unwrap()
    }

    /// Wait until it has started and is done checking, and return how much of it is there.
    async fn checked(&self, core: &Core) -> f64 {
        let now = || core.store().get(&self.key()).unwrap();
        until("started and checked", || {
            !matches!(now().state, TorrentState::Paused | TorrentState::Checking)
        })
        .await;
        now().progress
    }
}

/// One request imports everything and moves it over: what ran there runs here, and what was
/// stopped stays stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_can_move_everything_over() {
    for runs in [true, false] {
        let film = Film::new();
        let save = film.folder("torrents");
        film.write(&save.join("film.bin"), film.pieces);
        film.save(&save, "film.bin", film.pieces, 0);
        if !runs {
            let at = film
                .dir()
                .join("BT_backup")
                .join(format!("{}.fastresume", film.id));
            let saved = std::fs::read(&at).unwrap();
            let text = |s: &[u8], from: &[u8], to: &[u8]| -> Vec<u8> {
                let i = s.windows(from.len()).position(|w| w == from).unwrap();
                [&s[..i], to, &s[i + from.len()..]].concat()
            };
            let saved = text(&saved, b"12:auto_managedi1e", b"12:auto_managedi0e");
            let saved = text(&saved, b"6:pausedi0e", b"6:pausedi1e");
            std::fs::write(&at, saved).unwrap();
        }
        let core = Core::start(config(film.root.path())).await.unwrap();
        let report = core
            .import_client(
                DEFAULT_SPACE,
                ClientKind::Qbittorrent,
                apitorrent_types::ImportRequest {
                    config_dir: film.dir().to_string_lossy().into_owned(),
                    path_map: Vec::new(),
                    options: apitorrent_types::ImportOptions::default(),
                    paused: false,
                    filter: apitorrent_types::ImportFilter::default(),
                    login: None,
                    take_over: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(report.imported, ["film.bin"], "{report:?}");
        let moved = report.take_over.expect("asked for");
        assert!(moved.skipped.is_empty(), "{moved:?}");
        assert_eq!(
            (moved.taken_over, moved.left_stopped),
            if runs { (1, 0) } else { (0, 1) }
        );
        let now = || core.store().get(&film.key()).unwrap();
        let want = if runs {
            TorrentState::Seeding
        } else {
            TorrentState::Paused
        };
        until("moved over", || now().state == want).await;
        assert_eq!(now().waiting_in, None);
        core.shutdown().await.unwrap();
    }
}

/// The preview says when the data the client has can't be found: starting such a torrent
/// here would download it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_says_when_files_are_missing() {
    let film = Film::new();
    let save = film.folder("torrents");
    let file = save.join("film.bin");
    film.save(&save, "film.bin.!qB", 5, 0);
    let core = Core::start(config(film.root.path())).await.unwrap();
    let problem = || async {
        let req = apitorrent_types::ImportPreviewRequest {
            config_dir: film.dir().to_string_lossy().into_owned(),
            path_map: Vec::new(),
            new_space: false,
            connection: None,
        };
        let p = core
            .preview_import(DEFAULT_SPACE, ClientKind::Qbittorrent, req)
            .await
            .unwrap();
        assert_eq!(p.torrents[0].problem, None);
        p.torrents[0].files_problem.clone()
    };
    assert!(problem().await.unwrap().to_string().contains("aren't in"));
    // As much as it has, under either name.
    std::fs::write(&file, &film.data[..5 * PIECE]).unwrap();
    assert_eq!(problem().await, None);
    std::fs::rename(&file, save.join("film.bin.!qB")).unwrap();
    assert_eq!(problem().await, None);
    // Shorter than that.
    std::fs::write(save.join("film.bin.!qB"), &film.data[..4 * PIECE]).unwrap();
    assert!(problem().await.is_some());
    // Nothing downloaded: nothing to find.
    std::fs::remove_file(save.join("film.bin.!qB")).unwrap();
    film.save(&save, "film.bin.!qB", 0, 0);
    assert_eq!(problem().await, None);
    // A folder that only makes sense on another system.
    let foreign = if cfg!(windows) {
        "/srv/film"
    } else {
        r"D:\film"
    };
    film.save(Path::new(foreign), "film.bin.!qB", 0, 0);
    let why = problem().await.unwrap();
    assert_eq!(why, format!("{foreign} isn't a folder on this server"));
    core.shutdown().await.unwrap();
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

/// What the other client downloaded between the import and the take-over is there, whether
/// it saved that (its resume data says so) or not (the files do).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_there_since_the_import_comes_over() {
    let film = Film::new();
    let save = film.folder("torrents");
    let file = save.join("film.bin.!qB");
    film.write(&file, 2);
    film.save(&save, "film.bin.!qB", 2, 2 * PIECE);
    let core = Core::start(config(film.root.path())).await.unwrap();
    let report = import_paused(&core, &film.dir()).await;
    assert_eq!(report.imported, ["film.bin"], "{report:?}");
    until("what it had at the import", || {
        close(core.store().get(&film.key()).unwrap().progress, 0.2)
    })
    .await;

    // It downloads 5 more, and saves after 3 of them.
    film.write(&file, 7);
    film.save(&save, "film.bin.!qB", 5, 7 * PIECE);
    let report = film.take_over(&core).await;
    assert_eq!(report.taken_over, 1, "{report:?}");
    let now = film.checked(&core).await;
    assert!(close(now, 0.7), "{now}");
    let summary = core.store().get(&film.key()).unwrap();
    assert_eq!(summary.downloaded, 7 * PIECE as u64);
    assert_eq!(summary.state, TorrentState::Downloading);

    // Kept across a restart.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(config(film.root.path())).await.unwrap();
    let now = film.checked(&core).await;
    assert!(close(now, 0.7), "{now}");
    core.shutdown().await.unwrap();
}

/// It finished there meanwhile: renamed, and moved to the folder for completed ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_finished_and_moved_there_is_found() {
    for saved in [true, false] {
        let film = Film::new();
        let (unfinished, done) = (film.folder("unfinished"), film.folder("done"));
        film.write(&unfinished.join("film.bin.!qB"), 2);
        film.save(&unfinished, "film.bin.!qB", 2, 0);
        let core = Core::start(config(film.root.path())).await.unwrap();
        import_paused(&core, &film.dir()).await;

        std::fs::remove_file(unfinished.join("film.bin.!qB")).unwrap();
        film.write(&done.join("film.bin"), film.pieces);
        if saved {
            film.save(&done, "film.bin", film.pieces, 0);
        } else {
            // Moved, but the name and the pieces it saved are the old ones.
            film.save(&done, "film.bin.!qB", 2, 0);
        }
        // By hand this time: every way in picks it up.
        core.resume(&film.key()).await.unwrap();
        until("seeding", || {
            core.store().get(&film.key()).unwrap().state == TorrentState::Seeding
        })
        .await;
        let detail = core.detail(&film.key()).await.unwrap();
        assert_eq!(Path::new(&detail.summary.save_path), done, "saved: {saved}");
        assert!(done.join("film.bin").exists());
        assert!(!unfinished.join("film.bin.!qB").exists());
        core.shutdown().await.unwrap();
    }
}

/// A complete torrent nothing happened to isn't read again, whatever its file's date.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_torrent_is_not_checked() {
    let film = Film::new();
    let save = film.folder("torrents");
    // Damaged: a check would show it.
    film.write(&save.join("film.bin"), 4);
    film.save(&save, "film.bin", film.pieces, 0);
    let core = Core::start(config(film.root.path())).await.unwrap();
    import_paused(&core, &film.dir()).await;
    assert_eq!(film.take_over(&core).await.taken_over, 1);
    let now = film.checked(&core).await;
    assert!(close(now, 1.0), "{now}");
    core.shutdown().await.unwrap();
}

/// With none of its files to be found (a disk that isn't mounted), moving everything over
/// leaves a torrent waiting and says so, rather than start from nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_without_its_files_keeps_waiting() {
    let film = Film::new();
    let save = film.folder("torrents");
    film.write(&save.join("film.bin"), film.pieces);
    film.save(&save, "film.bin", film.pieces, 0);
    let core = Core::start(config(film.root.path())).await.unwrap();
    import_paused(&core, &film.dir()).await;
    std::fs::rename(&save, film.root.path().join("away")).unwrap();
    let report = film.take_over(&core).await;
    assert_eq!(report.taken_over, 0, "{report:?}");
    assert!(
        report.skipped[0]
            .reason
            .to_string()
            .contains("none of its files"),
        "{report:?}"
    );
    let waiting = || core.store().get(&film.key()).unwrap();
    assert!(waiting().waiting_in.is_some());
    assert_eq!(waiting().state, TorrentState::Paused);

    // Back again.
    std::fs::remove_dir_all(&save).ok();
    std::fs::rename(film.root.path().join("away"), &save).unwrap();
    assert_eq!(film.take_over(&core).await.taken_over, 1);
    until("seeding", || waiting().state == TorrentState::Seeding).await;
    core.shutdown().await.unwrap();
}

/// A magnet link whose metadata the other client got since the import is that torrent here,
/// with what it has of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_with_metadata_since_becomes_its_torrent() {
    let film = Film::new();
    let save = film.folder("torrents");
    film.save(&save, "film.bin", 0, 0);
    let backup = film.dir().join("BT_backup");
    std::fs::remove_file(backup.join(format!("{}.torrent", film.id))).unwrap();
    let hash: Vec<u8> = (0..20)
        .map(|i| u8::from_str_radix(&film.id[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let resume = OwnedValue::dict()
        .insert("save_path", save.to_string_lossy().as_ref())
        .insert("info-hash", hash)
        .insert("qBt-category", "films")
        .insert("auto_managed", 1i64)
        .insert("paused", 0i64);
    std::fs::write(
        backup.join(format!("{}.fastresume", film.id)),
        resume.to_bytes(),
    )
    .unwrap();
    let core = Core::start(config(film.root.path())).await.unwrap();
    let report = import_paused(&core, &film.dir()).await;
    assert_eq!(report.imported.len(), 1, "{report:?}");
    let summary = || core.store().get(&film.key()).unwrap();
    assert_eq!(summary().size, 0, "no metadata yet");

    film.write(&save.join("film.bin"), 6);
    film.save(&save, "film.bin", 4, 6 * PIECE);
    let report = film.take_over(&core).await;
    assert_eq!(report.taken_over, 1, "{report:?}");
    let now = film.checked(&core).await;
    assert!(close(now, 0.6), "{now}");
    assert_eq!(summary().label.as_deref(), Some("films"));
    assert_eq!(summary().waiting_in, None);
    core.shutdown().await.unwrap();
}

/// `a.bin` shares its last piece with `b.bin`, which was skipped there: qBittorrent keeps
/// that part of it in a file of its own. The torrent comes over complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_file_costs_no_piece() {
    let root = tempfile::tempdir().unwrap();
    let save = root.path().join("torrents");
    let (dir, id) = qbittorrent(root.path(), &save);
    let resume = dir.join("BT_backup").join(format!("{id}.fastresume"));
    let theirs = std::fs::read(&resume).unwrap();
    let theirs = apitorrent_bencode::decode(&theirs)
        .unwrap()
        .to_owned_value();
    let theirs = theirs
        .insert(
            "file_priority",
            vec![OwnedValue::from(1i64), OwnedValue::from(0i64)],
        )
        .insert("pieces", vec![1u8, 1, 1, 0, 0]);
    std::fs::write(&resume, theirs.to_bytes()).unwrap();
    std::fs::remove_file(save.join("Show/b.bin.!qB")).unwrap();
    // One slot, for piece 2: 32,768 to 49,152, of which `b.bin` has all from 40,000.
    let mut parts: Vec<u8> = [5u32, 16 * 1024, !0, !0, 0, !0, !0]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    parts.resize(1024 + 40_000 - 32_768, 0);
    parts.extend(&data(30_000, 2)[..49_152 - 40_000]);
    let theirs = save.join(format!(".{id}.parts"));
    std::fs::write(&theirs, &parts).unwrap();

    let core = Core::start(config(root.path())).await.unwrap();
    let report = import_paused(&core, &dir).await;
    assert_eq!(report.imported, ["Show"], "{report:?}");
    let key = Key::new(DEFAULT_SPACE, id);
    core.resume(&key).await.unwrap();
    until("seeding", || {
        core.store().get(&key).unwrap().state == TorrentState::Seeding
    })
    .await;
    assert_eq!(std::fs::read(&theirs).unwrap(), parts, "left as it was");
    assert!(!save.join("Show/b.bin").exists());
    core.shutdown().await.unwrap();
}

/// Files of a client that torrents were imported from aren't leftovers, also those of a torrent
/// that isn't here, and also under another folder name. When what it has can't be read, nothing
/// is listed at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_clients_files_are_not_leftovers() {
    use apitorrent_types::leftovers::LeftoversState;
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let save = cfg.download_dir.clone();
    with_torrent(root.path(), &save, "Show", true);
    let (dir, film) = with_torrent(root.path(), &save, "Film", true);
    let core = Core::start(cfg.clone()).await.unwrap();
    import_paused(&core, &dir).await;
    core.remove(&Key::new(DEFAULT_SPACE, film), false)
        .await
        .unwrap();
    std::fs::write(save.join("old"), b"old").unwrap();
    // As a container would see it: the folder has another name there.
    std::fs::create_dir_all(save.join("moved")).unwrap();
    std::fs::rename(save.join("Film/a.bin"), save.join("moved/a.bin")).unwrap();
    let l = core.find_leftovers_now(Duration::ZERO).await;
    let names: Vec<&str> = l.files.iter().map(|f| &*f.path).collect();
    assert_eq!(names, [save.join("old").to_string_lossy()], "{l:?}");

    let state = dir.join("BT_backup");
    std::fs::rename(&state, dir.join("away")).unwrap();
    std::fs::write(&state, b"not a folder").unwrap();
    let l = core.find_leftovers_now(Duration::ZERO).await;
    assert_eq!(l.state, LeftoversState::Failed, "{l:?}");
    assert!(l.files.is_empty());
    core.shutdown().await.unwrap();
}

/// Follow `dir` into the default space, leaving `leave_out` out.
async fn follow(core: &Core, dir: &Path, take_over: bool, leave_out: &[&str]) -> i64 {
    core.set_follow_pace(apitorrent_core::following::Pace {
        look: Duration::from_millis(50),
        retry: Duration::from_millis(50),
    });
    let req = apitorrent_types::following::FollowRequest {
        client: ClientKind::Qbittorrent,
        config_dir: dir.to_string_lossy().into_owned(),
        path_map: Vec::new(),
        options: apitorrent_types::ImportOptions::default(),
        take_over,
        leave_out: leave_out.iter().map(|&s| s.to_owned()).collect(),
    };
    core.follow(DEFAULT_SPACE, req).await.unwrap().id
}

/// Wait until the client was looked at a few more times.
async fn looked_at(core: &Core) {
    for _ in 0..4 {
        let at = || async { core.followed(DEFAULT_SPACE).await.unwrap()[0].last_checked };
        let before = at().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while at().await == before {
            assert!(tokio::time::Instant::now() < deadline, "it isn't looked at");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// What a followed client gets comes in and waits there. What was left out, or removed here,
/// stays out, across a restart too, and nothing comes in once it isn't followed any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_followed_clients_new_torrents_come_in() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let save = root.path().join("torrents");
    let add = |name| with_torrent(root.path(), &save, name, true);
    let (dir, first) = add("first");
    let left_out = add("left out").1;
    let has = |core: &Core, id: &str| core.store().get(&Key::new(DEFAULT_SPACE, id)).is_some();

    let core = Core::start(cfg.clone()).await.unwrap();
    follow(&core, &dir, false, &[&left_out.to_uppercase()]).await;
    until("the one that wasn't left out", || has(&core, &first)).await;
    let second = add("second").1;
    until("a new one", || has(&core, &second)).await;
    let t = core.store().get(&Key::new(DEFAULT_SPACE, &second)).unwrap();
    assert_eq!(t.state, TorrentState::Paused);
    assert!(t.waiting_in.is_some(), "it still runs there");
    core.remove(&Key::new(DEFAULT_SPACE, &second), false)
        .await
        .unwrap();
    looked_at(&core).await;
    assert!(!has(&core, &second), "it was removed here");
    assert!(!has(&core, &left_out));
    let seen = core.followed(DEFAULT_SPACE).await.unwrap().remove(0);
    assert_eq!((seen.imported, &seen.problem), (2, &None), "{seen:?}");
    assert!(seen.waiting.is_empty(), "{seen:?}");
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(cfg).await.unwrap();
    let id = follow(&core, &dir, false, &[]).await;
    assert_eq!(id, seen.id, "the same installation is followed once");
    looked_at(&core).await;
    assert!(!has(&core, &second) && !has(&core, &left_out));
    core.unfollow(DEFAULT_SPACE, id).await.unwrap();
    let third = add("third").1;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!has(&core, &third), "it isn't followed any more");
    assert!(core.unfollow(DEFAULT_SPACE, id).await.is_err());
    core.shutdown().await.unwrap();
}

/// Taking over what comes in leaves the space's other imports waiting, and a torrent stopped
/// there stays stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_followed_clients_new_torrents_are_taken_over() {
    let root = tempfile::tempdir().unwrap();
    let save = root.path().join("torrents");
    let add = |name, runs| with_torrent(root.path(), &save, name, runs);
    let (dir, before) = add("before", true);
    let core = Core::start(config(root.path())).await.unwrap();
    import_paused(&core, &dir).await;
    let get = |id: &str| core.store().get(&Key::new(DEFAULT_SPACE, id));

    let id = follow(&core, &dir, true, &[]).await;
    let (running, stopped) = (add("running", true).1, add("stopped", false).1);
    until("seeding", || {
        get(&running).is_some_and(|t| t.state == TorrentState::Seeding)
    })
    .await;
    until("the stopped one", || {
        get(&stopped).is_some_and(|t| t.waiting_in.is_none())
    })
    .await;
    assert_eq!(get(&stopped).unwrap().state, TorrentState::Paused);
    assert!(get(&before).unwrap().waiting_in.is_some(), "not touched");

    core.set_follow_take_over(DEFAULT_SPACE, id, false)
        .await
        .unwrap();
    let waits = add("waits", true).1;
    until("one that waits", || get(&waits).is_some()).await;
    looked_at(&core).await;
    assert!(get(&waits).unwrap().waiting_in.is_some());
    core.shutdown().await.unwrap();
}

/// A torrent that can't be read or imported yet is reported, and comes in once it can. A
/// client's folder that is gone is a problem that passes too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_followed_client_is_tried_again() {
    let root = tempfile::tempdir().unwrap();
    let save = root.path().join("torrents");
    let (dir, id) = qbittorrent(root.path(), &save);
    let file = dir.join("BT_backup").join(format!("{id}.torrent"));
    let whole = std::fs::read(&file).unwrap();
    std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    follow(&core, &dir, false, &[]).await;
    looked_at(&core).await;
    let seen = core.followed(DEFAULT_SPACE).await.unwrap().remove(0);
    assert_eq!((seen.warnings.len(), seen.imported), (1, 0), "{seen:?}");

    // Whole, but saved where the space may not.
    let roots = |root: PathBuf| {
        let space = core.space(DEFAULT_SPACE).unwrap();
        let mut settings = space.settings.clone();
        settings.storage_roots = vec![root.to_string_lossy().into_owned()];
        let (name, description) = (space.name.clone(), space.description.clone());
        apitorrent_types::spaces::UpdateSpaceRequest {
            name,
            description,
            settings,
        }
    };
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    core.update_space(DEFAULT_SPACE, roots(elsewhere))
        .await
        .unwrap();
    std::fs::write(&file, &whole).unwrap();
    looked_at(&core).await;
    let seen = core.followed(DEFAULT_SPACE).await.unwrap().remove(0);
    assert_eq!((seen.waiting.len(), seen.imported), (1, 0), "{seen:?}");
    assert_eq!(seen.waiting[0].name, "Show");
    assert!(seen.warnings.is_empty(), "{seen:?}");

    let away = root.path().join("away");
    std::fs::rename(&dir, &away).unwrap();
    looked_at(&core).await;
    let seen = core.followed(DEFAULT_SPACE).await.unwrap().remove(0);
    assert!(seen.problem.is_some(), "{seen:?}");
    std::fs::rename(&away, &dir).unwrap();
    core.update_space(DEFAULT_SPACE, roots(root.path().to_path_buf()))
        .await
        .unwrap();
    until("the one that may come in now", || {
        core.store().get(&Key::new(DEFAULT_SPACE, &id)).is_some()
    })
    .await;
    looked_at(&core).await;
    let seen = core.followed(DEFAULT_SPACE).await.unwrap().remove(0);
    assert!(
        seen.problem.is_none() && seen.waiting.is_empty(),
        "{seen:?}"
    );
    core.shutdown().await.unwrap();
}
