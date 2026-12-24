//! End to end: the first-party `sabnzbd-api` plugin, built with Bun, in the real plugin host,
//! over the real core, auth database and HTTP server, spoken to the way Sonarr speaks to `SABnzbd`.
//! The post comes from a news server this test makes.
//!
//! Needs `bun` on the PATH. Everything listens on 127.0.0.1.

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_auth::{
    Auth, AuthConfig, ClientMeta, CreateTokenRequest, PasswordCost, PasswordMode, SetupToken,
    TokenPurpose, TokenScope,
};
use apitorrent_core::plugin_api::CorePluginApi;
use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_plugin_api::{PluginService, PluginStatus};
use apitorrent_plugins::{HostConfig, PluginHost};
use apitorrent_server::{
    AuthMode, ServerConfig, TrustedProxies, WebUi, plugin_credentials, router,
};
use apitorrent_types::usenet::SaveNewsServer;
use apitorrent_usenet::fake::{self, FakeServer, Options};
use common::{Resp, build_plugin, http};
use serde_json::{Value, json};

const PLUGIN: &str = "sabnzbd-api";

/// An admin's full token, and one that may only read.
fn tokens(root: &Path) -> (Auth, String, String) {
    let setup = Arc::new(Mutex::new(String::new()));
    let seen = setup.clone();
    let mut ac = AuthConfig::new(root.join("data").join("auth.db"));
    ac.password_mode = PasswordMode::Fallback;
    ac.password_cost = PasswordCost {
        memory_kib: 256,
        iterations: 1,
        parallelism: 1,
    };
    ac.on_setup_token = Some(Arc::new(move |t: &SetupToken| {
        seen.lock().unwrap().clone_from(&t.token);
    }));
    let auth = Auth::open(ac).unwrap();
    let meta = ClientMeta::default();
    let password = "correct horse battery staple";
    let secret = setup.lock().unwrap().clone();
    let session = auth
        .setup_with_password(&secret, "admin", None, password, &meta)
        .unwrap();
    let admin = auth.authenticate_session(&session.secret).unwrap().unwrap();
    let token = |scope| {
        let request = CreateTokenRequest {
            name: format!("{scope:?}"),
            scope,
            purpose: TokenPurpose::Api,
            expires_in_days: None,
        };
        auth.create_token(&admin, &request, &meta).unwrap().token
    };
    let (full, read) = (token(TokenScope::Full), token(TokenScope::Read));
    (auth, full, read)
}

/// The server, with the plugin approved and running.
struct Server {
    address: SocketAddr,
    _host: PluginHost,
}

impl Server {
    async fn start(root: &Path, core: &Core, auth: Auth) -> Self {
        let bundle = build_plugin(PLUGIN, &root.join("dist"));
        let mode = AuthMode::Enabled(auth);
        let mut hc = HostConfig::new(root.join("data").join("plugins"));
        hc.credentials = plugin_credentials(&mode);
        let host = PluginHost::start(hc, CorePluginApi::new(core.clone())).unwrap();
        let pending = host.install(bundle).await.unwrap().plugin.pending.unwrap();
        host.approve(PLUGIN.into(), pending.manifest.version)
            .await
            .unwrap();
        host.set_enabled(PLUGIN.into(), true).await.unwrap();
        for _ in 0..200 {
            if host.get(PLUGIN).unwrap().status == PluginStatus::Running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(host.get(PLUGIN).unwrap().status, PluginStatus::Running);

        let config = ServerConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            interfaces_in_settings: true,
            public_hosts: Vec::new(),
            base_paths: apitorrent_server::BasePaths::default(),
            web_ui: WebUi::None,
            auth: mode,
            trusted_proxies: TrustedProxies::default(),
            allow_insecure_lan: false,
            plugins: Some(Arc::new(host.clone()) as Arc<dyn PluginService>),
            updates: None,
            space_hosts: apitorrent_server::SpaceHosts::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = router(core.clone(), &config);
        tokio::spawn(async move {
            let app = app.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, app).await
        });
        Self {
            address,
            _host: host,
        }
    }

    async fn ask(&self, token: &str, query: &str) -> Value {
        let path = format!("/api/v1/plugins/{PLUGIN}/api?{query}&apikey={token}&output=json");
        ok(&http(self.address, "GET", &path, &[], b"").await)
    }

    /// Add an NZB file the way Sonarr's `HttpFormData` writes it.
    async fn add(&self, token: &str, file: &str, nzb: &str) -> Value {
        let boundary = "----------------------------8dd1f6a2b3c4d5e";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"; filename=\"{file}\"\r\n\
             Content-Type: application/x-nzb\r\n\r\n{nzb}\r\n--{boundary}--\r\n"
        );
        let form = format!("multipart/form-data; boundary={boundary}");
        let path = format!(
            "/api/v1/plugins/{PLUGIN}/api?mode=addfile&cat=tv&priority=0&apikey={token}&output=json"
        );
        let headers = [("content-type", form.as_str())];
        ok(&http(self.address, "POST", &path, &headers, body.as_bytes()).await)
    }

    /// The only download in the history, once it got to `status`.
    async fn ended(&self, token: &str, status: &str) -> Value {
        let mut last = Value::Null;
        for _ in 0..300 {
            let query = "mode=history&start=0&limit=60&category=tv";
            // It isn't there while it is still in the queue.
            last = self.ask(token, query).await["history"]["slots"]
                .get_mut(0)
                .map(Value::take)
                .unwrap_or_default();
            if last["status"] == status {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it never got to {status}: {last}");
    }
}

/// `SABnzbd` answers errors with status 200, too.
fn ok(r: &Resp) -> Value {
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sonarr_talks_to_apitorrent_as_if_it_were_sabnzbd() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: downloads.clone(),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let (auth, full, read) = tokens(root.path());
    let server = Server::start(root.path(), &core, auth).await;

    // Testing the connection.
    let version = server.ask(&full, "mode=version").await;
    assert_eq!(version["version"], "4.5.5");
    let wrong = server.ask("wrong", "mode=get_config").await;
    assert_eq!(wrong["error"], "API Key Incorrect");
    let config = server.ask(&full, "mode=get_config").await["config"].take();
    let dir = config["misc"]["complete_dir"].as_str().unwrap();
    assert_eq!(Path::new(dir), downloads);
    let categories = config["categories"].as_array().unwrap();
    assert!(categories.iter().any(|c| c["name"] == "tv"), "{config}");

    // Without a news server there is nowhere to download from, and it says so.
    let film: Vec<u8> = (0..50_000u32).flat_map(u32::to_le_bytes).collect();
    let post = fake::post(&[("film.bin", &film), ("film.nfo", b"hello")], 2000);
    let refused = server.add(&full, "Show.S01E02.nzb", &post.xml).await;
    assert_eq!(refused["status"], false, "{refused}");
    let news = FakeServer::start(Options::default()).await;
    news.add(&post);
    let at = news.server();
    core.add_news_server(SaveNewsServer {
        host: at.host,
        port: at.port,
        tls: false,
        ..SaveNewsServer::default()
    })
    .await
    .unwrap();

    // A token that may only read watches.
    let refused = server.add(&read, "Show.S01E02.nzb", &post.xml).await;
    assert_eq!(
        refused["error"],
        "This apitorrent API token is read-only. Use one that can manage downloads"
    );
    let queue = server.ask(&read, "mode=queue&start=0&limit=0").await;
    assert_eq!(queue["queue"]["slots"], json!([]));
    assert!(queue["queue"]["diskspace1"].as_str() > Some("0.00"));

    // Grab, wait, and import.
    let added = server.add(&full, "Show.S01E02.nzb", &post.xml).await;
    assert_eq!(added["status"], true, "{added}");
    let id = added["nzo_ids"][0].as_str().unwrap();
    let done = server.ended(&full, "Completed").await;
    assert_eq!(done["nzo_id"], id);
    assert_eq!(done["name"], "Show.S01E02");
    let storage = Path::new(done["storage"].as_str().unwrap());
    assert_eq!(storage, downloads.join("Show.S01E02"));
    assert!(std::fs::read(storage.join("film.bin")).unwrap() == film);

    // Once imported it leaves the list, and the files are Sonarr's to delete.
    let delete = |id: &str| format!("mode=history&name=delete&del_files=1&value={id}&archive=1");
    assert_eq!(server.ask(&full, &delete(id)).await["status"], true);
    assert!(core.downloads(None).is_empty());
    assert!(storage.join("film.bin").exists());

    // A release that isn't all there fails, so that Sonarr looks for another, and leaves nothing.
    let gone = fake::post(&[("other.bin", &film)], 3000);
    let added = server.add(&full, "Show.S01E03.nzb", &gone.xml).await;
    let id = added["nzo_ids"][0].as_str().unwrap();
    let failed = server.ended(&full, "Failed").await;
    assert_ne!(failed["fail_message"], "", "{failed}");
    assert_eq!(server.ask(&full, &delete(id)).await["status"], true);
    assert!(!downloads.join("Show.S01E03").exists());
    core.shutdown().await.unwrap();
}
