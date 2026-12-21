//! Files new torrents leave out, through the core: every way a torrent arrives, the reason
//! each file keeps, and a torrent with nothing left to download.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::files::SkipFiles;
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, FilePriority, TorrentDetail, TorrentState};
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

fn torrent(name: &str) -> Vec<u8> {
    let file = |path: &[&str]| FileSource::from_bytes(path, name.repeat(4_000).into_bytes());
    TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .file(file(&["a.mkv"]))
        .file(file(&["b.nfo"]))
        .file(file(&["Sample", "a.mkv"]))
        .build()
        .unwrap()
}

fn add(bytes: &[u8]) -> AddTorrentRequest {
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

async fn skip(core: &Core, patterns: &[&str]) {
    let mut s = core.settings();
    s.skip_files = SkipFiles {
        enabled: true,
        patterns: patterns.iter().map(|&p| p.to_owned()).collect(),
    };
    core.set_settings(s).await.unwrap();
}

/// Every file's name, whether it is downloaded, and the pattern that skipped it.
fn files(d: &TorrentDetail) -> Vec<(&str, bool, Option<&str>)> {
    d.files
        .iter()
        .map(|f| (f.path.as_str(), f.priority > 0, f.skipped_by.as_deref()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patterns_skip_files_and_say_so() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut bad = core.settings();
    bad.skip_files.patterns = vec!["[a".into()];
    assert!(core.set_settings(bad).await.is_err());
    skip(&core, &["*.nfo", "**/sample/**"]).await;

    // The preview says which, and changes nothing.
    let one = torrent("One");
    let preview = core
        .inspect(&add(&one).source, &[DEFAULT_SPACE], &[DEFAULT_SPACE])
        .await
        .unwrap();
    let why: Vec<_> = preview
        .files
        .iter()
        .map(|f| f.skipped_by.as_deref())
        .collect();
    assert_eq!(why, [None, Some("*.nfo"), Some("**/sample/**")]);

    let id = core.add(DEFAULT_SPACE, add(&one)).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(
        files(&d),
        [
            ("One/a.mkv", true, None),
            ("One/b.nfo", false, Some("*.nfo")),
            ("One/Sample/a.mkv", false, Some("**/sample/**")),
        ]
    );
    assert!(!d.summary.all_skipped);
    assert_ne!(d.summary.state, TorrentState::Paused);

    // One that is wanted after all has no reason left, also after skipping it by hand.
    for priority in [4, 0] {
        let update = FilePriority { index: 1, priority };
        core.set_file_priorities(&k(&id), &[update]).await.unwrap();
    }
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(files(&d)[1], ("One/b.nfo", false, None));

    // Priorities are somebody's choice, unless the request says to apply both.
    let chosen = AddTorrentRequest {
        file_priorities: Some(vec![0, 4, 4]),
        ..add(&torrent("Two"))
    };
    let id = core.add(DEFAULT_SPACE, chosen).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(files(&d)[1], ("Two/b.nfo", true, None));
    let both = AddTorrentRequest {
        file_priorities: Some(vec![0, 4, 4]),
        skip_files: Some(true),
        ..add(&torrent("Three"))
    };
    let id = core.add(DEFAULT_SPACE, both).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(files(&d)[0], ("Three/a.mkv", false, None));
    assert_eq!(files(&d)[1], ("Three/b.nfo", false, Some("*.nfo")));

    // Not this time.
    let all = AddTorrentRequest {
        skip_files: Some(false),
        ..add(&torrent("Four"))
    };
    let four = core.add(DEFAULT_SPACE, all).await.unwrap();
    let d = core.detail(&k(&four)).await.unwrap();
    assert!(d.files.iter().all(|f| f.priority > 0));

    // The reasons outlast a restart, and torrents here keep their files when patterns change.
    skip(&core, &["*.mkv"]).await;
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert_eq!(files(&d)[1], ("Three/b.nfo", false, Some("*.nfo")));
    let d = core.detail(&k(&four)).await.unwrap();
    assert!(d.files.iter().all(|f| f.priority > 0));
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_with_every_file_skipped_is_stopped_and_says_why() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    skip(&core, &["*"]).await;
    let id = core.add(DEFAULT_SPACE, add(&torrent("One"))).await.unwrap();
    let s = core.store().get(&k(&id)).unwrap();
    assert!(s.all_skipped);
    assert_eq!((s.state, s.completed_at), (TorrentState::Paused, None));

    // Wanting a file again makes it an ordinary stopped torrent.
    let update = FilePriority {
        index: 0,
        priority: 4,
    };
    core.set_file_priorities(&k(&id), &[update]).await.unwrap();
    let d = core.detail(&k(&id)).await.unwrap();
    assert!(d.files[0].priority > 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while core.store().get(&k(&id)).unwrap().all_skipped {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.shutdown().await.unwrap();
}

/// A magnet link's files are only known later: its choice is kept until then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnets_skip_once_their_files_are_known() {
    let root = tempfile::tempdir().unwrap();
    let seeder = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let magnet = |name: &str| {
        let t = Arc::new(Torrent::from_bytes(&torrent(name)).unwrap());
        let hash = t.info.info_hashes().get_v1().unwrap().to_hex();
        // It has the metadata, and none of the data.
        let dir = root.path().join("seeder");
        seeder.add_torrent(AddTorrent::new(t, dir)).unwrap();
        AddTorrentRequest::new(AddSource::Magnet {
            uri: format!("magnet:?xt=urn:btih:{hash}&x.pe={}", seeder.listen_addr()),
        })
    };
    let core = Core::start(config(root.path())).await.unwrap();
    let known = async |id: &str| {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let d = core.detail(&k(id)).await.unwrap();
            if !d.files.is_empty() {
                return d;
            }
            assert!(tokio::time::Instant::now() < deadline, "no metadata");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };

    skip(&core, &["*.nfo"]).await;
    let id = core.add(DEFAULT_SPACE, magnet("One")).await.unwrap();
    let d = known(&id).await;
    assert_eq!(files(&d)[0], ("One/a.mkv", true, None));
    assert_eq!(files(&d)[1], ("One/b.nfo", false, Some("*.nfo")));

    let all = AddTorrentRequest {
        skip_files: Some(false),
        ..magnet("Two")
    };
    let id = core.add(DEFAULT_SPACE, all).await.unwrap();
    let d = known(&id).await;
    assert!(d.files.iter().all(|f| f.priority > 0), "{:?}", files(&d));

    skip(&core, &["*"]).await;
    let id = core.add(DEFAULT_SPACE, magnet("Three")).await.unwrap();
    let d = known(&id).await;
    assert!(d.files.iter().all(|f| f.priority == 0));
    assert!(d.summary.all_skipped);
    assert_eq!(d.summary.state, TorrentState::Paused);
    core.shutdown().await.unwrap();
}
