//! SSL torrents over the API: giving a certificate, what is said about it, and that its private
//! key never comes back out.

mod common;
#[path = "../../apitorrent-engine/tests/publisher/mod.rs"]
mod publisher;

use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_core::Core;
use apitorrent_metainfo::{FileSource, Magnet, Torrent, TorrentBuilder, Version};
use apitorrent_types::TorrentState;
use apitorrent_types::backup::{MakeBackupRequest, RestoreRequest};

use common::files::{Server, add, data, key, start, torrent, wait_for, write};
use common::{Req, Resp, send};
use publisher::{HOUR, Order, Publisher};

const NAME: &str = "pack";

fn files() -> [(&'static str, Vec<u8>); 1] {
    [("film.mkv", data(300_000, 1))]
}

fn ssl_torrent(root: &str) -> Vec<u8> {
    let mut b = TorrentBuilder::new(NAME, Version::V1).ssl_cert(root);
    for (path, bytes) in files() {
        b = b.file(FileSource::from_bytes(&[path], bytes));
    }
    b.build().unwrap()
}

/// A certificate as the API takes it.
fn signed(publisher: &Publisher, order: Order<'_>) -> Value {
    let (certificate, key) = publisher.sign(order);
    json!({ "certificate": certificate, "privateKey": key })
}

async fn ask(s: &Server, method: &'static str, path: &str) -> Resp {
    let r = Req::new(method, format!("/api/v1{path}")).bearer(&s.token);
    send(&s.app, r).await
}

async fn give(s: &Server, id: &str, certificate: &Value) -> Resp {
    let r = Req::new("PUT", format!("/api/v1/torrents/{id}/certificate"));
    send(&s.app, r.bearer(&s.token).json(certificate)).await
}

/// Wait until the list says this is why it can't connect. The list is a moment behind.
async fn shows(s: &Server, id: &str, problem: Value) {
    let until = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let t = ask(s, "GET", &format!("/torrents/{id}")).await.json();
        let t = &t["summary"];
        if t["certificateProblem"] == problem && (t["state"] == "error") != problem.is_null() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < until,
            "{problem} isn't shown: {t}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_makes_it_run() {
    let publisher = Publisher::new();
    let bytes = ssl_torrent(&publisher.root);
    let named = Order::torrent(&[NAME]);

    // One server gets the certificate with the torrent, and has the files.
    let seeder = Server::new().await;
    write(&seeder.root.path().join("downloads"), &files());
    let mut request = add(&bytes);
    request["certificate"] = signed(&publisher, named);
    let r = seeder.post("/torrents", &request).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    wait_for(&seeder.core, &key(&id), TorrentState::Seeding).await;

    // The other finds out that it needs one.
    let s = Server::new().await;
    let preview = s
        .post(
            "/torrents/inspect",
            &json!({ "source": add(&bytes)["source"] }),
        )
        .await;
    assert_eq!(preview.json()["ssl"], true);
    assert_eq!(s.add(&bytes, &s.token).await, id);
    shows(&s, &id, json!("missing")).await;
    let status = ask(&s, "GET", &format!("/torrents/{id}")).await.json()["ssl"].clone();
    assert_eq!(status["certificate"], Value::Null);
    assert!(status["publisherValidUntil"].is_i64());

    let expired = Order {
        until: SystemTime::now() - HOUR / 2,
        ..named
    };
    for (problem, certificate) in [
        ("otherPublisher", signed(&Publisher::new(), named)),
        ("otherTorrent", signed(&publisher, Order::common("another"))),
        ("expired", signed(&publisher, expired)),
    ] {
        let r = give(&s, &id, &certificate).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
        assert_eq!(r.json()["problem"], problem);
        shows(&s, &id, json!(problem)).await;
    }

    let good = signed(&publisher, named);
    let r = give(&s, &id, &good).await.json();
    assert_eq!(r["problem"], Value::Null);
    assert_eq!(r["certificate"]["names"], json!([NAME, "a peer"]));
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let there = format!("127.0.0.1:{}", seeder.core.peer_port());
    let r = s
        .post(
            &format!("/torrents/{id}/peers"),
            &json!({ "peers": [there] }),
        )
        .await;
    assert_eq!(
        r.json()["peers"][0]["outcome"],
        "connected",
        "{:?}",
        r.json()
    );
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
    shows(&s, &id, Value::Null).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_no_certificate_is_refused() {
    let publisher = Publisher::new();
    let s = Server::new().await;
    let id = s.add(&ssl_torrent(&publisher.root), &s.token).await;
    let named = Order::torrent(&[NAME]);
    let good = signed(&publisher, named);
    let (certificate, private_key) = (&good["certificate"], &good["privateKey"]);
    let other = &signed(&publisher, named)["privateKey"];
    let locked = private_key.as_str().unwrap();
    let locked = locked.replace("PRIVATE KEY", "ENCRYPTED PRIVATE KEY");
    for (code, given) in [
        (
            "certificate_missing",
            json!({ "certificate": "", "privateKey": private_key }),
        ),
        ("private_key_missing", json!({ "certificate": certificate })),
        (
            "private_key_mismatch",
            json!({ "certificate": certificate, "privateKey": other }),
        ),
        (
            "private_key_locked",
            json!({ "certificate": certificate, "privateKey": locked }),
        ),
        (
            "invalid_request",
            json!({ "certificate": certificate, "privateKey": private_key, "dhParams": "x" }),
        ),
    ] {
        let r = give(&s, &id, &given).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        assert_eq!(r.json()["code"], code);
    }
    shows(&s, &id, json!("missing")).await;
    let missing = give(&s, "nope", &good).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // It is for SSL torrents only, and a magnet link doesn't say whether it is one.
    let open = torrent(&files());
    let open_id = s.add(&open, &s.token).await;
    let r = give(&s, &open_id, &good).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "not_ssl_torrent");
    let hashes = Torrent::from_bytes(&ssl_torrent("another"))
        .unwrap()
        .info_hashes();
    let magnet = Magnet::new(hashes).to_uri();
    let r = s
        .post(
            "/torrents",
            &json!({ "source": { "kind": "magnet", "uri": magnet }, "certificate": good }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "not_ssl_torrent");
}

/// What the API tells about the certificate has everything but its key, and a stored key stays
/// when only the certificate is given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_key_never_comes_back() {
    let publisher = Publisher::new();
    let s = Server::new().await;
    let id = s.add(&ssl_torrent(&publisher.root), &s.token).await;
    let path = format!("/torrents/{id}/certificate");
    assert_eq!(
        ask(&s, "GET", &path).await.json(),
        json!({ "certificate": null, "dhParams": null })
    );

    let mut given = signed(&publisher, Order::torrent(&[NAME]));
    let dh = "-----BEGIN DH PARAMETERS-----\nMAYCAQsCAQI=\n-----END DH PARAMETERS-----\n";
    given["dhParams"] = dh.into();
    assert_eq!(give(&s, &id, &given).await.status, StatusCode::OK);
    let stored = ask(&s, "GET", &path).await.json();
    assert_eq!(stored["certificate"], given["certificate"]);
    assert_eq!(stored["dhParams"], dh);

    let secret = given["privateKey"].as_str().unwrap();
    let secret = secret.lines().nth(1).unwrap();
    for path in [
        path.clone(),
        format!("/torrents/{id}"),
        "/torrents".to_owned(),
        format!("/torrents/{id}/torrent"),
        "/settings".to_owned(),
    ] {
        let r = ask(&s, "GET", &path).await;
        let body = String::from_utf8_lossy(&r.body).into_owned();
        assert!(!body.contains(secret), "{path} has the key");
        assert!(!body.contains("PRIVATE KEY"), "{path} has a key");
    }

    // Given back as it was read, without the key.
    let r = give(&s, &id, &stored).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    assert_eq!(r.json()["problem"], Value::Null);

    let r = ask(&s, "DELETE", &path).await;
    assert_eq!(r.json()["problem"], "missing");
    // The key is gone, too.
    let r = give(&s, &id, &stored).await;
    assert_eq!(r.json()["code"], "private_key_missing");
}

async fn problem(core: &Core, id: &str) -> Option<apitorrent_types::ssl::CertificateProblem> {
    let detail = core.detail(&key(id)).await.unwrap();
    detail.ssl.expect("it is an SSL torrent").problem
}

/// It is there after a restart, and after a restore on another server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_lasts() {
    let publisher = Publisher::new();
    let s = Server::new().await;
    write(&s.root.path().join("downloads"), &files());
    let mut request = add(&ssl_torrent(&publisher.root));
    request["certificate"] = signed(&publisher, Order::torrent(&[NAME]));
    let id = s.post("/torrents", &request).await.json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;

    let made = s
        .core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    let backup = s.core.open_backup(&made.name).await.unwrap();
    s.core.shutdown().await.unwrap();
    let Server {
        root, core, app, ..
    } = s;
    drop((core, app));
    let core = start(root.path()).await;
    wait_for(&core, &key(&id), TorrentState::Seeding).await;
    assert_eq!(problem(&core, &id).await, None);

    let elsewhere = tempfile::tempdir().unwrap();
    let new = start(elsewhere.path()).await;
    let preview = new.read_backup(backup).await.unwrap().preview.unwrap();
    let request = RestoreRequest {
        token: preview.token.clone(),
        folders: Vec::new(),
        torrents: true,
        paused: false,
        settings: false,
        rules: false,
        users: false,
        plugin_settings: false,
    };
    new.restore_backup(request).unwrap();
    let until = tokio::time::Instant::now() + Duration::from_secs(30);
    while new.backups().await.restore.is_none_or(|r| r.running) {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for(&new, &key(&id), TorrentState::Seeding).await;
    assert_eq!(problem(&new, &id).await, None);

    // Removing the torrent forgets it.
    new.remove(&key(&id), false).await.unwrap();
    new.add(
        apitorrent_types::spaces::DEFAULT_SPACE,
        serde_json::from_value(add(&ssl_torrent(&publisher.root))).unwrap(),
    )
    .await
    .unwrap();
    let missing = problem(&new, &id).await;
    assert_eq!(
        missing,
        Some(apitorrent_types::ssl::CertificateProblem::Missing)
    );
}
