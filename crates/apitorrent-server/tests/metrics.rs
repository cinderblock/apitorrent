//! `GET /metrics`: who may read it, what a space's token sees, and what never shows.

mod common;

use std::collections::BTreeSet;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, TokenScope};
use apitorrent_server::AuthMode;
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::{AuthFixture, PASSWORD, Req, app, core, send};

/// The names in the text, having checked that it is well formed: a description and a type
/// before a name's samples, which are together.
fn names(text: &str) -> BTreeSet<&str> {
    let mut seen = BTreeSet::new();
    let mut now = "";
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# HELP ") {
            now = rest.split(' ').next().unwrap();
            assert!(seen.insert(now), "{now} is there twice");
        } else if let Some(rest) = line.strip_prefix("# TYPE ") {
            let (name, kind) = rest.split_once(' ').unwrap();
            assert_eq!(name, now);
            assert_eq!(kind == "counter", name.ends_with("_total"), "{line}");
        } else {
            let (name, value) = line.rsplit_once(' ').unwrap();
            assert_eq!(name.split('{').next().unwrap(), now, "{line}");
            assert!(value.parse::<f64>().is_ok(), "{line}");
        }
    }
    assert!(text.ends_with('\n'));
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spaces_figures_stay_there() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let meta = ClientMeta::default();
    let session = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let cookie = format!("apitorrent-session={}", session.secret);
    let admin = f.auth.authenticate_session(&session.secret).unwrap();
    let admin = admin.unwrap();
    let token_in = |space| {
        let req = CreateTokenRequest {
            name: format!("space {space}"),
            scope: TokenScope::Read,
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        let made = f.auth.create_token_in(&admin, space, &req, &meta);
        made.unwrap().token
    };
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let tv = json!({ "slug": "tv", "name": "TV" });
    let r = Req::post("/api/v1/spaces").cookie(&cookie).browser();
    let r = send(&app, r.json(&tv)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let default = token_in(DEFAULT_SPACE);
    let tv = token_in(r.json()["id"].as_i64().unwrap());
    // A link with a passkey in its tracker's address, and a name that looks like a sample.
    let magnet = format!(
        "magnet:?xt=urn:btih:{}&dn=A%22%7D%201%0Afake%201\
         &tr=https%3A%2F%2Ft.example%2FPASSKEY%2Fannounce",
        "ab".repeat(20)
    );
    let link = json!({ "source": { "kind": "magnet", "uri": magnet }, "paused": true });
    let r = Req::post("/s/tv/api/v1/torrents").cookie(&cookie).browser();
    let r = send(&app, r.json(&link)).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let text = async |r: Req| {
        let r = send(&app, r).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(
            r.headers["content-type"],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let text = String::from_utf8(r.body).unwrap();
        names(&text);
        text
    };

    // A token's own space, and nothing of the other.
    let mine = text(Req::get("/metrics").bearer(&tv)).await;
    let paused = r#"apitorrent_space_torrents{space="tv",state="paused"}"#;
    assert!(mine.contains(&format!("{paused} 1\n")), "{mine}");
    assert!(!mine.contains("default"), "{mine}");
    let theirs = text(Req::get("/metrics?torrents=true").bearer(&default)).await;
    assert!(!theirs.contains("\"tv\"") && !theirs.contains("abab"));
    let r = send(&app, Req::get("/s/default/metrics").bearer(&tv)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Signed in as a person: every space they may use.
    let all = text(Req::get("/metrics").cookie(&cookie)).await;
    assert!(all.contains(r#"space="tv""#) && all.contains(r#"space="default""#));

    // Each torrent only when asked for, and never the passkey.
    assert!(!mine.contains("apitorrent_torrent_"));
    let each = text(Req::get("/metrics?torrents=true").bearer(&tv)).await;
    assert!(names(&each).contains("apitorrent_torrent_info"));
    assert!(each.contains(&"ab".repeat(20)));
    assert!(!each.contains("PASSKEY") && !each.contains("t.example"));
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_needs_a_token_and_an_admins_for_the_server() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    // From this very computer too.
    for r in [
        Req::get("/metrics"),
        Req::get("/s/default/metrics"),
        Req::get("/metrics").bearer("apt_wrong"),
    ] {
        assert_eq!(send(&app, r).await.status, StatusCode::UNAUTHORIZED);
    }
    // Under another host name it isn't this server.
    let r = Req::get("/metrics").bearer(&admin).host("evil.example.com");
    let r = send(&app, r).await;
    assert_eq!(r.status, StatusCode::MISDIRECTED_REQUEST);

    let r = send(&app, Req::get("/metrics").bearer(&admin)).await;
    let server = String::from_utf8(r.body).unwrap();
    let r = send(&app, Req::get("/metrics").bearer(&user)).await;
    let space = String::from_utf8(r.body).unwrap();
    let (server, space) = (names(&server), names(&space));
    assert!(space.is_subset(&server));
    for name in [
        "apitorrent_start_time_seconds",
        "apitorrent_connections",
        "apitorrent_downloaded_bytes_total",
    ] {
        assert!(server.contains(name), "{name}");
    }
    for name in space {
        assert!(name == "apitorrent_build_info" || name.starts_with("apitorrent_space_"));
    }
    core.shutdown().await.unwrap();
}
