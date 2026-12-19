//! `POST /torrents/queue`: placing a block of torrents next to another in the queue.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentSummary;

use common::{AuthFixture, Req, app, core, send, torrent_json_named};

/// The torrent ids, front of the queue first.
async fn queue(app: &axum::Router, token: &str) -> Vec<String> {
    let resp = send(app, Req::get("/api/v1/torrents").bearer(token)).await;
    assert_eq!(resp.status, StatusCode::OK);
    let mut list: Vec<TorrentSummary> = resp.typed();
    list.sort_by_key(|t| t.queue_position);
    list.into_iter().map(|t| t.id).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_is_started_by_force() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let added = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&token)
            .raw_json(torrent_json_named("a.txt")),
    )
    .await;
    let id = added.json()["id"].as_str().unwrap().to_owned();
    for on in [true, false] {
        let resp = send(
            &app,
            Req::new("PUT", format!("/api/v1/torrents/{id}/force-start"))
                .bearer(&token)
                .json(&json!({ "on": on })),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NO_CONTENT);
        let list: Vec<TorrentSummary> = send(&app, Req::get("/api/v1/torrents").bearer(&token))
            .await
            .typed();
        assert_eq!(list[0].forced, on);
    }
    let resp = send(
        &app,
        Req::new("PUT", "/api/v1/torrents/nope/force-start")
            .bearer(&token)
            .json(&json!({ "on": true })),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_block_moves_next_to_the_anchor_in_queue_order() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let mut ids = Vec::new();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        let resp = send(
            &app,
            Req::post("/api/v1/torrents")
                .bearer(&token)
                .raw_json(torrent_json_named(name)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::CREATED);
        ids.push(resp.json()["id"].as_str().unwrap().to_owned());
    }
    let [one, two, three, four]: [String; 4] = queue(&app, &token).await.try_into().unwrap();

    // The 4th and 2nd (asked out of order) land after the 3rd, in their queue order.
    let resp = send(
        &app,
        Req::post("/api/v1/torrents/queue")
            .bearer(&token)
            .json(&json!({ "ids": [four, two], "anchor": three, "side": "after" })),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert_eq!(
        queue(&app, &token).await,
        [&one, &three, &two, &four].map(String::clone)
    );

    // The 4th goes to the front, before the 1st.
    let resp = send(
        &app,
        Req::post("/api/v1/torrents/queue")
            .bearer(&token)
            .json(&json!({ "ids": [four], "anchor": one, "side": "before" })),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert_eq!(
        queue(&app, &token).await,
        [&four, &one, &three, &two].map(String::clone)
    );

    // An unknown torrent changes nothing.
    let resp = send(
        &app,
        Req::post("/api/v1/torrents/queue")
            .bearer(&token)
            .json(&json!({ "ids": ["nope"], "anchor": one, "side": "before" })),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    assert_eq!(
        queue(&app, &token).await,
        [&four, &one, &three, &two].map(String::clone)
    );
}
