//! `POST /torrents/{id}/peers`: peers added by hand.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::TorrentState;

use common::files::{Server, data, key, seeder, torrent, wait_for};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peers_are_added_by_hand() {
    let s = Server::new().await;
    let files = [("film.mkv", data(300_000, 1))];
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let path = format!("/torrents/{id}/peers");

    // One bad address refuses them all, and is named.
    let r = s
        .post(&path, &json!({ "peers": ["192.0.2.1:6881", "192.0.2.1"] }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let e = r.json();
    assert_eq!(e["code"], "invalid_request");
    let message = e["message"].as_str().unwrap();
    assert!(message.ends_with("number 2 (`192.0.2.1`)"), "{message}");

    s.core.ban("192.0.2.7").unwrap();
    let (session, _seed, _dir) = seeder(&files, 0).await;
    let there = session.listen_addr().to_string();
    let r = s
        .post(&path, &json!({ "peers": ["192.0.2.7:6881", there] }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    assert_eq!(
        r.json()["peers"],
        json!([
            { "address": "192.0.2.7:6881", "outcome": "banned", "detail": null },
            { "address": there, "outcome": "connected", "detail": null },
        ])
    );
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;

    let r = s
        .post("/torrents/nope/peers", &json!({ "peers": [there] }))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// A private torrent's peers come from its tracker alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_torrent_takes_none() {
    let s = Server::new().await;
    let bytes = TorrentBuilder::new("secret.txt", Version::V1)
        .piece_length(16 * 1024)
        .private(true)
        .file(FileSource::from_bytes(&[], b"hello world".to_vec()))
        .build()
        .unwrap();
    let id = s.add(&bytes, &s.token).await;
    let r = s
        .post(
            &format!("/torrents/{id}/peers"),
            &json!({ "peers": ["192.0.2.1:6881"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["code"], "private_torrent");
}

/// A magnet link needs peers before anything is known about it. A paused one keeps them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_link_gets_its_metadata_from_one() {
    let s = Server::new().await;
    let files = [("film.mkv", data(300_000, 1))];
    let (session, _seed, _dir) = seeder(&files, 0).await;
    let t = apitorrent_metainfo::Torrent::from_bytes(&torrent(&files)).unwrap();
    let uri = apitorrent_metainfo::Magnet::new(t.info.info_hashes()).to_uri();
    let r = s
        .post(
            "/torrents",
            &json!({ "source": { "kind": "magnet", "uri": uri }, "paused": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let there = session.listen_addr().to_string();
    let r = s
        .post(
            &format!("/torrents/{id}/peers"),
            &json!({ "peers": [there] }),
        )
        .await;
    assert_eq!(r.json()["peers"][0]["outcome"], "notRunning");
    s.core.resume(&key(&id)).await.unwrap();
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
}
