//! Copying the database for a backup, and reading it back from one. See `crate::backup`.

use std::path::Path;

use apitorrent_types::ssl::CertificateFiles;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};

use super::{Database, ImportedRow, MIGRATIONS};
use crate::Key;
use crate::backup::secrets::Stripper;
use crate::seeding::SeedState;

/// What a backup holds; every other table is emptied. New tables stay out until someone puts
/// them here.
const TABLES: [&str; 8] = [
    "torrents",
    "spaces",
    "seeding",
    "superseded",
    "imported",
    "unpacks",
    "certificates",
    "meta",
];

/// The schema this build writes.
pub(crate) const SCHEMA: usize = MIGRATIONS.len();

/// Copy what a backup holds from the database at `from`, which may be in use, to a new file:
/// all of it as it is at one moment. Of `meta` it has only the key `settings`, with the value
/// `now`. `without` leaves out secrets. Returns how many torrents it has.
pub(crate) fn copy(
    from: &Path,
    to: &Path,
    settings: &str,
    now: &str,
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
        if !t.starts_with("sqlite_") && !TABLES.contains(&t.as_str()) {
            copy.execute(&format!("DELETE FROM \"{t}\""), [])?;
        }
    }
    copy.execute("DELETE FROM meta", [])?;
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
    pub(crate) fn open_backup(path: &Path) -> Result<Self, String> {
        let unreadable = |e: rusqlite::Error| format!("its database can't be read: {e}");
        let conn = Connection::open(path).map_err(unreadable)?;
        conn.pragma_update(None, "trusted_schema", "OFF")
            .map_err(unreadable)?;
        let sound: String = conn
            .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
            .map_err(unreadable)?;
        if sound != "ok" {
            return Err(format!("its database is damaged: {sound}"));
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
            return Err("apitorrent didn't make its database".into());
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
}
