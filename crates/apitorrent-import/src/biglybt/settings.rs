//! `biglybt.config` (Vuze: `azureus.config`): one bencoded dictionary. A setting that was
//! never changed isn't in it.

use apitorrent_text::{Text, text};
use std::collections::HashMap;

use apitorrent_bencode::Value;
use apitorrent_types::{SeedLimitAction, SeedLimits};

use super::{Error, Install};
use crate::paths::{same_path, under};
use crate::{ClientEncryption, ClientProxy, ClientProxyKind, ClientSettings};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Setting {
    Int(i64),
    Text(String),
}

#[derive(Debug, Clone, Default)]
pub struct Settings(HashMap<String, Setting>);

impl Settings {
    /// The settings of an installation; none when it has no settings file.
    ///
    /// # Errors
    ///
    /// They can't be read.
    pub fn read(install: &Install) -> Result<Self, Error> {
        let Some(bytes) = super::read(&install.files, &install.dir, install.settings_file())?
        else {
            return Ok(Self::default());
        };
        let root = super::dictionary(&bytes).map_err(|why| Error::Format {
            path: install.dir.join(install.settings_file()),
            why,
        })?;
        Ok(Self(
            root.iter()
                .filter_map(|(k, v)| {
                    let v = match v {
                        Value::Int(n) => Setting::Int(*n),
                        Value::Bytes(b) => Setting::Text(String::from_utf8_lossy(b).into_owned()),
                        _ => return None,
                    };
                    Some((String::from_utf8_lossy(k).into_owned(), v))
                })
                .collect(),
        ))
    }

    /// Whether it has any setting whose name starts like this.
    pub(super) fn has_any(&self, prefix: &str) -> bool {
        self.0.keys().any(|k| k.starts_with(prefix))
    }

    pub(super) fn int(&self, key: &str, default: i64) -> i64 {
        match self.0.get(key) {
            Some(Setting::Int(n)) => *n,
            // Some are text, the proxy's port for one.
            Some(Setting::Text(t)) => t.trim().parse().unwrap_or(default),
            None => default,
        }
    }

    pub(super) fn is_on(&self, key: &str, default: bool) -> bool {
        self.int(key, i64::from(default)) != 0
    }

    /// A setting that isn't empty.
    pub(super) fn text(&self, key: &str) -> Option<String> {
        match self.0.get(key) {
            Some(Setting::Text(t)) => Some(t.trim().to_owned()).filter(|t| !t.is_empty()),
            _ => None,
        }
    }

    /// A count; 0 and below is none.
    fn count(&self, key: &str, default: i64) -> Option<u32> {
        u32::try_from(self.int(key, default))
            .ok()
            .filter(|&n| n > 0)
    }

    /// A limit on peers or upload slots. While it sets these by the speed of the connection,
    /// which it does until someone changes one, what is there is as good as its default.
    fn limit(&self, key: &str, default: i64) -> Option<u32> {
        if self.is_on("Auto Adjust Transfer Defaults", true) {
            return u32::try_from(default).ok();
        }
        self.count(key, default)
    }

    /// The limit on each torrent's peers, for those without one of their own.
    pub(super) fn peers_per_torrent(&self) -> u32 {
        self.count("Max.Peer.Connections.Per.Torrent", 50)
            .unwrap_or(0)
    }

    /// Peers a torrent uploads to at once, for those without a number of their own.
    pub(super) fn slots_per_torrent(&self) -> u32 {
        self.count("Max Uploads", 4).unwrap_or(0)
    }

    /// Where a torrent that is in `save` now goes once it finishes, if it has no place of its
    /// own to go to.
    pub(super) fn move_completed(&self, save: &str) -> Option<String> {
        if !self.is_on("Move Completed When Done", false) {
            return None;
        }
        let to = self.text("Completed Files Directory")?;
        // Only those in the folder for new downloads, unless that is turned off.
        if self.is_on("Move Only When In Default Save Dir", true) {
            let from = self.text("Default save path")?;
            let inside =
                self.is_on("File.move.subdir_is_default", true) && under(&from, save).is_some();
            if !same_path(&from, save) && !inside {
                return None;
            }
        }
        Some(to)
    }

    /// The ratio a torrent has seeded enough at, for those without one of their own.
    pub(super) fn stop_ratio(&self) -> Option<f64> {
        self.text("Stop Ratio")?
            .parse()
            .ok()
            .filter(|r: &f64| r.is_finite() && *r > 0.0)
    }

    /// What apitorrent can use of them.
    #[must_use]
    pub fn neutral(&self) -> ClientSettings {
        let rate = |key: &str| self.count(key, 0).map(|n| u64::from(n) * 1024);
        ClientSettings {
            download_location: self.text("Default save path"),
            max_download_rate: rate("Max Download Speed KBs"),
            max_upload_rate: rate("Max Upload Speed KBs"),
            max_connections: self.limit("Max.Peer.Connections.Total", 250),
            max_active_downloading: self.count("max downloads", 4),
            max_active_seeding: None,
            max_active_limit: self.count("max active torrents", 4),
            // It counts only those that move data.
            dont_count_slow: true,
            seed_limits: self.stop_ratio().map(at_ratio),
            encryption: self.encryption(),
            discovery: [
                self.is_on("Plugin.DHT.dht.enabled", true),
                self.is_on("Plugin.azlocaltracker.Plugin.localtracker.enable", true),
                self.is_on("Plugin.UPnP.upnp.enable", true),
                self.is_on("Plugin.UPnP.natpmp.enable", false),
            ],
            proxy: self.proxy(),
            move_completed: self
                .text("Completed Files Directory")
                .filter(|_| self.is_on("Move Completed When Done", false)),
        }
    }

    fn encryption(&self) -> ClientEncryption {
        if !self.is_on("network.transport.encrypted.require", false) {
            return ClientEncryption::default();
        }
        let policy = |way: &str| {
            let key = format!("network.transport.encrypted.fallback.{way}");
            u8::from(self.is_on(&key, false))
        };
        let plain = self
            .text("network.transport.encrypted.min_level")
            .is_some_and(|l| l.eq_ignore_ascii_case("plain"));
        ClientEncryption {
            in_policy: policy("incoming"),
            out_policy: policy("outgoing"),
            level: if plain { 2 } else { 1 },
        }
    }

    /// Its proxy for trackers, which its peers can go through too, or the one for its peers.
    fn proxy(&self) -> Option<ClientProxy> {
        let trackers = self.is_on("Enable.Proxy", false);
        let peers = self.is_on("Proxy.Data.Enable", false);
        let same = self.is_on("Proxy.Data.Same", true);
        let version = || match self.text("Proxy.Data.SOCKS.version").as_deref() {
            Some("V5") => ClientProxyKind::Socks5,
            _ => ClientProxyKind::Socks4,
        };
        let (prefix, kind) = if trackers {
            let kind = if !self.is_on("Enable.SOCKS", false) {
                ClientProxyKind::Http
            } else if peers && same {
                version()
            } else {
                ClientProxyKind::Socks5
            };
            ("Proxy", kind)
        } else if peers && !same {
            ("Proxy.Data", version())
        } else {
            return None;
        };
        let text = |key: &str| self.text(&format!("{prefix}.{key}"));
        let username = text("Username")
            .filter(|u| u != "<none>")
            .unwrap_or_default();
        let password = if username.is_empty() {
            None
        } else {
            text("Password")
        };
        Some(ClientProxy {
            kind,
            hostname: text("Host")?,
            port: u16::try_from(self.int(&format!("{prefix}.Port"), 0))
                .ok()
                .filter(|&p| p > 0)?,
            username,
            password: password.unwrap_or_default(),
            proxy_hostnames: self.is_on("Proxy.SOCKS.Tracker.DNS.Disable", true),
            // Its peers go through SOCKS only.
            proxy_peer_connections: peers
                && (!trackers || same)
                && !matches!(kind, ClientProxyKind::Http),
            proxy_tracker_connections: trackers,
            force_proxy: false,
        })
    }

    /// Settings that are on and have no equivalent here, in plain words.
    pub(super) fn notes(&self) -> Vec<Text> {
        let mut notes = Vec::new();
        if self.is_on("enable.seedingonly.upload.rate", false) {
            notes.push(
                if let Some(n) = self.count("Max Upload Speed Seeding KBs", 0) {
                    text!(
                        "its other upload rate while nothing downloads ({n} KiB/s)",
                        n
                    )
                } else {
                    text!("its other upload rate while nothing downloads (no limit)")
                },
            );
        }
        let other = |key: &str, default| {
            self.limit(key, default)
                .filter(|&n| i64::from(n) != default)
        };
        if let Some(n) = other("Max.Peer.Connections.Per.Torrent", 50) {
            notes.push(text!("at most {n} peers for each torrent", n));
        }
        if let Some(n) = other("Max Uploads", 4) {
            notes.push(text!("at most {n} upload slots for each torrent", n));
        }
        if let Some(address) = self.text("Bind IP") {
            notes.push(text!("using only the address {address}", address));
        }
        if self.is_on("Enable.Proxy", false)
            && self.is_on("Proxy.Data.Enable", false)
            && !self.is_on("Proxy.Data.Same", true)
        {
            notes.push(text!("its second proxy, for peers"));
        }
        if self.is_on("Ip Filter Enabled", true)
            && let Some(list) = self.text("Ip Filter Autoload File")
        {
            notes.push(text!("its IP filter, from {list}", list));
        }
        if self.is_on("Watch Torrent Folder", false)
            && let Some(watched) = self.text("Watch Torrent Folder Path")
        {
            notes.push(text!("watching {watched} for .torrent files", watched));
        }
        for (key, what) in [
            (
                "Use Super Seeding",
                text!("super seeding for every torrent"),
            ),
            (
                "Auto Upload Speed Enabled",
                text!("setting its upload rate by itself"),
            ),
        ] {
            if self.is_on(key, false) {
                notes.push(what);
            }
        }
        notes
    }
}

/// Seeded enough at this ratio. There it then goes behind the others, and pausing it is the
/// nearest there is here.
pub(super) fn at_ratio(ratio: f64) -> SeedLimits {
    SeedLimits {
        ratio,
        seed_minutes: 0,
        idle_minutes: 0,
        action: SeedLimitAction::Pause,
    }
}
