//! Several ways to the same server, such as its address and a relay near home, each over TCP and
//! over UDP.
//!
//! What a way brings changes with the hour, so it is measured while a transfer goes on. Now and
//! then all connections go another way for a few seconds, and what they bring together is compared
//! with what came before. One connection next to those that go the usual way would say little:
//! over UDP one brings all that the line has, and over TCP a twelfth of it. The first part goes
//! alone, and the others follow once something came of it, so a way that doesn't work costs
//! nothing.
//!
//! How many connections are best depends on the way too. A way is compared with as many as it had
//! when it was the usual one, or with the most there can be. Only at the very start, when nothing
//! is known, all of them are compared at once with the few that a transfer begins with.
//!
//! Each way has a rank. Those of the lowest are used and compared, however fast the others are,
//! until none of them works; then those of the next. As soon as a better one may work again, it is
//! tried. Among equals, the first is used unless another is clearly faster.
//!
//! No way is told apart as the server's own. One that brought something leads to the server for
//! sure, so when it says that there is no such file, that counts, unless another way brings it. A
//! relay that never worked may just know nothing of the server.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_text::{Text, text};
use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::time::Instant;

use crate::{Lanes, Look, MOST, Part, Source, Trouble};

/// Connections need this long to get up to speed.
const SETTLE: Duration = Duration::from_millis(1500);
/// How long the speed is measured at a time.
const MEASURE: Duration = Duration::from_secs(4);
/// On an uneven line one of two equal ways often looks faster. So another has to beat the best
/// of this many times that the usual one was measured.
const COMPARED: usize = 3;
/// Parts that go the usual way have this long to end when another is tried.
const MOVE: Duration = Duration::from_secs(8);
/// How long until another way is tried again: twice as long each time it isn't faster,
const AGAIN: Duration = Duration::from_mins(1);
/// up to this,
const LONGEST_AGAIN: Duration = Duration::from_mins(10);
/// and only this long when the usual way got much slower.
const SOONEST_AGAIN: Duration = Duration::from_secs(30);
/// That all connections are at work is good for this long.
const SAID: Duration = Duration::from_secs(1);
/// A way that failed is left alone for this long: twice as long each time,
const REST: Duration = Duration::from_secs(30);
/// up to this.
const LONGEST_REST: Duration = Duration::from_mins(5);
/// When no answer came by then, another way is asked too.
const LATE: Duration = Duration::from_secs(3);
/// When nothing more came by then, and there is another way, that one is taken.
const QUIET: Duration = Duration::from_secs(10);
/// A way has to be this much faster to be taken instead of one before it,
const FASTER: f64 = 1.25;
/// and one before it only this fast.
const ABOUT_AS_FAST: f64 = 0.9;

/// Why something couldn't be had one way.
#[derive(Debug)]
pub enum No<E> {
    /// Nobody answered. It may be had another way.
    ThisWay(E),
    /// Someone answered that it can't be had. That may be the server, or a relay that knows nothing
    /// of it.
    Refused(E),
    /// There is no need to ask another way.
    AnyWay(E),
}

#[derive(Debug)]
struct Way {
    /// Those of the lowest are used while they work.
    rank: u32,
    /// Something came this way, so it leads to the server.
    proven: bool,
    /// When it was last tried.
    tried: Option<Instant>,
    /// When it is tried next, if it isn't the usual one.
    next: Option<Instant>,
    again: Duration,
    /// How many parts come this way.
    open: usize,
    /// All that came this way.
    came: u64,
    rests_until: Option<Instant>,
    rest: Duration,
    /// How many connections turned out best.
    lanes: Option<usize>,
}

impl Way {
    fn new(rank: u32) -> Self {
        Self {
            rank,
            proven: false,
            tried: None,
            next: None,
            again: AGAIN,
            open: 0,
            came: 0,
            rests_until: None,
            rest: REST,
            lanes: None,
        }
    }

    fn rests(&self, now: Instant) -> bool {
        self.rests_until.is_some_and(|t| t > now)
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next.is_none_or(|t| t <= now)
    }
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// One part is asked for. This much had come that way before.
    First {
        came: u64,
    },
    /// All new parts go that way, and the others end.
    Move {
        since: Instant,
    },
    Settle {
        since: Instant,
    },
    /// This much had come then, over this many connections.
    Measure {
        since: Instant,
        came: u64,
        open: usize,
    },
}

/// Another way is tried.
#[derive(Debug, Clone, Copy)]
struct Trial {
    way: usize,
    stage: Stage,
    /// What the usual way brought before.
    before: f64,
    /// How many connections it gets.
    lanes: usize,
    /// Nothing was known about it.
    new: bool,
}

#[derive(Debug)]
struct State {
    all: Vec<Way>,
    /// The usual one.
    best: usize,
    /// What all connections brought together the usual way, in bytes a second: the last times it
    /// was measured, the latest first.
    speeds: VecDeque<f64>,
    /// Since when that is measured, and how much had come then. First they get up to speed.
    since: Option<(Instant, u64)>,
    settled: bool,
    /// When a transfer last had all its connections at work, as many as are best or few enough
    /// for the first comparison.
    steady: Option<Instant>,
    /// How many connections a transfer had when it was last looked at.
    lanes: usize,
    /// What the usual one brought when it was last compared.
    then: Option<f64>,
    trial: Option<Trial>,
    #[cfg(test)]
    changes: usize,
}

/// The ways to one server, and what is known about them. Keep it for as long as the server is
/// known: the next transfer begins with what the last one learned.
#[derive(Debug)]
pub struct Ways(Mutex<State>);

impl Ways {
    /// Ways with these ranks: one at least.
    pub fn new(ranks: impl IntoIterator<Item = u32>) -> Self {
        let mut all: Vec<_> = ranks.into_iter().map(Way::new).collect();
        if all.is_empty() {
            all.push(Way::new(0));
        }
        let best = (0..all.len()).min_by_key(|w| all[*w].rank).unwrap_or(0);
        Self(Mutex::new(State {
            all,
            best,
            speeds: VecDeque::new(),
            since: None,
            settled: false,
            steady: None,
            lanes: 1,
            then: None,
            trial: None,
            #[cfg(test)]
            changes: 0,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many there are.
    pub fn count(&self) -> usize {
        self.state().all.len()
    }

    /// The way to take for one thing, such as a listing.
    pub fn usual(&self) -> usize {
        self.state().usual(Instant::now())
    }

    /// The way transfers take; `None` while its speed isn't known.
    pub fn fastest(&self) -> Option<usize> {
        let s = self.state();
        (!s.speeds.is_empty()).then_some(s.best)
    }

    #[cfg(test)]
    pub(crate) fn changes(&self) -> usize {
        self.state().changes
    }

    /// Ask for something, `first` that way, and then the others: when that one doesn't work,
    /// or when its answer is late. `ask` gets the number of the way, and the number of the one
    /// that worked comes back.
    ///
    /// A refusal is passed on if it comes from the server for sure, or if every way says so.
    /// Otherwise the error is why the first of the others didn't work.
    pub async fn ask<T, E, F>(
        &self,
        first: usize,
        ask: impl Fn(usize) -> F,
    ) -> Result<(usize, T), E>
    where
        F: Future<Output = Result<T, No<E>>>,
    {
        let mut left = self.state().order(Some(first), Instant::now());
        left.reverse();
        let start = |way: usize| {
            let asked = ask(way);
            async move { (way, asked.await) }
        };
        let mut asked = FuturesUnordered::new();
        let mut waiting = Vec::new();
        let mut refused = Vec::new();
        let (mut sure, mut broken) = (None, None);
        loop {
            if let Some(way) = left.pop() {
                asked.push(start(way));
                waiting.push(way);
            }
            let answer = if left.is_empty() && sure.is_none() {
                asked.next().await
            } else {
                match tokio::time::timeout(LATE, asked.next()).await {
                    Ok(answer) => answer,
                    Err(_) if left.is_empty() => None,
                    Err(_) => continue,
                }
            };
            let Some((way, answer)) = answer else { break };
            waiting.retain(|w| *w != way);
            let now = Instant::now();
            match answer {
                Ok(it) => {
                    let mut s = self.state();
                    s.works(way);
                    // Those that were asked before it, and still say nothing or were wrong.
                    for w in waiting
                        .into_iter()
                        .chain(refused.into_iter().map(|(w, _)| w))
                    {
                        s.fails(w, now);
                    }
                    return Ok((way, it));
                }
                Err(No::AnyWay(e)) => return Err(e),
                Err(No::Refused(e)) => {
                    let s = self.state();
                    if s.all[way].proven && sure.is_none() {
                        sure = Some(refused.len());
                        // Those that work are asked too, in case it is wrong.
                        left.retain(|w| !s.all[*w].rests(now));
                    }
                    refused.push((way, e));
                }
                Err(No::ThisWay(e)) => {
                    self.state().fails(way, now);
                    broken.get_or_insert(e);
                }
            }
        }
        let now = Instant::now();
        for w in waiting {
            self.state().fails(w, now);
        }
        match (sure, broken) {
            (None, Some(e)) => Err(e),
            (n, _) => Err(refused.swap_remove(n.unwrap_or(0)).1),
        }
    }
}

impl State {
    fn usual(&mut self, now: Instant) -> usize {
        let first = self.first();
        // When none works, that is the one to try.
        let next = self.order(None, now)[0];
        let works = !self.all[next].rests(now);
        let next = if works { next } else { first };
        // A better one may work again.
        let back = works && self.all[next].rank < self.all[self.best].rank;
        if back {
            self.trial = None;
        }
        let unknown = self.speeds.is_empty() && self.best != first;
        if back || unknown || self.all[self.best].rests(now) {
            self.take(next);
        }
        self.best
    }

    /// The first of those with the lowest rank.
    fn first(&self) -> usize {
        let all = 0..self.all.len();
        all.min_by_key(|w| self.all[*w].rank).unwrap_or(0)
    }

    /// Whether it may be compared with the usual one.
    fn is_a_match(&self, way: usize) -> bool {
        way != self.best && self.all[way].rank == self.all[self.best].rank
    }

    fn take(&mut self, way: usize) {
        if way != self.best {
            self.best = way;
            self.speeds.clear();
            self.since = None;
            self.then = None;
            #[cfg(test)]
            {
                self.changes += 1;
            }
        }
    }

    /// All of them: `first`, then by rank, and those that rest last.
    fn order(&self, first: Option<usize>, now: Instant) -> Vec<usize> {
        let mut all: Vec<_> = (0..self.all.len()).collect();
        all.sort_by_key(|w| {
            let way = &self.all[*w];
            (Some(*w) != first, way.rests(now), way.rank, *w)
        });
        all
    }

    /// Which way the next part comes.
    fn for_a_part(&mut self, now: Instant) -> usize {
        let usual = self.usual(now);
        match self.trial {
            // The first goes alone: someone may wait for the others.
            Some(Trial {
                way,
                stage: Stage::First { .. },
                ..
            }) if self.all[way].open > 0 => usual,
            Some(trial) => trial.way,
            None => usual,
        }
    }

    fn works(&mut self, way: usize) {
        let w = &mut self.all[way];
        w.proven = true;
        w.rests_until = None;
        w.rest = REST;
    }

    fn fails(&mut self, way: usize, now: Instant) {
        // Several connections that end at once are one failure.
        if self.all.len() < 2 || self.all[way].rests(now) {
            return;
        }
        tracing::debug!(way, "a way to a server doesn't work");
        let (usual, tried) = (self.best, self.trial.filter(|t| t.way == way));
        let w = &mut self.all[way];
        w.rests_until = Some(now + w.rest);
        w.next = None;
        w.rest = (w.rest * 2).min(LONGEST_REST);
        self.usual(now);
        match tried {
            // All others still go the usual way, so the next can be tried at once.
            Some(Trial {
                stage: Stage::First { .. },
                before,
                ..
            }) if self.best == usual => self.trial = self.next_trial(before, now),
            Some(_) => {
                self.trial = None;
                self.since = None;
            }
            None => self.since = None,
        }
    }

    fn came(&self) -> u64 {
        self.all.iter().map(|w| w.came).sum()
    }

    fn open(&self) -> usize {
        self.all.iter().map(|w| w.open).sum()
    }

    /// Whether there is a way of which nothing is known.
    fn is_new(&self, now: Instant) -> bool {
        let mut all = self.all.iter().enumerate();
        all.any(|(n, w)| self.is_a_match(n) && w.tried.is_none() && !w.rests(now))
    }

    /// See how it goes, and whether it is time to try another way. `settled`: the transfer has
    /// found how many connections are best. `full`: all of them are at work.
    fn look(&mut self, now: Instant, lanes: usize, settled: bool, full: bool) -> Look {
        if self.all.len() < 2 {
            return Look::Free;
        }
        if let Some(trial) = self.trial {
            let usual = self.best;
            self.trial = self.go_on(trial, now);
            return match self.trial {
                Some(trial) => Look::Keep(trial.lanes),
                None if self.best != usual => Look::From(trial.lanes),
                None => Look::Free,
            };
        }
        let new = self.is_new(now);
        if full && (settled || new) {
            self.steady = Some(now);
            self.lanes = lanes;
        }
        if full && settled {
            let best = self.best;
            self.all[best].lanes = Some(lanes);
        }
        self.measure(now);
        match self.trial {
            Some(trial) => Look::Keep(trial.lanes),
            None if new => Look::Keep(lanes),
            None => Look::Free,
        }
    }

    /// Measure what the usual way brings, and try another when it is time.
    fn measure(&mut self, now: Instant) {
        // Several files may come at once, and not all have found their number of connections.
        let steady = self.steady.is_some_and(|t| now - t < SAID);
        if !steady || self.open() == 0 {
            self.since = None;
            return;
        }
        let came = self.came();
        let Some((since, before)) = self.since else {
            self.since = Some((now, came));
            self.settled = false;
            return;
        };
        if !self.settled && now - since >= SETTLE {
            self.since = Some((now, came));
            self.settled = true;
            return;
        }
        if !self.settled || now - since < MEASURE {
            return;
        }
        let speed = speed(came - before, now - since);
        self.speeds.push_front(speed);
        self.speeds.truncate(COMPARED);
        self.since = Some((now, came));
        self.look_at_others_sooner(speed);
        let best = self.speeds.iter().copied().fold(0.0, f64::max);
        self.trial = self.next_trial(best, now);
    }

    /// The next way that is to be tried, if one is. The usual one brings `before`.
    fn next_trial(&mut self, before: f64, now: Instant) -> Option<Trial> {
        self.usual(now);
        let due = |n: &usize| {
            let w = &self.all[*n];
            self.is_a_match(*n) && !w.rests(now) && w.is_due(now)
        };
        let way = (0..self.all.len()).find(due)?;
        let w = &mut self.all[way];
        let lanes = match w.tried {
            None => self.lanes,
            Some(_) => w.lanes.unwrap_or(MOST),
        };
        let new = w.tried.is_none();
        w.tried = Some(now);
        Some(Trial {
            new,
            way,
            stage: Stage::First { came: w.came },
            before,
            lanes,
        })
    }

    /// The next stage of a trial; `None` at its end.
    fn go_on(&mut self, trial: Trial, now: Instant) -> Option<Trial> {
        let Trial { way, stage, .. } = trial;
        if self.open() == 0 {
            // There is nothing left to fetch. The next file tells.
            self.all[way].tried = None;
            self.since = None;
            return None;
        }
        let others = self.open() - self.all[way].open;
        let stage = match stage {
            Stage::First { came } if self.all[way].came > came => Stage::Move { since: now },
            Stage::Move { since } if others == 0 || now - since >= MOVE => {
                Stage::Settle { since: now }
            }
            Stage::Settle { since } if now - since >= SETTLE => Stage::Measure {
                since: now,
                came: self.came(),
                open: self.open(),
            },
            Stage::Measure { since, came, open } if now - since >= MEASURE => {
                // With too little left to fetch, the speed says nothing.
                if self.open() * 2 > open {
                    self.judge(trial, speed(self.came() - came, now - since), now);
                }
                self.since = None;
                return None;
            }
            same => same,
        };
        Some(Trial { stage, ..trial })
    }

    /// The usual way may have become much slower: then it is time for another.
    fn look_at_others_sooner(&mut self, speed: f64) {
        let then = *self.then.get_or_insert(speed);
        if speed > then * 0.6 {
            return;
        }
        self.then = Some(speed);
        for n in (0..self.all.len()).filter(|n| *n != self.best) {
            let w = &mut self.all[n];
            if let (Some(next), Some(tried)) = (&mut w.next, w.tried) {
                *next = (*next).min(tried + SOONEST_AGAIN);
            }
        }
    }

    fn judge(&mut self, trial: Trial, speed: f64, now: Instant) {
        let (way, usual) = (trial.way, trial.before);
        let old = self.best;
        let better = speed >= usual * if way < old { ABOUT_AS_FAST } else { FASTER };
        tracing::debug!(way, speed, old, usual, better, "tried another way");
        if better {
            tracing::info!(from = old, to = way, "transfers go another way now");
            self.take(way);
            self.speeds.push_front(speed);
        }
        self.then = Some(if better { speed } else { usual });
        let other = &mut self.all[if better { old } else { way }];
        other.tried = Some(now);
        if trial.new {
            // With more connections it may be another matter.
            other.next = Some(now + SOONEST_AGAIN);
        } else {
            other.next = Some(now + other.again);
            other.again = (other.again * 2).min(LONGEST_AGAIN);
        }
    }

    /// Whether there is another way that isn't known to fail.
    fn others(&self, way: usize, now: Instant) -> bool {
        let mut all = self.all.iter().enumerate();
        all.any(|(n, w)| n != way && !w.rests(now))
    }
}

#[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
fn speed(bytes: u64, took: Duration) -> f64 {
    bytes as f64 / took.as_secs_f64()
}

/// A file that can be had several ways: one [`Source`] for each, in the order of [`Ways`].
#[derive(Debug)]
pub struct Routes<S> {
    pub ways: Arc<Ways>,
    pub sources: Vec<S>,
}

impl<S: Source> Source for Routes<S> {
    type Part = Measured<S::Part>;
    type End = S::End;

    async fn open(&self, part: Range<u64>) -> Result<Self::Part, Trouble<S::End>> {
        // It counts from now on, so that the first parts don't all try the same other way.
        let mut coming = Counted::next(&self.ways);
        let ask = |way: usize| {
            let asked = self.sources[way].open(part.clone());
            async move {
                asked.await.map_err(|e| match e {
                    Trouble::Busy(_) => No::AnyWay(e),
                    Trouble::End(_) => No::Refused(e),
                    Trouble::Lost(_) => No::ThisWay(e),
                })
            }
        };
        let (way, part) = self.ways.ask(coming.way, ask).await?;
        if way != coming.way {
            coming = Counted::on(&self.ways, way);
        }
        Ok(Measured { part, coming })
    }

    fn look(&self, lanes: &Lanes, full: bool) -> Look {
        let (count, settled) = (lanes.count(), lanes.is_settled());
        let mut ways = self.ways.state();
        ways.look(Instant::now(), count, settled, full)
    }
}

/// Counts a part for as long as it comes some way.
#[derive(Debug)]
struct Counted {
    ways: Arc<Ways>,
    way: usize,
}

impl Counted {
    fn next(ways: &Arc<Ways>) -> Self {
        let mut s = ways.state();
        let way = s.for_a_part(Instant::now());
        s.all[way].open += 1;
        let ways = ways.clone();
        Self { ways, way }
    }

    fn on(ways: &Arc<Ways>, way: usize) -> Self {
        ways.state().all[way].open += 1;
        let ways = ways.clone();
        Self { ways, way }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.ways.state().all[self.way].open -= 1;
    }
}

/// A part that is counted.
#[derive(Debug)]
pub struct Measured<P> {
    part: P,
    coming: Counted,
}

impl<P> Measured<P> {
    /// Nothing comes. Whether another way may do better.
    fn give_up(&self) -> bool {
        let (Counted { ways, way }, now) = (&self.coming, Instant::now());
        let mut s = ways.state();
        let others = s.others(*way, now);
        if others {
            s.fails(*way, now);
        }
        others
    }
}

impl<P: Part> Part for Measured<P> {
    async fn next(&mut self) -> Result<Option<Bytes>, Text> {
        let next = {
            let mut next = std::pin::pin!(self.part.next());
            tokio::time::timeout(QUIET, next.as_mut()).await.ok()
        };
        let next = match next {
            Some(next) => next,
            None if self.give_up() => return Err(text!("nothing came for a while")),
            None => self.part.next().await,
        };
        if let Ok(Some(bytes)) = &next {
            let Counted { ways, way } = &self.coming;
            ways.state().all[*way].came += bytes.len() as u64;
        }
        next
    }
}
