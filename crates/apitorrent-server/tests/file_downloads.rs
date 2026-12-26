//! Downloading files from links over the API: credentials, the queue, a restart, and removal.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_auth::PasswordMode;
use apitorrent_core::Core;
use apitorrent_core::plugin_api::CorePluginApi;
use apitorrent_plugin_api::AppApi as _;
use apitorrent_server::AuthMode;
use apitorrent_types::ProxyType;
use apitorrent_types::downloads::{DownloadProblem, DownloadState, DownloadSummary, SavedLogin};
use axum::http::StatusCode;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use common::{AuthFixture, Req, Resp, app, core, send, torrent_json_named};

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

/// Every web site there is, as a proxy: only public addresses are downloaded from, and this
/// machine isn't one.
struct Web {
    port: u16,
    /// `files.example/slow.bin` sends half of what was asked for, and then nothing.
    stall: Arc<AtomicBool>,
    /// The heads of the requests, in lower case.
    asked: Arc<Mutex<Vec<String>>>,
}

fn file() -> Vec<u8> {
    (0..400_000u32).flat_map(u32::to_le_bytes).collect()
}

async fn web() -> Web {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = Web {
        port: listener.local_addr().unwrap().port(),
        stall: Arc::default(),
        asked: Arc::default(),
    };
    let (stall, asked) = (web.stall.clone(), web.asked.clone());
    let torrent: Value = serde_json::from_str(&torrent_json_named("a.txt")).unwrap();
    let torrent = base64::engine::general_purpose::STANDARD
        .decode(torrent["source"]["data"].as_str().unwrap())
        .unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read_u8().await {
                    Ok(b) => head.push(b),
                    Err(_) => break,
                }
            }
            let head = String::from_utf8(head).unwrap();
            let url = head.split(' ').nth(1).unwrap_or_default().to_owned();
            let head = head.to_lowercase();
            asked.lock().unwrap().push(head.clone());
            let from: usize = head
                .split_once("range: bytes=")
                .and_then(|(_, r)| r.split_once('-'))
                .map_or(0, |(n, _)| n.parse().unwrap());
            let signed_in = head.contains("authorization: bearer s3cret");
            let whole = file();
            let (status, body) = match url.as_str() {
                "http://files.example/a.bin" | "http://files.example/slow.bin" => ("200 OK", whole),
                "http://locked.example/b.bin" if signed_in => ("200 OK", whole),
                "http://locked.example/b.bin" => ("401 Unauthorized", Vec::new()),
                "http://files.example/a.torrent" => ("200 OK", torrent.clone()),
                "http://files.example/page" => ("200 OK", b"<!doctype html><p>".to_vec()),
                _ => ("404 Not Found", Vec::new()),
            };
            let total = body.len();
            let (status, range) = if from > 0 {
                let range = format!("content-range: bytes {from}-{}/{total}\r\n", total - 1);
                ("206 Partial Content", range)
            } else {
                (status, String::new())
            };
            let body = body[from..].to_vec();
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\netag: \"1\"\r\n{range}\
                 connection: close\r\n\r\n",
                body.len()
            );
            let stalls = url.ends_with("slow.bin") && stall.load(Ordering::SeqCst);
            tokio::spawn(async move {
                let _ = stream.write_all(head.as_bytes()).await;
                if stalls {
                    let _ = stream.write_all(&body[..body.len() / 2]).await;
                    let _ = stream.flush().await;
                    tokio::time::sleep(Duration::from_secs(300)).await;
                } else {
                    let _ = stream.write_all(&body).await;
                }
            });
        }
    });
    web
}

struct Api {
    core: Core,
    app: axum::Router,
    token: String,
}

impl Api {
    async fn new(root: &Path, web: &Web, f: &AuthFixture, token: &str) -> Self {
        let core = core(root).await;
        let mut s = core.settings();
        s.proxy.kind = ProxyType::Http;
        s.proxy.host = "127.0.0.1".into();
        s.proxy.port = web.port;
        core.set_settings(s).await.unwrap();
        let app = app(&core, AuthMode::Enabled(f.auth.clone()));
        Self {
            core,
            app,
            token: token.into(),
        }
    }

    async fn send(&self, method: &'static str, path: &str, body: Option<Value>) -> Resp {
        let mut req = Req::new(method, format!("/api/v1{path}")).bearer(&self.token);
        if let Some(body) = &body {
            req = req.json(body);
        }
        send(&self.app, req).await
    }

    async fn add(&self, body: Value) -> String {
        let resp = self.send("POST", "/downloads", Some(body)).await;
        assert_eq!(resp.status, StatusCode::CREATED, "{}", resp.json());
        assert_eq!(resp.json()["kind"], "download");
        resp.json()["id"].as_str().unwrap().to_owned()
    }

    async fn get(&self, id: &str) -> DownloadSummary {
        let all: Vec<DownloadSummary> = self.send("GET", "/downloads", None).await.typed();
        all.into_iter().find(|d| d.id == id).expect("it is listed")
    }

    async fn wait(&self, id: &str, what: impl Fn(&DownloadSummary) -> bool) -> DownloadSummary {
        for _ in 0..300 {
            let d = self.get(id).await;
            if what(&d) {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it stays {:?}", self.get(id).await);
    }

    async fn complete(&self, id: &str) -> DownloadSummary {
        self.wait(id, |d| d.state == DownloadState::Complete).await
    }
}

/// The unfinished files in a folder.
fn parts(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |all| {
        all.filter(|f| {
            let name = f.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".part")
        })
        .count()
    })
}

/// Plugins hear of files: added, then how it ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugins_are_told() {
    let root = tempfile::tempdir().unwrap();
    let web = web().await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &web, &f, &f.admin_token()).await;
    let plugins = CorePluginApi::new(api.core.clone());
    let mut events = plugins.events();
    let mut next = async || {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv());
        serde_json::to_value(event.await.unwrap().unwrap()).unwrap()
    };

    let url = "http://files.example/a.bin";
    let id = api.add(json!({ "url": url })).await;
    let added = next().await;
    assert_eq!(added["type"], "download.added");
    assert_eq!(added["download"]["id"], id);
    let done = next().await;
    assert_eq!(done["type"], "download.finished");
    assert_eq!(done["download"]["id"], id);
    assert_eq!(done["download"]["state"], "complete");
    assert_eq!(done["download"]["name"], "a.bin");

    let wrong = "0".repeat(64);
    let id = api.add(json!({ "url": url, "checksum": wrong })).await;
    assert_eq!(next().await["type"], "download.added");
    let failed = next().await;
    assert_eq!(failed["type"], "download.failed");
    assert_eq!(failed["download"]["id"], id);
    assert_eq!(failed["download"]["state"], "error");
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_lead_to_files_and_torrents() {
    let root = tempfile::tempdir().unwrap();
    let web = web().await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &web, &f, &f.admin_token()).await;

    let id = api
        .add(json!({ "url": "http://files.example/a.bin" }))
        .await;
    let done = api.complete(&id).await;
    assert_eq!(
        (done.name.as_str(), done.host.as_str()),
        ("a.bin", "files.example")
    );
    assert_eq!(done.size, Some(done.done));
    let dir = Path::new(&done.save_path).to_owned();
    assert_eq!(std::fs::read(dir.join("a.bin")).unwrap(), file());
    assert_eq!(parts(&dir), 0);

    // A second one doesn't replace it. Looked at first, its server is asked only once.
    let count = || web.asked.lock().unwrap().len();
    let before = count();
    let link = json!({ "url": "http://files.example/a.bin" });
    let resp = api.send("POST", "/downloads/inspect", Some(link)).await;
    assert_eq!(
        resp.json(),
        json!({ "kind": "file", "name": "a.bin", "size": file().len(), "webPage": false })
    );
    let again = api
        .add(json!({ "url": "http://files.example/a.bin" }))
        .await;
    assert_eq!(api.complete(&again).await.name, "a (2).bin");
    assert_eq!(count(), before + 1);

    // The files are in use, so they aren't leftovers.
    let left = api.core.find_leftovers_now(Duration::ZERO).await;
    assert_eq!(left.files, [], "{left:?}");

    // Removed, the file stays unless it is to go.
    let resp = api.send("DELETE", &format!("/downloads/{id}"), None).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert!(dir.join("a.bin").exists());
    let path = format!("/downloads/{again}?deleteFiles=true&trash=true");
    assert_eq!(
        api.send("DELETE", &path, None).await.status,
        StatusCode::NO_CONTENT
    );
    assert!(!dir.join("a (2).bin").exists());
    let trash = api.send("GET", "/trash", None).await.json();
    assert_eq!(trash["items"][0]["name"], "a (2).bin");
    assert_eq!(trash["items"][0]["reason"], "downloadRemoved");

    for url in [
        "http://files.example/a.torrent".to_owned(),
        format!("magnet:?xt=urn:btih:{HASH}"),
    ] {
        let resp = api
            .send("POST", "/downloads", Some(json!({ "url": url })))
            .await;
        assert_eq!(resp.status, StatusCode::CREATED, "{url}: {}", resp.json());
        assert_eq!(resp.json()["kind"], "torrent");
    }

    for (url, code) in [
        ("http://files.example/page?key=secret", "fetch_failed"),
        ("http://files.example/page", "web_page"),
        ("http://127.0.0.1/x?key=secret", "fetch_failed"),
    ] {
        let resp = api
            .send("POST", "/downloads", Some(json!({ "url": url })))
            .await;
        assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
        assert_eq!(resp.code(), code, "{url}");
        assert!(!resp.json().to_string().contains("secret"));
    }
    let page = json!({ "url": "http://files.example/page", "webPage": true });
    api.complete(&api.add(page).await).await;
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_are_asked_for_and_kept() {
    let root = tempfile::tempdir().unwrap();
    let web = web().await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &web, &f, &f.admin_token()).await;
    let url = "http://locked.example/b.bin";

    let post = async |body: Value| api.send("POST", "/downloads", Some(body)).await;
    let resp = post(json!({ "url": url })).await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp.code(), "needs_login");

    // Credentials that don't work aren't saved.
    let login = |token: &str| json!({ "kind": "bearer", "token": token });
    let resp = post(json!({ "url": url, "login": login("wrong"), "saveLogin": true })).await;
    assert_eq!(resp.code(), "needs_login");
    assert_eq!(
        api.send("GET", "/server-logins", None).await.json(),
        json!([])
    );

    let with = json!({ "url": url, "login": login("s3cret"), "saveLogin": true });
    api.complete(&api.add(with).await).await;
    let resp = api.send("GET", "/server-logins", None).await;
    assert!(!resp.json().to_string().contains("s3cret"));
    let saved: Vec<SavedLogin> = resp.typed();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].server, "http://locked.example");

    // The next one from there needs none, and no other server gets them.
    api.complete(&api.add(json!({ "url": url })).await).await;
    let other = json!({ "url": "http://files.example/a.bin" });
    api.complete(&api.add(other).await).await;
    for head in web.asked.lock().unwrap().iter() {
        assert!(head.contains("locked.example") || !head.contains("authorization"));
    }

    // Without them, a download stops and says so, until it gets some.
    let paused = api.add(json!({ "url": url, "paused": true })).await;
    let path = "/server-logins?server=http://locked.example";
    assert_eq!(
        api.send("DELETE", path, None).await.status,
        StatusCode::NO_CONTENT
    );
    let resume = format!("/downloads/{paused}/resume");
    api.send("POST", &resume, Some(json!({}))).await;
    let stopped = api.wait(&paused, |d| d.state == DownloadState::Error).await;
    assert_eq!(stopped.problem, Some(DownloadProblem::NeedsLogin));
    let body = json!({ "login": login("s3cret") });
    let resp = api
        .send("PUT", &format!("/downloads/{paused}/login"), Some(body))
        .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    api.complete(&paused).await;
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_goes_on_where_it_was() {
    let root = tempfile::tempdir().unwrap();
    let web = web().await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let api = Api::new(root.path(), &web, &f, &token).await;
    let half = file().len() as u64 / 2;

    web.stall.store(true, Ordering::SeqCst);
    let id = api
        .add(json!({ "url": "http://files.example/slow.bin" }))
        .await;
    api.wait(&id, |d| d.done >= half).await;
    api.core.shutdown().await.unwrap();
    drop(api);

    web.stall.store(false, Ordering::SeqCst);
    web.asked.lock().unwrap().clear();
    let api = Api::new(root.path(), &web, &f, &token).await;
    let done = api.complete(&id).await;
    let at = Path::new(&done.save_path).join("slow.bin");
    assert_eq!(std::fs::read(at).unwrap(), file());
    let asked = web.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("range: bytes="), "{asked:?}");
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_and_readers() {
    let root = tempfile::tempdir().unwrap();
    let web = web().await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &web, &f, &f.admin_token()).await;
    let mut s = api.core.settings();
    s.queue.max_active_downloads = 1;
    api.core.set_settings(s.clone()).await.unwrap();

    // One slot: the second waits for the first.
    web.stall.store(true, Ordering::SeqCst);
    let first = api
        .add(json!({ "url": "http://files.example/slow.bin" }))
        .await;
    let second = api
        .add(json!({ "url": "http://files.example/a.bin" }))
        .await;
    api.wait(&first, |d| {
        d.state == DownloadState::Downloading && d.done > 0
    })
    .await;
    assert_eq!(api.get(&second).await.state, DownloadState::Queued);

    // Two slots of their own let it run.
    s.downloads.own_slots = Some(2);
    api.core.set_settings(s).await.unwrap();
    api.complete(&second).await;

    // Removed while it runs, what is there of it stays, unless it is to go.
    let dir = Path::new(&api.get(&first).await.save_path).to_owned();
    // It is where it belongs from the start, so that it can be opened.
    let there = || std::fs::metadata(dir.join("slow.bin")).unwrap().len();
    assert!(there() > 0);
    assert_eq!(parts(&dir), 0);
    let resp = api
        .send("DELETE", &format!("/downloads/{first}"), None)
        .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert!(there() > 0);
    // Unless the settings want another name.
    let mut s = api.core.settings();
    s.unfinished.ending = true;
    api.core.set_settings(s).await.unwrap();
    for how in ["trash=true", "deleteFiles=true&trash=false"] {
        let next = api
            .add(json!({ "url": "http://files.example/slow.bin" }))
            .await;
        api.wait(&next, |d| {
            d.state == DownloadState::Downloading && d.done > 0
        })
        .await;
        assert_eq!(parts(&dir), 1);
        let path = format!("/downloads/{next}?{how}");
        let resp = api.send("DELETE", &path, None).await;
        assert_eq!(resp.status, StatusCode::NO_CONTENT);
        assert_eq!(parts(&dir), 0, "{how}");
        // Only the first way leaves it in the trash.
        let trash = api.send("GET", "/trash", None).await.json();
        assert_eq!(trash["items"].as_array().unwrap().len(), 1, "{how}");
    }

    // Its place in the queue is changed as a torrent's is.
    let up = Some(json!({ "to": "top" }));
    let resp = api
        .send("POST", &format!("/torrents/{second}/queue"), up)
        .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert_eq!(api.get(&second).await.queue_position, 0);

    let edit = json!({ "label": "isos", "tags": { "add": ["linux"] }, "rateLimit": 5000 });
    let resp = api
        .send("PATCH", &format!("/downloads/{second}"), Some(edit))
        .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let edited = api.get(&second).await;
    assert_eq!(edited.label.as_deref(), Some("isos"));
    assert_eq!(
        (edited.tags, edited.rate_limit),
        (vec!["linux".to_owned()], 5000)
    );

    let link = format!("/downloads/{second}/link");
    let got = api.send("GET", &link, None).await;
    assert_eq!(got.json()["url"], "http://files.example/a.bin");
    let missing = api.send("POST", "/downloads/nothing/pause", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    api.core.shutdown().await.unwrap();
}
