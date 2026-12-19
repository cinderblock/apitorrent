//! Renaming a torrent, its files, and its folders: it goes on seeding under the new names,
//! nothing that isn't its own is touched, and a stop halfway loses nothing.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_engine::moves::Mark;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::files::{MoveCompleted, MoveWhen};
use apitorrent_types::spaces::{CreateSpaceRequest, DEFAULT_SPACE, SpaceSettings};
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentDetail, TorrentState, TorrentSummary};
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

fn request(files: &[(&str, Vec<u8>)]) -> AddTorrentRequest {
    let mut b = TorrentBuilder::new("Show", Version::V1).piece_length(16 * 1024);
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

async fn wait_for(
    core: &Core,
    key: &Key,
    what: &str,
    ok: impl Fn(&TorrentSummary, &TorrentDetail) -> bool,
) -> TorrentDetail {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(key).unwrap();
        let d = core.detail(key).await.unwrap();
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

/// Start a server that seeds the torrent from its download folder.
async fn seeding(cfg: &CoreConfig) -> (Core, String) {
    let files = show();
    for (path, bytes) in &files {
        write(&cfg.download_dir.join(path), bytes);
    }
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core.add(DEFAULT_SPACE, request(&files)).await.unwrap();
    seeds(&core, &id).await;
    (core, id)
}

async fn seeds(core: &Core, id: &str) -> TorrentDetail {
    let d = wait_for(core, &k(id), "it to seed", |s, _| {
        s.state == TorrentState::Seeding
    })
    .await;
    assert_eq!(d.summary.pieces_have, d.summary.pieces_total);
    assert_eq!(d.summary.downloaded, 0);
    d
}

fn paths(d: &TorrentDetail) -> Vec<&str> {
    d.files.iter().map(|f| f.path.as_str()).collect()
}

/// The torrent's files are at these paths below `dir`, with their bytes.
fn assert_at(dir: &Path, names: [&str; 3]) {
    for ((_, bytes), name) in show().iter().zip(names) {
        let at = dir.join(name);
        match std::fs::read(&at) {
            Ok(read) => assert!(read == *bytes, "{name}: other bytes"),
            Err(e) => panic!("{name}: {e}; there are {:?}", tree(dir)),
        }
    }
}

/// Every file and folder below `dir`.
fn tree(dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        all.push(path.to_string_lossy().into_owned());
        all.extend(tree(&path));
    }
    all
}

fn under_way(cfg: &CoreConfig) -> i64 {
    rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db"))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM file_moves", [], |r| r.get(0))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_names_are_used_everywhere_while_it_seeds() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let dir = cfg.download_dir.clone();
    write(&dir.join("Show/theirs.txt"), b"theirs");
    let magnet = core.detail(&k(&id)).await.unwrap().magnet;

    core.rename_path(&k(&id), A, "Show/one.mkv").await.unwrap();
    assert_at(&dir, ["Show/one.mkv", C, NFO]);
    assert!(!dir.join(A).exists());

    core.rename_path(&k(&id), "Show", "Film").await.unwrap();
    let now = ["Film/one.mkv", "Film/extras/c.jpg", "Film/info.nfo"];
    assert_at(&dir, now);
    let left: Vec<_> = std::fs::read_dir(dir.join("Show"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["theirs.txt"], "only what isn't the torrent's");

    core.rename_path(&k(&id), "Film/extras/c.jpg", "Film/cover.jpg")
        .await
        .unwrap();
    assert!(!dir.join("Film/extras").exists(), "emptied folders go");
    core.rename_path(&k(&id), "Film/one.mkv", "Film/Video/ONE.mkv")
        .await
        .unwrap();
    core.rename_path(&k(&id), "Film/Video/ONE.mkv", "Film/Video/One.mkv")
        .await
        .unwrap();
    let now = ["Film/Video/One.mkv", "Film/cover.jpg", "Film/info.nfo"];
    assert_at(&dir, now);

    core.rename_torrent(&k(&id), Some("  My film "))
        .await
        .unwrap();
    let d = seeds(&core, &id).await;
    assert_eq!(d.summary.name, "My film");
    assert_eq!(d.summary.root.as_deref(), Some("Film"), "where it is");
    assert_eq!(d.original_name.as_deref(), Some("Show"));
    assert_eq!(d.magnet, magnet, "others see the torrent's own name");
    assert_eq!(paths(&d), now);
    let own: Vec<_> = d.files.iter().map(|f| f.original_path.as_deref()).collect();
    assert_eq!(own, [Some(A), Some(C), Some(NFO)]);

    // A recheck reads the new names.
    core.recheck(&k(&id)).await.unwrap();
    wait_for(&core, &k(&id), "the recheck", |s, _| {
        s.state == TorrentState::Checking || s.pieces_have == s.pieces_total
    })
    .await;
    seeds(&core, &id).await;

    // So does a move, and the next start.
    let new = dir.join("new");
    core.move_storage(&k(&id), new.to_str().unwrap())
        .await
        .unwrap();
    wait_for(&core, &k(&id), "the move", |s, _| {
        Path::new(&s.save_path) == new && s.state == TorrentState::Seeding
    })
    .await;
    assert_at(&new, now);
    core.shutdown().await.unwrap();
    drop(core);
    assert_eq!(under_way(&cfg), 0);
    let core = Core::start(cfg.clone()).await.unwrap();
    let d = seeds(&core, &id).await;
    assert_eq!(d.summary.name, "My film");
    assert_eq!(paths(&d), now);

    // Back to its own names.
    core.rename_torrent(&k(&id), None).await.unwrap();
    core.rename_path(&k(&id), now[0], A).await.unwrap();
    core.rename_path(&k(&id), now[1], C).await.unwrap();
    core.rename_path(&k(&id), now[2], NFO).await.unwrap();
    let d = seeds(&core, &id).await;
    assert_eq!(d.summary.name, "Show");
    assert_eq!(d.summary.root, None);
    assert_eq!(d.original_name, None);
    assert!(d.files.iter().all(|f| f.original_path.is_none()));
    assert_at(&new, [A, C, NFO]);
    core.remove(&k(&id), true).await.unwrap();
    assert!(!new.join("Show").exists(), "removed under its names");
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn taken_and_bad_names_change_nothing() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let dir = cfg.download_dir.clone();
    write(&dir.join("Show/theirs.mkv"), b"theirs");
    write(&dir.join("Other/extras/c.jpg"), b"theirs");
    // Another torrent with nothing on disk yet.
    let other = TorrentBuilder::new("Later", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["x.bin"], data(5000, 9)))
        .build()
        .unwrap();
    core.add(
        DEFAULT_SPACE,
        AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(other),
        }),
    )
    .await
    .unwrap();

    for (from, to, why) in [
        (A, "Show/theirs.mkv", "already exists"),
        (A, NFO, "already has a file or folder"),
        ("Show", "Other", "already a file or folder"),
        (A, "Later/X.bin", "another torrent"),
        (A, "Show/theirs.mkv/a.mkv", ""),
        (A, "../a.mkv", "leads to another folder"),
        (A, "/a.mkv", "empty"),
        (A, "C:/a.mkv", "Windows"),
        (A, "Show\\a", "Windows"),
        (A, "Show/aux.mkv", "Windows"),
        (A, "Show/a.", "Windows"),
        ("Show/b.mkv", "Show/c.mkv", "no file or folder"),
    ] {
        let e = core.rename_path(&k(&id), from, to).await.unwrap_err();
        assert!(e.to_string().contains(why), "{from} to {to}: {e}");
    }
    assert!(
        core.rename_torrent(&k(&id), Some("a\nb")).await.is_err(),
        "control characters"
    );
    let d = seeds(&core, &id).await;
    assert_eq!(paths(&d), [A, C, NFO]);
    assert_at(&dir, [A, C, NFO]);
    assert_eq!(
        std::fs::read(dir.join("Show/theirs.mkv")).unwrap(),
        b"theirs"
    );
    assert_eq!(
        std::fs::read(dir.join("Other/extras/c.jpg")).unwrap(),
        b"theirs"
    );
    core.shutdown().await.unwrap();
    drop(core);
    assert_eq!(under_way(&cfg), 0);
}

/// Keep a file from being renamed while the result is held.
#[cfg(windows)]
fn pin(path: &Path) -> impl Drop + use<> {
    use std::os::windows::fs::OpenOptionsExt;
    struct Pin(#[allow(dead_code)] std::fs::File);
    impl Drop for Pin {
        fn drop(&mut self) {}
    }
    // Reading and writing is shared, deleting isn't.
    Pin(std::fs::File::options()
        .read(true)
        .share_mode(3)
        .open(path)
        .unwrap())
}

#[cfg(unix)]
fn pin(path: &Path) -> impl Drop + use<> {
    use std::os::unix::fs::PermissionsExt;
    struct Pin(std::path::PathBuf);
    impl Drop for Pin {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let dir = path.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    Pin(dir)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_fails_halfway_is_undone() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let dir = cfg.download_dir.clone();
    let pinned = pin(&dir.join(C));
    if std::fs::write(dir.join("Show/extras/probe"), b"").is_ok() && cfg!(unix) {
        return; // Root may do anything.
    }
    let e = core
        .rename_path(&k(&id), "Show", "Film")
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("nothing changed"), "{e}");
    assert_at(&dir, [A, C, NFO]);
    assert!(!dir.join("Film").exists());
    assert_eq!(paths(&seeds(&core, &id).await), [A, C, NFO]);
    drop(pinned);
    core.rename_path(&k(&id), "Show", "Film").await.unwrap();
    assert_at(&dir, ["Film/a.mkv", "Film/extras/c.jpg", "Film/info.nfo"]);
    core.shutdown().await.unwrap();
}

/// A server that died at each point of a rename: the next start finishes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_cut_short_is_finished_after_the_next_start() {
    let after = ["Film/a.mkv", "Film/extras/c.jpg", "Film/info.nfo"];
    for done in 0..=3 {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        core.shutdown().await.unwrap();
        drop(core);
        let dir = cfg.download_dir.clone();
        let moves: Vec<_> = [A, C, NFO]
            .iter()
            .zip(after)
            .enumerate()
            .map(|(i, (from, to))| {
                json!({
                    "file": i,
                    "from": dir.join(from),
                    "to": dir.join(to),
                    "place": "home",
                    "name": to.split('/').collect::<Vec<_>>(),
                    "mark": Mark::of(&dir.join(from)).unwrap(),
                })
            })
            .collect();
        let names: Vec<Vec<&str>> = [A, C, NFO].iter().map(|p| p.split('/').collect()).collect();
        {
            let db = rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db")).unwrap();
            db.execute(
                "UPDATE torrents SET file_paths = ?1",
                [json!(names).to_string()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO file_moves (space_id, torrent, record) VALUES (?1, ?2, ?3)",
                rusqlite::params![DEFAULT_SPACE, id, json!({"files": moves}).to_string()],
            )
            .unwrap();
        }
        for (from, to) in [A, C, NFO].iter().zip(after).take(done) {
            let to = dir.join(to);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::rename(dir.join(from), to).unwrap();
        }
        let core = Core::start(cfg.clone()).await.unwrap();
        let d = wait_for(&core, &k(&id), "the rest", |s, _| {
            s.state == TorrentState::Seeding && !dir.join("Show").exists()
        })
        .await;
        assert_eq!(paths(&d), after, "{done}");
        assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{done}");
        assert_at(&dir, after);
        core.shutdown().await.unwrap();
        drop(core);
        assert_eq!(under_way(&cfg), 0, "{done}");
    }
}

const CHILD: &str = "APITORRENT_TEST_RENAME";

/// Not a test of its own: the server [`killed_while_renaming`] kills.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_that_renames() {
    let Ok(args) = std::env::var(CHILD) else {
        return;
    };
    let [root, id]: [String; 2] = serde_json::from_str(&args).unwrap();
    let core = Core::start(config(Path::new(&root))).await.unwrap();
    println!("\nrenaming");
    loop {
        for (from, to) in [("Show", "Film"), ("Film", "Show")] {
            core.rename_path(&k(&id), from, to).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_while_renaming() {
    for after in [1u64, 8, 15, 22, 35, 50, 75, 110] {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let (core, id) = seeding(&cfg).await;
        core.shutdown().await.unwrap();
        drop(core);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_that_renames", "--nocapture"])
            .env(CHILD, json!([root.path(), id]).to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|l| l.unwrap() == "renaming"), "it got that far");
        std::thread::sleep(Duration::from_millis(after));
        child.kill().unwrap();
        child.wait().unwrap();

        let dir = cfg.download_dir.clone();
        let core = Core::start(cfg.clone()).await.unwrap();
        // Killed before the first file, all of them are under the old name at first.
        let d = wait_for(&core, &k(&id), "its files under its names", |s, d| {
            let (now, before) = if d.files[0].path.starts_with("Show/") {
                ("Show", "Film")
            } else {
                ("Film", "Show")
            };
            s.state == TorrentState::Seeding && dir.join(now).exists() && !dir.join(before).exists()
        })
        .await;
        assert_eq!(d.summary.pieces_have, d.summary.pieces_total, "{after} ms");
        assert_eq!(d.summary.downloaded, 0, "{after} ms");
        let now = paths(&d);
        assert_at(&dir, [now[0], now[1], now[2]]);
        core.shutdown().await.unwrap();
    }
}

/// Files that moved when they completed are renamed where they are, and stay there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moved_files_are_renamed_where_they_are() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let public = cfg.download_dir.join("public");
    core.set_move_completed(
        &k(&id),
        Some(MoveCompleted {
            enabled: true,
            to: public.to_string_lossy().into_owned(),
            when: MoveWhen::EachFile,
            rules: Vec::new(),
        }),
    )
    .await
    .unwrap();
    wait_for(&core, &k(&id), "the moves", |_, d| {
        d.files.iter().all(|f| f.moved_to.is_some())
    })
    .await;
    core.rename_path(&k(&id), "Show", "Film").await.unwrap();
    let now = ["Film/a.mkv", "Film/extras/c.jpg", "Film/info.nfo"];
    assert_at(&public, now);
    assert!(!public.join("Show").exists());
    let d = seeds(&core, &id).await;
    assert_eq!(paths(&d), now);
    assert_eq!(
        d.files[0].moved_to.as_deref().map(Path::new),
        Some(public.join(now[0]).as_path())
    );
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    seeds(&core, &id).await;
    assert_at(&public, now);
    core.shutdown().await.unwrap();
}

/// The same torrent in two spaces: each has its own names for its own files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_space_has_its_own_names() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let (core, id) = seeding(&cfg).await;
    let theirs = cfg.download_dir.join("theirs");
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
    core.add(space.id, request(&show())).await.unwrap();
    let key = Key::new(space.id, id.as_str());
    wait_for(&core, &key, "its files", |_, _| {
        [A, C, NFO].iter().all(|p| theirs.join(p).exists())
    })
    .await;

    core.rename_path(&key, "Show", "Film").await.unwrap();
    core.rename_torrent(&key, Some("Ours")).await.unwrap();
    let now = ["Film/a.mkv", "Film/extras/c.jpg", "Film/info.nfo"];
    assert_at(&theirs, now);
    assert!(!theirs.join("Show").exists());
    assert_at(&cfg.download_dir, [A, C, NFO]);
    let d = core.detail(&key).await.unwrap();
    assert_eq!((paths(&d), &*d.summary.name), (now.to_vec(), "Ours"));
    let d = seeds(&core, &id).await;
    assert_eq!((paths(&d), &*d.summary.name), (vec![A, C, NFO], "Show"));

    // The first space's names are its own too.
    core.rename_path(&k(&id), A, "Show/b.mkv").await.unwrap();
    assert_at(&theirs, now);
    assert_at(&cfg.download_dir, ["Show/b.mkv", C, NFO]);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_link_can_have_a_name_before_its_metadata() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=own";
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::Magnet { uri: uri.into() }),
        )
        .await
        .unwrap();
    core.rename_torrent(&k(&id), Some("Mine")).await.unwrap();
    assert!(core.rename_path(&k(&id), "a", "b").await.is_err());
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(d.summary.name, "Mine");
    assert_eq!(d.original_name.as_deref(), Some("own"));
    core.rename_torrent(&k(&id), Some(" ")).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!((&*d.summary.name, d.original_name), ("own", None));
    core.shutdown().await.unwrap();
}
