//! Copying the database for a backup, and reading it back from one. See `crate::backup`.

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::LazyLock;

use apitorrent_types::filters::SavedFilter;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::ssl::CertificateFiles;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};

use super::cross_seed::MatchRow;
use super::transfer::{Moved, TotalsRow};
use super::{Database, ImportedRow, MIGRATIONS, from_i64, to_i64};
use crate::Key;
use crate::backup::secrets::Stripper;
use crate::seeding::SeedState;
use crate::watch_folders::Stamp;

/// What a backup holds; every other table is emptied. A new table goes here, or in
/// `LEFT_OUT` with a reason: a test looks.
const TABLES: &[&str] = &[
    "torrents",
    "spaces",
    "seeding",
    "superseded",
    "imported",
    "unpacks",
    "certificates",
    "meta",
    "saved_filters",
    "downloads",
    "download_posts",
    "server_logins",
    "news_servers",
    "library_folders",
    "watched_files",
    "transfer_totals",
    "transfer_history",
    "file_reuse",
    "cross_seed_searches",
    "cross_seed_compared",
    "cross_seed_matches",
    TRASH,
];

/// Only if that was asked for.
const TRASH: &str = "trash";

/// What a backup doesn't hold, and why.
#[cfg(test)]
const LEFT_OUT: &[(&str, &str)] = &[
    ("fingerprints", "found out again from the files"),
    ("library_files", "found out again by the next scan"),
    ("file_moves", "under way: it is about files as they are now"),
    (
        "moves",
        "under way: it is about another client as it is now",
    ),
    ("move_torrents", "under way, with `moves`"),
    (
        "followed_clients",
        "about a client on this machine, which a restored server may not be on",
    ),
    ("followed_torrents", "with `followed_clients`"),
    ("followed_take_overs", "with `followed_clients`"),
];

/// What a backup holds of `meta`, beside the settings, and whether that is a secret.
const META: &[(&str, bool)] = &[
    (crate::media::IDENTITY_KEY, true),
    (crate::media::servers::SERVERS_KEY, true),
    (crate::i2p::ALONE_KEY, true),
    (crate::i2p::MIXED_KEY, true),
    (crate::speeds::SWITCH_KEY, false),
    (crate::library_index::TOTALS_KEY, false),
];

/// What a backup doesn't hold of `meta`, and why.
#[cfg(test)]
const META_LEFT_OUT: &[(&str, &str)] = &[
    (crate::DHT_STATE_KEY, "found out again in minutes"),
    (crate::WEB_INTERFACES_KEY, "about this machine"),
    (crate::COMPLETED_FILLED_KEY, "a step of an update"),
];

/// The schema this build writes.
pub(crate) const SCHEMA: usize = MIGRATIONS.len();

/// Copy what a backup holds from the database at `from`, which may be in use, to a new file:
/// all of it as it is at one moment. In `meta` the key `settings` gets the value `now`.
/// `trash`: with what is in the trash. `without` leaves out secrets. Returns how many torrents
/// it has.
pub(crate) fn copy(
    from: &Path,
    to: &Path,
    settings: &str,
    now: &str,
    trash: bool,
    without: Option<Stripper>,
) -> rusqlite::Result<u32> {
    // Its own connection: the server goes on writing meanwhile.
    let live = Connection::open_with_flags(
        from,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    live.busy_timeout(std::time::Duration::from_secs(30))?;
    live.execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
    drop(live);
    let copy = Connection::open(to)?;
    // One file, without a log beside it.
    copy.pragma_update(None, "journal_mode", "DELETE")?;
    let tables: Vec<String> = copy
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for t in tables {
        let held = TABLES.contains(&t.as_str()) && (trash || t != TRASH);
        if !t.starts_with("sqlite_") && !held {
            copy.execute(&format!("DELETE FROM \"{t}\""), [])?;
        }
    }
    let keys: Vec<String> = copy
        .prepare("SELECT key FROM meta")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for key in keys {
        let held = META
            .iter()
            .any(|(k, secret)| *k == key && !(*secret && without.is_some()));
        if !held {
            copy.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        }
    }
    copy.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)",
        [settings, now],
    )?;
    if let Some(mut without) = without {
        strip(&copy, &mut without)?;
    }
    // What was deleted isn't in the file any more.
    copy.execute_batch("VACUUM")?;
    let torrents = copy.query_row("SELECT COUNT(*) FROM torrents", [], |r| r.get(0))?;
    copy.close().map_err(|(_, e)| e)?;
    Ok(torrents)
}

/// Take passwords, passkeys, and private keys out of a copy.
fn strip(copy: &Connection, without: &mut Stripper) -> rusqlite::Result<()> {
    let tx = copy.unchecked_transaction()?;
    tx.execute("DELETE FROM certificates", [])?;
    tx.execute("DELETE FROM server_logins", [])?;
    strip_downloads(&tx, without)?;
    rewrite(&tx, "news_servers", "config", |c| {
        let mut c: serde_json::Value = serde_json::from_str(c).ok()?;
        *c.get_mut("password")? = "".into();
        Some(c.to_string())
    })?;
    rewrite(&tx, "saved_filters", "filters", |f| without.json_text(f))?;
    rewrite(&tx, "cross_seed_matches", "record", |r| {
        without.json_text(r)
    })?;
    let matches: Vec<i64> = tx
        .prepare("SELECT rowid FROM cross_seed_matches")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for row in matches {
        let of = "FROM cross_seed_matches WHERE rowid = ?1";
        let file: Vec<u8> = tx.query_row(&format!("SELECT file {of}"), [row], |r| r.get(0))?;
        match without.torrent(&file) {
            Some(file) => tx.execute(
                "UPDATE cross_seed_matches SET file = ?2 WHERE rowid = ?1",
                params![row, file],
            )?,
            None => tx.execute(&format!("DELETE {of}"), [row])?,
        };
    }
    let spaces: Vec<(i64, String)> = tx
        .prepare("SELECT id, settings FROM spaces")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, settings) in spaces {
        // Settings that aren't JSON aren't read either.
        let settings = without.json_text(&settings).unwrap_or_else(|| "{}".into());
        tx.execute(
            "UPDATE spaces SET settings = ?2 WHERE id = ?1",
            params![id, settings],
        )?;
    }
    let rows: Vec<i64> = tx
        .prepare("SELECT rowid FROM torrents")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut read = tx
        .prepare("SELECT torrent, trackers, magnet, file_options FROM torrents WHERE rowid = ?1")?;
    let mut write = tx.prepare(
        "UPDATE torrents SET torrent = ?2, trackers = ?3, magnet = ?4, file_options = ?5
         WHERE rowid = ?1",
    )?;
    for row in rows {
        let (torrent, trackers, magnet, options) = read.query_row([row], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        // One that can't be read couldn't be restored either.
        let torrent = if torrent.is_empty() {
            torrent
        } else {
            without.torrent(&torrent).unwrap_or_default()
        };
        let trackers = trackers.and_then(|t| without.json_text(&t));
        let magnet = magnet.map(|m| without.magnet(&m));
        let options = options.and_then(|o| {
            let mut o: serde_json::Value = serde_json::from_str(&o).ok()?;
            o.as_object_mut()?.remove("archivePassword");
            without.json(&mut o);
            Some(o.to_string())
        });
        write.execute(params![row, torrent, trackers, magnet, options])?;
    }
    drop((read, write));
    tx.commit()
}

/// Change each text in a column. Rows with one that `new` can't change go.
fn rewrite(
    copy: &Connection,
    table: &str,
    column: &str,
    mut new: impl FnMut(&str) -> Option<String>,
) -> rusqlite::Result<()> {
    let texts: HashSet<String> = copy
        .prepare(&format!("SELECT {column} FROM {table}"))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for old in texts {
        match new(&old) {
            Some(new) => copy.execute(
                &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                [old, new],
            )?,
            None => copy.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [old])?,
        };
    }
    Ok(())
}

fn strip_downloads(copy: &Connection, without: &mut Stripper) -> rusqlite::Result<()> {
    // A problem may quote an address.
    copy.execute(
        "UPDATE downloads SET login = NULL, password = NULL, problem = NULL",
        [],
    )?;
    rewrite(copy, "downloads", "url", |url| {
        Some(without.text(url).unwrap_or_else(|| url.to_owned()))
    })?;
    let posts: Vec<String> = copy
        .prepare("SELECT download_id FROM download_posts")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in posts {
        let nzb: Vec<u8> = copy.query_row(
            "SELECT nzb FROM download_posts WHERE download_id = ?1",
            [&id],
            |r| r.get(0),
        )?;
        match without_password(&nzb) {
            Some(nzb) => copy.execute(
                "UPDATE download_posts SET nzb = ?2 WHERE download_id = ?1",
                params![id, nzb],
            )?,
            None => copy.execute("DELETE FROM download_posts WHERE download_id = ?1", [id])?,
        };
    }
    Ok(())
}

/// A gzipped NZB file without the password of its archives. `None` when it can't be read.
fn without_password(nzb: &[u8]) -> Option<Vec<u8>> {
    static PASSWORD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?is)(<meta\s[^>]*type\s*=\s*["']\s*password\s*["'][^>]*>).*?(</meta\s*>)"#,
        )
        .expect("a fixed pattern")
    });
    let mut text = String::new();
    GzDecoder::new(nzb).read_to_string(&mut text).ok()?;
    let text = PASSWORD.replace_all(&text, "$1$2");
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(text.as_bytes()).ok()?;
    gzip.finish().ok()
}

/// What is stored about a torrent beside its row.
#[derive(Debug)]
pub(crate) struct Extras {
    pub seed: SeedState,
    /// As JSON.
    pub files: Option<String>,
    pub forced: bool,
    pub imported: Option<ImportedRow>,
    /// By which torrent, and whether that is a newer version of it.
    pub superseded: Option<(String, bool)>,
    /// Its archives, and how each is doing, as JSON.
    pub unpacks: Vec<(String, String)>,
    pub certificate: Option<CertificateFiles>,
}

impl Database {
    /// Open the database of a backup, which may come from anywhere, and bring it up to date.
    pub(crate) fn open_backup(path: &Path) -> Result<Self, Text> {
        let unreadable = |e: rusqlite::Error| text!("its database can't be read"; e);
        let conn = Connection::open(path).map_err(unreadable)?;
        conn.pragma_update(None, "trusted_schema", "OFF")
            .map_err(unreadable)?;
        let sound: String = conn
            .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
            .map_err(unreadable)?;
        if sound != "ok" {
            return Err(text!("its database is damaged: {sound}", sound));
        }
        // A copy of ours has neither.
        let code: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('trigger', 'view')",
                [],
                |r| r.get(0),
            )
            .map_err(unreadable)?;
        if code > 0 {
            return Err(text!("apitorrent didn't make its database"));
        }
        Self::init(conn).map_err(unreadable)
    }

    /// Every torrent's key and name, in the order they are restored in: of a torrent in
    /// several spaces, the entry with resume data first (see `Core::restore`).
    pub(crate) fn torrent_names(&self) -> rusqlite::Result<Vec<(Key, String)>> {
        self.conn
            .prepare(
                "SELECT space_id, id, name FROM torrents
                 ORDER BY have IS NULL, queue_position, added_at, space_id",
            )?
            .query_map([], |r| {
                Ok((Key::new(r.get(0)?, r.get::<_, String>(1)?), r.get(2)?))
            })?
            .collect()
    }

    pub(crate) fn save_path(&self, key: &Key) -> rusqlite::Result<String> {
        self.conn
            .prepare_cached("SELECT save_path FROM torrents WHERE space_id = ?1 AND id = ?2")?
            .query_row(params![key.space, key.id], |r| r.get(0))
    }

    pub(crate) fn torrent_extras(&self, key: &Key) -> rusqlite::Result<Extras> {
        let of = params![key.space, key.id];
        let seed = self
            .conn
            .prepare_cached(
                "SELECT seed_secs, limits, reached, idle_secs FROM seeding
                 WHERE space_id = ?1 AND torrent = ?2",
            )?
            .query_row(of, |r| {
                let limits: Option<String> = r.get(1)?;
                Ok(SeedState {
                    seed_ms: u64::try_from(r.get::<_, i64>(0)?)
                        .unwrap_or(0)
                        .saturating_mul(1000),
                    limits: limits.and_then(|l| serde_json::from_str(&l).ok()),
                    reached: r.get::<_, i64>(2)? != 0,
                    idle_ms: u64::try_from(r.get::<_, i64>(3)?)
                        .unwrap_or(0)
                        .saturating_mul(1000),
                    uploaded: None,
                })
            })
            .optional()?
            .unwrap_or_default();
        let (files, forced) = self
            .conn
            .prepare_cached(
                "SELECT file_options, forced FROM torrents WHERE space_id = ?1 AND id = ?2",
            )?
            .query_row(of, |r| Ok((r.get(0)?, r.get(1)?)))?;
        let superseded = self
            .conn
            .prepare_cached(
                "SELECT by_torrent, is_update FROM superseded
                 WHERE space_id = ?1 AND torrent = ?2",
            )?
            .query_row(of, |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let unpacks = self
            .conn
            .prepare_cached(
                "SELECT archive, record FROM unpacks WHERE space_id = ?1 AND torrent = ?2
                 ORDER BY archive",
            )?
            .query_map(of, |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Extras {
            unpacks,
            certificate: self.certificate(key)?,
            seed,
            files,
            forced,
            imported: self.imported_one(key)?,
            superseded,
        })
    }

    /// Everyone's saved filters, with their space and user.
    pub(crate) fn all_saved_filters(
        &self,
    ) -> rusqlite::Result<Vec<(SpaceId, String, SavedFilter)>> {
        let whose: Vec<(SpaceId, String)> = self
            .conn
            .prepare("SELECT DISTINCT space_id, user_id FROM saved_filters ORDER BY 1, 2")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for (space, user) in whose {
            let of = self.saved_filters(space, &user)?;
            out.extend(of.into_iter().map(|f| (space, user.clone(), f)));
        }
        Ok(out)
    }

    /// Every file in a watch folder that was dealt with: its folder, and its name.
    pub(crate) fn all_watched_files(&self) -> rusqlite::Result<Vec<(String, String, Stamp)>> {
        self.conn
            .prepare("SELECT folder, name, size, modified FROM watched_files")?
            .query_map([], |r| {
                let stamp = Stamp {
                    size: from_i64(r.get(2)?),
                    modified: r.get(3)?,
                };
                Ok((r.get(0)?, r.get(1)?, stamp))
            })?
            .collect()
    }

    /// The whole history of transfers.
    pub(crate) fn all_transfers(&self) -> rusqlite::Result<Vec<HistoryRow>> {
        self.conn
            .prepare("SELECT width, space_id, start, downloaded, uploaded FROM transfer_history")?
            .query_map([], |r| {
                Ok(HistoryRow {
                    width: r.get(0)?,
                    space: r.get(1)?,
                    start: r.get(2)?,
                    moved: Moved {
                        downloaded: from_i64(r.get(3)?),
                        uploaded: from_i64(r.get(4)?),
                    },
                })
            })?
            .collect()
    }

    /// Add what was transferred before counting began here, all of it or nothing.
    pub(crate) fn add_earlier_transfers(
        &mut self,
        totals: &BTreeMap<SpaceId, TotalsRow>,
        history: &[HistoryRow],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for (space, t) in totals {
            tx.execute(
                "INSERT INTO transfer_totals (space_id, since, downloaded, uploaded,
                     start_downloaded, start_uploaded)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (space_id) DO UPDATE SET
                     since = excluded.since,
                     downloaded = downloaded + excluded.downloaded,
                     uploaded = uploaded + excluded.uploaded,
                     start_downloaded = start_downloaded + excluded.start_downloaded,
                     start_uploaded = start_uploaded + excluded.start_uploaded",
                params![
                    space,
                    t.since,
                    to_i64(t.moved.downloaded),
                    to_i64(t.moved.uploaded),
                    to_i64(t.start.downloaded),
                    to_i64(t.start.uploaded),
                ],
            )?;
        }
        for h in history {
            tx.execute(
                "INSERT INTO transfer_history (width, space_id, start, downloaded, uploaded)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (width, space_id, start) DO UPDATE SET
                     downloaded = downloaded + excluded.downloaded,
                     uploaded = uploaded + excluded.uploaded",
                params![
                    h.width,
                    h.space,
                    h.start,
                    to_i64(h.moved.downloaded),
                    to_i64(h.moved.uploaded),
                ],
            )?;
        }
        tx.commit()
    }

    /// Every result that was compared with a torrent, and when.
    pub(crate) fn all_cross_seed_compared(&self) -> rusqlite::Result<Vec<(Key, String, i64)>> {
        self.conn
            .prepare("SELECT space_id, torrent, result, at FROM cross_seed_compared")?
            .query_map([], |r| {
                let key = Key::new(r.get(0)?, r.get::<_, String>(1)?);
                Ok((key, r.get(2)?, r.get(3)?))
            })?
            .collect()
    }

    /// Add what searches for cross-seeds found before. What is known here stays.
    pub(crate) fn add_cross_seeds(&self, saved: &SavedCrossSeeds) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (table, column, rows) in [
            ("cross_seed_searches", "indexer", &saved.searches),
            ("cross_seed_compared", "result", &saved.compared),
        ] {
            let mut add = tx.prepare(&format!(
                "INSERT OR IGNORE INTO {table} (space_id, torrent, {column}, at)
                 VALUES (?1, ?2, ?3, ?4)"
            ))?;
            for (key, what, at) in rows {
                add.execute(params![key.space, key.id, what, at])?;
            }
        }
        for (m, file) in &saved.matches {
            tx.execute(
                "INSERT OR IGNORE INTO cross_seed_matches (space_id, torrent, id, record, file)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![m.key.space, m.key.id, m.id, m.record, file],
            )?;
        }
        tx.commit()
    }
}

/// What moved in a stretch of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HistoryRow {
    /// How long that is, and when it starts, in seconds.
    pub width: i64,
    pub start: i64,
    pub space: SpaceId,
    pub moved: Moved,
}

/// What searches for cross-seeds found.
#[derive(Debug, Default)]
pub(crate) struct SavedCrossSeeds {
    /// By indexer, and when.
    pub searches: Vec<(Key, String, i64)>,
    /// By result, and when.
    pub compared: Vec<(Key, String, i64)>,
    /// With their `.torrent` files.
    pub matches: Vec<(MatchRow, Vec<u8>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_decided_about_every_table() {
        let db = Database::open_in_memory().unwrap();
        let mut there: Vec<String> = db
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        there.retain(|t| !t.starts_with("sqlite_"));
        there.sort();
        let mut decided: Vec<&str> = TABLES.to_vec();
        decided.extend(LEFT_OUT.iter().map(|(t, _)| *t));
        decided.sort_unstable();
        assert_eq!(
            there, decided,
            "a table is in a backup (TABLES), or isn't for a reason (LEFT_OUT)"
        );
    }

    /// Every key of `meta` is a constant whose name ends in `_KEY`.
    #[test]
    fn someone_decided_about_every_key() {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let at = e.unwrap().path();
                if at.is_dir() {
                    walk(&at, out);
                } else if at.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&at).unwrap();
                    let mark = "_KEY: &str = \"";
                    let keys = text.split(mark).skip(1);
                    out.extend(keys.filter_map(|t| Some(t.split_once('"')?.0.to_owned())));
                }
            }
        }
        let mut there = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut there,
        );
        there.sort();
        let mut decided: Vec<&str> = META.iter().map(|(k, _)| *k).collect();
        decided.push(crate::SETTINGS_KEY);
        decided.extend(META_LEFT_OUT.iter().map(|(k, _)| *k));
        decided.sort_unstable();
        assert_eq!(there, decided);
    }

    #[test]
    fn a_post_without_its_password() {
        let pack = |s: &str| {
            let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
            gzip.write_all(s.as_bytes()).unwrap();
            gzip.finish().unwrap()
        };
        let nzb = r#"<nzb><head><meta type="title">a</meta><META  type='password' >s3&amp;
            t</META></head><file/></nzb>"#;
        let without = without_password(&pack(nzb)).unwrap();
        let mut text = String::new();
        GzDecoder::new(&*without).read_to_string(&mut text).unwrap();
        assert!(!text.contains("s3"), "{text}");
        assert!(
            text.contains(">a</meta>") && text.contains("<file/>"),
            "{text}"
        );
        assert_eq!(without_password(b"nonsense"), None);
    }
}
