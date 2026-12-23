//! A server with torrents whose files are looked into, and a seeder for it to download from.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use base64::Engine as _;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, Principal, TokenScope};
use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentState;
use apitorrent_types::links::CreatedLink;
use apitorrent_types::spaces::DEFAULT_SPACE;

use super::{AuthFixture, PASSWORD, Req, Resp, app, send};

pub const PIECE: usize = 64 * 1024;

pub fn data(len: usize, seed: u64) -> Vec<u8> {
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

/// How long a reader waits for something new, so that a test needn't wait long for its end.
const PATIENCE: Duration = Duration::from_secs(2);

pub fn session(reader_patience: Duration) -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        reader_patience,
        ..SessionConfig::default()
    }
}

pub async fn start(root: &Path) -> Core {
    start_with(root, PATIENCE).await
}

pub async fn start_with(root: &Path, reader_patience: Duration) -> Core {
    Core::start(CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: session(reader_patience),
    })
    .await
    .unwrap()
}

/// A v1 torrent of `files` in the folder `pack`; a file's number is its place here.
pub fn torrent(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut b = TorrentBuilder::new("pack", Version::V1).piece_length(PIECE as u64);
    for (path, bytes) in files {
        let path: Vec<&str> = path.split('/').collect();
        b = b.file(FileSource::from_bytes(&path, bytes.clone()));
    }
    b.build().unwrap()
}

pub fn write(folder: &Path, files: &[(&str, Vec<u8>)]) {
    for (path, bytes) in files {
        let at = folder.join("pack").join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
}

pub fn add(bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "source": {
            "kind": "torrentFile",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        },
    })
}

pub async fn wait_for(core: &Core, key: &Key, state: TorrentState) {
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

pub struct Server {
    pub root: tempfile::TempDir,
    pub core: Core,
    pub auth: AuthFixture,
    pub app: axum::Router,
    pub token: String,
}

impl Server {
    pub async fn new() -> Self {
        Self::patient(PATIENCE).await
    }

    /// One whose readers wait this long for something new.
    pub async fn patient(patience: Duration) -> Self {
        let root = tempfile::tempdir().unwrap();
        let core = start_with(root.path(), patience).await;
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
    pub async fn with(files: &[(&str, Vec<u8>)]) -> (Self, String) {
        let s = Self::new().await;
        write(&s.root.path().join("downloads"), files);
        let id = s.add(&torrent(files), &s.token).await;
        wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
        (s, id)
    }

    pub async fn add(&self, bytes: &[u8], token: &str) -> String {
        let r = Req::post("/api/v1/torrents")
            .bearer(token)
            .json(&add(bytes));
        let r = send(&self.app, r).await;
        assert_eq!(r.status, StatusCode::CREATED);
        r.json()["id"].as_str().unwrap().to_owned()
    }

    pub async fn post(&self, path: &str, body: &serde_json::Value) -> Resp {
        let r = Req::post(format!("/api/v1{path}")).bearer(&self.token);
        send(&self.app, r.json(body)).await
    }

    pub async fn put(&self, path: &str, body: &serde_json::Value) {
        let r = Req::new("PUT", format!("/api/v1{path}")).bearer(&self.token);
        let r = send(&self.app, r.json(body)).await;
        assert!(r.status.is_success(), "{path}: {:?}", r.json());
    }

    pub fn get(&self, id: &str, index: usize) -> Req {
        file(id, index).bearer(&self.token)
    }

    pub async fn part(&self, id: &str, index: usize, range: &str) -> Resp {
        send(&self.app, self.get(id, index).header("range", range)).await
    }

    /// A second space, and a token in it.
    pub async fn space(&self, slug: &str) -> (i64, String) {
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
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        let meta = ClientMeta::default();
        let auth = &self.auth.auth;
        let token = auth.create_token_in(&self.admin(), space, &req, &meta);
        (space, token.unwrap().token)
    }

    /// The admin, signed in with a password.
    pub fn admin(&self) -> Principal {
        let auth = &self.auth.auth;
        let meta = ClientMeta::default();
        let s = auth.password_login("admin", PASSWORD, &meta, None).unwrap();
        auth.authenticate_session(&s.secret).unwrap().unwrap()
    }
}

pub fn key(id: &str) -> Key {
    Key::new(DEFAULT_SPACE, id.to_owned())
}

pub fn file(id: &str, index: usize) -> Req {
    Req::get(format!("/api/v1/torrents/{id}/files/{index}/content"))
}

pub fn header<'a>(r: &'a Resp, name: &str) -> &'a str {
    r.headers.get(name).map_or("", |v| v.to_str().unwrap())
}

/// Seeds `files` at `rate` bytes a second to whoever it is told to connect to.
pub async fn seeder(
    files: &[(&str, Vec<u8>)],
    rate: u64,
) -> (Session, TorrentHandle, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    let session = Session::start(session(PATIENCE)).await.unwrap();
    session.set_rate_limits(0, rate);
    let t = Arc::new(Torrent::from_bytes(&torrent(files)).unwrap());
    let seed = session.add_torrent(AddTorrent::new(t, dir.path())).unwrap();
    seed.wait_finished().await;
    (session, seed, dir)
}

/// Have `s` download `film` (file 0) at 4 MiB/s.
pub async fn downloading(
    s: &Server,
    film: &[u8],
) -> (String, (Session, TorrentHandle, tempfile::TempDir)) {
    let files = [("film.mkv", film.to_vec()), ("z.txt", data(1000, 9))];
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    let seeder = seeder(&files, 4 * 1024 * 1024).await;
    let us: std::net::SocketAddr = format!("127.0.0.1:{}", s.core.peer_port()).parse().unwrap();
    seeder.1.add_peers(vec![us]).await;
    (id, seeder)
}

pub fn pieces_here(s: &Server, id: &str) -> u32 {
    s.core.store().get(&key(id)).unwrap().pieces_have
}

impl Server {
    pub async fn link(&self, token: &str, body: serde_json::Value) -> CreatedLink {
        let r = Req::post("/api/v1/links").bearer(token).json(&body);
        let r = send(&self.app, r).await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());
        r.typed()
    }

    pub async fn delete(&self, token: &str, path: &str) -> StatusCode {
        let r = Req::new("DELETE", format!("/api/v1{path}")).bearer(token);
        send(&self.app, r).await.status
    }
}
