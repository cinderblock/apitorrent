//! A new torrent's top folder, through the core: added, left out, or kept because something
//! else is where a file would go; and what else happens to files afterwards.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_core::trash::RemovedFiles;
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::files::{TopFolder, UnfinishedFiles};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentDetail};
use base64::Engine as _;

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

fn data(seed: &str, len: usize) -> Vec<u8> {
    seed.bytes().cycle().take(len).collect()
}

/// `name` with `name.mkv`, `info.txt`, and `extras/b.mkv`, or the one file `name`.
fn torrent(name: &str, single: bool) -> Vec<u8> {
    let b = TorrentBuilder::new(name, Version::V1).piece_length(16 * 1024);
    if single {
        b.file(FileSource::from_bytes(&[], data(name, 50_000)))
    } else {
        let video = format!("{name}.mkv");
        b.file(FileSource::from_bytes(&[&video], data(name, 50_000)))
            .file(FileSource::from_bytes(&["info.txt"], data(name, 100)))
            .file(FileSource::from_bytes(
                &["extras", "b.mkv"],
                data(name, 40_000),
            ))
    }
    .build()
    .unwrap()
}

/// Put the files of `torrent(name, false)` in `dir`.
fn put(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("extras")).unwrap();
    std::fs::write(dir.join(format!("{name}.mkv")), data(name, 50_000)).unwrap();
    std::fs::write(dir.join("info.txt"), data(name, 100)).unwrap();
    std::fs::write(dir.join("extras/b.mkv"), data(name, 40_000)).unwrap();
}

fn add(bytes: &[u8], top_folder: Option<TopFolder>) -> AddTorrentRequest {
    AddTorrentRequest {
        top_folder,
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }
}

fn paths(d: &TorrentDetail) -> Vec<&str> {
    let mut paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    paths
}

async fn set(core: &Core, change: impl FnOnce(&mut apitorrent_types::Settings)) {
    let mut s = core.settings();
    change(&mut s);
    core.set_settings(s).await.unwrap();
}

async fn complete(core: &Core, id: &str) -> TorrentDetail {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let d = core.detail(&k(id)).await.unwrap();
        if d.summary.completed_at.is_some()
            && d.files.iter().all(|f| f.progress >= 1.0)
            && d.summary.unfinished_dir.is_none()
        {
            return d;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not complete: {:?} {}",
            d.summary.state,
            d.summary.progress
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_layout_without_its_folder_goes_everywhere_the_torrent_does() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    set(&core, |s| s.top_folder = TopFolder::Never).await;

    // Its own files are there already: they are taken up, not a clash.
    put(&downloads, "One");
    std::fs::write(downloads.join("mine.txt"), b"mine").unwrap();
    let id = core
        .add(DEFAULT_SPACE, add(&torrent("One", false), None))
        .await
        .unwrap();
    let d = complete(&core, &id).await;
    assert_eq!(paths(&d), ["One.mkv", "extras/b.mkv", "info.txt"]);
    assert_eq!(d.top_folder_clash, None);
    let original = |d: &TorrentDetail| {
        d.files
            .iter()
            .find(|f| f.path.ends_with("info.txt"))
            .unwrap()
            .original_path
            .clone()
    };
    assert_eq!(original(&d).as_deref(), Some("One/info.txt"));

    core.shutdown().await.unwrap();
    let core = Core::start(cfg).await.unwrap();
    let d = complete(&core, &id).await;
    assert_eq!(paths(&d), ["One.mkv", "extras/b.mkv", "info.txt"]);

    // A rename, a move, and removing it with its files.
    core.rename_path(&k(&id), "extras", "more").await.unwrap();
    assert!(downloads.join("more/b.mkv").is_file());
    let elsewhere = root.path().join("elsewhere");
    core.move_storage(&k(&id), &elsewhere.to_string_lossy())
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while core.store().get(&k(&id)).unwrap().save_path != elsewhere.to_string_lossy()
        || !elsewhere.join("info.txt").is_file()
    {
        assert!(tokio::time::Instant::now() < deadline, "not moved");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(elsewhere.join("more/b.mkv").is_file());
    assert!(!downloads.join("info.txt").exists());
    assert!(downloads.join("mine.txt").is_file());
    std::fs::write(elsewhere.join("mine.txt"), b"mine").unwrap();
    core.remove_with(&k(&id), RemovedFiles::Delete)
        .await
        .unwrap();
    assert!(!elsewhere.join("One.mkv").exists());
    assert!(!elsewhere.join("more").exists());
    assert!(elsewhere.join("mine.txt").is_file());
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_keeps_the_torrents_own_folders() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    set(&core, |s| s.top_folder = TopFolder::Never).await;

    // Somebody's file, of the same length as the torrent's.
    std::fs::write(downloads.join("info.txt"), data("mine", 100)).unwrap();
    let id = core
        .add(DEFAULT_SPACE, add(&torrent("One", false), None))
        .await
        .unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(
        paths(&d),
        ["One/One.mkv", "One/extras/b.mkv", "One/info.txt"]
    );
    assert_eq!(d.top_folder_clash.as_deref(), Some("info.txt"));
    assert_eq!(
        std::fs::read(downloads.join("info.txt")).unwrap(),
        data("mine", 100)
    );

    // Another torrent's file that isn't there yet.
    let id = core
        .add(DEFAULT_SPACE, add(&torrent("notes", true), None))
        .await
        .unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!((paths(&d), &d.top_folder_clash), (vec!["notes"], &None));
    let other = TorrentBuilder::new("Other", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["Notes"], data("other", 50_000)))
        .build()
        .unwrap();
    let id = core.add(DEFAULT_SPACE, add(&other, None)).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(paths(&d), ["Other/Notes"]);
    assert_eq!(d.top_folder_clash.as_deref(), Some("Notes"));

    // Two at once that want the same place: one of them gets it.
    std::fs::remove_file(downloads.join("info.txt")).unwrap();
    let (two, three) = (torrent("Two", false), torrent("Three", false));
    let (a, b) = tokio::join!(
        core.add(DEFAULT_SPACE, add(&two, None)),
        core.add(DEFAULT_SPACE, add(&three, None))
    );
    let mut clashes = 0;
    for id in [a.unwrap(), b.unwrap()] {
        let d = core.detail(&k(&id)).await.unwrap();
        clashes += usize::from(d.top_folder_clash.is_some());
    }
    assert_eq!(clashes, 1);

    // What a torrent is told beats the setting.
    let own = add(&torrent("Four", false), Some(TopFolder::AsIs));
    let id = core.add(DEFAULT_SPACE, own).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(paths(&d)[0], "Four/Four.mkv");
    assert_eq!(d.top_folder_clash, None);
    core.shutdown().await.unwrap();
}

/// Magnet links get theirs once their files are known, and unfinished files end up in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_end_up_in_the_layout_they_were_given() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let seeder = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let seeds = root.path().join("seeder");
    std::fs::create_dir_all(&seeds).unwrap();
    std::fs::write(seeds.join("Film.mkv"), data("Film.mkv", 50_000)).unwrap();
    put(&seeds.join("Pack"), "Pack");
    let magnet = |name: &str, single: bool, top_folder| {
        let t = Arc::new(Torrent::from_bytes(&torrent(name, single)).unwrap());
        let hash = t.info.info_hashes().get_v1().unwrap().to_hex();
        seeder
            .add_torrent(AddTorrent::new(t, seeds.clone()))
            .unwrap();
        AddTorrentRequest {
            top_folder,
            ..AddTorrentRequest::new(AddSource::Magnet {
                uri: format!("magnet:?xt=urn:btih:{hash}&x.pe={}", seeder.listen_addr()),
            })
        }
    };
    let core = Core::start(config(root.path())).await.unwrap();
    let unfinished = root.path().join("unfinished");
    set(&core, |s| {
        s.unfinished = UnfinishedFiles {
            folder: unfinished.to_string_lossy().into_owned(),
            ending: true,
        };
        s.top_folder = TopFolder::Always;
    })
    .await;

    let id = core
        .add(DEFAULT_SPACE, magnet("Film.mkv", true, None))
        .await
        .unwrap();
    let d = complete(&core, &id).await;
    assert_eq!(paths(&d), ["Film/Film.mkv"]);
    assert_eq!(
        std::fs::read(downloads.join("Film/Film.mkv")).unwrap(),
        data("Film.mkv", 50_000)
    );

    let id = core
        .add(DEFAULT_SPACE, magnet("Pack", false, Some(TopFolder::Never)))
        .await
        .unwrap();
    let d = complete(&core, &id).await;
    assert_eq!(paths(&d), ["Pack.mkv", "extras/b.mkv", "info.txt"]);
    assert_eq!(
        std::fs::read(downloads.join("extras/b.mkv")).unwrap(),
        data("Pack", 40_000)
    );
    assert!(!downloads.join("Pack").exists());
    core.shutdown().await.unwrap();
}
