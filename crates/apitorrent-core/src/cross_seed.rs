//! Cross-seeding: looking for a finished torrent on the space's other indexers, and seeding what
//! matches there too, from the files that are already here.
//!
//! - **I2P.** Indexers are on the ordinary network, and what they list is too. So nothing is
//!   asked about a torrent that is only on I2P.
//! - **Asking.** The space's `search` plugins are asked for the title (see [`query`]). One torrent
//!   at a time with a pause in between, whoever asks. By itself (off by default) it also keeps to
//!   a number of searches a day for each indexer, doesn't repeat one for weeks, and leaves an
//!   indexer that failed alone for a while.
//! - **Comparing.** Of what is found, only `.torrent` files of nearly the same size and name are
//!   downloaded, a few per search and never one twice. Their files are looked for among those here
//!   the way a new torrent's are (see `library`).
//! - **Adding.** A match that is here whole is added stopped, with hard links or clones of the
//!   files, checked in full, and started only if every piece is right. One that isn't is kept as
//!   an offer, unless the settings say to add those too.
//! - **Files.** A match's files go in a folder where nothing is yet: beside the original, under
//!   the same name, it would take the original's files for its own and could download over them.
//!   The links themselves are copy-on-write in the engine.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use apitorrent_metainfo::Torrent;
use apitorrent_plugin_api::{SearchHit, TorrentSearch};
use apitorrent_types::cross_seed::{
    CrossSeedMatch, CrossSeedObstacle, CrossSeedOffer, CrossSeedOverview, CrossSeedPhase,
    CrossSeedProblem, CrossSeedSettings, CrossSeedState, IncompleteMatches, MAX_PAUSE_SECS,
    MIN_PAUSE_SECS,
};
use apitorrent_types::files::{MoveCompleted, TopFolder};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::search::SearchSource;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::unpack::Unpack;
use apitorrent_types::{AddSource, AddTorrentRequest};
use base64::Engine as _;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::db::cross_seed::MatchRow;
use crate::library::{self, MatchedBy};
use crate::search::{SearchedHit, whole};
use crate::{Core, CoreError, EngineState, Key, TorrentId, episode, now_ms};

/// The tag of the torrents it adds. They get no label: programs that add torrents look for
/// theirs by label, and would take a match for a new download.
pub const TAG: &str = "cross-seed";
/// The folder for matches in the original's save folder.
const FOLDER: &str = "cross-seeds";
/// The most `.torrent` files downloaded for one search.
const MAX_FETCHED: usize = 10;
/// How far a match's size may be off, in percent: a few small files more or less.
const SIZE_PERCENT: u64 = 2;
/// The most files listed as missing.
const MAX_MISSING: usize = 20;
const MAX_OFFERS: usize = 200;
/// The most torrents waiting for a search someone asked for.
const MAX_WAITING: usize = 1000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// A result that was compared isn't downloaded again for this long.
const COMPARED_FOR_MS: i64 = 90 * DAY_MS;
/// The longest an indexer that keeps failing is left alone.
const MAX_REST_MS: i64 = DAY_MS;

/// How patient it is. The tests shorten it.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Between torrents; `None` as the settings say.
    pub pause: Option<Duration>,
    /// Between the `.torrent` files downloaded for one search.
    pub fetches: Duration,
    /// How often it looks for torrents to search for by itself.
    pub idle: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            pause: None,
            fetches: Duration::from_secs(2),
            idle: Duration::from_secs(30),
        }
    }
}

/// What a torrent added here was added for. Kept with its file options.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CrossSeed {
    /// The torrent whose files it has.
    pub of: TorrentId,
    /// It was added stopped, and starts once its check finds everything.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
}

/// How the content library is used for a torrent, when not as the settings say.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reuse {
    /// Copy what can't be linked or cloned.
    pub copy: bool,
    /// Take files that match in part.
    pub partial: bool,
}

/// What is different about adding a match.
#[derive(Debug, Clone)]
pub(crate) struct Adding {
    pub cross_seed: CrossSeed,
    pub reuse: Reuse,
}

#[derive(Debug, Default)]
pub(crate) struct CrossSeeds {
    book: Mutex<Book>,
    pace: Mutex<Pace>,
    wake: Notify,
    /// Held from choosing a match's folder until it is there.
    adding: tokio::sync::Mutex<()>,
}

/// What is known about searches. All of it but `searched` is forgotten at a restart.
#[derive(Debug, Default)]
struct Book {
    /// When each torrent was searched for, by indexer, as in the database.
    searched: HashMap<Key, HashMap<String, i64>>,
    /// Asked for by someone, in order.
    waiting: VecDeque<Key>,
    now: Option<(Key, CrossSeedPhase)>,
    /// When the last search ended.
    last: Option<i64>,
    /// When a torrent was last searched for, whether or not an indexer answered.
    tried: HashMap<Key, i64>,
    problems: HashMap<Key, Vec<CrossSeedProblem>>,
    /// Indexers that failed: until when they are left alone, and how long that was.
    resting: HashMap<(SpaceId, String), (i64, i64)>,
}

impl Book {
    fn last_searched(&self, key: &Key) -> Option<i64> {
        let kept = self.searched.get(key).into_iter().flat_map(HashMap::values);
        kept.chain(self.tried.get(key)).max().copied()
    }

    /// How often an indexer was asked in the last 24 hours.
    fn asked_today(&self, space: SpaceId, indexer: &str, now: i64) -> usize {
        self.searched
            .iter()
            .filter(|(k, _)| k.space == space)
            .filter_map(|(_, by)| by.get(indexer))
            .filter(|at| **at > now - DAY_MS)
            .count()
    }

    /// When the next search may start, after the last one.
    fn next_at(&self, pause: Duration, now: i64) -> i64 {
        let pause = i64::try_from(pause.as_millis()).unwrap_or(i64::MAX);
        // A clock that was set back holds nothing up for longer than the pause.
        self.last
            .map_or(now, |last| last.min(now).saturating_add(pause))
    }
}

pub(crate) fn validate(s: &CrossSeedSettings) -> Result<(), Text> {
    if !(MIN_PAUSE_SECS..=MAX_PAUSE_SECS).contains(&s.pause_secs) {
        return Err(text!(
            "the pause between cross-seed searches must be {least} to {most} seconds",
            least = MIN_PAUSE_SECS,
            most = MAX_PAUSE_SECS
        ));
    }
    if s.per_day == 0 {
        return Err(text!("cross-seed searches a day must be at least 1"));
    }
    let folder = s.folder.trim();
    if !folder.is_empty() && !Path::new(folder).is_absolute() {
        return Err(text!(
            "the folder for cross-seeds must be a full path on the server: \"{folder}\"",
            folder
        ));
    }
    Ok(())
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static BRACKETS: LazyLock<Regex> = LazyLock::new(|| re(r"\[[^\]]*\]|\{[^}]*\}"));
/// A season without an episode: `S01`, `Season 1`, `S01-S03`.
static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(.*?[^a-z0-9])(s\d{1,3}(?:[ ._]?-[ ._]?s\d{1,3})?|season[ ._]\d{1,3})(?:[^a-z0-9]|$)")
});
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(.*[^A-Za-z0-9])((?:19|20)\d\d)(?:[^A-Za-z0-9]|$)"));
static GROUP: LazyLock<Regex> = LazyLock::new(|| re(r"-[A-Za-z0-9]{2,}$"));
static RESOLUTION: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[^a-z0-9])(\d{3,4}p|4k)(?:[^a-z0-9]|$)"));

/// Lowercase words, without apostrophes, which releases leave out.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What to ask the indexers for. They want every word to match, and names differ between them
/// after the title: so it is the title with its episode, season, or year. Without any of those it
/// is the whole name but the group.
fn query(name: &str) -> String {
    let name = episode::without_ending(name.trim());
    let asked = if let Some(e) = episode::parse(name) {
        let first = e.episodes[0];
        // Others may not have the group in front.
        let show = words(&BRACKETS.replace_all(e.head(), " ")).join(" ");
        match e.season {
            Some(season) => format!("{show} S{season:02}E{first:02}"),
            None => format!("{show} {first:02}"),
        }
    } else {
        let bare = BRACKETS.replace_all(name, " ");
        let bare = bare.trim();
        if let Some(c) = SEASON.captures(bare) {
            format!("{} {}", words(&c[1]).join(" "), words(&c[2]).join(" "))
        } else if let Some(c) = YEAR.captures(bare) {
            format!("{} {}", words(&c[1]).join(" "), &c[2])
        } else {
            words(&GROUP.replace(bare, "")).join(" ")
        }
    };
    let asked = if asked.trim().is_empty() {
        words(name).join(" ")
    } else {
        asked
    };
    asked
        .chars()
        .take(apitorrent_types::search::MAX_QUERY)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn resolution(name: &str) -> Option<String> {
    let c = RESOLUTION.captures(name)?;
    Some(c[1].to_lowercase().replace("4k", "2160p"))
}

/// Whether a result may be the same content: nearly the same size, every word that was asked
/// for, and no other resolution.
fn plausible(name: &str, size: u64, asked: &str, hit: &SearchHit) -> bool {
    let near = whole(hit.size).is_some_and(|s| s.abs_diff(size) <= size / 100 * SIZE_PERCENT);
    let theirs: HashSet<String> = words(&hit.title).into_iter().collect();
    let same_resolution = match (resolution(name), resolution(&hit.title)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    near && same_resolution && words(asked).iter().all(|w| theirs.contains(w))
}

/// What tells one result from another. A hash, as links hold keys.
fn result_id(hit: &SearchedHit) -> String {
    let mut h = Sha256::new();
    let size = whole(hit.hit.size).unwrap_or(0).to_string();
    for part in [&hit.indexer, &hit.hit.title, &size] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    hex::encode(h.finalize())
}

/// An indexer's name as a folder's, on every system.
fn folder_name(indexer: &str) -> String {
    let name: String = indexer
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " .-_()".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(60)
        .collect();
    let name = name.trim_matches([' ', '.']);
    let device = |n: &str| {
        let stem = n.split('.').next().unwrap_or(n).to_ascii_lowercase();
        ["con", "prn", "aux", "nul"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.ends_with(|c: char| c.is_ascii_digit()))
    };
    if name.is_empty() || device(name) {
        format!("indexer {name}").trim_end().to_owned()
    } else {
        name.to_owned()
    }
}

/// The folder all matches for a torrent go in, each indexer's in its own.
fn base_folder(setting: &str, save_path: &Path) -> PathBuf {
    let setting = setting.trim();
    if !setting.is_empty() {
        return PathBuf::from(setting);
    }
    // One that is a match itself is in there already.
    save_path
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == FOLDER))
        .map_or_else(|| save_path.join(FOLDER), Path::to_path_buf)
}

/// How much of a torrent is here.
struct Fit {
    here: u64,
    missing: Vec<String>,
    missing_count: u32,
    /// Where files come from, to see whether they can be shared.
    from: Vec<PathBuf>,
}

/// The torrent that is searched for.
struct Original {
    name: String,
    size: u64,
    save_path: PathBuf,
}

impl Core {
    fn cross_seeds(&self) -> MutexGuard<'_, Book> {
        self.inner
            .cross_seeds
            .book
            .lock()
            .expect("cross-seed lock poisoned")
    }

    /// For tests: how patient it is.
    #[doc(hidden)]
    pub fn set_cross_seed_pace(&self, pace: Pace) {
        *self
            .inner
            .cross_seeds
            .pace
            .lock()
            .expect("pace lock poisoned") = pace;
        self.inner.cross_seeds.wake.notify_one();
    }

    fn cross_seed_pace(&self) -> Pace {
        *self
            .inner
            .cross_seeds
            .pace
            .lock()
            .expect("pace lock poisoned")
    }

    fn cross_seed_pause(&self) -> Duration {
        let set = Duration::from_secs(self.settings().cross_seed.pause_secs.into());
        self.cross_seed_pace().pause.unwrap_or(set)
    }

    pub(crate) fn cross_seed_settings_changed(&self) {
        self.inner.cross_seeds.wake.notify_one();
    }

    pub(crate) async fn restore_cross_seeds(&self) -> Result<(), CoreError> {
        let rows = self.db(|db| db.cross_seed_searches()).await?;
        let mut book = self.cross_seeds();
        book.last = rows.iter().map(|(_, _, at)| *at).max();
        for (key, indexer, at) in rows {
            book.searched.entry(key).or_default().insert(indexer, at);
        }
        Ok(())
    }

    pub(crate) fn forget_cross_seeds(&self, key: &Key) {
        let mut book = self.cross_seeds();
        book.searched.remove(key);
        book.tried.remove(key);
        book.problems.remove(key);
        book.waiting.retain(|k| k != key);
    }

    /// A torrent that can be searched for: finished, not in trouble, and not only on I2P.
    fn cross_seed_original(&self, key: &Key) -> Result<Original, CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let e = torrents.get(key).ok_or(CoreError::NotFound)?;
        if e.network == TorrentNetwork::I2p {
            return Err(CoreError::InvalidRequest(text!(
                "a torrent that is only on I2P can't be cross-seeded: indexers would learn of it"
            )));
        }
        let stats = e.handle.stats();
        if !stats.finished || stats.wanted_total == 0 || stats.error.is_some() {
            return Err(CoreError::InvalidRequest(text!(
                "only a finished torrent can be cross-seeded"
            )));
        }
        Ok(Original {
            name: e.torrent.info.name.clone(),
            size: content_size(&e.torrent),
            save_path: e.save_path.clone(),
        })
    }

    /// Search for a torrent, after those that wait already. One that was searched for within
    /// the last hour isn't again: what that found is the answer.
    pub async fn cross_seed(&self, key: &Key) -> Result<CrossSeedState, CoreError> {
        self.cross_seed_original(key)?;
        let sources = self.search_sources(key.space).await;
        if sources.sources.is_empty() {
            return Err(CoreError::InvalidRequest(text!(
                "there is nothing to search yet: set up a search plugin first"
            )));
        }
        {
            let mut book = self.cross_seeds();
            let recent = book
                .last_searched(key)
                .is_some_and(|at| at > now_ms() - HOUR_MS);
            let under_way =
                book.waiting.contains(key) || book.now.as_ref().is_some_and(|(k, _)| k == key);
            if !recent && !under_way {
                if book.waiting.len() >= MAX_WAITING {
                    return Err(CoreError::Busy(text!(
                        "{most} torrents are waiting to be searched for already",
                        most = MAX_WAITING
                    )));
                }
                book.waiting.push_back(key.clone());
            }
        }
        self.inner.cross_seeds.wake.notify_one();
        self.cross_seed_state(key).await
    }

    /// What searching for a torrent found so far.
    pub async fn cross_seed_state(&self, key: &Key) -> Result<CrossSeedState, CoreError> {
        if !self.taken(key) {
            return Err(CoreError::NotFound);
        }
        let k = key.clone();
        let rows = self.db(move |db| db.cross_seed_matches(Some(&k))).await?;
        let mut matches = self.shown_matches(rows);
        matches.sort_by_key(|(_, m)| std::cmp::Reverse(m.found_at));
        let pause = self.cross_seed_pause();
        let now = now_ms();
        let book = self.cross_seeds();
        let place = book.waiting.iter().position(|k| k == key);
        let phase = match (&book.now, place) {
            (Some((k, phase)), _) if k == key => *phase,
            (_, Some(_)) => CrossSeedPhase::Waiting,
            _ => CrossSeedPhase::Idle,
        };
        let searched_at = book.last_searched(key);
        Ok(CrossSeedState {
            phase,
            starts_at: place.map(|n| {
                let ahead = i32::try_from(n).unwrap_or(i32::MAX);
                let first = book.next_at(pause, now);
                let ahead = i64::try_from(pause.saturating_mul(ahead.unsigned_abs()).as_millis());
                first.max(now).saturating_add(ahead.unwrap_or(i64::MAX))
            }),
            searched_at,
            again_at: searched_at.map(|at| at + HOUR_MS).filter(|at| *at > now),
            problems: book.problems.get(key).cloned().unwrap_or_default(),
            matches: matches.into_iter().map(|(_, m)| m).collect(),
        })
    }

    /// Stored matches, with whether each is here now.
    fn shown_matches(&self, rows: Vec<MatchRow>) -> Vec<(Key, CrossSeedMatch)> {
        rows.into_iter()
            .filter_map(|r| {
                let mut m: CrossSeedMatch = serde_json::from_str(&r.record).ok()?;
                m.added = self.taken(&Key::new(r.key.space, r.id));
                Some((r.key, m))
            })
            .collect()
    }

    /// How searching goes in a space, and the matches that weren't added.
    pub async fn cross_seed_overview(
        &self,
        space: SpaceId,
    ) -> Result<CrossSeedOverview, CoreError> {
        let sources = self.search_sources(space).await.sources;
        let rows = self.db(|db| db.cross_seed_matches(None)).await?;
        let rows = rows.into_iter().filter(|r| r.key.space == space).collect();
        let name = |key: &Key| {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents.get(key).map(|e| e.name().to_owned())
        };
        let mut offers: Vec<CrossSeedOffer> = self
            .shown_matches(rows)
            .into_iter()
            .filter(|(_, m)| !m.added && m.obstacle.is_some())
            .filter_map(|(key, found)| {
                Some(CrossSeedOffer {
                    torrent_name: name(&key)?,
                    torrent: key.id,
                    found,
                })
            })
            .collect();
        offers.sort_by_key(|o| std::cmp::Reverse(o.found.found_at));
        offers.truncate(MAX_OFFERS);
        let settings = self.settings().cross_seed;
        let left = if settings.automatic {
            let finished = self.cross_seed_finished(space);
            let book = self.cross_seeds();
            finished
                .iter()
                .filter(|(k, _)| !due(&book, &settings, k, &sources, now_ms()).is_empty())
                .count()
        } else {
            0
        };
        let current = self.cross_seeds().now.as_ref().map(|(k, _)| k.clone());
        Ok(CrossSeedOverview {
            indexers: u32::try_from(sources.len()).unwrap_or(u32::MAX),
            left: u32::try_from(left).unwrap_or(u32::MAX),
            current: current.filter(|k| k.space == space).and_then(|k| name(&k)),
            offers,
        })
    }

    /// The finished torrents of a space that weren't added for others and aren't only on I2P, with
    /// when they finished.
    fn cross_seed_finished(&self, space: SpaceId) -> Vec<(Key, i64)> {
        self.inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, e)| {
                k.space == space
                    && e.files.cross_seed.is_none()
                    && e.network != TorrentNetwork::I2p
                    && e.completed != crate::db::Completed::NotYet
                    && !e.moving
            })
            .map(|(k, e)| (k.clone(), e.completed.at().unwrap_or(0)))
            .collect()
    }

    pub(crate) async fn cross_seed_loop(self) {
        loop {
            if self.stopping() {
                return;
            }
            let wait = self.cross_seed_pass().await;
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.inner.cross_seeds.wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
        }
    }

    /// Search for the torrent whose turn it is, if there is one. Returns how long to wait until
    /// looking again.
    async fn cross_seed_pass(&self) -> Duration {
        let idle = self.cross_seed_pace().idle;
        let settings = self.settings().cross_seed;
        let (rest, asked) = {
            let mut book = self.cross_seeds();
            let now = now_ms();
            let rest = book.next_at(self.cross_seed_pause(), now) - now;
            if rest > 0 {
                (u64::try_from(rest).unwrap_or(0), None)
            } else {
                (0, book.waiting.pop_front())
            }
        };
        if rest > 0 {
            return Duration::from_millis(rest).min(idle.max(Duration::from_secs(1)));
        }
        let chosen = match asked {
            Some(key) => {
                let sources = self.search_sources(key.space).await.sources;
                Some((key, sources))
            }
            None if settings.automatic => self.next_cross_seed(&settings).await,
            None => None,
        };
        let Some((key, sources)) = chosen else {
            return idle;
        };
        self.cross_seeds().now = Some((key.clone(), CrossSeedPhase::Searching));
        let done = tokio::select! {
            done = self.search_cross_seeds(&key, sources, &settings) => done,
            () = self.inner.stop.notified() => Ok(()),
        };
        if let Err(e) = done {
            tracing::warn!(torrent = %key, error = %e, "cross-seed search failed");
        }
        let mut book = self.cross_seeds();
        book.now = None;
        book.last = Some(now_ms());
        Duration::ZERO
    }

    /// The torrent to search for next, unasked: the one that finished last among those an
    /// indexer can be asked about now.
    async fn next_cross_seed(
        &self,
        settings: &CrossSeedSettings,
    ) -> Option<(Key, Vec<SearchSource>)> {
        for space in self.spaces() {
            let sources = self.search_sources(space.id).await.sources;
            if sources.is_empty() {
                continue;
            }
            let mut finished = self.cross_seed_finished(space.id);
            finished.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
            let now = now_ms();
            let book = self.cross_seeds();
            let ready: Vec<SearchSource> = sources
                .into_iter()
                .filter(|s| {
                    let resting = book.resting.get(&(space.id, s.name.clone()));
                    resting.is_none_or(|(until, _)| *until <= now)
                        && book.asked_today(space.id, &s.name, now) < settings.per_day as usize
                })
                .collect();
            for (key, _) in finished {
                let due = due(&book, settings, &key, &ready, now);
                if !due.is_empty() && self.cross_seed_original(&key).is_ok() {
                    return Some((key, due));
                }
            }
        }
        None
    }

    async fn search_cross_seeds(
        &self,
        key: &Key,
        sources: Vec<SearchSource>,
        settings: &CrossSeedSettings,
    ) -> Result<(), CoreError> {
        // It may be gone, or incomplete, since it was asked for.
        let Ok(original) = self.cross_seed_original(key) else {
            return Ok(());
        };
        let Some(plugins) = self.torrent_search() else {
            return Ok(());
        };
        let asked = query(&original.name);
        let mut asking = tokio::task::JoinSet::new();
        for source in sources {
            let answer = plugins.search(key.space, source.clone(), asked.clone());
            asking.spawn(async move { (source, answer.await) });
        }
        let (mut hits, mut answered, mut problems) = (Vec::new(), Vec::new(), Vec::new());
        while let Some(done) = asking.join_next().await {
            let Ok((source, answer)) = done else { continue };
            let rest = (key.space, source.name.clone());
            match answer {
                Ok(found) => {
                    self.cross_seeds().resting.remove(&rest);
                    answered.push(source.name.clone());
                    hits.extend(found.into_iter().map(|h| SearchedHit::new(&source, h)));
                }
                Err(e) => {
                    let mut book = self.cross_seeds();
                    let before = book.resting.get(&rest).map_or(0, |(_, long)| *long);
                    let long = (before * 2).clamp(HOUR_MS, MAX_REST_MS);
                    book.resting.insert(rest, (now_ms() + long, long));
                    problems.push(CrossSeedProblem {
                        indexer: source.name,
                        error: e.message,
                    });
                }
            }
        }
        problems.sort_by(|a, b| a.indexer.cmp(&b.indexer));
        let now = now_ms();
        {
            let mut book = self.cross_seeds();
            book.now = Some((key.clone(), CrossSeedPhase::Comparing));
            book.tried.insert(key.clone(), now);
            book.problems.insert(key.clone(), problems);
            let by = book.searched.entry(key.clone()).or_default();
            by.extend(answered.iter().map(|name| (name.clone(), now)));
        }
        let k = key.clone();
        self.db(move |db| db.save_cross_seed_search(&k, &answered, now))
            .await?;
        self.compare_cross_seeds(key, &original, &asked, hits, &*plugins, settings)
            .await
    }

    /// Download the results that may be the same content, and compare them.
    async fn compare_cross_seeds(
        &self,
        key: &Key,
        original: &Original,
        asked: &str,
        mut hits: Vec<SearchedHit>,
        plugins: &dyn TorrentSearch,
        settings: &CrossSeedSettings,
    ) -> Result<(), CoreError> {
        let (k, since) = (key.clone(), now_ms() - COMPARED_FOR_MS);
        let compared = self.db(move |db| db.cross_seed_compared(&k, since)).await?;
        let mut seen: HashSet<String> = compared.into_iter().collect();
        hits.retain(|h| {
            h.hit.torrent.is_some()
                && plausible(&original.name, original.size, asked, &h.hit)
                && !h.ids().any(|id| self.taken(&Key::new(key.space, id)))
                && seen.insert(result_id(h))
        });
        // The likeliest first.
        hits.sort_by_key(|h| whole(h.hit.size).unwrap_or(0).abs_diff(original.size));
        for (n, hit) in hits.into_iter().take(MAX_FETCHED).enumerate() {
            if n > 0 {
                tokio::time::sleep(self.cross_seed_pace().fetches).await;
            }
            // It may have moved to I2P since.
            if self.cross_seed_original(key).is_err() {
                return Ok(());
            }
            let link = hit.hit.torrent.clone().expect("only those with one");
            let source = self
                .follow_result(plugins, key.space, hit.plugin.clone(), link)
                .await;
            let bytes = match source {
                Ok(AddSource::TorrentFile { data }) => {
                    base64::engine::general_purpose::STANDARD.decode(data)
                }
                // Without its files there is nothing to compare.
                Ok(_) => continue,
                Err(e) => {
                    // It is tried again with the next search.
                    tracing::info!(torrent = %key, indexer = %hit.indexer, error = %e, "couldn't download a cross-seed result");
                    continue;
                }
            };
            let (k, id, now) = (key.clone(), result_id(&hit), now_ms());
            self.db(move |db| db.save_cross_seed_compared(&k, &id, now))
                .await?;
            let Some((bytes, torrent)) = bytes
                .ok()
                .and_then(|b| Torrent::from_bytes(&b).ok().map(|t| (b, Arc::new(t))))
            else {
                continue;
            };
            self.settle_match(key, original, &hit, bytes, torrent, settings)
                .await?;
        }
        Ok(())
    }

    /// See how much of a result is here, and add it, offer it, or let it go.
    async fn settle_match(
        &self,
        key: &Key,
        original: &Original,
        hit: &SearchedHit,
        bytes: Vec<u8>,
        torrent: Arc<Torrent>,
        settings: &CrossSeedSettings,
    ) -> Result<(), CoreError> {
        let id = torrent.info.info_hashes().id_string();
        if self.taken(&Key::new(key.space, id.clone())) || self.cross_seed_original(key).is_err() {
            return Ok(());
        }
        // While files are being moved they are in neither place, and this is remembered.
        let moving = self.inner.move_lock.lock().await;
        let fit = self.cross_seed_fit(&torrent).await;
        drop(moving);
        if fit.here == 0 {
            return Ok(());
        }
        let whole = fit.missing_count == 0;
        let mut found = CrossSeedMatch {
            id: id.clone(),
            name: torrent.info.name.clone(),
            indexer: hit.indexer.clone(),
            details: hit.hit.details.clone(),
            private: torrent.info.private,
            size: content_size(&torrent),
            here: fit.here,
            missing: fit.missing,
            missing_count: fit.missing_count,
            found_at: now_ms(),
            obstacle: None,
            added: false,
        };
        if whole || settings.incomplete == IncompleteMatches::Add {
            let added = self
                .add_match(key, original, &found, &bytes, &torrent, &fit.from, false)
                .await;
            found.obstacle = match added {
                Ok(_) | Err(CoreError::Duplicate) => None,
                Err(CoreError::NeedsCopy(_)) => Some(CrossSeedObstacle::OtherDrive),
                Err(e) => {
                    tracing::warn!(torrent = %key, found = %id, error = %e, "couldn't add a cross-seed");
                    Some(CrossSeedObstacle::Failed)
                }
            };
        } else {
            found.obstacle = Some(CrossSeedObstacle::Incomplete);
        }
        let row = MatchRow {
            key: key.clone(),
            id,
            record: serde_json::to_string(&found).expect("a match serializes"),
        };
        self.db(move |db| db.save_cross_seed_match(&row, Some(&bytes)))
            .await?;
        Ok(())
    }

    /// Add a match that wasn't, because someone wants it. What is missing is downloaded.
    pub async fn add_cross_seed(&self, key: &Key, id: &str) -> Result<TorrentId, CoreError> {
        let original = self.cross_seed_original(key)?;
        let (k, wanted) = (key.clone(), id.to_owned());
        let (record, bytes) = self
            .db(move |db| db.cross_seed_match(&k, &wanted))
            .await?
            .ok_or(CoreError::NotFound)?;
        let mut found: CrossSeedMatch = serde_json::from_str(&record)
            .map_err(|_| CoreError::InvalidRequest(text!("this match can't be read any more")))?;
        let torrent = Arc::new(
            Torrent::from_bytes(&bytes).map_err(|e| CoreError::InvalidTorrent(Text::from(e)))?,
        );
        // Things may have changed since it was found.
        let fit = self.cross_seed_fit(&torrent).await;
        found.missing_count = fit.missing_count;
        let added = self
            .add_match(key, &original, &found, &bytes, &torrent, &fit.from, true)
            .await?;
        found.obstacle = None;
        let row = MatchRow {
            key: key.clone(),
            id: id.to_owned(),
            record: serde_json::to_string(&found).expect("a match serializes"),
        };
        self.db(move |db| db.save_cross_seed_match(&row, None))
            .await?;
        Ok(added)
    }

    /// Forget a match. The same result isn't offered again for some months.
    pub async fn dismiss_cross_seed(&self, key: &Key, id: &str) -> Result<(), CoreError> {
        let (k, id) = (key.clone(), id.to_owned());
        if self
            .db(move |db| db.remove_cross_seed_match(&k, &id))
            .await?
        {
            Ok(())
        } else {
            Err(CoreError::NotFound)
        }
    }

    /// How much of a torrent's data is here, without changing anything.
    async fn cross_seed_fit(&self, torrent: &Arc<Torrent>) -> Fit {
        let id = torrent.info.info_hashes().id_string();
        let files = torrent.info.files.len();
        // Nothing is there yet, whatever the folder will be.
        let nowhere = vec![PathBuf::new(); files];
        let matches = self
            .library_matches(&id, torrent, nowhere.clone(), &vec![4; files], true)
            .await
            .map_or_else(Vec::new, |(matches, _)| matches);
        let torrent = torrent.clone();
        tokio::task::spawn_blocking(move || {
            let mut places = nowhere;
            for m in matches.iter().filter(|m| m.full) {
                places[m.file].clone_from(&m.from);
            }
            let sampler = library::Sampler::new(&torrent);
            let mut whole: HashSet<usize> = HashSet::new();
            for m in matches.iter().filter(|m| m.full) {
                // A name and a size say little about a small file; the pieces around it do.
                if m.by != MatchedBy::Name || sampler.fits_among(m.file, &places) {
                    whole.insert(m.file);
                }
            }
            let mut fit = Fit {
                here: 0,
                missing: Vec::new(),
                missing_count: 0,
                from: matches.into_iter().map(|m| m.from).collect(),
            };
            for (i, f) in torrent.info.files.iter().enumerate() {
                if f.is_pad() || f.length == 0 {
                    continue;
                }
                if whole.contains(&i) {
                    fit.here += f.length;
                } else {
                    fit.missing_count += 1;
                    if fit.missing.len() < MAX_MISSING {
                        // Without the torrent's own folder, which is the same for all.
                        let inside = &f.path[usize::from(f.path.len() > 1)..];
                        fit.missing.push(inside.join("/"));
                    }
                }
            }
            fit
        })
        .await
        .expect("comparing files panicked")
    }

    /// Add a match with links to the files that are here. One that is here whole waits stopped
    /// for its check. `asked`: someone wants this one, so what can't be linked may be copied, as
    /// the library's settings say.
    #[allow(clippy::too_many_arguments, reason = "all of it is about one match")]
    async fn add_match(
        &self,
        key: &Key,
        original: &Original,
        found: &CrossSeedMatch,
        bytes: &[u8],
        torrent: &Arc<Torrent>,
        from: &[PathBuf],
        asked: bool,
    ) -> Result<TorrentId, CoreError> {
        let _adding = self.inner.cross_seeds.adding.lock().await;
        let setting = self.settings().cross_seed.folder;
        let base = base_folder(&setting, &original.save_path).join(folder_name(&found.indexer));
        self.resolve_save_path(key.space, Some(&base.to_string_lossy()), None)?;
        let naming = self.choose_naming(&base).await;
        let layout = Self::named_layout(torrent, naming);
        let tops: HashSet<String> = layout.iter().filter_map(|p| p.first().cloned()).collect();
        let copy = asked && self.settings().library.allow_copy;
        let (from, folder) = (from.to_vec(), base.clone());
        let place = tokio::task::spawn_blocking(move || {
            let free = |dir: &Path| {
                tops.iter()
                    .all(|t| std::fs::symlink_metadata(dir.join(t)).is_err())
            };
            // Two torrents of one indexer can have the same name.
            let dir = std::iter::once(folder.clone())
                .chain((2..1000).map(|n| {
                    let mut name = folder.file_name().unwrap_or_default().to_owned();
                    name.push(format!(" ({n})"));
                    folder.with_file_name(name)
                }))
                .find(|dir| free(dir))?;
            (copy || can_share(&from, &dir)).then_some(dir)
        })
        .await
        .expect("looking for a folder panicked")
        .ok_or_else(|| {
            CoreError::NeedsCopy(text!(
                "the files are on a drive that can't share them with {base}",
                base = base.display()
            ))
        })?;
        let whole = found.missing_count == 0;
        let req = AddTorrentRequest {
            save_path: Some(place.to_string_lossy().into_owned()),
            paused: whole,
            tags: vec![TAG.to_owned()],
            // It has the files it has, where they are.
            skip_files: Some(false),
            top_folder: Some(TopFolder::AsIs),
            move_completed: Some(MoveCompleted::default()),
            unpack: Some(Unpack::default()),
            ..AddTorrentRequest::new(AddSource::TorrentFile {
                data: String::new(),
            })
        };
        let adding = Adding {
            cross_seed: CrossSeed {
                of: key.id.clone(),
                start: whole,
            },
            reuse: Reuse {
                copy,
                partial: !whole,
            },
        };
        let id = self
            .add_bytes(key.space, bytes.to_vec(), req, Some(adding))
            .await?;
        tracing::info!(torrent = %key, added = %id, indexer = %found.indexer, whole, "cross-seed added");
        Ok(id)
    }

    /// Start the matches whose check found everything. The others stay stopped: starting them
    /// would download what is missing, which nobody asked for.
    pub(crate) async fn start_cross_seeds(&self) {
        let checked: Vec<(Key, bool)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(_, e)| e.files.cross_seed.as_ref().is_some_and(|c| c.start))
            .filter_map(|(k, e)| {
                let stats = e.handle.stats();
                let looked = !stats.entries.is_empty() && stats.state != EngineState::Checking;
                looked.then(|| (k.clone(), stats.finished && stats.error.is_none()))
            })
            .collect();
        for (key, whole) in checked {
            {
                let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
                let Some(c) = torrents
                    .get_mut(&key)
                    .and_then(|e| e.files.cross_seed.as_mut())
                else {
                    continue;
                };
                c.start = false;
            }
            if whole {
                if let Err(e) = self.resume(&key).await {
                    tracing::warn!(torrent = %key, error = %e, "couldn't start a cross-seed");
                }
            } else {
                tracing::info!(torrent = %key, "a cross-seed isn't complete after all, and stays stopped");
            }
            // Last: after a stop in between, it is looked at once more.
            if let Err(e) = self.save_file_options(&key).await {
                tracing::warn!(torrent = %key, error = %e, "couldn't save a cross-seed's state");
            }
        }
    }
}

/// The indexers that weren't asked about a torrent lately, or never.
fn due(
    book: &Book,
    settings: &CrossSeedSettings,
    key: &Key,
    sources: &[SearchSource],
    now: i64,
) -> Vec<SearchSource> {
    let repeat = i64::from(settings.repeat_days) * DAY_MS;
    let by = book.searched.get(key);
    sources
        .iter()
        .filter(|s| {
            by.and_then(|by| by.get(&s.name))
                .is_none_or(|at| repeat > 0 && *at <= now - repeat)
        })
        .cloned()
        .collect()
}

/// The size of a torrent's files, without padding.
fn content_size(torrent: &Torrent) -> u64 {
    let files = torrent.info.files.iter().filter(|f| !f.is_pad());
    files.map(|f| f.length).sum()
}

/// Whether files can be linked or cloned into a folder: tried with one from each folder they
/// come from. Leaves nothing behind.
fn can_share(from: &[PathBuf], dir: &Path) -> bool {
    let new = dir
        .ancestors()
        .take_while(|a| !a.exists())
        .map(Path::to_path_buf)
        .collect::<Vec<_>>();
    let probe = dir.join(".apitorrent-link-test");
    let mut tried = HashSet::new();
    let shared = from.iter().filter(|f| tried.insert(f.parent())).all(|f| {
        let linked = library::materialize(f, &probe, true, false).is_some();
        let _ = std::fs::remove_file(&probe);
        linked
    });
    if !shared {
        // Only empty folders go.
        for made in new {
            let _ = std::fs::remove_dir(made);
        }
    }
    shared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_the_title() {
        for (name, asked) in [
            (
                "Show.Name.S01E05.The.Title.1080p.WEB-DL.H264-GRP.mkv",
                "show name S01E05",
            ),
            ("Show Name 1x05 720p", "show name S01E05"),
            ("Show.Name.S01E05E06.1080p", "show name S01E05"),
            ("Show.Name.S02.1080p.WEB-DL-GRP", "show name s02"),
            ("Show Name Season 2 Complete", "show name season 2"),
            (
                "[Group] Some Show - 07 [1080p][ABCD1234].mkv",
                "some show 07",
            ),
            (
                "A.Film.Title.2019.1080p.BluRay.x264-GRP",
                "a film title 2019",
            ),
            ("2001.A.Space.Film.1968.2160p", "2001 a space film 1968"),
            ("1917.2019.1080p", "1917 2019"),
            ("Don't.Stop.2020.mkv", "dont stop 2020"),
            (
                "ubuntu-26.04-desktop-amd64.iso",
                "ubuntu 26 04 desktop amd64 iso",
            ),
            ("Some.Tool.v1.2-GRP", "some tool v1 2"),
            ("[only a tag]", "only a tag"),
        ] {
            assert_eq!(query(name), asked, "{name}");
        }
        assert!(query(&"x".repeat(1000)).len() <= apitorrent_types::search::MAX_QUERY);
    }

    #[test]
    fn only_what_may_be_the_same_is_downloaded() {
        #[allow(clippy::cast_precision_loss)]
        let hit = |title: &str, size: u64| SearchHit {
            title: title.into(),
            size: Some(size as f64),
            ..SearchHit::default()
        };
        let name = "Show.Name.S01E05.1080p.WEB-GRP";
        let is = |h: &SearchHit| plausible(name, 1_000_000, &query(name), h);
        assert!(is(&hit("Show Name S01E05 1080p WEB GRP", 1_015_000)));
        assert!(is(&hit("Show.Name.S01E05.WEB-OTHER", 985_000)));
        assert!(!is(&hit("Show Name S01E05 1080p WEB GRP", 1_030_000)));
        assert!(!is(&hit("Show Name S01E05 720p WEB GRP", 1_000_000)));
        assert!(!is(&hit("Show Name S01E06 1080p WEB GRP", 1_000_000)));
        assert!(!is(&SearchHit {
            title: name.into(),
            ..SearchHit::default()
        }));
    }

    #[test]
    fn folders_are_safe_and_never_nested() {
        assert_eq!(folder_name("Some Indexer (API)"), "Some Indexer (API)");
        assert_eq!(folder_name("../a/b\\c:d"), "-a-b-c-d");
        assert_eq!(folder_name(" .. "), "indexer");
        assert_eq!(folder_name("CON"), "indexer CON");
        assert_eq!(folder_name("com1.x"), "indexer com1.x");
        let save = Path::new("/data/tv");
        assert_eq!(base_folder("", save), save.join(FOLDER));
        let nested = save.join(FOLDER).join("One");
        assert_eq!(base_folder("", &nested), save.join(FOLDER));
        assert_eq!(base_folder(" /links ", &nested), Path::new("/links"));
    }

    #[test]
    fn indexers_are_left_in_peace() {
        let source = |name: &str| SearchSource {
            plugin: "p".into(),
            id: "0".into(),
            name: name.into(),
        };
        let sources = [source("a"), source("b")];
        let key = Key::new(1, "t");
        let now = 100 * DAY_MS;
        let mut book = Book::default();
        let mut settings = CrossSeedSettings::default();
        let names = |book: &Book, settings: &CrossSeedSettings| -> Vec<String> {
            let due = due(book, settings, &key, &sources, now);
            due.into_iter().map(|s| s.name).collect()
        };
        assert_eq!(names(&book, &settings), ["a", "b"]);
        let by = book.searched.entry(key.clone()).or_default();
        by.insert("a".into(), now - 29 * DAY_MS);
        by.insert("b".into(), now - 31 * DAY_MS);
        assert_eq!(names(&book, &settings), ["b"]);
        settings.repeat_days = 0;
        assert!(names(&book, &settings).is_empty());

        book.searched
            .entry(Key::new(1, "u"))
            .or_default()
            .insert("a".into(), now - HOUR_MS);
        assert_eq!(book.asked_today(1, "a", now), 1);
        assert_eq!(book.asked_today(2, "a", now), 0);

        let minute = Duration::from_secs(60);
        assert_eq!(book.next_at(minute, now), now);
        book.last = Some(now - 20_000);
        assert_eq!(book.next_at(minute, now), now + 40_000);
        // The clock was set back.
        book.last = Some(now + DAY_MS);
        assert_eq!(book.next_at(minute, now), now + 60_000);
    }

    #[test]
    fn settings_are_checked() {
        let ok = CrossSeedSettings::default();
        assert!(!ok.automatic);
        assert_eq!(validate(&ok), Ok(()));
        for bad in [
            CrossSeedSettings {
                pause_secs: 29,
                ..ok.clone()
            },
            CrossSeedSettings {
                per_day: 0,
                ..ok.clone()
            },
            CrossSeedSettings {
                folder: "links".into(),
                ..ok.clone()
            },
        ] {
            assert!(validate(&bad).is_err(), "{bad:?}");
        }
    }
}
