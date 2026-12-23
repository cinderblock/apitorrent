//! Settings stored by earlier builds, which could present as another client to some
//! trackers (client identity rules). apitorrent now always announces as itself, so a
//! torrent such a rule covered would start announcing as apitorrent to a tracker that may
//! not list it. Each of those torrents is paused once, and the error log names the
//! trackers to check before resuming them; then the rules are dropped from the stored
//! settings.

use apitorrent_metainfo::Torrent;
use serde_json::Value;

use crate::client_import::tracker_host;
use crate::db::{Database, TorrentRow};
use crate::{Key, SETTINGS_KEY};

/// Which torrents the stored rules covered.
#[derive(Debug, Default, PartialEq, Eq)]
struct Covered {
    /// The default wasn't apitorrent: every torrent no rule set back to apitorrent.
    all: bool,
    /// Host patterns (`tracker.example.org`, `*.example.org`) that presented as another
    /// client.
    hosts: Vec<String>,
    /// Host patterns that presented as apitorrent.
    apitorrent: Vec<String>,
}

impl Covered {
    fn from_settings(identity: &Value) -> Self {
        let other = |id: Option<&Value>| {
            id.and_then(|i| i.get("client"))
                .and_then(Value::as_str)
                .is_some_and(|c| c != "apitorrent")
        };
        let mut out = Self {
            all: other(identity.get("default")),
            ..Self::default()
        };
        for rule in identity
            .get("rules")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(host) = rule.get("host").and_then(Value::as_str) else {
                continue;
            };
            let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
            if other(rule.get("identity")) {
                out.hosts.push(host);
            } else {
                out.apitorrent.push(host);
            }
        }
        out
    }

    fn is_empty(&self) -> bool {
        !self.all && self.hosts.is_empty()
    }

    /// Whether a torrent with trackers on these hosts may have presented as another
    /// client: a rule for another client matches one of them, or the default was another
    /// client and no apitorrent rule matches. Rule order is ignored, so this errs toward
    /// pausing.
    fn covers(&self, hosts: &[String]) -> bool {
        let matches = |pattern: &str| {
            hosts.iter().any(|h| match pattern.strip_prefix("*.") {
                Some(domain) => {
                    h == domain || h.strip_suffix(domain).is_some_and(|f| f.ends_with('.'))
                }
                None => h == pattern,
            })
        };
        if self.hosts.iter().any(|p| matches(p)) {
            return true;
        }
        self.all && !self.apitorrent.iter().any(|p| matches(p))
    }
}

/// The hosts of a stored torrent's trackers: its own list when it has one, else the
/// .torrent's. A magnet without trackers of its own has none.
fn tracker_hosts(row: &TorrentRow) -> Vec<String> {
    let tiers = row
        .trackers
        .as_deref()
        .and_then(|t| serde_json::from_str::<Vec<Vec<String>>>(t).ok())
        .or_else(|| Torrent::from_bytes(&row.torrent).ok().map(|t| t.trackers))
        .unwrap_or_default();
    tiers
        .iter()
        .flatten()
        .filter_map(|u| tracker_host(u))
        .collect()
}

/// Pause the torrents stored identity rules covered, and drop the rules. Does nothing
/// once they are gone. Returns the torrents it paused.
pub(crate) fn retire(db: &Database) -> rusqlite::Result<Vec<Key>> {
    let Some(stored) = db.meta(SETTINGS_KEY)? else {
        return Ok(Vec::new());
    };
    // Settings that don't parse are the startup's to report.
    let Ok(mut settings) = serde_json::from_str::<Value>(&stored) else {
        return Ok(Vec::new());
    };
    let Some(identity) = settings.as_object_mut().and_then(|o| o.remove("identity")) else {
        return Ok(Vec::new());
    };
    let covered = Covered::from_settings(&identity);
    let mut paused = Vec::new();
    if !covered.is_empty() {
        for row in db.torrents()? {
            if row.paused || !covered.covers(&tracker_hosts(&row)) {
                continue;
            }
            let key = Key::new(row.space, row.id.clone());
            db.set_paused(&key, true)?;
            paused.push(key);
        }
        let mut hosts = covered.hosts.clone();
        if covered.all {
            hosts.push("every other tracker".to_owned());
        }
        tracing::error!(
            trackers = ?hosts,
            paused = paused.len(),
            "client identity rules were removed: torrents that announced as another client to \
             these trackers are paused. Check that each allows apitorrent before resuming."
        );
    }
    db.set_meta(SETTINGS_KEY, &settings.to_string())?;
    Ok(paused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, trackers: &[&str]) -> TorrentRow {
        TorrentRow {
            space: 1,
            id: id.into(),
            info_hash_v1: Some(id.into()),
            info_hash_v2: None,
            name: id.into(),
            torrent: Vec::new(),
            save_path: "/downloads".into(),
            label: None,
            tags: Vec::new(),
            added_at: 1,
            completed: crate::db::Completed::NotYet,
            paused: false,
            have: None,
            file_priorities: None,
            downloaded_total: 0,
            uploaded_total: 0,
            placements: None,
            held_path: None,
            unwanted_policy: 0,
            queue_position: 0,
            download_rate: 0,
            upload_rate: 0,
            max_connections: None,
            upload_slots: None,
            network: apitorrent_types::i2p::TorrentNetwork::Internet,
            magnet: None,
            naming: 0,
            linked: None,
            file_paths: None,
            trackers: Some(serde_json::to_string(&[trackers]).unwrap()),
        }
    }

    fn paused(db: &Database) -> Vec<String> {
        let mut out: Vec<String> = db
            .torrents()
            .unwrap()
            .into_iter()
            .filter(|r| r.paused)
            .map(|r| r.id)
            .collect();
        out.sort();
        out
    }

    #[test]
    fn covered_torrents_are_paused_once_and_the_rules_dropped() {
        let db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row(
            "deluge",
            &["https://Tracker.Example.org./pk/announce"],
        ))
        .unwrap();
        db.insert_torrent(&row("sub", &["udp://a.other.example:1337"]))
            .unwrap();
        db.insert_torrent(&row("own", &["https://mine.example/announce"]))
            .unwrap();
        db.insert_torrent(&row("public", &["udp://open.example:6969"]))
            .unwrap();
        let stored = r#"{"downloadRate":5,"identity":{"default":{"client":"apitorrent"},"rules":[
            {"host":"tracker.example.org","identity":{"client":"deluge","version":"2.1.1","libtorrent":"2.0.10.0"}},
            {"host":"*.other.example","identity":{"client":"transmission","version":"4.0.6"}},
            {"host":"mine.example","identity":{"client":"apitorrent"}}]}}"#;
        db.set_meta(SETTINGS_KEY, stored).unwrap();

        let keys = retire(&db).unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(paused(&db), ["deluge", "sub"]);
        let left: Value = serde_json::from_str(&db.meta(SETTINGS_KEY).unwrap().unwrap()).unwrap();
        assert_eq!(left, serde_json::json!({ "downloadRate": 5 }));

        // Resumed by hand afterwards: not paused again.
        db.set_paused(&Key::new(1, "deluge"), false).unwrap();
        assert!(retire(&db).unwrap().is_empty());
        assert_eq!(paused(&db), ["sub"]);
    }

    #[test]
    fn a_default_identity_covers_everything_but_apitorrent_rules() {
        let db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row("a", &["udp://a.example:1"]))
            .unwrap();
        db.insert_torrent(&row("b", &["udp://b.example:1"]))
            .unwrap();
        let stored = r#"{"identity":{"default":{"client":"qBittorrent","version":"4.6.5"},"rules":[
            {"host":"b.example","identity":{"client":"apitorrent"}}]}}"#;
        db.set_meta(SETTINGS_KEY, stored).unwrap();
        retire(&db).unwrap();
        assert_eq!(paused(&db), ["a"]);
    }

    #[test]
    fn settings_without_rules_only_lose_the_field() {
        let db = Database::open_in_memory().unwrap();
        db.insert_torrent(&row("a", &["udp://a.example:1"]))
            .unwrap();
        db.set_meta(
            SETTINGS_KEY,
            r#"{"identity":{"default":{"client":"apitorrent"},"rules":[]}}"#,
        )
        .unwrap();
        assert!(retire(&db).unwrap().is_empty());
        assert!(paused(&db).is_empty());
        assert_eq!(db.meta(SETTINGS_KEY).unwrap().as_deref(), Some("{}"));
    }
}
