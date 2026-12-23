//! Torrents over I2P: `PUT /torrents/{id}/network`, the router's settings, and how it is doing.
//! No router is here, so torrents that are only on I2P wait.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::{ClientMeta, CreateTokenRequest, TokenScope};
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::files::{Server, add, data, key, start, torrent};
use common::{Req, Resp, send};

const THERE: &str = "http://tracker2.postman.i2p/announce.php";
const HERE: &str = "udp://tracker.invalid:1337/announce";

async fn get(s: &Server, path: &str) -> Value {
    let r = send(&s.app, Req::get(format!("/api/v1{path}")).bearer(&s.token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    r.json()
}

async fn put(s: &Server, path: &str, body: &Value) -> Resp {
    let r = Req::new("PUT", format!("/api/v1{path}")).bearer(&s.token);
    send(&s.app, r.json(body)).await
}

/// Add a magnet link with these trackers. Its ID, and the networks it is on.
async fn added(s: &Server, seed: u64, trackers: &[&str], network: Option<&str>) -> (String, Value) {
    let bytes = torrent(&[("a", data(1000, seed))]);
    let t = apitorrent_metainfo::Torrent::from_bytes(&bytes).unwrap();
    let mut uri = apitorrent_metainfo::Magnet::new(t.info.info_hashes()).to_uri();
    for t in trackers {
        uri = format!("{uri}&tr={t}");
    }
    let mut body = json!({ "source": { "kind": "magnet", "uri": uri } });
    if let Some(n) = network {
        body["network"] = n.into();
    }
    let r = s.post("/torrents", &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let network = get(s, &format!("/torrents/{id}")).await["summary"]["network"].clone();
    (id, network)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrents_networks_are_chosen_changed_and_kept() {
    let s = Server::new().await;
    assert_eq!(added(&s, 1, &[], None).await.1, "internet");
    assert_eq!(added(&s, 2, &[HERE], None).await.1, "internet");
    assert_eq!(added(&s, 3, &[THERE, HERE], None).await.1, "internet");
    assert_eq!(added(&s, 4, &[HERE], Some("i2p")).await.1, "i2p");
    let (magnet, network) = added(&s, 5, &[THERE], None).await;
    assert_eq!(network, "i2p");

    // One with its files, which the engine runs already.
    let mut body = add(&torrent(&[("film.mkv", data(300_000, 6))]));
    body["network"] = "both".into();
    let r = s.post("/torrents", &body).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let detail = format!("/torrents/{id}");
    assert_eq!(get(&s, &detail).await["summary"]["network"], "both");
    for id in [&id, &magnet] {
        let path = format!("/torrents/{id}");
        for network in ["internet", "both", "i2p"] {
            let body = json!({ "network": network });
            let r = put(&s, &format!("{path}/network"), &body).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT);
            assert_eq!(get(&s, &path).await["summary"]["network"], network);
        }
    }

    // Trackers on a network the torrent isn't on are listed, and said to be unused.
    let tiers = json!({ "tiers": [[THERE], [HERE]] });
    let r = put(&s, &format!("{detail}/trackers"), &tiers).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.json());
    let d = get(&s, &detail).await;
    let mut unused: Vec<_> = d["trackerStatus"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["tier"].as_i64().unwrap(), t["unused"].as_bool().unwrap()))
        .collect();
    unused.sort_unstable();
    assert_eq!(unused, [(0, false), (1, true)]);

    let r = put(&s, "/torrents/nope/network", &json!({ "network": "i2p" })).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = put(
        &s,
        &format!("{detail}/network"),
        &json!({ "network": "tor" }),
    )
    .await;
    assert!(r.status.is_client_error());

    // They outlast the server.
    s.core.shutdown().await.unwrap();
    let core = start(s.root.path()).await;
    for id in [&id, &magnet] {
        let t = core.store().get(&key(id)).unwrap();
        assert_eq!(t.network, apitorrent_types::i2p::TorrentNetwork::I2p);
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_may_only_look_changes_no_network() {
    let s = Server::new().await;
    let (id, _) = added(&s, 1, &[THERE], None).await;
    let admin = s.admin();
    let request = CreateTokenRequest {
        name: "read".into(),
        scope: TokenScope::Read,
        purpose: apitorrent_auth::TokenPurpose::Api,
        expires_in_days: None,
    };
    let meta = ClientMeta::default();
    let read = s
        .auth
        .auth
        .create_token_in(&admin, DEFAULT_SPACE, &request, &meta)
        .unwrap()
        .token;
    let uri = format!("/api/v1/torrents/{id}/network");
    let body = json!({ "network": "internet" });
    let r = send(&s.app, Req::new("PUT", &uri).bearer(&read).json(&body)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(&s.app, Req::new("PUT", &uri).json(&body)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let d = get(&s, &format!("/torrents/{id}")).await;
    assert_eq!(d["summary"]["network"], "i2p");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_routers_settings_are_kept_and_checked() {
    let s = Server::new().await;
    let mut settings = get(&s, "/settings").await;
    assert_eq!(settings["i2p"]["enabled"], false);
    assert_eq!(get(&s, "/stats").await["i2p"]["alone"]["state"], "off");

    // Nothing listens on port 1.
    settings["i2p"]["enabled"] = true.into();
    settings["i2p"]["port"] = 1.into();
    let r = put(&s, "/settings", &settings).await;
    assert!(r.status.is_success(), "{}", r.status);
    // A program that doesn't know of I2P leaves it out.
    settings.as_object_mut().unwrap().remove("i2p");
    let r = put(&s, "/settings", &settings).await;
    assert!(r.status.is_success(), "{}", r.status);
    let kept = get(&s, "/settings").await;
    assert_eq!(kept["i2p"]["enabled"], true);
    assert_eq!(kept["i2p"]["port"], 1);

    let mut bad = kept.clone();
    bad["i2p"]["tunnelLength"] = 0.into();
    let r = put(&s, "/settings", &bad).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // The router is only asked for an address once a torrent needs one, and then it says why
    // there is none.
    assert_eq!(get(&s, "/stats").await["i2p"]["alone"]["state"], "unused");
    // Some of its trackers are on I2P, and I2P is on: so only there.
    assert_eq!(added(&s, 1, &[THERE, HERE], None).await.1, "i2p");
    let mut last = Value::Null;
    for _ in 0..200 {
        last = get(&s, "/stats").await["i2p"].clone();
        if last["alone"]["state"] == "problem" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(last["alone"]["state"], "problem", "{last}");
    assert!(!last["alone"]["detail"].as_str().unwrap().is_empty());
    assert_eq!(last["mixed"]["state"], "unused");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peers_on_i2p_are_banned_by_name() {
    let s = Server::new().await;
    let name = format!("{}.b32.i2p", "a".repeat(52));
    let r = s.post("/bans", &json!({ "ip": name })).await;
    assert!(r.status.is_success(), "{}", r.status);
    assert_eq!(get(&s, "/bans").await[0]["ip"], name);

    let (id, _) = added(&s, 1, &[THERE], None).await;
    let r = s
        .post(
            &format!("/torrents/{id}/peers"),
            &json!({ "peers": [name, "192.0.2.1:6881"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let peers = r.json()["peers"].clone();
    assert_eq!(peers[0]["outcome"], "banned", "{peers}");
    assert_eq!(peers[1]["outcome"], "otherNetwork", "{peers}");

    let r = Req::new("DELETE", format!("/api/v1/bans/{name}")).bearer(&s.token);
    assert!(send(&s.app, r).await.status.is_success());
    assert_eq!(get(&s, "/bans").await, json!([]));
}
