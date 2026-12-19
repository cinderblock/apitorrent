//! Watch folders through the API: only server admins see them and how they are doing.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_admins_see_watch_folders() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let watched = root.path().join("watch");

    let settings = || Req::get("/api/v1/settings");
    let mut new: Value = send(&app, settings().bearer(&admin)).await.json();
    new["watchFolders"] = json!([
        { "path": watched.to_str().unwrap(), "options": { "label": "tv" } },
        { "path": root.path().join("off").to_str().unwrap(), "enabled": false },
    ]);
    let put = Req::new("PUT", "/api/v1/settings");
    let resp = send(&app, put.bearer(&admin).json(&new)).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);

    let seen: Value = send(&app, settings().bearer(&admin)).await.json();
    assert_eq!(seen["watchFolders"][0]["options"]["label"], "tv");
    assert_eq!(seen["watchFolders"][0]["after"], "rename");
    let seen: Value = send(&app, settings().bearer(&user)).await.json();
    assert_eq!(seen["watchFolders"], json!([]));

    let status = || Req::get("/api/v1/watch-folders");
    let resp = send(&app, status().bearer(&user)).await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    let status: Value = send(&app, status().bearer(&admin)).await.json();
    assert_eq!(
        status.as_array().unwrap().len(),
        1,
        "only those that are on"
    );
    assert_eq!(status[0]["path"], watched.to_str().unwrap());
    core.shutdown().await.unwrap();
}
