//! Binding to a network interface, proved on the wire: the real daemon in a network namespace
//! of its own, with an ordinary network and a VPN. Both lead to a copy of the same internet
//! (trackers, a web seed, DNS, peers), so whatever leaves the wrong way would work, and would
//! be seen: everything the daemon sends to the ordinary network is captured there.
//!
//! It starts unbound, which shows that the capture catches every kind of traffic. Then it is
//! bound to the VPN, and nothing but the web UI's answers may reach the ordinary network:
//! not while the VPN works, not while it is down, without an address, or gone, and not when
//! the daemon starts without it.
//!
//! It needs root, for the namespaces, and changes nothing outside them:
//!
//! ```sh
//! CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -E" \
//!     cargo test --test interface_leak -- --ignored --nocapture
//! ```
#![cfg(target_os = "linux")]

#[path = "interface_leak/internet.rs"]
mod internet;
#[path = "interface_leak/namespace.rs"]
mod namespace;
#[path = "interface_leak/wire.rs"]
mod wire;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apitorrent_auth::{Auth, AuthConfig, ClientMeta, CreateTokenRequest, PasswordMode, TokenScope};
use serde_json::{Value, json};

use internet::{Batch, Internet};
use namespace::Namespace;
use wire::{Capture, Kind};

/// The daemon's address on the ordinary network, where its web UI is.
const HOME: &str = "198.51.100.2";
const HOME_MAC: &str = "02:00:00:00:00:0a";
const VPN_MAC: &str = "02:00:00:00:00:0b";
const API: &str = "198.51.100.2:8742";

/// What a client sends, over the IP versions it uses for it here.
const EVERYTHING: &[(Kind, u8)] = &[
    (Kind::Dns, 4),
    (Kind::HttpTracker, 4),
    (Kind::HttpTracker, 6),
    (Kind::UdpTracker, 4),
    (Kind::WebSeed, 4),
    (Kind::WebSeed, 6),
    (Kind::PeerTcp, 4),
    (Kind::PeerTcp, 6),
    (Kind::PeerUtp, 4),
    (Kind::PeerUtp, 6),
    (Kind::Dht, 4),
    (Kind::Dht, 6),
    (Kind::Lsd, 4),
    (Kind::NatPmp, 4),
    (Kind::Blocklist, 4),
];

/// How the VPN can fail, the state the API gives for it, and the commands that do it.
const CUTS: &[(&str, &[&str])] = &[
    ("off", &["link set vpn0 down"]),
    ("noAddress", &["address flush dev vpn0"]),
    ("missing", &["link delete vpn0"]),
];

struct World {
    dir: tempfile::TempDir,
    /// The daemon's machine.
    home: Namespace,
    /// Beyond the ordinary network, and beyond the VPN.
    clear: Namespace,
    vpn: Namespace,
    on_clear: Capture,
    on_vpn: Capture,
    _internets: [Internet; 2],
    batches: Vec<Batch>,
    token: String,
    daemon: Option<Child>,
}

#[test]
#[ignore = "makes network namespaces, which needs root"]
fn a_bound_daemon_sends_nothing_any_other_way() {
    let mut w = World::new();

    step("unbound: everything goes out the ordinary way, and the capture sees it");
    w.start_daemon();
    w.add(0);
    w.set(|s| {
        s["blocklist"] = blocklist(0);
    });
    w.on_clear.wait_for(EVERYTHING);
    w.on_clear.wait_for(&[(Kind::Ssdp, 4)]);
    w.on_vpn.assert_quiet("nothing is bound yet");

    step("bound: everything goes through the VPN");
    w.set(|s| s["bind"] = json!({ "interface": "vpn0", "dns": [] }));
    w.wait_for_state("up");
    // Closing the old connections takes a few last packets on the old way.
    std::thread::sleep(Duration::from_secs(2));
    w.on_clear.forget();
    w.add(1);
    w.set(|s| s["blocklist"] = blocklist(1));
    w.on_vpn.wait_for(EVERYTHING);
    w.wait_until_done(1);
    w.on_clear.assert_quiet("bound to the VPN");

    step("peers reach the port through the VPN only");
    let port = w.stats()["peerPort"].as_u64().unwrap();
    let knock = move |to: &str| {
        let to = format!("{to}:{port}").parse().unwrap();
        move || std::net::TcpStream::connect_timeout(&to, Duration::from_secs(3)).is_ok()
    };
    w.clear.ip("route add 10.66.0.2 via 198.51.100.2");
    assert!(w.vpn.run(knock("10.66.0.2")), "peers can't connect in");
    assert!(!w.clear.run(knock(HOME)), "open on the ordinary address");
    assert!(
        !w.clear.run(knock("10.66.0.2")),
        "the VPN's address is open from the ordinary network"
    );
    w.clear.ip("route delete 10.66.0.2");

    for (n, (state, cut)) in (2..).zip(CUTS) {
        step(&format!("the VPN goes ({state}): torrents stop"));
        w.on_clear.forget();
        for command in *cut {
            w.home.ip(command);
        }
        w.wait_for_state(state);
        w.add(n);
        w.stay_quiet(state);
        step("it comes back: they go on");
        w.vpn_up();
        w.wait_for_state("up");
        w.wait_until_done(n);
        w.on_clear.assert_quiet("after the VPN came back");
    }

    step("started without the VPN: nothing goes out from the first moment");
    w.stop_daemon();
    w.home.ip("link delete vpn0");
    w.on_clear.forget();
    w.start_daemon();
    assert_eq!(w.stats()["network"]["state"], "missing");
    w.add(5);
    w.stay_quiet("started without the VPN");
    w.vpn_up();
    w.wait_until_done(5);
    w.on_clear
        .assert_quiet("started without the VPN, then connected");

    step("unbound again: the capture still works");
    w.set(|s| s["bind"] = json!({ "interface": "", "dns": [] }));
    w.on_clear.wait_for(&[(Kind::Dht, 4), (Kind::Dht, 6)]);
    assert_eq!(w.stats()["network"], Value::Null);
}

fn step(what: &str) {
    eprintln!("== {what}");
}

fn blocklist(n: usize) -> Value {
    json!({ "enabled": true, "source": format!("http://list-{n}.test:8003/list"), "refreshHours": 0 })
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Namespace::new();
        let clear = Namespace::new();
        let vpn = Namespace::new();
        home.mount_system(dir.path(), internet::DNS);

        home.link("clear0", HOME_MAC, &clear, "clear1");
        home.ip(&format!("address add {HOME}/24 dev clear0"));
        home.ip("address add 2001:db8:1::2/64 dev clear0 nodad");
        home.ip("link set clear0 up");
        home.ip("route add default via 198.51.100.1 dev clear0 metric 100");
        home.ip("route add default via 2001:db8:1::1 dev clear0 metric 100");
        clear.ip("address add 198.51.100.1/24 dev clear1");
        clear.ip("address add 2001:db8:1::1/64 dev clear1 nodad");
        clear.ip("link set clear1 up");

        let batches: Vec<Batch> = (0..6).map(Batch::new).collect();
        let internets = [("clear", &clear), ("vpn", &vpn)]
            .map(|(name, ns)| Internet::start(ns, &dir.path().join(name), &batches));
        let w = Self {
            token: make_admin(&dir.path().join("data")),
            on_clear: Capture::start("ordinary", &clear, HOME_MAC),
            on_vpn: Capture::start("VPN", &vpn, VPN_MAC),
            dir,
            home,
            clear,
            vpn,
            _internets: internets,
            batches,
            daemon: None,
        };
        w.vpn_up();
        w
    }

    /// Connect the VPN, or whatever is missing of it. Its route is the worse one, so only a
    /// bound socket takes it.
    fn vpn_up(&self) {
        if !self.home.has_link("vpn0") {
            self.home.link("vpn0", VPN_MAC, &self.vpn, "vpn1");
            self.vpn.ip("address add 10.66.0.1/24 dev vpn1");
            self.vpn.ip("address add 2001:db8:2::1/64 dev vpn1 nodad");
            self.vpn.ip("link set vpn1 up");
        }
        let home = &self.home;
        home.ip("link set vpn0 up");
        home.ip("address replace 10.66.0.2/24 dev vpn0");
        home.ip("address replace 2001:db8:2::2/64 dev vpn0 nodad");
        home.ip("route replace default via 10.66.0.1 dev vpn0 metric 200");
        home.ip("route replace default via 2001:db8:2::1 dev vpn0 metric 200");
    }

    fn start_daemon(&mut self) {
        let log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.log())
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_apitorrentd"));
        command
            .arg("--data-dir")
            .arg(self.dir.path().join("data"))
            .arg("--download-dir")
            .arg(self.dir.path().join("downloads"))
            .args(["--api", API, "--allow-insecure-lan", "--public-host", HOME])
            // Deliberately not bound (see the docs), so it would be seen.
            .arg("--no-update-check")
            .env("RUST_LOG", "info")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        self.daemon = Some(self.home.run(move || command.spawn().unwrap()));
        let api = API.parse().unwrap();
        let up = move || std::net::TcpStream::connect_timeout(&api, Duration::from_secs(1)).is_ok();
        until("the daemon to start", || self.clear.run(up));
    }

    fn stop_daemon(&mut self) {
        let mut child = self.daemon.take().unwrap();
        let pid = child.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        child.wait().unwrap();
    }

    fn log(&self) -> PathBuf {
        self.dir.path().join("log")
    }

    /// Ask the API, from the ordinary network: the web UI stays there whatever the VPN does.
    /// Returns the answer's head and body.
    fn ask(&self, method: &str, path: &str, body: &Value) -> (String, String) {
        let request = format!(
            "{method} /api/v1{path} HTTP/1.1\r\nhost: {API}\r\nauthorization: Bearer {}\r\n\
             content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            self.token,
            body.to_string().len(),
        );
        let answer = self.clear.run(move || internet::exchange(API, &request));
        let (head, body) = answer.split_once("\r\n\r\n").expect("an HTTP answer");
        (head.to_owned(), body.to_owned())
    }

    /// [`ask`](Self::ask) for something that must work.
    fn api(&self, method: &str, path: &str, body: &Value) -> Value {
        let (head, body) = self.ask(method, path, body);
        assert!(
            head.starts_with("HTTP/1.1 2"),
            "{method} {path}: {head}\n{body}"
        );
        serde_json::from_str(&body).unwrap_or(Value::Null)
    }

    fn stats(&self) -> Value {
        self.api("GET", "/stats", &Value::Null)
    }

    fn set(&self, change: impl FnOnce(&mut Value)) {
        let mut settings = self.api("GET", "/settings", &Value::Null);
        settings["queue"]["maxActiveDownloads"] = json!(0);
        change(&mut settings);
        self.api("PUT", "/settings", &settings);
    }

    fn wait_for_state(&self, state: &str) {
        until(&format!("the state {state}"), || {
            self.stats()["network"]["state"] == state
        });
    }

    fn add(&self, batch: usize) {
        for torrent in &self.batches[batch].torrents {
            let request = json!({
                "source": { "kind": "torrentFile", "data": torrent.base64() },
                "limits": { "downloadRate": 150_000 },
            });
            self.api("POST", "/torrents", &request);
        }
    }

    fn wait_until_done(&self, batch: usize) {
        until(&format!("batch {batch} to download"), || {
            let list = self.api("GET", "/torrents", &Value::Null);
            self.batches[batch].torrents.iter().all(|t| {
                let mut all = list.as_array().unwrap().iter();
                all.any(|l| l["name"] == *t.name && l["state"] == "seeding")
            })
        });
    }

    /// Ask for traffic for a while, with nothing to carry it.
    fn stay_quiet(&self, why: &str) {
        let list = self.api("GET", "/torrents", &Value::Null);
        let ids: Vec<&Value> = list.as_array().unwrap().iter().map(|t| &t["id"]).collect();
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            self.api("POST", "/torrents/announce", &json!({ "ids": ids }));
            self.api("POST", "/blocklist/refresh", &Value::Null);
            // Refused, or fails.
            self.ask("POST", "/port-check", &json!({ "service": "transmission" }));
            std::thread::sleep(Duration::from_secs(1));
        }
        self.on_clear.assert_quiet(why);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.log()).unwrap_or_default();
            let lines: Vec<&str> = log.lines().collect();
            let last = &lines[lines.len().saturating_sub(120)..];
            eprintln!("the daemon's last words:\n{}", last.join("\n"));
        }
    }
}

/// An admin's API token, made before the daemon first starts.
fn make_admin(data: &Path) -> String {
    std::fs::create_dir_all(data).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut config = AuthConfig::new(data.join("auth.db"));
    config.password_mode = PasswordMode::Fallback;
    config.on_setup_token = Some(std::sync::Arc::new(
        move |t: &apitorrent_auth::SetupToken| {
            let _ = tx.send(t.token.clone());
        },
    ));
    let auth = Auth::open(config).unwrap();
    let meta = ClientMeta::default();
    let password = "correct horse battery staple";
    let session = auth
        .setup_with_password(&rx.recv().unwrap(), "admin", None, password, &meta)
        .unwrap();
    let admin = auth.authenticate_session(&session.secret).unwrap().unwrap();
    let request = CreateTokenRequest {
        name: "test".into(),
        scope: TokenScope::Full,
        expires_in_days: None,
    };
    auth.create_token(&admin, &request, &meta).unwrap().token
}

/// Poll until `ok`, or fail after a generous while.
fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(90);
    while !ok() {
        assert!(Instant::now() < end, "still waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn names(kinds: &BTreeSet<(Kind, u8)>) -> String {
    let all: Vec<String> = kinds.iter().map(|(k, v)| format!("{k:?}/IPv{v}")).collect();
    all.join(", ")
}
