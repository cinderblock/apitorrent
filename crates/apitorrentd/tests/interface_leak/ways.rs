//! A proxy and an I2P router elsewhere, with torrents kept to a VPN: the connection to each goes
//! the way the settings say, and never another. Nobody answers at either: that they are asked, and
//! over what, is all that matters here.

use std::time::Duration;

use serde_json::{Value, json};

use super::internet::Batch;
use super::wire::{Capture, Kind};
use super::{SECOND, VPN, World, step};

/// On no network here, so it is looked for wherever a socket leads.
const ROUTER: &str = "10.99.0.9";
const PROXY: &str = "10.99.0.8";
/// No batch has this number: only the kinds matter.
const NONE: usize = 9;

fn router(way: &Value) -> Value {
    json!({ "enabled": true, "host": ROUTER, "port": 7656, "way": way })
}

fn proxy(way: &Value) -> Value {
    json!({
        "type": "socks5",
        "host": PROXY,
        "port": 1080,
        "way": way,
        "proxyPeers": true,
        "proxyTrackers": true,
    })
}

impl World {
    /// Change the settings, and see `kind` go over `way`, and over nothing else.
    fn goes_only(&self, kind: Kind, way: &Capture, when: &str, change: impl FnOnce(&mut Value)) {
        self.set(change);
        // Closing what there was takes a few last packets on the old way.
        std::thread::sleep(Duration::from_secs(2));
        for c in self.captures() {
            c.forget();
        }
        way.wait_for(&[(kind, 4)]);
        std::thread::sleep(Duration::from_secs(4));
        for c in self.captures() {
            if !std::ptr::eq(c, way) {
                c.assert_none(&[kind], NONE, when);
            }
        }
    }

    /// Nobody is asked for `kind`, for a while.
    fn goes_nowhere(&self, kind: Kind, when: &str) {
        std::thread::sleep(Duration::from_secs(2));
        for c in self.captures() {
            c.forget();
        }
        std::thread::sleep(Duration::from_secs(12));
        for c in self.captures() {
            c.assert_none(&[kind], NONE, when);
        }
    }

    fn captures(&self) -> [&Capture; 3] {
        [&self.on_clear, &self.on_vpn, &self.on_second]
    }
}

#[test]
#[ignore = "makes network namespaces, which needs root"]
fn a_proxy_and_an_i2p_router_are_reached_as_the_settings_say() {
    let as_torrents = json!({ "via": "asTorrents" });
    let own = json!({ "via": "own", "interface": "tun0" });
    let direct = json!({ "via": "direct" });
    let mut w = World::with(vec![Batch::on_i2p(0)]);
    w.start_daemon();
    w.set(|s| {
        s["networks"] = json!({ "interfaces": [{ "interface": "vpn0" }] });
        s["i2p"] = router(&as_torrents);
    });
    w.wait_for_state("up");
    w.add(0);

    step("the router, like torrents: over their VPN");
    w.goes_only(Kind::I2pRouter, &w.on_vpn, "like torrents", |_| {});

    step("directly: over the ordinary network");
    w.goes_only(Kind::I2pRouter, &w.on_clear, "directly", |s| {
        s["i2p"] = router(&direct);
    });

    step("over a VPN of its own");
    w.goes_only(Kind::I2pRouter, &w.on_second, "over its own", |s| {
        s["i2p"] = router(&own);
    });

    step("which goes: it waits, and tries no other");
    w.home.ip("link set tun0 down");
    w.goes_nowhere(Kind::I2pRouter, "without its own VPN");
    w.vpn_up(&SECOND);

    step("a proxy, like torrents: over their VPN, and the router only through it");
    w.goes_only(Kind::Proxy, &w.on_vpn, "a proxy like torrents", |s| {
        s["proxy"] = proxy(&as_torrents);
        s["i2p"] = router(&as_torrents);
    });
    w.goes_nowhere(Kind::I2pRouter, "with a proxy");

    step("the proxy over a VPN of its own");
    w.goes_only(Kind::Proxy, &w.on_second, "a proxy over its own", |s| {
        s["proxy"] = proxy(&own);
    });

    step("the proxy directly");
    w.goes_only(Kind::Proxy, &w.on_clear, "a proxy directly", |s| {
        s["proxy"] = proxy(&direct);
    });

    step("the torrents' VPN goes: they wait, although the proxy could be reached");
    w.home.ip("link set vpn0 down");
    w.wait_for_state("off");
    w.goes_nowhere(Kind::Proxy, "without the torrents' VPN");
    w.vpn_up(&VPN);

    step("the router directly: not through the proxy");
    w.goes_only(Kind::I2pRouter, &w.on_clear, "past the proxy", |s| {
        s["i2p"] = router(&direct);
    });
}
