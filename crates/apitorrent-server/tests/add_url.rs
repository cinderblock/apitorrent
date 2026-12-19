//! Adding a torrent from a URL, which the server downloads.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::http::StatusCode;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::{ProxyType, TorrentPreview};

use common::{AuthFixture, Req, app, core, send, torrent_json_named};

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

/// A proxy that plays every web site itself: only public addresses are downloaded from, and
/// this machine isn't one. Returns its port, and how many requests it has had.
async fn web(torrent: Vec<u8>) -> (u16, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::<AtomicUsize>::default();
    let count = asked.clone();
    let to_magnet = format!("302 Found\r\nlocation: magnet:?xt=urn:btih:{HASH}");
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            count.fetch_add(1, Ordering::SeqCst);
            let head = String::from_utf8(head).unwrap();
            let (status, body): (&str, &[u8]) = match head.split(' ').nth(1).unwrap() {
                "http://site.example/a.torrent?passkey=secret" => ("200 OK", &torrent),
                "http://site.example/magnet" => (&to_magnet, b""),
                "http://site.example/login" => ("200 OK", b"<!doctype html>"),
                _ => ("403 Forbidden", b""),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        }
    });
    (port, asked)
}

fn source(url: &str) -> Value {
    json!({ "source": { "kind": "url", "url": url } })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_url_is_looked_up_and_added() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let file: Value = serde_json::from_str(&torrent_json_named("a.txt")).unwrap();
    let data = file["source"]["data"].as_str().unwrap().to_owned();
    let bytes = base64::engine::general_purpose::STANDARD.decode(&data);
    let (port, asked) = web(bytes.unwrap()).await;
    let mut settings = core.settings();
    settings.proxy.kind = ProxyType::Http;
    settings.proxy.host = "127.0.0.1".into();
    settings.proxy.port = port;
    core.set_settings(settings).await.unwrap();

    let post = async |path: &str, body: &Value| {
        let req = Req::post(format!("/api/v1{path}"));
        send(&app, req.bearer(&token).json(body)).await
    };

    // Looked up, the URL gives the file, which can be added without asking again.
    let url = "http://site.example/a.torrent?passkey=secret";
    let resp = post("/torrents/inspect", &source(url)).await;
    assert_eq!(resp.status, StatusCode::OK);
    let preview: TorrentPreview = resp.typed();
    assert_eq!(preview.name, "a.txt");
    assert_eq!(
        serde_json::to_value(&preview.source).unwrap(),
        json!({ "kind": "torrentFile", "data": data })
    );
    let resp = post("/torrents", &json!({ "source": preview.source })).await;
    assert_eq!(resp.status, StatusCode::CREATED);
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    // Added straight away, it is downloaded then.
    let resp = post("/torrents", &source(url)).await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    let resp = post("/torrents", &source("http://site.example/magnet")).await;
    assert_eq!(resp.status, StatusCode::CREATED);
    assert_eq!(resp.json()["id"], HASH);

    for (url, why) in [
        ("http://site.example/login", "a web page"),
        ("http://site.example/gone?passkey=secret", "HTTP 403"),
        (
            "http://127.0.0.1:9091/x?passkey=secret",
            "only public addresses",
        ),
        ("http://router.lan/x", "only public addresses"),
        ("file:///etc/passwd", "only HTTP and HTTPS"),
        ("nonsense", "isn't a URL"),
    ] {
        for path in ["/torrents/inspect", "/torrents"] {
            let resp = post(path, &source(url)).await;
            assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
            assert_eq!(resp.code(), "fetch_failed");
            let body = resp.json().to_string();
            assert!(body.contains(why), "{url}: {body}");
            assert!(!body.contains("secret"), "{body}");
        }
    }
    core.shutdown().await.unwrap();
}
