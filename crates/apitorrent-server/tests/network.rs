//! The network interface setting through the API: who may see and change it, that a missing
//! interface stops torrent traffic and not the API, and that nothing unbinds by accident.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_engine::netif;
use apitorrent_server::AuthMode;

use common::files::Server;
use common::{AuthFixture, Req, app, core, send};

const MISSING: &str = "apitorrent-no-such-interface";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_interface_stops_torrents_and_not_the_api() {
    let root = tempfile::tempdir().unwrap();
    let running = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let api = app(&running, AuthMode::Enabled(f.auth.clone()));
    let get = async |token: &str, path: &str| -> Value {
        let resp = send(&api, Req::get(path).bearer(token)).await;
        assert_eq!(resp.status, StatusCode::OK, "{path}");
        resp.json()
    };
    let put = async |token: &str, settings: &Value| {
        let req = Req::new("PUT", "/api/v1/settings").bearer(token);
        send(&api, req.json(settings)).await.status
    };

    // Any interface, until one is set.
    let mut settings = get(&admin, "/api/v1/settings").await;
    assert_eq!(
        settings["networks"],
        json!({ "interfaces": [], "privateOnAll": false })
    );
    assert_eq!(get(&admin, "/api/v1/stats").await["networks"], json!([]));
    let port = get(&admin, "/api/v1/stats").await["peerPort"].clone();

    let only = |dns: &str| json!({ "interfaces": [{ "interface": MISSING, "dns": [dns] }] });
    settings["networks"] = only("not an address");
    assert_eq!(put(&admin, &settings).await, StatusCode::BAD_REQUEST);
    settings["networks"] = only("192.0.2.53");
    assert_eq!(put(&user, &settings).await, StatusCode::FORBIDDEN);
    assert_eq!(put(&admin, &settings).await, StatusCode::NO_CONTENT);

    // In force by the time it answers, and the UI learns why nothing moves.
    let stats = get(&user, "/api/v1/stats").await;
    assert_eq!(stats["networks"][0]["interface"], MISSING);
    assert_eq!(stats["networks"][0]["state"], "missing");
    assert_eq!(stats["peerPort"], port, "the port is kept");
    assert!(!running.net().is_up());

    // A client that doesn't know the setting leaves it alone.
    let mut old = settings.clone();
    old.as_object_mut().unwrap().remove("networks");
    assert_eq!(put(&admin, &old).await, StatusCode::NO_CONTENT);
    let kept = get(&admin, "/api/v1/settings").await;
    assert_eq!(
        kept["networks"]["interfaces"][0],
        json!({ "interface": MISSING, "backup": false, "dns": ["192.0.2.53"], "peerPort": 0 })
    );

    // A backup is used while the main one is missing, and says so.
    let loopback = netif::interfaces()
        .into_iter()
        .find(|i| i.loopback && i.up)
        .expect("a loopback interface")
        .name;
    let mut both = settings.clone();
    both["networks"]["interfaces"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "interface": loopback, "backup": true }));
    assert_eq!(put(&admin, &both).await, StatusCode::NO_CONTENT);
    let stats = get(&user, "/api/v1/stats").await;
    let backup = &stats["networks"][1];
    assert_eq!(backup["interface"], json!(loopback));
    assert_eq!(
        (&backup["backup"], &backup["inUse"], &backup["state"]),
        (&json!(true), &json!(true), &json!("up"))
    );
    assert!(running.net().is_up());
    assert_eq!(put(&admin, &settings).await, StatusCode::NO_CONTENT);
    assert!(!running.net().is_up());

    // It holds from the first moment of the next start.
    running.shutdown().await.unwrap();
    drop(running);
    let again = core(root.path()).await;
    assert_eq!(
        again.net().path(),
        netif::Path::Down {
            interface: MISSING.into(),
            why: netif::Why::Missing,
        }
    );
    let mut s = again.settings();
    s.networks = Some(apitorrent_types::network::NetworkSettings::default());
    again.set_settings(s).await.unwrap();
    assert_eq!(again.net().path(), netif::Path::Any);
    again.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_admins_see_the_servers_interfaces() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let api = app(&core, AuthMode::Enabled(f.auth.clone()));
    let list = || Req::get("/api/v1/network");
    let refused = send(&api, list().bearer(&user)).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let resp = send(&api, list().bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::OK);
    let overview = resp.json();
    assert_eq!(
        (&overview["server"], &overview["spaces"]),
        (&json!([]), &json!([]))
    );
    let found = &overview["interfaces"];
    for i in found.as_array().unwrap() {
        assert!(!i["name"].as_str().unwrap().is_empty());
        let local = |a: &Value| a.as_str().unwrap().starts_with("127.");
        assert!(
            !i["addresses"].as_array().unwrap().iter().any(local),
            "loopback is no use for torrents: {i}"
        );
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ways_to_the_proxy_and_the_router_are_set_shown_and_kept() {
    let s = Server::new().await;
    let get = async |path: &str| -> Value {
        let r = send(&s.app, Req::get(format!("/api/v1{path}")).bearer(&s.token)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json());
        r.json()
    };
    let put = async |settings: &Value| {
        let r = Req::new("PUT", "/api/v1/settings").bearer(&s.token);
        send(&s.app, r.json(settings)).await.status
    };
    // What each path of this kind of traffic passes, and what is wrong with it.
    let ways = async |traffic: &str| -> Vec<(String, Value)> {
        let routes = get("/network").await["routes"].clone();
        let paths = routes["paths"].as_array().unwrap().iter();
        paths
            .filter(|p| p["traffic"] == traffic)
            .map(|p| {
                let stops = p["stops"].as_array().unwrap().iter();
                let stops = stops.map(|n| {
                    let stop = &routes["stops"][usize::try_from(n.as_u64().unwrap()).unwrap()];
                    let what = [&stop["host"], &stop["name"], &stop["kind"]];
                    what.iter().find_map(|w| w.as_str()).unwrap().to_owned()
                });
                let stops: Vec<String> = stops.collect();
                (stops.join(" "), p["problem"]["why"].clone())
            })
            .collect()
    };

    let mut settings = get("/settings").await;
    let as_torrents = json!({ "via": "asTorrents" });
    assert_eq!(settings["proxy"]["way"], as_torrents);
    assert_eq!(settings["i2p"]["way"], as_torrents);
    assert_eq!(
        ways("peers").await,
        [("interface internet".into(), Value::Null)]
    );
    assert_eq!(ways("links").await, ways("peers").await);
    assert!(ways("i2p").await.is_empty());

    // Nothing of this exists, so nothing is reached.
    settings["networks"] = json!({ "interfaces": [{ "interface": MISSING }] });
    settings["proxy"]["type"] = "socks5".into();
    settings["proxy"]["host"] = "proxy.invalid".into();
    settings["i2p"]["enabled"] = true.into();
    settings["i2p"]["host"] = "router.invalid".into();
    assert_eq!(put(&settings).await, StatusCode::NO_CONTENT);
    let down = json!("interfaceDown");
    let through = format!("proxy.invalid {MISSING}");
    assert_eq!(
        ways("peers").await,
        [(format!("{through} internet"), down.clone())]
    );
    assert_eq!(
        ways("i2p").await,
        [(format!("{through} router.invalid"), down.clone())]
    );

    // Each its own.
    let other = "apitorrent-another-interface";
    settings["proxy"]["way"] = json!({ "via": "direct" });
    settings["i2p"]["way"] = json!({
        "via": "own",
        "interface": other,
        "proxy": {
            "type": "http",
            "host": "tunnel.invalid",
            "port": 3128,
            "username": "me",
            "password": "hush",
        },
    });
    assert_eq!(put(&settings).await, StatusCode::NO_CONTENT);
    assert_eq!(
        ways("trackers").await,
        [(
            "proxy.invalid interface internet".into(),
            json!("torrentsWait")
        )]
    );
    assert_eq!(
        ways("i2p").await,
        [(format!("tunnel.invalid {other} router.invalid"), down)]
    );
    let kept = get("/settings").await;
    let own = &kept["i2p"]["way"]["proxy"];
    assert_eq!(
        (&own["passwordSet"], own.get("password")),
        (&json!(true), None)
    );

    // A client that doesn't know the ways leaves them alone.
    let mut old = kept.clone();
    for of in ["proxy", "i2p"] {
        old[of].as_object_mut().unwrap().remove("way");
    }
    assert_eq!(put(&old).await, StatusCode::NO_CONTENT);
    assert_eq!(get("/settings").await, kept);

    // What can't be used is refused.
    for way in [
        json!({ "via": "own" }),
        json!({ "via": "own", "interface": " " }),
        json!({ "via": "own", "proxy": { "type": "none", "host": "a", "port": 1 } }),
    ] {
        let mut bad = kept.clone();
        bad["i2p"]["way"] = way;
        assert_eq!(put(&bad).await, StatusCode::BAD_REQUEST, "{}", bad["i2p"]);
    }
    let mut bad = kept.clone();
    bad["proxy"]["way"] = json!({ "via": "own", "interface": "" });
    assert_eq!(put(&bad).await, StatusCode::BAD_REQUEST);
    s.core.shutdown().await.unwrap();
}
