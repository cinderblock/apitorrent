//! The server under a path of a host it shares (`--public-url https://example.com/torrents/`):
//! what a browser is given there, and that nothing changes at its other addresses.

mod common;

use axum::Router;
use axum::http::StatusCode;
use futures_util::StreamExt as _;
use serde_json::json;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _};

use apitorrent_auth::PasswordMode;
use apitorrent_core::Core;
use apitorrent_server::{AuthMode, BasePaths, ServerConfig, WebUi, router};

use common::authenticator::SoftAuthenticator;
use common::{AuthFixture, PASSWORD, Req, Resp, core, send, server_config};

const URL: &str = "https://example.com/torrents/";
const ORIGIN: &str = "https://example.com";

struct Fixture {
    core: Core,
    f: AuthFixture,
    app: Router,
    _root: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let web = root.path().join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    let page = r#"<!doctype html><html><head><script src="/assets/a.js"></script></head></html>"#;
    std::fs::write(web.join("index.html"), page).unwrap();
    std::fs::write(web.join("assets").join("a.js"), "console.log(1)").unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[URL]);
    let config = ServerConfig {
        public_hosts: vec!["example.com".into()],
        base_paths: BasePaths::new(&[URL.parse().unwrap()]).unwrap(),
        web_ui: WebUi::Dir(web),
        ..server_config(AuthMode::Enabled(f.auth.clone()))
    };
    let app = router(core.clone(), &config);
    Fixture {
        core,
        f,
        app,
        _root: root,
    }
}

/// A request from the page at the public URL, by way of the proxy.
fn proxied(r: Req) -> Req {
    r.host("example.com")
        .peer("10.0.0.2")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-for", "203.0.113.7")
        .browser()
}

fn text(r: &Resp) -> String {
    String::from_utf8(r.body.clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_and_its_files() {
    let x = fixture().await;
    // With the path still on, and with it taken off by the proxy.
    for path in [
        "/torrents",
        "/torrents/",
        "/torrents/s/tv/rules",
        "/",
        "/rules",
    ] {
        let r = Req::get(path)
            .header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")
            .header("accept-encoding", "gzip, br");
        let r = send(&x.app, proxied(r)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert!(!r.headers.contains_key("last-modified"));
        assert_eq!(r.headers["cache-control"], "no-cache");
        assert!(r.headers.contains_key("content-security-policy"));
        let page = text(&r);
        assert!(page.contains(r#"src="/torrents/assets/a.js""#), "{page}");
        assert!(page.contains(r#"<meta name="apitorrent-base" content="/torrents" />"#));
    }
    for path in ["/torrents/assets/a.js", "/assets/a.js"] {
        let r = send(&x.app, proxied(Req::get(path))).await;
        assert_eq!(text(&r), "console.log(1)", "{path}");
    }
    // At its own address the page is as it was built.
    for path in ["/", "/torrents/"] {
        let r = send(&x.app, Req::get(path)).await;
        let page = text(&r);
        assert!(page.contains(r#"src="/assets/a.js""#), "{page}");
        assert!(!page.contains("apitorrent-base"));
        assert!(r.headers.contains_key("last-modified"));
    }
    x.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signing_in_and_links() {
    let x = fixture().await;
    let post = async |path: &str, body: serde_json::Value, cookie: &str| {
        let r = Req::post(format!("/torrents/api/v1{path}")).cookie(cookie);
        send(&x.app, proxied(r.json(&body))).await
    };
    // A passkey belongs to the host, whatever the path.
    let mut soft = SoftAuthenticator::default();
    let account = json!({ "token": x.f.setup_token(), "username": "admin" });
    let start = post("/auth/setup/start", account, "").await.json();
    assert_eq!(start["options"]["rp"]["id"], "example.com");
    let made = soft.register(&start["options"], ORIGIN).unwrap();
    let finish = json!({ "ceremonyId": start["ceremonyId"], "credential": made });
    let done = post("/auth/setup/finish", finish, "").await;
    assert_eq!(done.status, StatusCode::OK, "{}", text(&done));
    let set = done.set_cookie().unwrap();
    // The cookie goes to this server only, not to the other things on the host.
    assert!(
        set.starts_with("__Secure-apitorrent-session=") && set.contains("; Path=/torrents;"),
        "{set}"
    );
    for part in ["HttpOnly", "SameSite=Strict", "Secure"] {
        assert!(set.split("; ").any(|p| p == part), "{set}");
    }
    let cookie = done.cookie();
    let start = post("/auth/login/passkey/start", json!({}), "").await;
    let start = start.json();
    let signed = soft.authenticate(&start["options"], ORIGIN).unwrap();
    let finish = json!({ "ceremonyId": start["ceremonyId"], "credential": signed });
    let done = post("/auth/login/passkey/finish", finish, "").await;
    assert_eq!(done.status, StatusCode::OK, "{}", text(&done));

    // An invitation opens at the public URL, wherever it was made.
    let invite = json!({ "spaces": [{ "slug": "default", "role": "user" }] });
    let r = post("/invitations", invite, &cookie).await;
    let link = r.json()["link"].as_str().unwrap().to_owned();
    assert!(
        link.starts_with("https://example.com/torrents/enroll#token="),
        "{link}"
    );
    let get = async |path: &str| send(&x.app, proxied(Req::get(path).cookie(&cookie))).await;
    let doc = get("/torrents/api/v1/openapi.json").await.json();
    assert_eq!(doc["servers"][0]["url"], "/torrents/api/v1");
    for path in ["/torrents/s/default/api/v1/torrents", "/torrents/metrics"] {
        assert_eq!(get(path).await.status, StatusCode::OK, "{path}");
    }

    let r = post("/auth/logout", json!({}), &cookie).await;
    let set = r.set_cookie().unwrap();
    assert!(
        set.starts_with("__Secure-apitorrent-session=;") && set.contains("; Path=/torrents;"),
        "{set}"
    );
    x.core.shutdown().await.unwrap();
}

/// The checks that keep strangers out hold below the path as they do at the root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_open_because_of_the_path() {
    let x = fixture().await;
    let token = x.f.admin_token();
    for path in [
        "/torrents/api/v1/torrents",
        "/torrents/metrics",
        "/torrents/torrents/api/v1/torrents",
    ] {
        let r = send(&x.app, proxied(Req::get(path))).await;
        let page = text(&r).contains("<html>");
        assert!(r.status == StatusCode::UNAUTHORIZED || page, "{path}");
    }
    // Another host isn't answered, with the path or without it.
    for host in ["evil.example", "example.com.evil.example"] {
        let r = Req::get("/torrents/api/v1/torrents").bearer(&token);
        let r = send(&x.app, r.host(host)).await;
        assert_eq!(r.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
    }
    // Another site's page isn't either.
    let login = json!({ "username": "admin", "password": PASSWORD });
    let r = Req::post("/torrents/api/v1/auth/login/password").json(&login);
    let r = proxied(r).header("origin", "https://evil.example");
    let r = r.header("sec-fetch-site", "cross-site");
    assert_eq!(send(&x.app, r).await.status, StatusCode::FORBIDDEN);

    // At its own address, the cookie is as it was, and there is no path.
    let r = Req::post("/api/v1/auth/login/password").json(&login);
    let r = send(&x.app, r.browser()).await;
    let set = r.set_cookie().unwrap();
    assert!(
        set.starts_with("apitorrent-session=") && set.contains("; Path=/;"),
        "{set}"
    );
    let r = Req::get("/api/v1/openapi.json").bearer(&token);
    let doc = send(&x.app, r).await.json();
    assert_eq!(doc["servers"][0]["url"], "/api/v1");
    x.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_connection() {
    let x = fixture().await;
    x.f.admin_token();
    let login = json!({ "username": "admin", "password": PASSWORD });
    let r = Req::post("/torrents/api/v1/auth/login/password").json(&login);
    let cookie = send(&x.app, r.host("example.com")).await.cookie();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = x.app.clone();
    tokio::spawn(async move {
        let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
        axum::serve(listener, app).await.unwrap();
    });
    let connect = async |origin: &str| {
        let mut r = format!("ws://{addr}/torrents/api/v1/sync")
            .into_client_request()
            .unwrap();
        for (k, v) in [
            ("host", "example.com"),
            ("origin", origin),
            ("cookie", &cookie),
        ] {
            r.headers_mut().insert(
                axum::http::HeaderName::try_from(k).unwrap(),
                v.parse().unwrap(),
            );
        }
        tokio_tungstenite::connect_async(r).await
    };
    let (mut ws, _) = connect("http://example.com").await.unwrap();
    let first = ws.next().await.unwrap().unwrap();
    assert!(matches!(first, Message::Text(t) if t.contains("snapshot")));
    assert!(connect("https://evil.example").await.is_err());
    x.core.shutdown().await.unwrap();
}
