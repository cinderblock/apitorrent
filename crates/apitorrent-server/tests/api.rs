//! The API over real HTTP semantics: guards, handlers, error mapping and sync.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use futures_util::StreamExt;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use apitorrent_auth::PasswordMode;
use apitorrent_server::{
    AuthMode, ServeError, Server, ServerConfig, TrustedProxies, WebUi, router,
};
use apitorrent_types::{SyncMessage, TorrentDetail, TorrentSummary};

use common::{AuthFixture, Req, app, core, send, server_config, torrent_json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crud_and_errors() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let resp = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CREATED);
    let id = resp.json()["id"].as_str().unwrap().to_owned();

    let resp = send(
        &app,
        Req::post("/api/v1/torrents")
            .host("localhost")
            .bearer(&token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert_eq!(resp.code(), "duplicate");

    let resp = send(
        &app,
        Req::get("/api/v1/torrents")
            .host("127.0.0.1:8742")
            .bearer(&token),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK);
    let list: Vec<TorrentSummary> = resp.typed();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "hello.txt");

    let resp = send(
        &app,
        Req::get(format!("/api/v1/torrents/{id}")).bearer(&token),
    )
    .await;
    let detail: TorrentDetail = resp.typed();
    assert_eq!(detail.files.len(), 1);

    let resp = send(
        &app,
        Req::new("PUT", format!("/api/v1/torrents/{id}/files/priorities"))
            .bearer(&token)
            .raw_json(r#"{"priorities":[{"index":5,"priority":1}]}"#.into()),
    )
    .await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);

    let resp = send(
        &app,
        Req::post("/api/v1/torrents/nope/pause").bearer(&token),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);

    let resp = send(
        &app,
        Req::new("DELETE", format!("/api/v1/torrents/{id}?deleteFiles=true")).bearer(&token),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guards() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    // DNS rebinding: a foreign Host header is refused, even for reads.
    let resp = send(
        &app,
        Req::get("/api/v1/torrents")
            .host("evil.example.com")
            .bearer(&token),
    )
    .await;
    assert_eq!(resp.status, StatusCode::MISDIRECTED_REQUEST);
    // A configured public host is accepted, and `info` needs no sign-in.
    let resp = send(&app, Req::get("/api/v1/info").host("torrents.example.com")).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(
        resp.json()["capabilities"]
            .as_array()
            .unwrap()
            .contains(&"auth".into())
    );
    // CSRF: a state change from another site's page is refused...
    for origin in ["https://evil.example.com", "http://localhost:5173"] {
        let resp = send(
            &app,
            Req::post("/api/v1/auth/login/passkey/start").header("origin", origin),
        )
        .await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(resp.code(), "cross_origin");
    }
    // ...including from another port on localhost, which browsers call `same-site`.
    let resp = send(
        &app,
        Req::post("/api/v1/auth/login/passkey/start").header("sec-fetch-site", "same-site"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    // A bearer token can't be sent cross-site by a browser, so it skips those checks.
    let resp = send(
        &app,
        Req::post("/api/v1/torrents")
            .header("origin", "https://evil.example.com")
            .header("sec-fetch-site", "cross-site")
            .bearer(&token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CREATED);
    // Without a credential, everything else is a 401, unknown paths included.
    for path in ["/api/v1/torrents", "/api/v1/nope", "/api/v1/sync"] {
        let resp = send(&app, Req::get(path)).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(resp.headers["www-authenticate"], "Bearer");
    }
    // Unknown endpoints get a JSON 404 once signed in.
    let resp = send(&app, Req::get("/api/v1/nope").bearer(&token)).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    // A malformed or unknown bearer token is a 401, never a fall-back to the cookie.
    for auth in ["Basic Zm9vOmJhcg==", "Bearer", "Bearer apt_nope"] {
        let resp = send(
            &app,
            Req::get("/api/v1/torrents").header("authorization", auth),
        )
        .await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{auth}");
        assert_eq!(resp.code(), "invalid_token");
    }
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_auth_mode_is_loopback_only() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let mut cfg = server_config(AuthMode::DisabledOnLoopback);
    cfg.trusted_proxies = TrustedProxies::default();
    let app = router(core.clone(), &cfg);

    let resp = send(&app, Req::get("/api/v1/torrents")).await;
    assert_eq!(resp.status, StatusCode::OK);
    let resp = send(&app, Req::get("/api/v1/auth/status")).await;
    assert_eq!(resp.json()["authDisabled"], true);
    assert_eq!(resp.json()["user"]["name"], "local");
    // Not from this machine.
    let resp = send(&app, Req::get("/api/v1/torrents").peer("192.0.2.4")).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    // Through a local reverse proxy: the peer is loopback, but the client may not be.
    let resp = send(
        &app,
        Req::get("/api/v1/torrents").header("x-forwarded-for", "203.0.113.5"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    // A public host name means a proxy, too.
    let resp = send(
        &app,
        Req::get("/api/v1/torrents").host("torrents.example.com"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listen_rules() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Off, &[]);
    let lan = |auth, proxies: &[&str]| ServerConfig {
        listen: vec!["0.0.0.0:0".parse().unwrap()],
        trusted_proxies: TrustedProxies::parse(
            &proxies.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap(),
        ..server_config(auth)
    };
    // Plain HTTP on the LAN needs a trusted proxy in front, or an explicit opt-in.
    let err = Server::bind(
        core.clone(),
        lan(AuthMode::Enabled(f.auth.clone()), &[]),
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ServeError::InsecureLan(_)), "{err}");
    // Never without authentication.
    let err = Server::bind(core.clone(), lan(AuthMode::DisabledOnLoopback, &[]), None)
        .await
        .unwrap_err();
    assert!(matches!(err, ServeError::NoAuthNotLoopback(_)), "{err}");
    // And no-auth mode refuses proxies even on loopback.
    let cfg = ServerConfig {
        trusted_proxies: TrustedProxies::parse(&["127.0.0.1".into()]).unwrap(),
        ..server_config(AuthMode::DisabledOnLoopback)
    };
    let err = Server::bind(core.clone(), cfg, None).await.unwrap_err();
    assert!(matches!(err, ServeError::NoAuthWithProxies), "{err}");
    core.shutdown().await.unwrap();
}

async fn next_sync<S>(ws: &mut S) -> SyncMessage
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("sync message timed out")
            .unwrap()
            .unwrap();
        if let WsMessage::Text(t) = msg {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_websocket() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = app.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            served.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    // Without a credential the upgrade is refused.
    let err = tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/sync"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "{err}");

    let mut request = format!("ws://{addr}/api/v1/sync")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let SyncMessage::Snapshot {
        revision, torrents, ..
    } = next_sync(&mut ws).await
    else {
        panic!("expected a snapshot first");
    };
    assert_eq!(torrents, [] as [TorrentSummary; 0]);

    // Adding a torrent produces a patch with the next revision.
    let resp = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CREATED);
    let SyncMessage::Patch {
        revision: next,
        upserted,
        ..
    } = next_sync(&mut ws).await
    else {
        panic!("expected a patch");
    };
    assert_eq!(next, revision + 1);
    assert_eq!(upserted[0].name, "hello.txt");
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serves_the_ui_with_security_headers() {
    let root = tempfile::tempdir().unwrap();
    let web = root.path().join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(web.join("index.html"), "<!doctype html><title>ui</title>").unwrap();
    std::fs::write(web.join("assets").join("app.js"), "console.log(1)").unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Off, &[]);
    let cfg = ServerConfig {
        web_ui: WebUi::Dir(web),
        ..server_config(AuthMode::Enabled(f.auth.clone()))
    };
    let app = router(core.clone(), &cfg);

    // The UI itself needs no sign-in: it shows the login page.
    let resp = send(&app, Req::get("/")).await;
    assert_eq!(resp.status, StatusCode::OK);
    let csp = resp.headers["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert_eq!(resp.headers["x-content-type-options"], "nosniff");

    let resp = send(&app, Req::get("/assets/app.js")).await;
    assert_eq!(resp.status, StatusCode::OK);
    // A client-side route falls back to index.html.
    let resp = send(&app, Req::get("/setup")).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&resp.body).contains("<title>ui</title>"));
    // API paths stay JSON.
    let resp = send(&app, Req::get("/api/v1/nope")).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    assert_eq!(resp.code(), "unauthenticated");
    core.shutdown().await.unwrap();
}

static EMBEDDED: &[apitorrent_webui::Asset] = &[
    apitorrent_webui::Asset {
        path: "/assets/app-abc123.js",
        content_type: "text/javascript; charset=utf-8",
        etag: "js1",
        immutable: true,
        raw: b"console.log(1)",
        br: Some(b"BR"),
        gzip: Some(b"GZ"),
    },
    apitorrent_webui::Asset {
        path: "/index.html",
        content_type: "text/html; charset=utf-8",
        etag: "ix1",
        immutable: false,
        raw: b"<!doctype html><title>embedded</title>",
        br: None,
        gzip: None,
    },
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serves_the_embedded_ui() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Off, &[]);
    let bundle: &'static _ = Box::leak(Box::new(apitorrent_webui::Bundle::new(EMBEDDED)));
    let cfg = ServerConfig {
        web_ui: WebUi::Embedded(bundle),
        ..server_config(AuthMode::Enabled(f.auth.clone()))
    };
    let app = router(core.clone(), &cfg);

    let resp = send(&app, Req::get("/")).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&resp.body).contains("<title>embedded</title>"));
    assert_eq!(resp.headers["cache-control"], "no-cache");
    assert_eq!(resp.headers["content-type"], "text/html; charset=utf-8");
    // The security headers apply to the embedded UI too.
    assert!(resp.headers.contains_key("content-security-policy"));
    // Client-side routes get the page.
    let resp = send(&app, Req::get("/settings")).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&resp.body).contains("embedded"));

    // Hashed assets are immutable, and the best accepted encoding wins.
    let js = "/assets/app-abc123.js";
    let resp = send(&app, Req::get(js).header("accept-encoding", "gzip, br")).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(resp.headers["content-encoding"], "br");
    assert_eq!(resp.body, b"BR");
    assert_eq!(resp.headers["vary"], "Accept-Encoding");
    assert!(
        resp.headers["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let br_etag = resp.headers["etag"].to_str().unwrap().to_owned();
    let resp = send(&app, Req::get(js).header("accept-encoding", "gzip")).await;
    assert_eq!(resp.headers["content-encoding"], "gzip");
    assert_eq!(resp.body, b"GZ");
    let resp = send(&app, Req::get(js)).await;
    assert!(!resp.headers.contains_key("content-encoding"));
    assert_eq!(resp.body, b"console.log(1)");
    // Revalidation: the same encoding's ETag gives 304, another encoding's doesn't.
    let resp = send(
        &app,
        Req::get(js)
            .header("accept-encoding", "br")
            .header("if-none-match", &br_etag),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_MODIFIED);
    assert!(resp.body.is_empty());
    let resp = send(&app, Req::get(js).header("if-none-match", &br_etag)).await;
    assert_eq!(resp.status, StatusCode::OK);

    // A missing asset is a 404, not the page.
    let resp = send(&app, Req::get("/assets/gone-123.js")).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    // API paths stay JSON.
    let resp = send(&app, Req::get("/api/v1/nope")).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_needs_no_sign_in() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Off, &[]);
    let bundle: &'static _ = Box::leak(Box::new(apitorrent_webui::Bundle::new(EMBEDDED)));
    let cfg = ServerConfig {
        web_ui: WebUi::Embedded(bundle),
        ..server_config(AuthMode::Enabled(f.auth.clone()))
    };
    let app = router(core.clone(), &cfg);

    // No credential, from this machine or another, and the UI's fallback doesn't take it.
    for req in [
        Req::get("/health"),
        Req::get("/health").host("127.0.0.1:8742"),
        Req::get("/health")
            .host("torrents.example.com")
            .peer("10.1.2.3"),
    ] {
        let resp = send(&app, req).await;
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(resp.body, b"ok\n");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert_eq!(resp.headers["content-type"], "text/plain; charset=utf-8");
    }
    // The Host check still applies.
    let resp = send(&app, Req::get("/health").host("evil.example.com")).await;
    assert_eq!(resp.status, StatusCode::MISDIRECTED_REQUEST);
    // Nothing else opens up beside it.
    let resp = send(&app, Req::get("/api/v1/torrents")).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bans() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let resp = send(&app, Req::get("/api/v1/bans").bearer(&token)).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(resp.typed::<Vec<apitorrent_types::Ban>>().is_empty());

    let ban = serde_json::json!({ "ip": "203.0.113.9" });
    let resp = send(&app, Req::post("/api/v1/bans").bearer(&token).json(&ban)).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let bans: Vec<apitorrent_types::Ban> = send(&app, Req::get("/api/v1/bans").bearer(&token))
        .await
        .typed();
    assert_eq!(bans.len(), 1);
    assert_eq!(bans[0].ip, "203.0.113.9");
    assert_eq!(bans[0].reason, apitorrent_types::BanReason::Manual);

    let bad = serde_json::json!({ "ip": "not-an-ip" });
    let resp = send(&app, Req::post("/api/v1/bans").bearer(&token).json(&bad)).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);

    // Without credentials, nothing.
    let resp = send(&app, Req::get("/api/v1/bans")).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);

    let unban = Req::new("DELETE", "/api/v1/bans/203.0.113.9").bearer(&token);
    assert_eq!(send(&app, unban).await.status, StatusCode::NO_CONTENT);
    let unban = Req::new("DELETE", "/api/v1/bans/203.0.113.9").bearer(&token);
    assert_eq!(send(&app, unban).await.status, StatusCode::NOT_FOUND);
    core.shutdown().await.unwrap();
}

/// The proxy password is write-only: never sent back, kept when an update leaves it out,
/// removed by an empty string.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_password_is_write_only() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let get = || async {
        let resp = send(&app, Req::get("/api/v1/settings").bearer(&token)).await;
        assert_eq!(resp.status, StatusCode::OK);
        resp.json()
    };
    let put = |settings: serde_json::Value| {
        let app = &app;
        let token = &token;
        async move {
            send(
                app,
                Req::new("PUT", "/api/v1/settings")
                    .bearer(token)
                    .raw_json(settings.to_string()),
            )
            .await
            .status
        }
    };

    let mut s = get().await;
    assert_eq!(s["proxy"]["type"], "none");
    assert_eq!(s["proxy"]["passwordSet"], false);
    s["proxy"]["type"] = "socks5".into();
    s["proxy"]["host"] = "127.0.0.1".into();
    s["proxy"]["port"] = 1080.into();
    s["proxy"]["username"] = "me".into();
    s["proxy"]["password"] = "hunter2".into();
    assert_eq!(put(s).await, StatusCode::NO_CONTENT);

    let s = get().await;
    assert!(!s.to_string().contains("hunter2"), "{s}");
    assert!(s["proxy"].get("password").is_none());
    assert_eq!(s["proxy"]["passwordSet"], true);
    assert_eq!(
        core.settings().proxy.password.as_deref(),
        Some("hunter2"),
        "an update without it kept it"
    );

    // Unchanged when left out, even with other changes.
    let mut s2 = s.clone();
    s2["proxy"]["port"] = 1081.into();
    assert_eq!(put(s2).await, StatusCode::NO_CONTENT);
    assert_eq!(core.settings().proxy.password.as_deref(), Some("hunter2"));
    assert_eq!(core.settings().proxy.port, 1081);

    // Removed by an empty string.
    let mut s3 = get().await;
    s3["proxy"]["password"] = "".into();
    assert_eq!(put(s3).await, StatusCode::NO_CONTENT);
    assert_eq!(core.settings().proxy.password, None);
    assert_eq!(get().await["proxy"]["passwordSet"], false);

    // A proxy without a host is refused.
    let mut bad = get().await;
    bad["proxy"]["host"] = "".into();
    assert_eq!(put(bad).await, StatusCode::BAD_REQUEST);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stats_includes_connection_and_dht_details() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let app = app(&core, AuthMode::DisabledOnLoopback);

    // Create a second space with its own connection cap to verify per-space stats.
    let space_resp = send(
        &app,
        Req::post("/api/v1/spaces").raw_json(
            r#"{"slug":"media","name":"Media","settings":{"maxConnections":42}}"#.to_owned(),
        ),
    )
    .await;
    assert_eq!(space_resp.status, StatusCode::CREATED);

    let default_resp = send(&app, Req::get("/api/v1/stats")).await;
    assert_eq!(default_resp.status, StatusCode::OK);
    let default_stats: apitorrent_types::SessionStats =
        serde_json::from_value(default_resp.json()).unwrap();
    let conn = default_stats.connection_stats.expect("connectionStats");
    assert_eq!(conn.space, Some(0));
    assert_eq!(conn.space_max, 0);
    assert!(conn.max > 0);
    assert!(default_stats.dht.is_none());
    assert_eq!(
        default_stats.dht_off_reason,
        Some(apitorrent_types::DhtOffReason::Disabled)
    );

    let media_resp = send(&app, Req::get("/s/media/api/v1/stats")).await;
    assert_eq!(media_resp.status, StatusCode::OK);
    let media_stats: apitorrent_types::SessionStats =
        serde_json::from_value(media_resp.json()).unwrap();
    let media_conn = media_stats.connection_stats.expect("media connectionStats");
    assert_eq!(media_conn.space, Some(0));
    assert_eq!(media_conn.space_max, 42);

    core.shutdown().await.unwrap();
}

/// Passwords for archives go in and never come back, and a torrent has its own setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpacking_archives() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let app = app(&core, AuthMode::DisabledOnLoopback);
    let get = async |path: &str| send(&app, Req::get(format!("/api/v1{path}"))).await.json();
    let put = async |path: &str, body: serde_json::Value| {
        let r = Req::new("PUT", format!("/api/v1{path}")).raw_json(body.to_string());
        send(&app, r).await.status
    };

    let mut s = get("/settings").await;
    assert_eq!(s["unpackPasswordCount"], 0);
    s["unpackPasswords"] = serde_json::json!(["hunter2", "hunter3"]);
    assert_eq!(put("/settings", s).await, StatusCode::NO_CONTENT);
    let mut s = get("/settings").await;
    assert!(!s.to_string().contains("hunter"), "{s}");
    assert_eq!(s["unpackPasswordCount"], 2);
    // Left out, they stay; an empty list removes them.
    s["unpack"] = serde_json::json!({ "enabled": true, "to": "" });
    assert_eq!(put("/settings", s.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(core.settings().unpack_passwords.unwrap().len(), 2);
    s["unpackPasswords"] = serde_json::json!([]);
    assert_eq!(put("/settings", s.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(get("/settings").await["unpackPasswordCount"], 0);
    s["unpack"]["to"] = "not/a/full/path".into();
    assert_eq!(put("/settings", s).await, StatusCode::BAD_REQUEST);

    let r = send(&app, Req::post("/api/v1/torrents").raw_json(torrent_json())).await;
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let one = format!("/torrents/{id}");
    let detail = get(&one).await;
    assert_eq!(detail["unpack"], serde_json::Value::Null);
    assert_eq!(detail["effectiveUnpack"]["enabled"], true);
    let own =
        |to: &std::path::Path| serde_json::json!({ "settings": { "enabled": false, "to": to } });
    let path = format!("{one}/unpack");
    let refused = put(&path, own(std::path::Path::new("not/a/full/path"))).await;
    assert_eq!(refused, StatusCode::BAD_REQUEST);
    let set = put(&path, own(std::path::Path::new(""))).await;
    assert_eq!(set, StatusCode::NO_CONTENT);
    assert_eq!(get(&one).await["effectiveUnpack"]["enabled"], false);
    // It has no archives.
    let now = Req::post(format!("/api/v1{path}")).raw_json("{}".into());
    assert_eq!(send(&app, now).await.status, StatusCode::BAD_REQUEST);
    core.shutdown().await.unwrap();
}
