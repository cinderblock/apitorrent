//! `GET /torrents/{id}/pieces`: a torrent's piece map, and what changed in it.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::pieces::PieceMapUpdate;

use common::{AuthFixture, Req, app, core, send, torrent_json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_piece_map_of_a_torrent() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let add = Req::post("/api/v1/torrents").bearer(&token);
    let r = send(&app, add.raw_json(torrent_json())).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let get = |after: &str| {
        let uri = format!("/api/v1/torrents/{id}/pieces{after}");
        send(&app, Req::get(uri).bearer(&token))
    };
    let runs = |u: &PieceMapUpdate| {
        base64::engine::general_purpose::STANDARD
            .decode(&u.runs)
            .unwrap()
    };

    // Null until its files have been looked at.
    let mut map: Option<PieceMapUpdate> = None;
    for _ in 0..500 {
        let r = get("").await;
        assert_eq!(r.status, StatusCode::OK);
        map = r.typed();
        if map.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let map = map.expect("a map once checked");
    assert!(map.whole);
    assert_eq!((map.count, map.seeds), (1, 0));
    assert_eq!(runs(&map), [1, 0], "one piece, missing");

    // Nothing changed since: one run that says so.
    let next: Option<PieceMapUpdate> = get(&format!("?since={}", map.revision)).await.typed();
    let next = next.unwrap();
    assert!(!next.whole);
    assert_eq!(next.revision, map.revision);
    assert_eq!(runs(&next), [1, 0xFF]);

    // A revision nobody gave out gets everything, and a torrent that isn't here nothing.
    let other: Option<PieceMapUpdate> = get("?since=7").await.typed();
    assert!(other.unwrap().whole);
    let r = send(
        &app,
        Req::get(format!("/api/v1/torrents/{}/pieces", "0".repeat(40))).bearer(&token),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, Req::get(format!("/api/v1/torrents/{id}/pieces"))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}
