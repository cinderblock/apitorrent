//! Watch folders: the files put in them are added, each folder's with its own options.

use std::path::{Path, PathBuf};
use std::time::Duration;

use apitorrent_core::watch_folders::Pace;
use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::downloads::DownloadKind;
use apitorrent_types::spaces::CreateSpaceRequest;
use apitorrent_types::usenet::SaveNewsServer;
use apitorrent_types::watch::{AfterAdding, WatchFolder, WatchedState};

const HOUR: Duration = Duration::from_secs(3600);

/// Quick, and never giving up on a file that isn't a torrent (yet).
const QUICK: Pace = Pace {
    poll: Duration::from_millis(20),
    magnet: Duration::from_millis(60),
    settle: HOUR,
    retry: Duration::from_millis(20),
    slow: HOUR,
};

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

fn torrent(name: &str) -> Vec<u8> {
    TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], name.as_bytes().to_vec()))
        .build()
        .unwrap()
}

/// An empty folder in `root`, and settings that watch it.
fn folder(root: &Path, name: &str) -> (PathBuf, WatchFolder) {
    let path = root.join(name);
    std::fs::create_dir_all(&path).unwrap();
    let folder =
        serde_json::from_value(serde_json::json!({ "path": path.to_str().unwrap() })).unwrap();
    (path, folder)
}

async fn watch(core: &Core, pace: Pace, folders: Vec<WatchFolder>) -> Result<(), CoreError> {
    core.set_watch_pace(pace);
    let mut s = core.settings();
    s.watch_folders = folders;
    core.set_settings(s).await
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The name of every torrent, and its label.
fn torrents(core: &Core) -> Vec<(String, Option<String>)> {
    let mut all: Vec<_> = core
        .store()
        .list(None)
        .into_iter()
        .map(|t| (t.name, t.label))
        .collect();
    all.sort();
    all
}

/// The only torrent there is.
fn only(core: &Core) -> Key {
    let all = core.store().list(None);
    assert_eq!(all.len(), 1);
    Key::new(all[0].space, all[0].id.clone())
}

/// The state of a file in the first folder, and what went wrong.
fn state(core: &Core, name: &str) -> Option<(WatchedState, Option<String>)> {
    core.watch_folder_status()
        .first()?
        .files
        .iter()
        .find(|f| f.name == name)
        .map(|f| (f.state, f.message.as_ref().map(ToString::to_string)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_are_added_with_their_folders_options() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let (tv, mut tv_folder) = folder(root.path(), "tv");
    let (music, mut music_folder) = folder(root.path(), "music");
    tv_folder.options.label = Some("tv".into());
    tv_folder.options.tags = vec!["new".into()];
    tv_folder.options.paused = true;
    music_folder.options.label = Some("music".into());
    music_folder.after = AfterAdding::Delete;
    // One is there before the folder is watched.
    std::fs::write(tv.join("a.torrent"), torrent("a")).unwrap();
    watch(&core, QUICK, vec![tv_folder, music_folder])
        .await
        .unwrap();
    std::fs::write(music.join("b.TORRENT"), torrent("b")).unwrap();
    std::fs::write(music.join("notes.txt"), "not for us").unwrap();
    std::fs::write(music.join("._b.torrent"), "not for us").unwrap();

    until("both are added", || torrents(&core).len() == 2).await;
    until("the files are dealt with", || {
        tv.join("a.torrent.added").exists() && !music.join("b.TORRENT").exists()
    })
    .await;
    assert!(!tv.join("a.torrent").exists());
    assert!(music.join("notes.txt").exists());
    assert!(music.join("._b.torrent").exists());
    assert_eq!(
        torrents(&core),
        [
            ("a".to_owned(), Some("tv".to_owned())),
            ("b".to_owned(), Some("music".to_owned()))
        ]
    );
    let a = core
        .store()
        .list(None)
        .into_iter()
        .find(|t| t.name == "a")
        .unwrap();
    assert_eq!(a.tags, ["new"]);
    assert_eq!(a.state, apitorrent_types::TorrentState::Paused);
    until("a is listed", || {
        state(&core, "a.torrent") == Some((WatchedState::Added, None))
    })
    .await;

    // The same torrent again: here already, and the file is dealt with the same way.
    std::fs::rename(tv.join("a.torrent.added"), tv.join("a.torrent")).unwrap();
    until("a is dealt with again", || {
        state(&core, "a.torrent") == Some((WatchedState::AlreadyHere, None))
            && tv.join("a.torrent.added").exists()
    })
    .await;

    // Off: nothing is added.
    let mut off = core.settings().watch_folders;
    off[0].enabled = false;
    watch(&core, QUICK, off).await.unwrap();
    assert_eq!(core.watch_folder_status().len(), 1);
    until("the folder left on is looked through", || {
        core.watch_folder_status()[0].checked_at.is_some()
    })
    .await;
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_added_once_it_has_arrived() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let (dir, f) = folder(root.path(), "watch");
    watch(&core, QUICK, vec![f]).await.unwrap();
    let whole = torrent("slow");
    let path = dir.join("slow.torrent");
    std::fs::write(&path, b"").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    // A copy that stalls: it looks the same for many looks, but isn't given up on.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(path.exists(), "half a file is left alone");
    assert!(torrents(&core).is_empty());
    std::fs::write(&path, &whole).unwrap();
    until("it is added", || dir.join("slow.torrent.added").exists()).await;
    assert_eq!(torrents(&core).len(), 1);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_isnt_a_torrent_is_set_aside() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let (dir, mut f) = folder(root.path(), "watch");
    f.after = AfterAdding::Leave;
    let pace = Pace {
        settle: Duration::from_millis(50),
        ..QUICK
    };
    watch(&core, pace, vec![f]).await.unwrap();
    std::fs::write(dir.join("page.torrent"), "<!doctype html>").unwrap();
    std::fs::write(dir.join("bad.magnet"), "https://example.com/").unwrap();
    until("they are set aside", || {
        dir.join("page.torrent.failed").exists() && dir.join("bad.magnet.failed").exists()
    })
    .await;
    until("both say why", || {
        ["page.torrent", "bad.magnet"]
            .iter()
            .all(|n| matches!(state(&core, n), Some((WatchedState::Failed, Some(_)))))
    })
    .await;
    assert!(torrents(&core).is_empty());
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_file_adds_each_of_its_links() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let (dir, f) = folder(root.path(), "watch");
    watch(&core, QUICK, vec![f]).await.unwrap();
    let link = |c: &str| format!("magnet:?xt=urn:btih:{}", c.repeat(40));
    let text = format!("{}\r\n\r\n  {}\r\n", link("a"), link("b"));
    std::fs::write(dir.join("two.magnet"), text).unwrap();
    until("it is dealt with", || dir.join("two.magnet.added").exists()).await;
    assert_eq!(torrents(&core).len(), 2);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_nzb_file_becomes_a_download() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let (dir, mut watched) = folder(root.path(), "in");
    watched.options.label = Some("tv".into());
    watched.options.paused = true;
    let nzb = "<nzb><file subject='x'><segments><segment number='1'>a@b</segment></segments>\
               </file></nzb>";
    std::fs::write(dir.join("A show.nzb"), nzb).unwrap();
    std::fs::write(dir.join("half.nzb"), &nzb[..30]).unwrap();
    watch(&core, QUICK, vec![watched]).await.unwrap();

    // It waits for a news server to download from.
    until("it says why", || {
        matches!(state(&core, "A show.nzb"), Some((WatchedState::Retrying, Some(why)))
            if why.contains("Usenet server"))
    })
    .await;
    let server = SaveNewsServer {
        host: "news.example.com".into(),
        ..SaveNewsServer::default()
    };
    core.add_news_server(server).await.unwrap();
    until("it is added", || core.downloads(None).len() == 1).await;
    let d = &core.downloads(None)[0];
    assert_eq!((&*d.name, d.kind), ("A show", DownloadKind::Usenet));
    assert_eq!(d.label.as_deref(), Some("tv"));
    until("it is renamed", || dir.join("A show.nzb.added").exists()).await;
    // This one may still be arriving.
    assert!(dir.join("half.nzb").exists());
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_that_stay_are_added_once() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let (dir, mut f) = folder(root.path(), "watch");
    f.after = AfterAdding::Leave;
    watch(&core, QUICK, vec![f.clone()]).await.unwrap();
    let path = dir.join("a.torrent");
    std::fs::write(&path, torrent("a")).unwrap();
    until("it is added", || {
        state(&core, "a.torrent").is_some_and(|s| s.0 == WatchedState::Added)
    })
    .await;

    // Removed here, it doesn't come back: not now, not after a restart, and not after the
    // drive was away.
    let key = only(&core);
    core.remove(&key, false).await.unwrap();
    let looked_again = async |core: &Core| {
        let last = core.watch_folder_status()[0].checked_at;
        until("the folder is looked through", || {
            let s = &core.watch_folder_status()[0];
            s.checked_at > last.map(|t| t + 100)
        })
        .await;
    };
    looked_again(&core).await;
    assert!(torrents(&core).is_empty());
    core.shutdown().await.unwrap();

    let core = Core::start(cfg).await.unwrap();
    // Another label starts it again, at the quick pace.
    f.options.label = Some("later".into());
    watch(&core, QUICK, vec![f.clone()]).await.unwrap();
    looked_again(&core).await;
    looked_again(&core).await;
    assert!(torrents(&core).is_empty());

    // Taking the folder out of the settings forgets its files, so put back it starts afresh.
    let (_, other) = folder(root.path(), "other");
    watch(&core, QUICK, vec![other]).await.unwrap();
    until("the other one is watched instead", || {
        core.watch_folder_status()[0].checked_at.is_some()
    })
    .await;
    watch(&core, QUICK, vec![f.clone()]).await.unwrap();
    until("it is added again", || torrents(&core).len() == 1).await;
    let key = only(&core);
    core.remove(&key, false).await.unwrap();
    let away = root.path().join("away");
    std::fs::rename(&dir, &away).unwrap();
    until("the folder is missed", || {
        core.watch_folder_status()[0].problem.is_some()
    })
    .await;
    std::fs::rename(&away, &dir).unwrap();
    until("it is back", || {
        core.watch_folder_status()[0].problem.is_none()
    })
    .await;
    looked_again(&core).await;
    assert!(torrents(&core).is_empty());

    // A new file by the same name is another matter.
    std::fs::write(&path, torrent("another one")).unwrap();
    until("the new file is added", || torrents(&core).len() == 1).await;
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_whose_torrents_couldnt_be_added_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let (dir, good) = folder(root.path(), "watch");
    let change = |change: fn(&mut WatchFolder)| {
        let mut f = good.clone();
        change(&mut f);
        f
    };
    let mut downloads = good.clone();
    downloads.path = cfg.download_dir.to_str().unwrap().to_owned();
    for bad in [
        vec![change(|f| f.path = "watch".into())],
        vec![change(|f| f.space = 99)],
        vec![change(|f| {
            f.options.save_path = Some("not/a/full/path".into());
        })],
        vec![change(|f| f.options.tags = vec!["x".repeat(1000)])],
        vec![downloads],
        vec![good.clone(), good.clone()],
    ] {
        let r = watch(&core, QUICK, bad.clone()).await;
        assert!(matches!(r, Err(CoreError::InvalidRequest(_))), "{bad:?}");
    }

    // A space deleted later stops its folder, but not other changes to the settings.
    let space = core
        .create_space(
            serde_json::from_value::<CreateSpaceRequest>(
                serde_json::json!({ "slug": "films", "name": "Films" }),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let mut f = good.clone();
    f.space = space.id;
    watch(&core, QUICK, vec![f]).await.unwrap();
    core.delete_space(space.id).await.unwrap();
    std::fs::write(dir.join("a.torrent"), torrent("a")).unwrap();
    until("the folder says so", || {
        core.watch_folder_status()[0].problem.is_some()
    })
    .await;
    assert!(dir.join("a.torrent").exists());
    let mut s = core.settings();
    s.upload_rate = 1000;
    core.set_settings(s).await.unwrap();
    core.shutdown().await.unwrap();
}
