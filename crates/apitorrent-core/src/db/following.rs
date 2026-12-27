//! The clients whose new torrents are imported as they appear (migration 41). See
//! `crate::following`.

use std::collections::HashSet;

use apitorrent_types::ImportOrigin;
use apitorrent_types::spaces::SpaceId;
use rusqlite::{OptionalExtension as _, Row, params};

use super::Database;
use crate::catch_up::ImportChoices;

#[derive(Debug, Clone, PartialEq)]
pub struct FollowRow {
    pub id: i64,
    pub space: SpaceId,
    pub origin: ImportOrigin,
    pub choices: ImportChoices,
    pub take_over: bool,
    pub since: i64,
    pub imported: u32,
    pub last_import: Option<i64>,
}

/// One torrent of a followed client that is dealt with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// The client's id for it, and ours: they differ for v2 and hybrid torrents.
    pub ids: Vec<String>,
    /// Imported just now, not merely found to be here.
    pub imported: bool,
    /// Our id for it, when it is still to be taken over.
    pub to_take_over: Option<String>,
}

const COLUMNS: &str =
    "id, space_id, client, config_dir, choices, take_over, since, imported, last_import";

fn unreadable(column: usize, e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(e))
}

fn row(r: &Row<'_>) -> rusqlite::Result<FollowRow> {
    let client = serde_json::from_value(serde_json::Value::String(r.get(2)?))
        .map_err(|e| unreadable(2, e))?;
    let choices: String = r.get(4)?;
    Ok(FollowRow {
        id: r.get(0)?,
        space: r.get(1)?,
        origin: ImportOrigin::here(client, r.get(3)?),
        choices: serde_json::from_str(&choices).map_err(|e| unreadable(4, e))?,
        take_over: r.get(5)?,
        since: r.get(6)?,
        imported: r.get(7)?,
        last_import: r.get(8)?,
    })
}

impl Database {
    pub fn followed(&self) -> rusqlite::Result<Vec<FollowRow>> {
        let sql = format!("SELECT {COLUMNS} FROM followed_clients ORDER BY id");
        self.conn.prepare(&sql)?.query_map([], row)?.collect()
    }

    pub fn followed_one(&self, id: i64) -> rusqlite::Result<Option<FollowRow>> {
        let sql = format!("SELECT {COLUMNS} FROM followed_clients WHERE id = ?1");
        self.conn.query_row(&sql, [id], row).optional()
    }

    /// Follow a client into a space, or change how. `leave_out` adds to what stays out.
    pub fn follow(
        &self,
        space: SpaceId,
        origin: &ImportOrigin,
        choices: &ImportChoices,
        take_over: bool,
        leave_out: &[String],
        now: i64,
    ) -> rusqlite::Result<i64> {
        let client = serde_json::to_value(origin.client).expect("a client's name serializes");
        let choices = serde_json::to_string(choices).expect("choices serialize");
        let tx = self.conn.unchecked_transaction()?;
        let id = tx.query_row(
            "INSERT INTO followed_clients (space_id, client, config_dir, choices, take_over, since)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(space_id, client, config_dir) DO UPDATE
             SET choices = excluded.choices, take_over = excluded.take_over
             RETURNING id",
            params![
                space,
                client.as_str(),
                origin.config_dir,
                choices,
                take_over,
                now
            ],
            |r| r.get(0),
        )?;
        for torrent in leave_out {
            tx.execute(
                "INSERT OR IGNORE INTO followed_torrents (follow_id, torrent) VALUES (?1, ?2)",
                params![id, torrent.trim().to_ascii_lowercase()],
            )?;
        }
        if !take_over {
            tx.execute("DELETE FROM followed_take_overs WHERE follow_id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// `false`: the space follows nothing with that id.
    pub fn set_follow_take_over(
        &self,
        space: SpaceId,
        id: i64,
        take_over: bool,
    ) -> rusqlite::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let there = tx.execute(
            "UPDATE followed_clients SET take_over = ?3 WHERE id = ?1 AND space_id = ?2",
            params![id, space, take_over],
        )? == 1;
        if there && !take_over {
            tx.execute("DELETE FROM followed_take_overs WHERE follow_id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(there)
    }

    /// Stop following. `false`: the space follows nothing with that id.
    pub fn unfollow(&self, space: SpaceId, id: i64) -> rusqlite::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let there = tx.execute(
            "DELETE FROM followed_clients WHERE id = ?1 AND space_id = ?2",
            params![id, space],
        )? == 1;
        if there {
            for table in ["followed_torrents", "followed_take_overs"] {
                tx.execute(&format!("DELETE FROM {table} WHERE follow_id = ?1"), [id])?;
            }
        }
        tx.commit()?;
        Ok(there)
    }

    /// The ids of a followed client's torrents that are dealt with: imported, or left out.
    pub fn followed_torrents(&self, id: i64) -> rusqlite::Result<HashSet<String>> {
        self.conn
            .prepare("SELECT torrent FROM followed_torrents WHERE follow_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect()
    }

    /// Record torrents as dealt with, and count those imported. Does nothing once the client
    /// isn't followed any more.
    pub fn settle_followed(&self, id: i64, done: &[Settled], now: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for s in done {
            for torrent in &s.ids {
                tx.execute(
                    "INSERT OR IGNORE INTO followed_torrents (follow_id, torrent)
                     SELECT id, ?2 FROM followed_clients WHERE id = ?1",
                    params![id, torrent],
                )?;
            }
            if let Some(torrent) = &s.to_take_over {
                tx.execute(
                    "INSERT OR IGNORE INTO followed_take_overs (follow_id, torrent)
                     SELECT id, ?2 FROM followed_clients WHERE id = ?1 AND take_over",
                    params![id, torrent],
                )?;
            }
        }
        let imported = done.iter().filter(|s| s.imported).count();
        if imported > 0 {
            tx.execute(
                "UPDATE followed_clients SET imported = imported + ?2, last_import = ?3
                 WHERE id = ?1",
                params![id, i64::try_from(imported).unwrap_or(i64::MAX), now],
            )?;
        }
        tx.commit()
    }

    /// Our ids of the torrents that came in and are still to be taken over. Those taken over
    /// or removed since are forgotten.
    pub fn followed_take_overs(&self, id: i64) -> rusqlite::Result<Vec<String>> {
        self.conn.execute(
            "DELETE FROM followed_take_overs WHERE follow_id = ?1 AND NOT EXISTS (
                 SELECT 1 FROM imported i JOIN followed_clients f ON f.space_id = i.space_id
                 WHERE f.id = ?1 AND i.torrent = followed_take_overs.torrent
                     AND i.taken_over_at IS NULL)",
            [id],
        )?;
        self.conn
            .prepare("SELECT torrent FROM followed_take_overs WHERE follow_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect()
    }
}
