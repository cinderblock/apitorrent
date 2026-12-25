//! How much the server and each space have transferred: all-time totals, and speeds over time.
//!
//! The engine counts the bytes of torrents' data as they come and go, per space. This looks at
//! those counters every second and adds what is new to the totals, so nothing that happens to
//! a torrent (it is removed, added again, moved, or imported with numbers of its own) changes
//! what was counted. What is new is written with the resume state, every 30 seconds and at
//! shutdown.
//!
//! The history is kept at three widths: five minutes for three days, an hour for 400 days, and
//! a day for ever. That is about 10,500 rows for a space that never rests, and one more a day.

use apitorrent_text::text;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use apitorrent_types::backup::RestoreKind;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::transfer::{HistoryRange, TransferHistory, TransferTotals};

use crate::backup::Tally;
use crate::db::backup::HistoryRow;
use crate::db::transfer::{Moved, Tier, TotalsRow};
use crate::{Core, CoreError, engine_space, now_ms};

/// The server's own totals and history are kept under this, not summed from its spaces', so
/// that deleting a space doesn't take from them. No space has it: they start at 1.
pub(crate) const SERVER: SpaceId = 0;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// The most points a range answers with.
const MOST_DAYS: usize = 400;

#[derive(Debug, Default)]
pub(crate) struct Transfer {
    state: Mutex<State>,
    /// Held while what is new moves from memory to the database, and while a history is read
    /// from both, so that nothing is in both or in neither.
    saving: tokio::sync::Mutex<()>,
}

#[derive(Debug, Default)]
struct State {
    /// The engine's counters when last looked at.
    seen: HashMap<SpaceId, Moved>,
    /// With what isn't written yet.
    totals: BTreeMap<SpaceId, TotalsRow>,
    /// By space and the five minutes it was in.
    unsaved: BTreeMap<(SpaceId, i64), Moved>,
}

impl State {
    /// Add what the engine's counters show since the last look.
    fn count(&mut self, counters: &[(SpaceId, Moved)], now: i64) {
        let slot = Tier::FiveMinutes.start_of(now);
        let mut all = Moved::default();
        for &(space, counter) in counters {
            let seen = self.seen.insert(space, counter).unwrap_or_default();
            // A space that was made again under the same id starts from 0.
            let new = Moved {
                downloaded: counter
                    .downloaded
                    .checked_sub(seen.downloaded)
                    .unwrap_or(counter.downloaded),
                uploaded: counter
                    .uploaded
                    .checked_sub(seen.uploaded)
                    .unwrap_or(counter.uploaded),
            };
            self.add(space, slot, new, now);
            all.add(new);
        }
        self.add(SERVER, slot, all, now);
    }

    fn add(&mut self, space: SpaceId, slot: i64, new: Moved, now: i64) {
        let known = self.totals.contains_key(&space);
        // A space's first look is written even when it moved nothing: it says since when.
        if known && new == Moved::default() {
            return;
        }
        let totals = self.totals.entry(space).or_insert(TotalsRow {
            since: now * 1000,
            ..TotalsRow::default()
        });
        totals.moved.add(new);
        self.unsaved.entry((space, slot)).or_default().add(new);
    }
}

/// Where a range starts, and the width it is read from the history with.
fn bounds(range: HistoryRange, now: i64) -> Option<(i64, Tier, i64)> {
    let (long, tier, step) = match range {
        HistoryRange::Day => (DAY, Tier::FiveMinutes, 5 * MINUTE),
        HistoryRange::Week => (7 * DAY, Tier::Hours, HOUR),
        HistoryRange::Month => (30 * DAY, Tier::Hours, 4 * HOUR),
        HistoryRange::Year | HistoryRange::All => return None,
    };
    Some(((now - long).div_euclid(step) * step, tier, step))
}

/// The starts of the local days from the one `from` is in to the one `now` is in, or of every
/// second or third of them and so on, so that there are at most [`MOST_DAYS`].
fn days(from: i64, now: i64, zone: &jiff::tz::TimeZone) -> Vec<i64> {
    let date = |s: i64| {
        jiff::Timestamp::from_second(s)
            .unwrap_or_default()
            .to_zoned_datetime(zone.clone())
            .date()
    };
    let mut out = Vec::new();
    let mut day = date(from);
    let last = date(now);
    while day <= last {
        if let Ok(start) = day.to_zoned_datetime(zone.clone()) {
            out.push(start.timestamp().as_second());
        }
        let Ok(next) = day.tomorrow() else { break };
        day = next;
    }
    let every = out.len().div_ceil(MOST_DAYS).max(1);
    out.into_iter().step_by(every).collect()
}

/// Sum `rows` (when, and what moved) between the `starts`. What came before the first is
/// left out.
fn into_buckets(starts: &[i64], rows: &[(i64, Moved)]) -> Vec<Moved> {
    let mut out = vec![Moved::default(); starts.len()];
    for &(at, moved) in rows {
        if let Some(i) = starts.partition_point(|s| *s <= at).checked_sub(1) {
            out[i].add(moved);
        }
    }
    out
}

fn summed(t: &TotalsRow) -> TransferTotals {
    TransferTotals {
        downloaded: t.moved.downloaded,
        uploaded: t.moved.uploaded,
        since: t.since,
        started_with_downloaded: t.start.downloaded,
        started_with_uploaded: t.start.uploaded,
    }
}

impl Core {
    /// Pick up the totals where the last run left them.
    pub(crate) async fn restore_transfer(&self) -> Result<(), CoreError> {
        let totals = self.db(|db| db.transfer_totals()).await?;
        self.transfer().totals = totals;
        Ok(())
    }

    fn transfer(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .transfer
            .state
            .lock()
            .expect("transfer lock poisoned")
    }

    /// Count what the engine transferred since the last look.
    pub(crate) fn count_transfer(&self) {
        let counters: Vec<(SpaceId, Moved)> = {
            let spaces = self.inner.spaces.read().expect("spaces lock poisoned");
            spaces.keys().copied().collect::<Vec<_>>()
        }
        .into_iter()
        .map(|space| {
            let (downloaded, uploaded) = self.inner.session.space_transferred(&engine_space(space));
            (
                space,
                Moved {
                    downloaded,
                    uploaded,
                },
            )
        })
        .collect();
        self.transfer().count(&counters, now_ms() / 1000);
    }

    /// Write what was counted since the last time.
    pub(crate) async fn save_transfer(&self) -> Result<(), CoreError> {
        self.count_transfer();
        let _saving = self.inner.transfer.saving.lock().await;
        let (unsaved, totals) = {
            let mut t = self.transfer();
            (std::mem::take(&mut t.unsaved), t.totals.clone())
        };
        if unsaved.is_empty() {
            return Ok(());
        }
        let rows = unsaved.clone();
        let now = now_ms() / 1000;
        let saved = self
            .db(move |db| db.add_transfer(&rows, &totals, now))
            .await;
        if saved.is_err() {
            // Not lost: the next time writes it.
            let mut t = self.transfer();
            for (at, moved) in unsaved {
                t.unsaved.entry(at).or_default().add(moved);
            }
        }
        saved
    }

    /// Add what a backup made at `made_at` counted, with the ids of its spaces as they are here:
    /// for the server and for each space, only if counting began here after that, as otherwise
    /// some would count twice. `dry`: only say how many that would be.
    pub(crate) async fn add_saved_transfer(
        &self,
        mut totals: BTreeMap<SpaceId, TotalsRow>,
        mut history: Vec<HistoryRow>,
        made_at: i64,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::TransferTotals);
        out.total = u32::try_from(totals.len()).unwrap_or(u32::MAX);
        // Those without a count start one now.
        self.count_transfer();
        let _saving = self.inner.transfer.saving.lock().await;
        {
            let t = self.transfer();
            // Counting begins at a whole second.
            let made_second = made_at / 1000 * 1000;
            totals.retain(|space, saved| {
                (0..=made_at).contains(&saved.since)
                    && t.totals
                        .get(space)
                        .is_none_or(|here| here.since >= made_second && here.since > saved.since)
            });
        }
        out.added = u32::try_from(totals.len()).unwrap_or(u32::MAX);
        if dry || totals.is_empty() {
            return Ok(out);
        }
        history.retain(|h| {
            Tier::with_width(h.width).is_some_and(|t| t.start_of(h.start) == h.start)
                && (0..=made_at / 1000).contains(&h.start)
                && totals.contains_key(&h.space)
        });
        let saved = totals.clone();
        self.db(move |db| db.add_earlier_transfers(&saved, &history))
            .await?;
        let mut t = self.transfer();
        for (space, saved) in totals {
            let here = t.totals.entry(space).or_default();
            here.since = saved.since;
            here.moved.add(saved.moved);
            here.start.add(saved.start);
        }
        Ok(out)
    }

    /// Forget a deleted space's counts. The server's own keep what it moved.
    pub(crate) fn forget_transfer(&self, space: SpaceId) {
        let mut t = self.transfer();
        t.seen.remove(&space);
        t.totals.remove(&space);
        t.unsaved.retain(|(s, _), _| *s != space);
    }

    /// Bytes a space has downloaded and uploaded since the server started.
    pub fn session_transferred(&self, space: SpaceId) -> (u64, u64) {
        self.inner.session.space_transferred(&engine_space(space))
    }

    /// What a space, or the whole server (`None`), has transferred in all.
    pub fn transfer_totals(&self, space: Option<SpaceId>) -> TransferTotals {
        self.count_transfer();
        let id = space.unwrap_or(SERVER);
        let totals = self.transfer().totals.get(&id).copied();
        summed(&totals.unwrap_or_default())
    }

    /// What a space, or the whole server (`None`), has transferred: in all, and over `range`.
    /// `zone` is the IANA time zone whose days the longer ranges go by.
    pub async fn transfer_history(
        &self,
        space: Option<SpaceId>,
        range: HistoryRange,
        zone: Option<&str>,
    ) -> Result<TransferHistory, CoreError> {
        let zone = match zone {
            None => jiff::tz::TimeZone::UTC,
            // Some systems leave out the older names that browsers still give.
            Some(name) => jiff::tz::TimeZone::get(name)
                .or_else(|_| jiff::tz::TimeZoneDatabase::bundled().get(name))
                .map_err(|_| {
                    CoreError::InvalidRequest(text!(
                        "\"{name}\" isn't a time zone this server knows",
                        name
                    ))
                })?,
        };
        self.count_transfer();
        let _saving = self.inner.transfer.saving.lock().await;
        let id = space.unwrap_or(SERVER);
        let (totals, unsaved) = {
            let t = self.transfer();
            let unsaved: Vec<(i64, Moved)> = t
                .unsaved
                .range((id, i64::MIN)..=(id, i64::MAX))
                .map(|((_, slot), moved)| (*slot, *moved))
                .collect();
            (t.totals.get(&id).copied().unwrap_or_default(), unsaved)
        };
        let now = now_ms() / 1000;
        let since = totals.since / 1000;
        let (from, starts, mut rows) = if let Some((from, tier, step)) = bounds(range, now) {
            let first = from.max(since.div_euclid(step) * step);
            let starts: Vec<i64> = std::iter::successors(Some(first), |s| Some(s + step))
                .take_while(|s| *s <= now)
                .collect();
            let rows = self
                .db(move |db| db.transfer_history(id, tier, first, i64::MAX))
                .await?;
            (from, starts, rows)
        } else {
            let from = if range == HistoryRange::Year {
                now - 365 * DAY
            } else {
                since
            };
            let starts = days(from.max(since), now, &zone);
            let first = starts.first().copied().unwrap_or(now);
            // From before the hours that are kept there are whole days, in UTC. Each belongs to
            // the local day that its noon is in.
            let hours = Tier::Hours.kept_from(now);
            let rows = self
                .db(move |db| {
                    let mut rows = Vec::new();
                    if first < hours {
                        rows = db.transfer_history(id, Tier::Days, first - DAY / 2, hours)?;
                        for (start, _) in &mut rows {
                            *start += DAY / 2;
                        }
                    }
                    let first = first.max(hours);
                    rows.extend(db.transfer_history(id, Tier::Hours, first, i64::MAX)?);
                    Ok(rows)
                })
                .await?;
            (from.min(first), starts, rows)
        };
        rows.extend(unsaved);
        let moved = into_buckets(&starts, &rows);
        Ok(TransferHistory {
            totals: summed(&totals),
            from: from * 1000,
            until: now * 1000,
            starts: starts.iter().map(|s| s * 1000).collect(),
            downloaded: moved.iter().map(|m| m.downloaded).collect(),
            uploaded: moved.iter().map(|m| m.uploaded).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn moved(downloaded: u64, uploaded: u64) -> Moved {
        Moved {
            downloaded,
            uploaded,
        }
    }

    #[test]
    fn counts_what_is_new() {
        let mut s = State::default();
        s.count(&[(1, moved(100, 5)), (2, moved(0, 0))], NOW);
        s.count(&[(1, moved(100, 5)), (2, moved(0, 7))], NOW + 1);
        s.count(&[(1, moved(150, 5)), (2, moved(0, 7))], NOW + 600);
        let totals = |s: &State, id| s.totals[&id].moved;
        assert_eq!(totals(&s, 1), moved(150, 5));
        assert_eq!(totals(&s, 2), moved(0, 7));
        assert_eq!(totals(&s, SERVER), moved(150, 12));
        assert_eq!(s.totals[&2].since, NOW * 1000);
        let slot = Tier::FiveMinutes.start_of(NOW);
        assert_eq!(s.unsaved[&(1, slot)], moved(100, 5));
        assert_eq!(s.unsaved[&(1, slot + 600)], moved(50, 0));
        assert_eq!(s.unsaved[&(SERVER, slot)], moved(100, 12));
        // The server's numbers stay when a space goes, and its counters starting over (the
        // space was made again) count from 0.
        s.count(&[(1, moved(10, 0))], NOW + 601);
        assert_eq!(totals(&s, SERVER), moved(160, 12));
    }

    #[test]
    fn local_days_with_a_change_of_clocks() {
        let zone = jiff::tz::TimeZone::get("America/Los_Angeles").unwrap();
        // 2026-10-30 to 2026-11-02, noon: the clocks went back on 2026-11-01.
        let noon = |day: i8, month: i8| {
            jiff::civil::date(2026, month, day)
                .at(12, 0, 0, 0)
                .to_zoned_datetime(zone.clone())
                .unwrap()
                .timestamp()
                .as_second()
        };
        let starts = days(noon(30, 10), noon(2, 11), &zone);
        let long: Vec<i64> = starts.windows(2).map(|w| (w[1] - w[0]) / HOUR).collect();
        assert_eq!(long, [24, 24, 25]);
        // Four years: every fourth day.
        let starts = days(noon(1, 1), noon(1, 1) + 4 * 365 * DAY, &zone);
        assert!(starts.len() <= MOST_DAYS && starts.len() > 300);
    }

    #[test]
    fn buckets_take_what_starts_in_them() {
        let rows = [
            (5, moved(1, 0)),
            (10, moved(2, 1)),
            (19, moved(4, 0)),
            (25, moved(8, 0)),
        ];
        assert_eq!(
            into_buckets(&[10, 20], &rows),
            [moved(6, 1), moved(8, 0)],
            "what is before the first is left out"
        );
        assert!(into_buckets(&[], &rows).is_empty());
    }
}
