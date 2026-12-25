//! When to announce to which tracker (BEP 3, with BEP 12 tiers).
//!
//! Pure scheduling state; the torrent actor runs the jobs it produces.
//!
//! - Each tier announces independently. Within a tier, trackers are tried in order (shuffled
//!   once, as BEP 12 asks); one that answers moves to the front.
//! - A tier that has failed on every tracker backs off exponentially, up to
//!   [`MAX_BACKOFF`].
//! - A tier's first successful announce carries `started`. Finishing the download sends
//!   `completed` straight away; stopping sends `stopped` to the tiers that had started.
//! - A hybrid torrent is announced under both its v1 hash and its truncated v2 hash, which
//!   are separate swarms on most trackers. Each hash is a separate lane. Only the first lane
//!   (the v1 hash) reports uploaded and downloaded; the others report 0, so a tracker that
//!   registers both hashes and credits them to one account counts each byte once. A tracker
//!   that credits accounts (every tracker of a private torrent, and any whose URL carries a
//!   passkey) gets the first lane only: where it maps both hashes to one torrent, a second
//!   session's numbers would reset its per-peer counter and the next announce would be
//!   credited again. libtorrent 2.0 sends the same totals under both hashes; see
//!   `plans/hybrid-announce-stats.md` for why this differs.
//! - The tiers can change while running ([`Announcer::retarget`]). A tier that keeps one of
//!   its trackers keeps its state, so a tracker that stays never sees `stopped` and
//!   `started` again; a started tier whose trackers are all gone gets `stopped`.
//! - A tier that was told `stopped` waits for that answer (or [`STOP_WAIT`]) before it
//!   announces again, so a tracker never hears the next `started` first.
//! - An announce asked for by hand ([`Announcer::announce_now`]) never goes sooner than the
//!   tracker allows: after its `min interval`, or [`DEFAULT_MIN_INTERVAL`] when it names
//!   none. Until then the next announce is planned for the first moment it may go.
//! - uploaded and downloaded are reported per tracker session, as BEP 3 defines them: the
//!   bytes since that tier's `started`, never the torrent's totals. A `started` after a
//!   stop therefore never repeats bytes the `stopped` already reported, which trackers
//!   that credit a new peer's first announce would count twice.

use apitorrent_text::{Text, text};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rand::seq::SliceRandom;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_tracker::ws::is_websocket;
use apitorrent_tracker::{AnnounceEvent, AnnounceResponse, ResponseQuirk, passkey};

/// Never announce more often than this, whatever the tracker says.
const MIN_INTERVAL: Duration = Duration::from_secs(60);
/// How long a tracker that names no minimum interval is left alone before an announce asked
/// for by hand, unless its regular interval is shorter. libtorrent's default.
const DEFAULT_MIN_INTERVAL: Duration = Duration::from_mins(5);
/// The same after a failed announce. Long enough that repeated clicks don't pile up.
const AFTER_FAILURE: Duration = Duration::from_secs(10);
/// Never wait longer than this between announces.
const MAX_INTERVAL: Duration = Duration::from_hours(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(60);
pub(crate) const MAX_BACKOFF: Duration = Duration::from_mins(30);
/// How long a tier waits for the answer to its `stopped` before announcing again anyway.
pub(crate) const STOP_WAIT: Duration = Duration::from_secs(20);

/// An entry's transfer totals since it was loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub uploaded: u64,
    pub downloaded: u64,
}

impl Totals {
    /// The bytes since `base`.
    fn since(self, base: Totals) -> Totals {
        Totals {
            uploaded: self.uploaded.saturating_sub(base.uploaded),
            downloaded: self.downloaded.saturating_sub(base.downloaded),
        }
    }
}

/// One announce to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Job {
    /// No other has the same, so an answer that comes late isn't taken for a later one's.
    pub id: u64,
    pub url: String,
    pub info_hash: Sha1Hash,
    pub event: AnnounceEvent,
    pub tracker_id: Option<String>,
    /// What to report: the bytes since this tracker session's `started`.
    pub report: Totals,
}

/// A new [`Job::id`].
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A tracker's latest status, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerStatus {
    pub url: String,
    pub tier: usize,
    /// Peers in the last successful response.
    pub peers: Option<u32>,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    pub error: Option<Text>,
    pub warning: Option<String>,
    /// What was wrong with the last successful response, worked around.
    pub quirks: Vec<ResponseQuirk>,
    /// When the next announce to it is planned. `None` while one is under way, while the
    /// entry isn't running, and for a tracker its tier isn't using.
    pub next: Option<Instant>,
    /// Until when the tracker wants no announce, not even one asked for by hand.
    pub not_before: Option<Instant>,
    /// The torrent can't use it now, so nothing is ever sent there.
    pub unused: bool,
}

impl TrackerStatus {
    /// Of one that nothing speaks to now.
    pub(crate) fn idle(url: &str, tier: usize, unused: bool) -> Self {
        Self {
            unused,
            ..fresh_status(url, tier)
        }
    }
}

/// What asking for an announce right away did, by tracker URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnnounceNow {
    /// Announced to now (or an announce was already under way).
    pub announcing: Vec<String>,
    /// Too soon for these trackers. Their next announce goes at the time given, the first
    /// moment they allow.
    pub waiting: Vec<(String, Instant)>,
}

/// Why nothing was announced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum AnnounceRefused {
    NotRunning,
    Checking,
    NoTrackers,
}

impl AnnounceRefused {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotRunning => text!("it isn't running, and only running torrents announce"),
            Self::Checking => text!("its files are being checked; it announces when that is done"),
            Self::NoTrackers => text!("it has no trackers"),
        }
    }
}

apitorrent_text::told!(AnnounceRefused);

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent states of one tracker session
struct Tier {
    urls: Vec<String>,
    current: usize,
    /// How many trackers in a row have failed in the current round.
    misses: usize,
    failures: u32,
    next: Instant,
    in_flight: bool,
    started: bool,
    completed_pending: bool,
    tracker_id: Option<String>,
    /// The entry's totals when this tracker session began; what it reports is counted from
    /// here. Set by the first `started`, or by the `stopped` that ended the last session.
    base: Option<Totals>,
    /// A `stopped` to `urls[current]` is under way; nothing else goes until it is answered
    /// or `next` passes.
    stopping: bool,
    /// Whose answer it waits for, while `in_flight` or `stopping`.
    awaits: u64,
    status: Vec<TrackerStatus>,
}

impl Tier {
    fn new(urls: &[String], index: usize, now: Instant, rng: &mut impl rand::Rng) -> Self {
        let mut urls = urls.to_vec();
        urls.shuffle(rng);
        let status = urls.iter().map(|u| fresh_status(u, index)).collect();
        Self {
            urls,
            current: 0,
            misses: 0,
            failures: 0,
            next: now,
            in_flight: false,
            started: false,
            completed_pending: false,
            tracker_id: None,
            base: None,
            stopping: false,
            awaits: 0,
            status,
        }
    }

    /// Take over an old tier's state, for the trackers this one keeps of it.
    fn adopt(&mut self, prev: Tier) {
        let index = self.status.first().map_or(0, |s| s.tier);
        // The trackers both list, in the old order (the working one first), then new ones.
        let mut urls: Vec<String> = prev
            .urls
            .iter()
            .filter(|u| self.urls.contains(u))
            .cloned()
            .collect();
        for u in &self.urls {
            if !urls.contains(u) {
                urls.push(u.clone());
            }
        }
        // An announce (or a `stopped`) still under way to a tracker that stays is this
        // tier's to finish.
        let flying = (prev.in_flight || prev.stopping)
            .then(|| prev.urls[prev.current].clone())
            .filter(|u| urls.contains(u));
        self.current = flying
            .as_ref()
            .and_then(|f| urls.iter().position(|u| u == f))
            .unwrap_or(0);
        self.in_flight = flying.is_some() && prev.in_flight;
        self.stopping = flying.is_some() && prev.stopping;
        self.awaits = prev.awaits;
        self.base = prev.base;
        self.status = urls
            .iter()
            .map(|u| {
                prev.status.iter().find(|s| &s.url == u).map_or_else(
                    || fresh_status(u, index),
                    |s| TrackerStatus {
                        tier: index,
                        ..s.clone()
                    },
                )
            })
            .collect();
        self.urls = urls;
        self.failures = prev.failures;
        self.next = prev.next;
        self.started = prev.started;
        self.completed_pending = prev.completed_pending;
        self.tracker_id = prev.tracker_id;
    }
}

fn fresh_status(url: &str, tier: usize) -> TrackerStatus {
    TrackerStatus {
        url: url.to_owned(),
        tier,
        peers: None,
        seeders: None,
        leechers: None,
        error: None,
        warning: None,
        quirks: Vec::new(),
        next: None,
        not_before: None,
        unused: false,
    }
}

/// The tiers a lane announces to, each with its index in `trackers`. A lane that doesn't
/// report transfer leaves out the trackers that credit accounts.
fn lane_tiers(
    trackers: &[Vec<String>],
    reports: bool,
    private: bool,
) -> impl Iterator<Item = (usize, Vec<String>)> + '_ {
    trackers.iter().enumerate().filter_map(move |(i, urls)| {
        let urls: Vec<String> = urls
            .iter()
            .filter(|u| reports || !credits_accounts(u, private))
            .cloned()
            .collect();
        (!urls.is_empty()).then_some((i, urls))
    })
}

/// Whether a tracker keeps per-account upload and download counts: every tracker of a
/// private torrent, and any whose URL carries a passkey.
pub(crate) fn credits_accounts(url: &str, private: bool) -> bool {
    private || passkey::find(url).is_some()
}

/// What a lane reports, given the bytes since its tracker session began.
fn lane_report(reports: bool, since: Totals) -> Totals {
    if reports { since } else { Totals::default() }
}

#[derive(Debug)]
struct Lane {
    info_hash: Sha1Hash,
    /// Whether this lane reports the entry's transfer. Only the first lane does.
    reports: bool,
    tiers: Vec<Tier>,
}

#[derive(Debug)]
pub(crate) struct Announcer {
    lanes: Vec<Lane>,
    /// The torrent is private: its trackers credit accounts.
    private: bool,
}

impl Announcer {
    /// Bytes of heap memory it owns: its tiers' tracker lists and statuses.
    pub(crate) fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let status = |s: &TrackerStatus| {
            heap::string(&s.url)
                + s.error.as_ref().map_or(0, Text::heap_size)
                + s.warning.as_ref().map_or(0, heap::string)
                + heap::vec(&s.quirks)
        };
        let tier = |t: &Tier| {
            heap::vec(&t.urls)
                + t.urls.iter().map(heap::string).sum::<u64>()
                + t.tracker_id.as_ref().map_or(0, heap::string)
                + heap::vec(&t.status)
                + t.status.iter().map(status).sum::<u64>()
        };
        heap::vec(&self.lanes)
            + self
                .lanes
                .iter()
                .map(|l| heap::vec(&l.tiers) + l.tiers.iter().map(tier).sum::<u64>())
                .sum::<u64>()
    }

    /// `hashes` lists the torrent's info hashes, the one that reports transfer first (the v1
    /// hash of a hybrid). `private` is the torrent's private flag.
    pub(crate) fn new(
        trackers: &[Vec<String>],
        hashes: &[Sha1Hash],
        private: bool,
        now: Instant,
    ) -> Self {
        let mut rng = rand::rng();
        let lanes = hashes
            .iter()
            .enumerate()
            .map(|(i, &info_hash)| {
                let reports = i == 0;
                Lane {
                    info_hash,
                    reports,
                    tiers: lane_tiers(trackers, reports, private)
                        .map(|(i, urls)| Tier::new(&urls, i, now, &mut rng))
                        .collect(),
                }
            })
            .collect();
        Self { lanes, private }
    }

    /// Every tracker URL.
    pub(crate) fn urls(&self) -> impl Iterator<Item = &str> {
        self.lanes
            .iter()
            .flat_map(|l| &l.tiers)
            .flat_map(|t| t.urls.iter().map(String::as_str))
    }

    /// When the next announce falls due, if one is waiting (none in flight counts: its
    /// result arrives as a message).
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.lanes
            .iter()
            .flat_map(|l| &l.tiers)
            .filter(|t| !t.in_flight || t.stopping)
            .map(|t| t.next)
            .min()
    }

    /// The announces that are due now. Each is marked in flight until its result comes back.
    #[cfg(test)]
    pub(crate) fn due(&mut self, now: Instant, totals: Totals) -> Vec<Job> {
        self.due_where(now, totals, |_| true)
    }

    /// The announces that are due now to trackers `allowed` accepts. A tier whose current
    /// tracker it refuses (another entry of the torrent announces there) waits, unchanged.
    /// `totals` are the entry's, for the stats each announce reports.
    pub(crate) fn due_where(
        &mut self,
        now: Instant,
        totals: Totals,
        allowed: impl Fn(&str) -> bool,
    ) -> Vec<Job> {
        let mut jobs = Vec::new();
        for lane in &mut self.lanes {
            let reports = lane.reports;
            for tier in &mut lane.tiers {
                if tier.stopping {
                    if tier.next > now {
                        continue;
                    }
                    // The `stopped` went unanswered: carry on without it.
                    tier.stopping = false;
                }
                if tier.in_flight || tier.next > now || !allowed(&tier.urls[tier.current]) {
                    continue;
                }
                let event = if !tier.started {
                    AnnounceEvent::Started
                } else if tier.completed_pending {
                    AnnounceEvent::Completed
                } else {
                    AnnounceEvent::None
                };
                let base = *tier.base.get_or_insert(totals);
                tier.in_flight = true;
                tier.awaits = next_id();
                jobs.push(Job {
                    id: tier.awaits,
                    url: tier.urls[tier.current].clone(),
                    info_hash: lane.info_hash,
                    event,
                    tracker_id: tier.tracker_id.clone(),
                    report: lane_report(reports, totals.since(base)),
                });
            }
        }
        jobs
    }

    /// `peers`: how many it named.
    pub(crate) fn on_success(
        &mut self,
        job: &Job,
        resp: &AnnounceResponse,
        peers: usize,
        now: Instant,
    ) {
        let Some(tier) = self.tier(job) else { return };
        if job.event == AnnounceEvent::Stopped {
            tier.stopping = false;
            tier.next = now;
            return;
        }
        tier.in_flight = false;
        tier.misses = 0;
        tier.failures = 0;
        match job.event {
            AnnounceEvent::Started => tier.started = true,
            AnnounceEvent::Completed => tier.completed_pending = false,
            _ => {}
        }
        if resp.tracker_id.is_some() {
            tier.tracker_id.clone_from(&resp.tracker_id);
        }
        // BEP 12: a tracker that answers moves to the front of its tier.
        if let Some(pos) = tier.urls.iter().position(|u| *u == job.url) {
            let url = tier.urls.remove(pos);
            tier.urls.insert(0, url);
        }
        tier.current = 0;
        let wait = resp
            .interval
            .max(resp.min_interval.unwrap_or_default())
            .clamp(MIN_INTERVAL, MAX_INTERVAL);
        tier.next = now + wait;
        if let Some(s) = tier.status.iter_mut().find(|s| s.url == job.url) {
            // A WebSocket tracker names none. It introduces them, one at a time.
            s.peers = (!is_websocket(&job.url)).then(|| u32::try_from(peers).unwrap_or(u32::MAX));
            s.seeders = resp.seeders;
            s.leechers = resp.leechers;
            s.error = None;
            s.warning.clone_from(&resp.warning);
            s.quirks.clone_from(&resp.quirks);
            let quiet = resp
                .min_interval
                .unwrap_or_else(|| resp.interval.min(DEFAULT_MIN_INTERVAL))
                .clamp(MIN_INTERVAL, MAX_INTERVAL);
            s.not_before = Some(now + quiet);
        }
    }

    pub(crate) fn on_failure(&mut self, job: &Job, error: &Text, now: Instant) {
        let Some(tier) = self.tier(job) else { return };
        if job.event == AnnounceEvent::Stopped {
            // The tracker drops the old session when it times out; carry on.
            tier.stopping = false;
            tier.next = now;
            return;
        }
        tier.in_flight = false;
        if let Some(s) = tier.status.iter_mut().find(|s| s.url == job.url) {
            s.error = Some(error.clone());
            // What it asked for when it last answered still holds.
            s.not_before = s.not_before.max(Some(now + AFTER_FAILURE));
        }
        tier.misses += 1;
        tier.current = (tier.current + 1) % tier.urls.len();
        if tier.misses < tier.urls.len() {
            // Try the next tracker in the tier straight away.
            tier.next = now;
            return;
        }
        // Every tracker in the tier failed: back off before another round.
        tier.misses = 0;
        let backoff = FIRST_BACKOFF
            .saturating_mul(1 << tier.failures.min(10))
            .min(MAX_BACKOFF);
        tier.failures += 1;
        tier.next = now + backoff;
    }

    /// The network it was sent over went away before the tracker answered: that is no fault
    /// of the tracker's, so it is due again at once.
    pub(crate) fn on_cut_off(&mut self, job: &Job, now: Instant) {
        if let Some(tier) = self.tier(job) {
            tier.in_flight = false;
            tier.next = now;
        }
    }

    /// The WebSocket trackers `which` accepts have forgotten us, with the connection to them,
    /// say. They bring nobody until they hear from us again.
    pub(crate) fn forgotten(&mut self, which: impl Fn(&str) -> bool) {
        for tier in self.lanes.iter_mut().flat_map(|l| l.tiers.iter_mut()) {
            let theirs = |s: &&mut TrackerStatus| is_websocket(&s.url) && which(&s.url);
            for s in tier.status.iter_mut().filter(theirs) {
                s.not_before = None;
            }
        }
    }

    /// Whether this is a tracker it announces a hash to, rather than one it lists for later, or
    /// doesn't list.
    pub(crate) fn is_at(&self, url: &str, hash: Sha1Hash) -> bool {
        let lanes = self.lanes.iter().filter(|l| l.info_hash == hash);
        lanes
            .flat_map(|l| &l.tiers)
            .any(|t| t.urls[t.current] == url)
    }

    /// Announce as soon as each tracker allows: make the tiers whose current tracker
    /// `wanted` accepts due now, or, when that is too soon for the tracker, due the moment it
    /// isn't. Adds what it did to `out`; the caller then sends what is due.
    pub(crate) fn announce_now(
        &mut self,
        now: Instant,
        wanted: impl Fn(&str) -> bool,
        out: &mut AnnounceNow,
    ) {
        for tier in self.lanes.iter_mut().flat_map(|l| l.tiers.iter_mut()) {
            let url = &tier.urls[tier.current];
            if !wanted(url) {
                continue;
            }
            // A `started` follows the `stopped` under way by itself.
            if !tier.in_flight && !tier.stopping {
                let allowed = tier
                    .status
                    .iter()
                    .find(|s| s.url == *url)
                    .and_then(|s| s.not_before)
                    .filter(|&at| at > now);
                if let Some(at) = allowed {
                    tier.next = tier.next.min(at);
                    // A hybrid torrent's second lane announces to the same tracker.
                    if !out.waiting.iter().any(|(u, _)| u == url) {
                        out.waiting.push((url.clone(), at));
                    }
                    continue;
                }
                tier.next = now;
            }
            if !out.announcing.contains(url) {
                out.announcing.push(url.clone());
            }
        }
        out.waiting.retain(|(u, _)| !out.announcing.contains(u));
    }

    /// The download just finished: tell every tier that has started, right away.
    pub(crate) fn completed(&mut self, now: Instant) {
        for tier in self.lanes.iter_mut().flat_map(|l| l.tiers.iter_mut()) {
            if tier.started {
                tier.completed_pending = true;
                tier.next = now;
            }
        }
    }

    /// `stopped` announces for the tiers that had started (or have a `started` under way),
    /// and a reset so a later resume starts a new tracker session: its `started` waits for
    /// the `stopped` to be answered, carries no `trackerid`, and counts bytes from
    /// `totals`. Pass each job's result to [`Announcer::on_success`] or
    /// [`Announcer::on_failure`].
    pub(crate) fn stop(&mut self, now: Instant, totals: Totals) -> Vec<Job> {
        self.stop_at(now, totals, |_| true)
    }

    /// The same, for the tiers whose current tracker `which` accepts.
    pub(crate) fn stop_at(
        &mut self,
        now: Instant,
        totals: Totals,
        which: impl Fn(&str) -> bool,
    ) -> Vec<Job> {
        let mut jobs = Vec::new();
        for lane in &mut self.lanes {
            let reports = lane.reports;
            let there = |t: &&mut Tier| which(&t.urls[t.current]);
            for tier in lane.tiers.iter_mut().filter(there) {
                if tier.stopping {
                    // Already stopped, and waiting for that answer.
                } else if tier.started || tier.in_flight {
                    tier.awaits = next_id();
                    jobs.push(Job {
                        id: tier.awaits,
                        url: tier.urls[tier.current].clone(),
                        info_hash: lane.info_hash,
                        event: AnnounceEvent::Stopped,
                        tracker_id: tier.tracker_id.clone(),
                        report: lane_report(reports, totals.since(tier.base.unwrap_or(totals))),
                    });
                    tier.stopping = true;
                    tier.next = now + STOP_WAIT;
                } else {
                    tier.next = now;
                }
                tier.started = false;
                tier.completed_pending = false;
                tier.in_flight = false;
                tier.tracker_id = None;
                tier.base = Some(totals);
            }
        }
        jobs
    }

    /// Status of every tracker in the first lane (the others list the same trackers).
    pub(crate) fn status(&self) -> Vec<TrackerStatus> {
        self.lanes
            .first()
            .map(|l| {
                l.tiers
                    .iter()
                    .flat_map(|t| {
                        t.status.iter().map(|s| TrackerStatus {
                            next: (!t.in_flight && s.url == t.urls[t.current]).then_some(t.next),
                            ..s.clone()
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Highest swarm seeder and leecher counts reported by any tracker in the first lane.
    pub(crate) fn swarm_counts(&self) -> (Option<u32>, Option<u32>) {
        let Some(lane) = self.lanes.first() else {
            return (None, None);
        };
        let mut seeds: Option<u32> = None;
        let mut leechers: Option<u32> = None;
        for tier in &lane.tiers {
            for s in &tier.status {
                if let Some(n) = s.seeders {
                    seeds = Some(seeds.map_or(n, |cur| cur.max(n)));
                }
                if let Some(n) = s.leechers {
                    leechers = Some(leechers.map_or(n, |cur| cur.max(n)));
                }
            }
        }
        (seeds, leechers)
    }

    /// Fit the lanes to `hashes` and `private`, for a magnet link's announcer once the
    /// metadata says what the torrent is: a lane whose hash stays keeps its tracker
    /// sessions, a missing one starts fresh, and a lane for any other hash goes, with
    /// `stopped` for its tiers that had started. The first hash's lane reports transfer, as
    /// in [`Announcer::new`]. Then the tiers are retargeted to `trackers`
    /// ([`Announcer::retarget`]), which also drops the trackers a lane no longer announces
    /// to. Nothing waits for the `stopped` answers.
    pub(crate) fn fit_lanes(
        &mut self,
        hashes: &[Sha1Hash],
        trackers: &[Vec<String>],
        private: bool,
        now: Instant,
        totals: Totals,
    ) -> Vec<Job> {
        self.private = private;
        let mut old = std::mem::take(&mut self.lanes);
        for (i, &info_hash) in hashes.iter().enumerate() {
            let reports = i == 0;
            let lane = match old.iter().position(|l| l.info_hash == info_hash) {
                Some(at) => Lane {
                    reports,
                    ..old.remove(at)
                },
                None => Lane {
                    info_hash,
                    reports,
                    tiers: Vec::new(),
                },
            };
            self.lanes.push(lane);
        }
        let mut stops = Vec::new();
        for lane in old {
            for t in lane.tiers {
                if (t.started || t.in_flight) && !t.stopping {
                    stops.push(Job {
                        id: next_id(),
                        url: t.urls[t.current].clone(),
                        info_hash: lane.info_hash,
                        event: AnnounceEvent::Stopped,
                        tracker_id: t.tracker_id,
                        report: lane_report(lane.reports, totals.since(t.base.unwrap_or(totals))),
                    });
                }
            }
        }
        stops.extend(self.retarget(trackers, now, totals));
        stops
    }

    /// Change the tiers. A new tier that lists a tracker of an old one takes over that
    /// tier's state (started, tracker id, schedule, an announce under way, the statuses of
    /// the trackers it keeps). Returns `stopped` announces for the old tiers that had
    /// started and whose trackers are all gone; nothing waits for their results.
    pub(crate) fn retarget(
        &mut self,
        trackers: &[Vec<String>],
        now: Instant,
        totals: Totals,
    ) -> Vec<Job> {
        let mut rng = rand::rng();
        let mut stops = Vec::new();
        for lane in &mut self.lanes {
            let mut old: Vec<Option<Tier>> = std::mem::take(&mut lane.tiers)
                .into_iter()
                .map(Some)
                .collect();
            for (i, urls) in lane_tiers(trackers, lane.reports, self.private) {
                let mut tier = Tier::new(&urls, i, now, &mut rng);
                let prev = old
                    .iter_mut()
                    .find(|t| {
                        t.as_ref()
                            .is_some_and(|t| t.urls.iter().any(|u| urls.contains(u)))
                    })
                    .and_then(Option::take);
                if let Some(prev) = prev {
                    tier.adopt(prev);
                }
                lane.tiers.push(tier);
            }
            for t in old {
                let Some(t) = t.filter(|t| (t.started || t.in_flight) && !t.stopping) else {
                    continue;
                };
                stops.push(Job {
                    id: next_id(),
                    url: t.urls[t.current].clone(),
                    info_hash: lane.info_hash,
                    event: AnnounceEvent::Stopped,
                    tracker_id: t.tracker_id,
                    report: lane_report(lane.reports, totals.since(t.base.unwrap_or(totals))),
                });
            }
        }
        stops
    }

    /// The tier waiting for this job's answer. Tiers move when they are retargeted (and
    /// lanes when they are fitted), and a stop forgets announces under way, so it is found
    /// by what it waits for, not by its place; an answer nothing waits for is ignored.
    fn tier(&mut self, job: &Job) -> Option<&mut Tier> {
        let waits = |t: &&mut Tier| (t.in_flight || t.stopping) && t.awaits == job.id;
        self.lanes.iter_mut().flat_map(|l| &mut l.tiers).find(waits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Totals = Totals {
        uploaded: 0,
        downloaded: 0,
    };

    fn response(interval: u64) -> AnnounceResponse {
        AnnounceResponse {
            interval: Duration::from_secs(interval),
            min_interval: None,
            peers: Vec::new(),
            seeders: Some(1),
            leechers: Some(2),
            tracker_id: None,
            warning: None,
            external_ip: None,
            quirks: Vec::new(),
        }
    }

    #[test]
    fn lifecycle_events() {
        let t0 = Instant::now();
        let mut a = Announcer::new(
            &[vec!["http://a/announce".into()]],
            &[Sha1Hash([1; 20])],
            false,
            t0,
        );
        let jobs = a.due(t0, NONE);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].event, AnnounceEvent::Started);
        assert!(a.due(t0, NONE).is_empty(), "in flight");
        a.on_success(&jobs[0], &response(1800), 0, t0);
        assert!(a.due(t0 + Duration::from_secs(1799), NONE).is_empty());
        let jobs = a.due(t0 + Duration::from_mins(30), NONE);
        assert_eq!(jobs[0].event, AnnounceEvent::None);
        a.on_success(&jobs[0], &response(1800), 0, t0);

        a.completed(t0);
        let jobs = a.due(t0, NONE);
        assert_eq!(jobs[0].event, AnnounceEvent::Completed);
        a.on_success(&jobs[0], &response(1800), 0, t0);

        let stops = a.stop(t0, NONE);
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].event, AnnounceEvent::Stopped);
        // After a stop, the next announce starts again, once the stop is answered.
        assert!(a.due(t0, NONE).is_empty(), "waits for the stop's answer");
        a.on_success(&stops[0], &response(1800), 0, t0);
        assert_eq!(a.due(t0, NONE)[0].event, AnnounceEvent::Started);
    }

    fn totals(uploaded: u64, downloaded: u64) -> Totals {
        Totals {
            uploaded,
            downloaded,
        }
    }

    #[test]
    fn a_started_waits_for_the_stopped_before_it() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = a.due(t0, NONE).remove(0);
        a.on_success(&start, &response(1800), 0, t0);
        let stop = a.stop(t0, NONE).remove(0);
        assert!(a.stop(t0, NONE).is_empty(), "one stop is enough");
        // A failed stop releases the tier too.
        a.on_failure(&stop, &Text::raw("refused"), t0);
        assert_eq!(a.due(t0, NONE)[0].event, AnnounceEvent::Started);

        // An unanswered stop holds the tier for STOP_WAIT, then gives up.
        let mut b = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = b.due(t0, NONE).remove(0);
        b.on_success(&start, &response(1800), 0, t0);
        let stop = b.stop(t0, NONE).remove(0);
        assert!(
            b.due(t0 + STOP_WAIT.saturating_sub(Duration::from_secs(1)), NONE)
                .is_empty()
        );
        let late = b.due(t0 + STOP_WAIT, NONE).remove(0);
        assert_eq!(late.event, AnnounceEvent::Started);
        // The stop's late answer then changes nothing.
        b.on_success(&stop, &response(1800), 0, t0 + STOP_WAIT);
        assert!(
            b.due(t0 + STOP_WAIT, NONE).is_empty(),
            "the start is in flight"
        );

        // A `started` still under way when stopping gets a `stopped` too, and its own
        // late answer is ignored.
        let mut c = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = c.due(t0, NONE).remove(0);
        let stop = c.stop(t0, NONE).remove(0);
        c.on_success(&start, &response(1800), 0, t0);
        assert!(c.due(t0, NONE).is_empty());
        c.on_success(&stop, &response(1800), 0, t0);
        assert_eq!(c.due(t0, NONE)[0].event, AnnounceEvent::Started);
    }

    #[test]
    fn stats_are_per_tracker_session() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        // Bytes before the first `started` aren't this session's.
        let start = a.due(t0, totals(100, 50)).remove(0);
        assert_eq!(start.report, NONE);
        a.on_success(&start, &response(60), 0, t0);
        let regular = a.due(t0 + MIN_INTERVAL, totals(400, 80)).remove(0);
        assert_eq!(regular.report, totals(300, 30));
        a.on_success(&regular, &response(60), 0, t0);
        let stop = a.stop(t0, totals(1000, 90)).remove(0);
        assert_eq!(stop.report, totals(900, 40));
        a.on_success(&stop, &response(60), 0, t0);
        // The next session counts from the stop: nothing is reported twice, and bytes
        // between the stop and the next `started` are the new session's.
        let restart = a.due(t0, totals(1010, 90)).remove(0);
        assert_eq!(restart.event, AnnounceEvent::Started);
        assert_eq!(restart.report, totals(10, 0));
    }

    #[test]
    fn a_stop_forgets_the_tracker_id() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = a.due(t0, NONE).remove(0);
        let resp = AnnounceResponse {
            tracker_id: Some("abc".into()),
            ..response(60)
        };
        a.on_success(&start, &resp, 0, t0);
        let stop = a.stop(t0, NONE).remove(0);
        assert_eq!(stop.tracker_id.as_deref(), Some("abc"), "the old session's");
        a.on_success(&stop, &response(60), 0, t0);
        assert_eq!(a.due(t0, NONE)[0].tracker_id, None);
    }

    #[test]
    fn tiny_intervals_are_clamped() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[vec!["http://a".into()]], &[Sha1Hash([1; 20])], false, t0);
        let jobs = a.due(t0, NONE);
        a.on_success(&jobs[0], &response(1), 0, t0);
        assert!(a.due(t0 + Duration::from_secs(59), NONE).is_empty());
        assert_eq!(a.due(t0 + MIN_INTERVAL, NONE).len(), 1);
    }

    fn now_on(a: &mut Announcer, at: Instant) -> AnnounceNow {
        let mut out = AnnounceNow::default();
        a.announce_now(at, |_| true, &mut out);
        out
    }

    #[test]
    fn announcing_by_hand_keeps_to_the_minimum_interval() {
        let secs = Duration::from_secs;
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = a.due(t0, NONE).remove(0);
        // Under way already.
        assert_eq!(now_on(&mut a, t0).announcing, ["http://a"]);
        let resp = AnnounceResponse {
            min_interval: Some(secs(900)),
            ..response(1800)
        };
        a.on_success(&start, &resp, 0, t0);

        // Too soon: the next announce moves up from 30 to 15 minutes.
        let asked = now_on(&mut a, t0 + secs(10));
        assert!(asked.announcing.is_empty());
        assert_eq!(asked.waiting, [("http://a".to_owned(), t0 + secs(900))]);
        assert_eq!(a.status()[0].next, Some(t0 + secs(900)));
        assert!(a.due(t0 + secs(899), NONE).is_empty());
        let job = a.due(t0 + secs(900), NONE).remove(0);
        assert_eq!(a.status()[0].next, None, "under way");
        a.on_success(&job, &resp, 0, t0 + secs(900));

        // Past the minimum, though the regular interval isn't over.
        let later = t0 + secs(1900);
        assert!(a.due(later, NONE).is_empty());
        assert_eq!(now_on(&mut a, later).announcing, ["http://a"]);
        let job = a.due(later, NONE).remove(0);
        assert_eq!(job.event, AnnounceEvent::None);

        // A failure doesn't shorten what the tracker asked for, and repeats wait a little.
        a.on_success(&job, &resp, 0, later);
        a.completed(later);
        let job = a.due(later, NONE).remove(0);
        a.on_failure(&job, &Text::raw("refused"), later);
        assert_eq!(now_on(&mut a, later).waiting[0].1, later + secs(900));
    }

    #[test]
    fn a_tracker_without_a_minimum_interval_gets_the_default() {
        let secs = Duration::from_secs;
        let t0 = Instant::now();
        for (interval, quiet) in [(1800, 300), (120, 120), (1, 60)] {
            let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
            let start = a.due(t0, NONE).remove(0);
            a.on_success(&start, &response(interval), 0, t0);
            assert_eq!(now_on(&mut a, t0).waiting[0].1, t0 + secs(quiet));
        }
    }

    #[test]
    fn announcing_by_hand_ends_a_backoff() {
        let secs = Duration::from_secs;
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let start = a.due(t0, NONE).remove(0);
        a.on_failure(&start, &Text::raw("refused"), t0);
        assert_eq!(now_on(&mut a, t0 + secs(1)).waiting[0].1, t0 + secs(10));
        assert_eq!(now_on(&mut a, t0 + secs(10)).announcing, ["http://a"]);
        assert_eq!(a.due(t0 + secs(10), NONE).len(), 1);
    }

    #[test]
    fn announcing_by_hand_skips_other_entries_trackers() {
        let t0 = Instant::now();
        let mut a = Announcer::new(
            &[urls(&["http://a"]), urls(&["http://b"])],
            // A hybrid: both lanes announce to both trackers.
            &[Sha1Hash([1; 20]), Sha1Hash([2; 20])],
            false,
            t0,
        );
        let mut out = AnnounceNow::default();
        a.announce_now(t0, |u| u != "http://b", &mut out);
        assert_eq!(out.announcing, ["http://a"], "once for both lanes");
        assert!(out.waiting.is_empty());
    }

    #[test]
    fn failover_within_a_tier_then_backoff() {
        let t0 = Instant::now();
        let urls = vec!["http://a".to_owned(), "http://b".to_owned()];
        let mut a = Announcer::new(&[urls], &[Sha1Hash([1; 20])], false, t0);
        let first = a.due(t0, NONE).remove(0);
        assert!(a.is_at(&first.url, first.info_hash));
        assert!(!a.is_at(&first.url, Sha1Hash([2; 20])));
        a.on_failure(&first, &Text::raw("refused"), t0);
        assert!(
            !a.is_at(&first.url, first.info_hash),
            "the other one's turn"
        );
        // The other tracker is tried immediately.
        let second = a.due(t0, NONE).remove(0);
        assert_ne!(second.url, first.url);
        a.on_failure(&second, &Text::raw("refused"), t0);
        // Both failed: wait.
        assert!(a.due(t0, NONE).is_empty());
        assert_eq!(a.due(t0 + FIRST_BACKOFF, NONE).len(), 1);
        let status = a.status();
        assert!(status.iter().all(|s| s.error.is_some()));
    }

    #[test]
    fn working_tracker_moves_to_front() {
        let t0 = Instant::now();
        let urls = vec!["http://a".to_owned(), "http://b".to_owned()];
        let mut a = Announcer::new(&[urls], &[Sha1Hash([1; 20])], false, t0);
        let first = a.due(t0, NONE).remove(0);
        a.on_failure(&first, &Text::raw("down"), t0);
        let second = a.due(t0, NONE).remove(0);
        a.on_success(&second, &response(60), 0, t0);
        let next = a.due(t0 + MIN_INTERVAL, NONE).remove(0);
        assert_eq!(next.url, second.url);
    }

    fn urls(v: &[&str]) -> Vec<String> {
        v.iter().map(|&u| u.to_owned()).collect()
    }

    #[test]
    fn retargeting_keeps_trackers_that_stay() {
        let t0 = Instant::now();
        let mut a = Announcer::new(
            &[urls(&["http://a"]), urls(&["http://b"])],
            &[Sha1Hash([1; 20])],
            false,
            t0,
        );
        let jobs = a.due(t0, NONE);
        for j in &jobs {
            a.on_success(j, &response(1800), 0, t0);
        }
        // Drop b, keep a (now the second tier), add c in front.
        let stops = a.retarget(&[urls(&["udp://c"]), urls(&["http://a"])], t0, NONE);
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].url, "http://b");
        assert_eq!(stops[0].event, AnnounceEvent::Stopped);
        // c starts now; a waits for its interval, and isn't `started` again.
        let due = a.due(t0, NONE);
        assert_eq!(due.len(), 1);
        assert_eq!(
            (due[0].url.as_str(), due[0].event),
            ("udp://c", AnnounceEvent::Started)
        );
        let later = a.due(t0 + Duration::from_mins(30), NONE);
        assert_eq!(later.len(), 1);
        assert_eq!(
            (later[0].url.as_str(), later[0].event),
            ("http://a", AnnounceEvent::None)
        );
        let status = a.status();
        assert_eq!(status.len(), 2);
        let kept = status.iter().find(|s| s.url == "http://a").unwrap();
        assert_eq!((kept.tier, kept.seeders), (1, Some(1)), "its status stays");
    }

    #[test]
    fn an_answer_under_way_survives_retargeting() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let job = a.due(t0, NONE).remove(0);
        // a moves to the second tier while its announce is under way.
        assert!(
            a.retarget(&[urls(&["http://z"]), urls(&["http://a"])], t0, NONE)
                .is_empty()
        );
        let due = a.due(t0, NONE);
        assert_eq!(due.len(), 1, "only z: a is still in flight");
        a.on_success(&job, &response(1800), 0, t0);
        assert_eq!(
            a.status()
                .iter()
                .find(|s| s.url == "http://a")
                .unwrap()
                .peers,
            Some(0)
        );
        // An answer from a tracker that is gone is ignored.
        let gone = Job {
            url: "http://gone".into(),
            ..job
        };
        a.on_failure(&gone, &Text::raw("late"), t0);
        assert!(a.status().iter().all(|s| s.error.is_none()));
    }

    #[test]
    fn a_late_answer_isnt_taken_for_a_later_announces() {
        let t0 = Instant::now();
        let mut a = Announcer::new(&[urls(&["http://a"])], &[Sha1Hash([1; 20])], false, t0);
        let first = a.due(t0, NONE).remove(0);
        let stop = a.stop(t0, NONE).remove(0);
        a.on_success(&stop, &response(1800), 0, t0);
        let second = a.due(t0, NONE).remove(0);
        assert_eq!(second.event, AnnounceEvent::Started);
        // The one that was stopped says so only now.
        a.on_cut_off(&first, t0);
        a.on_failure(&first, &Text::raw("stopped"), t0);
        assert!(a.due(t0, NONE).is_empty(), "the second is under way");
        assert_eq!(a.status()[0].error, None);
        a.on_success(&second, &response(1800), 3, t0);
        assert_eq!(a.status()[0].peers, Some(3));
    }

    #[test]
    fn fitting_lanes_keeps_the_sessions_of_hashes_that_stay() {
        let t0 = Instant::now();
        let (v1, bogus, v2) = (Sha1Hash([1; 20]), Sha1Hash([9; 20]), Sha1Hash([2; 20]));
        let tiers = [urls(&["http://a"])];
        // A magnet link's announcer: its first hash turns out not to be the torrent's.
        let mut a = Announcer::new(&tiers, &[bogus, v1], false, t0);
        let resp = AnnounceResponse {
            tracker_id: Some("abc".into()),
            ..response(1800)
        };
        for j in a.due(t0, NONE) {
            a.on_success(&j, &resp, 0, t0);
        }
        // The metadata says v1 and v2: the bogus lane stops, v2 starts, v1 carries on and
        // is now the lane that reports.
        let stops = a.fit_lanes(&[v1, v2], &tiers, false, t0, NONE);
        assert_eq!(stops.len(), 1);
        assert_eq!(
            (stops[0].info_hash, stops[0].event),
            (bogus, AnnounceEvent::Stopped)
        );
        let due = a.due(t0, NONE);
        assert_eq!(due.len(), 1);
        assert_eq!(
            (due[0].info_hash, due[0].event),
            (v2, AnnounceEvent::Started)
        );
        let t1 = t0 + Duration::from_mins(30);
        let later = a.due(t1, totals(10, 20));
        let kept = later.iter().find(|j| j.info_hash == v1).unwrap();
        assert_eq!(kept.event, AnnounceEvent::None);
        assert_eq!(kept.tracker_id.as_deref(), Some("abc"));
        assert_eq!(kept.report, totals(10, 20), "v1 reports now");
        // Answers still find their lane after the lanes moved.
        a.on_success(kept, &response(1800), 0, t1);
        assert!(
            a.due(t1 + Duration::from_mins(30), NONE)
                .iter()
                .any(|j| j.info_hash == v1),
            "the answer reached v1's lane, which is due again"
        );
    }

    #[test]
    fn fitting_lanes_to_a_private_torrent_keeps_v2_off_its_trackers() {
        let t0 = Instant::now();
        let (v1, v2) = (Sha1Hash([1; 20]), Sha1Hash([2; 20]));
        let tiers = [urls(&["http://a"])];
        // Unknown until the metadata arrives: the fetch announces both hashes.
        let mut a = Announcer::new(&tiers, &[v1, v2], false, t0);
        for j in a.due(t0, NONE) {
            a.on_success(&j, &response(1800), 0, t0);
        }
        let stops = a.fit_lanes(&[v1, v2], &tiers, true, t0, NONE);
        assert_eq!(stops.len(), 1);
        assert_eq!(
            (stops[0].info_hash, stops[0].event),
            (v2, AnnounceEvent::Stopped)
        );
        let later = a.due(t0 + Duration::from_mins(30), NONE);
        assert_eq!(later.len(), 1);
        assert_eq!(
            (later[0].info_hash, later[0].event),
            (v1, AnnounceEvent::None)
        );
    }

    #[test]
    fn hybrid_announces_both_hashes() {
        let t0 = Instant::now();
        let mut a = Announcer::new(
            &[vec!["udp://a".into()], vec!["udp://b".into()]],
            &[Sha1Hash([1; 20]), Sha1Hash([2; 20])],
            false,
            t0,
        );
        let jobs = a.due(t0, NONE);
        assert_eq!(jobs.len(), 4);
        assert_eq!(
            jobs.iter()
                .filter(|j| j.info_hash == Sha1Hash([2; 20]))
                .count(),
            2
        );
    }

    const V1: Sha1Hash = Sha1Hash([1; 20]);
    const V2: Sha1Hash = Sha1Hash([2; 20]);

    /// A tracker that credits one account for everything it hears, the way ratio trackers
    /// do (UNIT3D's `ProcessAnnounce`): per torrent and peer, what the client reports minus
    /// what it reported last, never negative. `alias` maps both hashes of a hybrid to one
    /// torrent; otherwise each registered hash is a torrent of its own.
    #[derive(Default)]
    struct RatioTracker {
        alias: bool,
        /// The last report of each peer session, by (tracker, torrent).
        sessions: std::collections::HashMap<(String, Sha1Hash), Totals>,
        /// Credited to the account, by tracker.
        credited: std::collections::HashMap<String, Totals>,
        /// Every hash announced, by tracker.
        hashes: std::collections::HashMap<String, Vec<Sha1Hash>>,
    }

    impl RatioTracker {
        fn announce(&mut self, job: &Job) {
            let torrent = if self.alias { V1 } else { job.info_hash };
            let key = (job.url.clone(), torrent);
            if job.event == AnnounceEvent::Started {
                self.sessions.remove(&key);
            }
            let last = self.sessions.get(&key).copied().unwrap_or_default();
            let delta = job.report.since(last);
            let c = self.credited.entry(job.url.clone()).or_default();
            c.uploaded += delta.uploaded;
            c.downloaded += delta.downloaded;
            if job.event == AnnounceEvent::Stopped {
                self.sessions.remove(&key);
            } else {
                self.sessions.insert(key, job.report);
            }
            let seen = self.hashes.entry(job.url.clone()).or_default();
            if !seen.contains(&job.info_hash) {
                seen.push(job.info_hash);
            }
        }

        /// Runs and answers the announces due now.
        fn step(&mut self, a: &mut Announcer, now: Instant, moved: Totals) {
            let jobs = a.due(now, moved);
            self.run(a, &jobs, now);
        }

        /// Answers every job, in order.
        fn run(&mut self, a: &mut Announcer, jobs: &[Job], now: Instant) {
            for job in jobs {
                self.announce(job);
                a.on_success(job, &response(60), 0, now);
            }
        }

        fn credited(&self, url: &str) -> Totals {
            self.credited.get(url).copied().unwrap_or_default()
        }
    }

    /// A hybrid's whole life against `tracker`: regular announces while transferring,
    /// `completed`, a stop and resume, and a tracker added on the way. Returns the entry's
    /// final totals, and its totals when `http://late` was added.
    fn hybrid_life(
        tracker: &mut RatioTracker,
        trackers: &[&str],
        private: bool,
    ) -> (Totals, Totals) {
        let t0 = Instant::now();
        let mut tiers: Vec<Vec<String>> = trackers.iter().map(|&u| urls(&[u])).collect();
        let mut a = Announcer::new(&tiers, &[V1, V2], private, t0);
        let mut now = t0;
        let mut moved = NONE;
        tracker.step(&mut a, now, moved);
        for i in 1..=5u64 {
            now += MIN_INTERVAL;
            moved = totals(moved.uploaded + 1000 * i, moved.downloaded + 700);
            tracker.step(&mut a, now, moved);
        }
        a.completed(now);
        moved = totals(moved.uploaded + 5, moved.downloaded + 3);
        tracker.step(&mut a, now, moved);
        // Paused and resumed, with bytes moving in between.
        moved = totals(moved.uploaded + 40, moved.downloaded + 20);
        let stops = a.stop(now, moved);
        tracker.run(&mut a, &stops, now);
        moved = totals(moved.uploaded + 11, moved.downloaded);
        tracker.step(&mut a, now, moved);
        // A tracker is added.
        tiers.push(urls(&["http://late/announce"]));
        let added_at = moved;
        let gone = a.retarget(&tiers, now, moved);
        assert!(gone.is_empty());
        tracker.step(&mut a, now, moved);
        for _ in 0..3 {
            now += MIN_INTERVAL;
            moved = totals(moved.uploaded + 333, moved.downloaded + 1);
            tracker.step(&mut a, now, moved);
        }
        moved = totals(moved.uploaded + 9, moved.downloaded + 9);
        let stops = a.stop(now, moved);
        tracker.run(&mut a, &stops, now);
        (moved, added_at)
    }

    /// A public hybrid on trackers that register both hashes: each byte is credited once,
    /// whether the tracker keeps the hashes as two torrents or as one.
    #[test]
    fn a_hybrid_reports_each_byte_once() {
        let mut separate = RatioTracker::default();
        let (end, added_at) =
            hybrid_life(&mut separate, &["http://a/announce", "udp://b:1"], false);
        for url in ["http://a/announce", "udp://b:1"] {
            assert_eq!(separate.hashes[url], vec![V1, V2], "both swarms joined");
            assert_eq!(separate.credited(url), end, "{url}");
        }
        assert_eq!(
            separate.credited("http://late/announce"),
            end.since(added_at)
        );

        // A ratio tracker that aliases the two hashes is reached through a passkey; it gets
        // one session, so nothing resets its counter.
        let mut alias = RatioTracker {
            alias: true,
            ..RatioTracker::default()
        };
        let keyed = "https://t.example/a1b2c3d4e5f6a7b8c9d0/announce";
        let (end, _) = hybrid_life(&mut alias, &[keyed], false);
        assert_eq!(alias.hashes[keyed], vec![V1]);
        assert_eq!(alias.credited(keyed), end);
    }

    /// A private hybrid announces only its v1 hash, with the transfer, to every tracker:
    /// the sum is right whether the tracker registers one hash, both, or aliases them.
    #[test]
    fn a_private_hybrid_announces_its_v1_hash_only() {
        for alias in [false, true] {
            let mut t = RatioTracker {
                alias,
                ..RatioTracker::default()
            };
            let (end, added_at) = hybrid_life(&mut t, &["http://a/announce", "udp://b:1"], true);
            for url in ["http://a/announce", "udp://b:1"] {
                assert_eq!(t.hashes[url], vec![V1], "{url}");
                assert_eq!(t.credited(url), end, "{url}");
            }
            assert_eq!(t.hashes["http://late/announce"], vec![V1]);
            assert_eq!(t.credited("http://late/announce"), end.since(added_at));
        }
    }

    /// The v2 lane of a public hybrid reports nothing, and leaves out a tracker with a
    /// passkey, also when trackers change.
    #[test]
    fn the_second_lane_reports_nothing_and_skips_ratio_trackers() {
        let t0 = Instant::now();
        let keyed = "http://t.example/announce?passkey=0123456789abcdef0123";
        let mut a = Announcer::new(
            &[urls(&[keyed, "http://open/announce"])],
            &[V1, V2],
            false,
            t0,
        );
        let jobs = a.due(t0, NONE);
        let lanes: Vec<(&str, Sha1Hash)> =
            jobs.iter().map(|j| (j.url.as_str(), j.info_hash)).collect();
        assert!(lanes.contains(&("http://open/announce", V2)), "{lanes:?}");
        assert!(!lanes.contains(&(keyed, V2)), "{lanes:?}");
        for j in &jobs {
            a.on_success(j, &response(60), 0, t0);
        }
        let later = a.due(t0 + MIN_INTERVAL, totals(500, 200));
        for j in &later {
            let expected = if j.info_hash == V1 {
                totals(500, 200)
            } else {
                NONE
            };
            assert_eq!(j.report, expected, "{j:?}");
        }
        // A passkey tracker added later doesn't join the v2 lane either.
        let other = "udp://x.example:80/c0ffee0123456789abcd/announce";
        a.retarget(&[urls(&["http://open/announce"]), urls(&[other])], t0, NONE);
        let due = a.due(t0 + MIN_INTERVAL, NONE);
        assert!(
            due.iter().any(|j| j.url == other && j.info_hash == V1),
            "{due:?}"
        );
        assert!(
            !due.iter().any(|j| j.url == other && j.info_hash == V2),
            "{due:?}"
        );
    }
}
