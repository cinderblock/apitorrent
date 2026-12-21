//! A torrent's life through the core: add, check, persist, restart, restore, remove.

use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::tags::TagEdit;
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::{
    AddSource, AddTorrentRequest, FilePlacement, FilePriority, QueueMove, TorrentState,
};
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
    loop {
        if core.store().get(&k(id)).is_some_and(|s| s.state == state) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {state:?}: {:?}",
            core.store().get(&k(id))
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_restart_remove() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let data: Vec<u8> = (0..300_000u32)
        .map(|i| u8::try_from(i % 241).unwrap())
        .collect();
    let torrent = TorrentBuilder::new("payload", Version::Hybrid)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&["a.bin"], data.clone()))
        .file(FileSource::from_bytes(&["b.bin"], data[..1234].to_vec()))
        .build()
        .unwrap();
    // The files are already in place, so the check should find the torrent complete.
    let dir = cfg.download_dir.join("payload");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.bin"), &data).unwrap();
    std::fs::write(dir.join("b.bin"), &data[..1234]).unwrap();

    let core = Core::start(cfg.clone()).await.unwrap();
    let req = AddTorrentRequest {
        label: Some("test".into()),
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&torrent),
        })
    };
    let id = core.add(DEFAULT_SPACE, req.clone()).await.unwrap();
    assert!(matches!(
        core.add(DEFAULT_SPACE, req).await,
        Err(CoreError::Duplicate)
    ));
    wait_for(&core, &id, TorrentState::Seeding).await;
    let completed_at = wait_completed(&core, &id).await;

    let detail = core.detail(&k(&id)).await.unwrap();
    assert_eq!(detail.files.len(), 2);
    assert!(
        detail
            .files
            .iter()
            .all(|f| (f.progress - 1.0).abs() < f64::EPSILON)
    );
    assert!(detail.magnet.starts_with("magnet:?xt=urn:btih:"));
    assert!(
        detail
            .files
            .iter()
            .all(|f| f.placement == FilePlacement::Save)
    );

    // Deselecting b.bin moves it to the held area in the data directory.
    let b = detail
        .files
        .iter()
        .find(|f| f.path.ends_with("b.bin"))
        .unwrap()
        .index;
    core.set_file_priorities(
        &k(&id),
        &[FilePriority {
            index: b,
            priority: 0,
        }],
    )
    .await
    .unwrap();
    let held = cfg
        .data_dir
        .join("held")
        .join(&id)
        .join("payload")
        .join("b.bin");
    for _ in 0..200 {
        if held.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(held.exists(), "b.bin is held");
    assert!(
        !dir.join("b.bin").exists(),
        "and gone from the save directory"
    );

    core.pause(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Paused).await;
    core.shutdown().await.unwrap();
    drop(core);

    // Restart: the torrent comes back paused, from resume data rather than a recheck.
    let core = Core::start(cfg.clone()).await.unwrap();
    let s = core.store().get(&k(&id)).expect("restored");
    assert_eq!(s.state, TorrentState::Paused);
    assert_eq!(s.label.as_deref(), Some("test"));
    assert_eq!(s.pieces_have, s.pieces_total);
    assert_eq!(s.completed_at, Some(completed_at));
    let detail = core.detail(&k(&id)).await.unwrap();
    let held_file = detail.files.iter().find(|f| f.index == b).unwrap();
    assert_eq!(
        held_file.placement,
        FilePlacement::Held,
        "placements survive a restart"
    );
    core.resume(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;

    core.remove(&k(&id), true).await.unwrap();
    assert!(core.store().get(&k(&id)).is_none());
    assert!(!dir.exists(), "files and the emptied directory are deleted");
    assert!(!held.exists(), "held copies are deleted with the torrent");
    assert!(matches!(
        core.pause(&k(&id)).await,
        Err(CoreError::NotFound)
    ));
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_input_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let bad = AddTorrentRequest::new;
    let e = core
        .add(
            DEFAULT_SPACE,
            bad(AddSource::TorrentFile { data: "!!!".into() }),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), "invalid_request");
    let e = core
        .add(
            DEFAULT_SPACE,
            bad(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(b"d4:infoi1ee"),
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), "invalid_torrent");
    core.shutdown().await.unwrap();
}

fn small_torrent(name: &str, fill: u8) -> Vec<u8> {
    TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], vec![fill; 40_000]))
        .build()
        .unwrap()
}

fn add_req(bytes: &[u8], label: Option<&str>) -> AddTorrentRequest {
    AddTorrentRequest {
        label: label.map(str::to_owned),
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }
}

/// The queue lets only the first downloads run, follows queue moves, settings persist, and
/// labels pick groups.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_settings_and_groups() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();

    let mut settings = core.settings();
    settings.queue.max_active_downloads = 1;
    settings.download_rate = 5 * 1024 * 1024;
    settings.groups.push(apitorrent_types::GroupSettings {
        name: "linux".into(),
        labels: vec!["iso".into()],
        download_rate: 1024 * 1024,
        upload_rate: 0,
        max_connections: 10,
        seed_limits: None,
        file_order: None,
        move_completed: None,
        unpack: None,
    });
    core.set_settings(settings.clone()).await.unwrap();

    // Neither has peers, so both stay downloading; only the first may run.
    let a = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("a", 1), Some("iso")))
        .await
        .unwrap();
    let b = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("b", 2), None))
        .await
        .unwrap();
    wait_for(&core, &b, TorrentState::Queued).await;
    wait_for(&core, &a, TorrentState::Downloading).await;
    assert_eq!(
        core.store().get(&k(&a)).unwrap().group.as_deref(),
        Some("linux")
    );
    assert_eq!(core.store().get(&k(&b)).unwrap().group, None);

    // Moving b to the top swaps them.
    core.queue_move(&k(&b), QueueMove::Top).await.unwrap();
    wait_for(&core, &a, TorrentState::Queued).await;
    wait_for(&core, &b, TorrentState::Downloading).await;
    assert_eq!(core.store().get(&k(&b)).unwrap().queue_position, 0);

    // Relabelling moves a torrent between groups.
    core.set_label(&k(&b), Some("iso".into())).await.unwrap();
    assert_eq!(
        core.store().get(&k(&b)).unwrap().group.as_deref(),
        Some("linux")
    );

    // A user pause takes a torrent out of the queue, freeing its slot.
    core.pause(&k(&b)).await.unwrap();
    wait_for(&core, &a, TorrentState::Downloading).await;
    wait_for(&core, &b, TorrentState::Paused).await;

    // Per-torrent limits are stored.
    let limits = apitorrent_types::TorrentLimits {
        download_rate: 1000,
        upload_rate: 2000,
        max_connections: Some(5),
        upload_slots: Some(2),
    };
    core.set_torrent_limits(&k(&a), limits).await.unwrap();
    core.shutdown().await.unwrap();
    drop(core);

    // Everything survives a restart.
    let core = Core::start(cfg).await.unwrap();
    assert_eq!(core.settings(), settings);
    assert_eq!(core.detail(&k(&a)).await.unwrap().limits, limits);
    assert_eq!(core.store().get(&k(&b)).unwrap().queue_position, 0);
    assert_eq!(
        core.store().get(&k(&b)).unwrap().state,
        TorrentState::Paused
    );
    wait_for(&core, &a, TorrentState::Downloading).await;

    // Invalid settings are refused.
    let mut bad = core.settings();
    bad.groups.push(bad.groups[0].clone());
    assert!(core.set_settings(bad).await.is_err());
    core.shutdown().await.unwrap();
}

/// With slow torrents ignored, a torrent with no peers frees its download slot once it
/// has been slow long enough, so the next one starts. The total limit still holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_torrents_free_their_queue_slots() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();

    let mut settings = core.settings();
    settings.queue.max_active_downloads = 1;
    settings.queue.ignore_slow = true;
    settings.queue.slow_after_secs = 2;
    core.set_settings(settings.clone()).await.unwrap();

    let a = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("a", 1), None))
        .await
        .unwrap();
    let b = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("b", 2), None))
        .await
        .unwrap();
    // At first a holds the only slot: it hasn't had time to prove itself slow.
    wait_for(&core, &a, TorrentState::Downloading).await;
    assert_eq!(
        core.store().get(&k(&b)).unwrap().state,
        TorrentState::Queued
    );
    // Neither has peers, so a turns slow and b starts. Then b turns slow too, and both run.
    wait_for(&core, &b, TorrentState::Downloading).await;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert_eq!(
        core.store().get(&k(&a)).unwrap().state,
        TorrentState::Downloading
    );
    assert_eq!(
        core.store().get(&k(&b)).unwrap().state,
        TorrentState::Downloading
    );

    // A total limit binds slow torrents too: the first in queue order keeps running.
    settings.queue.max_active = 1;
    core.set_settings(settings.clone()).await.unwrap();
    wait_for(&core, &b, TorrentState::Queued).await;
    assert_eq!(
        core.store().get(&k(&a)).unwrap().state,
        TorrentState::Downloading
    );

    // Turning the option off puts the download limit back in charge.
    settings.queue.max_active = 0;
    settings.queue.ignore_slow = false;
    core.set_settings(settings).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        core.store().get(&k(&a)).unwrap().state,
        TorrentState::Downloading
    );
    assert_eq!(
        core.store().get(&k(&b)).unwrap().state,
        TorrentState::Queued
    );
    core.shutdown().await.unwrap();
}

/// A magnet link: the metadata comes from a peer, the torrent downloads, and after a
/// restart it is an ordinary torrent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_start_skips_the_queue_and_survives_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut settings = core.settings();
    settings.queue.max_active_downloads = 1;
    core.set_settings(settings).await.unwrap();

    let a = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("a", 1), None))
        .await
        .unwrap();
    let b = core
        .add(DEFAULT_SPACE, add_req(&small_torrent("b", 2), None))
        .await
        .unwrap();
    let c = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest {
                paused: true,
                ..add_req(&small_torrent("c", 3), None)
            },
        )
        .await
        .unwrap();
    // A magnet link waits for its metadata outside the queue, but remembers it.
    let magnet = format!("magnet:?xt=urn:btih:{}", "c".repeat(40));
    let m = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::Magnet { uri: magnet }),
        )
        .await
        .unwrap();
    wait_for(&core, &a, TorrentState::Downloading).await;
    wait_for(&core, &b, TorrentState::Queued).await;

    // The queued one starts, and takes the only slot.
    core.force_start(&k(&b), true).await.unwrap();
    wait_for(&core, &b, TorrentState::Downloading).await;
    wait_for(&core, &a, TorrentState::Queued).await;
    assert!(core.store().get(&k(&b)).unwrap().forced);
    // A paused one starts too, over the limit.
    core.force_start(&k(&c), true).await.unwrap();
    core.force_start(&k(&m), true).await.unwrap();
    wait_for(&core, &c, TorrentState::Downloading).await;
    wait_for(&core, &b, TorrentState::Downloading).await;
    core.shutdown().await.unwrap();

    let core = Core::start(cfg).await.unwrap();
    for id in [&b, &c, &m] {
        assert!(core.store().get(&k(id)).unwrap().forced);
    }
    wait_for(&core, &b, TorrentState::Downloading).await;
    wait_for(&core, &c, TorrentState::Downloading).await;
    wait_for(&core, &a, TorrentState::Queued).await;

    // Pausing ends it: resumed, it waits its turn. So does turning it off.
    core.pause(&k(&b)).await.unwrap();
    core.resume(&k(&b)).await.unwrap();
    assert!(!core.store().get(&k(&b)).unwrap().forced);
    wait_for(&core, &b, TorrentState::Queued).await;
    core.force_start(&k(&c), false).await.unwrap();
    wait_for(&core, &c, TorrentState::Queued).await;
    wait_for(&core, &a, TorrentState::Downloading).await;

    assert!(matches!(
        core.force_start(&k("nope"), true).await,
        Err(CoreError::NotFound)
    ));
    core.shutdown().await.unwrap();
}

async fn tracker_tiers(core: &Core, id: &str) -> Vec<Vec<String>> {
    core.detail(&k(id)).await.unwrap().trackers
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_torrents_get_the_trackers_in_the_settings_unless_private() {
    const OWN: &str = "udp://own.invalid:1/announce";
    const EXTRA: &str = "udp://extra.invalid:1/announce";
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let torrent = |name: &str, private| {
        let bytes = TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], name.as_bytes().to_vec()))
            .tracker_tier(vec![OWN.into()])
            .private(private)
            .build()
            .unwrap();
        add_req(&bytes, None)
    };
    let before = core
        .add(DEFAULT_SPACE, torrent("before", false))
        .await
        .unwrap();
    let mut settings = core.settings();
    settings.new_torrent_trackers = vec![vec![format!(" {EXTRA} "), OWN.into()], Vec::new()];
    core.set_settings(settings.clone()).await.unwrap();
    assert_eq!(
        core.settings().new_torrent_trackers,
        [[EXTRA.to_owned(), OWN.to_owned()]]
    );

    let public = core
        .add(DEFAULT_SPACE, torrent("public", false))
        .await
        .unwrap();
    let private = core
        .add(DEFAULT_SPACE, torrent("private", true))
        .await
        .unwrap();
    let own = vec![vec![OWN.to_owned()]];
    let both = vec![vec![OWN.to_owned()], vec![EXTRA.to_owned()]];
    assert_eq!(tracker_tiers(&core, &before).await, own);
    assert_eq!(tracker_tiers(&core, &public).await, both);
    assert_eq!(tracker_tiers(&core, &private).await, own);

    settings.new_torrent_trackers = vec![vec!["ftp://no.invalid".into()]];
    assert!(matches!(
        core.set_settings(settings.clone()).await,
        Err(CoreError::InvalidRequest(_))
    ));
    // Taking one out of the settings leaves the torrents that have it.
    settings.new_torrent_trackers.clear();
    core.set_settings(settings).await.unwrap();
    core.shutdown().await.unwrap();
    let core = Core::start(cfg).await.unwrap();
    assert_eq!(tracker_tiers(&core, &public).await, both);
    assert_eq!(tracker_tiers(&core, &private).await, own);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnet_link_end_to_end() {
    use apitorrent_engine::{AddTorrent, Session};

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let data: Vec<u8> = (0..200_000u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("linux.iso", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let torrent = std::sync::Arc::new(apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap());

    // An engine session seeds it.
    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::write(seed_dir.path().join("linux.iso"), &data).unwrap();
    let seeder = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;

    let core = Core::start(cfg.clone()).await.unwrap();
    // It gets these once its metadata says it isn't private.
    let mut settings = core.settings();
    settings.new_torrent_trackers = vec![vec!["udp://extra.invalid:1/announce".into()]];
    core.set_settings(settings).await.unwrap();
    let v1 = torrent.info.info_hashes().get_v1().unwrap().to_hex();
    let uri = format!(
        "magnet:?xt=urn:btih:{v1}&dn=Linux&x.pe={}",
        seeder.listen_addr()
    );
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest {
                label: Some("iso".into()),
                tags: vec!["linux".into()],
                ..AddTorrentRequest::new(AddSource::Magnet { uri })
            },
        )
        .await
        .unwrap();
    assert_eq!(id, v1);
    // A tag added while the metadata may still be on its way stays on the torrent.
    let more = TagEdit {
        add: vec!["big".into()],
        ..TagEdit::default()
    };
    core.edit_tags(&k(&id), &more).await.unwrap();
    let s = core.store().get(&k(&id)).unwrap();
    assert!(
        matches!(
            s.state,
            TorrentState::Metadata
                | TorrentState::Checking
                | TorrentState::Downloading
                | TorrentState::Seeding
        ),
        "{s:?}"
    );
    // Its details stay readable throughout: the torrent replaces the pending magnet with no
    // moment in between where it is neither (that was a 404 in the API).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let d = core
            .detail(&k(&id))
            .await
            .expect("details while the metadata arrives");
        if d.summary.state == TorrentState::Seeding {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never finished: {:?}",
            d.summary
        );
        tokio::task::yield_now().await;
    }
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.name, "linux.iso", "the real name replaces the magnet's");
    assert_eq!(s.label.as_deref(), Some("iso"));
    assert_eq!(s.tags, ["big", "linux"]);
    assert_eq!(
        std::fs::read(cfg.download_dir.join("linux.iso")).unwrap(),
        data
    );
    let completed_at = wait_completed(&core, &id).await;
    assert!((s.added_at..=now_ms()).contains(&completed_at));
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(cfg).await.unwrap();
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.name, "linux.iso");
    assert_eq!(s.tags, ["big", "linux"]);
    assert_eq!(s.completed_at, Some(completed_at));
    wait_for(&core, &id, TorrentState::Seeding).await;
    core.shutdown().await.unwrap();
}

/// A magnet link with no reachable peers waits; pausing and removing it works.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_magnet_can_be_paused_and_removed() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Nowhere";
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::Magnet { uri: uri.into() }),
        )
        .await
        .unwrap();
    assert_eq!(
        core.store().get(&k(&id)).unwrap().state,
        TorrentState::Metadata
    );
    assert_eq!(core.store().get(&k(&id)).unwrap().name, "Nowhere");
    let detail = core.detail(&k(&id)).await.unwrap();
    assert_eq!(detail.magnet, uri);
    assert!(detail.files.is_empty());
    core.pause(&k(&id)).await.unwrap();
    assert_eq!(
        core.store().get(&k(&id)).unwrap().state,
        TorrentState::Paused
    );
    core.shutdown().await.unwrap();
    drop(core);

    // It comes back paused, still waiting for metadata.
    let core = Core::start(cfg).await.unwrap();
    assert_eq!(
        core.store().get(&k(&id)).unwrap().state,
        TorrentState::Paused
    );
    core.resume(&k(&id)).await.unwrap();
    assert_eq!(
        core.store().get(&k(&id)).unwrap().state,
        TorrentState::Metadata
    );
    core.remove(&k(&id), true).await.unwrap();
    assert!(core.store().get(&k(&id)).is_none());
    core.shutdown().await.unwrap();
}

/// With native naming, names are kept wherever the save directory's filesystem allows.
/// On NTFS (Windows) the probe finds `:` refused, so the torrent falls back to portable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_naming_follows_the_filesystem() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut settings = core.settings();
    settings.naming = apitorrent_types::NamingPolicy::Native;
    core.set_settings(settings).await.unwrap();

    let data = vec![9u8; 50_000];
    let bytes = TorrentBuilder::new("talk: part 1.mp3", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    // The file is already there under the name the filesystem will get.
    let expected = if cfg!(windows) {
        "talk_ part 1.mp3"
    } else {
        "talk: part 1.mp3"
    };
    std::fs::write(cfg.download_dir.join(expected), &data).unwrap();
    let id = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest::new(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
            }),
        )
        .await
        .unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    let naming = core.detail(&k(&id)).await.unwrap().naming;
    if cfg!(windows) {
        assert_eq!(naming, apitorrent_types::NamingPolicy::Portable);
    } else {
        assert_eq!(naming, apitorrent_types::NamingPolicy::Native);
    }
    core.shutdown().await.unwrap();
}

/// A tracker that answers every announce with a failure: the torrent is unregistered.
async fn unregistered_tracker() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = b"d14:failure reason20:Unregistered torrente";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body).await;
            });
        }
    });
    format!("http://{addr}/announce")
}

/// A tracker that hands out one peer (an IPv4 address) to everyone.
async fn tracker_with_peer(peer: std::net::SocketAddr) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let std::net::SocketAddr::V4(v4) = peer else {
        panic!("IPv4 only")
    };
    let mut compact = v4.ip().octets().to_vec();
    compact.extend_from_slice(&v4.port().to_be_bytes());
    let mut body = b"d8:intervali60e5:peers6:".to_vec();
    body.extend_from_slice(&compact);
    body.push(b'e');
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}/announce")
}

fn add_bytes(bytes: &[u8]) -> AddTorrentRequest {
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

/// The pack case: single episodes are seeding, a season pack with the same files arrives,
/// and it reuses them instead of downloading. The singles are superseded, and one whose
/// tracker says "unregistered" is retired without touching its file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pack_reuses_and_supersedes_single_episodes() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let ep = |seed: u32, len: u32| -> Vec<u8> {
        (0..len)
            .map(|i| u8::try_from((i * 7 + seed) % 251).unwrap())
            .collect()
    };
    let (e1, e2) = (ep(1, 150_000), ep(2, 90_000));
    let tracker = unregistered_tracker().await;

    let single = |name: &str, data: &[u8], tracker: Option<&str>| {
        let mut b = TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], data.to_vec()));
        if let Some(t) = tracker {
            b = b.tracker_tier(vec![t.to_owned()]);
        }
        b.build().unwrap()
    };
    std::fs::write(cfg.download_dir.join("Show.S01E01.mkv"), &e1).unwrap();
    std::fs::write(cfg.download_dir.join("Show.S01E02.mkv"), &e2).unwrap();
    let s1 = core
        .add(
            DEFAULT_SPACE,
            add_bytes(&single("Show.S01E01.mkv", &e1, Some(&tracker))),
        )
        .await
        .unwrap();
    let s2 = core
        .add(
            DEFAULT_SPACE,
            add_bytes(&single("Show.S01E02.mkv", &e2, None)),
        )
        .await
        .unwrap();
    wait_for(&core, &s1, TorrentState::Seeding).await;
    wait_for(&core, &s2, TorrentState::Seeding).await;

    // The pack: the same episodes, under a season directory, at a different alignment.
    let pack_bytes = TorrentBuilder::new("Show Season 1", Version::V1)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&["Show.S01E01.mkv"], e1.clone()))
        .file(FileSource::from_bytes(&["Show.S01E02.mkv"], e2.clone()))
        .build()
        .unwrap();
    let pack = core
        .add(DEFAULT_SPACE, add_bytes(&pack_bytes))
        .await
        .unwrap();
    // No peers at all: it can only finish from the library.
    wait_for(&core, &pack, TorrentState::Seeding).await;
    let season = cfg.download_dir.join("Show Season 1");
    assert_eq!(std::fs::read(season.join("Show.S01E01.mkv")).unwrap(), e1);
    assert_eq!(std::fs::read(season.join("Show.S01E02.mkv")).unwrap(), e2);
    assert_eq!(
        core.store().get(&k(&pack)).unwrap().downloaded,
        0,
        "nothing downloaded"
    );
    // Supersession waits for the pack's check to prove the files, then lands within a
    // refresh.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while core.store().get(&k(&s2)).unwrap().superseded_by.is_none() {
        assert!(tokio::time::Instant::now() < deadline, "never superseded");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        core.store().get(&k(&s1)).unwrap().superseded_by.as_deref(),
        Some(pack.as_str())
    );
    assert_eq!(
        core.store().get(&k(&s2)).unwrap().superseded_by.as_deref(),
        Some(pack.as_str())
    );

    // Episode 1's tracker calls it unregistered: it is retired, its file stays.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while core.store().get(&k(&s1)).is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "episode 1 was never retired"
        );
        core.retire_superseded().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        cfg.download_dir.join("Show.S01E01.mkv").exists(),
        "retiring keeps the file"
    );
    assert!(
        core.store().get(&k(&s2)).is_some(),
        "episode 2's tracker is fine"
    );
    assert_eq!(
        core.store().get(&k(&pack)).unwrap().state,
        TorrentState::Seeding
    );
    core.shutdown().await.unwrap();
}

/// A repack that changed one piece reuses the rest of the old file: only that piece is
/// downloaded, the old torrent's file is untouched, and the repack doesn't supersede the
/// old torrent, since their files differ. Two variants: the changed piece is one the
/// sampling misses (the file is hard-linked, and the engine unshares it before writing),
/// and one it catches (the file is copied).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repack_downloads_only_what_changed() {
    use apitorrent_engine::{AddTorrent, Session};

    const PIECE: usize = 16 * 1024;
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let old: Vec<u8> = (0..PIECE * 20)
        .map(|i| u8::try_from((i * 13 + 5) % 251).unwrap())
        .collect();
    let single = TorrentBuilder::new("show.mkv", Version::V1)
        .piece_length(PIECE as u64)
        .file(FileSource::from_bytes(&[], old.clone()))
        .build()
        .unwrap();
    std::fs::write(cfg.download_dir.join("show.mkv"), &old).unwrap();
    let s = core.add(DEFAULT_SPACE, add_bytes(&single)).await.unwrap();
    wait_for(&core, &s, TorrentState::Seeding).await;

    let seeder = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let tracker = tracker_with_peer(seeder.listen_addr()).await;

    // Of 20 pieces, the sampling reads 0, 2, 5, 8, 10, 13, 16 and 19.
    for (dir, changed) in [("Repack A", 9usize), ("Repack B", 10)] {
        let mut new = old.clone();
        for b in &mut new[PIECE * changed..PIECE * (changed + 1)] {
            *b = b.wrapping_add(1);
        }
        let bytes = TorrentBuilder::new(dir, Version::V1)
            .piece_length(PIECE as u64)
            .file(FileSource::from_bytes(&["show.mkv"], new.clone()))
            .tracker_tier(vec![tracker.clone()])
            .build()
            .unwrap();
        let torrent =
            std::sync::Arc::new(apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap());
        let seed_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(seed_dir.path().join(dir)).unwrap();
        std::fs::write(seed_dir.path().join(dir).join("show.mkv"), &new).unwrap();
        let seed = seeder
            .add_torrent(AddTorrent::new(torrent, seed_dir.path().to_path_buf()))
            .unwrap();
        seed.wait_finished().await;

        let id = core.add(DEFAULT_SPACE, add_bytes(&bytes)).await.unwrap();
        wait_for(&core, &id, TorrentState::Seeding).await;

        let path = cfg.download_dir.join(dir).join("show.mkv");
        assert_eq!(std::fs::read(&path).unwrap(), new, "{dir}");
        let downloaded = core.store().get(&k(&id)).unwrap().downloaded;
        assert!(
            downloaded >= PIECE as u64 && downloaded < 3 * PIECE as u64,
            "{dir}: downloaded {downloaded} bytes, expected about one piece"
        );
        assert_eq!(
            std::fs::read(cfg.download_dir.join("show.mkv")).unwrap(),
            old,
            "{dir}: the old torrent's file must not change"
        );
        // Settling happens within a refresh after the check; give it a few.
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(
            core.store().get(&k(&s)).unwrap().superseded_by,
            None,
            "{dir}"
        );
    }
    core.shutdown().await.unwrap();
}

/// A v1 torrent's file is fingerprinted, the fingerprint survives a restart, and a later
/// v2 torrent of the same file, under another name, reuses it with nothing downloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fingerprints_let_v2_torrents_reuse_v1_files() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let data: Vec<u8> = (0..150_000u32)
        .map(|i| u8::try_from((i * 11 + 3) % 251).unwrap())
        .collect();
    let v1 = TorrentBuilder::new("old.iso", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    std::fs::write(cfg.download_dir.join("old.iso"), &data).unwrap();
    let old = core.add(DEFAULT_SPACE, add_bytes(&v1)).await.unwrap();
    wait_for(&core, &old, TorrentState::Seeding).await;
    assert_eq!(core.fingerprint_now().await, 1);
    assert_eq!(core.fingerprint_now().await, 0, "nothing left to do");
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(cfg.clone()).await.unwrap();
    wait_for(&core, &old, TorrentState::Seeding).await;
    assert_eq!(core.fingerprint_now().await, 0, "the fingerprint was kept");
    let v2 = TorrentBuilder::new("new.iso", Version::V2)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    let new = core.add(DEFAULT_SPACE, add_bytes(&v2)).await.unwrap();
    // No peers: it can only finish from the library.
    wait_for(&core, &new, TorrentState::Seeding).await;
    assert_eq!(
        std::fs::read(cfg.download_dir.join("new.iso")).unwrap(),
        data
    );
    assert_eq!(core.store().get(&k(&new)).unwrap().downloaded, 0);
    core.shutdown().await.unwrap();
}

/// Seed limits: a torrent that has uploaded its own size reaches a ratio of 1 and pauses.
/// Resumed by hand it seeds on; changing its limits lets them act again; "remove" removes
/// it and keeps its file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_limits_pause_then_remove() {
    use apitorrent_engine::{AddTorrent, Session};
    use apitorrent_types::{SeedLimitAction, SeedLimits};

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let data: Vec<u8> = (0..120_000u32)
        .map(|i| u8::try_from((i * 17 + 1) % 251).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("share.bin", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    std::fs::write(cfg.download_dir.join("share.bin"), &data).unwrap();
    let id = core.add(DEFAULT_SPACE, add_bytes(&bytes)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    let ratio_1 = |action| SeedLimits {
        ratio: 1.0,
        seed_minutes: 0,
        idle_minutes: 0,
        action,
    };
    core.set_seed_limits(&k(&id), Some(ratio_1(SeedLimitAction::Pause)))
        .await
        .unwrap();

    // A leecher downloads the whole torrent from the core: ratio 1 (by size, since the
    // core downloaded nothing).
    let leecher = Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let torrent = std::sync::Arc::new(apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap());
    let leech_dir = tempfile::tempdir().unwrap();
    let leech = leecher
        .add_torrent(AddTorrent::new(torrent, leech_dir.path().to_path_buf()))
        .unwrap();
    let core_addr: std::net::SocketAddr =
        format!("127.0.0.1:{}", core.peer_port()).parse().unwrap();
    leech.add_peers(vec![core_addr]).await;
    tokio::time::timeout(Duration::from_secs(20), leech.wait_finished())
        .await
        .expect("the leecher finished");

    wait_for(&core, &id, TorrentState::Paused).await;
    let d = core.detail(&k(&id)).await.unwrap();
    assert!(d.seed_limit_reached);
    assert!(
        d.seeding_secs >= 1,
        "seeding time counted: {}",
        d.seeding_secs
    );

    // Resumed by hand, it seeds on.
    core.resume(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        core.store().get(&k(&id)).unwrap().state,
        TorrentState::Seeding
    );

    // New limits of its own act again: this time, removal. The file stays.
    core.set_seed_limits(&k(&id), Some(ratio_1(SeedLimitAction::Remove)))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while core.store().get(&k(&id)).is_some() {
        assert!(tokio::time::Instant::now() < deadline, "never removed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        std::fs::read(cfg.download_dir.join("share.bin")).unwrap(),
        data
    );
    core.shutdown().await.unwrap();
}

/// Idle seeding: a torrent nobody downloads from stops after its time without an upload. That
/// time is kept over a restart, only the time spent seeding counts, and resuming it by hand
/// starts it over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_seeding_stops() {
    use apitorrent_types::{SeedLimitAction, SeedLimits};

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let data = vec![7u8; 50_000];
    let bytes = TorrentBuilder::new("quiet.bin", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    std::fs::write(cfg.download_dir.join("quiet.bin"), &data).unwrap();
    let id = core.add(DEFAULT_SPACE, add_bytes(&bytes)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    core.set_seed_limits(
        &k(&id),
        Some(SeedLimits {
            idle_minutes: 1,
            action: SeedLimitAction::Pause,
            ..SeedLimits::default()
        }),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let d = core.detail(&k(&id)).await.unwrap();
    assert!((1..30).contains(&d.idle_secs), "{}", d.idle_secs);
    assert_eq!(d.summary.state, TorrentState::Seeding);
    core.shutdown().await.unwrap();

    // Almost a minute went by.
    let changed = rusqlite::Connection::open(cfg.data_dir.join("apitorrent.db"))
        .unwrap()
        .execute("UPDATE seeding SET idle_secs = 57", [])
        .unwrap();
    assert_eq!(changed, 1);
    let core = Core::start(cfg.clone()).await.unwrap();
    wait_for(&core, &id, TorrentState::Paused).await;
    let d = core.detail(&k(&id)).await.unwrap();
    assert!(d.seed_limit_reached);
    assert!(d.idle_secs >= 60, "{}", d.idle_secs);

    // Time doesn't count while it's stopped, and a person who starts it gives it new time.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(core.detail(&k(&id)).await.unwrap().idle_secs, d.idle_secs);
    core.resume(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    assert!(core.detail(&k(&id)).await.unwrap().idle_secs < 30);
    assert_eq!(
        std::fs::read(cfg.download_dir.join("quiet.bin")).unwrap(),
        data
    );
    core.shutdown().await.unwrap();
}

/// Importing from Deluge: data where Deluge left it (one file renamed there), progress
/// from its resume data, labels and totals carried over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deluge_import() {
    use apitorrent_bencode::OwnedValue;

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let deluge = root.path().join("deluge");
    let state = deluge.join("state");
    std::fs::create_dir_all(&state).unwrap();
    // Where Deluge saved, as Deluge saw it, and where it really is now.
    let deluge_save = "/mnt/old-server/torrents";
    let real_save = root.path().join("torrents");

    let one: Vec<u8> = (0..60_000u32)
        .map(|i| u8::try_from(i % 249).unwrap())
        .collect();
    let two: Vec<u8> = (0..30_000u32)
        .map(|i| u8::try_from(i % 241).unwrap())
        .collect();
    let bytes = TorrentBuilder::new("album", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["one.flac"], one.clone()))
        .file(FileSource::from_bytes(&["two.flac"], two.clone()))
        .build()
        .unwrap();
    let t = apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap();
    let id = t.info.info_hashes().get_v1().unwrap().to_hex();
    std::fs::write(state.join(format!("{id}.torrent")), &bytes).unwrap();
    // The data, with two.flac renamed in Deluge.
    std::fs::create_dir_all(real_save.join("album").join("renamed")).unwrap();
    std::fs::write(real_save.join("album").join("one.flac"), &one).unwrap();
    std::fs::write(real_save.join("album").join("renamed").join("2.flac"), &two).unwrap();

    let pieces = vec![1u8; usize::try_from(t.info.piece_count()).unwrap()];
    let resume = OwnedValue::dict()
        .insert("save_path", deluge_save)
        .insert("pieces", pieces)
        .insert("total_downloaded", 90_000i64)
        .insert("total_uploaded", 12_345i64)
        .insert("added_time", 1_600_000_000i64)
        .insert("completed_time", 1_600_000_500i64)
        .insert(
            "mapped_files",
            OwnedValue::List(vec![
                OwnedValue::from(""),
                OwnedValue::from("album/renamed/2.flac"),
            ]),
        )
        .to_bytes();
    std::fs::write(
        state.join("torrents.fastresume"),
        OwnedValue::dict().insert(id.as_str(), resume).to_bytes(),
    )
    .unwrap();
    std::fs::write(
        deluge.join("label.conf"),
        format!(r#"{{"file": 1, "format": 1}}{{"torrent_labels": {{"{id}": "music"}}}}"#),
    )
    .unwrap();

    let core = Core::start(cfg.clone()).await.unwrap();
    let preview = core
        .preview_import(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportPreviewRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: vec![apitorrent_types::PathMapping {
                    from: deluge_save.into(),
                    to: real_save.to_string_lossy().into_owned(),
                }],
                new_space: false,
                connection: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(preview.torrents.len(), 1, "{preview:?}");
    assert_eq!(preview.torrents[0].name, "album");
    assert_eq!(preview.torrents[0].id, id);
    assert_eq!(preview.torrents[0].progress, Some(1.0));
    assert!(!preview.torrents[0].present);
    assert_eq!(preview.labels, ["music"]);
    // A filter that leaves it out imports nothing.
    let none = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: Vec::new(),
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter {
                    exclude_labels: vec!["Music".into()],
                    ..Default::default()
                },
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    assert!(none.imported.is_empty(), "{none:?}");
    assert_eq!(none.not_selected, 1);
    let before_import = now_ms();
    let report = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: vec![apitorrent_types::PathMapping {
                    from: deluge_save.into(),
                    to: real_save.to_string_lossy().into_owned(),
                }],
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter::default(),
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    let after_import = now_ms();
    assert_eq!(report.imported, ["album"], "{report:?}");
    assert!(report.skipped.is_empty(), "{report:?}");

    wait_for(&core, &id, TorrentState::Seeding).await;
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.label.as_deref(), Some("music"));
    assert_eq!(s.downloaded, 90_000);
    assert_eq!(s.uploaded, 12_345);
    assert_eq!(s.added_at, 1_600_000_000_000);
    assert_eq!(s.completed_at, Some(1_600_000_500_000));
    let imported_at = s.imported_at.expect("imported");
    assert!((before_import..=after_import).contains(&imported_at));
    assert_eq!(
        s.pieces_have, s.pieces_total,
        "progress came from Deluge, not a download"
    );

    // Importing again skips it.
    let again = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: Vec::new(),
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter::default(),
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    assert!(again.imported.is_empty());
    assert_eq!(again.skipped.len(), 1);
    core.shutdown().await.unwrap();
    drop(core);

    // The renamed layout and the dates survive a restart.
    let core = Core::start(cfg.clone()).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.added_at, 1_600_000_000_000);
    assert_eq!(s.completed_at, Some(1_600_000_500_000));
    assert_eq!(s.imported_at, Some(imported_at));
    core.shutdown().await.unwrap();
    drop(core);

    // Imported before completion dates were kept: the first start after takes it from
    // Deluge.
    let old = |filled: bool| {
        use apitorrent_core::db::{Completed, Database};
        let mut db = Database::open(&cfg.data_dir.join("apitorrent.db")).unwrap();
        db.set_completed(&[(k(&id), Completed::Unknown)]).unwrap();
        db.set_meta(
            "completed_filled_from_deluge",
            if filled { "1" } else { "0" },
        )
        .unwrap();
    };
    old(false);
    let core = Core::start(cfg.clone()).await.unwrap();
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.completed_at, Some(1_600_000_500_000));
    core.shutdown().await.unwrap();
    drop(core);

    // With no date anywhere, it stays without one rather than completing today.
    old(true);
    let core = Core::start(cfg.clone()).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    // Another torrent completing after shows that a pass went by.
    std::fs::create_dir_all(&cfg.download_dir).unwrap();
    std::fs::write(cfg.download_dir.join("pass"), vec![9; 40_000]).unwrap();
    let pass = add_req(&small_torrent("pass", 9), None);
    let pass = core.add(DEFAULT_SPACE, pass).await.unwrap();
    wait_completed(&core, &pass).await;
    assert_eq!(core.store().get(&k(&id)).unwrap().completed_at, None);
    core.shutdown().await.unwrap();
}

/// Listen on a port from below the ranges systems hand out (from 32768 on Linux, 49152 on
/// macOS and Windows). Once the listener closes, no other test is given its port, so nothing
/// answers on it.
async fn listen_on_own_port() -> tokio::net::TcpListener {
    let first = u16::try_from(std::process::id() % 10_000).unwrap();
    for n in 0..10_000 {
        let port = 20_000 + (first + n) % 10_000;
        if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            return l;
        }
    }
    panic!("no free port");
}

/// Take connections, and never answer on them.
fn accept_only(listener: tokio::net::TcpListener) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let _ = listener.accept().await;
        }
    })
}

/// An imported torrent runs here only once Deluge's copy is stopped: while Deluge's daemon
/// answers but can't be made to pause it, the import adds it paused and resuming it is
/// refused; once no daemon answers, resuming takes it over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deluge_take_over() {
    use apitorrent_bencode::OwnedValue;

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let deluge = root.path().join("deluge");
    let state = deluge.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let save = root.path().join("torrents");
    let data: Vec<u8> = (0..40_000u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    // A private torrent. The tracker doesn't exist; announces to it just fail.
    let bytes = TorrentBuilder::new("single", Version::V1)
        .piece_length(16 * 1024)
        .private(true)
        .tracker_tier(vec!["http://tracker.private.invalid/announce".into()])
        .file(FileSource::from_bytes(&["single.bin"], data.clone()))
        .build()
        .unwrap();
    let t = apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap();
    let id = t.info.info_hashes().get_v1().unwrap().to_hex();
    std::fs::write(state.join(format!("{id}.torrent")), &bytes).unwrap();
    std::fs::create_dir_all(save.join("single")).unwrap();
    std::fs::write(save.join("single").join("single.bin"), &data).unwrap();
    let resume = OwnedValue::dict()
        .insert("save_path", save.to_string_lossy().as_ref())
        .insert(
            "pieces",
            vec![1u8; usize::try_from(t.info.piece_count()).unwrap()],
        )
        .to_bytes();
    std::fs::write(
        state.join("torrents.fastresume"),
        OwnedValue::dict().insert(id.as_str(), resume).to_bytes(),
    )
    .unwrap();

    // A "daemon" that takes connections but never speaks TLS: running, and not pausable.
    let listener = listen_on_own_port().await;
    let port = listener.local_addr().unwrap().port();
    let daemon = accept_only(listener);
    std::fs::write(
        deluge.join("core.conf"),
        format!(r#"{{"file": 1, "format": 1}}{{"daemon_port": {port}}}"#),
    )
    .unwrap();
    std::fs::write(deluge.join("auth"), "localclient:secret:10\n").unwrap();
    std::fs::create_dir_all(deluge.join("ssl")).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../apitorrent-deluge/tests/fixtures/ssl/a-daemon.cert"
        ),
        deluge.join("ssl").join("daemon.cert"),
    )
    .unwrap();

    let core = Core::start(cfg).await.unwrap();
    let report = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: Vec::new(),
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter::default(),
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(report.imported, ["single"], "{report:?}");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("imported paused")),
        "{report:?}"
    );
    wait_for(&core, &id, TorrentState::Paused).await;
    let waiting = core.imports_not_taken_over(DEFAULT_SPACE).await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].torrents, 1);

    let refused = core.resume(&k(&id)).await;
    assert!(
        matches!(refused, Err(apitorrent_core::CoreError::OtherOwner(_))),
        "{refused:?}"
    );
    let summary = core.store().get(&k(&id)).unwrap();
    assert_eq!(summary.state, TorrentState::Paused);
    assert!(summary.waiting_in.is_some(), "shown as still Deluge's");

    // Deluge stops; now it's ours.
    daemon.abort();
    let _ = daemon.await;
    let r = core
        .take_over(DEFAULT_SPACE, &apitorrent_types::TakeOverRequest::default())
        .await
        .unwrap();
    assert_eq!(r.taken_over, 1, "{r:?}");
    wait_for(&core, &id, TorrentState::Seeding).await;
    assert_eq!(core.store().get(&k(&id)).unwrap().waiting_in, None);
    assert!(
        core.imports_not_taken_over(DEFAULT_SPACE)
            .await
            .unwrap()
            .is_empty()
    );

    // Resumed in Deluge since, and Deluge can't be made to pause it: it stays stopped here.
    core.pause(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Paused).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    let daemon = accept_only(listener);
    let refused = core.resume(&k(&id)).await;
    assert!(
        matches!(refused, Err(apitorrent_core::CoreError::OtherOwner(_))),
        "{refused:?}"
    );
    daemon.abort();
    let _ = daemon.await;

    // Deluge stopped: it starts, here and after a restart (asked again first).
    core.resume(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    core.shutdown().await.unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;

    // Deluge's config is gone: it let go for good, and isn't asked again.
    std::fs::remove_dir_all(&deluge).unwrap();
    core.pause(&k(&id)).await.unwrap();
    core.resume(&k(&id)).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;
    core.shutdown().await.unwrap();
}

/// A `.torrent` file Deluge left in `state/` but doesn't list comes over paused, dated
/// when the file was written, not shown as still Deluge's, and marked as a leftover, also
/// after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deluge_leftover_import() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let deluge = root.path().join("deluge");
    let state = deluge.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let bytes = TorrentBuilder::new("leftover", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], vec![7; 20_000]))
        .build()
        .unwrap();
    let t = apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap();
    let id = t.info.info_hashes().get_v1().unwrap().to_hex();
    let path = state.join(format!("{id}.torrent"));
    std::fs::write(&path, &bytes).unwrap();
    let written = std::time::UNIX_EPOCH + Duration::from_secs(1_778_744_594);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(written)
        .unwrap();
    let dir = deluge.to_string_lossy().into_owned();

    let core = Core::start(cfg.clone()).await.unwrap();
    let preview = core
        .preview_import(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportPreviewRequest {
                config_dir: dir.clone(),
                path_map: Vec::new(),
                new_space: false,
                connection: None,
            },
        )
        .await
        .unwrap();
    assert!(preview.torrents[0].leftover, "{preview:?}");
    assert_eq!(preview.torrents[0].added_at, Some(1_778_744_594_000));
    let report = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: dir.clone(),
                path_map: Vec::new(),
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter::default(),
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(report.imported, ["leftover"], "{report:?}");
    wait_for(&core, &id, TorrentState::Paused).await;
    let check = |s: apitorrent_types::TorrentSummary| {
        assert_eq!(s.added_at, 1_778_744_594_000);
        assert!(s.imported_at.is_some_and(|at| at > s.added_at));
        assert_eq!(
            s.leftover_in.as_ref().map(|o| o.config_dir.as_str()),
            Some(dir.as_str())
        );
        assert_eq!(s.waiting_in, None, "Deluge never had it");
    };
    check(core.store().get(&k(&id)).unwrap());
    assert!(
        core.imports_not_taken_over(DEFAULT_SPACE)
            .await
            .unwrap()
            .is_empty()
    );
    core.shutdown().await.unwrap();

    let core = Core::start(cfg).await.unwrap();
    wait_for(&core, &id, TorrentState::Paused).await;
    check(core.store().get(&k(&id)).unwrap());
    core.shutdown().await.unwrap();
}

/// A magnet link Deluge never got the metadata for keeps the date Deluge added it, beside
/// its import date, also after a restart. One added here has no import date.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn imported_magnets_keep_both_dates() {
    use apitorrent_bencode::OwnedValue;

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let deluge = root.path().join("deluge");
    let state = deluge.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../apitorrent-deluge/tests/fixtures/magnet.state"
        ),
        state.join("torrents.state"),
    )
    .unwrap();
    // No metadata, so no .torrent file.
    let id = "c".repeat(40);
    let resume = OwnedValue::dict()
        .insert("added_time", 1_600_000_000i64)
        .to_bytes();
    std::fs::write(
        state.join("torrents.fastresume"),
        OwnedValue::dict().insert(id.as_str(), resume).to_bytes(),
    )
    .unwrap();

    let core = Core::start(cfg.clone()).await.unwrap();
    let before = now_ms();
    let report = core
        .import_client(
            DEFAULT_SPACE,
            apitorrent_types::ClientKind::Deluge,
            apitorrent_types::ImportRequest {
                config_dir: deluge.to_string_lossy().into_owned(),
                path_map: vec![apitorrent_types::PathMapping {
                    from: "/srv/torrents".into(),
                    to: cfg.download_dir.to_string_lossy().into_owned(),
                }],
                options: apitorrent_types::ImportOptions::default(),
                paused: false,
                filter: apitorrent_types::ImportFilter::default(),
                login: None,
                take_over: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(report.imported, ["Waiting"], "{report:?}");
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.added_at, 1_600_000_000_000);
    let imported_at = s.imported_at.expect("imported");
    assert!((before..=now_ms()).contains(&imported_at));

    let here = core
        .add(
            DEFAULT_SPACE,
            AddTorrentRequest {
                paused: true,
                ..AddTorrentRequest::new(AddSource::Magnet {
                    uri: format!("magnet:?xt=urn:btih:{}", "d".repeat(40)),
                })
            },
        )
        .await
        .unwrap();
    assert_eq!(core.store().get(&k(&here)).unwrap().imported_at, None);
    core.shutdown().await.unwrap();
    drop(core);

    let core = Core::start(cfg).await.unwrap();
    let s = core.store().get(&k(&id)).unwrap();
    assert_eq!(s.added_at, 1_600_000_000_000);
    assert_eq!(s.imported_at, Some(imported_at));
    core.shutdown().await.unwrap();
}

/// When a torrent completed, once that shows.
async fn wait_completed(core: &Core, id: &str) -> i64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(at) = core.store().get(&k(id)).unwrap().completed_at {
            return at;
        }
        assert!(tokio::time::Instant::now() < deadline, "never completed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn now_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// A torrent in the default space.
#[allow(dead_code)]
fn k(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id)
}

/// Settings from a build that could present as another client: the torrents a rule
/// covered are paused on the next start, the others keep running, and the rules are gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identity_rules_from_an_older_build_pause_their_torrents() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let on = |tracker: &str, fill: u8| {
        TorrentBuilder::new(tracker, Version::V1)
            .piece_length(16 * 1024)
            .private(true)
            .tracker_tier(vec![format!("http://{tracker}/announce")])
            .file(FileSource::from_bytes(&[], vec![fill; 40_000]))
            .build()
            .unwrap()
    };
    let core = Core::start(cfg.clone()).await.unwrap();
    let covered = core
        .add(DEFAULT_SPACE, add_bytes(&on("tracker.private.invalid", 1)))
        .await
        .unwrap();
    let other = core
        .add(DEFAULT_SPACE, add_bytes(&on("other.invalid", 2)))
        .await
        .unwrap();
    core.shutdown().await.unwrap();
    drop(core);

    let db_path = cfg.data_dir.join("apitorrent.db");
    let db = apitorrent_core::db::Database::open(&db_path).unwrap();
    let mut stored: serde_json::Value = db.meta("settings").unwrap().map_or_else(
        || serde_json::json!({}),
        |s| serde_json::from_str(&s).unwrap(),
    );
    stored["identity"] = serde_json::json!({
        "default": { "client": "apitorrent" },
        "rules": [{
            "host": "tracker.private.invalid",
            "identity": { "client": "deluge", "version": "2.1.1", "libtorrent": "2.0.10.0" },
        }],
    });
    db.set_meta("settings", &stored.to_string()).unwrap();
    drop(db);

    let core = Core::start(cfg).await.unwrap();
    wait_for(&core, &covered, TorrentState::Paused).await;
    assert_ne!(
        core.store().get(&k(&other)).map(|s| s.state),
        Some(TorrentState::Paused)
    );
    core.shutdown().await.unwrap();
    drop(core);

    let db = apitorrent_core::db::Database::open(&db_path).unwrap();
    let stored: serde_json::Value =
        serde_json::from_str(&db.meta("settings").unwrap().unwrap()).unwrap();
    assert!(stored.get("identity").is_none(), "{stored}");
}

/// A recheck of a seeding single-file torrent whose data was already in place reads it
/// again: damage on disk shows up as missing pieces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recheck_of_a_seeding_torrent_finds_damage() {
    use std::io::{Seek, SeekFrom, Write};

    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let data: Vec<u8> = (0..600_000u32)
        .map(|i| u8::try_from(i % 239).unwrap())
        .collect();
    let torrent = TorrentBuilder::new("one.bin", Version::V1)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .build()
        .unwrap();
    std::fs::create_dir_all(&cfg.download_dir).unwrap();
    let file = cfg.download_dir.join("one.bin");
    std::fs::write(&file, &data).unwrap();

    let core = Core::start(cfg.clone()).await.unwrap();
    let req = AddTorrentRequest {
        source: AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&torrent),
        },
        save_path: Some(cfg.download_dir.to_string_lossy().into_owned()),
        paused: false,
        label: None,
        file_priorities: None,
        unwanted_policy: UnwantedPolicy::Hold,
    };
    let id = core.add(DEFAULT_SPACE, req).await.unwrap();
    wait_for(&core, &id, TorrentState::Seeding).await;

    {
        let mut f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        f.seek(SeekFrom::Start(100_000)).unwrap();
        f.write_all(&[0xAB; 1000]).unwrap();
    }
    core.recheck(&k(&id)).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let s = core.store().get(&k(&id));
        if s.as_ref()
            .is_some_and(|s| s.progress < 1.0 && s.state != TorrentState::Checking)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the recheck never found the damage: {s:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.shutdown().await.unwrap();
}
