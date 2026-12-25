//! Torrents over I2P: the router's settings, our keys there, and which networks a torrent is on.
//!
//! A torrent's networks are decided once, when it is added, and stored. After that only its
//! user changes them: not a tracker someone adds, nor I2P being turned on or off.

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex};

use apitorrent_engine as engine;
use apitorrent_engine::{I2pAddress, I2pConfig, I2pKeys, I2pReport, I2pRouter, I2pTunnels, Via};
use apitorrent_i2p::{is_i2p_host, is_i2p_url};
use apitorrent_metainfo::{InfoHashes, Magnet, Sha1Hash};
use apitorrent_types::Settings;
use apitorrent_types::i2p::{
    I2pSettings, I2pState, I2pStatus, RouterProxy, RouterWay, TorrentNetwork,
};
use apitorrent_types::{ProxySettings, ProxyType};

use crate::db::Database;
use crate::settings::{own_way, proxy_settings, validate_interface, validate_proxy};
use crate::{Core, CoreError, Key};

/// The most routers a tunnel passes through, and tunnels a session has each way, that routers
/// allow.
const MAX_LENGTH: u8 = 7;
const MAX_COUNT: u8 = 16;

/// How a torrent's networks are stored. A torrent that is only on I2P now, and has been on the
/// ordinary network, in this space or another, is 3: it never goes by our I2P address for
/// torrents nobody can link to us (see [`Via::I2pApart`]).
pub(crate) fn to_byte(network: TorrentNetwork) -> u8 {
    match network {
        TorrentNetwork::Internet => 0,
        TorrentNetwork::I2p => 1,
        TorrentNetwork::Both => 2,
    }
}

/// One that isn't known never goes out over the ordinary network.
pub(crate) fn from_byte(b: u8) -> TorrentNetwork {
    match b {
        0 => TorrentNetwork::Internet,
        2 => TorrentNetwork::Both,
        _ => TorrentNetwork::I2p,
    }
}

/// What a magnet link says about where its torrent is: its trackers, and the peers on I2P.
pub(crate) fn places(magnet: &Magnet) -> impl Iterator<Item = &str> {
    let peers = magnet.peers.iter().map(String::as_str);
    let there = peers.filter(|p| is_i2p_host(p.split(':').next().unwrap_or(p)));
    magnet.trackers.iter().map(String::as_str).chain(there)
}

/// The networks of a new torrent with these trackers of its own, when its user didn't choose.
/// A magnet link has [`places`] instead.
///
/// One whose trackers are all on I2P was made for I2P, and waits there rather than show itself
/// anywhere else. One that has both kinds is only on I2P as long as that is turned on, since
/// being in both places gives away who we are on I2P.
pub(crate) fn guess<'a>(trackers: impl IntoIterator<Item = &'a str>, on: bool) -> TorrentNetwork {
    let (mut there, mut here) = (false, false);
    for t in trackers {
        if is_i2p_url(t) || is_i2p_host(t.split(':').next().unwrap_or(t)) {
            there = true;
        } else {
            here = true;
        }
    }
    if there && (on || !here) {
        TorrentNetwork::I2p
    } else {
        TorrentNetwork::Internet
    }
}

/// How the engine reaches the router; `None` while I2P is off.
pub(crate) fn config(all: &Settings) -> Option<I2pConfig> {
    let s = all.i2p.as_ref().filter(|s| s.enabled)?;
    let (way, proxy) = match s.way.clone().unwrap_or_default() {
        RouterWay::AsTorrents => {
            let proxy = proxy_settings(all).filter(engine::ProxySettings::for_peers);
            (engine::Way::AsTorrents, proxy.map(|p| (p.proxy, p.way)))
        }
        RouterWay::Direct => (engine::Way::Direct, None),
        RouterWay::Own { interface, proxy } => {
            let way = interface.map_or(engine::Way::Direct, |i| own_way(all, &i));
            // The proxy is reached the way the router would be.
            let proxy = proxy.and_then(|p| engine_proxy(&p));
            (way, proxy.map(|p| (p, engine::Way::AsTorrents)))
        }
    };
    Some(I2pConfig {
        router: I2pRouter {
            host: host(s).to_owned(),
            port: s.port,
        },
        tunnels: I2pTunnels {
            length: s.tunnel_length,
            count: s.tunnel_count,
        },
        way,
        proxy,
    })
}

/// A proxy for the router alone, as one for everything. It looks the router's name up.
fn as_proxy(p: &RouterProxy) -> ProxySettings {
    ProxySettings {
        kind: p.kind,
        host: p.host.clone(),
        port: p.port,
        username: p.username.clone(),
        password: p.password.clone(),
        ..ProxySettings::default()
    }
}

fn engine_proxy(p: &RouterProxy) -> Option<engine::Proxy> {
    crate::settings::engine_proxy(&as_proxy(p))
}

/// An IPv6 address may be in brackets.
fn host(s: &I2pSettings) -> &str {
    let h = s.host.trim();
    h.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(h)
}

pub(crate) fn validate(s: &I2pSettings) -> Result<(), Text> {
    let host = host(s);
    let address = host.parse::<std::net::IpAddr>().is_ok();
    if s.enabled && host.is_empty() {
        return Err(text!(
            "I2P needs the host name or IP address of the router's SAM interface"
        ));
    }
    if !address && host.contains(|c: char| c.is_whitespace() || "/:@[]".contains(c)) {
        return Err(text!(
            "\"{host}\" isn't a host name or IP address for the I2P router; the port goes in its own field",
            host
        ));
    }
    if is_i2p_host(host) {
        return Err(text!("the I2P router itself can't be on I2P"));
    }
    if s.port == 0 {
        return Err(text!(
            "I2P needs the port of the router's SAM interface, usually 7656"
        ));
    }
    if !(1..=MAX_LENGTH).contains(&s.tunnel_length) {
        return Err(text!(
            "an I2P tunnel passes through 1 to {most} routers",
            most = MAX_LENGTH
        ));
    }
    if !(1..=MAX_COUNT).contains(&s.tunnel_count) {
        return Err(text!(
            "I2P needs 1 to {most} tunnels each way",
            most = MAX_COUNT
        ));
    }
    if let Some(RouterWay::Own { interface, proxy }) = &s.way {
        if interface.is_none() && proxy.is_none() {
            return Err(text!(
                "the I2P router's own way needs a network interface, a proxy, or both"
            ));
        }
        if let Some(name) = interface {
            validate_interface(name)?;
        }
        if let Some(p) = proxy {
            if p.kind == ProxyType::None {
                return Err(text!("the proxy for the I2P router needs a type"));
            }
            validate_proxy(&as_proxy(p)).map_err(|e| text!("for the I2P router"; e))?;
        }
    }
    Ok(())
}

pub(crate) fn status(r: I2pReport) -> I2pStatus {
    let state = |s| match s {
        engine::I2pState::Off => I2pState::Off,
        engine::I2pState::Unused => I2pState::Unused,
        engine::I2pState::Connecting => I2pState::Connecting,
        engine::I2pState::Up { address } => I2pState::Up { address },
        engine::I2pState::Problem(detail) => I2pState::Problem { detail },
    };
    I2pStatus {
        alone: state(r.alone),
        mixed: state(r.mixed),
    }
}

/// Where our keys for each address are, in the database.
pub(crate) const ALONE_KEY: &str = "i2p_keys";
pub(crate) const MIXED_KEY: &str = "i2p_keys_mixed";

/// Our keys on I2P, in the database. Whoever has them can take our place there, so a backup
/// without secrets lacks them.
pub(crate) struct StoredKeys(pub(crate) Arc<Mutex<Database>>);

impl fmt::Debug for StoredKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredKeys")
    }
}

fn meta_key(of: I2pAddress) -> &'static str {
    match of {
        I2pAddress::Alone => ALONE_KEY,
        I2pAddress::Mixed => MIXED_KEY,
    }
}

impl I2pKeys for StoredKeys {
    fn load(&self, of: I2pAddress) -> io::Result<Option<String>> {
        let db = self.0.lock().expect("database lock poisoned");
        db.meta(meta_key(of)).map_err(io::Error::other)
    }

    fn save(&self, of: I2pAddress, keys: &str) -> io::Result<()> {
        let db = self.0.lock().expect("database lock poisoned");
        db.set_meta(meta_key(of), keys).map_err(io::Error::other)
    }
}

/// The torrents we have been on the ordinary network with: those stored that way, and every one
/// since the start. Whoever saw one there can link our I2P address for it to us. By each hash it
/// goes by there, since a hybrid torrent has two, and a magnet link may have either.
#[derive(Debug)]
pub(crate) struct SeenOnInternet(Mutex<HashSet<Sha1Hash>>);

impl SeenOnInternet {
    pub(crate) fn new(torrents: impl IntoIterator<Item = InfoHashes>) -> Self {
        Self(Mutex::new(torrents.into_iter().flat_map(names).collect()))
    }

    /// Whether some of it is new.
    fn add(&self, torrent: InfoHashes) -> bool {
        let mut seen = self.0.lock().expect("lock poisoned");
        let before = seen.len();
        seen.extend(names(torrent));
        seen.len() > before
    }

    fn has(&self, torrent: InfoHashes) -> bool {
        let seen = self.0.lock().expect("lock poisoned");
        names(torrent).any(|h| seen.contains(&h))
    }
}

/// What a torrent goes by among peers and trackers.
fn names(torrent: InfoHashes) -> impl Iterator<Item = Sha1Hash> {
    let v2 = torrent.get_v2().map(|h| h.truncated());
    torrent.get_v1().into_iter().chain(v2)
}

impl Core {
    /// How a torrent that is on `network` gets there.
    pub(crate) fn via(&self, torrent: InfoHashes, network: TorrentNetwork) -> Via {
        match network {
            TorrentNetwork::Internet => Via::Internet,
            TorrentNetwork::I2p if self.inner.seen_on_internet.has(torrent) => Via::I2pApart,
            TorrentNetwork::I2p => Via::I2p,
            TorrentNetwork::Both => Via::Both,
        }
    }

    /// The same, for one that is about to go there. The first time on the ordinary network,
    /// other spaces' entries of it that are only on I2P leave the address we have for those.
    /// One that starts meanwhile asks [`Self::via`] again once it can be found here.
    pub(crate) fn enter(&self, torrent: InfoHashes, network: TorrentNetwork) -> Via {
        if network != TorrentNetwork::I2p && self.inner.seen_on_internet.add(torrent) {
            let fetching: Vec<Key> = {
                let pending = self.inner.pending.read().expect("pending lock poisoned");
                let there = pending.iter().filter(|(_, p)| {
                    p.network == TorrentNetwork::I2p
                        && p.fetch.is_some()
                        && p.magnet.info_hashes.matches(&torrent)
                });
                there.map(|(k, _)| k.clone()).collect()
            };
            for key in fetching {
                self.start_fetch(&key);
            }
            let running: Vec<_> = {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                let there = torrents.iter().filter(|(_, e)| {
                    e.network == TorrentNetwork::I2p && e.torrent.info_hashes().matches(&torrent)
                });
                there.map(|(k, e)| (k.engine(), e.handle.clone())).collect()
            };
            // The engine does this itself when both are in one swarm.
            for (key, handle) in running {
                tokio::spawn(async move { handle.set_apart(key).await });
            }
        }
        self.via(torrent, network)
    }

    /// The networks a magnet link suggests, if it says anything about them.
    pub(crate) fn network_of_link(&self, magnet: &Magnet) -> Option<TorrentNetwork> {
        let says = places(magnet).next().is_some();
        says.then(|| self.network_for_new(None, places(magnet)))
    }

    /// The networks of a new torrent: what its user chose, or what its trackers suggest.
    pub(crate) fn network_for_new<'a>(
        &self,
        chosen: Option<TorrentNetwork>,
        trackers: impl IntoIterator<Item = &'a str>,
    ) -> TorrentNetwork {
        chosen.unwrap_or_else(|| {
            let settings = self.inner.settings.read().expect("settings lock poisoned");
            guess(trackers, settings.i2p.as_ref().is_some_and(|s| s.enabled))
        })
    }

    /// Move a torrent to other networks. What it has open on those it leaves is closed.
    pub async fn set_network(&self, key: &Key, network: TorrentNetwork) -> Result<(), CoreError> {
        if !self.taken(key) {
            return Err(CoreError::NotFound);
        }
        let k = key.clone();
        self.db(move |db| db.set_network(&k, network)).await?;
        let fetching = {
            let mut pending = self.inner.pending.write().expect("pending lock poisoned");
            pending.get_mut(key).map(|p| {
                let changed = std::mem::replace(&mut p.network, network) != network;
                if changed {
                    // It would go on over the network it was started on.
                    p.fetch = None;
                    if let Some(old) = p.announce.take() {
                        old.moved(self.via(p.magnet.info_hashes, network));
                    }
                }
                changed && !p.paused
            })
        };
        let is_magnet = fetching.is_some();
        match fetching {
            Some(true) => self.start_fetch(key),
            Some(false) => {}
            None => self.move_to_network(key, network).await?,
        }
        tracing::info!(torrent = %key, ?network, "moved to other networks");
        if is_magnet {
            self.refresh();
        } else {
            self.refresh_one(key);
        }
        Ok(())
    }

    /// The same for a torrent that has its metadata, in the engine.
    pub(crate) async fn move_to_network(
        &self,
        key: &Key,
        network: TorrentNetwork,
    ) -> Result<(), CoreError> {
        let (handle, hashes) = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            e.network = network;
            (e.handle.clone(), e.torrent.info_hashes())
        };
        let via = self.enter(hashes, network);
        handle.set_via(key.engine(), via).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackers_suggest_the_network() {
        use TorrentNetwork::{I2p, Internet};
        let there = "http://tracker2.postman.i2p/announce.php";
        let here = "udp://tracker.example:1337/announce";
        for (trackers, on, off) in [
            (&[][..], Internet, Internet),
            (&[here], Internet, Internet),
            // Off or not: it waits rather than show itself.
            (&[there], I2p, I2p),
            (&[there, here], I2p, Internet),
        ] {
            let got = [true, false].map(|on| guess(trackers.iter().copied(), on));
            assert_eq!(got, [on, off], "{trackers:?}");
        }
    }

    #[test]
    fn a_magnet_link_with_a_peer_on_i2p_is_for_i2p() {
        let hash = "ab".repeat(20);
        let peer = format!("{}.b32.i2p", "a".repeat(52));
        for (rest, network) in [
            (format!("x.pe={peer}"), TorrentNetwork::I2p),
            ("x.pe=192.0.2.1:6881".to_owned(), TorrentNetwork::Internet),
        ] {
            let link = format!("magnet:?xt=urn:btih:{hash}&{rest}");
            let magnet = Magnet::parse(&link).unwrap();
            assert_eq!(guess(places(&magnet), true), network, "{rest}");
        }
    }

    #[test]
    fn a_hybrid_torrent_is_known_by_either_hash() {
        let (v1, v2) = (Sha1Hash([1; 20]), apitorrent_metainfo::Sha256Hash([2; 32]));
        let hybrid = InfoHashes::hybrid(v1, v2);
        let seen = SeenOnInternet::new([InfoHashes::v1(v1)]);
        assert!(seen.has(hybrid));
        assert!(!seen.has(InfoHashes::v2(v2)));
        assert!(seen.add(hybrid), "the other hash is new");
        assert!(!seen.add(hybrid));
        assert!(seen.has(InfoHashes::v2(v2)));
    }

    #[test]
    fn networks_read_back_and_unknown_ones_stay_hidden() {
        for n in [
            TorrentNetwork::Internet,
            TorrentNetwork::I2p,
            TorrentNetwork::Both,
        ] {
            assert_eq!(from_byte(to_byte(n)), n);
        }
        assert_eq!(from_byte(9), TorrentNetwork::I2p);
    }

    #[test]
    fn settings_that_cannot_work_are_refused() {
        let ok = I2pSettings {
            enabled: true,
            ..I2pSettings::default()
        };
        assert_eq!(validate(&ok), Ok(()));
        for host in ["router.lan", "::1", "[::1]", " 10.0.0.2 "] {
            let s = I2pSettings {
                host: host.into(),
                ..ok.clone()
            };
            assert_eq!(validate(&s), Ok(()), "{host}");
        }
        let with = |f: fn(&mut I2pSettings)| {
            let mut s = ok.clone();
            f(&mut s);
            validate(&s)
        };
        for bad in [
            with(|s| s.host.clear()),
            with(|s| s.host = "http://127.0.0.1".into()),
            with(|s| s.host = "127.0.0.1:7656".into()),
            with(|s| s.host = "router.i2p".into()),
            with(|s| s.port = 0),
            with(|s| s.tunnel_length = 0),
            with(|s| s.tunnel_length = 8),
            with(|s| s.tunnel_count = 0),
            with(|s| s.tunnel_count = 17),
        ] {
            assert!(bad.is_err());
        }
        assert_eq!(
            validate(&I2pSettings {
                host: String::new(),
                ..I2pSettings::default()
            }),
            Ok(()),
            "off, it needs no host"
        );
    }

    #[test]
    fn the_router_is_only_used_when_on() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        assert_eq!(config(&s), None);
        s.i2p = Some(I2pSettings {
            enabled: true,
            host: "[::1]".into(),
            ..I2pSettings::default()
        });
        assert_eq!(config(&s).unwrap().router.host, "::1");
        s.i2p = None;
        assert_eq!(config(&s), None);
    }

    #[test]
    fn the_router_is_reached_as_the_settings_say() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        s.proxy = ProxySettings {
            kind: ProxyType::Socks5,
            host: "proxy.example".into(),
            way: Some(apitorrent_types::network::ProxyWay::Direct),
            ..ProxySettings::default()
        };
        s.networks = Some(apitorrent_types::network::NetworkSettings {
            interfaces: vec![apitorrent_types::network::NetworkChoice {
                interface: "wg0".into(),
                dns: vec!["10.2.0.1".into()],
                ..Default::default()
            }],
            private_on_all: false,
        });
        let mut with = |way, peers| {
            s.proxy.proxy_peers = peers;
            s.i2p = Some(I2pSettings {
                enabled: true,
                host: "192.0.2.9".into(),
                way,
                ..I2pSettings::default()
            });
            validate(s.i2p.as_ref().unwrap()).unwrap();
            let c = config(&s).unwrap();
            (c.way, c.proxy.map(|(p, way)| (p.host, way)))
        };
        let general = ("proxy.example".to_owned(), engine::Way::Direct);
        for unsaid in [None, Some(RouterWay::AsTorrents)] {
            let got = with(unsaid, true);
            assert_eq!(got, (engine::Way::AsTorrents, Some(general.clone())));
        }
        let got = with(Some(RouterWay::AsTorrents), false);
        assert_eq!(got, (engine::Way::AsTorrents, None), "peers don't use it");
        let got = with(Some(RouterWay::Direct), true);
        assert_eq!(got, (engine::Way::Direct, None));
        let own = RouterProxy {
            kind: ProxyType::Http,
            host: "other.example".into(),
            port: 3128,
            username: String::new(),
            password: None,
            password_set: false,
        };
        let (way, proxy) = with(
            Some(RouterWay::Own {
                interface: Some("wg0".into()),
                proxy: Some(own.clone()),
            }),
            true,
        );
        let engine::Way::Own(binding) = way else {
            panic!("not its own: {way:?}");
        };
        assert_eq!(binding.interface, "wg0");
        assert_eq!(binding.dns.len(), 1, "the DNS servers chosen for it");
        let expected = ("other.example".to_owned(), engine::Way::AsTorrents);
        assert_eq!(proxy, Some(expected));
        let refused = |interface: Option<&str>, proxy: Option<RouterProxy>| {
            let way = Some(RouterWay::Own {
                interface: interface.map(str::to_owned),
                proxy,
            });
            let s = I2pSettings {
                way,
                ..I2pSettings::default()
            };
            assert!(validate(&s).is_err(), "{s:?}");
        };
        refused(None, None);
        refused(Some(" "), None);
        for kind in [ProxyType::None, ProxyType::Socks5] {
            let (host, port) = (String::new(), own.port);
            refused(
                None,
                Some(RouterProxy {
                    kind,
                    host,
                    port,
                    ..own.clone()
                }),
            );
        }
    }

    #[test]
    fn keys_are_kept_apart_and_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("a.db")).unwrap();
        let keys = StoredKeys(Arc::new(Mutex::new(db)));
        assert_eq!(keys.load(I2pAddress::Alone).unwrap(), None);
        keys.save(I2pAddress::Alone, "secret").unwrap();
        assert_eq!(keys.load(I2pAddress::Alone).unwrap().unwrap(), "secret");
        assert_eq!(keys.load(I2pAddress::Mixed).unwrap(), None);
        assert!(!format!("{keys:?}").contains("secret"));
    }
}
