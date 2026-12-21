//! Torrents' files over HTTP: whole, in parts, while they download, and as a zip; and who may
//! have them.

mod common;

use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use base64::Engine as _;
use http_body_util::BodyExt as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tower::ServiceExt as _;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, Principal, TokenScope};
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentState;
use apitorrent_types::files::UnfinishedFiles;
use apitorrent_types::spaces::DEFAULT_SPACE;

use common::{AuthFixture, PASSWORD, Req, Resp, app, send};

const PIECE: usize = 64 * 1024;

fn data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

fn session() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        reader_patience: Duration::from_secs(2),
        ..SessionConfig::default()
    }
}

async fn start(root: &Path) -> Core {
    Core::start(CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: session(),
    })
    .await
    .unwrap()
}

/// A v1 torrent of `files` in the folder `pack`; a file's number is its place here.
fn torrent(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut b = TorrentBuilder::new("pack", Version::V1).piece_length(PIECE as u64);
    for (path, bytes) in files {
        let path: Vec<&str> = path.split('/').collect();
        b = b.file(FileSource::from_bytes(&path, bytes.clone()));
    }
    b.build().unwrap()
}

fn write(folder: &Path, files: &[(&str, Vec<u8>)]) {
    for (path, bytes) in files {
        let at = folder.join("pack").join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
}

fn add(bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "source": {
            "kind": "torrentFile",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        },
    })
}

async fn wait_for(core: &Core, key: &Key, state: TorrentState) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let now = core.store().get(key).map(|t| t.state);
        if now == Some(state) {
            return;
        }
        assert!(Instant::now() < until, "{now:?}, not {state:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

struct Server {
    root: tempfile::TempDir,
    core: Core,
    auth: AuthFixture,
    app: axum::Router,
    token: String,
}

impl Server {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let core = start(root.path()).await;
        let auth = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
        let token = auth.admin_token();
        let app = app(&core, AuthMode::Enabled(auth.auth.clone()));
        Self {
            root,
            core,
            auth,
            app,
            token,
        }
    }

    /// Add a torrent whose files are in the download folder already.
    async fn with(files: &[(&str, Vec<u8>)]) -> (Self, String) {
        let s = Self::new().await;
        write(&s.root.path().join("downloads"), files);
        let id = s.add(&torrent(files), &s.token).await;
        wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
        (s, id)
    }

    async fn add(&self, bytes: &[u8], token: &str) -> String {
        let r = Req::post("/api/v1/torrents")
            .bearer(token)
            .json(&add(bytes));
        let r = send(&self.app, r).await;
        assert_eq!(r.status, StatusCode::CREATED);
        r.json()["id"].as_str().unwrap().to_owned()
    }

    async fn post(&self, path: &str, body: &serde_json::Value) -> Resp {
        let r = Req::post(format!("/api/v1{path}")).bearer(&self.token);
        send(&self.app, r.json(body)).await
    }

    async fn put(&self, path: &str, body: &serde_json::Value) {
        let r = Req::new("PUT", format!("/api/v1{path}")).bearer(&self.token);
        let r = send(&self.app, r.json(body)).await;
        assert!(r.status.is_success(), "{path}: {:?}", r.json());
    }

    fn get(&self, id: &str, index: usize) -> Req {
        file(id, index).bearer(&self.token)
    }

    async fn part(&self, id: &str, index: usize, range: &str) -> Resp {
        send(&self.app, self.get(id, index).header("range", range)).await
    }

    /// A second space, and a token in it.
    async fn space(&self, slug: &str) -> (i64, String) {
        let made = self
            .post(
                "/spaces",
                &serde_json::json!({ "slug": slug, "name": slug }),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED);
        let space = made.json()["id"].as_i64().unwrap();
        let req = CreateTokenRequest {
            name: slug.into(),
            scope: TokenScope::Full,
            expires_in_days: None,
        };
        let meta = ClientMeta::default();
        let auth = &self.auth.auth;
        let token = auth.create_token_in(&self.admin(), space, &req, &meta);
        (space, token.unwrap().token)
    }

    /// The admin, signed in with a password.
    fn admin(&self) -> Principal {
        let auth = &self.auth.auth;
        let meta = ClientMeta::default();
        let s = auth.password_login("admin", PASSWORD, &meta, None).unwrap();
        auth.authenticate_session(&s.secret).unwrap().unwrap()
    }
}

fn key(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id.to_owned())
}

fn file(id: &str, index: usize) -> Req {
    Req::get(format!("/api/v1/torrents/{id}/files/{index}/content"))
}

fn header<'a>(r: &'a Resp, name: &str) -> &'a str {
    r.headers.get(name).map_or("", |v| v.to_str().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_whole_and_in_parts() {
    let film = data(1_000_000, 1);
    let files = [("Film.mp4", film.clone()), ("empty.txt", Vec::new())];
    let (s, id) = Server::with(&files).await;

    let r = send(&s.app, s.get(&id, 0)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body == film);
    assert_eq!(header(&r, "content-length"), "1000000");
    assert_eq!(header(&r, "content-type"), "video/mp4");
    assert_eq!(header(&r, "accept-ranges"), "bytes");
    assert!(header(&r, "content-disposition").starts_with("attachment; filename=\"Film.mp4\""));
    let tag = header(&r, "etag").to_owned();

    for (range, from, to) in [
        ("bytes=0-", 0, 1_000_000),
        ("bytes=10-19", 10, 20),
        ("bytes=-5", 999_995, 1_000_000),
        ("bytes=999999-2000000", 999_999, 1_000_000),
        ("bytes=65530-700000", 65_530, 700_001),
    ] {
        let r = s.part(&id, 0, range).await;
        assert_eq!(r.status, StatusCode::PARTIAL_CONTENT, "{range}");
        assert!(r.body == film[from..to], "{range}");
        let expected = format!("bytes {from}-{}/1000000", to - 1);
        assert_eq!(header(&r, "content-range"), expected);
    }
    let r = s.part(&id, 0, "bytes=1000000-").await;
    assert_eq!(r.status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header(&r, "content-range"), "bytes */1000000");

    // Resuming: only the same file goes on where it stopped.
    let resume = |tag: &str| {
        s.get(&id, 0)
            .header("range", "bytes=999990-")
            .header("if-range", tag)
    };
    let r = send(&s.app, resume(&tag)).await;
    assert_eq!((r.status, r.body.len()), (StatusCode::PARTIAL_CONTENT, 10));
    let r = send(&s.app, resume("\"another\"")).await;
    assert_eq!((r.status, r.body.len()), (StatusCode::OK, 1_000_000));
    let r = send(&s.app, s.get(&id, 0).header("if-none-match", &tag)).await;
    assert_eq!(r.status, StatusCode::NOT_MODIFIED);

    let head = Req::new("HEAD", format!("/api/v1/torrents/{id}/files/0/content"));
    let r = send(&s.app, head.bearer(&s.token)).await;
    assert_eq!((r.status, r.body.len()), (StatusCode::OK, 0));
    assert_eq!(header(&r, "content-length"), "1000000");

    let r = send(&s.app, s.get(&id, 1)).await;
    assert_eq!((r.status, r.body.len()), (StatusCode::OK, 0));
    assert_eq!(header(&r, "content-length"), "0");
    let r = send(&s.app, s.get(&id, 2)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&s.app, file("no-such-torrent", 0).bearer(&s.token)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// A page or a picture with a script in it, from a stranger, must not run as the web UI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_strangers_page_is_only_a_file() {
    let page = b"<script>alert(1)</script>".to_vec();
    let names = ["a.html", "b.svg", "c.xhtml", "d.js"];
    let files: Vec<_> = names.iter().map(|n| (*n, page.clone())).collect();
    let (s, id) = Server::with(&files).await;
    for (i, name) in names.iter().enumerate() {
        let r = send(&s.app, s.get(&id, i).browser()).await;
        assert_eq!(r.status, StatusCode::OK, "{name}");
        assert_eq!(header(&r, "content-type"), "application/octet-stream");
        assert!(header(&r, "content-disposition").starts_with("attachment;"));
        let csp = "sandbox; default-src 'none'";
        assert_eq!(header(&r, "content-security-policy"), csp);
        assert_eq!(header(&r, "x-content-type-options"), "nosniff");
        assert_eq!(header(&r, "cross-origin-resource-policy"), "same-origin");
        assert!(header(&r, "cache-control").starts_with("private, no-cache"));
    }
}

/// Seeds `files` at `rate` bytes a second to whoever it is told to connect to.
async fn seeder(
    files: &[(&str, Vec<u8>)],
    rate: u64,
) -> (Session, TorrentHandle, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    let session = Session::start(session()).await.unwrap();
    session.set_rate_limits(0, rate);
    let t = Arc::new(Torrent::from_bytes(&torrent(files)).unwrap());
    let seed = session.add_torrent(AddTorrent::new(t, dir.path())).unwrap();
    seed.wait_finished().await;
    (session, seed, dir)
}

/// Have `s` download `film` (file 0) at 4 MiB/s.
async fn downloading(
    s: &Server,
    film: &[u8],
) -> (String, (Session, TorrentHandle, tempfile::TempDir)) {
    let files = [("film.mkv", film.to_vec()), ("z.txt", data(1000, 9))];
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let seeder = seeder(&files, 4 * 1024 * 1024).await;
    let us = format!("127.0.0.1:{}", s.core.peer_port()).parse().unwrap();
    seeder.1.add_peers(vec![us]).await;
    (id, seeder)
}

fn pieces_here(s: &Server, id: &str) -> u32 {
    s.core.store().get(&key(id)).unwrap().pieces_have
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_plays_while_it_downloads() {
    let film = data(256 * PIECE, 3);
    let s = Server::new().await;
    let (id, _seeder) = downloading(&s, &film).await;
    // As players do: the start, the index at the end, then on from the middle.
    for (range, from, to) in [
        ("bytes=0-99999", 0, 100_000),
        ("bytes=-50000", film.len() - 50_000, film.len()),
        ("bytes=10000000-10999999", 10_000_000, 11_000_000),
    ] {
        let r = s.part(&id, 0, range).await;
        assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
        assert!(r.body == film[from..to], "{range}");
        assert_eq!(header(&r, "content-type"), "video/x-matroska");
    }
    let have = pieces_here(&s, &id);
    assert!(have < 200, "{have} pieces came first");

    // Two at once, each from its own place.
    let (a, b) = tokio::join!(
        s.part(&id, 0, "bytes=5000000-5999999"),
        s.part(&id, 0, "bytes=13000000-13999999"),
    );
    assert!(a.body == film[5_000_000..6_000_000]);
    assert!(b.body == film[13_000_000..14_000_000]);
}

/// Unfinished files can be in a folder of their own, under another name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unfinished_file_is_read_where_it_is() {
    let film = data(64 * PIECE, 8);
    let s = Server::new().await;
    let folder = s.root.path().join("unfinished");
    let mut settings = s.core.settings();
    settings.unfinished = UnfinishedFiles {
        folder: folder.to_string_lossy().into_owned(),
        ending: true,
    };
    s.core.set_settings(settings).await.unwrap();
    let (id, seeder) = downloading(&s, &film).await;
    let r = s.part(&id, 0, "bytes=-100000").await;
    assert!(r.body == film[film.len() - 100_000..]);
    assert_eq!(header(&r, "content-type"), "video/x-matroska");
    assert!(header(&r, "content-disposition").contains("filename=\"film.mkv\""));
    assert!(!s.root.path().join("downloads/pack/film.mkv").exists());
    seeder.0.set_rate_limits(0, 0);
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
    let until = Instant::now() + Duration::from_secs(10);
    while !s.root.path().join("downloads/pack/film.mkv").exists() {
        assert!(Instant::now() < until, "it gets to its place");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(send(&s.app, s.get(&id, 0)).await.body == film);
}

/// The torrent restarts on this space's own files when the space it started in lets go of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_goes_on_when_another_space_leaves() {
    let film = data(100 * PIECE, 1);
    let files = [("film.mkv", film.clone())];
    let (s, id) = Server::with(&files).await;
    let (tv, token) = s.space("tv").await;
    let folder = s.root.path().join("tv");
    let mut req = add(&torrent(&files));
    req["savePath"] = folder.to_string_lossy().into();
    let r = Req::post("/api/v1/torrents").bearer(&token).json(&req);
    assert_eq!(send(&s.app, r).await.status, StatusCode::CREATED);
    let until = Instant::now() + Duration::from_secs(20);
    while !folder.join("pack/film.mkv").exists() {
        assert!(Instant::now() < until, "it gets its own copy");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let request = file(&id, 0).bearer(&token).build();
    let answer = s.app.clone().oneshot(request).await.unwrap();
    let mut body = answer.into_body();
    let mut got = body
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap()
        .to_vec();
    s.core.remove(&key(&id), true).await.unwrap();
    while let Some(f) = body.frame().await {
        got.extend_from_slice(&f.expect("it goes on").into_data().unwrap());
    }
    assert!(got == film);
    assert_eq!(s.core.swarm_spaces(&id), [tv]);
}

/// Over a real connection: when the player hangs up, whether it waits for an answer or is in
/// the middle of one, its slot is free and its pieces lose their priority.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hanging_up_ends_it() {
    let film = data(64 * PIECE, 4);
    let files = [("film.mkv", film.clone())];
    let s = Server::new().await;
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let service = s.app.clone().into_make_service();
    let server = tokio::spawn(async move { axum::serve(listener, service).await });
    let request = format!(
        "GET /api/v1/torrents/{id}/files/0/content HTTP/1.1\r\nHost: localhost:{}\r\n\
         Authorization: Bearer {}\r\n\r\n",
        at.port(),
        s.token
    );
    // More than one person may have at once, each gone before its answer. If any stayed, the
    // last would be refused.
    for _ in 0..20 {
        let mut c = tokio::net::TcpStream::connect(at).await.unwrap();
        c.write_all(request.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(c);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = s.part(&id, 0, "bytes=0-9").await;
    assert_eq!(r.code(), "file_no_peers", "not too_many_downloads");

    // In the middle of the answer.
    write(&s.root.path().join("downloads"), &files);
    let r = s
        .post(&format!("/torrents/{id}/recheck"), &serde_json::json!({}))
        .await;
    assert!(r.status.is_success());
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
    for _ in 0..20 {
        let mut c = tokio::net::TcpStream::connect(at).await.unwrap();
        c.write_all(request.as_bytes()).await.unwrap();
        let mut some = [0; 1000];
        c.read_exact(&mut some).await.unwrap();
        assert!(some.starts_with(b"HTTP/1.1 200"));
        drop(c);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(s.part(&id, 0, "bytes=0-9").await.body, film[..10]);
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_cannot_come_says_why() {
    let files = [("film.mkv", data(64 * PIECE, 5)), ("z.txt", data(1000, 9))];
    let s = Server::new().await;
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let started = Instant::now();
    let r = send(&s.app, s.get(&id, 0)).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.code(), "file_no_peers");
    assert_eq!(header(&r, "retry-after"), "10");
    assert!(started.elapsed() < Duration::from_secs(10));
    // Asking about the file doesn't wait for it.
    let head = Req::new("HEAD", format!("/api/v1/torrents/{id}/files/0/content"));
    assert_eq!(
        send(&s.app, head.bearer(&s.token)).await.status,
        StatusCode::OK
    );

    s.put(
        &format!("/torrents/{id}/files/priorities"),
        &serde_json::json!({ "priorities": [{ "index": 0, "priority": 0 }] }),
    )
    .await;
    let r = send(&s.app, s.get(&id, 0)).await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::CONFLICT, "file_skipped".into())
    );

    s.core.pause(&key(&id)).await.unwrap();
    let r = send(&s.app, s.get(&id, 1)).await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::CONFLICT, "file_stopped".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_for_those_who_have_the_torrent() {
    let files = [("a.bin", data(3 * PIECE, 1)), ("b.bin", data(3 * PIECE, 2))];
    let (s, id) = Server::with(&files).await;
    let (tv, tv_token) = s.space("tv").await;

    assert_eq!(
        send(&s.app, file(&id, 0)).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Not in the other space, so not there.
    let r = send(&s.app, file(&id, 0).bearer(&tv_token)).await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::NOT_FOUND, "not_found".into())
    );
    let zip = || Req::get(format!("/api/v1/torrents/{id}/archive")).bearer(&tv_token);
    assert_eq!(send(&s.app, zip()).await.status, StatusCode::NOT_FOUND);

    // There too, and stopped: it has the files the two share, but not one it skipped.
    let mut req = add(&torrent(&files));
    req["filePriorities"] = serde_json::json!([4, 0]);
    let r = Req::post("/api/v1/torrents").bearer(&tv_token).json(&req);
    assert_eq!(send(&s.app, r).await.status, StatusCode::CREATED);
    let theirs = Key::new(tv, id.clone());
    s.core.pause(&theirs).await.unwrap();
    let r = send(&s.app, file(&id, 0).bearer(&tv_token)).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert!(r.body == files[0].1);
    let r = send(&s.app, file(&id, 1).bearer(&tv_token)).await;
    assert_eq!(r.code(), "file_skipped");
    assert!(send(&s.app, s.get(&id, 1)).await.body == files[1].1);
}

/// Taking a token away ends what is on its way out with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_token_ends_the_download() {
    let film = data(200 * PIECE, 1);
    let (s, id) = Server::with(&[("film.mkv", film.clone())]).await;
    let (_, token) = s.space("tv").await;
    let r = Req::post("/api/v1/torrents").bearer(&token);
    let r = r.json(&add(&torrent(&[("film.mkv", film.clone())])));
    assert_eq!(send(&s.app, r).await.status, StatusCode::CREATED);
    let request = file(&id, 0).bearer(&token).build();
    let answer = s.app.clone().oneshot(request).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let mut body = answer.into_body();
    assert!(body.frame().await.unwrap().is_ok());

    let auth = &s.auth.auth;
    let who = auth.authenticate_token(&token).unwrap().unwrap();
    let apitorrent_auth::Credential::Token { id: token_id, .. } = &who.credential else {
        panic!("a token");
    };
    let meta = ClientMeta::default();
    auth.revoke_token(&s.admin(), token_id, &meta).unwrap();
    let mut left = 0;
    let ended = loop {
        match body.frame().await {
            Some(Ok(f)) => left += f.into_data().unwrap().len(),
            other => break other,
        }
    };
    assert!(matches!(ended, Some(Err(_))), "an error, not an end");
    assert!(left < film.len() / 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renamed_or_moved_file_is_found() {
    let files = [("a.mp3", data(3 * PIECE, 1)), ("sub/b.bin", data(1000, 2))];
    let (s, id) = Server::with(&files).await;
    let r = s
        .post(
            &format!("/torrents/{id}/rename"),
            &serde_json::json!({ "from": "pack/a.mp3", "to": "pack/song.flac" }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "{:?}",
        String::from_utf8_lossy(&r.body)
    );
    let r = send(&s.app, s.get(&id, 0)).await;
    assert!(r.body == files[0].1);
    assert_eq!(header(&r, "content-type"), "audio/flac");
    assert!(header(&r, "content-disposition").contains("song.flac"));

    let to = s.root.path().join("elsewhere");
    std::fs::create_dir_all(&to).unwrap();
    let folder = to.to_str().unwrap();
    s.core.move_storage(&key(&id), folder).await.unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !to.join("pack/sub/b.bin").exists() {
        assert!(Instant::now() < until, "it moves");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(send(&s.app, s.get(&id, 1)).await.body == files[1].1);
}

/// A file that became a link to one of someone else's stays closed.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_out_of_the_folder_is_not_followed() {
    use std::os::unix::fs::symlink;
    let files = [("a.bin", data(3 * PIECE, 1)), ("b.bin", data(1000, 2))];
    let (s, id) = Server::with(&files).await;
    let secret = s.root.path().join("secret");
    std::fs::write(&secret, data(3 * PIECE, 7)).unwrap();
    let at = s.root.path().join("downloads/pack/a.bin");
    std::fs::remove_file(&at).unwrap();
    symlink(&secret, &at).unwrap();
    let r = send(&s.app, s.get(&id, 0)).await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::CONFLICT, "file_leads_outside".into())
    );
    assert!(send(&s.app, s.get(&id, 1)).await.body == files[1].1);
    // In a zip neither: it breaks off.
    let zip = Req::get(format!("/api/v1/torrents/{id}/archive")).bearer(&s.token);
    let answer = s.app.clone().oneshot(zip.build()).await.unwrap();
    assert!(answer.into_body().collect().await.is_err());
}

/// The zip holds exactly `expected`: names, and what is in them.
fn holds(bytes: &[u8], expected: &[(String, Vec<u8>)]) {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), expected.len());
    for (i, (name, data)) in expected.iter().enumerate() {
        let mut f = zip.by_index(i).unwrap();
        assert_eq!(f.name().unwrap(), *name);
        let mut got = Vec::new();
        f.read_to_end(&mut got).unwrap();
        assert!(got == *data, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_files_as_one_zip() {
    let files = [
        ("Disc 1/01 Ünï.flac", data(700_000, 1)),
        ("Disc 1/02.flac", data(262_140, 2)),
        ("Disc 2/empty.txt", Vec::new()),
        ("cover.jpg", data(65_535, 3)),
    ];
    let (s, id) = Server::with(&files).await;
    let zip =
        |query: &str| Req::get(format!("/api/v1/torrents/{id}/archive{query}")).bearer(&s.token);
    let named = |folder: &str, of: &[usize]| -> Vec<(String, Vec<u8>)> {
        of.iter()
            .map(|&i| (format!("{folder}{}", files[i].0), files[i].1.clone()))
            .collect()
    };

    let r = send(&s.app, zip("")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(header(&r, "content-length"), r.body.len().to_string());
    assert!(header(&r, "content-disposition").contains("filename=\"pack.zip\""));
    holds(&r.body, &named("pack/", &[0, 1, 2, 3]));

    // A folder is the zip's own.
    let r = send(&s.app, zip("?files=0-1")).await;
    assert!(header(&r, "content-disposition").contains("filename=\"Disc 1.zip\""));
    holds(&r.body, &named("", &[0, 1]));
    let r = send(&s.app, zip("?files=2,3")).await;
    holds(&r.body, &named("pack/", &[2, 3]));
    for (bad, code) in [
        ("?files=x", "invalid_request"),
        ("?files=9", "nothing_finished"),
    ] {
        assert_eq!(send(&s.app, zip(bad)).await.code(), code);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_has_finished_files_only() {
    let files = [("a.bin", data(4 * PIECE, 1)), ("b.bin", data(4 * PIECE, 2))];
    let s = Server::new().await;
    write(&s.root.path().join("downloads"), &files[..1]);
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let zip =
        |query: &str| Req::get(format!("/api/v1/torrents/{id}/archive{query}")).bearer(&s.token);
    let r = send(&s.app, zip("")).await;
    assert_eq!(r.status, StatusCode::OK);
    holds(&r.body, &[("pack/a.bin".to_owned(), files[0].1.clone())]);
    let r = send(&s.app, zip("?files=0-1")).await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::CONFLICT, "file_unfinished".into())
    );
    let r = send(&s.app, zip("?files=1")).await;
    assert_eq!(r.code(), "file_unfinished");
}
