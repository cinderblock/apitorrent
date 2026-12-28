//! How many connections to use.
//!
//! One connection over a long way that loses packets is slow however wide the way is, and
//! several share the loss. How many are best depends on the way, and changes. So it is tried
//! out: more of them, for as long as that makes the whole faster, and now and then fewer.

use std::time::Duration;

use tokio::time::Instant;

/// A new connection needs this long to get up to speed.
const SETTLE: Duration = Duration::from_millis(1500);
/// How long the speed is measured before it is judged.
const MEASURE: Duration = Duration::from_secs(3);
/// How long a number that turned out best is kept before another is tried: twice as long each
/// time it still is,
const HOLD: Duration = Duration::from_secs(20);
/// up to this.
const LONGEST_HOLD: Duration = Duration::from_mins(5);
/// How many to begin with.
const START: usize = 4;
/// The most for one file: a server gives one user 16, and a player may need some.
pub const MOST: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// Nothing is known about this number yet.
    Begin,
    /// This number is tried out: `from` brought `rate` bytes a second.
    Try { from: usize, rate: f64 },
    /// It is the best for now, and brings this much, once that is known.
    Hold { until: Instant, rate: Option<f64> },
}

/// Decides how many connections a transfer uses.
#[derive(Debug)]
pub struct Lanes {
    count: usize,
    most: usize,
    phase: Phase,
    hold: Duration,
    /// The last thing tried was fewer.
    tried_fewer: bool,
    /// Since when all of them were at work, and what had come then.
    since: Option<(Instant, u64)>,
    settled: bool,
    /// This many are used instead, while ways are compared.
    lent: Option<usize>,
    /// The server wouldn't have more than this meanwhile.
    allowed: usize,
}

impl Default for Lanes {
    fn default() -> Self {
        Self::new(MOST)
    }
}

impl Lanes {
    /// At most `most`, and at least one.
    pub fn new(most: usize) -> Self {
        let most = most.max(1);
        Self {
            count: START.min(most),
            most,
            phase: Phase::Begin,
            hold: HOLD,
            tried_fewer: true,
            since: None,
            settled: false,
            lent: None,
            allowed: most,
        }
    }

    /// How many to use now.
    pub fn count(&self) -> usize {
        self.lent.unwrap_or(self.count)
    }

    /// No other number is being tried out.
    pub fn is_settled(&self) -> bool {
        matches!(self.phase, Phase::Hold { .. })
    }

    /// Use this many for now, and learn nothing from it.
    pub(crate) fn lend(&mut self, count: usize) {
        self.lent = Some(count.clamp(1, self.allowed));
        self.since = None;
    }

    /// Go on with the number there was before.
    pub(crate) fn give_back(&mut self) {
        if self.lent.take().is_some() {
            self.allowed = self.most;
            self.since = None;
        }
    }

    /// Begin again, with this many.
    pub(crate) fn begin(&mut self, count: usize) {
        let count = count.clamp(1, self.allowed);
        *self = Self {
            count,
            ..Self::new(self.most)
        };
    }

    /// Look at how it goes: `received` bytes came so far, and `busy` connections are at work.
    /// Call it a few times a second.
    pub fn look(&mut self, now: Instant, received: u64, busy: usize) {
        // With too little to do, or while some are still ending, the speed says nothing.
        if busy != self.count {
            self.since = None;
            return;
        }
        let Some((since, before)) = self.since else {
            self.since = Some((now, received));
            self.settled = false;
            return;
        };
        let took = now.saturating_duration_since(since);
        if !self.settled {
            if took >= SETTLE {
                self.since = Some((now, received));
                self.settled = true;
            }
            return;
        }
        if took < MEASURE {
            return;
        }
        self.since = Some((now, received));
        #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
        let rate = received.saturating_sub(before) as f64 / took.as_secs_f64();
        self.judge(now, rate);
    }

    fn judge(&mut self, now: Instant, rate: f64) {
        match self.phase {
            Phase::Begin => self.more(now, rate),
            Phase::Try { from, rate: before } if self.count > from => {
                if rate >= before * worth(from, self.count) {
                    self.hold = HOLD;
                    self.more(now, rate);
                } else {
                    self.set(from);
                    self.keep(now, before);
                }
            }
            Phase::Try { from, rate: before } => {
                // As fast with fewer: the rest only got in each other's way.
                if rate >= before * 0.95 {
                    self.hold = HOLD;
                    self.fewer(now, rate);
                } else {
                    self.set(from);
                    self.keep(now, before);
                }
            }
            Phase::Hold { until, rate: None } => {
                let rate = Some(rate);
                self.phase = Phase::Hold { until, rate };
            }
            Phase::Hold {
                until,
                rate: Some(usual),
            } => {
                if rate < usual * 0.6 || rate > usual * 1.6 {
                    // It isn't the way it was.
                    self.hold = HOLD;
                    self.more(now, rate);
                } else if now >= until {
                    self.hold = (self.hold * 2).min(LONGEST_HOLD);
                    if self.tried_fewer {
                        self.more(now, rate);
                    } else {
                        self.fewer(now, rate);
                    }
                } else {
                    let rate = Some(usual * 0.8 + rate * 0.2);
                    self.phase = Phase::Hold { until, rate };
                }
            }
        }
    }

    fn set(&mut self, count: usize) {
        if count != self.count {
            tracing::debug!(
                from = self.count,
                to = count,
                "another number of connections"
            );
            self.count = count;
            self.since = None;
        }
    }

    fn keep(&mut self, now: Instant, rate: f64) {
        self.phase = Phase::Hold {
            until: now + self.hold,
            rate: Some(rate),
        };
    }

    fn more(&mut self, now: Instant, rate: f64) {
        self.tried_fewer = false;
        let from = self.count;
        let to = (from + (from / 2).max(1)).min(self.most);
        if to == from {
            return self.keep(now, rate);
        }
        self.phase = Phase::Try { from, rate };
        self.set(to);
    }

    fn fewer(&mut self, now: Instant, rate: f64) {
        self.tried_fewer = true;
        let from = self.count;
        let to = (from - (from / 4).max(1)).max(1);
        if from == 1 || to == from {
            return self.keep(now, rate);
        }
        self.phase = Phase::Try { from, rate };
        self.set(to);
    }

    /// A connection broke off, while `left` others went on.
    pub fn lost(&mut self, left: usize) {
        self.since = None;
        // The way is gone. What comes back may be another.
        if left == 0 {
            *self = Self::new(self.most);
        }
    }

    /// The server wouldn't have another connection besides `left`.
    pub fn refused(&mut self, now: Instant, left: usize) {
        if self.lent.is_some() {
            self.allowed = left.clamp(1, self.allowed);
            return self.lend(self.allowed);
        }
        let count = left.clamp(1, self.count);
        self.set(count);
        self.since = None;
        // What it brings is learned while it is kept.
        self.phase = Phase::Hold {
            until: now + self.hold,
            rate: None,
        };
        self.hold = (self.hold * 2).min(LONGEST_HOLD);
    }
}

/// How many times faster the whole has to be for more connections to be worth it: a quarter of
/// what the new ones would bring if they were as fast as the others.
#[expect(clippy::cast_precision_loss, reason = "a few connections")]
fn worth(from: usize, to: usize) -> f64 {
    1.0 + (to - from) as f64 / from as f64 / 4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A way that brings `rate(n)` bytes a second over `n` connections.
    struct Way {
        lanes: Lanes,
        now: Instant,
        received: f64,
    }

    impl Way {
        fn new(most: usize) -> Self {
            Self {
                lanes: Lanes::new(most),
                now: Instant::now(),
                received: 0.0,
            }
        }

        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        fn go(&mut self, seconds: u32, rate: impl Fn(f64) -> f64) -> Vec<usize> {
            let mut used = vec![self.lanes.count()];
            for _ in 0..seconds * 4 {
                let n = self.lanes.count();
                self.received += rate(f64::from(u32::try_from(n).unwrap())) / 4.0;
                self.now += Duration::from_millis(250);
                self.lanes.look(self.now, self.received as u64, n);
                if used.last() != Some(&self.lanes.count()) {
                    used.push(self.lanes.count());
                }
            }
            used
        }
    }

    #[test]
    fn more_while_each_brings_more() {
        let mut way = Way::new(12);
        assert_eq!(way.go(20, |n| n * 1e6), [4, 6, 9, 12]);
    }

    #[test]
    fn no_more_than_help() {
        // Four fill it.
        let mut way = Way::new(12);
        way.go(15, |n| n.min(4.0) * 1e6);
        assert_eq!(way.lanes.count(), 4);
        // It is seldom tried again.
        let used = way.go(3600, |n| n.min(4.0) * 1e6);
        assert!(used.len() < 60, "{}", used.len());
        assert!(used.iter().all(|n| (3..=6).contains(n)), "{used:?}");
    }

    #[test]
    fn fewer_when_they_are_in_the_way() {
        let mut way = Way::new(12);
        way.go(200, |_| 1e6);
        assert!(way.lanes.count() <= 2, "{}", way.lanes.count());
    }

    #[test]
    fn a_change_is_noticed() {
        let mut way = Way::new(12);
        way.go(60, |n| n.min(4.0) * 1e6);
        // Now each is slow, and only many are fast.
        way.go(30, |n| n * 1e5);
        assert_eq!(way.lanes.count(), 12);
    }

    #[test]
    fn a_refusal_is_respected() {
        let mut way = Way::new(12);
        way.go(20, |n| n * 1e6);
        way.lanes.refused(way.now, 7);
        assert_eq!(way.lanes.count(), 7);
        let used = way.go(15, |n| n * 1e6);
        assert!(used.iter().all(|n| *n <= 10), "{used:?}");
        way.lanes.refused(way.now, 0);
        assert_eq!(way.lanes.count(), 1);
        // One that broke off says nothing about their number, until all have.
        way.lanes.lost(1);
        assert_eq!(way.lanes.count(), 1);
        way.lanes.lost(0);
        assert_eq!(way.lanes.count(), 4);
    }

    #[test]
    fn a_number_can_be_lent() {
        let mut way = Way::new(12);
        way.go(60, |n| n.min(4.0) * 1e6);
        way.lanes.lend(20);
        assert_eq!(way.lanes.count(), 12);
        way.lanes.refused(way.now, 7);
        way.lanes.lend(12);
        assert_eq!(way.lanes.count(), 7);
        way.lanes.give_back();
        assert_eq!(way.lanes.count(), 4);
        assert!(way.lanes.is_settled());
        way.lanes.begin(12);
        assert_eq!(way.lanes.count(), 12);
        assert_eq!(way.go(60, |n| n * 1e6).last(), Some(&12));
    }

    #[test]
    fn too_little_to_do_says_nothing() {
        let mut lanes = Lanes::new(12);
        let mut now = Instant::now();
        for _ in 0..1000 {
            now += Duration::from_millis(250);
            lanes.look(now, 0, 1);
        }
        assert_eq!(lanes.count(), 4);
    }
}
