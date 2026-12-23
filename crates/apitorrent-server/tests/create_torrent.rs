//! Making torrents from files on the server, through the API: who may, progress and
//! cancelling, the `.torrent` and magnet link, and seeding the files where they are.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, Principal, Role, TokenScope};
use apitorrent_core::Core;
use apitorrent_metainfo::{Torrent, Version};
use apitorrent_server::AuthMode;
use apitorrent_types::create::CreatedTorrent;
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceRole, SpaceSettings, UpdateSpaceRequest};
use apitorrent_types::{Job, JobOutcome, TorrentState};

use common::{AuthFixture, PASSWORD, Req, app, core, send};

const CREATE: &str = "/api/v1/torrents/create/jobs";

async fn start(app: &axum::Router, token: &str, body: &Value) -> Job {
    let r = send(app, Req::post(CREATE).bearer(token).json(body)).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.json());
    r.typed()
}

async fn finished(app: &axum::Router, token: &str, id: u64) -> Job {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let r = send(app, Req::get(format!("/api/v1/jobs/{id}")).bearer(token)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json());
        let job: Job = r.typed();
        if job.outcome.is_some() {
            return job;
        }
        assert!(Instant::now() < deadline, "never finished: {job:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn created(app: &axum::Router, token: &str, body: &Value) -> (u64, CreatedTorrent) {
    let id = start(app, token, body).await.id;
    match finished(app, token, id).await.outcome {
        Some(JobOutcome::Create { torrent }) => (id, torrent),
        other => panic!("{other:?}"),
    }
}

/// Every file below `dir`, with its size.
fn tree(dir: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                let path = e.path();
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                out.push((name.into_owned(), m.len()));
            }
        }
    }
    out.sort();
    out
}

async fn seeding(core: &Core, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let t = core
            .list(Some(DEFAULT_SPACE))
            .into_iter()
            .find(|t| t.id == id)
            .expect("the torrent is in the space");
        assert!(
            !matches!(t.state, TorrentState::Checking | TorrentState::Error),
            "{t:?}"
        );
        if t.state == TorrentState::Seeding {
            return;
        }
        assert!(Instant::now() < deadline, "not seeding: {t:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_format_is_made_and_seeds_in_place() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin = f.admin_token();
    let downloads = std::path::absolute(root.path().join("downloads")).unwrap();

    for (format, version) in [
        ("v1", Version::V1),
        ("v2", Version::V2),
        ("hybrid", Version::Hybrid),
    ] {
        let dir = downloads.join(format!("Pack {format}"));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![1; 70_000]).unwrap();
        std::fs::write(dir.join("sub").join("b.bin"), vec![2; 30_000]).unwrap();
        let before = tree(&downloads);

        let (job, t) = created(
            &app,
            &admin,
            &json!({
                "path": dir.to_str().unwrap(),
                "format": format,
                "trackers": [["http://127.0.0.1:9/announce"]],
                "private": true,
                "source": "TEST",
                "comment": "made here",
            }),
        )
        .await;
        assert_eq!((t.size, t.files, t.seeding), (100_000, 2, false));
        assert_eq!(t.save_path, downloads.to_str().unwrap());
        assert!(t.magnet.starts_with("magnet:?"), "{}", t.magnet);
        assert!(core.list(Some(DEFAULT_SPACE)).iter().all(|x| x.id != t.id));

        let r = send(
            &app,
            Req::get(format!("/api/v1/jobs/{job}/torrent")).bearer(&admin),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.headers["content-type"], "application/x-bittorrent");
        let disposition = r.headers["content-disposition"].to_str().unwrap();
        assert!(
            disposition.contains(&format!("filename=\"Pack {format}.torrent\"")),
            "{disposition}"
        );
        let file = Torrent::from_bytes(&r.body).unwrap();
        assert_eq!(file.info.version(), version);
        assert_eq!(file.info_hashes().id_string(), t.id);
        assert!(file.info.private);

        // Seeding it changes nothing on disk, and needs no check.
        let seed = format!("/api/v1/jobs/{job}/seed");
        let r = send(&app, Req::post(&seed).bearer(&admin)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json());
        let Some(JobOutcome::Create { torrent }) = r.typed::<Job>().outcome else {
            panic!("{}", r.json())
        };
        assert!(torrent.seeding);
        seeding(&core, &t.id).await;
        assert_eq!(tree(&downloads), before);
        let r = send(&app, Req::post(&seed).bearer(&admin)).await;
        assert_eq!(r.status, StatusCode::CONFLICT);

        // Forgetting the job keeps the torrent.
        let uri = format!("/api/v1/jobs/{job}");
        let r = send(&app, Req::new("DELETE", &uri).bearer(&admin)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        let r = send(&app, Req::get(&uri).bearer(&admin)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        seeding(&core, &t.id).await;
    }

    // It still seeds, unchecked, after a restart.
    core.shutdown().await.unwrap();
    let core = common::core(root.path()).await;
    let torrents = core.list(Some(DEFAULT_SPACE));
    assert_eq!(torrents.len(), 3);
    for t in torrents {
        seeding(&core, &t.id).await;
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeding_is_for_unchanged_files_in_the_space_s_folders() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin = f.admin_token();
    let downloads = std::path::absolute(root.path().join("downloads")).unwrap();

    // Without storage roots, a space may save anywhere.
    let space = core.space(DEFAULT_SPACE).unwrap();
    let settings = SpaceSettings {
        storage_roots: vec![downloads.to_str().unwrap().to_owned()],
        ..space.settings
    };
    core.update_space(
        DEFAULT_SPACE,
        UpdateSpaceRequest {
            name: space.name,
            description: space.description,
            settings,
        },
    )
    .await
    .unwrap();

    // Made and added in one go.
    let one = downloads.join("one.bin");
    std::fs::write(&one, vec![3; 40_000]).unwrap();
    let body = json!({ "path": one.to_str().unwrap(), "seed": true });
    let (_, t) = created(&app, &admin, &body).await;
    assert!(t.seeding && t.seed_problem.is_none(), "{t:?}");
    seeding(&core, &t.id).await;
    // The same files again: the `.torrent` is made, and the reason it wasn't added said.
    let (_, t) = created(&app, &admin, &body).await;
    assert!(!t.seeding && t.seed_problem.is_some(), "{t:?}");

    // A file that changed since isn't what the hashes are of.
    let two = downloads.join("two.bin");
    std::fs::write(&two, vec![4; 40_000]).unwrap();
    let (job, _) = created(&app, &admin, &json!({ "path": two.to_str().unwrap() })).await;
    std::fs::write(&two, vec![5; 41_000]).unwrap();
    let seed = format!("/api/v1/jobs/{job}/seed");
    let r = send(&app, Req::post(&seed).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json()["message"].as_str().unwrap().contains("changed"));

    // Outside the folders the space may save in, it can be made, but not seeded.
    let outside = std::path::absolute(root.path().join("outside.bin")).unwrap();
    std::fs::write(&outside, vec![6; 40_000]).unwrap();
    let path = outside.to_str().unwrap();
    let r = send(
        &app,
        Req::post(CREATE)
            .bearer(&admin)
            .json(&json!({ "path": path, "seed": true })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json());
    let (job, _) = created(&app, &admin, &json!({ "path": path })).await;
    let seed = format!("/api/v1/jobs/{job}/seed");
    let r = send(&app, Req::post(&seed).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json());

    // What can't be made is refused before a job starts.
    for body in [
        json!({ "path": "relative" }),
        json!({ "path": downloads.join("missing").to_str().unwrap() }),
        json!({ "path": path, "pieceLength": 1000 }),
        json!({ "path": path, "trackers": [["not a url"]] }),
        json!({ "path": path, "webSeeds": ["ftp://files.example/"] }),
    ] {
        let r = send(&app, Req::post(CREATE).bearer(&admin).json(&body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}: {}", r.json());
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_job_reports_bytes_and_can_be_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin = f.admin_token();
    // Far more than can be hashed before it is cancelled, and no disk space: it is sparse.
    let big = std::path::absolute(root.path().join("downloads").join("big.bin")).unwrap();
    let file = std::fs::File::create(&big).unwrap();
    if !sparse(&big) {
        return;
    }
    let size = 400 * 1024 * 1024 * 1024;
    file.set_len(size).unwrap();
    drop(file);

    let body = json!({ "path": big.to_str().unwrap() });
    let id = start(&app, &admin, &body).await.id;
    let uri = format!("/api/v1/jobs/{id}");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let job: Job = send(&app, Req::get(&uri).bearer(&admin)).await.typed();
        assert!(job.outcome.is_none(), "{job:?}");
        if job.progress.bytes && job.progress.done > 0 {
            assert_eq!(job.progress.total, size);
            assert_eq!(job.progress.current.as_deref(), Some("big.bin"));
            break;
        }
        assert!(Instant::now() < deadline, "{job:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // One at a time, it can't be forgotten while it runs, and there is nothing to download.
    let r = send(&app, Req::post(CREATE).bearer(&admin).json(&body)).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = send(&app, Req::new("DELETE", &uri).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = send(&app, Req::get(format!("{uri}/torrent")).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    let r = send(&app, Req::post(format!("{uri}/cancel")).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let job = finished(&app, &admin, id).await;
    assert_eq!(job.outcome, Some(JobOutcome::Cancelled));
    let r = send(&app, Req::get(format!("{uri}/torrent")).bearer(&admin)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Stopping the server doesn't wait for the hashing.
    start(&app, &admin, &body).await;
    tokio::time::timeout(Duration::from_secs(30), core.shutdown())
        .await
        .expect("shutdown waited for the hashing")
        .unwrap();
}

/// Whether growing a file takes no disk space here. Windows needs to be told; elsewhere it
/// is so, except on macOS file systems that aren't APFS.
fn sparse(file: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    std::process::Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(file)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_server_admins_make_torrents_and_see_the_jobs() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, user) = f.admin_and_user();
    let space_admin = space_admin(&f);
    let file = std::path::absolute(root.path().join("downloads").join("f.bin")).unwrap();
    std::fs::write(&file, vec![1; 20_000]).unwrap();
    let body = json!({ "path": file.to_str().unwrap() });

    let (job, _) = created(&app, &admin, &body).await;
    let uri = format!("/api/v1/jobs/{job}");
    let r = send(&app, Req::get("/api/v1/jobs").bearer(&admin)).await;
    assert_eq!(r.typed::<Vec<Job>>().len(), 1);

    for token in [
        &user,
        // Runs the space, but may not browse the server's files.
        &space_admin,
    ] {
        let r = send(&app, Req::post(CREATE).bearer(token).json(&body)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        let r = send(&app, Req::get("/api/v1/folders?files=true").bearer(token)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        for req in [
            Req::get(&uri),
            Req::get(format!("{uri}/torrent")),
            Req::post(format!("{uri}/seed")),
            Req::post(format!("{uri}/cancel")),
            Req::new("DELETE", &uri),
        ] {
            let r = send(&app, req.bearer(token)).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
    }
    let r = send(&app, Req::get("/api/v1/jobs").bearer(&space_admin)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.typed::<Vec<Job>>().is_empty());

    // Nobody signed in.
    let r = send(&app, Req::post(CREATE).json(&body)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(&app, Req::get(format!("{uri}/torrent"))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    core.shutdown().await.unwrap();
}

/// A token of someone who is an admin of the first space, and not of the server.
fn space_admin(f: &AuthFixture) -> String {
    let meta = ClientMeta::default();
    let signed_in =
        |secret: &str| -> Principal { f.auth.authenticate_session(secret).unwrap().unwrap() };
    let s = f
        .auth
        .password_login("admin", PASSWORD, &meta, None)
        .unwrap();
    let spaces = [(DEFAULT_SPACE, SpaceRole::Admin)];
    let link = f
        .auth
        .create_invitation(
            &signed_in(&s.secret),
            Role::User,
            &spaces,
            None,
            None,
            &meta,
        )
        .unwrap();
    let s = f
        .auth
        .enroll_with_password(&link.secret, "sam", None, PASSWORD, &meta, None)
        .unwrap();
    let req = CreateTokenRequest {
        name: "t".into(),
        scope: TokenScope::Full,
        purpose: apitorrent_auth::TokenPurpose::Api,
        expires_in_days: None,
    };
    f.auth
        .create_token(&signed_in(&s.secret), &req, &meta)
        .unwrap()
        .token
}
