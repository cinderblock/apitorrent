//! Usenet over the API: news servers, adding an NZB file, a restart, and removal.

mod common;

use std::path::Path;
use std::time::Duration;

use apitorrent_auth::PasswordMode;
use apitorrent_core::Core;
use apitorrent_server::AuthMode;
use apitorrent_types::downloads::{DownloadKind, DownloadProblem, DownloadState, DownloadSummary};
use apitorrent_types::usenet::NewsServer;
use apitorrent_usenet::fake::{self, FakeServer, Options, Post};
use axum::http::StatusCode;
use base64::Engine as _;
use rars::{ArchiveVersion, Builder};
use serde_json::{Value, json};

use common::{AuthFixture, Req, Resp, app, core, send};

struct Api {
    core: Core,
    app: axum::Router,
    token: String,
}

impl Api {
    async fn new(root: &Path, f: &AuthFixture, token: &str) -> Self {
        let core = core(root).await;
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

    async fn add_server(&self, server: Value) -> String {
        let resp = self.send("POST", "/news-servers", Some(server)).await;
        assert_eq!(resp.status, StatusCode::CREATED, "{}", resp.json());
        resp.json()["id"].as_str().unwrap().to_owned()
    }

    async fn servers(&self) -> Vec<NewsServer> {
        self.send("GET", "/news-servers", None).await.typed()
    }

    async fn add(&self, body: Value) -> String {
        let resp = self.send("POST", "/downloads", Some(body)).await;
        assert_eq!(resp.status, StatusCode::CREATED, "{}", resp.json());
        assert_eq!(resp.json()["kind"], "download");
        resp.json()["id"].as_str().unwrap().to_owned()
    }

    async fn wait(&self, id: &str, what: impl Fn(&DownloadSummary) -> bool) -> DownloadSummary {
        for _ in 0..300 {
            let all: Vec<DownloadSummary> = self.send("GET", "/downloads", None).await.typed();
            let d = all.into_iter().find(|d| d.id == id).expect("it is listed");
            if what(&d) {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it never got there");
    }

    async fn complete(&self, id: &str) -> DownloadSummary {
        self.wait(id, |d| d.state == DownloadState::Complete).await
    }
}

fn data() -> Vec<u8> {
    (0..50_000u32).flat_map(u32::to_le_bytes).collect()
}

fn a_post() -> Post {
    let data = data();
    let files = [
        ("film.bin", &*data),
        ("film.nfo", b"hello".as_slice()),
        ("film.vol0+1.par2", b"only for repairs"),
    ];
    fake::post(&files, 2000)
}

fn base64(post: &Post) -> String {
    base64::engine::general_purpose::STANDARD.encode(&post.xml)
}

fn at(news: &FakeServer, more: &Value) -> Value {
    let server = news.server();
    let mut all = json!({
        "host": server.host, "port": server.port, "tls": false, "connections": 3,
    });
    all.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    all
}

/// What is in a folder, by name, without the marker that download folders have.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != ".apitorrent-root")
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_becomes_a_folder() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &f, &f.admin_token()).await;
    let news = FakeServer::start(Options::default()).await;
    let post = a_post();
    news.add(&post);
    let nzb = base64(&post);

    let ask = json!({ "nzb": nzb, "file": "A film.nzb" });
    let resp = api.send("POST", "/downloads/inspect", Some(ask)).await;
    let mut seen = resp.json();
    assert!(seen["size"].take().as_u64() >= Some(200_000));
    let expected =
        json!({ "kind": "usenet", "name": "A film", "files": 2, "size": null, "nzb": null });
    assert_eq!(seen, expected);

    // Without a server there is nothing to download it from.
    let body = json!({ "nzb": nzb, "name": "A film" });
    let resp = api.send("POST", "/downloads", Some(body.clone())).await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp.code(), "no_news_server");

    api.add_server(at(&news, &json!({}))).await;
    let id = api.add(body.clone()).await;
    let done = api.complete(&id).await;
    assert_eq!((done.kind, &*done.name), (DownloadKind::Usenet, "A film"));
    assert_eq!(done.size, Some(done.done));
    let dir = Path::new(&done.save_path).to_owned();
    // The folder it was downloaded in goes once it is written down that nobody needs it.
    for _ in 0..100 {
        if names(&dir).len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(names(&dir), ["A film"], "nothing unfinished is left");
    let folder = dir.join("A film");
    // What is only for repairs wasn't needed.
    assert_eq!(names(&folder), ["film.bin", "film.nfo"]);
    assert!(std::fs::read(folder.join("film.bin")).unwrap() == data());
    assert!(!news.asked().iter().any(|id| id.starts_with("2.")));
    let link = api
        .send("GET", &format!("/downloads/{id}/link"), None)
        .await;
    assert_eq!(link.status, StatusCode::BAD_REQUEST);

    // The same again gets a folder of its own.
    let again = api.add(body).await;
    assert_eq!(api.complete(&again).await.name, "A film (2)");
    // They are in use, so they aren't leftovers.
    let left = api.core.find_leftovers_now(Duration::ZERO).await;
    assert_eq!(left.files, [], "{left:?}");

    // Someone put a file there: it stays, and its folder with it.
    std::fs::write(folder.join("mine.txt"), "x").unwrap();
    for (id, trash) in [(&id, false), (&again, true)] {
        let path = format!("/downloads/{id}?deleteFiles=true&trash={trash}");
        let resp = api.send("DELETE", &path, None).await;
        assert_eq!(resp.status, StatusCode::NO_CONTENT, "{}", resp.json());
    }
    assert_eq!(names(&folder), ["mine.txt"]);
    assert!(!dir.join("A film (2)").exists());
    let trash = api.send("GET", "/trash", None).await.json();
    assert_eq!(trash["items"][0]["name"], "A film (2)");

    for (body, status) in [
        (json!({ "nzb": "?" }), StatusCode::BAD_REQUEST),
        (json!({ "nzb": "aGVsbG8=" }), StatusCode::BAD_REQUEST),
        (
            json!({ "nzb": nzb, "url": "http://a.example/" }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let resp = api.send("POST", "/downloads", Some(body)).await;
        assert_eq!(resp.status, status, "{}", resp.json());
    }
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_goes_on_where_it_was() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let api = Api::new(root.path(), &f, &token).await;
    let news = FakeServer::start(Options {
        delay: Duration::from_millis(20),
        ..Options::default()
    })
    .await;
    let post = a_post();
    news.add(&post);
    api.add_server(at(&news, &json!({}))).await;
    let id = api.add(json!({ "nzb": base64(&post) })).await;
    let half = api
        .wait(&id, |d| d.size.is_some_and(|size| d.done > size / 4))
        .await;
    assert_eq!(half.state, DownloadState::Downloading);
    api.core.shutdown().await.unwrap();
    drop(api);

    let api = Api::new(root.path(), &f, &token).await;
    let done = api.complete(&id).await;
    let file = Path::new(&done.save_path).join(&done.name).join("film.bin");
    assert!(std::fs::read(file).unwrap() == data());
    // The one article that is only for repairs is never asked for.
    let twice = news.asked().len() + 1 - post.articles.len();
    assert!(twice <= 9, "{twice} came twice: only what was underway may");
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn problems_are_told_and_pass() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &f, &f.admin_token()).await;
    let news = FakeServer::start(Options {
        login: Some(("joe".into(), "s3cret".into())),
        ..Options::default()
    })
    .await;
    let post = a_post();
    news.add(&post);
    news.set("0.3@news.example.com", None);

    let wrong = at(&news, &json!({ "username": "joe", "password": "wr0ng" }));
    let test = json!({ "server": wrong });
    let resp = api.send("POST", "/news-servers/test", Some(test)).await;
    let why = resp.json()["problem"].as_str().unwrap().to_owned();
    assert!(
        why.contains("refused the login") && !why.contains("wr0ng"),
        "{why}"
    );

    let server = api.add_server(wrong.clone()).await;
    let id = api.add(json!({ "nzb": base64(&post) })).await;
    let stopped = api.wait(&id, |d| d.state == DownloadState::Error).await;
    assert_eq!(stopped.problem, Some(DownloadProblem::NewsServer));
    let listed = api.send("GET", "/news-servers", None).await;
    assert!(!listed.json().to_string().contains("wr0ng"));
    let listed: Vec<NewsServer> = listed.typed();
    assert!(listed[0].password_set && listed[0].problem.is_some());

    // The right password: it goes on by itself, as far as it can.
    let right = at(&news, &json!({ "username": "joe", "password": "s3cret" }));
    let test = json!({ "server": right });
    let resp = api.send("POST", "/news-servers/test", Some(test)).await;
    assert_eq!(resp.json(), json!({ "problem": null }));
    let path = format!("/news-servers/{server}");
    let resp = api.send("PUT", &path, Some(right)).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT, "{}", resp.json());
    let stopped = api
        .wait(&id, |d| d.problem == Some(DownloadProblem::Incomplete))
        .await;
    assert_eq!(stopped.state, DownloadState::Error);
    assert_eq!(
        stopped.message.as_ref().map(ToString::to_string).as_deref(),
        Some(
            "1 part is missing from all Usenet servers, and there isn't enough recovery data to \
             repair it"
        )
    );

    // The password stays when something else changes, and goes nowhere else.
    let more = at(&news, &json!({ "username": "joe", "connections": 5 }));
    let resp = api.send("PUT", &path, Some(more.clone())).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    let test = json!({ "id": server, "server": more });
    let resp = api.send("POST", "/news-servers/test", Some(test)).await;
    assert_eq!(resp.json(), json!({ "problem": null }));
    let elsewhere =
        json!({ "id": server, "server": { "host": "evil.example", "username": "joe" } });
    let resp = api
        .send("POST", "/news-servers/test", Some(elsewhere))
        .await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);

    // The article turns up, and it can be finished.
    news.add(&post);
    let resume = format!("/downloads/{id}/resume");
    api.send("POST", &resume, Some(json!({}))).await;
    api.complete(&id).await;

    let resp = api.send("DELETE", &path, None).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert_eq!(api.servers().await, []);
    let resp = api.send("DELETE", &path, None).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_there_of_an_unfinished_one_goes_only_when_asked() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let api = Api::new(root.path(), &f, &f.admin_token()).await;
    let news = FakeServer::start(Options {
        delay: Duration::from_millis(100),
        ..Options::default()
    })
    .await;
    let post = a_post();
    news.add(&post);
    api.add_server(at(&news, &json!({}))).await;
    for (how, stay, trashed) in [
        ("?deleteFiles=true&trash=false", 0, 0),
        ("?trash=true", 0, 1),
        ("", 1, 1),
    ] {
        let id = api.add(json!({ "nzb": base64(&post) })).await;
        let some = api.wait(&id, |d| d.done > 0).await;
        let left = api.core.find_leftovers_now(Duration::ZERO).await;
        assert_eq!(left.files, [], "{left:?}");
        let path = format!("/downloads/{id}{how}");
        let resp = api.send("DELETE", &path, None).await;
        assert_eq!(resp.status, StatusCode::NO_CONTENT);
        let there = std::fs::read_dir(&some.save_path).unwrap();
        let there = there.filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".part")
        });
        assert_eq!(there.count(), stay, "{how}");
        let trash = api.send("GET", "/trash", None).await.json();
        assert_eq!(trash["items"].as_array().unwrap().len(), trashed, "{how}");
    }
    api.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn news_servers_are_for_server_admins() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (_, una) = f.admin_and_user();
    let api = Api::new(root.path(), &f, &una).await;
    let server = json!({ "host": "news.example.com" });
    for (method, path, body) in [
        ("GET", "/news-servers", None),
        ("POST", "/news-servers", Some(server.clone())),
        (
            "POST",
            "/news-servers/test",
            Some(json!({ "server": server })),
        ),
        ("PUT", "/news-servers/x", Some(server.clone())),
        ("DELETE", "/news-servers/x", None),
    ] {
        let resp = api.send(method, path, body).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(resp.code(), "admin_only");
    }
    api.core.shutdown().await.unwrap();
}

/// A post of one archive, which needs this password.
fn a_packed_post(password: &str) -> Post {
    // Larger than all of it.
    let mut builder = Builder::new(ArchiveVersion::Rar50)
        .volume_size(Some(1 << 20))
        .password(Some(password.as_bytes().to_vec()));
    for (name, bytes) in [("film.bin", data()), ("Subs/en.srt", b"hello".to_vec())] {
        builder
            .add_bytes(name.as_bytes().to_vec(), bytes, None, None)
            .unwrap();
    }
    let volumes = builder.build_volumes(None).unwrap();
    assert_eq!(volumes.len(), 1);
    fake::post(&[("film.rar", &volumes[0])], 2000)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archives_are_unpacked_with_a_password() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let api = Api::new(root.path(), &f, &token).await;
    let news = FakeServer::start(Options::default()).await;
    let post = a_packed_post("s3cret");
    news.add(&post);
    api.add_server(at(&news, &json!({}))).await;
    let body = json!({ "nzb": base64(&post), "name": "A film" });
    let id = api.add(body.clone()).await;
    let needs = |d: &DownloadSummary| d.problem == Some(DownloadProblem::NeedsPassword);
    let stopped = api.wait(&id, needs).await;
    assert_eq!(stopped.state, DownloadState::Error);

    let path = format!("/downloads/{id}/password");
    let give = async |password: &str| {
        let body = json!({ "password": password });
        api.send("PUT", &path, Some(body)).await.status
    };
    assert_eq!(give("").await, StatusCode::BAD_REQUEST);
    assert_eq!(give("wr0ng").await, StatusCode::NO_CONTENT);
    api.wait(&id, needs).await;
    let asked = news.asked().len();
    assert_eq!(give("s3cret").await, StatusCode::NO_CONTENT);
    let done = api.complete(&id).await;
    assert_eq!(news.asked().len(), asked, "nothing is downloaded again");
    assert_eq!(give("s3cret").await, StatusCode::BAD_REQUEST, "it is done");
    let folder = Path::new(&done.save_path).join("A film");
    assert_eq!(names(&folder), ["Subs", "film.bin"]);
    assert!(std::fs::read(folder.join("film.bin")).unwrap() == data());
    let left = api.core.find_leftovers_now(Duration::ZERO).await;
    assert_eq!(left.files, [], "{left:?}");
    let resp = api
        .send("DELETE", &format!("/downloads/{id}?deleteFiles=true"), None)
        .await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);
    assert!(!folder.exists(), "the folders in it are gone, too");

    // With the password from the start, and the archive kept.
    let mut settings = api.send("GET", "/settings", None).await.json();
    assert_eq!(
        settings["usenet"],
        json!({ "unpack": true, "keepArchives": false })
    );
    settings["usenet"]["keepArchives"] = json!(true);
    let resp = api.send("PUT", "/settings", Some(settings)).await;
    assert!(resp.status.is_success(), "{}", resp.json());
    let mut body = body;
    body["password"] = json!("s3cret");
    let id = api.add(body).await;
    api.complete(&id).await;
    assert_eq!(names(&folder), ["Subs", "film.bin", "film.rar"]);
    api.core.shutdown().await.unwrap();
}
