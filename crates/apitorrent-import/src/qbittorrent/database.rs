//! qBittorrent's SQLite store, `torrents.db`: one row a torrent, with libtorrent's resume
//! data, the metadata, and qBittorrent's own options in columns.
//!
//! The file is copied first and the copy is read. Reading a database in SQLite's WAL mode in
//! place would write beside it (its `-shm` file), as apitorrent's user, in a directory that
//! is qBittorrent's.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Row};

use super::{DEFAULT, FOLLOW, ShareLimits, Stored, to_f64};
use crate::files::{self, Files};

#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    Database(rusqlite::Error),
}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<rusqlite::Error> for ReadError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}

/// How often a copy is made again when the database changed meanwhile.
const TRIES: u32 = 5;
const AGAIN_AFTER: Duration = Duration::from_millis(200);
/// What it hasn't merged in yet is in a file with this ending.
const LOG: &str = "-wal";

/// Every torrent in the database.
pub fn read(on: &Files, path: &Path) -> Result<Vec<Stored>, ReadError> {
    if let Some(copy) = on.together(path, &[LOG])? {
        return Ok(read_copy(&copy)?);
    }
    let dir = files::private_dir()
        .prefix("apitorrent-import-")
        .tempdir()?;
    let copy = dir.path().join("torrents.db");
    for left in (0..TRIES).rev() {
        let steady = copy_database(path, &copy)?;
        let rows = read_copy(&copy);
        match rows {
            Ok(rows) if steady => return Ok(rows),
            // Changed while it was copied, and the copy is whole all the same.
            Ok(rows) if left == 0 => return Ok(rows),
            Err(e) if left == 0 => return Err(e.into()),
            _ => std::thread::sleep(AGAIN_AFTER),
        }
    }
    unreachable!("the last try returns")
}

/// How many torrents it has, without copying it: nearly right while qBittorrent is writing.
pub fn count(files: &Files, path: &Path) -> Result<u32, ReadError> {
    const HOW_MANY: &str = "SELECT COUNT(*) FROM torrents";
    if let Some(copy) = files.together(path, &[LOG])? {
        return Ok(Connection::open(copy)?.query_row(HOW_MANY, [], |r| r.get(0))?);
    }
    // `immutable`: no locks are taken and nothing is written beside it.
    let uri = format!("file:{}?immutable=1", uri_path(path));
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    Ok(db.query_row(HOW_MANY, [], |r| r.get(0))?)
}

fn uri_path(path: &Path) -> String {
    const ESCAPED: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
        .add(b' ')
        .add(b'%')
        .add(b'?')
        .add(b'#');
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let escaped = percent_encoding::utf8_percent_encode(text, ESCAPED).to_string();
    // `file:///C:/…`
    if escaped.starts_with('/') {
        escaped
    } else {
        format!("///{escaped}")
    }
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    PathBuf::from(p)
}

/// Copy the database and what it hasn't merged in yet (`-wal`). Says whether neither
/// changed meanwhile.
fn copy_database(from: &Path, to: &Path) -> std::io::Result<bool> {
    type Mark = (u64, Option<std::time::SystemTime>);
    let mark = |p: &Path| -> std::io::Result<Option<Mark>> {
        match std::fs::metadata(p) {
            Ok(m) => Ok(Some((m.len(), m.modified().ok()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let (wal, wal_copy) = (beside(from, LOG), beside(to, LOG));
    let before = (mark(from)?, mark(&wal)?);
    // An index of an earlier copy's log would be wrong for this one.
    for stale in [&wal_copy, &beside(to, "-shm")] {
        match std::fs::remove_file(stale) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    copy_contents(from, to)?;
    if before.1.is_some() {
        match copy_contents(&wal, &wal_copy) {
            // Merged in and removed since: not steady, so it is copied again.
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok((mark(from)?, mark(&wal)?) == before)
}

/// The contents only: a copy with the original's permissions could be read-only.
fn copy_contents(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut r = std::fs::File::open(from)?;
    let mut w = std::fs::File::create(to)?;
    std::io::copy(&mut r, &mut w).map(|_| ())
}

fn read_copy(path: &Path) -> Result<Vec<Stored>, rusqlite::Error> {
    let db = Connection::open(path)?;
    let mut q = db.prepare("SELECT * FROM torrents ORDER BY queue_position")?;
    let mut rows = q.query([])?;
    let mut out: Vec<Stored> = Vec::new();
    let mut queued = 0;
    while let Some(row) = rows.next()? {
        let mut s = stored(row)?;
        let place: i64 = row.get("queue_position")?;
        if place >= 0 {
            s.queue = Some(queued);
            queued += 1;
        }
        out.push(s);
    }
    Ok(out)
}

/// Columns came with newer versions; one that isn't there is as if not set.
fn optional<T: rusqlite::types::FromSql>(
    row: &Row<'_>,
    column: &str,
) -> Result<Option<T>, rusqlite::Error> {
    match row.get::<_, Option<T>>(column) {
        Err(rusqlite::Error::InvalidColumnName(_)) => Ok(None),
        other => other,
    }
}

/// Text, whichever way SQLite has it: Qt stores an id as text in a BLOB column.
fn text(row: &Row<'_>, column: &str) -> Result<Option<String>, rusqlite::Error> {
    Ok(
        optional::<rusqlite::types::Value>(row, column)?.and_then(|v| match v {
            rusqlite::types::Value::Text(s) => Some(s),
            rusqlite::types::Value::Blob(b) => String::from_utf8(b).ok(),
            _ => None,
        }),
    )
}

fn stored(row: &Row<'_>) -> Result<Stored, rusqlite::Error> {
    let filled = |column: &str| text(row, column).map(|t| t.filter(|t| !t.is_empty()));
    let minutes = |column: &str| optional::<i64>(row, column).map(|n| n.map_or(FOLLOW, to_f64));
    let on = |column: &str| optional::<i64>(row, column).map(|n| n.is_some_and(|n| n != 0));
    let word = |column: &str| filled(column).map(|w| w.unwrap_or_else(|| DEFAULT.to_owned()));
    let save_path = filled("target_save_path")?;
    Ok(Stored {
        id: text(row, "torrent_id")?
            .unwrap_or_default()
            .to_ascii_lowercase(),
        resume: row.get("libtorrent_resume_data")?,
        // One file for every torrent: its date says nothing about this one.
        saved_at: None,
        metadata: optional(row, "metadata")?,
        category: text(row, "category")?.unwrap_or_default(),
        tags: filled("tags")?
            .map(|t| t.split(',').map(|t| t.trim().to_owned()).collect())
            .unwrap_or_default(),
        download_path: filled("download_path")?.filter(|_| save_path.is_some()),
        save_path,
        limits: ShareLimits {
            ratio: optional::<i64>(row, "ratio_limit")?.map_or(FOLLOW, |n| to_f64(n) / 1000.0),
            seeding: minutes("seeding_time_limit")?,
            inactive: minutes("inactive_seeding_time_limit")?,
            mode: word("share_limits_mode")?,
            action: word("share_limit_action")?,
        },
        first_last: on("has_outer_pieces_priority")?,
        stopped: on("stopped")?,
        forced: text(row, "operating_mode")?.as_deref() == Some("Forced"),
        queue: None,
        certificate: super::certificate(
            filled("ssl_certificate")?,
            filled("ssl_private_key")?,
            filled("ssl_dh_params")?,
        ),
    })
}
