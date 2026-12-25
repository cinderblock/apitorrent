//! Clean-up rules: which torrents one matches, and doing what it says.
//!
//! These rules can remove torrents and their files, so when something isn't certain, nothing
//! happens:
//!
//! - All of a rule's conditions must hold. One that can't be told holds the torrent back, and
//!   the dry run says why ([`CleanupHold`]).
//! - A torrent is looked at again right before the rule acts on it, and so is the rule.
//! - Files only ever go to the trash. If they can't, the torrent stays too.
//! - A tracker that is down hasn't said anything. One that has just begun to say it doesn't know
//!   a torrent may be having trouble, so a rule asks for how long it has to say so.
//! - Removing for free space stops once what is free, together with what the trash holds, is
//!   enough, and leaves alone what would free nothing.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use apitorrent_types::cleanup::{
    CleanupAction, CleanupEntry, CleanupHold, CleanupLogEntry, CleanupOrder, CleanupReason,
    CleanupSpec, CleanupWhen,
};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::tags::TagEdit;
use apitorrent_types::{TorrentState, TorrentSummary};

use super::db::RuleRow;
use super::now_ms;
use crate::adapters::Known;
use crate::seeding::{self, SeedState};
use crate::trash::RemovedFiles;
use crate::{Core, CoreError, Key, storage, tags};

/// What failed is tried again after this long.
const RETRY_MS: i64 = 10 * 60 * 1000;
/// Trackers that weren't asked about for this long may have changed their mind meanwhile.
const FORGET_WORD: Duration = Duration::from_mins(5);
/// The most trackers, labels or tags in one condition.
const MAX_LISTED: usize = 200;

/// Since when a torrent's trackers have said they don't know it, and when they last did.
pub(super) type Unregistered = HashMap<Key, (Instant, Instant)>;

/// What a rule would do now.
#[derive(Debug, Default)]
pub(super) struct Plan {
    /// The torrents that match and that it has something to do with, in its order.
    pub entries: Vec<CleanupEntry>,
    /// Every torrent that matches.
    pub matching: HashSet<String>,
}

/// A torrent that matches so far.
struct Found {
    key: Key,
    t: TorrentSummary,
    seed: SeedState,
    reasons: Vec<CleanupReason>,
    hold: Option<CleanupHold>,
}

/// The drive a folder is on, and what it has.
#[derive(Debug, Clone)]
struct Room {
    volume: String,
    free: u64,
    trash: u64,
}

/// [`Room`]s by folder, or why one can't be told.
type Rooms = HashMap<PathBuf, Result<Room, Text>>;

fn invalid(e: Text) -> CoreError {
    CoreError::InvalidRequest(e)
}

/// Whole minutes in `ms` milliseconds.
fn minutes(ms: u64) -> u32 {
    u32::try_from(ms / 60_000).unwrap_or(u32::MAX)
}

/// Check a clean-up rule before storing it, and tidy it.
pub(super) fn check(spec: &mut CleanupSpec) -> Result<(), CoreError> {
    let w = &mut spec.when;
    if w.ratio.is_some_and(|r| !r.is_finite() || r <= 0.0) {
        return Err(invalid(text!("the ratio must be a number above 0")));
    }
    if [w.seed_minutes, w.idle_minutes, w.age_minutes].contains(&Some(0)) {
        return Err(invalid(text!("a time must be at least a minute")));
    }
    if [w.min_size, w.max_size, w.free_below].contains(&Some(0)) {
        return Err(invalid(text!("a size must be at least a byte")));
    }
    if let (Some(min), Some(max)) = (w.min_size, w.max_size)
        && min > max
    {
        return Err(invalid(text!("the smallest size is above the largest")));
    }
    for t in &mut w.trackers {
        *t = t.trim().trim_matches('.').to_lowercase();
        if t.is_empty() || t.contains(['/', ':', ' ']) {
            return Err(invalid(text!(
                "a tracker is given by its host name, not \"{name}\"",
                name = t
            )));
        }
    }
    for l in &mut w.labels {
        *l = l.trim().to_owned();
    }
    for list in [&mut w.trackers, &mut w.labels] {
        list.sort();
        list.dedup();
        if list.len() > MAX_LISTED {
            return Err(invalid(text!(
                "at most {most} in one condition",
                most = MAX_LISTED
            )));
        }
    }
    w.tags = tags::checked(&w.tags)?;
    w.without_tags = tags::checked(&w.without_tags)?;
    let any = w.ratio.is_some()
        || w.seed_minutes.is_some()
        || w.idle_minutes.is_some()
        || w.age_minutes.is_some()
        || w.min_size.is_some()
        || w.max_size.is_some()
        || w.free_below.is_some()
        || w.unregistered_minutes.is_some()
        || !w.trackers.is_empty()
        || !w.labels.is_empty()
        || !w.tags.is_empty();
    if !any {
        return Err(invalid(text!(
            "a clean-up rule needs a condition: without one it would match every torrent"
        )));
    }
    match &mut spec.action {
        CleanupAction::Label { label } => {
            *label = label
                .take()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty());
            if label.as_ref().is_some_and(|l| l.len() > 100) {
                return Err(invalid(text!("the label is longer than 100 characters")));
            }
        }
        CleanupAction::Tag { tags } => {
            *tags = tags::checked(tags)?;
            if tags.is_empty() {
                return Err(invalid(text!("say which tags to put on")));
            }
        }
        CleanupAction::Remove if w.free_below.is_some() => {
            return Err(invalid(text!(
                "removing torrents and keeping their files frees no space, so it would go on \
                 until none are left"
            )));
        }
        CleanupAction::Stop | CleanupAction::Remove | CleanupAction::RemoveWithFiles => {}
    }
    Ok(())
}

/// Whether `host` is `name`, or below it.
fn under(host: &str, name: &str) -> bool {
    host.strip_suffix(name)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// Whether a torrent meets the conditions that can be told from it alone: which ones, and what
/// still holds it back. `None`: it doesn't match.
fn judge(
    when: &CleanupWhen,
    t: &TorrentSummary,
    seed: &SeedState,
    now: i64,
) -> Option<(Vec<CleanupReason>, Option<CleanupHold>)> {
    // A torrent with every file skipped shows as complete, and has nothing.
    let finished = t.progress >= 1.0 && !t.all_skipped && t.state != TorrentState::Metadata;
    if !finished && !when.unfinished {
        return None;
    }
    let mut why = Vec::new();
    if when.without_tags.iter().any(|x| t.tags.contains(x)) {
        return None;
    }
    if !when.labels.is_empty() {
        let own = t.label.as_deref().unwrap_or_default();
        when.labels.iter().find(|l| *l == own)?;
        why.push(CleanupReason::Label {
            label: t.label.clone().filter(|l| !l.is_empty()),
        });
    }
    if !when.tags.is_empty() {
        let tag = when.tags.iter().find(|x| t.tags.contains(x))?;
        why.push(CleanupReason::Tag { tag: tag.clone() });
    }
    if !when.trackers.is_empty() {
        let host = t
            .trackers
            .iter()
            .find(|h| when.trackers.iter().any(|name| under(h, name)))?;
        why.push(CleanupReason::Tracker { host: host.clone() });
    }
    if when.min_size.is_some() || when.max_size.is_some() {
        let least = when.min_size.unwrap_or(0);
        let most = when.max_size.unwrap_or(u64::MAX);
        if t.state == TorrentState::Metadata || !(least..=most).contains(&t.size) {
            return None;
        }
        why.push(CleanupReason::Size { bytes: t.size });
    }
    let ratio = seeding::ratio(t.uploaded, t.downloaded, t.size);
    if let Some(least) = when.ratio {
        if ratio < least {
            return None;
        }
        why.push(CleanupReason::Ratio { ratio });
    }
    if let Some(least) = when.seed_minutes {
        let minutes = minutes(seed.seed_ms);
        if minutes < least {
            return None;
        }
        why.push(CleanupReason::Seeded { minutes });
    }
    if let Some(least) = when.idle_minutes {
        let minutes = minutes(seed.idle_ms);
        if minutes < least {
            return None;
        }
        why.push(CleanupReason::Idle { minutes });
    }
    let mut hold = match t.state {
        TorrentState::Metadata | TorrentState::Checking | TorrentState::Moving => {
            Some(CleanupHold::Busy)
        }
        TorrentState::Error => Some(CleanupHold::Error),
        _ => t.waiting_in.as_ref().map(|o| CleanupHold::OtherClient {
            client: o.client.to_string(),
        }),
    };
    if let Some(least) = when.age_minutes {
        if t.added_at > 0 {
            let minutes = minutes(u64::try_from(now - t.added_at).unwrap_or(0));
            if minutes < least {
                return None;
            }
            why.push(CleanupReason::Age { minutes });
        } else {
            hold.get_or_insert(CleanupHold::AgeUnknown);
        }
    }
    Some((why, hold))
}

/// Whether the action would leave the torrent as it is.
fn changes_nothing(action: &CleanupAction, t: &TorrentSummary) -> bool {
    match action {
        CleanupAction::Stop => t.state == TorrentState::Paused,
        CleanupAction::Label { label } => {
            t.label.as_ref().filter(|l| !l.is_empty()) == label.as_ref()
        }
        CleanupAction::Tag { tags } => tags.iter().all(|x| t.tags.contains(x)),
        CleanupAction::Remove | CleanupAction::RemoveWithFiles => false,
    }
}

/// Where a torrent's files are now.
fn folder(t: &TorrentSummary) -> PathBuf {
    PathBuf::from(t.unfinished_dir.as_ref().unwrap_or(&t.save_path))
}

/// Drop the torrents on drives that have `least` free. What the trash holds counts: it only
/// waits to be emptied, and removing more torrents wouldn't empty it.
fn keep_short_of_room(found: Vec<Found>, least: u64, rooms: &Rooms) -> Vec<Found> {
    found
        .into_iter()
        .filter_map(|mut f| {
            match &rooms[&folder(&f.t)] {
                Ok(r) if r.free.saturating_add(r.trash) >= least => return None,
                Ok(r) => f.reasons.push(CleanupReason::FreeSpace {
                    free: r.free,
                    trash: r.trash,
                }),
                Err(error) => {
                    let error = error.clone();
                    f.hold
                        .get_or_insert(CleanupHold::FreeSpaceUnknown { error });
                }
            }
            Some(f)
        })
        .collect()
}

/// Put the torrents that go first, first.
fn sort(found: &mut [Found], first: CleanupOrder) {
    let ratio = |f: &Found| seeding::ratio(f.t.uploaded, f.t.downloaded, f.t.size);
    found.sort_by(|a, b| {
        match first {
            CleanupOrder::Oldest => a.t.added_at.cmp(&b.t.added_at),
            CleanupOrder::Idlest => b.seed.idle_ms.cmp(&a.seed.idle_ms),
            CleanupOrder::Ratio => ratio(b).total_cmp(&ratio(a)),
            CleanupOrder::Largest => b.t.size.cmp(&a.t.size),
        }
        .then_with(|| a.t.id.cmp(&b.t.id))
    });
}

impl Core {
    /// What a rule would do now with a space's torrents, or with one of them. `acted`: what it
    /// did with those that have matched ever since.
    pub(super) async fn cleanup_plan(
        &self,
        space: SpaceId,
        spec: &CleanupSpec,
        acted: &[CleanupLogEntry],
        only: Option<&str>,
    ) -> Plan {
        let when = &spec.when;
        let now = now_ms();
        let torrents = match only {
            Some(id) => self
                .store()
                .get(&Key::new(space, id.to_owned()))
                .into_iter()
                .collect(),
            None => self.list(Some(space)),
        };
        let mut found: Vec<Found> = torrents
            .into_iter()
            .filter_map(|t| {
                let key = Key::new(space, t.id.clone());
                let seed = self.seed_state(&key);
                let (reasons, hold) = judge(when, &t, &seed, now)?;
                Some(Found {
                    key,
                    t,
                    seed,
                    reasons,
                    hold,
                })
            })
            .collect();
        if let Some(least) = when.unregistered_minutes {
            self.keep_unregistered(&mut found, least).await;
        }
        let mut rooms = Rooms::new();
        if let Some(least) = when.free_below {
            rooms = self
                .rooms(found.iter().map(|f| folder(&f.t)).collect())
                .await;
            found = keep_short_of_room(found, least, &rooms);
        }
        let matching = found.iter().map(|f| f.t.id.clone()).collect();
        found.retain(|f| !changes_nothing(&spec.action, &f.t));
        for f in found.iter_mut().filter(|f| f.hold.is_none()) {
            f.hold = acted
                .iter()
                .find(|a| a.torrent_id == f.t.id)
                .and_then(|a| match &a.error {
                    None => Some(CleanupHold::Done),
                    Some(error) => (now - a.at < RETRY_MS).then(|| CleanupHold::Failed {
                        error: error.clone(),
                    }),
                });
        }
        sort(&mut found, spec.first);
        if let (Some(least), CleanupAction::RemoveWithFiles) = (when.free_below, &spec.action) {
            self.stop_at_enough_room(&mut found, least, &rooms).await;
        }
        Plan {
            entries: found
                .into_iter()
                .map(|f| CleanupEntry {
                    torrent_id: f.t.id,
                    name: f.t.name,
                    size: f.t.size,
                    reasons: f.reasons,
                    hold: f.hold,
                })
                .collect(),
            matching,
        }
    }

    /// Drop the torrents a tracker knows, or doesn't clearly say it doesn't.
    async fn keep_unregistered(&self, found: &mut Vec<Found>, least: u32) {
        let mut kept = Vec::with_capacity(found.len());
        for mut f in found.drain(..) {
            if f.hold.is_some() {
                // What its trackers say makes no difference now.
                kept.push(f);
                continue;
            }
            match self.known_to_trackers(&f.key, &f.t.name).await {
                Known::Yes => {
                    self.unregistered().remove(&f.key);
                    continue;
                }
                Known::Unsure { host } => f.hold = Some(CleanupHold::TrackerSilent { host }),
                Known::No { .. }
                    if !matches!(f.t.state, TorrentState::Seeding | TorrentState::Downloading) =>
                {
                    f.hold = Some(CleanupHold::NotRunning);
                }
                Known::No { host, message } => {
                    let said = {
                        let mut all = self.unregistered();
                        let now = Instant::now();
                        let (since, last) = all.entry(f.key.clone()).or_insert((now, now));
                        if now - *last > FORGET_WORD {
                            *since = now;
                        }
                        *last = now;
                        now - *since
                    };
                    let minutes = u32::try_from(said.as_secs() / 60).unwrap_or(u32::MAX);
                    f.reasons.push(CleanupReason::Unregistered {
                        host,
                        message: message.clone(),
                        minutes,
                    });
                    if minutes < least {
                        f.hold = Some(CleanupHold::TrackerRecent { minutes, of: least });
                    }
                }
            }
            kept.push(f);
        }
        *found = kept;
    }

    fn unregistered(&self) -> std::sync::MutexGuard<'_, Unregistered> {
        self.auto()
            .unregistered
            .lock()
            .expect("unregistered lock poisoned")
    }

    /// Hold back the torrents that needn't go, as those before them free enough, and those that
    /// would free nothing.
    async fn stop_at_enough_room(&self, found: &mut [Found], least: u64, rooms: &Rooms) {
        let system = self.has_system_trash();
        // What each drive will have.
        let mut free: HashMap<&str, u64> = HashMap::new();
        for f in found.iter_mut().filter(|f| f.hold.is_none()) {
            if system {
                f.hold = Some(CleanupHold::SystemTrash);
                continue;
            }
            let room = match &rooms[&folder(&f.t)] {
                Ok(r) => r,
                Err(error) => {
                    f.hold = Some(CleanupHold::FreeSpaceUnknown {
                        error: error.clone(),
                    });
                    continue;
                }
            };
            let free = free
                .entry(&room.volume)
                .or_insert(room.free.saturating_add(room.trash));
            if *free >= least {
                f.hold = Some(CleanupHold::EnoughRoom);
                continue;
            }
            match self.would_free(&f.key).await {
                Ok(0) => f.hold = Some(CleanupHold::FreesNothing),
                Ok(n) => *free = free.saturating_add(n),
                Err(e) => {
                    f.hold = Some(CleanupHold::FreeSpaceUnknown {
                        error: Text::of(&e),
                    });
                }
            }
        }
    }

    /// What the drives these folders are on have free, and in the trash.
    async fn rooms(&self, dirs: HashSet<PathBuf>) -> Rooms {
        let trash = match self.trash_status().await {
            Ok(s) => s.items,
            Err(e) => {
                let e = e.text();
                return dirs.into_iter().map(|d| (d, Err(e.clone()))).collect();
            }
        };
        tokio::task::spawn_blocking(move || {
            let mut trashed: HashMap<String, u64> = HashMap::new();
            for item in &trash {
                // An item on several drives counts on each: too few torrents go, not too many.
                let on: HashSet<String> = item
                    .folders
                    .iter()
                    .filter_map(|f| storage::volume(f.as_ref()).ok())
                    .collect();
                for volume in on {
                    let sum = trashed.entry(volume).or_default();
                    *sum = sum.saturating_add(item.frees);
                }
            }
            dirs.into_iter()
                .map(|d| {
                    let room = storage::volume(&d).and_then(|volume| {
                        Ok(Room {
                            free: storage::available(&d)?,
                            trash: trashed.get(&volume).copied().unwrap_or(0),
                            volume,
                        })
                    });
                    (d, room)
                })
                .collect()
        })
        .await
        .expect("asking for free space panicked")
    }

    /// Do what a clean-up rule says.
    pub(super) async fn run_cleanup(
        &self,
        rule: &RuleRow,
        spec: &CleanupSpec,
    ) -> Result<(), CoreError> {
        let id = rule.id.clone();
        let acted = self.auto_db(move |db| db.live_cleanups(&id)).await?;
        let plan = self.cleanup_plan(rule.space, spec, &acted, None).await;
        let (id, matching) = (rule.id.clone(), plan.matching);
        self.auto_db(move |db| db.end_cleanups(&id, &matching))
            .await?;
        for e in plan.entries.into_iter().filter(|e| e.hold.is_none()) {
            // Someone may have switched it off or changed it meanwhile, and what was true of
            // this torrent may not be any more.
            if self.stopping() || !self.still_on(rule).await? {
                return Ok(());
            }
            let again = self
                .cleanup_plan(rule.space, spec, &[], Some(&e.torrent_id))
                .await;
            let Some(e) = again.entries.into_iter().find(|e| e.hold.is_none()) else {
                continue;
            };
            let key = Key::new(rule.space, e.torrent_id.clone());
            let error = match self.clean_up(&key, &spec.action).await {
                Ok(()) => {
                    tracing::info!(rule = %rule.spec.name, torrent = %key, name = %e.name,
                        action = ?spec.action, reasons = ?e.reasons, "cleaned up");
                    None
                }
                Err(CoreError::NotFound) => continue,
                Err(error) => {
                    tracing::warn!(rule = %rule.spec.name, torrent = %key, name = %e.name,
                        action = ?spec.action, %error, "could not clean up");
                    Some(error.text())
                }
            };
            let here = error.is_some()
                || !matches!(
                    spec.action,
                    CleanupAction::Remove | CleanupAction::RemoveWithFiles
                );
            let entry = CleanupLogEntry {
                torrent_id: e.torrent_id,
                name: e.name,
                at: now_ms(),
                action: spec.action.clone(),
                reasons: e.reasons,
                error,
            };
            let id = rule.id.clone();
            self.auto_db(move |db| db.log_cleanup(&id, &entry, here))
                .await?;
        }
        Ok(())
    }

    /// Whether a rule is still there, switched on, and the same.
    async fn still_on(&self, rule: &RuleRow) -> Result<bool, CoreError> {
        let id = rule.id.clone();
        let now = self.auto_db(move |db| db.rule(&id)).await?;
        Ok(now.is_some_and(|r| r.spec.enabled && r.spec.cleanup == rule.spec.cleanup))
    }

    async fn clean_up(&self, key: &Key, action: &CleanupAction) -> Result<(), CoreError> {
        match action {
            CleanupAction::Stop => self.pause(key).await,
            CleanupAction::Label { label } => self.set_label(key, label.clone()).await,
            CleanupAction::Tag { tags } => {
                let edit = TagEdit {
                    add: tags.clone(),
                    ..TagEdit::default()
                };
                self.edit_tags(key, &edit).await
            }
            CleanupAction::Remove => self.remove_with(key, RemovedFiles::Keep).await,
            CleanupAction::RemoveWithFiles => self.remove_with(key, RemovedFiles::Trash).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::{ClientKind, ImportOrigin};

    const MINUTE: i64 = 60_000;
    const NOW: i64 = 1_800_000_000_000;

    /// A finished torrent a day old: ratio 2, seeded for ten hours, idle for one.
    fn torrent() -> (TorrentSummary, SeedState) {
        let mut t = crate::store::tests::summary("aa", 1);
        t.state = TorrentState::Seeding;
        t.progress = 1.0;
        t.size = 1000;
        t.downloaded = 1000;
        t.uploaded = 2000;
        t.added_at = NOW - 24 * 60 * MINUTE;
        t.label = Some("tv".into());
        t.tags = vec!["hd".into(), "new".into()];
        t.trackers = vec!["tracker.example.org".into()];
        let seed = SeedState {
            seed_ms: 600 * 60_000,
            idle_ms: 60 * 60_000,
            ..SeedState::default()
        };
        (t, seed)
    }

    fn matches(when: &CleanupWhen, (t, seed): &(TorrentSummary, SeedState)) -> bool {
        judge(when, t, seed, NOW).is_some_and(|(why, hold)| {
            assert!(!why.is_empty(), "a match says why");
            hold.is_none()
        })
    }

    #[test]
    fn each_condition_is_a_threshold() {
        let t = torrent();
        let w = CleanupWhen::default;
        let yes = [
            CleanupWhen {
                ratio: Some(2.0),
                ..w()
            },
            CleanupWhen {
                seed_minutes: Some(600),
                ..w()
            },
            CleanupWhen {
                idle_minutes: Some(60),
                ..w()
            },
            CleanupWhen {
                age_minutes: Some(24 * 60),
                ..w()
            },
            CleanupWhen {
                trackers: vec!["example.org".into()],
                ..w()
            },
            CleanupWhen {
                trackers: vec!["other.net".into(), "tracker.example.org".into()],
                ..w()
            },
            CleanupWhen {
                labels: vec!["films".into(), "tv".into()],
                ..w()
            },
            CleanupWhen {
                tags: vec!["hd".into(), "x".into()],
                ..w()
            },
            CleanupWhen {
                min_size: Some(1000),
                max_size: Some(1000),
                ..w()
            },
        ];
        for when in &yes {
            assert!(matches(when, &t), "{when:?}");
            let but_tagged = CleanupWhen {
                without_tags: vec!["new".into()],
                ..when.clone()
            };
            assert!(
                judge(&but_tagged, &t.0, &t.1, NOW).is_none(),
                "{but_tagged:?}"
            );
            // Another condition that doesn't hold stops it.
            let and_more = CleanupWhen {
                ratio: Some(2.001),
                ..when.clone()
            };
            assert!(judge(&and_more, &t.0, &t.1, NOW).is_none(), "{and_more:?}");
        }
        let no = [
            CleanupWhen {
                ratio: Some(2.1),
                ..w()
            },
            CleanupWhen {
                seed_minutes: Some(601),
                ..w()
            },
            CleanupWhen {
                idle_minutes: Some(61),
                ..w()
            },
            CleanupWhen {
                age_minutes: Some(24 * 60 + 1),
                ..w()
            },
            CleanupWhen {
                trackers: vec!["ample.org".into()],
                ..w()
            },
            CleanupWhen {
                trackers: vec!["a.tracker.example.org".into()],
                ..w()
            },
            CleanupWhen {
                labels: vec!["TV".into(), String::new()],
                ..w()
            },
            CleanupWhen {
                tags: vec!["HD".into()],
                ..w()
            },
            CleanupWhen {
                min_size: Some(1001),
                ..w()
            },
            CleanupWhen {
                max_size: Some(999),
                ..w()
            },
        ];
        for when in &no {
            assert!(judge(when, &t.0, &t.1, NOW).is_none(), "{when:?}");
        }
    }

    #[test]
    fn no_label_is_a_label_condition() {
        let mut t = torrent();
        t.0.label = None;
        let when = CleanupWhen {
            labels: vec![String::new()],
            ..CleanupWhen::default()
        };
        assert!(matches(&when, &t));
        let when = CleanupWhen {
            labels: vec!["tv".into()],
            ..CleanupWhen::default()
        };
        assert!(judge(&when, &t.0, &t.1, NOW).is_none());
    }

    #[test]
    fn unfinished_torrents_only_when_asked_for() {
        let mut t = torrent();
        let when = CleanupWhen {
            age_minutes: Some(1),
            ..CleanupWhen::default()
        };
        let too = CleanupWhen {
            unfinished: true,
            ..when.clone()
        };
        t.0.state = TorrentState::Downloading;
        t.0.progress = 0.99;
        assert!(judge(&when, &t.0, &t.1, NOW).is_none());
        assert!(matches(&too, &t));
        // Nothing of it was downloaded, though nothing is missing.
        t.0.state = TorrentState::Paused;
        t.0.progress = 1.0;
        t.0.all_skipped = true;
        assert!(judge(&when, &t.0, &t.1, NOW).is_none());
        // A magnet link that is still looking for its file list isn't touched, and its size
        // isn't known.
        t.0.all_skipped = false;
        t.0.state = TorrentState::Metadata;
        assert!(judge(&when, &t.0, &t.1, NOW).is_none());
        assert!(!matches(&too, &t));
        let small = CleanupWhen {
            max_size: Some(5000),
            ..too
        };
        assert!(judge(&small, &t.0, &t.1, NOW).is_none());
    }

    #[test]
    fn what_is_not_certain_holds_it_back() {
        let when = CleanupWhen {
            age_minutes: Some(1),
            ..CleanupWhen::default()
        };
        let hold = |change: &dyn Fn(&mut TorrentSummary)| {
            let (mut t, seed) = torrent();
            change(&mut t);
            judge(&when, &t, &seed, NOW).expect("it matches").1
        };
        assert_eq!(hold(&|_| ()), None);
        for state in [TorrentState::Checking, TorrentState::Moving] {
            assert_eq!(hold(&|t| t.state = state), Some(CleanupHold::Busy));
        }
        assert_eq!(
            hold(&|t| t.state = TorrentState::Error),
            Some(CleanupHold::Error)
        );
        assert_eq!(hold(&|t| t.added_at = 0), Some(CleanupHold::AgeUnknown));
        let from = |t: &mut TorrentSummary| {
            t.waiting_in = Some(ImportOrigin {
                client: ClientKind::Deluge,
                config_dir: "/config".into(),
                machine: None,
            });
        };
        assert!(matches!(hold(&from), Some(CleanupHold::OtherClient { .. })));
        // A clock that was set back makes nothing old.
        let (mut t, seed) = torrent();
        t.added_at = NOW + 5 * MINUTE;
        assert!(judge(&when, &t, &seed, NOW).is_none());
    }

    #[test]
    fn rules_that_would_take_everything_are_refused() {
        let spec = |when: CleanupWhen, action: CleanupAction| CleanupSpec {
            when,
            action,
            first: CleanupOrder::default(),
        };
        let bad = |when: CleanupWhen| {
            check(&mut spec(when.clone(), CleanupAction::RemoveWithFiles)).is_err()
        };
        let w = CleanupWhen::default;
        assert!(bad(w()));
        assert!(bad(CleanupWhen {
            unfinished: true,
            ..w()
        }));
        assert!(bad(CleanupWhen {
            without_tags: vec!["keep".into()],
            ..w()
        }));
        assert!(
            bad(CleanupWhen {
                tags: vec!["  ".into()],
                ..w()
            }),
            "an empty tag is none"
        );
        assert!(bad(CleanupWhen {
            ratio: Some(0.0),
            ..w()
        }));
        assert!(bad(CleanupWhen {
            ratio: Some(f64::NAN),
            ..w()
        }));
        assert!(bad(CleanupWhen {
            age_minutes: Some(0),
            ..w()
        }));
        assert!(bad(CleanupWhen {
            trackers: vec![String::new()],
            ..w()
        }));
        assert!(bad(CleanupWhen {
            trackers: vec!["https://a.example/announce".into()],
            ..w()
        }));
        assert!(bad(CleanupWhen {
            min_size: Some(2),
            max_size: Some(1),
            ..w()
        }));
        assert!(!bad(CleanupWhen {
            free_below: Some(1),
            ..w()
        }));
        let room = CleanupWhen {
            free_below: Some(1),
            ..w()
        };
        assert!(check(&mut spec(room, CleanupAction::Remove)).is_err());
        let old = CleanupWhen {
            age_minutes: Some(1),
            ..w()
        };
        assert!(check(&mut spec(old.clone(), CleanupAction::Tag { tags: vec![] })).is_err());
        let mut tidy = spec(
            CleanupWhen {
                trackers: vec![" Example.ORG. ".into()],
                ..old
            },
            CleanupAction::Label {
                label: Some("  ".into()),
            },
        );
        check(&mut tidy).unwrap();
        assert_eq!(tidy.when.trackers, ["example.org"]);
        assert_eq!(tidy.action, CleanupAction::Label { label: None });
    }

    #[test]
    fn nothing_is_done_twice_over() {
        let (mut t, _) = torrent();
        assert!(!changes_nothing(&CleanupAction::Stop, &t));
        t.state = TorrentState::Paused;
        assert!(changes_nothing(&CleanupAction::Stop, &t));
        let label = |l: Option<&str>| CleanupAction::Label {
            label: l.map(str::to_owned),
        };
        assert!(changes_nothing(&label(Some("tv")), &t));
        assert!(!changes_nothing(&label(None), &t));
        let tag = |x: &[&str]| CleanupAction::Tag {
            tags: x.iter().map(|x| (*x).to_owned()).collect(),
        };
        assert!(changes_nothing(&tag(&["hd"]), &t));
        assert!(!changes_nothing(&tag(&["hd", "old"]), &t));
        assert!(!changes_nothing(&CleanupAction::Remove, &t));
    }

    #[derive(Debug)]
    struct NoTrash;

    impl crate::trash::SystemTrash for NoTrash {
        fn trash(&self, _: &[PathBuf]) -> Result<(), Text> {
            Err(Text::raw("not now"))
        }
    }

    fn found(key: Key, t: TorrentSummary) -> Found {
        Found {
            key,
            t,
            seed: SeedState::default(),
            reasons: Vec::new(),
            hold: None,
        }
    }

    /// Removing for space: the first in order go until there is enough, each drive on its own,
    /// and what would free nothing stays.
    #[tokio::test]
    async fn space_is_freed_until_there_is_enough() {
        use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
        use apitorrent_types::spaces::DEFAULT_SPACE;
        use apitorrent_types::{AddSource, AddTorrentRequest};
        use base64::Engine as _;

        const SIZE: usize = 256 * 1024;
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let core = Core::start(crate::CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: downloads.clone(),
            session: apitorrent_engine::SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..apitorrent_engine::SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let mut all = Vec::new();
        for (i, name) in (1u8..).zip(["linked", "one", "two", "three", "other"]) {
            let bytes = vec![i; SIZE];
            std::fs::write(downloads.join(name), &bytes).unwrap();
            let torrent = TorrentBuilder::new(name, Version::V1)
                .file(FileSource::from_bytes(&[], bytes))
                .build()
                .unwrap();
            let data = base64::engine::general_purpose::STANDARD.encode(torrent);
            let mut request = AddTorrentRequest::new(AddSource::TorrentFile { data });
            request.paused = true;
            let key = Key::new(
                DEFAULT_SPACE,
                core.add(DEFAULT_SPACE, request).await.unwrap(),
            );
            let mut t = core.store().get(&key).unwrap();
            t.added_at = i.into();
            if name == "other" {
                t.save_path = "elsewhere".into();
            }
            all.push(found(key, t));
        }
        std::fs::hard_link(downloads.join("linked"), downloads.join("linked too")).unwrap();
        all.reverse();
        sort(&mut all, CleanupOrder::Oldest);
        let here = folder(&all[1].t);
        let room = |volume: &str| {
            Ok(Room {
                volume: volume.into(),
                free: 1000,
                trash: 24,
            })
        };
        let mut rooms = Rooms::from([
            (here.clone(), room("a")),
            (PathBuf::from("elsewhere"), room("b")),
        ]);

        // A file and a half is missing, so two go.
        let least = 1024 + (SIZE + SIZE / 2) as u64;
        core.stop_at_enough_room(&mut all, least, &rooms).await;
        let holds: Vec<_> = all
            .iter_mut()
            .map(|f| (f.t.name.clone(), f.hold.take()))
            .collect();
        assert_eq!(
            holds,
            [
                ("linked".into(), Some(CleanupHold::FreesNothing)),
                ("one".into(), None),
                ("two".into(), None),
                ("three".into(), Some(CleanupHold::EnoughRoom)),
                ("other".into(), None),
            ]
        );

        // A drive with enough, the trash included, loses nothing at all.
        let one = || vec![found(all[1].key.clone(), all[1].t.clone())];
        assert_eq!(keep_short_of_room(one(), 1024, &rooms).len(), 0);
        assert_eq!(keep_short_of_room(one(), 1025, &rooms).len(), 1);
        // Nor does one that can't be asked.
        rooms.insert(here, Err(Text::raw("no answer")));
        assert!(matches!(
            keep_short_of_room(one(), 1, &rooms)[0].hold,
            Some(CleanupHold::FreeSpaceUnknown { .. })
        ));

        // What the system's own trash holds isn't known.
        core.use_system_trash(std::sync::Arc::new(NoTrash));
        core.stop_at_enough_room(&mut all, least, &rooms).await;
        assert!(all.iter().all(|f| f.hold == Some(CleanupHold::SystemTrash)));
        core.shutdown().await.unwrap();
    }
}
