//! The read-only folder through the API: only server admins see how it is doing, and a server
//! that can't show one says so rather than taking the setting.

mod common;

use axum::http::StatusCode;
use serde_json::Value;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_admins_see_how_it_is_doing() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let status = || Req::get("/api/v1/read-only-folder");
    let resp = send(&app, status().bearer(&user)).await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    let seen: Value = send(&app, status().bearer(&admin)).await.json();
    assert_eq!(seen["supported"], false);
    assert_eq!(seen["state"], "off");

    // Off by default. Nothing here shows it, so it can't be turned on.
    let settings = Req::get("/api/v1/settings").bearer(&admin);
    let mut new: Value = send(&app, settings).await.json();
    assert_eq!(new["readOnlyFolder"]["enabled"], false);
    new["readOnlyFolder"]["enabled"] = true.into();
    new["readOnlyFolder"]["path"] = root.path().join("folder").to_str().unwrap().into();
    let put = Req::new("PUT", "/api/v1/settings").bearer(&admin);
    let resp = send(&app, put.json(&new)).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    core.shutdown().await.unwrap();
}
