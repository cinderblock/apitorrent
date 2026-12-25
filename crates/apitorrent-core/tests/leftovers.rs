//! Finding files that no torrent uses: nothing that is used in any way is listed, and only
//! what is on the list, unchanged and still unused, goes to the trash.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use apitorrent_core::trash::{FOLDER, RemovedFiles};
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::leftovers::{Leftovers, LeftoversState};
use apitorrent_types::spaces::{CreateSpaceRequest, DEFAULT_SPACE, SpaceSettings};
use apitorrent_types::trash::TrashReason;
use apitorrent_types::watch::WatchFolder;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState};
use base64::Engine as _;

const HOUR: Duration = Duration::from_hours(1);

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

/// Write a file that last changed two hours ago.
fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    age(path);
}

fn age(path: &Path) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - 2 * HOUR)
        .unwrap();
}

/// A torrent called `name` of the files `a` and `b`, each 20,000 of the byte `fill`.
fn request(name: &str, fill: u8) -> AddTorrentRequest {
    let mut b = TorrentBuilder::new(name, Version::V1).piece_length(16 * 1024);
    for f in ["a", "b"] {
        b = b.file(FileSource::from_bytes(&[f], vec![fill; 20_000]));
    }
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(b.build().unwrap()),
    })
}

/// Its files in `dir`.
fn files_of(dir: &Path, name: &str, fill: u8) {
    for f in ["a", "b"] {
        write(&dir.join(name).join(f), &vec![fill; 20_000]);
    }
}

async fn seeds(core: &Core, id: &str) {
    let key = Key::new(DEFAULT_SPACE, id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while core.store().get(&key).unwrap().state != TorrentState::Seeding {
        assert!(tokio::time::Instant::now() < deadline, "not seeding");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The listed files, below `dir`, with `/`.
fn listed(l: &Leftovers, dir: &Path) -> Vec<String> {
    assert_eq!(l.state, LeftoversState::Done, "{l:?}");
    let names = l.files.iter().map(|f| {
        let below = Path::new(&f.path).strip_prefix(dir).unwrap();
        below.to_string_lossy().replace('\\', "/")
    });
    let names: Vec<String> = names.collect();
    assert_eq!(l.found, names.len() as u64);
    names
}

#[cfg(unix)]
fn link_dir(to: &Path, at: &Path) {
    std::os::unix::fs::symlink(to, at).unwrap();
}

/// A junction, which needs no privilege.
#[cfg(windows)]
fn link_dir(to: &Path, at: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(at)
        .arg(to)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_files_nothing_uses_are_listed() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let dir = cfg.download_dir.clone();
    files_of(&dir, "Seeding", 1);
    files_of(&dir, "Removed", 2);
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core
        .add(DEFAULT_SPACE, request("Seeding", 1))
        .await
        .unwrap();
    seeds(&core, &id).await;
    let gone = core
        .add(DEFAULT_SPACE, request("Removed", 2))
        .await
        .unwrap();
    seeds(&core, &gone).await;
    core.remove_with(&Key::new(DEFAULT_SPACE, &*gone), RemovedFiles::Keep)
        .await
        .unwrap();

    // Another space, whose folder is in the first one's, with a torrent still downloading.
    let theirs = dir.join("theirs");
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
    write(&theirs.join("Loading").join("a"), &[3; 9]);
    core.add(space.id, request("Loading", 3)).await.unwrap();
    write(&theirs.join("old"), b"old");

    // Folders with a purpose of their own.
    let mut settings = core.settings();
    settings.unfinished.folder = dir.join("unfinished").to_string_lossy().into_owned();
    settings.watch_folders = vec![WatchFolder {
        path: dir.join("watched").to_string_lossy().into_owned(),
        enabled: false,
        space: DEFAULT_SPACE,
        ..serde_json::from_value(serde_json::json!({ "path": "/" })).unwrap()
    }];
    std::fs::create_dir_all(dir.join("watched")).unwrap();
    core.set_settings(settings).await.unwrap();
    for folder in ["unfinished", "watched", "media", FOLDER, "lost+found"] {
        write(&dir.join(folder).join("x"), folder.as_bytes());
    }
    core.add_library_folder(&dir.join("media").to_string_lossy())
        .await
        .unwrap();
    // The same file as the torrent's, by another name.
    std::fs::hard_link(dir.join("Seeding/a"), dir.join("linked")).unwrap();
    write(&dir.join(".apitorrent-held").join("x"), b"held");
    write(&dir.join("half.apitorrent-moving"), b"moving");
    write(&dir.join("Thumbs.db"), b"t");
    // Where other clients keep parts of skipped files.
    write(&dir.join(format!(".{}.parts", "0a".repeat(20))), b"p");
    write(&dir.join("Seeding/~uTorrentPartFile_1F4.dat"), b"p");
    // Links lead out of the storage folder.
    let outside = root.path().join("outside");
    write(&outside.join("precious"), b"p");
    link_dir(&outside, &dir.join("link"));
    // Something is still being written.
    write(&dir.join("new"), b"n");
    std::fs::write(dir.join("new"), b"new").unwrap();

    let l = core.find_leftovers_now(HOUR).await;
    assert_eq!(listed(&l, &dir), ["Removed/a", "Removed/b", "theirs/old"]);
    assert_eq!(l.found_bytes, 40_003);
    assert_eq!(l.folders, [dir.to_string_lossy()]);
    assert!(
        l.notes
            .iter()
            .any(|n| n == "1 file that changed in the last hour is left out."),
        "{:?}",
        l.notes
    );
    assert!(outside.join("precious").exists());
    // Looking moves nothing.
    assert!(core.trash_status().await.unwrap().items.is_empty());

    // A storage folder that is in a library folder is the library's.
    core.add_library_folder(&dir.to_string_lossy())
        .await
        .unwrap();
    let l = core.find_leftovers_now(HOUR).await;
    assert!(listed(&l, &dir).is_empty());
    assert!(
        l.notes
            .iter()
            .any(|n| n.to_string().contains("library folder"))
    );
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_what_was_listed_and_is_unchanged_goes() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let dir = cfg.download_dir.clone();
    let outside = root.path().join("outside");
    write(&outside.join("precious"), b"p");
    files_of(&dir, "Old", 1);
    files_of(&dir, "Back", 2);
    for f in ["changed", "swapped", "single", "swap/inner"] {
        write(&dir.join(f), f.as_bytes());
    }
    let core = Core::start(cfg.clone()).await.unwrap();
    let l = core.find_leftovers_now(HOUR).await;
    assert_eq!(l.found, 8);
    let mut picked: Vec<String> = l.files.iter().map(|f| f.path.clone()).collect();

    // Since then: one changed, one is another file, one is behind a link now, and a torrent
    // came for two of them.
    std::fs::write(dir.join("changed"), b"more").unwrap();
    std::fs::rename(dir.join("swapped"), dir.join("elsewhere")).unwrap();
    write(&dir.join("swapped"), b"swapped");
    std::fs::rename(dir.join("swap"), root.path().join("swap")).unwrap();
    write(&outside.join("inner"), b"swap/inner");
    link_dir(&outside, &dir.join("swap"));
    let id = core.add(DEFAULT_SPACE, request("Back", 2)).await.unwrap();
    seeds(&core, &id).await;
    // And someone asks for files that were never listed.
    for p in [
        outside.join("precious"),
        cfg.data_dir.join("apitorrent.db"),
        dir.join("Old").join("..").join("elsewhere"),
    ] {
        picked.push(p.to_string_lossy().into_owned());
    }
    let r = core.trash_leftovers(&picked).await.unwrap();
    assert_eq!((r.files, r.bytes), (3, 40_006), "{r:?}");
    assert_eq!(r.problems.len(), 8, "{r:?}");
    for kept in [
        "changed",
        "swapped",
        "elsewhere",
        "Back/a",
        "Back/b",
        "swap/inner",
    ] {
        assert!(dir.join(kept).exists(), "{kept}");
    }
    assert!(outside.join("precious").exists() && cfg.data_dir.join("apitorrent.db").exists());
    assert!(!dir.join("Old").exists() && !dir.join("single").exists());

    // What went is in the trash, by folder, and off the list.
    let items = core.trash_status().await.unwrap().items;
    let mut names: Vec<(&str, u64)> = items.iter().map(|i| (&*i.name, i.files)).collect();
    names.sort_unstable();
    assert_eq!(names, [("Old", 2), ("single", 1)]);
    assert!(items.iter().all(|i| i.reason == TrashReason::Leftover));
    assert_eq!(core.leftovers().found, 5);
    let old = items.iter().find(|i| i.name == "Old").unwrap().id;
    core.put_back(old).await.unwrap();
    assert_eq!(std::fs::read(dir.join("Old/a")).unwrap(), vec![1; 20_000]);
    core.shutdown().await.unwrap();
}

/// A storage folder that is reached by a link: the torrent's files are used, whichever way
/// they are found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_reached_two_ways() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let real: PathBuf = root.path().join("real");
    files_of(&real, "Seeding", 1);
    write(&real.join("old"), b"old");
    link_dir(&real, &cfg.download_dir);
    let core = Core::start(cfg.clone()).await.unwrap();
    let id = core
        .add(DEFAULT_SPACE, request("Seeding", 1))
        .await
        .unwrap();
    seeds(&core, &id).await;
    core.create_space(CreateSpaceRequest {
        slug: "real".into(),
        name: "Real".into(),
        description: String::new(),
        settings: SpaceSettings {
            storage_roots: vec![real.to_string_lossy().into_owned()],
            ..SpaceSettings::default()
        },
    })
    .await
    .unwrap();
    let l = core.find_leftovers_now(HOUR).await;
    assert_eq!(l.state, LeftoversState::Done, "{l:?}");
    assert_eq!((l.found, l.found_bytes), (1, 3), "{l:?}");
    core.shutdown().await.unwrap();
}
