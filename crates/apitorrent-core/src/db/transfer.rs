//! What was transferred, in all and over time. See `crate::transfer`.

use std::collections::BTreeMap;

use apitorrent_types::spaces::SpaceId;
use rusqlite::params;

use super::{Database, from_i64, to_i64};

/// Bytes of torrents' data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    pub downloaded: u64,
    pub uploaded: u64,
}

impl Moved {
    pub fn add(&mut self, other: Self) {
        self.downloaded = self.downloaded.saturating_add(other.downloaded);
        self.uploaded = self.uploaded.saturating_add(other.uploaded);
    }
}

/// All a space or the server ever transferred.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TotalsRow {
    /// When counting began (Unix ms).
    pub since: i64,
    /// Everything, with `start`.
    pub moved: Moved,
    /// What it began with.
    pub start: Moved,
}

/// How wide a stretch of time a row of the history is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    FiveMinutes,
    Hours,
    Days,
}

impl Tier {
    const ALL: [Self; 3] = [Self::FiveMinutes, Self::Hours, Self::Days];

    /// In seconds. Rows are told apart by it.
    fn width(self) -> i64 {
        match self {
            Self::FiveMinutes => 300,
            Self::Hours => 3600,
            Self::Days => 86_400,
        }
    }

    pub fn with_width(width: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.width() == width)
    }

    /// The start of the row that a moment (Unix seconds) is in. Days are UTC's.
    pub fn start_of(self, at: i64) -> i64 {
        at.div_euclid(self.width()) * self.width()
    }

    /// Rows from before this are deleted. It is always the start of a day, so that wider rows
    /// take over exactly where these end.
    pub fn kept_from(self, now: i64) -> i64 {
        let days = match self {
            Self::FiveMinutes => 3,
            Self::Hours => 400,
            Self::Days => return i64::MIN,
        };
        Self::Days.start_of(now - days * 86_400)
    }
}

impl Database {
    pub(crate) fn transfer_totals(&self) -> rusqlite::Result<BTreeMap<SpaceId, TotalsRow>> {
        self.conn
            .prepare(
                "SELECT space_id, since, downloaded, uploaded, start_downloaded, start_uploaded
                 FROM transfer_totals",
            )?
            .query_map([], |r| {
                let n = |i| r.get::<_, i64>(i).map(from_i64);
                Ok((
                    r.get(0)?,
                    TotalsRow {
                        since: r.get(1)?,
                        moved: Moved {
                            downloaded: n(2)?,
                            uploaded: n(3)?,
                        },
                        start: Moved {
                            downloaded: n(4)?,
                            uploaded: n(5)?,
                        },
                    },
                ))
            })?
            .collect()
    }

    /// Add what moved, by space and the five minutes it was in, to the history and to the
    /// totals. `totals` says since when a new one counts. Rows past their time go.
    pub(crate) fn add_transfer(
        &mut self,
        moved: &BTreeMap<(SpaceId, i64), Moved>,
        totals: &BTreeMap<SpaceId, TotalsRow>,
        now: i64,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut total = tx.prepare_cached(
                "INSERT INTO transfer_totals (space_id, since, downloaded, uploaded)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space_id) DO UPDATE SET
                     downloaded = downloaded + excluded.downloaded,
                     uploaded = uploaded + excluded.uploaded",
            )?;
            let mut history = tx.prepare_cached(
                "INSERT INTO transfer_history (width, space_id, start, downloaded, uploaded)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (width, space_id, start) DO UPDATE SET
                     downloaded = downloaded + excluded.downloaded,
                     uploaded = uploaded + excluded.uploaded",
            )?;
            for (&(space, slot), m) in moved {
                // The space may have gone meanwhile.
                let Some(row) = totals.get(&space) else {
                    continue;
                };
                let (down, up) = (to_i64(m.downloaded), to_i64(m.uploaded));
                total.execute(params![space, row.since, down, up])?;
                if *m == Moved::default() {
                    continue;
                }
                for tier in Tier::ALL {
                    let start = tier.start_of(slot);
                    history.execute(params![tier.width(), space, start, down, up])?;
                }
            }
            let mut old = tx.prepare_cached(
                "DELETE FROM transfer_history WHERE width = ?1 AND space_id = ?2 AND start < ?3",
            )?;
            for tier in [Tier::FiveMinutes, Tier::Hours] {
                for space in totals.keys() {
                    old.execute(params![tier.width(), space, tier.kept_from(now)])?;
                }
            }
        }
        tx.commit()
    }

    /// The history's rows of one width that start in `from..to`, oldest first.
    pub(crate) fn transfer_history(
        &self,
        space: SpaceId,
        tier: Tier,
        from: i64,
        to: i64,
    ) -> rusqlite::Result<Vec<(i64, Moved)>> {
        self.conn
            .prepare_cached(
                "SELECT start, downloaded, uploaded FROM transfer_history
                 WHERE width = ?1 AND space_id = ?2 AND start >= ?3 AND start < ?4
                 ORDER BY start",
            )?
            .query_map(params![tier.width(), space, from, to], |r| {
                Ok((
                    r.get(0)?,
                    Moved {
                        downloaded: from_i64(r.get(1)?),
                        uploaded: from_i64(r.get(2)?),
                    },
                ))
            })?
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use apitorrent_types::spaces::SpaceSettings;

    use super::*;

    const DAY: i64 = 86_400;

    fn moved(downloaded: u64, uploaded: u64) -> Moved {
        Moved {
            downloaded,
            uploaded,
        }
    }

    fn since(since: i64) -> TotalsRow {
        TotalsRow {
            since,
            ..TotalsRow::default()
        }
    }

    #[test]
    fn adds_up_and_forgets_the_details() {
        let mut db = Database::open_in_memory().unwrap();
        let now = 20_000 * DAY;
        let totals = BTreeMap::from([(5, since(7))]);
        db.add_transfer(&BTreeMap::from([((5, now), moved(0, 0))]), &totals, now)
            .unwrap();
        for i in 0..4 {
            let at = now + i * 300;
            db.add_transfer(&BTreeMap::from([((5, at), moved(10, 1))]), &totals, at)
                .unwrap();
        }
        let row = db.transfer_totals().unwrap()[&5];
        assert_eq!((row.since, row.moved), (7, moved(40, 4)));
        let rows = |db: &Database, tier| db.transfer_history(5, tier, 0, i64::MAX).unwrap();
        assert_eq!(rows(&db, Tier::FiveMinutes).len(), 4);
        assert_eq!(rows(&db, Tier::Hours), [(now, moved(40, 4))]);
        assert_eq!(rows(&db, Tier::Days), [(now, moved(40, 4))]);

        // Four days on the five minutes are gone, and 500 days on the hours.
        for (days, widths) in [(4, [1, 2, 2]), (500, [1, 1, 3])] {
            let at = now + days * DAY;
            db.add_transfer(&BTreeMap::from([((5, at), moved(1, 0))]), &totals, at)
                .unwrap();
            let left = Tier::ALL.map(|t| rows(&db, t).len());
            assert_eq!(left, widths, "after {days} days");
        }
        assert_eq!(db.transfer_totals().unwrap()[&5].moved, moved(42, 4));
    }

    #[test]
    fn a_deleted_space_takes_its_rows_along() {
        let mut db = Database::open_in_memory().unwrap();
        let id = db
            .insert_space("tv", "TV", "", &SpaceSettings::default(), 1)
            .unwrap();
        let totals = BTreeMap::from([(id, since(7)), (0, since(7))]);
        let both = BTreeMap::from([((id, 0), moved(9, 9)), ((0, 0), moved(9, 9))]);
        db.add_transfer(&both, &totals, 0).unwrap();
        assert!(db.delete_space(id).unwrap());
        assert!(!db.transfer_totals().unwrap().contains_key(&id));
        assert!(
            db.transfer_history(id, Tier::Days, 0, i64::MAX)
                .unwrap()
                .is_empty()
        );
        // The server's own numbers stay.
        assert_eq!(db.transfer_totals().unwrap()[&0].moved, moved(9, 9));
    }
}
