//! Transmission's `settings.json`.
//!
//! Its keys were spelled with dashes (`download-dir`) and later versions use underscores;
//! either is found by the name with underscores.

use apitorrent_text::{Text, text};
use std::path::Path;

use apitorrent_types::{SeedLimitAction, SeedLimits};
use serde_json::{Map, Value};
use url::Url;

use crate::files::Files;
use crate::{ClientEncryption, ClientProxy, ClientProxyKind, ClientSettings};

const FILE: &str = "settings.json";

/// Transmission's settings, as the file has them.
#[derive(Debug, Clone, Default)]
pub struct Settings(Map<String, Value>);

impl Settings {
    /// The settings in a config directory; empty when it has no settings file.
    ///
    /// # Errors
    ///
    /// The file can't be read, or isn't JSON.
    pub fn read(files: &Files, dir: &Path) -> std::io::Result<Self> {
        let bytes = match files.read(&dir.join(FILE)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        Ok(Self(serde_json::from_slice(&bytes)?))
    }

    /// Whether these are Transmission's, and not another program's.
    #[must_use]
    pub fn is_transmission(&self) -> bool {
        [
            "download_dir",
            "peer_limit_global",
            "peer_limit_per_torrent",
        ]
        .iter()
        .all(|k| self.get(k).is_some())
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .get(key)
            .or_else(|| self.0.get(&key.replace('_', "-")))
            .filter(|v| !v.is_null())
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        let v = self.get(key)?;
        v.as_bool().or_else(|| v.as_i64().map(|n| n != 0))
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key)?.as_i64()
    }

    /// A setting that isn't empty.
    pub fn text(&self, key: &str) -> Option<String> {
        let t = self.get(key)?.as_str()?.trim();
        (!t.is_empty()).then(|| t.to_owned())
    }

    fn is_on(&self, key: &str, default: bool) -> bool {
        self.flag(key).unwrap_or(default)
    }

    fn count(&self, key: &str, default: u32) -> u32 {
        self.int(key)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(default)
    }

    /// The limit on each torrent's peers, for those without one of their own.
    #[must_use]
    pub fn peers_per_torrent(&self) -> u32 {
        self.count("peer_limit_per_torrent", 50)
    }

    /// Unfinished files have [`super::UNFINISHED`] after their names.
    #[must_use]
    pub fn marks_unfinished(&self) -> bool {
        self.is_on("rename_partial_files", true)
    }

    /// When torrents stop seeding by the global ratio.
    #[must_use]
    pub fn seed_limits(&self) -> Option<SeedLimits> {
        let on = ["seed_ratio_limited", "ratio_limit_enabled"]
            .iter()
            .find_map(|k| self.flag(k))
            .unwrap_or(false);
        let ratio = ["seed_ratio_limit", "ratio_limit"]
            .iter()
            .find_map(|k| self.get(k)?.as_f64())
            .unwrap_or(2.0);
        on.then(|| ratio_limit(ratio))
    }

    /// Minutes without activity after which a torrent stops seeding.
    #[must_use]
    pub fn idle_limit(&self) -> Option<i64> {
        self.is_on("idle_seeding_limit_enabled", false)
            .then(|| self.int("idle_seeding_limit").unwrap_or(30))
    }

    /// Where unfinished downloads are kept, when that is apart.
    #[must_use]
    pub fn incomplete_dir(&self) -> Option<String> {
        self.is_on("incomplete_dir_enabled", false)
            .then(|| self.text("incomplete_dir"))
            .flatten()
    }

    /// What apitorrent can use of them.
    #[must_use]
    pub fn neutral(&self) -> ClientSettings {
        let rate = |on: &str, limit: &str| {
            self.is_on(on, false)
                .then(|| rate(self.int(limit).unwrap_or(100)))
                .flatten()
        };
        let queue = |on: &str, on_by_default: bool, size: &str, default: u32| {
            self.is_on(on, on_by_default)
                .then(|| self.count(size, default))
                .filter(|&n| n > 0)
        };
        let forwarding = self.is_on("port_forwarding_enabled", true);
        ClientSettings {
            download_location: self.text("download_dir"),
            max_download_rate: rate("speed_limit_down_enabled", "speed_limit_down"),
            max_upload_rate: rate("speed_limit_up_enabled", "speed_limit_up"),
            max_connections: Some(self.count("peer_limit_global", 200)).filter(|&n| n > 0),
            max_active_downloading: queue("download_queue_enabled", true, "download_queue_size", 5),
            max_active_seeding: queue("seed_queue_enabled", false, "seed_queue_size", 10),
            max_active_limit: None,
            // Stalled ones leave their place in the queue to others.
            dont_count_slow: self.is_on("queue_stalled_enabled", true),
            seed_limits: self.seed_limits(),
            encryption: self.encryption(),
            discovery: [
                self.is_on("dht_enabled", true),
                self.is_on("lpd_enabled", true),
                forwarding,
                forwarding,
            ],
            proxy: self.proxy().and_then(Result::ok),
            // It has a folder for unfinished files instead.
            move_completed: None,
        }
    }

    fn encryption(&self) -> ClientEncryption {
        let name = self.get("encryption").map(|v| match v.as_i64() {
            Some(0) => "allowed",
            Some(2) => "required",
            Some(_) => "preferred",
            None => v.as_str().unwrap_or_default(),
        });
        match name {
            Some("required") => ClientEncryption {
                in_policy: 0,
                out_policy: 0,
                level: 1,
            },
            // Plain first, encrypted when asked to: "tolerated" on its way to "allowed".
            Some("allowed" | "tolerated") => ClientEncryption {
                in_policy: 1,
                out_policy: 1,
                level: 0,
            },
            _ => ClientEncryption::default(),
        }
    }

    /// The proxy its trackers go through, when it has one, or why it can't come over.
    fn proxy(&self) -> Option<Result<ClientProxy, Text>> {
        let address = self.text("proxy_url")?;
        // Nothing of the address: it can hold a password.
        let wrong = || text!("its proxy (the address can't be read)");
        let with_scheme = if address.contains("://") {
            address
        } else {
            format!("http://{address}")
        };
        let Ok(url) = Url::parse(&with_scheme) else {
            return Some(Err(wrong()));
        };
        let (kind, names, port) = match url.scheme() {
            "http" => (ClientProxyKind::Http, true, 1080),
            "socks4" => (ClientProxyKind::Socks4, false, 1080),
            "socks4a" => (ClientProxyKind::Socks4, true, 1080),
            "socks5" => (ClientProxyKind::Socks5, false, 1080),
            "socks5h" => (ClientProxyKind::Socks5, true, 1080),
            other => return Some(Err(text!("its proxy (of type {kind})", kind = other))),
        };
        let Some(host) = url.host_str() else {
            return Some(Err(wrong()));
        };
        let text = |s: &str| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .into_owned()
        };
        Some(Ok(ClientProxy {
            kind,
            hostname: host.trim_matches(['[', ']']).to_owned(),
            port: url.port().unwrap_or(port),
            username: text(url.username()),
            password: text(url.password().unwrap_or_default()),
            proxy_hostnames: names,
            // It is for trackers and web seeds only.
            proxy_peer_connections: false,
            proxy_tracker_connections: true,
            force_proxy: false,
        }))
    }

    /// Settings that are on and have no equivalent here, in plain words.
    #[must_use]
    pub fn notes(&self) -> Vec<Text> {
        let mut notes = Vec::new();
        if let Some(minutes) = self.idle_limit() {
            notes.push(idle_note(minutes));
        }
        if let Some(dir) = self.incomplete_dir() {
            notes.push(text!("keeps unfinished downloads in {dir}", dir));
        }
        if self.is_on("alt_speed_enabled", false) || self.is_on("alt_speed_time_enabled", false) {
            let speed = |key: &str| self.count(key, 50);
            notes.push(text!(
                "its alternative rates ({down} kB/s down, {up} kB/s up) and their schedule",
                down = speed("alt_speed_down"),
                up = speed("alt_speed_up")
            ));
        }
        if self.peers_per_torrent() != Self::default().peers_per_torrent() {
            notes.push(text!(
                "at most {n} peers for each torrent",
                n = self.peers_per_torrent()
            ));
        }
        for (key, any) in [
            ("bind_address_ipv4", "0.0.0.0"),
            ("bind_address_ipv6", "::"),
        ] {
            if let Some(a) = self.text(key).filter(|a| a != any) {
                notes.push(text!("using only the address {address}", address = a));
            }
        }
        if self.is_on("blocklist_enabled", false) {
            notes.push(text!("its blocklist"));
        }
        if self.text("default_trackers").is_some() {
            notes.push(text!("trackers it adds to public torrents"));
        }
        if self.is_on("watch_dir_enabled", false)
            && let Some(dir) = self.text("watch_dir")
        {
            notes.push(text!("watching {dir} for .torrent files", dir));
        }
        for (key, what) in [
            (
                "script_torrent_added_enabled",
                text!("a script it runs when a torrent is added"),
            ),
            (
                "script_torrent_done_enabled",
                text!("a script it runs when a torrent finishes"),
            ),
            (
                "script_torrent_done_seeding_enabled",
                text!("a script it runs when a torrent is done seeding"),
            ),
        ] {
            if self.is_on(key, false) {
                notes.push(what);
            }
        }
        if let Some(Err(why)) = self.proxy() {
            notes.push(why);
        }
        notes
    }
}

/// Kept in kB/s; 0 can't be told from no limit here, so it isn't carried.
pub(super) fn rate(kilobytes: i64) -> Option<u64> {
    u64::try_from(kilobytes)
        .ok()
        .filter(|&n| n > 0)
        .map(|n| n.saturating_mul(1000))
}

/// Stopping at a ratio. Zero means as soon as it is done: zero is no limit here, and a
/// minute is the nearest there is.
pub(super) fn ratio_limit(ratio: f64) -> SeedLimits {
    SeedLimits {
        ratio: ratio.max(0.0),
        seed_minutes: u32::from(ratio <= 0.0),
        idle_minutes: 0,
        action: SeedLimitAction::Pause,
    }
}

pub(super) fn idle_note(minutes: i64) -> Text {
    text!("stop after {minutes} minutes without activity", minutes)
}
