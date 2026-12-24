//! Backing up a running server and restoring it: what was there comes back, what is here stays,
//! and no file is written, moved, or deleted, whatever the backup says.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use apitorrent_core::backup::BackupSources;
use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::automation::RuleSpec;
use apitorrent_types::backup::{
    BackupSettings, FolderMapping, MakeBackupRequest, PreviewRestoreRequest, RestorePreview,
    RestoreRequest, RestoreStatus, UnlockBackupRequest,
};
use apitorrent_types::network::{NetworkChoice, NetworkSettings, SpaceNetworks};
use apitorrent_types::spaces::{
    CreateSpaceRequest, DEFAULT_SPACE, SpaceSettings, UpdateSpaceRequest,
};
use apitorrent_types::{
    AddSource, AddTorrentRequest, ReplacePasskeyRequest, RootMarker, TorrentLimits, TorrentState,
    TorrentSummary,
};
use base64::Engine as _;
use serde_json::json;

/// A server with its own data directory, whose files are in `root/downloads`.
fn config(root: &Path, name: &str) -> CoreConfig {
    CoreConfig {
        data_dir: root.join(name),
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

/// Two files, of the torrent `name`.
fn files(name: &str) -> Vec<(String, Vec<u8>)> {
    let seed = name.bytes().fold(0u8, u8::wrapping_add) % 200;
    vec![
        (format!("{name}/a.mkv"), data(100_000, seed)),
        (format!("{name}/extras/b.jpg"), data(40_000, seed + 1)),
    ]
}

fn request(name: &str) -> AddTorrentRequest {
    let mut b = TorrentBuilder::new(name, Version::V1).piece_length(16 * 1024);
    for (path, bytes) in files(name) {
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        b = b.file(FileSource::from_bytes(&parts, bytes));
    }
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(b.build().unwrap()),
    })
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Set when a file was last written to an hour ago: long before any backup.
fn age(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(3600);
    let f = File::options().write(true).open(path).unwrap();
    f.set_modified(old).unwrap();
}

/// Put the files of `name` in `dir`.
fn put(dir: &Path, name: &str) {
    for (path, bytes) in files(name) {
        let at = dir.join(path);
        write(&at, &bytes);
        age(&at);
    }
}

async fn until(core: &Core, key: &Key, what: &str, f: impl Fn(&TorrentSummary) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let s = core.store().get(key).unwrap();
        if f(&s) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "not {what}: {s:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn seeds(core: &Core, key: &Key) {
    until(core, key, "seeding", |s| s.state == TorrentState::Seeding).await;
    let s = core.store().get(key).unwrap();
    assert_eq!((s.pieces_have, s.downloaded), (s.pieces_total, 0));
}

async fn appears(path: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Put the files of `name` in the download folder, and seed them.
async fn seed(core: &Core, cfg: &CoreConfig, name: &str) -> Key {
    put(&cfg.download_dir, name);
    let key = k(&core.add(DEFAULT_SPACE, request(name)).await.unwrap());
    seeds(core, &key).await;
    key
}

/// Every file and link below `dir`: its bytes, and when it was last written to.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                walk(&e.path(), out);
            } else if e.file_name() != RootMarker::FILE_NAME {
                let is = if m.is_symlink() {
                    let to = std::fs::read_link(e.path()).unwrap();
                    format!("-> {}", to.display()).into_bytes()
                } else {
                    std::fs::read(e.path()).unwrap()
                };
                out.insert(e.path(), (is, m.modified().unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// Nothing was written, moved, or deleted.
#[track_caller]
fn assert_same(
    now: &BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
    before: &BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
) {
    let differ: Vec<_> = now
        .keys()
        .chain(before.keys())
        .filter(|p| now.get(*p) != before.get(*p))
        .map(|p| {
            let of = |t: &BTreeMap<PathBuf, (Vec<u8>, SystemTime)>| {
                t.get(p).map(|(bytes, at)| (bytes.len(), *at))
            };
            (p, of(now), of(before))
        })
        .collect();
    assert!(differ.is_empty(), "{differ:?}");
}

/// Make a backup, and open it.
async fn back_up(core: &Core) -> File {
    let made = core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    core.open_backup(&made.name).await.unwrap()
}

fn all(preview: &RestorePreview) -> RestoreRequest {
    RestoreRequest {
        token: preview.token.clone(),
        folders: Vec::new(),
        torrents: true,
        paused: false,
        settings: false,
        rules: false,
        users: false,
        plugin_settings: false,
    }
}

async fn restore(core: &Core, req: RestoreRequest) -> RestoreStatus {
    core.restore_backup(req).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let st = core.backups().await.restore.unwrap();
        if !st.running {
            return st;
        }
        assert!(tokio::time::Instant::now() < deadline, "{st:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The parts of a backup: its description, and its database in a file of its own.
fn unpack(mut backup: File, dir: &Path) -> (String, PathBuf) {
    let mut zip = zip::ZipArchive::new(&mut backup).unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    let db = dir.join("unpacked.db");
    let mut from = zip.by_name("apitorrent.db").unwrap();
    std::io::copy(&mut from, &mut File::create(&db).unwrap()).unwrap();
    (manifest, db)
}

/// The same backup after someone changed its database.
fn tampered(backup: &File, dir: &Path, sql: &str) -> File {
    let (manifest, db) = unpack(backup.try_clone().unwrap(), dir);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
        .unwrap();
    let mut about: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    about["databaseBytes"] = std::fs::metadata(&db).unwrap().len().into();
    let mut zip = zip::ZipWriter::new(tempfile::tempfile().unwrap());
    let o = zip::write::SimpleFileOptions::default();
    zip.start_file("manifest.json", o).unwrap();
    zip.write_all(about.to_string().as_bytes()).unwrap();
    zip.start_file("apitorrent.db", o).unwrap();
    zip.write_all(&std::fs::read(&db).unwrap()).unwrap();
    zip.finish().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_server_gets_everything_back() {
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    let one = seed(&core, &old, "One").await;
    let limits = TorrentLimits {
        upload_rate: 5000,
        max_connections: Some(7),
        ..TorrentLimits::default()
    };
    core.set_label(&one, Some("films".into())).await.unwrap();
    core.set_torrent_limits(&one, limits).await.unwrap();
    // Another space, with the same torrent, one that is paused, and a magnet link.
    let films = CreateSpaceRequest {
        slug: "films".into(),
        name: "Films".into(),
        description: "for films".into(),
        settings: SpaceSettings {
            upload_rate: 1234,
            ..SpaceSettings::default()
        },
    };
    let films = core.create_space(films).await.unwrap();
    let mut same = request("One");
    same.tags = vec!["x".into(), "y".into()];
    core.add(films.id, same).await.unwrap();
    let mut two = request("Two");
    two.paused = true;
    let two = core.add(films.id, two).await.unwrap();
    let uri = format!("magnet:?xt=urn:btih:{}&dn=Nowhere", "c".repeat(40));
    let magnet = AddTorrentRequest::new(AddSource::Magnet { uri });
    let magnet = core.add(films.id, magnet).await.unwrap();
    let mut settings = core.settings();
    settings.queue.max_active_seeds = 77;
    settings.proxy.password = Some("hunter2".into());
    core.set_settings(settings.clone()).await.unwrap();
    seeds(&core, &Key::new(films.id, &*one.id)).await;
    // The space gets its own links to the files a moment later.
    for (path, _) in files("One") {
        appears(&old.download_dir.join("films").join(path)).await;
    }

    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);
    let before = tree(&old.download_dir);

    let new = config(root.path(), "new");
    let core = Core::start(new.clone()).await.unwrap();
    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!(
        (preview.torrents, preview.to_add, preview.here),
        (4, 4, 0),
        "{preview:?}"
    );
    assert_eq!((preview.skipped_total, preview.without_files), (0, 0));
    assert_eq!(preview.folders.len(), 1);
    assert!(preview.folders[0].exists);
    let space = preview.spaces.iter().find(|s| s.slug == "films").unwrap();
    assert_eq!((space.exists, space.to_add), (false, 3));
    assert!(preview.settings.contains(&"queue".to_owned()));
    // Looking changed nothing.
    assert!(core.list(None).is_empty());
    assert_eq!(core.spaces().len(), 1);

    let mut req = all(&preview);
    req.settings = true;
    let st = restore(&core, req).await;
    assert_eq!((st.added, st.done, st.total), (4, 4, 4), "{st:?}");
    assert_eq!((st.error, st.settings_restored), (None, true));
    assert_eq!(core.settings().queue.max_active_seeds, 77);
    assert_eq!(core.settings().proxy.password.as_deref(), Some("hunter2"));

    let check = async |core: &Core| {
        let films = core
            .spaces()
            .into_iter()
            .find(|s| s.slug == "films")
            .unwrap();
        assert_eq!((&*films.name, &*films.description), ("Films", "for films"));
        assert_eq!(films.settings.upload_rate, 1234);
        seeds(core, &one).await;
        let s = core.store().get(&one).unwrap();
        assert_eq!(s.label.as_deref(), Some("films"));
        let of = &core.torrent_settings(DEFAULT_SPACE, std::slice::from_ref(&one.id))[0];
        assert_eq!(of.limits.upload_rate, 5000);
        assert_eq!(of.limits.max_connections, Some(7));
        let same = Key::new(films.id, &*one.id);
        seeds(core, &same).await;
        assert_eq!(core.store().get(&same).unwrap().tags, ["x", "y"]);
        let two = core.store().get(&Key::new(films.id, &*two)).unwrap();
        assert_eq!(two.state, TorrentState::Paused);
        let magnet = core.store().get(&Key::new(films.id, &*magnet)).unwrap();
        assert_eq!(magnet.state, TorrentState::Metadata);
        assert_eq!(core.list(None).len(), 4);
    };
    check(&core).await;
    // And after a restart.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(new).await.unwrap();
    check(&core).await;
    core.shutdown().await.unwrap();
    assert_same(&tree(&old.download_dir), &before);
}

/// A server's own choice of network interfaces stays, and the preview says when torrents that
/// were kept to some could use any.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_interfaces_stay() {
    let only = |name: &str| NetworkSettings {
        interfaces: vec![NetworkChoice {
            interface: name.into(),
            ..NetworkChoice::default()
        }],
        ..NetworkSettings::default()
    };
    let films = |own: Option<NetworkSettings>| CreateSpaceRequest {
        slug: "films".into(),
        name: "Films".into(),
        description: String::new(),
        settings: SpaceSettings {
            networks: Some(SpaceNetworks { own }),
            ..SpaceSettings::default()
        },
    };
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    seed(&core, &old, "One").await;
    let space = core.create_space(films(Some(only("vpn-b")))).await.unwrap();
    let mut two = request("Two");
    two.paused = true;
    core.add(space.id, two).await.unwrap();
    let mut settings = core.settings();
    settings.networks = Some(only("vpn-a"));
    core.set_settings(settings).await.unwrap();
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);

    let networks = |core: &Core| {
        let space = core.spaces().into_iter().find(|s| s.slug == "films");
        (
            core.settings().networks.unwrap(),
            space.and_then(|s| s.settings.networks.unwrap().own),
        )
    };
    // A space that is created brings its own.
    let core = Core::start(config(root.path(), "a")).await.unwrap();
    let preview = core
        .read_backup(backup.try_clone().unwrap())
        .await
        .unwrap()
        .preview
        .unwrap();
    assert_eq!(preview.networks, ["vpn-a"]);
    assert!(!preview.settings.contains(&"networks".to_owned()));
    let mut req = all(&preview);
    (req.settings, req.paused) = (true, true);
    let st = restore(&core, req).await;
    assert_eq!((st.added, st.error), (2, None));
    let kept = (NetworkSettings::default(), Some(only("vpn-b")));
    assert_eq!(networks(&core), kept);
    core.shutdown().await.unwrap();

    // One that is here keeps what it has.
    let core = Core::start(config(root.path(), "b")).await.unwrap();
    core.create_space(films(None)).await.unwrap();
    let preview = core
        .read_backup(backup.try_clone().unwrap())
        .await
        .unwrap()
        .preview
        .unwrap();
    let mut named = preview.networks.clone();
    named.sort();
    assert_eq!(named, ["vpn-a", "vpn-b"]);
    // It differs in nothing else.
    let space = preview.spaces.iter().find(|s| s.slug == "films").unwrap();
    assert!(space.exists && !space.differs);
    let mut req = all(&preview);
    (req.settings, req.paused) = (true, true);
    assert_eq!(restore(&core, req).await.error, None);
    assert_eq!(networks(&core), (NetworkSettings::default(), None));
    core.shutdown().await.unwrap();

    // This server's own choice is enough.
    let core = Core::start(config(root.path(), "c")).await.unwrap();
    let mut settings = core.settings();
    settings.networks = Some(only("vpn-c"));
    core.set_settings(settings).await.unwrap();
    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert!(preview.networks.is_empty(), "{:?}", preview.networks);
    core.shutdown().await.unwrap();
}

/// What is here stays as it is, and settings are replaced only if that was asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_here_stays() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let one = seed(&core, &cfg, "One").await;
    let two = seed(&core, &cfg, "Two").await;
    core.set_label(&one, Some("then".into())).await.unwrap();
    let backup = back_up(&core).await;

    // Afterwards one torrent changes, one goes, and one comes.
    core.set_label(&one, Some("now".into())).await.unwrap();
    core.remove(&two, false).await.unwrap();
    let three = seed(&core, &cfg, "Three").await;
    let mut settings = core.settings();
    settings.upload_rate = 4096;
    core.set_settings(settings).await.unwrap();
    let own = CreateSpaceRequest {
        slug: "own".into(),
        name: "Own".into(),
        description: String::new(),
        settings: SpaceSettings::default(),
    };
    core.create_space(own).await.unwrap();
    let before = tree(&cfg.download_dir);

    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!((preview.to_add, preview.here), (1, 1), "{preview:?}");
    assert_eq!(preview.settings, ["uploadRate"]);
    let mut req = all(&preview);
    req.paused = true;
    let st = restore(&core, req).await;
    assert_eq!((st.added, st.settings_restored), (1, false), "{st:?}");
    let label = |key: &Key| core.store().get(key).unwrap().label;
    assert_eq!(label(&one).as_deref(), Some("now"));
    assert_eq!(
        core.store().get(&two).unwrap().state,
        TorrentState::Paused,
        "as asked"
    );
    seeds(&core, &three).await;
    assert_eq!(core.settings().upload_rate, 4096);
    assert_eq!(core.spaces().len(), 2);

    // It was used up. Only the settings, this time.
    let e = core.restore_backup(all(&preview)).unwrap_err();
    assert!(e.to_string().contains("Choose it again"), "{e}");
    let name = core.backups().await.files[0].name.clone();
    let file = core.open_backup(&name).await.unwrap();
    let preview = core.read_backup(file).await.unwrap().preview.unwrap();
    let mut req = all(&preview);
    (req.torrents, req.settings) = (false, true);
    let st = restore(&core, req).await;
    assert_eq!((st.added, st.settings_restored), (0, true), "{st:?}");
    assert_eq!(core.settings().upload_rate, 0);
    assert_eq!(core.spaces().len(), 2, "no space goes");
    assert_eq!(core.list(None).len(), 3, "and no torrent");
    core.shutdown().await.unwrap();
    assert_same(&tree(&cfg.download_dir), &before);
}

/// Files that went away or changed since: the torrent waits, paused, and nothing is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_downloaded_over_changed_files() {
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    let gone = seed(&core, &old, "Gone").await;
    let edited = seed(&core, &old, "Edited").await;
    let short = seed(&core, &old, "Short").await;
    let fine = seed(&core, &old, "Fine").await;
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);

    let dir = &old.download_dir;
    std::fs::remove_file(dir.join("Gone/a.mkv")).unwrap();
    let at = dir.join("Edited/a.mkv");
    std::fs::write(&at, data(100_000, 99)).unwrap();
    let later = SystemTime::now() + Duration::from_secs(3600);
    let f = File::options().write(true).open(&at).unwrap();
    f.set_modified(later).unwrap();
    let at = dir.join("Short/a.mkv");
    std::fs::write(&at, b"a note").unwrap();
    age(&at);
    let before = tree(dir);

    let core = Core::start(config(root.path(), "new")).await.unwrap();
    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!((preview.to_add, preview.without_files), (4, 3));
    let st = restore(&core, all(&preview)).await;
    assert_eq!((st.added, st.without_files), (4, 3), "{st:?}");
    seeds(&core, &fine).await;
    for key in [&gone, &edited, &short] {
        let s = core.store().get(key).unwrap();
        assert_eq!(s.state, TorrentState::Paused, "{s:?}");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.shutdown().await.unwrap();
    assert_same(&tree(dir), &before);
}

/// The files are in another folder now, or on a system with other paths.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_at_another_place() {
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    let one = seed(&core, &old, "One").await;
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);
    let moved = root.path().join("moved");
    std::fs::rename(&old.download_dir, &moved).unwrap();

    let core = Core::start(config(root.path(), "new")).await.unwrap();
    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!((preview.to_add, preview.without_files), (1, 1));
    let from = preview.folders[0].from.clone();
    let look = async |to: &str| {
        let req = PreviewRestoreRequest {
            token: preview.token.clone(),
            folders: vec![FolderMapping {
                from: from.clone(),
                to: to.to_owned(),
            }],
            settings: false,
        };
        core.preview_restore(req).await
    };
    for bad in ["moved", "../moved", &format!("{}/../x", moved.display())] {
        let e = look(bad).await.unwrap_err();
        assert!(matches!(e, CoreError::InvalidRequest(_)), "{e:?}");
    }
    let nowhere = root.path().join("nowhere");
    let p = look(&nowhere.to_string_lossy()).await.unwrap();
    assert_eq!((p.without_files, p.folders[0].exists), (1, false));
    assert!(!nowhere.exists(), "looking makes no folder");
    let p = look(&moved.to_string_lossy()).await.unwrap();
    assert_eq!((p.without_files, p.folders[0].exists), (0, true));

    let mut req = all(&preview);
    req.folders = vec![FolderMapping {
        from,
        to: moved.to_string_lossy().into_owned(),
    }];
    let before = tree(&moved);
    let st = restore(&core, req).await;
    assert_eq!((st.added, st.without_files), (1, 0), "{st:?}");
    seeds(&core, &one).await;
    let s = core.store().get(&one).unwrap();
    assert_eq!(Path::new(&s.save_path), moved);
    core.shutdown().await.unwrap();
    assert_same(&tree(&moved), &before);
}

/// A space's storage roots hold for restored torrents too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn never_outside_the_storage_roots() {
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    let space = |storage: &Path| CreateSpaceRequest {
        slug: "tv".into(),
        name: "TV".into(),
        description: String::new(),
        settings: SpaceSettings {
            storage_roots: vec![storage.to_string_lossy().into_owned()],
            ..SpaceSettings::default()
        },
    };
    let tv = core.create_space(space(&old.download_dir)).await.unwrap();
    put(&old.download_dir, "One");
    core.add(tv.id, request("One")).await.unwrap();
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(config(root.path(), "new")).await.unwrap();
    let only = root.path().join("only");
    core.create_space(space(&only)).await.unwrap();
    let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!((preview.to_add, preview.skipped_total), (0, 1));
    let why = &preview.skipped[0].reason;
    assert!(
        why.contains("outside the storage roots of space tv"),
        "{why}"
    );
    let st = restore(&core, all(&preview)).await;
    assert_eq!((st.added, st.skipped_total), (0, 1), "{st:?}");
    assert!(core.list(None).is_empty());
    core.shutdown().await.unwrap();
}

/// A backup may come from anywhere. One that was changed leads to no file outside a
/// torrent's own folder, and to no torrent under a wrong id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tampered_backup_leads_nowhere() {
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let core = Core::start(old.clone()).await.unwrap();
    let one = seed(&core, &old, "One").await;
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);
    let secret = root.path().join("secret.txt");
    std::fs::write(&secret, data(100_000, 5)).unwrap();
    let before = tree(root.path().join("downloads").as_path());

    let core = Core::start(config(root.path(), "new")).await.unwrap();
    let sql = |set: &str| format!("UPDATE torrents SET {set}");
    let names = |first: &str| {
        let names = serde_json::json!([[first, "secret.txt"], ["One", "extras", "b.jpg"]]);
        sql(&format!("file_paths = '{names}'"))
    };
    let absolute = secret.parent().unwrap().to_string_lossy().into_owned();
    let trash = old.download_dir.join(apitorrent_core::trash::FOLDER);
    let up = format!("{}/../..", old.download_dir.display());
    for sql in [
        names(".."),
        names("."),
        names(""),
        names("a/../.."),
        names(&absolute.replace('\'', "''")),
        sql("file_paths = '[]'"),
        sql("file_paths = 'nonsense'"),
        sql(&format!("save_path = '{up}'")),
        sql("save_path = 'relative'"),
        sql("save_path = ''"),
        sql(&format!("save_path = '{}'", trash.display())),
        sql(&format!("id = '{}'", "d".repeat(40))),
        sql("torrent = x'6465'"),
    ] {
        let file = tampered(&backup, root.path(), &sql);
        let preview = core.read_backup(file).await.unwrap().preview.unwrap();
        assert_eq!((preview.to_add, preview.skipped_total), (0, 1), "{sql}");
        let st = restore(&core, all(&preview)).await;
        assert_eq!((st.added, st.skipped_total), (0, 1), "{sql}: {st:?}");
        assert!(core.list(None).is_empty(), "{sql}");
    }

    // Code in the database never runs.
    for sql in [
        "CREATE TRIGGER t AFTER INSERT ON torrents BEGIN DELETE FROM torrents; END",
        "CREATE VIEW v AS SELECT 1",
    ] {
        let e = core
            .read_backup(tampered(&backup, root.path(), sql))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("didn't make its database"), "{e}");
    }

    // A held folder somewhere else is forgotten, and the torrent is fine without it.
    let held = sql(&format!("held_path = '{}'", root.path().display()));
    let file = tampered(&backup, root.path(), &held);
    let preview = core.read_backup(file).await.unwrap().preview.unwrap();
    assert_eq!(restore(&core, all(&preview)).await.added, 1);
    seeds(&core, &one).await;
    core.remove(&one, true).await.unwrap();
    assert!(secret.exists(), "removing it takes its own files only");
    core.shutdown().await.unwrap();
    assert_eq!(before.len(), 2);
    assert_eq!(std::fs::read(&secret).unwrap(), data(100_000, 5));
}

/// Hard links and symbolic links stay what they are, and what they lead to stays as it is.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_stay_links() {
    use std::os::unix::fs::{MetadataExt as _, symlink};
    let root = tempfile::tempdir().unwrap();
    let old = config(root.path(), "old");
    let elsewhere = root.path().join("elsewhere");
    let core = Core::start(old.clone()).await.unwrap();
    // One file is also in a library, and the other is a symbolic link into it.
    put(&elsewhere, "One");
    let dir = &old.download_dir;
    std::fs::create_dir_all(dir.join("One/extras")).unwrap();
    std::fs::hard_link(elsewhere.join("One/a.mkv"), dir.join("One/a.mkv")).unwrap();
    symlink(
        elsewhere.join("One/extras/b.jpg"),
        dir.join("One/extras/b.jpg"),
    )
    .unwrap();
    let one = k(&core.add(DEFAULT_SPACE, request("One")).await.unwrap());
    seeds(&core, &one).await;
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();
    drop(core);
    let before = (tree(dir), tree(&elsewhere));

    // It has only part of what it had by the time it is restored, and may want to write.
    let core = Core::start(config(root.path(), "new")).await.unwrap();
    let half = tampered(
        &backup,
        root.path(),
        "UPDATE torrents SET have = x'F000', completed_at = NULL",
    );
    for backup in [half, backup] {
        let preview = core.read_backup(backup).await.unwrap().preview.unwrap();
        let st = restore(&core, all(&preview)).await;
        assert_eq!((st.added, st.without_files), (1, 0), "{st:?}");
        // Whatever it lacked was on the disk, and found by checking.
        until(&core, &one, "complete", |s| s.pieces_have == s.pieces_total).await;
        core.remove(&one, false).await.unwrap();
        let links = std::fs::metadata(elsewhere.join("One/a.mkv")).unwrap();
        assert_eq!(links.nlink(), 2);
    }
    core.shutdown().await.unwrap();
    assert_same(&tree(dir), &before.0);
    assert_same(&tree(&elsewhere), &before.1);
}

/// Only what is meant to be in a backup is in it, and nothing of what was removed before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_what_belongs_in_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let one = seed(&core, &cfg, "One").await;
    let gone = seed(&core, &cfg, "GoneForGood").await;
    core.remove(&gone, false).await.unwrap();
    rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db"))
        .unwrap()
        .execute(
            "INSERT INTO meta (key, value) VALUES ('a-secret', 'S3CR3T')",
            [],
        )
        .unwrap();
    let made = core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let at = Path::new(&core.backups().await.folder).join(&made.name);
        let mode = std::fs::metadata(at).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "for the server's user only: {mode:o}");
    }
    let file = core.open_backup(&made.name).await.unwrap();
    let (_, db) = unpack(file, root.path());
    let bytes = std::fs::read(&db).unwrap();
    let holds = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    assert!(holds(b"One"));
    assert!(!holds(b"GoneForGood"), "a torrent removed before");
    assert!(!holds(b"S3CR3T"));

    let conn = rusqlite::Connection::open(&db).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let known = [
        "torrents",
        "spaces",
        "seeding",
        "superseded",
        "imported",
        "meta",
    ];
    for t in tables {
        let n: u32 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))
            .unwrap();
        assert!(n == 0 || known.contains(&&*t), "{t} has {n} rows");
    }
    assert!(core.store().get(&one).is_some());
    core.shutdown().await.unwrap();
}

/// Backups made while torrents come and go are whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn while_the_server_works() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let busy = {
        let core = core.clone();
        tokio::spawn(async move {
            for i in 0..40 {
                let mut req = request(&format!("Torrent{i}"));
                req.paused = true;
                let id = core.add(DEFAULT_SPACE, req).await.unwrap();
                if i % 3 == 0 {
                    core.remove(&k(&id), false).await.unwrap();
                }
            }
        })
    };
    let mut seen = 0;
    while !busy.is_finished() || seen < 3 {
        let file = back_up(&core).await;
        let preview = core.read_backup(file).await.unwrap().preview.unwrap();
        assert!(preview.torrents <= 40, "{preview:?}");
        assert_eq!(preview.skipped_total, 0, "{preview:?}");
        seen += 1;
    }
    busy.await.unwrap();
    let names: Vec<String> = core
        .backups()
        .await
        .files
        .into_iter()
        .map(|f| f.name)
        .collect();
    assert_eq!(names.len(), seen, "each has a name of its own");
    core.shutdown().await.unwrap();
    // Nothing half done stays.
    assert!(tree(&cfg.data_dir.join("backup-work")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_ones_replace_the_oldest() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let by_hand = core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    let day = 24 * 60 * 60 * 1000;
    let now = by_hand.created_at;
    assert!(
        !core.back_up_when_due(now + 400 * day).await.unwrap(),
        "off"
    );

    let folder = root.path().join("other");
    write(&folder.join("photo.jpg"), b"mine");
    let mut settings = core.settings();
    settings.backup = BackupSettings {
        every_days: 1,
        keep: 2,
        folder: folder.to_string_lossy().into_owned(),
        ..BackupSettings::default()
    };
    core.set_settings(settings.clone()).await.unwrap();
    // None before the server runs: it would lack users.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(core.backups().await.files.is_empty());
    core.set_backup_sources(BackupSources::default());
    // Turning them on makes the first one, by itself.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let first = loop {
        if let Some(f) = core.backups().await.files.pop() {
            break f;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(first.automatic);
    while core.backups().await.making {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let hour = 60 * 60 * 1000;
    assert!(!core.back_up_when_due(now + 23 * hour).await.unwrap());
    let own = core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    for _ in 0..3 {
        assert!(core.back_up_when_due(now + 2 * day).await.unwrap());
    }
    let left = core.backups().await.files;
    let automatic = left.iter().filter(|f| f.automatic).count();
    assert_eq!((left.len(), automatic), (3, 2), "{left:?}");
    assert!(left.contains(&own), "those made by hand stay");
    assert!(!left.contains(&first));
    assert_eq!(std::fs::read(folder.join("photo.jpg")).unwrap(), b"mine");

    // Names that aren't a backup's lead nowhere.
    for name in ["photo.jpg", "../data/apitorrent.db", "", "."] {
        assert!(matches!(
            core.delete_backup(name).await,
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            core.open_backup(name).await,
            Err(CoreError::NotFound)
        ));
    }
    core.delete_backup(&own.name).await.unwrap();
    assert_eq!(core.backups().await.files.len(), 2);
    for (every_days, keep, folder) in [(1, 0, ""), (366, 5, ""), (1, 5, "relative")] {
        settings.backup = BackupSettings {
            every_days,
            keep,
            folder: folder.into(),
            ..BackupSettings::default()
        };
        let e = core.set_settings(settings.clone()).await.unwrap_err();
        assert!(matches!(e, CoreError::InvalidRequest(_)), "{e:?}");
    }
    core.shutdown().await.unwrap();
}

const PASSPHRASE: &str = "correct horse battery";

fn encrypted() -> MakeBackupRequest {
    MakeBackupRequest {
        encrypt: Some(true),
        passphrase: Some(PASSPHRASE.into()),
        without_secrets: false,
    }
}

fn unlock(token: &str, passphrase: &str) -> UnlockBackupRequest {
    UnlockBackupRequest {
        token: token.into(),
        passphrase: passphrase.into(),
    }
}

/// An encrypted backup opens with its passphrase alone: one that was typed, or the saved one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_backup() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    seed(&core, &cfg, "Hidden").await;
    // Without a passphrase, or with a short one, there is none: never one that isn't encrypted.
    for passphrase in [None, Some("short".to_owned())] {
        let req = MakeBackupRequest {
            encrypt: Some(true),
            passphrase,
            without_secrets: false,
        };
        let e = core.start_backup(req.clone()).unwrap_err();
        assert!(matches!(e, CoreError::InvalidRequest(_)), "{e:?}");
        core.make_backup(false, req).await.unwrap_err();
    }
    let st = core.backups().await;
    assert!(st.files.is_empty());
    assert!(st.error.unwrap().contains("at least 8 characters"));

    let made = core.make_backup(false, encrypted()).await.unwrap();
    assert!(made.encrypted && made.name.ends_with("Z.zip.age"));
    assert_eq!(core.backups().await.files, std::slice::from_ref(&made));
    let folder = PathBuf::from(core.backups().await.folder);
    // Nothing else is left there, nor where it was put together.
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    let work = cfg.data_dir.join("backup-work");
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
    let bytes = std::fs::read(folder.join(&made.name)).unwrap();
    for plain in [&b"Hidden"[..], b"manifest.json", b"SQLite"] {
        assert!(!bytes.windows(plain.len()).any(|w| w == plain));
    }

    let new = Core::start(config(root.path(), "new")).await.unwrap();
    let file = core.open_backup(&made.name).await.unwrap();
    let opened = new.read_backup(file.try_clone().unwrap()).await.unwrap();
    assert_eq!(opened.preview, None);
    // Nothing can be done with it yet.
    let look = PreviewRestoreRequest {
        token: opened.token.clone(),
        folders: Vec::new(),
        settings: false,
    };
    assert!(new.preview_restore(look).await.is_err());
    let e = new.unlock_backup(unlock(&opened.token, "correct horse batterz"));
    let e = e.await.unwrap_err().to_string();
    assert!(e.contains("isn't the passphrase"), "{e}");
    assert!(
        new.unlock_backup(unlock("other", PASSPHRASE))
            .await
            .is_err()
    );
    let preview = new.unlock_backup(unlock(&opened.token, PASSPHRASE)).await;
    let preview = preview.unwrap().preview.unwrap();
    assert_eq!((preview.torrents, preview.to_add), (1, 1));
    let st = restore(&new, all(&preview)).await;
    assert_eq!((st.added, st.error), (1, None));

    // The saved passphrase opens it unasked. It is told to nobody, and is in no backup.
    let mut settings = new.settings();
    settings.backup.passphrase = Some(PASSPHRASE.into());
    settings.backup.encrypt = true;
    new.set_settings(settings).await.unwrap();
    let shown = new.settings().redacted();
    assert_eq!(shown.backup.passphrase, None);
    assert!(shown.backup.passphrase_set);
    // Settings sent back as they are shown keep it.
    new.set_settings(shown).await.unwrap();
    assert_eq!(
        new.settings().backup.passphrase.as_deref(),
        Some(PASSPHRASE)
    );
    let opened = new.read_backup(file.try_clone().unwrap()).await.unwrap();
    assert!(opened.preview.is_some());
    assert!(
        new.make_backup(true, MakeBackupRequest::default())
            .await
            .unwrap()
            .encrypted
    );
    let open = MakeBackupRequest {
        encrypt: Some(false),
        ..MakeBackupRequest::default()
    };
    let open = new.make_backup(false, open).await.unwrap();
    let (_, db) = unpack(new.open_backup(&open.name).await.unwrap(), root.path());
    let db = std::fs::read(db).unwrap();
    assert!(
        !db.windows(PASSPHRASE.len())
            .any(|w| w == PASSPHRASE.as_bytes())
    );

    // Changed on the way, it doesn't open at all.
    let mut bytes = bytes;
    let at = bytes.len() - 100;
    bytes[at] ^= 1;
    let changed = root.path().join("changed");
    std::fs::write(&changed, bytes).unwrap();
    let e = new.read_backup(File::open(changed).unwrap()).await;
    let e = e.unwrap_err().to_string();
    assert!(e.contains("can't be decrypted"), "{e}");
    core.shutdown().await.unwrap();
    new.shutdown().await.unwrap();
}

fn rule(json: &serde_json::Value) -> RuleSpec {
    serde_json::from_value(json.clone()).unwrap()
}

/// Rules come back switched off, know what they took, and take over no file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_come_back_switched_off() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let one = seed(&core, &cfg, "One").await;
    let tv = CreateSpaceRequest {
        slug: "tv".into(),
        name: "TV".into(),
        description: String::new(),
        settings: SpaceSettings::default(),
    };
    let tv = core.create_space(tv).await.unwrap();
    let releases =
        json!({ "name": "Releases", "savePath": "new", "alias": { "path": "latest.iso" } });
    let releases = core
        .create_rule(DEFAULT_SPACE, rule(&releases))
        .await
        .unwrap();
    assert!(releases.rule.enabled);
    core.create_rule(tv.id, rule(&json!({ "name": "Shows" })))
        .await
        .unwrap();
    let far = root.path().join("far").to_string_lossy().into_owned();
    let far = json!({ "name": "Far", "savePath": far });
    core.create_rule(DEFAULT_SPACE, rule(&far)).await.unwrap();
    {
        let db = rusqlite::Connection::open(cfg.data_dir.join("automation.db")).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        for (candidate, torrent, state) in [
            ("here", one.id.as_str(), "active"),
            ("elsewhere", "00", "active"),
            ("removed", "01", "gone"),
            ("failed", "02", "failed"),
        ] {
            db.execute(
                "INSERT INTO rule_items (rule_id, source, candidate_id, title, torrent_id, state,
                     error, taken_at, updated_at)
                 VALUES (?1, 'x', ?2, 'A title', ?3, ?4, 'https://t.example/S3CR3T', 1, 1)",
                rusqlite::params![releases.id, candidate, torrent, state],
            )
            .unwrap();
        }
    }
    let backup = back_up(&core).await;
    core.shutdown().await.unwrap();

    let mut cfg = config(root.path(), "new");
    cfg.download_dir = root.path().join("other");
    let new = Core::start(cfg.clone()).await.unwrap();
    // Here, torrents stay in one folder.
    let mut space = new.space(DEFAULT_SPACE).unwrap();
    let old = root.path().join("downloads");
    space.settings.storage_roots = [&old, &cfg.download_dir]
        .map(|p| p.to_string_lossy().into_owned())
        .to_vec();
    let update = UpdateSpaceRequest {
        name: space.name,
        description: space.description,
        settings: space.settings,
    };
    new.update_space(DEFAULT_SPACE, update).await.unwrap();
    let alias = new.download_dir(DEFAULT_SPACE).join("latest.iso");
    write(&alias, b"mine");

    let preview = new.read_backup(backup.try_clone().unwrap()).await;
    let preview = preview.unwrap().preview.unwrap();
    let mut shown: Vec<_> = preview
        .rules
        .iter()
        .map(|r| {
            (
                r.name.as_str(),
                r.space.as_str(),
                r.here,
                r.problem.is_some(),
            )
        })
        .collect();
    shown.sort_unstable();
    assert_eq!(
        shown,
        [
            ("Far", "default", false, true),
            ("Releases", "default", false, false),
            ("Shows", "tv", false, false)
        ]
    );
    let mut req = all(&preview);
    // Not unless asked.
    let st = restore(&new, req.clone()).await;
    assert_eq!((st.added, st.rules_added), (1, 0));
    assert!(new.rules(DEFAULT_SPACE).await.unwrap().is_empty());
    let preview = new.read_backup(backup.try_clone().unwrap()).await;
    let preview = preview.unwrap().preview.unwrap();
    (req.token, req.torrents, req.rules) = (preview.token, false, true);
    let st = restore(&new, req.clone()).await;
    assert_eq!((st.added, st.rules_added, st.error), (0, 2, None));
    assert_eq!(st.problems.len(), 1, "{:?}", st.problems);
    assert_eq!(st.problems[0].name, "Far");

    let rules = new.rules(DEFAULT_SPACE).await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!((&rules[0].id, rules[0].rule.enabled), (&releases.id, false));
    let mut items: Vec<_> = rules[0]
        .items
        .iter()
        .map(|i| (i.candidate_id.as_str(), i.error.as_deref()))
        .collect();
    items.sort_unstable();
    assert_eq!(items, [("here", None), ("removed", None)]);
    // The space came with its rule.
    let tv = new.space_by_slug("tv").unwrap();
    let shows = new.rules(tv.id).await.unwrap();
    assert_eq!((shows.len(), shows[0].rule.enabled), (1, false));
    assert_eq!(std::fs::read(&alias).unwrap(), b"mine");

    // Again: they are here, and stay as they are.
    let mut mine = rules[0].rule.clone();
    mine.name = "Changed here".into();
    new.update_rule(DEFAULT_SPACE, &releases.id, mine)
        .await
        .unwrap();
    let preview = new.read_backup(backup).await.unwrap().preview.unwrap();
    assert_eq!(preview.rules.iter().filter(|r| r.here).count(), 2);
    req.token = preview.token;
    let st = restore(&new, req).await;
    assert_eq!((st.rules_added, st.error), (0, None));
    let rules = new.rules(DEFAULT_SPACE).await.unwrap();
    assert_eq!(rules[0].rule.name, "Changed here");
    new.shutdown().await.unwrap();
}

/// A backup made without secrets has none, wherever they were, and what needs one waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_passwords_and_passkeys() {
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const SECRETS: [&str; 7] = [
        KEY,
        "abcdef0123456789",
        "proxy-pw-5ecret",
        "unpack-pw-5ecret",
        "archive-pw-5ecret",
        "list-pw-5ecret",
        "web-pw-5ecret",
    ];
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path(), "data");
    let core = Core::start(cfg.clone()).await.unwrap();
    let public = seed(&core, &cfg, "Public").await;
    let mut b = TorrentBuilder::new("Private", Version::V1)
        .piece_length(16 * 1024)
        .private(true)
        .tracker_tier(vec![format!("http://127.0.0.1:9/{KEY}/announce")])
        .web_seed("http://me:web-pw-5ecret@127.0.0.1:9/files")
        .comment(format!("https://t.example/details?id=5&passkey={KEY}"));
    for (path, bytes) in files("Private") {
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        b = b.file(FileSource::from_bytes(&parts, bytes));
    }
    put(&cfg.download_dir, "Private");
    let bytes = b.build().unwrap();
    let private = AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(&bytes),
    });
    let private = k(&core.add(DEFAULT_SPACE, private).await.unwrap());
    seeds(&core, &private).await;
    core.set_archive_password(&private, Some("archive-pw-5ecret".into()))
        .await
        .unwrap();
    let mut settings = core.settings();
    settings.proxy.host = "proxy.example".into();
    settings.proxy.username = "me".into();
    settings.proxy.password = Some("proxy-pw-5ecret".into());
    settings.unpack_passwords = Some(vec!["unpack-pw-5ecret".into()]);
    settings.blocklist.source = "https://me:list-pw-5ecret@lists.example/a.gz".into();
    settings.new_torrent_trackers = vec![vec!["http://127.0.0.1:9/abcdef0123456789/a".into()]];
    core.set_settings(settings.clone()).await.unwrap();

    let without = MakeBackupRequest {
        without_secrets: true,
        ..MakeBackupRequest::default()
    };
    let made = core.make_backup(false, without).await.unwrap();
    assert!(made.without_secrets && !made.encrypted);
    // It doesn't stand in for a whole one.
    let mut daily = settings.clone();
    daily.backup.every_days = 1;
    core.set_settings(daily).await.unwrap();
    assert!(core.back_up_when_due(made.created_at + 1).await.unwrap());
    let file = core.open_backup(&made.name).await.unwrap();
    let has = |file: &File, what: &str| {
        let mut zip = zip::ZipArchive::new(file.try_clone().unwrap()).unwrap();
        (0..zip.len()).any(|i| {
            let mut bytes = Vec::new();
            zip.by_index(i).unwrap().read_to_end(&mut bytes).unwrap();
            bytes.windows(what.len()).any(|w| w == what.as_bytes())
        })
    };
    let whole = back_up(&core).await;
    for secret in SECRETS {
        assert!(has(&whole, secret), "the test looks for the wrong {secret}");
        assert!(!has(&file, secret), "{secret} is in it");
    }
    core.shutdown().await.unwrap();

    // On a server with the same proxy and its own passwords.
    let new = Core::start(config(root.path(), "new")).await.unwrap();
    settings.proxy.password = Some("password of this server".into());
    settings.unpack_passwords = Some(vec!["here".into()]);
    settings.networks = new.settings().networks;
    settings.max_connections = 77;
    new.set_settings(settings).await.unwrap();
    let preview = new.read_backup(file).await.unwrap().preview.unwrap();
    assert!(preview.without_secrets);
    assert_eq!((preview.to_add, preview.without_passkeys), (2, 1));
    assert_eq!(preview.settings, ["maxConnections"]);
    let mut req = all(&preview);
    req.settings = true;
    let st = restore(&new, req).await;
    assert_eq!((st.added, st.without_passkeys, st.error), (2, 1, None));
    let now = new.settings();
    assert_ne!(now.max_connections, 77);
    assert_eq!(
        now.proxy.password.as_deref(),
        Some("password of this server")
    );
    assert_eq!(now.unpack_passwords.unwrap(), ["here"]);
    assert!(now.blocklist.source.contains("list-pw-5ecret"));
    assert!(now.new_torrent_trackers[0][0].contains("abcdef0123456789"));
    seeds(&new, &public).await;
    let paused = new.store().get(&private).unwrap();
    assert_eq!(paused.state, TorrentState::Paused);
    // Its passkey is put back like any other is changed.
    let known = new.tracker_passkeys(DEFAULT_SPACE);
    assert_eq!((known.len(), known[0].torrents), (1, 1));
    let back = ReplacePasskeyRequest {
        id: known[0].id.clone(),
        new_passkey: KEY.into(),
    };
    new.replace_tracker_passkey(DEFAULT_SPACE, back)
        .await
        .unwrap();
    let trackers = new.detail(&private).await.unwrap().trackers;
    let trackers = format!("{trackers:?}");
    assert!(!trackers.contains("LEFTOUT"), "{trackers}");
    new.shutdown().await.unwrap();
}
