//! The network interface setting through the API: who may see and change it, that a missing
//! interface stops torrent traffic and not the API, and that nothing unbinds by accident.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_engine::netif;
use apitorrent_server::AuthMode;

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
