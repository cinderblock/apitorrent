//! Who fetches which part.
//!
//! Each connection has a claim on one part. Parts are given out from the front, so that the file
//! grows from where it is needed. A claim can be cut short: for a player that needs something
//! else first, or to leave the rest of it to a faster connection.

use std::ops::Range;
use std::time::Duration;

use tokio::time::Instant;

use crate::Reader;
use crate::ranges::Ranges;

const MIB: u64 = 1 << 20;
/// A part should take about this long to fetch, at the speed there is.
const EACH: f64 = 4.0;
/// But a part is no smaller than this, and no larger than that. The first ones have the first
/// size: nothing is known about the speed then.
const FIRST: u64 = 4 * MIB;
const SMALLEST: u64 = MIB;
const LARGEST: u64 = 64 * MIB;
/// A player this close behind what is being fetched gets it soon.
const NEAR: u64 = 2 * MIB;
/// When several players need different parts, each gets this much before the next one's turn.
const STINT: u64 = MIB;
/// Less than this isn't worth asking another connection for.
const WORTH: u64 = 2 * MIB;
/// Nor is what comes within this time anyway.
const SOON: f64 = 2.0;
/// A connection that brought nothing for so long, while others did, is given up.
const STALLED: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct Claim {
    lane: u64,
    start: u64,
    /// Up to here it was taken by the target.
    written: u64,
    /// Up to here it came.
    got: u64,
    end: u64,
    since: Instant,
    /// When something came last.
    last: Instant,
    /// The target is taking what came, and nothing more is asked of the connection until then.
    writing: bool,
}

impl Claim {
    fn left(&self) -> u64 {
        self.end - self.got
    }

    /// Bytes a second so far.
    fn rate(&self, now: Instant) -> f64 {
        let took = now.saturating_duration_since(self.since).as_secs_f64();
        #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
        let got = (self.got - self.start) as f64;
        got / took.max(0.05)
    }

    /// How fast it is likely to be: like the others at first.
    fn likely(&self, usual: f64, now: Instant) -> f64 {
        if self.is_new(now) {
            usual
        } else {
            self.rate(now)
        }
    }

    fn is_new(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since).as_secs_f64() <= SOON
    }

    fn near(&self, r: &Reader) -> bool {
        (self.got..=self.got + NEAR).contains(&r.at) && r.at < self.end
    }

    fn serves(&self, r: &Reader) -> bool {
        // One that reads what came before it, too.
        r.at <= self.got + NEAR && self.start <= r.at + 4 * NEAR
    }
}

/// The claims of all connections of a transfer.
#[derive(Debug, Default)]
pub(crate) struct Board {
    claims: Vec<Claim>,
    last_lane: u64,
}

impl Board {
    pub fn busy(&self) -> usize {
        self.claims.len()
    }

    /// What is on its way.
    pub fn coming(&self) -> Ranges {
        let mut all = Ranges::default();
        for c in &self.claims {
            all.add(c.written..c.end);
        }
        all
    }

    /// Give a new connection the front of `gap`, as much as suits `rate`, the bytes a second
    /// that one connection brings.
    pub fn claim(&mut self, gap: Range<u64>, rate: Option<f64>, now: Instant) -> (u64, Range<u64>) {
        let size = rate.map_or(FIRST, |r| bytes(r * EACH).clamp(SMALLEST, LARGEST));
        let left = gap.end - gap.start;
        // No crumbs.
        let size = if left < size + SMALLEST { left } else { size };
        let part = gap.start..gap.start + size;
        self.last_lane += 1;
        self.claims.push(Claim {
            lane: self.last_lane,
            start: part.start,
            written: part.start,
            got: part.start,
            end: part.end,
            since: now,
            last: now,
            writing: false,
        });
        (self.last_lane, part)
    }

    fn get(&mut self, lane: u64) -> &mut Claim {
        let mut all = self.claims.iter_mut();
        all.find(|c| c.lane == lane)
            .expect("it still has its claim")
    }

    /// `n` bytes came: how many of them are still wanted, and whether that was the last.
    pub fn came(&mut self, lane: u64, n: usize, now: Instant) -> (usize, bool) {
        let c = self.get(lane);
        let n = usize::try_from(c.left()).unwrap_or(usize::MAX).min(n);
        c.got += n as u64;
        c.last = now;
        (n, c.got == c.end)
    }

    /// Whether nothing more is wanted of it.
    pub fn over(&mut self, lane: u64) -> bool {
        self.get(lane).left() == 0
    }

    pub fn writes(&mut self, lane: u64) {
        self.get(lane).writing = true;
    }

    pub fn wrote(&mut self, lane: u64, n: u64, now: Instant) {
        let c = self.get(lane);
        c.written += n;
        c.writing = false;
        c.last = now;
    }

    pub fn done(&mut self, lane: u64) {
        self.claims.retain(|c| c.lane != lane);
    }

    /// End all claims where they are.
    pub fn stop(&mut self) {
        for c in &mut self.claims {
            c.end = c.got;
        }
    }

    /// See to those who wait, the one that waits longest first: end what keeps them from getting
    /// it. `free` connections have nothing to do. True when a claim was cut.
    pub fn make_way(
        &mut self,
        waiting: &[Reader],
        all: &[Reader],
        free: usize,
        now: Instant,
    ) -> bool {
        for r in waiting {
            if let Some(i) = self.claims.iter().position(|c| c.near(r)) {
                if self.hurry(i, free, now) {
                    return true;
                }
                continue;
            }
            // It comes, but only after all that is before it.
            let inside = |c: &&mut Claim| (c.got..c.end).contains(&r.at);
            let cut = self.claims.iter_mut().find(inside).map(|c| c.end = r.at);
            if free > 0 {
                return cut.is_some();
            }
            // One that nobody waits for makes way, else one that had its turn.
            let near = |c: &Claim| all.iter().any(|r| c.serves(r));
            let may = |c: &&mut Claim| c.left() > 0 && (!near(c) || c.got - c.start >= STINT);
            let last = self.claims.iter_mut().filter(may);
            let last = last.max_by_key(|c| (!near(c), c.start));
            if let Some(c) = last {
                c.end = c.got;
                return true;
            }
            return cut.is_some();
        }
        false
    }

    /// Someone waits for what claim `i` brings: leave some of it to another if it is slow.
    fn hurry(&mut self, i: usize, free: usize, now: Instant) -> bool {
        let others = self.claims.len() - 1;
        if others == 0 && free == 0 {
            return false;
        }
        let rates: f64 = self.claims.iter().map(|c| c.rate(now)).sum();
        let c = &mut self.claims[i];
        let own = c.rate(now);
        #[expect(clippy::cast_precision_loss, reason = "a few connections")]
        let usual = (rates - own) / others.max(1) as f64;
        if !c.is_new(now) && own * 2.0 < usual && c.left() > WORTH {
            c.end = c.got + share(c.left(), own, usual);
            return true;
        }
        false
    }

    /// Give up connections that bring nothing while others do.
    pub fn give_up_stalled(&mut self, now: Instant) -> bool {
        // A slow disk isn't the connection's fault.
        let quiet = |c: &Claim| !c.writing && now.saturating_duration_since(c.last) >= STALLED;
        if self.claims.iter().all(quiet) {
            return false;
        }
        let mut any = false;
        for c in self.claims.iter_mut().filter(|c| c.left() > 0) {
            if quiet(c) {
                c.end = c.got;
                any = true;
            }
        }
        any
    }

    /// Nothing is left to give out: take a part of what will take longest. `rate` is what one
    /// connection brings.
    pub fn split(&mut self, rate: Option<f64>, now: Instant) -> bool {
        let Some(rate) = rate else {
            return false;
        };
        #[expect(clippy::cast_precision_loss, reason = "a time needn't be exact")]
        let time = |c: &Claim| c.left() as f64 / c.likely(rate, now).max(1.0);
        let longest = self.claims.iter_mut().filter(|c| c.left() > WORTH);
        let longest = longest.max_by(|a, b| time(a).total_cmp(&time(b)));
        match longest {
            Some(c) if time(c) > SOON => {
                c.end = c.got + share(c.left(), c.likely(rate, now), rate);
                true
            }
            _ => false,
        }
    }
}

/// What one that brings `own` keeps of `left` when another that brings `other` helps.
fn share(left: u64, own: f64, other: f64) -> u64 {
    #[expect(clippy::cast_precision_loss, reason = "it is rounded anyway")]
    let keeps = bytes(left as f64 * own / (own + other).max(1.0));
    keeps.min(left - SMALLEST)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, far below the limit"
)]
fn bytes(n: f64) -> u64 {
    n as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn reader(at: u64) -> Reader {
        Reader { at, waits: true }
    }

    /// Claims from the start of a file, each with what came of it.
    fn board(now: Instant, came: &[u64]) -> Board {
        let mut b = Board::default();
        let mut at = 0;
        for &n in came {
            let (lane, part) = b.claim(at..1000 * MIB, None, now);
            at = part.end;
            let (n, _) = b.came(lane, usize::try_from(n).unwrap(), now);
            b.wrote(lane, n as u64, now);
        }
        b
    }

    fn ends(b: &Board) -> Vec<u64> {
        b.claims.iter().map(|c| c.end / MIB).collect()
    }

    #[test]
    fn parts_suit_the_speed() {
        let now = Instant::now();
        let mut b = Board::default();
        let mut size = |gap: u64, rate| {
            let (_, part) = b.claim(0..gap, rate, now);
            part.end
        };
        assert_eq!(size(1000 * MIB, None), FIRST);
        assert_eq!(size(1000 * MIB, Some(1.0)), SMALLEST);
        assert_eq!(size(1000 * MIB, Some(4e6)), 16_000_000);
        assert_eq!(size(1000 * MIB, Some(1e9)), LARGEST);
        assert_eq!(size(FIRST + 1, None), FIRST + 1, "a crumb");
        assert_eq!(size(5, None), 5);
    }

    #[test]
    fn no_more_is_taken_than_was_claimed() {
        let now = Instant::now();
        let mut b = Board::default();
        let (lane, _) = b.claim(10..20, None, now);
        assert_eq!(b.came(lane, 4, now), (4, false));
        b.wrote(lane, 4, now);
        assert_eq!(b.coming(), Ranges::from(14..20));
        assert_eq!(b.came(lane, 100, now), (6, true));
        assert!(b.over(lane));
        b.done(lane);
        assert_eq!((b.busy(), b.coming()), (0, Ranges::default()));
    }

    #[test]
    fn a_jump_takes_the_place_of_what_nobody_waits_for() {
        let now = Instant::now();
        let mut b = board(now, &[MIB, MIB, MIB]);
        let there = [reader(500 * MIB)];
        assert!(!b.make_way(&there, &there, 1, now), "one is free");
        assert!(b.make_way(&there, &there, 0, now));
        assert_eq!(ends(&b), [4, 8, 9], "the last one ends where it is");

        // Two players: the one that is served gets a little first.
        let mut b = board(now, &[MIB / 2]);
        let both = [reader(500 * MIB), reader(MIB / 2)];
        assert!(!b.make_way(&both[..1], &both, 0, now));
        b.came(1, 1 << 19, now);
        assert!(b.make_way(&both[..1], &both, 0, now));
    }

    #[test]
    fn a_player_further_on_in_a_part_gets_its_own() {
        let now = Instant::now();
        let mut b = Board::default();
        b.claim(0..64 * MIB, Some(1e9), now);
        let r = [reader(40 * MIB)];
        assert!(b.make_way(&r, &r, 1, now));
        assert_eq!(b.coming(), Ranges::from(0..40 * MIB));
        // What comes in a moment is left alone.
        let r = [reader(MIB)];
        assert!(!b.make_way(&r, &r, 1, now));
    }

    #[test]
    fn a_slow_one_gets_help() {
        let start = Instant::now();
        let now = start + 4 * SECOND;
        let mut b = board(start, &[MIB / 4, 3 * MIB]);
        let r = [reader(MIB / 4)];
        assert!(b.make_way(&r, &r, 0, now));
        assert!(b.claims[0].end < MIB, "{:?}", b.claims[0]);
        assert_eq!(b.claims[1].end, 8 * MIB);

        // At the end of a file, what takes longest is shared.
        let mut b = board(start, &[MIB, 3 * MIB]);
        assert!(!b.split(None, now));
        assert!(b.split(Some(1e6), now));
        assert!(b.claims[0].end < 2 * MIB + MIB / 2, "{:?}", b.claims[0]);
        assert!(!b.split(Some(1e6), now), "the rest is there soon");
        // One that just began is as fast as any, for all that is known.
        let mut b = board(now, &[0]);
        assert!(b.split(Some(1e6), now));
        assert_eq!(b.coming(), Ranges::from(0..2 * MIB));
        assert!(!b.split(Some(1e6), now));
    }

    #[test]
    fn one_that_brings_nothing_is_given_up() {
        let start = Instant::now();
        let later = start + 6 * SECOND;
        let mut b = board(start, &[MIB, MIB]);
        assert!(!b.give_up_stalled(later), "all of them: the way is gone");
        b.came(2, 5, later);
        assert!(b.give_up_stalled(later));
        assert_eq!(ends(&b), [1, 8]);
        // While it is written, nothing can come.
        let mut b = board(start, &[MIB, MIB]);
        b.writes(1);
        b.came(2, 5, later);
        assert!(!b.give_up_stalled(later));
        b.wrote(1, 0, later);
        assert!(!b.give_up_stalled(later));
        b.stop();
        assert!(b.over(1) && b.over(2));
    }
}
