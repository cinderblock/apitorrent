//! Moves of torrents from clients on other machines (see `moving`). Never a login.

use apitorrent_text::Text;
use apitorrent_types::moves::RemoteMachine;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{ClientKind, ImportOptions};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

use super::{Database, client_kind, to_i64};

/// A move, without its torrents.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveRow {
    pub id: i64,
    pub space: SpaceId,
    pub machine: RemoteMachine,
    /// The machine's key, as the user confirmed it.
    pub fingerprint: String,
    pub client: ClientKind,
    /// The client's config directory, there.
    pub config_dir: String,
    pub choices: MoveChoices,
    pub started_at: i64,
    /// The user stopped it, so a restart doesn't go on with it.
    pub paused: bool,
}

/// What a move was told.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MoveChoices {
    /// The folder here.
    pub destination: String,
    /// The folder there that becomes `destination`.
    pub base: String,
    pub options: ImportOptions,
}

/// How far one torrent of a move has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// There. It may be stopped already ([`MoveTorrentRow::stopped_at`]).
    Waiting,
    /// Stopped there and copied: its files are getting their names here.
    Placing,
    Here,
    Failed,
}

impl Step {
    fn to_i64(self) -> i64 {
        match self {
            Self::Waiting => 0,
            Self::Placing => 1,
            Self::Here => 2,
            Self::Failed => 3,
        }
    }

    fn from_i64(n: i64) -> Self {
        match n {
            1 => Self::Placing,
            2 => Self::Here,
            3 => Self::Failed,
            _ => Self::Waiting,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTorrentRow {
    pub position: u32,
    /// The client's id for it. Empty for one that can't be moved whatever is tried.
    pub source_id: String,
    /// Its id here.
    pub id: String,
    pub name: String,
    pub size: u64,
    pub step: Step,
    /// Whether it ran there. Written down before it is asked to stop.
    pub ran: Option<bool>,
    pub stopped_at: Option<i64>,
    /// Why it couldn't be moved. One that has got to [`Step::Placing`] stays there.
    pub reason: Option<Text>,
}

const MOVE: &str =
    "SELECT id, space_id, machine, fingerprint, client, config_dir, choices, started_at,
         paused
     FROM moves";

fn json<T: serde::de::DeserializeOwned>(r: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&r.get::<_, String>(column)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn move_row(r: &Row<'_>) -> rusqlite::Result<MoveRow> {
    Ok(MoveRow {
        id: r.get(0)?,
        space: r.get(1)?,
        machine: json(r, 2)?,
        fingerprint: r.get(3)?,
        client: client_kind(4, &r.get::<_, String>(4)?)?,
        config_dir: r.get(5)?,
        choices: json(r, 6)?,
        started_at: r.get(7)?,
        paused: r.get(8)?,
    })
}

impl Database {
    /// Store a new move and its torrents; returns its id (`row.id` isn't used).
    pub fn insert_move(
        &mut self,
        row: &MoveRow,
        torrents: &[MoveTorrentRow],
    ) -> rusqlite::Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO moves (space_id, machine, fingerprint, client, config_dir, choices,
                 started_at, paused)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                row.space,
                serde_json::to_string(&row.machine).expect("a machine serializes"),
                row.fingerprint,
                row.client.slug(),
                row.config_dir,
                serde_json::to_string(&row.choices).expect("choices serialize"),
                row.started_at,
                row.paused
            ],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut stmt = tx.prepare(
                "INSERT INTO move_torrents (move_id, position, source_id, torrent, name, size,
                     step, ran, stopped_at, reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for t in torrents {
                stmt.execute(params![
                    id,
                    t.position,
                    t.source_id,
                    t.id,
                    t.name,
                    to_i64(t.size),
                    t.step.to_i64(),
                    t.ran,
                    t.stopped_at,
                    t.reason
                ])?;
            }
        }
        tx.commit()?;
        Ok(id)
    }

    /// Every move that hasn't been cleared away, oldest first.
    pub fn moves(&self) -> rusqlite::Result<Vec<MoveRow>> {
        let mut stmt = self.conn.prepare(&format!("{MOVE} ORDER BY id"))?;
        stmt.query_map([], move_row)?.collect()
    }

    pub fn move_one(&self, id: i64) -> rusqlite::Result<Option<MoveRow>> {
        self.conn
            .query_row(&format!("{MOVE} WHERE id = ?1"), [id], move_row)
            .optional()
    }

    /// A move's torrents, in the order they move.
    pub fn move_torrents(&self, id: i64) -> rusqlite::Result<Vec<MoveTorrentRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT position, source_id, torrent, name, size, step, ran, stopped_at, reason
             FROM move_torrents WHERE move_id = ?1 ORDER BY position",
        )?;
        stmt.query_map([id], |r| {
            Ok(MoveTorrentRow {
                position: r.get(0)?,
                source_id: r.get(1)?,
                id: r.get(2)?,
                name: r.get(3)?,
                size: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                step: Step::from_i64(r.get(5)?),
                ran: r.get(6)?,
                stopped_at: r.get(7)?,
                reason: r.get(8)?,
            })
        })?
        .collect()
    }

    /// The name of a torrent whose files are getting their names here, if there is one: no
    /// torrent here has them yet.
    pub fn arriving(&self) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT name FROM move_torrents WHERE step = ?1 LIMIT 1",
                [Step::Placing.to_i64()],
                |r| r.get(0),
            )
            .optional()
    }

    /// Store how far a move's torrent has got.
    pub fn set_move_torrent(&self, id: i64, t: &MoveTorrentRow) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE move_torrents SET torrent = ?3, name = ?4, size = ?5, step = ?6, ran = ?7,
                 stopped_at = ?8, reason = ?9
             WHERE move_id = ?1 AND position = ?2",
            params![
                id,
                t.position,
                t.id,
                t.name,
                to_i64(t.size),
                t.step.to_i64(),
                t.ran,
                t.stopped_at,
                t.reason
            ],
        )?;
        Ok(())
    }

    /// The user stopped a move.
    pub fn pause_move(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE moves SET paused = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The user goes on with a move, and confirmed that the machine has this key.
    pub fn go_on_with_move(&self, id: i64, fingerprint: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE moves SET paused = 0, fingerprint = ?2 WHERE id = ?1",
            params![id, fingerprint],
        )?;
        Ok(())
    }

    /// Have the ones that couldn't be moved go on from where they were.
    pub fn retry_move(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE move_torrents SET step = CASE step WHEN 3 THEN 0 ELSE step END, reason = NULL
             WHERE move_id = ?1 AND reason IS NOT NULL AND source_id <> ''",
            [id],
        )?;
        Ok(())
    }

    /// Forget a move. What it moved stays.
    pub fn remove_move(&mut self, id: i64) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM move_torrents WHERE move_id = ?1", [id])?;
        tx.execute("DELETE FROM moves WHERE id = ?1", [id])?;
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_is_kept_until_it_is_removed() {
        let mut db = Database::open_in_memory().unwrap();
        let mut row = MoveRow {
            id: 0,
            space: 1,
            machine: RemoteMachine {
                host: "old-box".into(),
                port: 2222,
                username: "me".into(),
            },
            fingerprint: "SHA256:x".into(),
            client: ClientKind::Qbittorrent,
            config_dir: "/home/me/.config/qBittorrent".into(),
            choices: MoveChoices {
                destination: "/data".into(),
                base: "/home/me/downloads".into(),
                ..MoveChoices::default()
            },
            started_at: 5,
            paused: false,
        };
        let torrent = |position: u32, step| MoveTorrentRow {
            position,
            source_id: format!("s{position}"),
            id: format!("t{position}"),
            name: "T".into(),
            size: 7,
            step,
            ran: None,
            stopped_at: None,
            reason: None,
        };
        assert_eq!(db.arriving().unwrap(), None);
        let mut torrents = vec![torrent(0, Step::Waiting), torrent(1, Step::Waiting)];
        row.id = db.insert_move(&row, &torrents).unwrap();
        assert_eq!(db.moves().unwrap(), [row.clone()]);
        assert_eq!(db.move_one(row.id).unwrap(), Some(row.clone()));

        torrents[0].step = Step::Placing;
        torrents[0].ran = Some(true);
        torrents[0].stopped_at = Some(9);
        torrents[1].step = Step::Failed;
        torrents[1].reason = Some(Text::raw("no room"));
        for t in &torrents {
            db.set_move_torrent(row.id, t).unwrap();
        }
        assert_eq!(db.move_torrents(row.id).unwrap(), torrents);
        assert_eq!(db.arriving().unwrap().as_deref(), Some("T"));
        db.retry_move(row.id).unwrap();
        let after = db.move_torrents(row.id).unwrap();
        assert_eq!(after, [torrents[0].clone(), torrent(1, Step::Waiting)]);

        db.pause_move(row.id).unwrap();
        assert!(db.moves().unwrap()[0].paused);
        db.go_on_with_move(row.id, "SHA256:y").unwrap();
        row.fingerprint = "SHA256:y".into();
        assert_eq!(db.moves().unwrap(), [row.clone()]);

        db.remove_move(row.id).unwrap();
        assert!(db.moves().unwrap().is_empty());
        assert!(db.move_torrents(row.id).unwrap().is_empty());
    }
}
