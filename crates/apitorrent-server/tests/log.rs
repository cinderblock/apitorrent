//! `/api/v1/log`: who may read the server's log, and that no secret is ever in it.
//!
//! The log is the whole program's, so this is the only test in the file.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::log::ServerLogPage;

use common::{AuthFixture, PASSWORD, Req, app, core, send};

const PASSKEY: &str = "0123456789abcdef0123456789abcdef";
const SECOND_KEY: &str = "fedcba9876543210fedcba98";
const PROXY_PASSWORD: &str = "a-proxy-password";
const WRONG_PASSWORD: &str = "not my password";
const WRONG_TOKEN: &str = "apt_wrongwrongwrong123456";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admins_read_a_log_without_secrets() {
    // Everything, down to the last detail: more than any server logs unless told to.
    tracing_subscriber::registry()
        .with(apitorrent_log::Record(apitorrent_log::server_log()))
        .init();
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let setup = f.setup_token();
    let (admin, una) = f.admin_and_user();

    // Signing in, well and badly.
    let login = |password: &str| {
        let body = json!({ "username": "admin", "password": password });
        send(
            &app,
            Req::post("/api/v1/auth/login/password")
                .browser()
                .json(&body),
        )
    };
    let session = login(PASSWORD).await.cookie();
    assert_ne!(login(WRONG_PASSWORD).await.status, StatusCode::OK);
    let r = send(&app, Req::get("/api/v1/log").bearer(WRONG_TOKEN)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let invite = send(
        &app,
        Req::post("/api/v1/invitations")
            .browser()
            .cookie(&session)
            .json(&json!({ "spaces": [{ "slug": "default", "role": "user" }] })),
    )
    .await;
    assert_eq!(invite.status, StatusCode::CREATED, "{}", invite.json());

    // A proxy and a tracker that nobody answers at, both with secrets in their errors.
    let mut settings = send(&app, Req::get("/api/v1/settings").bearer(&admin))
        .await
        .json();
    settings["proxy"] = json!({
        "type": "http", "host": "127.0.0.1", "port": 9, "username": "me",
        "password": PROXY_PASSWORD, "passwordSet": false, "proxyHostnames": true,
        "proxyPeers": true, "proxyTrackers": true, "force": false,
    });
    let r = send(
        &app,
        Req::new("PUT", "/api/v1/settings")
            .bearer(&admin)
            .raw_json(settings.to_string()),
    )
    .await;
    assert!(r.status.is_success(), "{}", r.json());
    let announce = format!(
        "http%3A%2F%2F127.0.0.1%3A9%2F{PASSKEY}%2F{SECOND_KEY}%2Fannounce%3Fpasskey%3D{PASSKEY}"
    );
    for source in [
        json!({ "kind": "magnet", "uri": format!(
            "magnet:?xt=urn:btih:00112233445566778899aabbccddeeff00112233&dn=x&tr={announce}"
        ) }),
        json!({ "kind": "url", "url": format!("http://t.example.org/get?torrent_pass={PASSKEY}") }),
        json!({ "kind": "url", "url": format!("http://me:{PROXY_PASSWORD}@t.example.org/a") }),
    ] {
        let body = json!({ "source": source, "paused": false });
        send(
            &app,
            Req::post("/api/v1/torrents").bearer(&admin).json(&body),
        )
        .await;
    }

    // The announce has failed once the log names it.
    let read = |after: Option<u64>| {
        let uri = after.map_or("/api/v1/log".to_owned(), |n| {
            format!("/api/v1/log?after={n}")
        });
        send(&app, Req::get(uri).bearer(&admin))
    };
    let mut page: ServerLogPage = read(None).await.typed();
    for _ in 0..500 {
        if page.entries.iter().any(|l| l.message.contains("announce")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        page = read(None).await.typed();
    }
    assert!(page.entries.iter().any(|l| l.message.contains("announce")));
    core.shutdown().await.unwrap();

    let all = read(None).await;
    let page: ServerLogPage = all.typed();
    let file = send(&app, Req::get("/api/v1/log/file").bearer(&admin)).await;
    let saved = file.headers["content-disposition"].to_str().unwrap();
    assert!(saved.contains("apitorrent-log.txt"), "{saved}");
    let invited = invite.json().to_string();
    let link = invited
        .split(['"', '/', '#', '=', '?', '&'])
        .max_by_key(|s| if s.contains([' ', ':']) { 0 } else { s.len() })
        .unwrap();
    assert!(link.len() > 16, "{invited}");
    let cookie = session.split_once('=').unwrap().1;
    for said in [&all.body, &file.body] {
        let said = String::from_utf8_lossy(said);
        assert!(said.contains("announce"));
        for secret in [
            PASSKEY,
            SECOND_KEY,
            PROXY_PASSWORD,
            WRONG_PASSWORD,
            WRONG_TOKEN,
            PASSWORD,
            &setup,
            &admin,
            &una,
            cookie,
            link,
        ] {
            let line = said.split('\n').find(|l| l.contains(secret));
            assert!(line.is_none(), "{secret} is in the log: {line:?}");
        }
    }

    // Only what is new after a line, and only for server admins.
    let last = page.entries.last().unwrap().seq;
    let more: ServerLogPage = read(Some(last)).await.typed();
    assert!(more.entries.iter().all(|l| l.seq > last));
    assert_eq!(more.started, page.started);
    for uri in ["/api/v1/log", "/api/v1/log/file"] {
        let r = send(&app, Req::get(uri).bearer(&una)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        let r = send(&app, Req::get(uri)).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
}
