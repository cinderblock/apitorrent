//! `settings.dat`: one bencoded dictionary. A setting that was never changed isn't in it.

use apitorrent_text::Text;
use std::collections::HashMap;
use std::path::Path;

use apitorrent_bencode::{DecodeOptions, Value};
use apitorrent_types::{SeedLimitAction, SeedLimits};

use super::text;
use crate::files::Files;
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
    /// The settings in `dir`.
    ///
    /// # Errors
    ///
    /// They aren't there, or can't be read.
    pub fn read(files: &Files, dir: &Path) -> std::io::Result<Self> {
        let bytes = files.read(&dir.join("settings.dat"))?;
        let wrong = |why: String| std::io::Error::new(std::io::ErrorKind::InvalidData, why);
        let root = apitorrent_bencode::decode_with(&bytes, &DecodeOptions::lenient())
            .map_err(|e| wrong(e.to_string()))?;
        let root = root
            .as_dict()
            .ok_or_else(|| wrong("it isn't a dictionary".to_owned()))?;
        Ok(Self(
            root.iter()
                .filter_map(|(k, v)| {
                    let v = match v {
                        Value::Int(n) => Setting::Int(*n),
                        Value::Bytes(b) => Setting::Text(text(b).into_owned()),
                        _ => return None,
                    };
                    Some((text(k).into_owned(), v))
                })
                .collect(),
        ))
    }

    fn int(&self, key: &str, default: i64) -> i64 {
        match self.0.get(key) {
            Some(Setting::Int(n)) => *n,
            _ => default,
        }
    }

    fn is_on(&self, key: &str, default: bool) -> bool {
        self.int(key, i64::from(default)) != 0
    }

    /// A setting that isn't empty.
    fn text(&self, key: &str) -> Option<String> {
        match self.0.get(key) {
            Some(Setting::Text(t)) => Some(t.trim().to_owned()).filter(|t| !t.is_empty()),
            _ => None,
        }
    }

    /// A folder that is used only while its own switch is on.
    fn folder(&self, key: &str) -> Option<String> {
        self.is_on(&format!("{key}_flag"), false)
            .then(|| self.text(key))
            .flatten()
    }

    /// A count; 0 and below is none.
    fn count(&self, key: &str, default: i64) -> Option<u32> {
        u32::try_from(self.int(key, default))
            .ok()
            .filter(|&n| n > 0)
    }

    /// The limit on each torrent's peers, for those without one of their own.
    pub(super) fn peers_per_torrent(&self) -> u32 {
        self.count("conns_per_torrent", 50).unwrap_or(0)
    }

    /// Peers a torrent uploads to at once, for those without a number of their own.
    pub(super) fn slots_per_torrent(&self) -> u32 {
        self.count("ul_slots_per_torrent", 4).unwrap_or(0)
    }

    /// Unfinished files have an ending after their names.
    pub(super) fn marks_unfinished(&self) -> bool {
        self.is_on("append_incomplete", false)
    }

    /// Each file's first and last pieces go first.
    pub(super) fn first_last(&self) -> bool {
        self.is_on("bt.prio_first_last_piece", false)
    }

    /// Where it keeps the `.torrent` files, when that is apart from its other files.
    pub(super) fn torrent_files(&self) -> Option<String> {
        self.folder("dir_torrent_files")
    }

    /// Where a torrent that is in `save` now goes once it finishes.
    pub(super) fn move_completed(&self, save: &str, label: Option<&str>) -> Option<String> {
        let to = self.folder("dir_completed_download")?;
        // Only those in the folder for new downloads, unless that is turned off.
        if self.is_on("move_if_defdir", true) {
            let from = self.folder("dir_active_download")?;
            if !same_path(&from, save) && under(&from, save).is_none() {
                return None;
            }
        }
        match label.filter(|_| self.is_on("dir_add_label", false)) {
            Some(label) => {
                let separator = if to.contains('\\') { '\\' } else { '/' };
                Some(format!(
                    "{}{separator}{label}",
                    to.trim_end_matches(['/', '\\'])
                ))
            }
            None => Some(to),
        }
    }

    /// When a torrent has seeded enough, for those without a goal of their own.
    pub(super) fn goal(&self) -> Goal {
        Goal {
            ratio: self.int("seed_ratio", 2000),
            seconds: self.int("seed_time", 0),
            seeds: self.int("seed_num", 0),
        }
    }

    /// Whether a torrent stops once it has seeded enough. Otherwise it goes on, at a lower
    /// rate or after the others.
    pub(super) fn stops_at_goal(&self) -> bool {
        self.is_on("seed_prio_limitul_flag", false) && self.int("seed_prio_limitul", 4) == 0
    }

    /// What apitorrent can use of them.
    #[must_use]
    pub fn neutral(&self) -> ClientSettings {
        let rate = |key: &str| self.count(key, 0).map(|n| u64::from(n) * 1024);
        ClientSettings {
            download_location: self.folder("dir_active_download"),
            max_download_rate: rate("max_dl_rate"),
            max_upload_rate: rate("max_ul_rate"),
            max_connections: self.count("conns_globally", 200),
            max_active_downloading: self.count("max_active_downloads", 5),
            max_active_seeding: None,
            max_active_limit: self.count("max_active_torrent", 8),
            // It counts only those faster than its `queue.slow_*_threshold`.
            dont_count_slow: true,
            seed_limits: self
                .stops_at_goal()
                .then(|| self.goal().limits().ok().flatten())
                .flatten(),
            encryption: self.encryption(),
            discovery: ["dht", "lsd", "upnp", "natpmp"].map(|key| self.is_on(key, true)),
            proxy: self.proxy(),
            move_completed: self.folder("dir_completed_download"),
        }
    }

    fn encryption(&self) -> ClientEncryption {
        ClientEncryption {
            in_policy: u8::from(self.is_on("encryption_allow_legacy", true)),
            out_policy: match self.int("encryption_mode", 0) {
                2 => 0,
                1 => 1,
                _ => 2,
            },
            level: 2,
        }
    }

    fn proxy(&self) -> Option<ClientProxy> {
        let kind = match self.int("proxy.type", 0) {
            1 => ClientProxyKind::Socks4,
            2 => ClientProxyKind::Socks5,
            3 | 4 => ClientProxyKind::Http,
            _ => return None,
        };
        let login = |key: &str| {
            self.is_on("proxy.auth", false)
                .then(|| self.text(key))
                .flatten()
                .unwrap_or_default()
        };
        Some(ClientProxy {
            kind,
            hostname: self.text("proxy.proxy")?,
            port: u16::try_from(self.int("proxy.port", 8080)).ok()?,
            username: login("proxy.username"),
            password: login("proxy.password"),
            proxy_hostnames: self.is_on("proxy.resolve", false),
            proxy_peer_connections: self.is_on("proxy.p2p", false),
            proxy_tracker_connections: true,
            force_proxy: false,
        })
    }

    /// Settings that are on and have no equivalent here, in plain words.
    pub(super) fn notes(&self, files: &Files, dir: &Path) -> Vec<Text> {
        let mut notes = Vec::new();
        if self.stops_at_goal() {
            notes.extend(self.goal().limits().err());
        } else if self.is_on("seed_prio_limitul_flag", false) {
            notes.push(text!(
                "uploading at {rate} KiB/s once a torrent has seeded enough",
                rate = self.int("seed_prio_limitul", 4)
            ));
        }
        if self.is_on("dir_add_label", false) && self.folder("dir_completed_download").is_some() {
            notes.push(text!(
                "a folder for each label inside the folder for completed files"
            ));
        }
        if self.is_on("max_ul_rate_seed_flag", false) {
            notes.push(match self.int("max_ul_rate_seed", 0) {
                n if n > 0 => text!(
                    "its other upload rate while nothing downloads ({n} KiB/s)",
                    n
                ),
                _ => text!("its other upload rate while nothing downloads (no limit)"),
            });
        }
        for (key, default) in [("conns_per_torrent", 50), ("ul_slots_per_torrent", 4)] {
            if let Some(n) = self
                .count(key, default)
                .filter(|&n| i64::from(n) != default)
            {
                notes.push(if key == "conns_per_torrent" {
                    text!("at most {n} peers for each torrent", n)
                } else {
                    text!("at most {n} upload slots for each torrent", n)
                });
            }
        }
        if let Some(address) = self.text("net.bind_ip") {
            notes.push(text!("using only the address {address}", address));
        }
        if self.is_on("ipfilter.enable", true) && files.is_file(&dir.join("ipfilter.dat")) {
            notes.push(text!("its IP filter"));
        }
        if let Some(watched) = self.folder("dir_autoload") {
            notes.push(text!("watching {watched} for .torrent files", watched));
        }
        for (key, what) in [
            ("sched_enable", text!("its schedule")),
            ("multi_day_transfer_limit_en", text!("its transfer cap")),
        ] {
            if self.is_on(key, false) {
                notes.push(what);
            }
        }
        for (key, what) in [
            (
                "finish_cmd",
                text!("a program it runs when a torrent finishes"),
            ),
            (
                "state_cmd",
                text!("a program it runs when a torrent changes state"),
            ),
        ] {
            if self.text(key).is_some() {
                notes.push(what);
            }
        }
        notes
    }
}

/// When a torrent has seeded enough: once *all* of these are reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Goal {
    /// In thousandths. 0 doesn't count, and below that it is never reached.
    pub ratio: i64,
    /// 0 doesn't count.
    pub seconds: i64,
    /// This many other seeds. 0 doesn't count.
    pub seeds: i64,
}

impl Goal {
    /// It as limits here, where any one of them is enough; `None` when it is never reached.
    ///
    /// # Errors
    ///
    /// They can't say the same: what it is, in plain words.
    #[allow(clippy::cast_precision_loss, reason = "a ratio is small")]
    pub(super) fn limits(self) -> Result<Option<SeedLimits>, Text> {
        if self.ratio < 0 {
            return Ok(None);
        }
        let ratio = self.ratio as f64 / 1000.0;
        let minutes =
            u32::try_from(self.seconds.max(0).unsigned_abs().div_ceil(60)).unwrap_or(u32::MAX);
        let mut parts = Vec::new();
        if self.ratio > 0 {
            parts.push(text!("a ratio of {ratio}", ratio));
        }
        if minutes > 0 {
            parts.push(text!("{minutes} minutes of seeding", minutes));
        }
        if self.seeds > 0 {
            parts.push(text!(
                "{count, plural, one {# other seed} other {# other seeds}}",
                count = self.seeds
            ));
        }
        if parts.len() > 1 || self.seeds > 0 {
            return Err(text!(
                "stop after {parts}",
                parts = apitorrent_text::all_of(parts)
            ));
        }
        Ok(Some(SeedLimits {
            ratio,
            // With nothing to reach it stops as soon as it is done. Zero is no limit here, and
            // a minute is the nearest there is.
            seed_minutes: if parts.is_empty() { 1 } else { minutes },
            idle_minutes: 0,
            action: SeedLimitAction::Pause,
        }))
    }
}
