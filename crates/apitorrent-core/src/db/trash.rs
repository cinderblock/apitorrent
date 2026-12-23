//! What is in the trash (migration 29). See `crate::trash`.

use std::path::PathBuf;

use apitorrent_types::spaces::SpaceId;
use apitorrent_types::trash::TrashReason;
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Row, params};

use super::Database;
use crate::Key;
use crate::trash::Trashed;

/// An item in the trash, without its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashRow {
    pub id: i64,
    pub space: Option<SpaceId>,
    pub name: String,
    pub reason: TrashReason,
    /// The folder its files were in.
    pub source: String,
    pub folders: Vec<PathBuf>,
    pub files: u64,
    pub bytes: u64,
    pub frees: u64,
    pub trashed_at: i64,
}

const COLUMNS: &str = "id, space_id, name, reason, source, folders, file_count, bytes, frees, \
                       trashed_at";

fn row(r: &Row<'_>) -> rusqlite::Result<TrashRow> {
    let number = |i| {
        r.get::<_, i64>(i)
            .map(|n| u64::try_from(n).unwrap_or_default())
    };
    Ok(TrashRow {
        id: r.get(0)?,
        space: r.get(1)?,
        name: r.get(2)?,
        reason: match r.get::<_, u8>(3)? {
            0 => TrashReason::TorrentRemoved,
            2 => TrashReason::DownloadRemoved,
            _ => TrashReason::Leftover,
        },
        source: r.get(4)?,
        folders: from_json(5, &r.get::<_, String>(5)?)?,
        files: number(6)?,
        bytes: number(7)?,
        frees: number(8)?,
        trashed_at: r.get(9)?,
    })
}

fn from_json<T: serde::de::DeserializeOwned>(column: usize, json: &str) -> rusqlite::Result<T> {
    serde_json::from_str(json)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

/// Fails for a name that isn't Unicode: it can't be written down, so nothing may happen to
/// that file.
fn to_json<T: serde::Serialize + ?Sized>(v: &T) -> rusqlite::Result<String> {
    serde_json::to_string(v).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn count(files: &[Trashed]) -> i64 {
    i64::try_from(files.len()).unwrap_or(i64::MAX)
}

fn sum(files: &[Trashed], of: impl Fn(&Trashed) -> u64) -> i64 {
    let total = files.iter().fold(0u64, |n, f| n.saturating_add(of(f)));
    i64::try_from(total).unwrap_or(i64::MAX)
}

impl Database {
    /// Write down which files are about to go to the trash, and flush it: they mustn't move
    /// before it is on disk. `row`'s id and totals aren't used. Returns the item's id.
    pub(crate) fn begin_trash(&self, row: &TrashRow, files: &[Trashed]) -> rusqlite::Result<i64> {
        let (folders, json) = (to_json(&row.folders)?, to_json(files)?);
        let reason = match row.reason {
            TrashReason::TorrentRemoved => 0,
            TrashReason::Leftover => 1,
            TrashReason::DownloadRemoved => 2,
        };
        self.conn.pragma_update(None, "synchronous", "FULL")?;
        let result = self.conn.execute(
            "INSERT INTO trash (space_id, name, reason, source, folders, files, file_count,
                 bytes, frees, trashed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                row.space,
                row.name,
                reason,
                row.source,
                folders,
                json,
                count(files),
                sum(files, |f| f.bytes),
                sum(files, |f| f.frees),
                row.trashed_at,
            ],
        );
        self.conn.pragma_update(None, "synchronous", "NORMAL")?;
        result.map(|_| self.conn.last_insert_rowid())
    }

    /// An item's files are all in the trash; the torrent they were of goes with that, in one
    /// transaction.
    pub(crate) fn finish_trash(&self, id: i64, torrent: Option<&Key>) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE trash SET done = 1 WHERE id = ?1", [id])?;
        if let Some(key) = torrent {
            self.remove_torrent(key)?;
        }
        tx.commit()
    }

    /// Only `files` of an item are (still) in the trash, and only the folders they are in
    /// matter from now on. Without any, the item goes too.
    pub(crate) fn keep_in_trash(&self, id: i64, files: &[Trashed]) -> rusqlite::Result<()> {
        if files.is_empty() {
            self.conn.execute("DELETE FROM trash WHERE id = ?1", [id])?;
            return Ok(());
        }
        let mut folders = self.trash_files(id)?.map_or(Vec::new(), |(f, _)| f);
        folders.retain(|folder| files.iter().any(|f| f.at.starts_with(folder)));
        self.conn.execute(
            "UPDATE trash SET files = ?2, file_count = ?3, bytes = ?4, frees = ?5, folders = ?6,
                 done = 1
             WHERE id = ?1",
            params![
                id,
                to_json(files)?,
                count(files),
                sum(files, |f| f.bytes),
                sum(files, |f| f.frees),
                to_json(&folders)?,
            ],
        )?;
        Ok(())
    }

    /// What is in the trash, newest first; or, with `done` false, what was on its way there
    /// when the server stopped.
    pub(crate) fn trash(&self, done: bool) -> rusqlite::Result<Vec<TrashRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM trash WHERE done = ?1 ORDER BY trashed_at DESC, id DESC"
        ))?;
        stmt.query_map([done], row)?.collect()
    }

    /// An item's folders and files, whether or not they are all there; `None` when there is
    /// no such item.
    pub(crate) fn trash_files(
        &self,
        id: i64,
    ) -> rusqlite::Result<Option<(Vec<PathBuf>, Vec<Trashed>)>> {
        self.conn
            .query_row(
                "SELECT folders, files FROM trash WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        from_json(0, &r.get::<_, String>(0)?)?,
                        from_json(1, &r.get::<_, String>(1)?)?,
                    ))
                },
            )
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_kept_until_their_files_are_gone() {
        let db = Database::open_in_memory().unwrap();
        let file = |n: u64| Trashed {
            from: format!("/d/{n}").into(),
            at: format!("/d/.apitorrent-trash/i/{n}").into(),
            bytes: n,
            frees: n / 2,
        };
        let new = TrashRow {
            id: 0,
            space: Some(1),
            name: "Show".into(),
            reason: TrashReason::TorrentRemoved,
            source: "/d".into(),
            folders: vec!["/d/.apitorrent-trash/i".into()],
            files: 0,
            bytes: 0,
            frees: 0,
            trashed_at: 5,
        };
        let files = [file(10), file(20)];
        let id = db.begin_trash(&new, &files).unwrap();
        let there = TrashRow {
            id,
            files: 2,
            bytes: 30,
            frees: 15,
            ..new.clone()
        };
        assert_eq!(db.trash(false).unwrap(), std::slice::from_ref(&there));
        assert!(db.trash(true).unwrap().is_empty());
        db.finish_trash(id, None).unwrap();
        assert_eq!(db.trash(true).unwrap(), [there]);
        assert_eq!(
            db.trash_files(id).unwrap(),
            Some((new.folders.clone(), files.to_vec()))
        );

        db.keep_in_trash(id, &files[1..]).unwrap();
        let left = &db.trash(true).unwrap()[0];
        assert_eq!((left.files, left.bytes, left.frees), (1, 20, 10));
        db.keep_in_trash(id, &[]).unwrap();
        assert!(db.trash(true).unwrap().is_empty());
        assert_eq!(db.trash_files(id).unwrap(), None);
        // An id is never used again, so an old one can't name something newer.
        assert!(db.begin_trash(&new, &files).unwrap() > id);
    }
}
