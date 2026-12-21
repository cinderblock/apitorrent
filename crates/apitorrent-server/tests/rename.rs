//! `PUT /torrents/{id}/name` and `POST /torrents/{id}/rename`.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentDetail;

use common::{AuthFixture, Req, app, core, send, torrent_json_named};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn torrents_and_files_get_new_names() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let resp = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&token)
            .raw_json(torrent_json_named("a.txt")),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CREATED);
    let id = resp.json()["id"].as_str().unwrap().to_owned();
    let url = format!("/api/v1/torrents/{id}");

    let name = |name: serde_json::Value| {
        Req::new("PUT", format!("{url}/name"))
            .bearer(&token)
            .json(&json!({ "name": name }))
    };
    let rename = |from: &str, to: &str| {
        Req::post(format!("{url}/rename"))
            .bearer(&token)
            .json(&json!({ "from": from, "to": to }))
    };
    let resp = send(&app, name(json!("Mine"))).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let resp = send(&app, rename("a.txt", "docs/b.txt")).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let resp = send(&app, rename("docs/b.txt", "docs/b?.txt")).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    assert_eq!(resp.code(), "invalid_request");

    let d: TorrentDetail = send(&app, Req::get(&url).bearer(&token)).await.typed();
    assert_eq!(d.summary.name, "Mine");
    assert_eq!(d.original_name.as_deref(), Some("a.txt"));
    assert_eq!(d.files[0].path, "docs/b.txt");
    assert_eq!(d.files[0].original_path.as_deref(), Some("a.txt"));

    let resp = send(&app, name(json!(null))).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let d: TorrentDetail = send(&app, Req::get(&url).bearer(&token)).await.typed();
    assert_eq!(d.summary.name, "a.txt");
    assert_eq!(d.original_name, None);

    // Signed out, nothing.
    let resp = send(&app, Req::post(format!("{url}/rename")).json(&json!({}))).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
}
