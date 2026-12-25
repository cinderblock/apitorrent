//! End to end: the first-party `notifications` plugin, built with Bun, in the real plugin
//! host, over the real core and HTTP server. ntfy, Discord, and the webhook are one local
//! server that keeps what it gets; nothing leaves 127.0.0.1. The mail server there doesn't
//! offer encryption, so it gets no email: `apitorrent-plugins` tests sending one.
//!
//! Needs `bun` on the PATH.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_core::plugin_api::CorePluginApi;
use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_plugin_api::{PluginService, PluginStatus};
use apitorrent_plugins::{HostConfig, PluginHost};
use apitorrent_server::{AuthMode, ServerConfig, TrustedProxies, WebUi, router};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest};
use axum::http::{HeaderMap, StatusCode, Uri};
use base64::Engine as _;
use common::build_plugin;
use serde_json::{Value, json};

const NAME: &str = "Some.Release.mkv";
/// Each in a secret setting. None may come back out.
const SECRETS: [&str; 6] = [
    "a-topic-to-keep",
    "tk_0123456789",
    "discord-key",
    "hook-key",
    "hook-token",
    "mail-password",
];

#[derive(Debug, Clone)]
struct Got {
    path: String,
    authorization: Option<String>,
    body: Value,
}

type Inbox = Arc<Mutex<Vec<Got>>>;

/// The stand-in for all three services. Whatever `broken` is part of the path is refused.
async fn services(inbox: Inbox, broken: &'static str) -> SocketAddr {
    let app = axum::Router::new().fallback(
        move |uri: Uri, headers: HeaderMap, body: axum::Json<Value>| {
            let inbox = inbox.clone();
            async move {
                let path = uri.to_string();
                let status = if path.contains(broken) {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::OK
                };
                inbox.lock().unwrap().push(Got {
                    // An answer that repeats the request, which the plugin must not.
                    path: path.clone(),
                    authorization: headers
                        .get("authorization")
                        .map(|v| v.to_str().unwrap().to_owned()),
                    body: body.0,
                });
                (status, path)
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    addr
}

/// A mail server that only speaks plain text, and what it was told.
async fn plain_mail_server() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let heard = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let heard = heard.clone();
            tokio::spawn(async move {
                let (read, mut write) = s.split();
                let mut lines = BufReader::new(read).lines();
                let _ = write.write_all(b"220 mail.test ready\r\n").await;
                while let Ok(Some(line)) = lines.next_line().await {
                    heard.lock().unwrap().push(line);
                    let _ = write
                        .write_all(b"250-mail.test\r\n250 AUTH PLAIN\r\n")
                        .await;
                }
            });
        }
    });
    (addr, seen)
}

/// A request on its own connection; the status and the body.
async fn call(addr: SocketAddr, method: &str, path: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} /api/v1/plugins/notifications{path} HTTP/1.1\r\nHost: localhost\r\n\
         Connection: close\r\nContent-Length: 0\r\n\r\n"
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).await.unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").expect("a response head");
    (head[9..12].parse().unwrap(), body.to_owned())
}

/// What came in, once `ok` accepts it.
async fn got_when(inbox: &Inbox, ok: impl Fn(&[Got]) -> bool) -> Vec<Got> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let got = inbox.lock().unwrap().clone();
        if ok(&got) {
            return got;
        }
        assert!(tokio::time::Instant::now() < deadline, "only got {got:#?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_is_announced_to_every_service() {
    let root = tempfile::tempdir().unwrap();
    let bundle = build_plugin("notifications", &root.path().join("dist"));
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: root.path().join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let inbox = Inbox::default();
    let web = services(inbox.clone(), "discord-key").await;

    let host = PluginHost::start(
        HostConfig::new(root.path().join("data").join("plugins")),
        CorePluginApi::new(core.clone()),
    )
    .unwrap();
    host.install(bundle).await.unwrap();
    host.approve("notifications".into(), "1.4.0".into())
        .await
        .unwrap();
    let [topic, token, discord, hook, hook_token, password] = SECRETS;
    let (mail, mail_seen) = plain_mail_server().await;
    let settings = json!({
        "onAdded": true,
        "ntfyTopic": topic,
        "ntfyServer": format!("http://{web}"),
        "ntfyToken": token,
        "emailTo": "you@example.org",
        "emailServer": mail.to_string(),
        "emailSecurity": "STARTTLS",
        "emailUsername": "me@example.com",
        "emailPassword": password,
        "discordWebhookUrl": format!("http://{web}/api/webhooks/1/{discord}"),
        "webhookUrl": format!("http://{web}/in?key={hook}"),
        "webhookAuthorization": format!("Bearer {hook_token}"),
    });
    host.set_settings("notifications".into(), DEFAULT_SPACE, settings)
        .await
        .unwrap();
    host.set_enabled("notifications".into(), true)
        .await
        .unwrap();
    for _ in 0..200 {
        if host.get("notifications").unwrap().status == PluginStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        host.get("notifications").unwrap().status,
        PluginStatus::Running
    );

    let config = ServerConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        interfaces_in_settings: true,
        public_hosts: Vec::new(),
        base_paths: apitorrent_server::BasePaths::default(),
        web_ui: WebUi::None,
        auth: AuthMode::DisabledOnLoopback,
        trusted_proxies: TrustedProxies::default(),
        allow_insecure_lan: false,
        plugins: Some(Arc::new(host.clone()) as Arc<dyn PluginService>),
        updates: None,
        space_hosts: apitorrent_server::SpaceHosts::default(),
    };
    let api = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = api.local_addr().unwrap();
    let app = router(core.clone(), &config);
    tokio::spawn(async move {
        axum::serve(api, app.into_make_service_with_connect_info::<SocketAddr>()).await
    });

    // "Send a test": one to each, and how each went.
    let (status, body) = call(addr, "POST", "/test").await;
    assert_eq!(status, 200, "{body}");
    let report: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        report["results"],
        json!([
            { "name": "ntfy", "ok": true },
            {
                "name": "Email",
                "ok": false,
                "problem": format!(
                    "{mail}: the server doesn't offer STARTTLS, and email is never sent unencrypted"
                ),
            },
            {
                "name": "Discord",
                "ok": false,
                "problem": format!(
                    "{web} answered 404: nothing was found there. Check the address for typos, \
                     and that the webhook wasn't deleted"
                ),
            },
            { "name": "Webhook", "ok": true },
        ])
    );
    assert_eq!(std::mem::take(&mut *inbox.lock().unwrap()).len(), 3);

    // A torrent whose data is already there: added, then finished once it's checked.
    let data = vec![7u8; 40_000];
    std::fs::write(root.path().join("downloads").join(NAME), &data).unwrap();
    let torrent = TorrentBuilder::new(NAME, Version::Hybrid)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data))
        .build()
        .unwrap();
    let source = AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(torrent),
    };
    let id = core
        .add(DEFAULT_SPACE, AddTorrentRequest::new(source))
        .await
        .unwrap();

    let hooks = |got: &[Got]| -> Vec<Got> {
        let is_hook = |g: &&Got| g.path.starts_with("/in");
        got.iter().filter(is_hook).cloned().collect()
    };
    let ntfy = |got: &[Got]| -> Vec<Got> {
        let is_ntfy = |g: &&Got| g.path == "/";
        got.iter().filter(is_ntfy).cloned().collect()
    };
    let got = got_when(&inbox, |got| {
        let told = |g: &Got| g.body.to_string().to_lowercase().contains("finished");
        hooks(got).len() >= 2 && ntfy(got).iter().any(told)
    })
    .await;
    let events: Vec<_> = hooks(&got)
        .iter()
        .map(|g| g.body["event"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(events, ["added", "finished"]);
    let finished = &hooks(&got)[1];
    assert_eq!(finished.path, format!("/in?key={hook}"));
    assert_eq!(
        finished.authorization.as_deref(),
        Some(format!("Bearer {hook_token}").as_str())
    );
    assert_eq!(finished.body["torrent"]["id"], json!(id));
    assert_eq!(finished.body["torrent"]["name"], NAME);
    let first = &ntfy(&got)[0];
    assert_eq!(first.body["topic"], topic);
    assert!(first.body["message"].as_str().unwrap().contains(NAME));
    assert_eq!(
        first.authorization.as_deref(),
        Some(format!("Bearer {token}").as_str())
    );

    // Discord refused: it's in the log, and no secret is in the log, the settings or the
    // test's answer.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let logs = loop {
        let logs = call(addr, "GET", "/-/logs").await.1;
        if logs.contains("Discord: not delivered") {
            break logs;
        }
        assert!(tokio::time::Instant::now() < deadline, "{logs}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let (status, settings) = call(addr, "GET", "/-/settings").await;
    assert_eq!(status, 200);
    assert!(settings.contains("discordWebhookUrl"), "{settings}");
    for secret in SECRETS {
        for (what, text) in [("log", &logs), ("settings", &settings), ("test", &body)] {
            assert!(!text.contains(secret), "{secret} is in the {what}: {text}");
        }
    }
    let said = mail_seen.lock().unwrap().join("\n");
    assert!(
        !said.is_empty() && said.lines().all(|l| l == "EHLO [127.0.0.1]"),
        "{said}"
    );
    host.shutdown().await;
}
