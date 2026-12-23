//! What searching other indexers for torrents found (migration 35). See `crate::cross_seed`.

use rusqlite::params;

use super::Database;
use crate::Key;

/// One found torrent as stored: what is shown of it (JSON). Its `.torrent` file is beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchRow {
    pub key: Key,
    pub id: String,
    pub record: String,
}

impl Database {
    /// When each torrent was searched for, by indexer.
    pub fn cross_seed_searches(&self) -> rusqlite::Result<Vec<(Key, String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, torrent, indexer, at FROM cross_seed_searches")?;
        stmt.query_map([], |r| {
            let key = Key::new(r.get(0)?, r.get::<_, String>(1)?);
            Ok((key, r.get(2)?, r.get(3)?))
        })?
        .collect()
    }

    /// Record a search. Nothing is stored for a torrent that is gone.
    pub fn save_cross_seed_search(
        &self,
        key: &Key,
        indexers: &[String],
        at: i64,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for indexer in indexers {
            tx.execute(
                "INSERT OR REPLACE INTO cross_seed_searches (space_id, torrent, indexer, at)
                 SELECT space_id, id, ?3, ?4 FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![key.space, key.id, indexer, at],
            )?;
        }
        tx.commit()
    }

    /// The results compared with a torrent since `since`.
    pub fn cross_seed_compared(&self, key: &Key, since: i64) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT result FROM cross_seed_compared
             WHERE space_id = ?1 AND torrent = ?2 AND at >= ?3",
        )?;
        stmt.query_map(params![key.space, key.id, since], |r| r.get(0))?
            .collect()
    }

    pub fn save_cross_seed_compared(
        &self,
        key: &Key,
        result: &str,
        at: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO cross_seed_compared (space_id, torrent, result, at)
             SELECT space_id, id, ?3, ?4 FROM torrents WHERE space_id = ?1 AND id = ?2",
            params![key.space, key.id, result, at],
        )?;
        Ok(())
    }

    /// Every match, or one torrent's.
    pub fn cross_seed_matches(&self, key: Option<&Key>) -> rusqlite::Result<Vec<MatchRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT space_id, torrent, id, record FROM cross_seed_matches
             WHERE ?1 IS NULL OR (space_id = ?1 AND torrent = ?2)",
        )?;
        stmt.query_map(params![key.map(|k| k.space), key.map(|k| &k.id)], |r| {
            Ok(MatchRow {
                key: Key::new(r.get(0)?, r.get::<_, String>(1)?),
                id: r.get(2)?,
                record: r.get(3)?,
            })
        })?
        .collect()
    }

    /// Store a match. Without `file`, the `.torrent` that is stored stays.
    pub fn save_cross_seed_match(
        &self,
        row: &MatchRow,
        file: Option<&[u8]>,
    ) -> rusqlite::Result<()> {
        if let Some(file) = file {
            self.conn.execute(
                "INSERT OR REPLACE INTO cross_seed_matches (space_id, torrent, id, record, file)
                 SELECT space_id, id, ?3, ?4, ?5 FROM torrents WHERE space_id = ?1 AND id = ?2",
                params![row.key.space, row.key.id, row.id, row.record, file],
            )?;
        } else {
            self.conn.execute(
                "UPDATE cross_seed_matches SET record = ?4
                 WHERE space_id = ?1 AND torrent = ?2 AND id = ?3",
                params![row.key.space, row.key.id, row.id, row.record],
            )?;
        }
        Ok(())
    }

    /// A match's record and `.torrent` file.
    pub fn cross_seed_match(
        &self,
        key: &Key,
        id: &str,
    ) -> rusqlite::Result<Option<(String, Vec<u8>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT record, file FROM cross_seed_matches
             WHERE space_id = ?1 AND torrent = ?2 AND id = ?3",
        )?;
        let mut rows = stmt.query_map(params![key.space, key.id, id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        rows.next().transpose()
    }

    /// Forget a match someone doesn't want. Whether there was one.
    pub fn remove_cross_seed_match(&self, key: &Key, id: &str) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM cross_seed_matches WHERE space_id = ?1 AND torrent = ?2 AND id = ?3",
            params![key.space, key.id, id],
        )?;
        Ok(n > 0)
    }
}
