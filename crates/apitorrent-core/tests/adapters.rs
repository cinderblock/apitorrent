//! Pack switchover with a tracker adapter: the adapter, not the built-in patterns, decides
//! what "unregistered" means for its tracker, and names the pack that replaces unregistered
//! single episodes; the core adds the pack, which reuses the singles' files and supersedes
//! them, and then retires them.
//!
//! The adapter here is a fake in Rust; `apitorrent-plugins` tests the same trait over a
//! JavaScript plugin (`tests/roles.rs`).

use apitorrent_types::spaces::DEFAULT_SPACE;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_plugin_api::{
    BoxFuture, PackQuery, TorrentUpdate, TrackerAdapters, UnregisteredQuery, UpdateFetch,
};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::library::UpdatedVersions;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState};
use base64::Engine as _;

fn config(root: &std::path::Path) -> CoreConfig {
    CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    }
}

async fn wait_for(core: &Core, id: &str, state: TorrentState) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !core.store().get(&k(id)).is_some_and(|s| s.state == state) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {state:?}: {:?}",
            core.store().get(&k(id))
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// An HTTP tracker on 127.0.0.1 that fails every announce with `reason`.
async fn failing_tracker(reason: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = format!("d14:failure reason{}:{reason}e", reason.len());
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/announce")
}

fn add_bytes(bytes: &[u8]) -> AddTorrentRequest {
    AddTorrentRequest {
        label: Some("tv".into()),
        tags: vec!["hd".into()],
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }
}

/// Covers one tracker; "replaced by" means gone there; knows one pack.
struct FakeAdapter {
    tracker: String,
    pack: Vec<u8>,
    pack_queries: Mutex<Vec<PackQuery>>,
}

impl TrackerAdapters for FakeAdapter {
    fn covers(&self, tracker: &str) -> bool {
        tracker == self.tracker
    }

    fn unregistered(&self, q: UnregisteredQuery) -> BoxFuture<Option<bool>> {
        let covered = q.tracker == self.tracker;
        Box::pin(async move { covered.then(|| q.message.contains("replaced by")) })
    }

    fn find_pack(&self, q: PackQuery) -> BoxFuture<Option<AddSource>> {
        let known = q.files.iter().all(|f| f.path.starts_with("Show.S01E"));
        self.pack_queries.lock().unwrap().push(q);
        let data = base64::engine::general_purpose::STANDARD.encode(&self.pack);
        Box::pin(async move { known.then_some(AddSource::TorrentFile { data }) })
    }

    fn find_update(&self, _: PackQuery) -> BoxFuture<Option<TorrentUpdate>> {
        Box::pin(async { None })
    }

    fn fetch_update(&self, _: UpdateFetch) -> BoxFuture<Option<AddSource>> {
        Box::pin(async { None })
    }
}

/// Covers one tracker, where every failure means gone; knows one newer version.
struct Updates {
    tracker: String,
    newer: TorrentUpdate,
    torrent: Vec<u8>,
    fetches: Mutex<Vec<UpdateFetch>>,
}

impl TrackerAdapters for Updates {
    fn covers(&self, tracker: &str) -> bool {
        tracker == self.tracker
    }

    fn unregistered(&self, _: UnregisteredQuery) -> BoxFuture<Option<bool>> {
        Box::pin(async { Some(true) })
    }

    fn find_pack(&self, _: PackQuery) -> BoxFuture<Option<AddSource>> {
        Box::pin(async { None })
    }

    fn find_update(&self, _: PackQuery) -> BoxFuture<Option<TorrentUpdate>> {
        let newer = self.newer.clone();
        Box::pin(async move { Some(newer) })
    }

    fn fetch_update(&self, fetch: UpdateFetch) -> BoxFuture<Option<AddSource>> {
        self.fetches.lock().unwrap().push(fetch);
        let data = base64::engine::general_purpose::STANDARD.encode(&self.torrent);
        Box::pin(async move { Some(AddSource::TorrentFile { data }) })
    }
}

async fn set_updated(core: &Core, to: UpdatedVersions) {
    let mut s = core.settings();
    s.library.updated_versions = to;
    core.set_settings(s).await.unwrap();
}

/// Run passes until none of these torrents is left.
async fn until_removed(core: &Core, ids: &[String]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while ids.iter().any(|id| core.store().get(&k(id)).is_some()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the old versions were never removed"
        );
        core.retire_superseded().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_torrent_is_linked_to_its_newer_version() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let tracker = failing_tracker("not on whitelist").await;
    let build = |name: &str, data: &[u8], tracker: Option<&str>| {
        let mut b = TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], data.to_vec()));
        if let Some(t) = tracker {
            b = b.tracker_tier(vec![t.to_owned()]);
        }
        b.build().unwrap()
    };
    let path = |name: &str| cfg.download_dir.join(name);
    let v2 = vec![2u8; 120_000];
    // The third shares its file with a torrent no tracker dropped.
    let old: [(&str, Vec<u8>); 3] = [
        ("App-1.0.7z", vec![1; 90_000]),
        ("App-1.1.7z", vec![3; 80_000]),
        ("App-1.2.7z", vec![4; 70_000]),
    ];
    let mut olds = Vec::new();
    for (name, data) in &old {
        std::fs::write(path(name), data).unwrap();
        let id = core
            .add(DEFAULT_SPACE, add_bytes(&build(name, data, Some(&tracker))))
            .await
            .unwrap();
        wait_for(&core, &id, TorrentState::Seeding).await;
        olds.push(id);
    }
    let sharing = TorrentBuilder::new(old[2].0, Version::V1)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&[], old[2].1.clone()))
        .build()
        .unwrap();
    let sharing = core.add(DEFAULT_SPACE, add_bytes(&sharing)).await.unwrap();
    wait_for(&core, &sharing, TorrentState::Seeding).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    for id in &olds {
        while core.detail(&k(id)).await.unwrap().tracker_status[0]
            .error
            .is_none()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "no announce failure"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    let torrent = build("App-2.0.7z", &v2, None);
    let hash = apitorrent_metainfo::Torrent::from_bytes(&torrent)
        .unwrap()
        .info
        .info_hashes()
        .get_v1()
        .unwrap()
        .to_hex();
    let adapter = Arc::new(Updates {
        tracker,
        newer: TorrentUpdate {
            info_hash: hash.to_uppercase(),
            name: "App-2.0".into(),
        },
        torrent,
        fetches: Mutex::new(Vec::new()),
    });
    core.set_tracker_adapters(Some(adapter.clone()));
    set_updated(&core, UpdatedVersions::RemoveDeleteFiles).await;

    // Added once and linked from each. It has no data yet, so nothing is removed.
    for _ in 0..3 {
        core.retire_superseded().await;
    }
    assert_eq!(adapter.fetches.lock().unwrap().len(), 1, "then it is here");
    let new = core
        .list(None)
        .into_iter()
        .find(|t| t.name == "App-2.0.7z")
        .expect("the newer version was added");
    assert_eq!(new.label.as_deref(), Some("tv"), "the old one's label");
    assert_eq!(new.tags, ["hd"], "the old one's tags");
    for id in &olds {
        let s = core.store().get(&k(id)).expect("kept until then");
        assert_eq!(s.superseded_by.as_ref(), Some(&new.id));
        assert!(s.superseded_by_update);
    }
    assert!(old.iter().all(|(name, _)| path(name).exists()));

    // Complete, but told to keep the old ones.
    set_updated(&core, UpdatedVersions::KeepSeeding).await;
    std::fs::write(path("App-2.0.7z"), &v2).unwrap();
    core.recheck(&k(&new.id)).await.unwrap();
    wait_for(&core, &new.id, TorrentState::Seeding).await;
    core.retire_superseded().await;
    assert!(olds.iter().all(|id| core.store().get(&k(id)).is_some()));

    // The links survive a restart.
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg.clone()).await.unwrap();
    core.set_tracker_adapters(Some(adapter));
    wait_for(&core, &new.id, TorrentState::Seeding).await;
    assert!(core.store().get(&k(&olds[0])).unwrap().superseded_by_update);

    set_updated(&core, UpdatedVersions::RemoveDeleteFiles).await;
    until_removed(&core, &olds).await;
    assert!(!path(old[0].0).exists() && !path(old[1].0).exists());
    assert!(path(old[2].0).exists(), "another torrent uses this one");
    assert!(core.store().get(&k(&sharing)).is_some());
    assert_eq!(std::fs::read(path("App-2.0.7z")).unwrap(), v2);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracker_adapter_finds_the_pack_and_retires_the_singles() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let ep = |seed: u32, len: u32| -> Vec<u8> {
        (0..len)
            .map(|i| u8::try_from((i * 13 + seed) % 251).unwrap())
            .collect()
    };
    let (e1, e2) = (ep(3, 120_000), ep(4, 70_000));
    // Words the built-in patterns don't know.
    let tracker = failing_tracker("replaced by season pack 1234").await;
    let single = |name: &str, data: &[u8]| {
        TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], data.to_vec()))
            .tracker_tier(vec![tracker.clone()])
            .build()
            .unwrap()
    };
    std::fs::write(cfg.download_dir.join("Show.S01E01.mkv"), &e1).unwrap();
    std::fs::write(cfg.download_dir.join("Show.S01E02.mkv"), &e2).unwrap();
    let s1 = core
        .add(DEFAULT_SPACE, add_bytes(&single("Show.S01E01.mkv", &e1)))
        .await
        .unwrap();
    let s2 = core
        .add(DEFAULT_SPACE, add_bytes(&single("Show.S01E02.mkv", &e2)))
        .await
        .unwrap();
    wait_for(&core, &s1, TorrentState::Seeding).await;
    wait_for(&core, &s2, TorrentState::Seeding).await;
    // Both have announced and failed.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    for id in [&s1, &s2] {
        while core.detail(&k(id)).await.unwrap().tracker_status[0]
            .error
            .is_none()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "no announce failure"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // Without an adapter the message means nothing: nothing changes.
    core.retire_superseded().await;
    assert!(core.store().get(&k(&s1)).is_some() && core.store().get(&k(&s2)).is_some());

    let pack_bytes = TorrentBuilder::new("Show Season 1", Version::V1)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&["Show.S01E01.mkv"], e1.clone()))
        .file(FileSource::from_bytes(&["Show.S01E02.mkv"], e2.clone()))
        .build()
        .unwrap();
    let adapter = Arc::new(FakeAdapter {
        tracker: tracker.clone(),
        pack: pack_bytes,
        pack_queries: Mutex::new(Vec::new()),
    });
    core.set_tracker_adapters(Some(adapter.clone()));

    // One that is only on I2P isn't asked about: adapters use the ordinary network.
    core.set_network(&k(&s1), TorrentNetwork::I2p)
        .await
        .unwrap();
    core.set_network(&k(&s2), TorrentNetwork::I2p)
        .await
        .unwrap();
    core.retire_superseded().await;
    assert!(adapter.pack_queries.lock().unwrap().is_empty());
    for id in [&s1, &s2] {
        core.set_network(&k(id), TorrentNetwork::Internet)
            .await
            .unwrap();
        while core.detail(&k(id)).await.unwrap().tracker_status[0]
            .error
            .is_none()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "no announce failure once back"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // The adapter calls both singles unregistered; neither is superseded yet, so it is
    // asked for their pack, which the core adds (once: the second add is a duplicate).
    core.retire_superseded().await;
    let queries = adapter.pack_queries.lock().unwrap().clone();
    assert_eq!(queries.len(), 2, "{queries:?}");
    assert_eq!(queries[0].tracker, tracker);
    assert_eq!(queries[0].files.len(), 1);
    let pack = core
        .list(None)
        .into_iter()
        .find(|t| t.name == "Show Season 1")
        .expect("the pack was added");
    assert_eq!(pack.label.as_deref(), Some("tv"), "the singles' label");
    assert_eq!(pack.tags, ["hd"], "the singles' tags");
    // No peers: it can only finish from the library.
    wait_for(&core, &pack.id, TorrentState::Seeding).await;
    assert_eq!(core.store().get(&k(&pack.id)).unwrap().downloaded, 0);

    // Once the pack supersedes them, the next passes retire both singles; their files stay.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while core.store().get(&k(&s1)).is_some() || core.store().get(&k(&s2)).is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the singles were never retired: {:?} {:?}",
            core.store().get(&k(&s1)),
            core.store().get(&k(&s2))
        );
        core.retire_superseded().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(cfg.download_dir.join("Show.S01E01.mkv").exists());
    assert!(cfg.download_dir.join("Show.S01E02.mkv").exists());
    // Each torrent was asked about once, however many passes ran.
    assert_eq!(adapter.pack_queries.lock().unwrap().len(), 2);
    assert_eq!(
        core.store().get(&k(&pack.id)).unwrap().state,
        TorrentState::Seeding
    );
    core.shutdown().await.unwrap();
}

/// A torrent in the default space.
#[allow(dead_code)]
fn k(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id)
}
