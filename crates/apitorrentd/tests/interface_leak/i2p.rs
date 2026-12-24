//! Torrents that are only on I2P, in a daemon that uses the ordinary network for others. They
//! list trackers and web seeds there too, which have everything: whatever strays would work, and
//! would be seen.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::{AddTorrent, I2pConfig, I2pTunnels, Session, SessionConfig, Via, Way};
use apitorrent_i2p::testing::{TestRouter, TestTracker};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use super::internet::Batch;
use super::wire::Kind;
use super::{EVERYTHING, OF_TORRENTS, World, step, until};

/// The daemon's torrents that are only on I2P, by batch.
const HIDDEN: [usize; 2] = [0, 1];
const ORDINARY: usize = 2;

/// I2P: a router on the daemon's machine, and beyond it a tracker and a peer that has
/// everything.
struct I2p {
    router: Arc<TestRouter>,
    tracker: TestTracker,
    _peer: Session,
    runtime: Arc<Runtime>,
}

impl I2p {
    fn start(w: &World, dir: &Path) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let mut torrents = Vec::new();
        for t in HIDDEN.iter().flat_map(|&b| &w.batches[b].torrents) {
            std::fs::write(dir.join(&t.name), t.data()).unwrap();
            torrents.push(Arc::new(t.torrent()));
        }
        let dir = dir.to_owned();
        w.home.run(move || {
            // Its threads live in the daemon's network, like the router would.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (router, tracker, peer) = runtime.block_on(async {
                let router = TestRouter::start().await.unwrap();
                let tracker = TestTracker::start(&router, "tracker.i2p");
                let peer = Session::start(SessionConfig {
                    listen: vec!["127.0.0.1:0".parse().unwrap()],
                    utp: false,
                    i2p: Some(I2pConfig {
                        router: router.router(),
                        tunnels: I2pTunnels::default(),
                        way: Way::default(),
                        proxy: None,
                    }),
                    ..SessionConfig::default()
                })
                .await
                .unwrap();
                for t in torrents {
                    let handle = peer.add_torrent(AddTorrent {
                        via: Via::I2p,
                        ..AddTorrent::new(t, dir.clone())
                    });
                    handle.unwrap().wait_finished().await;
                }
                (router, tracker, peer)
            });
            Self {
                router: Arc::new(router),
                tracker,
                _peer: peer,
                runtime: Arc::new(runtime),
            }
        })
    }

    fn restart(&self, w: &World) {
        let (router, runtime) = (self.router.clone(), self.runtime.clone());
        w.home
            .run(move || runtime.block_on(router.restart()).unwrap());
    }
}

impl World {
    /// Our address there, once we have one.
    fn wait_for_i2p(&self) -> String {
        let mut address = String::new();
        until("I2P to be up", || {
            let alone = &self.stats()["i2p"]["alone"];
            alone["address"]
                .as_str()
                .unwrap_or_default()
                .clone_into(&mut address);
            alone["state"] == "up"
        });
        address
    }

    /// Announce whatever will, for a while.
    fn announce_all(&self) {
        let list = self.api("GET", "/torrents", &Value::Null);
        let ids: Vec<&Value> = list.as_array().unwrap().iter().map(|t| &t["id"]).collect();
        for _ in 0..8 {
            self.api("POST", "/torrents/announce", &json!({ "ids": ids }));
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// Nothing about the hidden torrents went out over the ordinary network, while no other
    /// torrent was here.
    fn assert_hidden(&self, when: &str) {
        for batch in HIDDEN {
            self.on_clear.assert_none(OF_TORRENTS, batch, when);
            for t in &self.batches[batch].torrents {
                let hash = t.torrent().info.info_hashes().primary_short();
                let told = self.on_clear.told_of(hash.as_bytes());
                assert!(told.is_empty(), "{when}: {} in {told:?}", t.name);
            }
        }
        let asked = self.on_clear.asked_about(".i2p");
        assert!(asked.is_empty(), "{when}: I2P names in DNS: {asked:?}");
    }

    /// A torrent's id, and the network it is on.
    fn network_of(&self, torrent: &str) -> (String, Value) {
        let list = self.api("GET", "/torrents", &Value::Null);
        let mut all = list.as_array().unwrap().iter();
        let t = all.find(|t| t["name"] == torrent).unwrap();
        (t["id"].as_str().unwrap().to_owned(), t["network"].clone())
    }
}

#[test]
#[ignore = "makes network namespaces, which needs root"]
fn a_torrent_on_i2p_is_nowhere_else() {
    let mut w = World::with(vec![
        Batch::on_i2p(HIDDEN[0]),
        Batch::on_i2p(HIDDEN[1]),
        Batch::new(ORDINARY),
    ]);
    let i2p = I2p::start(&w, &w.dir.path().join("i2p"));
    let port = i2p.router.addr().port();
    w.start_daemon();
    w.on_clear.wait_for(&[(Kind::Dht, 4)]);

    step("on I2P: it downloads there, and nothing of it is on the ordinary network");
    w.set(|s| s["i2p"] = json!({ "enabled": true, "port": port }));
    w.add(HIDDEN[0]);
    let first = &w.batches[HIDDEN[0]].torrents[0].name;
    assert_eq!(w.network_of(first).1, "i2p", "by its tracker there");
    w.wait_until_done(HIDDEN[0]);
    w.assert_hidden("over I2P");
    let address = w.wait_for_i2p();
    let told = i2p.tracker.requests().join("\n");
    assert!(!told.contains("apitorrent"), "it tells who we are: {told}");

    step("the router goes: they wait, and don't look elsewhere");
    i2p.router.stop();
    until("the router's absence to be noticed", || {
        w.stats()["i2p"]["alone"]["state"] == "problem"
    });
    w.add(HIDDEN[1]);
    w.announce_all();
    w.assert_hidden("without the router");

    step("started without the router: the same");
    w.stop_daemon();
    w.start_daemon();
    w.announce_all();
    w.assert_hidden("started without the router");

    step("I2P turned off: the same");
    w.set(|s| s["i2p"]["enabled"] = json!(false));
    w.announce_all();
    w.assert_hidden("with I2P off");

    step("the router returns: they go on, at the same address");
    i2p.restart(&w);
    w.set(|s| s["i2p"]["enabled"] = json!(true));
    w.wait_until_done(HIDDEN[1]);
    assert_eq!(w.wait_for_i2p(), address);
    w.assert_hidden("after the router came back");

    step("bound to a VPN: the router is on this machine, and still reached");
    w.set(|s| s["networks"] = json!({ "interfaces": [{ "interface": "vpn0" }] }));
    w.wait_for_state("up");
    w.announce_all();
    assert_eq!(w.wait_for_i2p(), address);
    w.assert_hidden("bound to a VPN");
    w.on_vpn
        .assert_none(OF_TORRENTS, HIDDEN[0], "bound to a VPN");
    w.set(|s| s["networks"] = json!({ "interfaces": [] }));

    step("moved to both networks: the capture sees them, as it would have before");
    w.on_clear.forget();
    for t in &w.batches[HIDDEN[0]].torrents {
        let (id, _) = w.network_of(&t.name);
        let both = json!({ "network": "both" });
        w.api("PUT", &format!("/torrents/{id}/network"), &both);
    }
    w.on_clear.wait_for(&[
        (Kind::HttpTracker, 4),
        (Kind::UdpTracker, 4),
        (Kind::Lsd, 4),
    ]);
    until("local discovery to hear of them", || {
        w.batches[HIDDEN[0]].torrents.iter().any(|t| {
            let hash = t.torrent().info.info_hashes().primary_short();
            !w.on_clear.told_of(hash.as_bytes()).is_empty()
        })
    });

    step("a torrent without a tracker on I2P: it uses everything");
    w.set(|s| s["blocklist"] = super::blocklist(ORDINARY));
    w.add(ORDINARY);
    w.on_clear.wait_for(EVERYTHING);
}
