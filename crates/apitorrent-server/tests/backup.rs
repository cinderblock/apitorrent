//! `/api/v1/backups`: who may make, take, and restore backups, and files of any size.

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::json;
use tower::ServiceExt as _;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, TokenScope};
use apitorrent_server::AuthMode;
use apitorrent_types::backup::{Backups, RestorePreview};

use common::{AuthFixture, PASSWORD, Req, app, core, send, torrent_json};

async fn status(app: &axum::Router, token: &str) -> Backups {
    let resp = send(app, Req::get("/api/v1/backups").bearer(token)).await;
    assert_eq!(resp.status, StatusCode::OK);
    resp.typed()
}

/// Send a file as it is, and return the answer's status and body.
async fn upload(app: &axum::Router, token: &str, file: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let mut req = Req::post("/api/v1/backups/upload")
        .bearer(token)
        .header("content-type", "application/zip")
        .build();
    *req.body_mut() = Body::from(file);
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await;
    (status, body.unwrap().to_vec())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_over_the_api() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, una) = f.admin_and_user();
    let info = send(&app, Req::get("/api/v1/info").bearer(&una)).await;
    let capabilities = info.json()["capabilities"].clone();
    assert!(capabilities.as_array().unwrap().contains(&json!("backup")));
    let add = Req::post("/api/v1/torrents").bearer(&admin);
    let add = send(&app, add.raw_json(torrent_json())).await;
    assert!(add.status.is_success());

    let resp = send(&app, Req::post("/api/v1/backups").bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::ACCEPTED);
    let mut now = status(&app, &admin).await;
    while now.making || now.files.is_empty() {
        assert_eq!(now.error, None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        now = status(&app, &admin).await;
    }
    let name = now.files[0].name.clone();
    let at = format!("/api/v1/backups/{name}");
    let there = send(&app, Req::get(&at).bearer(&admin)).await;
    assert_eq!(there.status, StatusCode::OK);
    assert_eq!(there.body.len() as u64, now.files[0].bytes);
    let how = there.headers["content-disposition"].to_str().unwrap();
    assert!(how.contains(&name), "{how}");
    assert_eq!(there.headers["cache-control"], "no-store");

    // Others see and do nothing here.
    let token = "x".repeat(32);
    let restore = json!({ "token": token, "torrents": true });
    for req in [
        Req::get("/api/v1/backups"),
        Req::post("/api/v1/backups"),
        Req::get(&at),
        Req::new("DELETE", &at),
        Req::post(format!("{at}/open")),
        Req::post("/api/v1/backups/upload"),
        Req::post("/api/v1/backups/preview").json(&json!({ "token": token })),
        Req::post("/api/v1/backups/restore").json(&restore),
    ] {
        let resp = send(&app, req.bearer(&una)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN);
        assert_eq!(resp.code(), "admin_only");
    }

    // Only a backup's own name leads anywhere.
    for other in [
        "..%2Fdata%2Fapitorrent.db",
        "apitorrent.db",
        "%2Fetc%2Fpasswd",
    ] {
        for method in ["GET", "DELETE"] {
            let req = Req::new(method, format!("/api/v1/backups/{other}"));
            let resp = send(&app, req.bearer(&admin)).await;
            assert_eq!(resp.status, StatusCode::NOT_FOUND, "{method} {other}");
        }
    }
    assert!(root.path().join("data/apitorrent.db").exists());

    // Restored on a server that lost its torrent: read there, or sent from here.
    let id = core.list(None)[0].id.clone();
    let gone = Req::new("DELETE", format!("/api/v1/torrents/{id}")).bearer(&admin);
    assert_eq!(send(&app, gone).await.status, StatusCode::NO_CONTENT);
    let open = send(&app, Req::post(format!("{at}/open")).bearer(&admin)).await;
    assert_eq!(open.typed::<RestorePreview>().to_add, 1);
    let (code, body) = upload(&app, &admin, there.body).await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let preview: RestorePreview = serde_json::from_slice(&body).unwrap();
    assert_eq!((preview.to_add, preview.torrents), (1, 1));
    let look = json!({ "token": preview.token, "folders": [], "settings": true });
    let look = Req::post("/api/v1/backups/preview").json(&look);
    let look = send(&app, look.bearer(&admin)).await;
    assert_eq!(look.typed::<RestorePreview>().to_add, 1);
    let go = json!({ "token": preview.token, "torrents": true });
    let go = Req::post("/api/v1/backups/restore").json(&go);
    let go = send(&app, go.bearer(&admin)).await;
    assert_eq!(go.status, StatusCode::ACCEPTED);
    let mut st = status(&app, &admin).await.restore.unwrap();
    while st.running {
        tokio::time::sleep(Duration::from_millis(20)).await;
        st = status(&app, &admin).await.restore.unwrap();
    }
    assert_eq!((st.added, st.error), (1, None));
    assert_eq!(core.list(None)[0].id, id);

    let delete = send(&app, Req::new("DELETE", &at).bearer(&admin)).await;
    assert_eq!(delete.status, StatusCode::NO_CONTENT);
    assert!(status(&app, &admin).await.files.is_empty());
    core.shutdown().await.unwrap();
}

/// An admin's token that may only read sees the backups, and can't take the secrets in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_is_not_enough() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let meta = ClientMeta::default();
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let admin = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let read = CreateTokenRequest {
        name: "monitor".into(),
        scope: TokenScope::Read,
        purpose: apitorrent_auth::TokenPurpose::Api,
        expires_in_days: None,
    };
    let read = f.auth.create_token(&admin, &read, &meta).unwrap().token;
    let made = core.make_backup(false).await.unwrap();
    assert_eq!(status(&app, &read).await.files, std::slice::from_ref(&made));
    let at = format!("/api/v1/backups/{}", made.name);
    for req in [
        Req::get(&at),
        Req::new("DELETE", &at),
        Req::post(format!("{at}/open")),
        Req::post("/api/v1/backups"),
    ] {
        let resp = send(&app, req.bearer(&read)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN);
        assert_eq!(resp.code(), "read_only");
    }
    assert_eq!(status(&app, &read).await.files.len(), 1);
    core.shutdown().await.unwrap();
}

/// The limit for other requests' bodies, 64 MiB, doesn't hold for a backup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_and_broken_files() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, _) = f.admin_and_user();
    for size in [0, 5, 65 * 1024 * 1024] {
        let (code, body) = upload(&app, &admin, vec![7; size]).await;
        let said = String::from_utf8_lossy(&body);
        assert_eq!(code, StatusCode::BAD_REQUEST, "{size}: {said}");
        assert!(said.contains("isn't an apitorrent backup"), "{said}");
    }
    // Nothing of them stays.
    let left = std::fs::read_dir(root.path().join("data/backup-work"));
    assert_eq!(left.unwrap().count(), 0);
    core.shutdown().await.unwrap();
}
