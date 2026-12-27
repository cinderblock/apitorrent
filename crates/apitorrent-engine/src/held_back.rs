//! Whether a window holds back a download over uTP, so that TCP may be faster.
//!
//! A sender's window can't be seen from here, only its effects: data keeps arriving at a steady
//! rate, the amount per round trip doesn't grow, and packets don't queue on the way. A sender
//! with a limit on its uploads looks the same, so this is a guess, to be checked by trying.
//!
//! Nothing here touches a socket or a clock: each second's figures and the time are passed in.

use std::time::{Duration, Instant};

/// Slower downloads aren't worth the trouble, in bytes a second.
const MIN_RATE: u64 = 2_000_000;

/// Packets that queue for this long mean that the link is filling up. LEDBAT, uTP's congestion
/// control, aims for 100 ms, and clocks that drift apart can look like 12 ms on an empty link.
const MAX_QUEUING: Duration = Duration::from_millis(40);

/// The signs must hold for two of these in a row, which are compared to see growth.
const HALF: Duration = Duration::from_secs(5);

/// The most that the data per round trip may change from one half to the next, in percent.
const MAX_CHANGE: u64 = 5;

/// Two looks further apart than this say nothing about the time between them: the machine slept,
/// or was too busy to look.
const MAX_GAP: Duration = Duration::from_secs(3);

/// Looks closer together than this are too short to measure a rate over.
const MIN_GAP: Duration = Duration::from_millis(500);

/// With less time than this left to download, moving a peer costs more than it can gain.
const MIN_TIME_LEFT: u64 = 60;

/// One look at a peer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    /// Bytes of pieces the peer has sent since it connected.
    pub(crate) downloaded: u64,
    /// Bytes we asked the peer for that haven't arrived.
    pub(crate) requested: u64,
    /// The peer lets us download.
    pub(crate) unchoked: bool,
    /// We may be the slow end: a rate limit applies, or the disk is behind.
    pub(crate) limited_here: bool,
    /// The smoothed round-trip time.
    pub(crate) srtt: Option<Duration>,
    /// How long the peer's packets queue on their way to us.
    pub(crate) queuing: Option<Duration>,
}

/// What the signs add up to, for a download that a window seems to hold back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeldBack {
    /// Bytes a second, over the last [`HALF`].
    pub(crate) rate: u64,
    /// Bytes per round trip, over the last [`HALF`]: about the size of the window.
    pub(crate) per_round_trip: u64,
}

/// Looks taken in a row that all showed the signs.
#[derive(Debug, Clone, Copy)]
struct Half {
    since: Instant,
    /// The sum over the looks of the bytes per round trip, and how many looks.
    sum: u64,
    looks: u64,
    /// The sum of the rates.
    rates: u64,
    slowest: u64,
    fastest: u64,
}

impl Half {
    fn new(since: Instant) -> Self {
        Self {
            since,
            sum: 0,
            looks: 0,
            rates: 0,
            slowest: u64::MAX,
            fastest: 0,
        }
    }
}

/// Watches one peer, a [`Sample`] about every second.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// When we last looked, and the bytes downloaded by then.
    last: Option<(Instant, u64)>,
    half: Option<Half>,
    /// The mean bytes per round trip of the half before.
    before: Option<u64>,
}

impl Watch {
    /// Take in a look at the peer. An answer comes at the end of a [`HALF`], if the signs held
    /// through it and the one before.
    pub(crate) fn look(&mut self, now: Instant, s: &Sample) -> Option<HeldBack> {
        let Some((then, had)) = self.last else {
            self.last = Some((now, s.downloaded));
            return None;
        };
        let gap = now.saturating_duration_since(then);
        if now >= then && gap < MIN_GAP {
            return None;
        }
        self.last = Some((now, s.downloaded));
        let signs = if now < then || gap > MAX_GAP {
            None
        } else {
            signs(s, s.downloaded.saturating_sub(had), gap)
        };
        let Some((rate, per_round_trip)) = signs else {
            self.start_over();
            return None;
        };

        let half = self.half.get_or_insert_with(|| Half::new(then));
        half.sum = half.sum.saturating_add(per_round_trip);
        half.looks += 1;
        half.rates = half.rates.saturating_add(rate);
        half.slowest = half.slowest.min(rate);
        half.fastest = half.fastest.max(rate);
        // Steady: the fastest second is at most a third faster than the slowest.
        if half.fastest.saturating_mul(3) > half.slowest.saturating_mul(4) {
            self.start_over();
            return None;
        }
        if now.saturating_duration_since(half.since) < HALF {
            return None;
        }
        let (mean, rate) = (half.sum / half.looks, half.rates / half.looks);
        self.half = None;
        let before = self.before.replace(mean)?;
        let flat = mean.abs_diff(before).saturating_mul(100) <= before.saturating_mul(MAX_CHANGE);
        flat.then_some(HeldBack {
            rate,
            per_round_trip: mean,
        })
    }

    fn start_over(&mut self) {
        self.half = None;
        self.before = None;
    }
}

/// The rate and the bytes per round trip, when `bytes` arriving over `gap` show the signs.
fn signs(s: &Sample, bytes: u64, gap: Duration) -> Option<(u64, u64)> {
    if !s.unchoked || s.limited_here || s.queuing? > MAX_QUEUING {
        return None;
    }
    let over = |time: Duration| {
        let scaled = u128::from(bytes) * time.as_micros() / gap.as_micros().max(1);
        u64::try_from(scaled).unwrap_or(u64::MAX)
    };
    let rate = over(Duration::from_secs(1));
    let per_round_trip = over(s.srtt?);
    // A round trip's worth of requests is always on its way. With less than another waiting at
    // the peer, our requests may be what it waits for.
    let enough_asked = s.requested > 0 && s.requested >= per_round_trip.saturating_mul(2);
    (rate >= MIN_RATE && enough_asked).then_some((rate, per_round_trip))
}

/// Whether enough is `left` of a torrent that downloads at `rate` for a move to pay off.
pub(crate) fn worth_moving(left: u64, rate: u64) -> bool {
    left >= rate.saturating_mul(MIN_TIME_LEFT)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    /// A peer behind a 256 KiB window with a 20 ms round trip: about 13 MB/s.
    const WINDOWED: Sample = Sample {
        downloaded: 0,
        requested: 4 * MB,
        unchoked: true,
        limited_here: false,
        srtt: Some(Duration::from_millis(20)),
        queuing: Some(Duration::from_millis(5)),
    };

    /// Plays seconds to a watch.
    struct Player {
        watch: Watch,
        now: Instant,
        downloaded: u64,
    }

    impl Player {
        fn new() -> Self {
            let mut p = Self {
                watch: Watch::default(),
                now: Instant::now() + Duration::from_secs(1000),
                downloaded: 0,
            };
            assert_eq!(p.watch.look(p.now, &WINDOWED), None);
            p
        }

        fn after(&mut self, gap: Duration, bytes: u64, s: Sample) -> Option<HeldBack> {
            self.now += gap;
            self.downloaded += bytes;
            let downloaded = self.downloaded;
            self.watch.look(self.now, &Sample { downloaded, ..s })
        }

        fn second(&mut self, bytes: u64, s: Sample) -> Option<HeldBack> {
            self.after(Duration::from_secs(1), bytes, s)
        }

        /// The second in which the answer came, of `secs` seconds that are all the same.
        fn steady(&mut self, secs: u32, rate: u64, s: Sample) -> Option<u32> {
            (1..=secs).find(|_| self.second(rate, s).is_some())
        }
    }

    #[test]
    fn a_window_shows_after_ten_seconds() {
        let mut p = Player::new();
        for _ in 0..9 {
            assert_eq!(p.second(13 * MB, WINDOWED), None);
        }
        let held = p.second(13 * MB, WINDOWED).unwrap();
        assert_eq!(held.rate, 13 * MB);
        assert_eq!(held.per_round_trip, 260_000);
        // It goes on, so the answer comes again every half.
        assert_eq!(p.steady(20, 13 * MB, WINDOWED), Some(5));
    }

    #[test]
    fn a_window_shows_through_ordinary_noise() {
        let mut p = Player::new();
        let noise = [130, 121, 138, 127, 133, 129, 124, 137, 131, 128];
        let answers = noise.map(|r| p.second(r * MB / 10, WINDOWED));
        assert!(answers[9].is_some(), "{answers:?}");
    }

    /// It can't be told from a window: trying TCP is what tells.
    #[test]
    fn a_sender_with_an_upload_limit_looks_the_same() {
        let far = Sample {
            srtt: Some(Duration::from_millis(80)),
            ..WINDOWED
        };
        assert_eq!(Player::new().steady(30, 5 * MB, far), Some(10));
    }

    #[test]
    fn a_full_link_is_left_alone() {
        let full = |ms| Sample {
            queuing: Some(Duration::from_millis(ms)),
            ..WINDOWED
        };
        assert_eq!(Player::new().steady(60, 13 * MB, full(95)), None);
        assert_eq!(Player::new().steady(60, 13 * MB, full(41)), None);
        // What clock drift can look like isn't a queue.
        assert_eq!(Player::new().steady(60, 13 * MB, full(12)), Some(10));
    }

    #[test]
    fn a_growing_sender_is_left_alone() {
        let mut p = Player::new();
        // 2% more each second, from 5 MB/s: slow, but it adds up.
        let mut rate = 5 * MB;
        for _ in 0..60 {
            assert_eq!(p.second(rate, WINDOWED), None);
            rate += rate / 50;
        }
        // Once it stops, the last half that still grew has to pass first.
        let at = p.steady(30, rate, WINDOWED).unwrap();
        assert!((5..=10).contains(&at), "{at}");
    }

    #[test]
    fn an_unsteady_rate_is_left_alone() {
        let mut p = Player::new();
        for i in 0..60 {
            let rate = if i % 3 == 0 { 6 * MB } else { 13 * MB };
            assert_eq!(p.second(rate, WINDOWED), None);
        }
    }

    #[test]
    fn other_reasons_to_be_slow() {
        let choked = Sample {
            unchoked: false,
            ..WINDOWED
        };
        let limited_here = Sample {
            limited_here: true,
            ..WINDOWED
        };
        // 260 kB arrive per round trip, and no more than that is asked for.
        let few_requests = Sample {
            requested: 300_000,
            ..WINDOWED
        };
        let none_asked = Sample {
            requested: 0,
            srtt: Some(Duration::ZERO),
            ..WINDOWED
        };
        let unmeasured = Sample {
            queuing: None,
            ..WINDOWED
        };
        let no_round_trip = Sample {
            srtt: None,
            ..WINDOWED
        };
        for s in [
            choked,
            limited_here,
            few_requests,
            none_asked,
            unmeasured,
            no_round_trip,
        ] {
            assert_eq!(Player::new().steady(60, 13 * MB, s), None, "{s:?}");
        }
    }

    #[test]
    fn a_slow_download_is_left_alone() {
        assert_eq!(Player::new().steady(60, MB, WINDOWED), None);
        assert_eq!(Player::new().steady(60, 0, WINDOWED), None);
    }

    #[test]
    fn one_bad_second_starts_the_wait_again() {
        let mut p = Player::new();
        assert_eq!(p.steady(9, 13 * MB, WINDOWED), None);
        let choked = Sample {
            unchoked: false,
            ..WINDOWED
        };
        assert_eq!(p.second(13 * MB, choked), None);
        assert_eq!(p.steady(30, 13 * MB, WINDOWED), Some(10));
    }

    #[test]
    fn clock_jumps_start_the_wait_again() {
        let mut p = Player::new();
        assert_eq!(p.steady(9, 13 * MB, WINDOWED), None);
        // The machine slept for an hour, and the bytes of the whole hour arrive at once.
        let hour = Duration::from_secs(3600);
        assert_eq!(p.after(hour, 3600 * 13 * MB, WINDOWED), None);
        assert_eq!(p.steady(30, 13 * MB, WINDOWED), Some(10));

        // The time goes back.
        let mut p = Player::new();
        assert_eq!(p.steady(9, 13 * MB, WINDOWED), None);
        p.now -= Duration::from_secs(30);
        assert_eq!(p.second(13 * MB, WINDOWED), None);
        assert_eq!(p.steady(30, 13 * MB, WINDOWED), Some(10));
    }

    /// A late tick is followed by an early one. Together they cover their time.
    #[test]
    fn uneven_ticks_measure_the_same_rate() {
        let mut p = Player::new();
        let mut found = None;
        for _ in 0..8 {
            let late = p.after(Duration::from_millis(1700), 13 * MB * 17 / 10, WINDOWED);
            let early = p.after(Duration::from_millis(300), 13 * MB * 3 / 10, WINDOWED);
            assert_eq!(early, None);
            found = found.or(late);
        }
        assert_eq!(found.map(|h| h.rate), Some(13 * MB));
    }

    #[test]
    fn a_nearly_finished_torrent_is_left_alone() {
        assert!(worth_moving(13 * MB * 60, 13 * MB));
        assert!(!worth_moving(13 * MB * 59, 13 * MB));
        assert!(!worth_moving(u64::MAX - 1, u64::MAX));
    }
}
