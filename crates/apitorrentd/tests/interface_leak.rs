//! Keeping torrents on chosen network interfaces, proved on the wire: the real daemon in a
//! network namespace of its own, with an ordinary network and two VPNs. Each leads to a copy
//! of the same internet (trackers, a web seed, DNS, peers), so whatever leaves the wrong way
//! would work, and would be seen: everything the daemon sends is captured at the other end.
//!
//! With one VPN: it starts unbound, which shows that the capture catches every kind of traffic.
//! Then it is bound to the VPN, and nothing but the web UI's answers may reach the ordinary
//! network: not while the VPN works, not while it is down, without an address, or gone, and not when
//! the daemon starts without it. With two: both carry torrents, then one is a backup that
//! carries nothing until the other is gone, and nothing again once it is back. With spaces on
//! different VPNs: neither sends anything of the other's. With torrents on I2P: nothing about
//! them is on the ordinary network, whatever the I2P router does. With a proxy and an I2P router
//! elsewhere: each is reached the way it was given, and no other.
//!
//! It needs root, for the namespaces, and changes nothing outside them:
//!
//! ```sh
//! CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -E" \
//!     cargo test --test interface_leak -- --ignored --nocapture
//! ```
#![cfg(target_os = "linux")]

#[path = "interface_leak/i2p.rs"]
mod i2p;
#[path = "interface_leak/internet.rs"]
mod internet;
#[path = "interface_leak/namespace.rs"]
mod namespace;
#[path = "interface_leak/ways.rs"]
mod ways;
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

/// The daemon's address on the ordinary network, where its web UI is. A private one, like the
/// internet's: nothing is sent to addresses for documentation over WebRTC.
const HOME: &str = "10.55.0.2";
const HOME_MAC: &str = "02:00:00:00:00:0a";
const API: &str = "10.55.0.2:8742";

/// What a client sends, over the IP versions it uses for it here.
const EVERYTHING: &[(Kind, u8)] = &[
    (Kind::Dns, 4),
    (Kind::HttpTracker, 4),
    (Kind::HttpTracker, 6),
    (Kind::UdpTracker, 4),
    (Kind::WsTracker, 4),
    (Kind::WebSeed, 4),
    (Kind::WebSeed, 6),
    (Kind::PeerTcp, 4),
    (Kind::PeerTcp, 6),
    (Kind::PeerUtp, 4),
    (Kind::PeerUtp, 6),
    (Kind::PeerWebRtc, 4),
    (Kind::Dht, 4),
    (Kind::Dht, 6),
    (Kind::Lsd, 4),
    (Kind::NatPmp, 4),
    (Kind::Blocklist, 4),
];

/// What goes out on every interface in use, however few torrents there are.
const ON_EACH: &[(Kind, u8)] = &[
    (Kind::Dns, 4),
    (Kind::HttpTracker, 4),
    (Kind::HttpTracker, 6),
    (Kind::UdpTracker, 4),
    (Kind::WsTracker, 4),
    (Kind::Dht, 4),
    (Kind::Dht, 6),
];

/// What belongs to a torrent, and so to its space.
const OF_TORRENTS: &[Kind] = &[
    Kind::HttpTracker,
    Kind::UdpTracker,
    Kind::WsTracker,
    Kind::WebSeed,
    Kind::PeerTcp,
    Kind::PeerUtp,
    Kind::PeerWebRtc,
    Kind::Stun,
];

/// A VPN: a cable from the daemon's machine to a copy of the internet. Its route is worse
/// than the ordinary one, so only a bound socket takes it.
struct Vpn {
    device: &'static str,
    mac: &'static str,
    /// The far end's name, and both ends' addresses without the last number.
    far: &'static str,
    net4: &'static str,
    net6: &'static str,
    metric: u32,
}

const VPN: Vpn = Vpn {
    device: "vpn0",
    mac: "02:00:00:00:00:0b",
    far: "vpn1",
    net4: "10.66.0",
    net6: "2001:db8:2",
    metric: 200,
};
const SECOND: Vpn = Vpn {
    device: "tun0",
    mac: "02:00:00:00:00:0c",
    far: "tun1",
    net4: "10.77.0",
    net6: "2001:db8:3",
    metric: 300,
};

/// How long an interface no longer used may still tell trackers and peers so, with a margin.
const GOODBYE: Duration = Duration::from_secs(14);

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
    second: Namespace,
    on_clear: Capture,
    on_vpn: Capture,
    on_second: Capture,
    /// The ordinary one, the VPN's, and the second VPN's.
    internets: [Internet; 3],
    batches: Vec<Batch>,
    admin: Admin,
    /// Of the space `tv`, once there is one.
    tv_token: Option<String>,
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
    w.on_clear
        .assert_none(&[Kind::Stun], 9, "no STUN server is set");
    assert_eq!(w.internets[0].named(), [HOME.to_owned()].into());

    step("bound: everything goes through the VPN");
    w.set(|s| {
        s["networks"] = json!({ "interfaces": [{ "interface": "vpn0" }] });
        s["webrtc"]["stunServer"] = json!("stun.test");
    });
    w.wait_for_state("up");
    // Closing the old connections takes a few last packets on the old way.
    std::thread::sleep(Duration::from_secs(2));
    w.on_clear.forget();
    w.add(1);
    w.set(|s| s["blocklist"] = blocklist(1));
    w.on_vpn.wait_for(EVERYTHING);
    w.on_vpn.wait_for(&[(Kind::Stun, 4)]);
    w.wait_until_done(1);
    w.on_clear.assert_quiet("bound to the VPN");
    // Those it meets there aren't told of the ordinary address either.
    assert_eq!(w.internets[1].named(), ["10.66.0.2".to_owned()].into());

    step("peers reach the port through the VPN only");
    let port = w.stats()["peerPort"].as_u64().unwrap();
    let knock = move |to: &str| {
        let to = format!("{to}:{port}").parse().unwrap();
        move || std::net::TcpStream::connect_timeout(&to, Duration::from_secs(3)).is_ok()
    };
    w.clear.ip("route add 10.66.0.2 via 10.55.0.2");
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
        w.vpn_up(&VPN);
        w.wait_for_state("up");
        w.wait_until_done(n);
        w.on_clear.assert_quiet("after the VPN came back");
    }

    step("started without the VPN: nothing goes out from the first moment");
    w.stop_daemon();
    w.home.ip("link delete vpn0");
    w.on_clear.forget();
    w.start_daemon();
    assert_eq!(w.stats()["networks"][0]["state"], "missing");
    w.add(5);
    w.stay_quiet("started without the VPN");
    w.vpn_up(&VPN);
    w.wait_until_done(5);
    w.on_clear
        .assert_quiet("started without the VPN, then connected");

    step("unbound again: the capture still works");
    w.set(|s| s["networks"] = json!({ "interfaces": [] }));
    w.on_clear.wait_for(&[(Kind::Dht, 4), (Kind::Dht, 6)]);
    assert_eq!(w.stats()["networks"], json!([]));
}

#[test]
#[ignore = "makes network namespaces, which needs root"]
fn two_vpns_share_the_torrents_and_a_backup_waits() {
    let mut w = World::new();
    w.start_daemon();

    step("two main interfaces: both carry torrents, and nothing else does");
    w.set(|s| {
        s["networks"] = main_and("main");
        s["blocklist"] = blocklist(0);
    });
    w.wait_for_use([true, true]);
    std::thread::sleep(Duration::from_secs(2));
    w.on_clear.forget();
    w.add(0);
    w.on_vpn.wait_for(ON_EACH);
    w.on_second.wait_for(ON_EACH);
    w.wait_until_done(0);
    w.on_clear.assert_quiet("two VPNs");

    step("one of them a backup: it carries nothing");
    w.set(|s| s["networks"] = main_and("backup"));
    w.wait_for_use([true, false]);
    std::thread::sleep(GOODBYE);
    w.on_second.forget();
    w.add(1);
    w.wait_until_done(1);
    w.on_second.assert_quiet("a backup that isn't needed");

    step("the main one goes: the backup carries everything");
    w.home.ip("link set vpn0 down");
    w.wait_for_use([true, true]);
    w.add(2);
    w.on_second.wait_for(ON_EACH);
    w.wait_until_done(2);

    step("the main one returns: the backup is quiet again");
    w.on_vpn.forget();
    w.vpn_up(&VPN);
    w.wait_for_use([true, false]);
    std::thread::sleep(GOODBYE);
    w.on_second.forget();
    w.add(3);
    w.on_vpn.wait_for(ON_EACH);
    w.wait_until_done(3);
    w.on_second.assert_quiet("the main one is back");

    step("both go: torrents stop");
    w.home.ip("link set vpn0 down");
    w.home.ip("link set tun0 down");
    until("both to be down", || {
        w.stats()["networks"][1]["state"] == "off"
    });
    w.add(4);
    w.stay_quiet("both VPNs are down");
    w.vpn_up(&SECOND);
    w.wait_until_done(4);
    w.on_clear
        .assert_quiet("from two VPNs to a backup and back");
}

#[test]
#[ignore = "makes network namespaces, which needs root"]
fn spaces_keep_to_their_own_interfaces() {
    let mut w = World::new();
    w.start_daemon();
    w.set(|s| s["networks"] = json!({ "interfaces": [{ "interface": "vpn0" }] }));
    w.make_tv(&json!({ "own": { "interfaces": [{ "interface": "tun0" }] } }));
    std::thread::sleep(Duration::from_secs(2));

    step("a torrent of the server's VPN");
    w.on_clear.forget();
    w.on_second.forget();
    w.add(0);
    w.on_vpn.wait_for(ON_EACH);
    w.wait_until_done(0);
    w.on_second
        .assert_none(OF_TORRENTS, 0, "a torrent of another space");

    step("a torrent of the space's VPN");
    std::thread::sleep(Duration::from_secs(2));
    w.on_vpn.forget();
    w.add_in(Some("tv"), 1);
    w.on_second.wait_for(ON_EACH);
    w.wait_until_done_in(Some("tv"), 1);
    w.on_vpn
        .assert_none(OF_TORRENTS, 1, "a torrent of the space tv");

    step("the space's VPN goes: its torrents stop, the others go on");
    w.home.ip("link delete tun0");
    until("tun0 to be gone", || {
        let networks = &w.ask_ok(Some("tv"), "GET", "/stats", &Value::Null)["networks"];
        networks[0]["state"] == "missing"
    });
    w.on_vpn.forget();
    w.add_in(Some("tv"), 2);
    std::thread::sleep(Duration::from_secs(8));
    w.on_vpn
        .assert_none(OF_TORRENTS, 2, "a torrent of a space without its VPN");
    w.add(3);
    w.wait_until_done(3);

    step("started that way: still nothing of it goes out");
    w.stop_daemon();
    w.on_vpn.forget();
    w.start_daemon();
    std::thread::sleep(Duration::from_secs(8));
    w.on_vpn
        .assert_none(&[], 2, "started without the space's VPN");
    w.vpn_up(&SECOND);
    w.wait_until_done_in(Some("tv"), 2);
    w.on_vpn.assert_none(&[], 2, "the space's VPN came back");
    w.on_clear.assert_quiet("two spaces on two VPNs");
}

/// The system answers for a port that is closed, over the ordinary network, and quotes what it
/// got. So whatever closes a socket has to wait for what is still on its way to it.
#[test]
#[ignore = "makes network namespaces, which needs root"]
fn nothing_closes_while_answers_are_on_their_way() {
    const OF_PEERS: &[(Kind, u8)] = &[(Kind::PeerUtp, 4), (Kind::PeerWebRtc, 4)];
    let mut w = World::new();
    for internet in &w.internets {
        internet.answer_after(Duration::from_millis(700));
    }
    w.start_daemon();
    w.set(|s| s["networks"] = json!({ "interfaces": [{ "interface": "vpn0" }] }));
    w.make_tv(&json!({ "own": { "interfaces": [{ "interface": "tun0" }] } }));
    std::thread::sleep(Duration::from_secs(3));
    w.on_clear.forget();

    step("torrents are removed while names are looked up for them");
    w.add(0);
    w.on_vpn.wait_for_question(0);
    w.remove_all(None);
    std::thread::sleep(Duration::from_secs(3));
    w.on_clear.assert_quiet("torrents were removed");

    step("a space changes its interface meanwhile");
    w.add_in(Some("tv"), 1);
    w.on_second.wait_for_question(1);
    let request = json!({
        "name": "TV",
        "settings": {
            "maxActiveDownloads": 0,
            "networks": { "own": { "interfaces": [{ "interface": "vpn0" }] } },
        },
    });
    w.api("PUT", "/spaces/tv", &request);
    std::thread::sleep(Duration::from_secs(8));
    w.on_clear.assert_quiet("a space changed its interface");

    step("and is deleted, with everything in it");
    w.add_in(Some("tv"), 5);
    w.on_vpn.wait_for_question(5);
    w.remove_all(Some("tv"));
    w.api("DELETE", "/spaces/tv", &Value::Null);
    std::thread::sleep(Duration::from_secs(3));
    w.on_clear.assert_quiet("a space was deleted");

    step("the server does, in the middle of downloads");
    w.on_vpn.forget();
    w.add(2);
    w.on_vpn.wait_for(OF_PEERS);
    w.set(|s| s["networks"] = json!({ "interfaces": [{ "interface": "tun0" }] }));
    std::thread::sleep(Duration::from_secs(10));
    w.on_clear.assert_quiet("the server changed its interface");
    w.wait_until_done(2);

    step("the server stops in the middle of downloads");
    w.on_second.forget();
    w.add(3);
    w.on_second.wait_for(OF_PEERS);
    w.stop_daemon();
    std::thread::sleep(Duration::from_secs(10));
    w.on_clear
        .assert_quiet("the server stopped in the middle of downloads");

    step("and while names are looked up");
    w.start_daemon();
    w.wait_until_done(3);
    w.on_second.forget();
    w.add(4);
    w.on_second.wait_for_question(4);
    let since = Instant::now();
    w.stop_daemon();
    assert!(since.elapsed() < Duration::from_secs(4), "it took too long");
    std::thread::sleep(Duration::from_secs(3));
    w.on_clear.assert_quiet("the server stopped");
}

/// `vpn0`, and `tun0` as this.
fn main_and(second: &str) -> Value {
    json!({ "interfaces": [
        { "interface": "vpn0" },
        { "interface": "tun0", "backup": second == "backup" },
    ] })
}

fn step(what: &str) {
    eprintln!("== {what}");
}

fn blocklist(n: usize) -> Value {
    json!({ "enabled": true, "source": format!("http://list-{n}.test:8003/list"), "refreshHours": 0 })
}

impl World {
    fn new() -> Self {
        Self::with((0..6).map(Batch::new).collect())
    }

    fn with(batches: Vec<Batch>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Namespace::new();
        let clear = Namespace::new();
        let vpn = Namespace::new();
        let second = Namespace::new();
        home.mount_system(dir.path(), internet::DNS);

        home.link("clear0", HOME_MAC, &clear, "clear1");
        home.ip(&format!("address add {HOME}/24 dev clear0"));
        home.ip("address add 2001:db8:1::2/64 dev clear0 nodad");
        home.ip("link set clear0 up");
        home.ip("route add default via 10.55.0.1 dev clear0 metric 100");
        home.ip("route add default via 2001:db8:1::1 dev clear0 metric 100");
        clear.ip("address add 10.55.0.1/24 dev clear1");
        clear.ip("address add 2001:db8:1::1/64 dev clear1 nodad");
        clear.ip("link set clear1 up");

        let internets = [("clear", &clear), ("vpn", &vpn), ("second", &second)]
            .map(|(name, ns)| Internet::start(ns, &dir.path().join(name), &batches));
        let w = Self {
            admin: Admin::new(&dir.path().join("data")),
            tv_token: None,
            on_clear: Capture::start("ordinary", &clear, HOME_MAC),
            on_vpn: Capture::start("VPN", &vpn, VPN.mac),
            on_second: Capture::start("second VPN", &second, SECOND.mac),
            dir,
            home,
            clear,
            vpn,
            second,
            internets,
            batches,
            daemon: None,
        };
        w.vpn_up(&VPN);
        w.vpn_up(&SECOND);
        w
    }

    /// Connect a VPN, or whatever is missing of it.
    fn vpn_up(&self, vpn: &Vpn) {
        let Vpn {
            device,
            mac,
            far,
            net4,
            net6,
            metric,
        } = vpn;
        let home = &self.home;
        if !home.has_link(device) {
            let there = if *device == VPN.device {
                &self.vpn
            } else {
                &self.second
            };
            home.link(device, mac, there, far);
            there.ip(&format!("address add {net4}.1/24 dev {far}"));
            there.ip(&format!("address add {net6}::1/64 dev {far} nodad"));
            there.ip(&format!("link set {far} up"));
        }
        home.ip(&format!("link set {device} up"));
        home.ip(&format!("address replace {net4}.2/24 dev {device}"));
        home.ip(&format!("address replace {net6}::2/64 dev {device} nodad"));
        for gateway in [format!("{net4}.1"), format!("{net6}::1")] {
            home.ip(&format!(
                "route replace default via {gateway} dev {device} metric {metric}"
            ));
        }
    }

    /// Make the space `tv`, with these network interfaces.
    fn make_tv(&mut self, networks: &Value) {
        let request = json!({
            "slug": "tv",
            "name": "TV",
            "settings": { "maxActiveDownloads": 0, "networks": networks },
        });
        let space = self.api("POST", "/spaces", &request);
        self.tv_token = Some(self.admin.token(space["id"].as_i64().unwrap()));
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
    /// Returns the answer's head and body. `space`: the default one, or `tv`.
    fn ask(&self, space: Option<&str>, method: &str, path: &str, body: &Value) -> (String, String) {
        let (prefix, token) = match space {
            None => (String::new(), &self.admin.token),
            Some(slug) => (format!("/s/{slug}"), self.tv_token.as_ref().unwrap()),
        };
        let request = format!(
            "{method} {prefix}/api/v1{path} HTTP/1.1\r\nhost: {API}\r\nauthorization: Bearer {token}\r\n\
             content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.to_string().len(),
        );
        let answer = self.clear.run(move || internet::exchange(API, &request));
        let (head, body) = answer.split_once("\r\n\r\n").expect("an HTTP answer");
        (head.to_owned(), body.to_owned())
    }

    /// [`ask`](Self::ask) for something that must work.
    fn api(&self, method: &str, path: &str, body: &Value) -> Value {
        self.ask_ok(None, method, path, body)
    }

    fn ask_ok(&self, space: Option<&str>, method: &str, path: &str, body: &Value) -> Value {
        let (head, body) = self.ask(space, method, path, body);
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
            self.stats()["networks"][0]["state"] == state
        });
    }

    /// Wait until `vpn0` and `tun0` are in use or not.
    fn wait_for_use(&self, used: [bool; 2]) {
        until(&format!("the use {used:?}"), || {
            let stats = self.stats();
            [0, 1].map(|i| stats["networks"][i]["inUse"] == true) == used
        });
    }

    fn add(&self, batch: usize) {
        self.add_in(None, batch);
    }

    fn add_in(&self, space: Option<&str>, batch: usize) {
        for torrent in &self.batches[batch].torrents {
            let request = json!({
                "source": { "kind": "torrentFile", "data": torrent.base64() },
                "limits": { "downloadRate": 150_000 },
            });
            self.ask_ok(space, "POST", "/torrents", &request);
        }
    }

    /// Remove every torrent of a space, or of the server.
    fn remove_all(&self, space: Option<&str>) {
        let list = self.ask_ok(space, "GET", "/torrents", &Value::Null);
        for torrent in list.as_array().unwrap() {
            let path = format!("/torrents/{}", torrent["id"].as_str().unwrap());
            self.ask_ok(space, "DELETE", &path, &Value::Null);
        }
    }

    fn wait_until_done(&self, batch: usize) {
        self.wait_until_done_in(None, batch);
    }

    fn wait_until_done_in(&self, space: Option<&str>, batch: usize) {
        until(&format!("batch {batch} to download"), || {
            let list = self.ask_ok(space, "GET", "/torrents", &Value::Null);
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
            self.ask(
                None,
                "POST",
                "/port-check",
                &json!({ "service": "transmission" }),
            );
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

/// The admin, made before the daemon first starts.
struct Admin {
    auth: Auth,
    who: apitorrent_auth::Principal,
    /// In the default space.
    token: String,
}

impl Admin {
    fn new(data: &Path) -> Self {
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
        let password = "correct horse battery staple";
        let meta = ClientMeta::default();
        let session = auth
            .setup_with_password(&rx.recv().unwrap(), "admin", None, password, &meta)
            .unwrap();
        let who = auth.authenticate_session(&session.secret).unwrap().unwrap();
        let mut admin = Self {
            auth,
            who,
            token: String::new(),
        };
        admin.token = admin.token(apitorrent_types::spaces::DEFAULT_SPACE);
        admin
    }

    /// A new API token for a space.
    fn token(&self, space: apitorrent_types::spaces::SpaceId) -> String {
        let request = CreateTokenRequest {
            name: "test".into(),
            scope: TokenScope::Full,
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        let made = self
            .auth
            .create_token_in(&self.who, space, &request, &ClientMeta::default());
        made.unwrap().token
    }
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
