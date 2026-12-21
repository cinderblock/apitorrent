//! Clean-up rules over a running server. They remove torrents by themselves, so most of this is
//! about what they leave alone: other labels, tags, spaces and folders, a torrent whose tracker
//! is only down, everything while the rule is off, and the files in any case.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_core::trash::FOLDER;
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::automation::{DryRunRequest, RuleInfo, RuleSpec};
use apitorrent_types::cleanup::{
    CleanupAction, CleanupEntry, CleanupHold, CleanupOrder, CleanupReason, CleanupSpec, CleanupWhen,
};
use apitorrent_types::spaces::{CreateSpaceRequest, DEFAULT_SPACE, SpaceId, SpaceSettings};
use apitorrent_types::tags::TagEdit;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState};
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

fn bytes_of(name: &str) -> Vec<u8> {
    let seed: usize = name.bytes().map(usize::from).sum();
    (0..40_000)
        .map(|i| u8::try_from((i * 7 + seed) % 251).unwrap())
        .collect()
}

/// A torrent of the one file `name`. `piece` tells torrents of the same file apart.
fn torrent(name: &str, piece: u64, trackers: &[&str]) -> AddTorrentRequest {
    let mut b = TorrentBuilder::new(name, Version::V1)
        .piece_length(piece * 1024)
        .file(FileSource::from_bytes(&[], bytes_of(name)));
    for t in trackers {
        b = b.tracker_tier(vec![(*t).to_owned()]);
    }
    AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(b.build().unwrap()),
    })
}

/// Add a torrent whose file is there already, and wait until it seeds.
async fn seed(core: &Core, dir: &Path, space: SpaceId, mut request: AddTorrentRequest) -> String {
    let AddSource::TorrentFile { data } = &request.source else {
        unreachable!()
    };
    let data = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    let name = apitorrent_metainfo::Torrent::from_bytes(&data)
        .unwrap()
        .info
        .name;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(&name), bytes_of(&name)).unwrap();
    request.save_path = Some(dir.to_string_lossy().into_owned());
    let id = core.add(space, request).await.unwrap();
    let key = Key::new(space, id.clone());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while core.store().get(&key).unwrap().state != TorrentState::Seeding {
        assert!(tokio::time::Instant::now() < deadline, "{name} never seeds");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    id
}

fn labelled(name: &str, label: &str, tags: &[&str]) -> AddTorrentRequest {
    AddTorrentRequest {
        label: Some(label.into()),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        ..torrent(name, 16, &[])
    }
}

/// A rule that asks to be on from the start.
fn rule(when: CleanupWhen, action: CleanupAction) -> RuleSpec {
    let mut r: RuleSpec = serde_json::from_str(r#"{"name":"tidy","enabled":true}"#).unwrap();
    r.cleanup = Some(CleanupSpec {
        when,
        action,
        first: CleanupOrder::Oldest,
    });
    r
}

/// Create a rule and then switch it on.
async fn switched_on(core: &Core, rule: RuleSpec) -> RuleInfo {
    let made = core.create_rule(DEFAULT_SPACE, rule).await.unwrap();
    assert!(!made.rule.enabled, "a new clean-up rule is off");
    let mut spec = made.rule;
    spec.enabled = true;
    let on = core
        .update_rule(DEFAULT_SPACE, &made.id, spec)
        .await
        .unwrap();
    assert!(on.rule.enabled);
    on
}

async fn dry(core: &Core, rule: &RuleSpec, id: Option<&str>) -> Vec<CleanupEntry> {
    core.dry_run(
        DEFAULT_SPACE,
        DryRunRequest {
            rule: rule.clone(),
            rule_id: id.map(str::to_owned),
        },
    )
    .await
    .unwrap()
    .cleanup
}

fn names(entries: &[CleanupEntry]) -> Vec<(&str, Option<CleanupHold>)> {
    entries
        .iter()
        .map(|e| (e.name.as_str(), e.hold.clone()))
        .collect()
}

fn tags(core: &Core, id: &str) -> Vec<String> {
    core.store().get(&k(id)).unwrap().tags
}

/// A rule starts off, changes only what it matches, and acts once until the torrent has stopped
/// matching or the rule has changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_at_first_and_once_each() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let dir = &cfg.download_dir;
    let a = seed(&core, dir, DEFAULT_SPACE, labelled("a", "tv", &["old"])).await;
    let b = seed(&core, dir, DEFAULT_SPACE, labelled("b", "tv", &["keep"])).await;
    let c = seed(&core, dir, DEFAULT_SPACE, labelled("c", "films", &[])).await;

    let spec = rule(
        CleanupWhen {
            labels: vec!["tv".into()],
            without_tags: vec!["keep".into()],
            ..CleanupWhen::default()
        },
        CleanupAction::Tag {
            tags: vec!["done".into()],
        },
    );
    let made = core.create_rule(DEFAULT_SPACE, spec.clone()).await.unwrap();
    assert!(!made.rule.enabled);
    core.run_rules().await;
    assert_eq!(tags(&core, &a), ["old"], "the rule is off");
    // What it would do shows before it is switched on.
    assert_eq!(names(&dry(&core, &spec, None).await), [("a", None)]);
    assert_eq!(tags(&core, &a), ["old"], "a dry run changes nothing");

    let mut on = made.rule.clone();
    on.enabled = true;
    core.update_rule(DEFAULT_SPACE, &made.id, on.clone())
        .await
        .unwrap();
    core.run_rules().await;
    assert_eq!(tags(&core, &a), ["done", "old"]);
    assert_eq!(tags(&core, &b), ["keep"]);
    assert_eq!(tags(&core, &c), [] as [&str; 0]);
    let info = core.rule(DEFAULT_SPACE, &made.id).await.unwrap();
    assert_eq!(info.log.len(), 1);
    assert_eq!(
        (info.log[0].name.as_str(), &info.log[0].error),
        ("a", &None)
    );
    assert_eq!(
        info.log[0].reasons,
        [CleanupReason::Label {
            label: Some("tv".into())
        }]
    );

    // Somebody undoes it: it stays undone.
    let untag = TagEdit {
        remove: vec!["done".into()],
        ..TagEdit::default()
    };
    core.edit_tags(&k(&a), &untag).await.unwrap();
    core.run_rules().await;
    assert_eq!(tags(&core, &a), ["old"]);
    assert_eq!(
        names(&dry(&core, &on, Some(&made.id)).await),
        [("a", Some(CleanupHold::Done))]
    );
    // Once it hasn't matched for a while, it is new to the rule.
    core.set_label(&k(&a), Some("films".into())).await.unwrap();
    core.run_rules().await;
    core.set_label(&k(&a), Some("tv".into())).await.unwrap();
    core.run_rules().await;
    assert_eq!(tags(&core, &a), ["done", "old"]);

    // A change to what it matches switches it off again; other changes don't.
    on.name = "another name".into();
    let same = core.update_rule(DEFAULT_SPACE, &made.id, on.clone());
    assert!(same.await.unwrap().rule.enabled);
    on.cleanup.as_mut().unwrap().when.without_tags.clear();
    let other = core.update_rule(DEFAULT_SPACE, &made.id, on);
    assert!(!other.await.unwrap().rule.enabled);
    core.run_rules().await;
    assert_eq!(tags(&core, &b), ["keep"]);
    core.shutdown().await.unwrap();
}

/// Removing torrents with their files: only those that match, only in the rule's space, into the
/// trash, and without a file another torrent uses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_files_go_to_the_trash() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let dir = &cfg.download_dir;
    let gone = seed(&core, dir, DEFAULT_SPACE, labelled("gone", "tv", &[])).await;
    let shared = seed(&core, dir, DEFAULT_SPACE, labelled("shared", "tv", &[])).await;
    let sharer = seed(&core, dir, DEFAULT_SPACE, torrent("shared", 32, &[])).await;
    let kept = seed(&core, dir, DEFAULT_SPACE, labelled("kept", "tv", &["keep"])).await;
    let films = seed(&core, dir, DEFAULT_SPACE, labelled("films", "films", &[])).await;
    // Still being downloaded: its file isn't there.
    let part = core
        .add(DEFAULT_SPACE, labelled("part", "tv", &[]))
        .await
        .unwrap();
    std::fs::write(dir.join("mine.txt"), b"mine").unwrap();
    let theirs = root.path().join("theirs");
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
    let there = seed(&core, &theirs, space.id, labelled("gone", "tv", &[])).await;

    let on = switched_on(
        &core,
        rule(
            CleanupWhen {
                labels: vec!["tv".into()],
                without_tags: vec!["keep".into()],
                ..CleanupWhen::default()
            },
            CleanupAction::RemoveWithFiles,
        ),
    )
    .await;
    core.run_rules().await;

    for id in [&gone, &shared] {
        assert!(core.store().get(&k(id)).is_none());
    }
    for id in [&sharer, &kept, &films, &part] {
        assert!(core.store().get(&k(id)).is_some(), "{id}");
    }
    assert!(core.store().get(&Key::new(space.id, there)).is_some());
    for file in ["shared", "kept", "films"] {
        assert_eq!(std::fs::read(dir.join(file)).unwrap(), bytes_of(file));
    }
    assert_eq!(std::fs::read(dir.join("mine.txt")).unwrap(), b"mine");
    assert_eq!(
        std::fs::read(theirs.join("gone")).unwrap(),
        bytes_of("gone")
    );
    assert!(!dir.join("gone").exists());
    let trash = core.trash_status().await.unwrap().items;
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].name, "gone");
    core.put_back(trash[0].id).await.unwrap();
    assert_eq!(std::fs::read(dir.join("gone")).unwrap(), bytes_of("gone"));

    let log = core.rule(DEFAULT_SPACE, &on.id).await.unwrap().log;
    let mut done: Vec<_> = log.iter().map(|e| e.name.as_str()).collect();
    done.sort_unstable();
    assert_eq!(done, ["gone", "shared"]);
    core.shutdown().await.unwrap();
}

/// Without a trash to go to, the torrent stays, the log says why, and the rule doesn't try
/// again with every pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_trash_nothing_goes() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let a = seed(
        &core,
        &cfg.download_dir,
        DEFAULT_SPACE,
        labelled("a", "tv", &[]),
    )
    .await;
    // A file is where the trash would be.
    std::fs::write(cfg.download_dir.join(FOLDER), b"").unwrap();
    let on = switched_on(
        &core,
        rule(
            CleanupWhen {
                labels: vec!["tv".into()],
                ..CleanupWhen::default()
            },
            CleanupAction::RemoveWithFiles,
        ),
    )
    .await;
    core.run_rules().await;
    core.run_rules().await;
    assert!(core.store().get(&k(&a)).is_some());
    assert_eq!(
        std::fs::read(cfg.download_dir.join("a")).unwrap(),
        bytes_of("a")
    );
    let info = core.rule(DEFAULT_SPACE, &on.id).await.unwrap();
    assert_eq!(info.log.len(), 1, "{:?}", info.log);
    assert!(info.log[0].error.is_some());
    assert!(matches!(
        names(&dry(&core, &on.rule, Some(&on.id)).await)[..],
        [("a", Some(CleanupHold::Failed { .. }))]
    ));
    core.shutdown().await.unwrap();
}

/// What a tracker answers, bencoded, until it is told to answer something else.
struct Tracker {
    url: String,
    answer: Arc<Mutex<String>>,
}

const FINE: &str = "d8:intervali1800e5:peers0:e";

fn refusal(reason: &str) -> String {
    format!("d14:failure reason{}:{reason}e", reason.len())
}

async fn tracker(answer: &str) -> Tracker {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer.to_owned()));
    let says = answer.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let body = says.lock().unwrap().clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let all = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(all.as_bytes()).await;
            });
        }
    });
    Tracker { url, answer }
}

/// Wait until every tracker of a torrent has answered or failed.
async fn heard(core: &Core, id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let d = core.detail(&k(id)).await.unwrap();
        let all = d
            .tracker_status
            .iter()
            .all(|t| t.error.is_some() || t.peers.is_some());
        if all && !d.tracker_status.is_empty() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{:?}",
            d.tracker_status
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Only a torrent all of whose trackers say they don't know it is unregistered. One that is
/// down, or says something else, hasn't said so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tracker_that_is_down_is_not_unregistered() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let dir = &cfg.download_dir;
    let gone = tracker(&refusal("Unregistered torrent")).await;
    let fine = tracker(FINE).await;
    let busy = tracker(&refusal("Too many requests")).await;
    // Nothing listens there any more.
    let down = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/announce", l.local_addr().unwrap())
    };
    let mut ids = Vec::new();
    for (name, trackers) in [
        ("gone", vec![gone.url.as_str()]),
        ("fine", vec![&fine.url]),
        ("busy", vec![&busy.url]),
        ("down", vec![&down]),
        ("gone and fine", vec![&gone.url, &fine.url]),
        ("gone and down", vec![&gone.url, &down]),
        ("none", vec![]),
    ] {
        let id = seed(&core, dir, DEFAULT_SPACE, torrent(name, 16, &trackers)).await;
        if !trackers.is_empty() {
            heard(&core, &id).await;
        }
        ids.push(id);
    }
    let when = |minutes| CleanupWhen {
        unregistered_minutes: Some(minutes),
        ..CleanupWhen::default()
    };
    let silent = Some(CleanupHold::TrackerSilent {
        host: "127.0.0.1".into(),
    });

    // It has to say so for a while, which starts now.
    let patient = rule(when(5), CleanupAction::RemoveWithFiles);
    let recent = Some(CleanupHold::TrackerRecent { minutes: 0, of: 5 });
    assert_eq!(
        names(&dry(&core, &patient, None).await),
        [("gone", recent), ("gone and down", silent.clone())]
    );
    let on = switched_on(&core, patient).await;
    core.run_rules().await;
    assert_eq!(core.list(None).len(), 7);

    let mut now = on.rule.clone();
    now.cleanup.as_mut().unwrap().when = when(0);
    assert_eq!(
        names(&dry(&core, &now, None).await),
        [("gone", None), ("gone and down", silent.clone())]
    );
    // Stopped, it asks no tracker, so nothing says it is still so.
    core.pause(&k(&ids[0])).await.unwrap();
    assert_eq!(
        names(&dry(&core, &now, None).await)[0],
        ("gone", Some(CleanupHold::NotRunning))
    );
    // The tracker has it again.
    *gone.answer.lock().unwrap() = FINE.into();
    core.resume(&k(&ids[0])).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !names(&dry(&core, &now, None).await)
        .iter()
        .all(|(n, _)| *n == "gone and down")
    {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // And lost it for good.
    *gone.answer.lock().unwrap() = refusal("Unregistered torrent");
    core.pause(&k(&ids[0])).await.unwrap();
    core.resume(&k(&ids[0])).await.unwrap();
    while names(&dry(&core, &now, None).await)[0] != ("gone", None) {
        assert!(tokio::time::Instant::now() < deadline + Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    core.delete_rule(DEFAULT_SPACE, &on.id).await.unwrap();
    let on = switched_on(&core, now).await;
    core.run_rules().await;
    let left: Vec<String> = ids
        .iter()
        .filter(|id| core.store().get(&k(id)).is_some())
        .cloned()
        .collect();
    assert_eq!(left, ids[1..]);
    let log = core.rule(DEFAULT_SPACE, &on.id).await.unwrap().log;
    assert!(
        matches!(&log[0].reasons[..], [CleanupReason::Unregistered { message, .. }]
            if message.contains("Unregistered torrent")),
        "{log:?}"
    );
    core.shutdown().await.unwrap();
}

/// A rule for when a drive runs full: nothing happens while there is room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_drive() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let core = Core::start(cfg.clone()).await.unwrap();
    let dir = &cfg.download_dir;
    for name in ["one", "two"] {
        seed(&core, dir, DEFAULT_SPACE, torrent(name, 16, &[])).await;
    }
    let when = |free| CleanupWhen {
        free_below: Some(free),
        ..CleanupWhen::default()
    };
    let roomy = rule(when(1), CleanupAction::RemoveWithFiles);
    assert_eq!(names(&dry(&core, &roomy, None).await), []);
    // No drive is this big.
    let full = rule(when(u64::MAX / 2), CleanupAction::RemoveWithFiles);
    let found = dry(&core, &full, None).await;
    assert_eq!(names(&found), [("one", None), ("two", None)]);
    assert!(matches!(
        found[0].reasons[..],
        [CleanupReason::FreeSpace { trash: 0, .. }]
    ));
    // With another name on the drive, a file's space isn't freed.
    std::fs::hard_link(dir.join("one"), root.path().join("library copy")).unwrap();
    let on = switched_on(&core, full).await;
    core.run_rules().await;
    let left = core.list(None);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "one");
    // What the trash holds counts.
    let entries = dry(&core, &on.rule, Some(&on.id)).await;
    assert_eq!(names(&entries), [("one", Some(CleanupHold::FreesNothing))]);
    assert!(matches!(
        entries[0].reasons[..],
        [CleanupReason::FreeSpace { trash, .. }] if trash >= 40_000
    ));
    core.shutdown().await.unwrap();
}
