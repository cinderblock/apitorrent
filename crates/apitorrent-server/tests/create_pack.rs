//! Making one torrent of several the space has, through the API: what a pack would be, the
//! links it is made of, who may, and what is left when it isn't finished.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_core::Core;
use apitorrent_engine::fileid::identity;
use apitorrent_metainfo::Torrent;
use apitorrent_server::AuthMode;
use apitorrent_types::create::CreatedTorrent;
use apitorrent_types::pack::PackPreview;
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{Job, JobKind, JobOutcome, TorrentState, TorrentSummary};

use common::{AuthFixture, Req, app, core, send};

const PREVIEW: &str = "/api/v1/torrents/packs/preview";
const PACK: &str = "/api/v1/torrents/packs/jobs";
const TRACKER: &str = "http://127.0.0.1:9/announce";

async fn made(app: &axum::Router, token: &str, uri: &str, body: &Value) -> (u64, CreatedTorrent) {
    let r = send(app, Req::post(uri).bearer(token).json(body)).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.json());
    let id = r.typed::<Job>().id;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let r = send(app, Req::get(format!("/api/v1/jobs/{id}")).bearer(token)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json());
        match r.typed::<Job>().outcome {
            Some(JobOutcome::Create { torrent }) => return (id, torrent),
            Some(other) => panic!("{other:?}"),
            None => assert!(Instant::now() < deadline, "never finished"),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A torrent that seeds `path`, in the space.
async fn seeded(app: &axum::Router, admin: &str, path: &Path, more: &Value) -> String {
    let mut body = json!({
        "path": path.to_str().unwrap(),
        "format": "v1",
        "trackers": [[TRACKER]],
        "private": true,
        "source": "TEST",
        "seed": true,
    });
    for (k, v) in more.as_object().unwrap() {
        body[k] = v.clone();
    }
    let (_, t) = made(app, admin, "/api/v1/torrents/create/jobs", &body).await;
    assert!(t.seeding, "{t:?}");
    t.id
}

fn find(core: &Core, id: &str) -> TorrentSummary {
    core.list(Some(DEFAULT_SPACE))
        .into_iter()
        .find(|t| t.id == id)
        .expect("the torrent is in the space")
}

async fn seeding(core: &Core, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while find(core, id).state != TorrentState::Seeding {
        assert!(Instant::now() < deadline, "{:?}", find(core, id));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The torrent that has replaced `id`, once the list says so.
async fn superseded(core: &Core, id: &str, by: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while find(core, id).superseded_by.as_deref() != Some(by) {
        assert!(Instant::now() < deadline, "{:?}", find(core, id));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    identity(a).unwrap().same_file(&identity(b).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_season_becomes_one_torrent_without_taking_space() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, user) = f.admin_and_user();
    let downloads = std::path::absolute(root.path().join("downloads")).unwrap();
    let release = |e: &str| format!("Show.S01{e}.1080p.WEB.H264-GRP");

    // One is a file, one a folder with more than the episode, and one is of another season.
    let one = downloads.join(format!("{}.mkv", release("E01.Pilot")));
    std::fs::write(&one, vec![1; 70_000]).unwrap();
    let two = downloads.join(release("E02"));
    std::fs::create_dir_all(&two).unwrap();
    std::fs::write(two.join("e02.mkv"), vec![2; 50_000]).unwrap();
    std::fs::write(two.join("e02.nfo"), vec![3; 100]).unwrap();
    let other = downloads.join("Show.S02E01.1080p.WEB.H264-GRP.mkv");
    std::fs::write(&other, vec![4; 30_000]).unwrap();
    let id1 = seeded(&app, &admin, &one, &json!({})).await;
    let id2 = seeded(&app, &admin, &two, &json!({})).await;
    seeded(&app, &admin, &other, &json!({})).await;

    // Any one episode finds the others.
    let ask = json!({ "torrents": [id2] });
    let r = send(&app, Req::post(PREVIEW).bearer(&user).json(&ask)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let p: PackPreview = r.typed();
    assert_eq!(p.name, "Show.S01.1080p.WEB.H264-GRP");
    assert_eq!(p.save_path, downloads.to_str().unwrap());
    let ids: Vec<_> = p.torrents.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids, [id1.clone(), id2.clone()]);
    assert!(p.torrents.iter().all(|t| t.complete && t.picked));
    assert_eq!((p.torrents[1].size, p.torrents[1].extras), (50_000, 1));
    let [origin] = p.origins.as_slice() else {
        panic!("{:?}", p.origins)
    };
    assert_eq!(origin.trackers, [[TRACKER]]);
    assert!(origin.private && origin.source.as_deref() == Some("TEST"));

    let body = json!({
        "torrents": ids,
        "name": p.name,
        "savePath": p.save_path,
        "format": p.format,
        "trackers": origin.trackers,
        "private": true,
        "source": origin.source,
        "seed": true,
    });
    let (job, t) = made(&app, &user, PACK, &body).await;
    assert!(t.seeding, "{t:?}");
    assert_eq!((t.name.as_str(), t.size, t.files), (&*p.name, 120_000, 2));
    let dir = downloads.join(&p.name);
    assert!(same_file(&dir.join(one.file_name().unwrap()), &one));
    assert!(same_file(&dir.join("e02.mkv"), &two.join("e02.mkv")));
    assert!(!dir.join("e02.nfo").exists());
    for id in [&t.id, &id1, &id2] {
        seeding(&core, id).await;
    }
    // It has all of the first, but not the second's `.nfo`.
    superseded(&core, &id1, &t.id).await;
    assert_eq!(find(&core, &id2).superseded_by, None);

    let uri = format!("/api/v1/jobs/{job}/torrent");
    let r = send(&app, Req::get(uri).bearer(&user)).await;
    assert_eq!(r.status, StatusCode::OK);
    let file = Torrent::from_bytes(&r.body).unwrap();
    assert_eq!(file.info_hashes().id_string(), t.id);
    assert!(file.info.private && file.info.source.as_deref() == Some("TEST"));

    // With everything, each torrent keeps its own folder.
    let mut whole = body.clone();
    whole["name"] = json!("Whole");
    whole["extras"] = json!(true);
    let (_, all) = made(&app, &user, PACK, &whole).await;
    assert_eq!(all.files, 3);
    let nfo = downloads.join("Whole").join(release("E02")).join("e02.nfo");
    assert!(nfo.exists());
    superseded(&core, &id2, &all.id).await;

    // Removing the pack with its files leaves the episodes.
    let key = apitorrent_core::Key::new(DEFAULT_SPACE, t.id.clone());
    core.remove(&key, true).await.unwrap();
    assert!(!dir.join("e02.mkv").exists() && two.join("e02.mkv").exists());

    // Still there, unchecked, after a restart.
    core.shutdown().await.unwrap();
    let core = common::core(root.path()).await;
    seeding(&core, &all.id).await;
    seeding(&core, &id1).await;
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_can_t_be_a_pack_leaves_nothing_behind() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, user) = f.admin_and_user();
    let downloads = std::path::absolute(root.path().join("downloads")).unwrap();
    let one = downloads.join("Film One (2001).mkv");
    let two = downloads.join("Film Two (2003).mkv");
    std::fs::write(&one, vec![1; 40_000]).unwrap();
    std::fs::write(&two, vec![2; 40_000]).unwrap();
    let ida = seeded(&app, &admin, &one, &json!({})).await;
    let public = json!({ "private": false, "source": null, "format": "v2" });
    let idb = seeded(&app, &admin, &two, &public).await;

    // They needn't be episodes. What they don't agree on is left to ask.
    let ask = json!({ "torrents": [ida, idb] });
    let r = send(&app, Req::post(PREVIEW).bearer(&user).json(&ask)).await;
    let p: PackPreview = r.typed();
    assert_eq!((p.name.as_str(), p.origins.len()), ("Film", 2));
    let ask = json!({ "torrents": [ida] });
    let r = send(&app, Req::post(PREVIEW).bearer(&user).json(&ask)).await;
    assert_eq!(r.typed::<PackPreview>().torrents.len(), 1);

    let good = json!({
        "torrents": [ida, idb],
        "name": "Films",
        "savePath": downloads.to_str().unwrap(),
    });
    let with = |key: &str, value: Value| {
        let mut body = good.clone();
        body[key] = value;
        body
    };
    for body in [
        with("torrents", json!([ida])),
        with("torrents", json!([ida, ida])),
        with("torrents", json!([])),
        with("name", json!("")),
        with("name", json!("../Films")),
        with("name", json!("a/b")),
        with("savePath", json!("relative")),
        with("trackers", json!([["not a url"]])),
        with("pieceLength", json!(1000)),
        // It is there already.
        with("name", json!("Film One (2001).mkv")),
    ] {
        let r = send(&app, Req::post(PACK).bearer(&user).json(&body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}: {}", r.json());
    }
    let unknown = with("torrents", json!([ida, "nope"]));
    let r = send(&app, Req::post(PACK).bearer(&user).json(&unknown)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, Req::post(PACK).json(&good)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let mut left: Vec<_> = std::fs::read_dir(&downloads)
        .unwrap()
        .map(|e| e.unwrap().path())
        // The storage folder's own marker.
        .filter(|p| !p.ends_with(".apitorrent-root"))
        .collect();
    left.sort();
    assert_eq!(left, [one.clone(), two.clone()]);

    // Without seeding it, the torrent is there to download, and to seed later.
    let (job, t) = made(&app, &user, PACK, &good).await;
    assert!(!t.seeding);
    let seed = format!("/api/v1/jobs/{job}/seed");
    let r = send(&app, Req::post(seed).bearer(&user)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    seeding(&core, &t.id).await;

    // The space's users see packs, and only those.
    let r = send(&app, Req::get("/api/v1/jobs").bearer(&user)).await;
    let jobs: Vec<Job> = r.typed();
    assert!(!jobs.is_empty() && jobs.iter().all(|j| j.kind == JobKind::Pack));
    core.shutdown().await.unwrap();
}

/// Links don't cross disks: that takes a copy, which has to be asked for.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_disk_needs_a_copy() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let Ok(elsewhere) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let disk = |p: &Path| std::fs::metadata(p).unwrap().dev();
    if disk(root.path()) == disk(elsewhere.path()) {
        return;
    }
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin = f.admin_token();
    let mut ids = Vec::new();
    for e in 1..=2 {
        let name = format!("Show S01E0{e}.mkv");
        let file = root.path().join("downloads").join(name);
        std::fs::write(&file, vec![e; 40_000]).unwrap();
        ids.push(seeded(&app, &admin, &file, &json!({})).await);
    }
    let mut body = json!({
        "torrents": ids,
        "name": "Show S01",
        "savePath": elsewhere.path().to_str().unwrap(),
        "seed": true,
    });
    let r = send(&app, Req::post(PACK).bearer(&admin).json(&body)).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["code"], "needs_copy", "{}", r.json());
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    body["copy"] = json!(true);
    let (_, t) = made(&app, &admin, PACK, &body).await;
    assert!(t.seeding, "{t:?}");
    let copied = elsewhere.path().join("Show S01").join("Show S01E02.mkv");
    assert_eq!(std::fs::read(copied).unwrap(), vec![2; 40_000]);
    seeding(&core, &t.id).await;
    core.shutdown().await.unwrap();
}
