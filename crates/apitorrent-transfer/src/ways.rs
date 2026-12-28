//! Several ways to the same server, such as its own address and a relay near home, each over TCP
//! and over UDP.
//!
//! What a way brings changes with the hour, so it is measured while a transfer goes on. Now and
//! then all connections go another way for a few seconds, and what they bring together is compared
//! with what came before. One connection next to those that go the usual way would say little:
//! over UDP one brings all that the line has, and over TCP a twelfth of it. The first part goes
//! alone, and the others follow once something came of it, so a way that doesn't work costs
//! nothing.
//!
//! The first way is the server's own address over TCP. It is used unless another is clearly
//! faster, and only what comes that way counts as the server's word: a relay that knows nothing
//! of a file doesn't mean that there is none.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_text::{Text, text};
use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::time::Instant;

use crate::{Part, Source, Trouble};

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
/// What the number of connections is said to be is good for this long.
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
    /// It may be had another way.
    ThisWay(E),
    /// Not any other way either.
    AnyWay(E),
}

#[derive(Debug)]
struct Way {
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
}

impl Way {
    fn new() -> Self {
        Self {
            tried: None,
            next: None,
            again: AGAIN,
            open: 0,
            came: 0,
            rests_until: None,
            rest: REST,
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
}

#[derive(Debug)]
struct State {
    all: Vec<Way>,
    /// The usual one.
    best: usize,
    /// What all connections brought together the usual way, in bytes a second: the last times it
    /// was measured, the latest first.
    speeds: VecDeque<f64>,
    /// Since when that is measured, and how much had come then.
    since: Option<(Instant, u64)>,
    /// When the number of connections was last said to be settled.
    steady: Option<Instant>,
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
    /// `count` ways, and at least one.
    pub fn new(count: usize) -> Self {
        Self(Mutex::new(State {
            all: (0..count.max(1)).map(|_| Way::new()).collect(),
            best: 0,
            speeds: VecDeque::new(),
            since: None,
            steady: None,
            then: None,
            trial: None,
            #[cfg(test)]
            changes: 0,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// When none works, the error is what the server's own address said.
    pub async fn ask<T, E, F>(
        &self,
        first: usize,
        ask: impl Fn(usize) -> F,
    ) -> Result<(usize, T), E>
    where
        F: Future<Output = Result<T, No<E>>>,
    {
        let mut left = self.state().order(first, Instant::now()).into_iter();
        let start = |way: usize| {
            let asked = ask(way);
            async move { (way, asked.await) }
        };
        let mut asked = FuturesUnordered::new();
        let mut waiting = Vec::new();
        let mut said = None;
        loop {
            if let Some(way) = left.next() {
                asked.push(start(way));
                waiting.push(way);
            }
            let answer = if left.len() == 0 {
                asked.next().await
            } else {
                let Ok(answer) = tokio::time::timeout(LATE, asked.next()).await else {
                    continue;
                };
                answer
            };
            let Some((way, answer)) = answer else {
                return Err(said.expect("one was asked at least"));
            };
            waiting.retain(|w| *w != way);
            let now = Instant::now();
            match answer {
                Ok(it) => {
                    let mut s = self.state();
                    s.works(way);
                    // Those that were asked before it, and still say nothing.
                    for w in waiting {
                        s.fails(w, now);
                    }
                    return Ok((way, it));
                }
                Err(No::AnyWay(e)) => return Err(e),
                Err(No::ThisWay(e)) => {
                    self.state().fails(way, now);
                    if way == 0 || said.is_none() {
                        said = Some(e);
                    }
                }
            }
        }
    }
}

impl State {
    fn usual(&mut self, now: Instant) -> usize {
        let best = &self.all[self.best];
        if best.rests(now) || (self.speeds.is_empty() && self.best != 0) {
            let works = self.all.iter().position(|w| !w.rests(now)).unwrap_or(0);
            self.take(works);
        }
        self.best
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

    /// All of them, `first` first, and those that rest last.
    fn order(&self, first: usize, now: Instant) -> Vec<usize> {
        let mut all: Vec<_> = (0..self.all.len()).collect();
        all.sort_by_key(|w| (*w != first, self.all[*w].rests(now), *w));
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
        w.rests_until = None;
        w.rest = REST;
    }

    fn fails(&mut self, way: usize, now: Instant) {
        // Several connections that end at once are one failure.
        if self.all.len() < 2 || self.all[way].rests(now) {
            return;
        }
        tracing::debug!(way, "a way to a server doesn't work");
        let w = &mut self.all[way];
        w.rests_until = Some(now + w.rest);
        w.next = None;
        w.rest = (w.rest * 2).min(LONGEST_REST);
        self.trial = self.trial.filter(|t| t.way != way);
        self.since = None;
        self.usual(now);
    }

    fn came(&self) -> u64 {
        self.all.iter().map(|w| w.came).sum()
    }

    fn open(&self) -> usize {
        self.all.iter().map(|w| w.open).sum()
    }

    /// See how it goes, and whether it is time to try another way. `steady`: the number of
    /// connections is settled. Whether it should stay as it is, because ways are compared.
    fn look(&mut self, now: Instant, steady: bool) -> bool {
        if self.all.len() < 2 {
            return false;
        }
        if steady {
            self.steady = Some(now);
        }
        if let Some(trial) = self.trial {
            self.trial = self.go_on(trial, now);
            return self.trial.is_some();
        }
        // Several files may come at once, and not all have found their number of connections.
        let steady = self.steady.is_some_and(|t| now - t < SAID);
        if !steady || self.open() < 2 {
            self.since = None;
            return false;
        }
        let came = self.came();
        let Some((since, before)) = self.since else {
            self.since = Some((now, came));
            return false;
        };
        if now - since < MEASURE {
            return false;
        }
        let speed = speed(came - before, now - since);
        self.speeds.push_front(speed);
        self.speeds.truncate(COMPARED);
        self.since = Some((now, came));
        self.look_at_others_sooner(speed);
        let usual = self.usual(now);
        let due = |n: &usize| {
            let w = &self.all[*n];
            *n != usual && !w.rests(now) && w.is_due(now)
        };
        if let Some(way) = (0..self.all.len()).find(due) {
            let came = self.all[way].came;
            self.all[way].tried = Some(now);
            self.trial = Some(Trial {
                way,
                stage: Stage::First { came },
                before: self.speeds.iter().copied().fold(0.0, f64::max),
            });
        }
        self.trial.is_some()
    }

    /// The next stage of a trial; `None` at its end.
    fn go_on(&mut self, trial: Trial, now: Instant) -> Option<Trial> {
        let Trial { way, stage, before } = trial;
        if self.open() == 0 {
            // There is nothing left to fetch. The next file tells.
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
                    self.judge(way, speed(self.came() - came, now - since), before, now);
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

    fn judge(&mut self, way: usize, speed: f64, usual: f64, now: Instant) {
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
        other.next = Some(now + other.again);
        other.again = (other.again * 2).min(LONGEST_AGAIN);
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
                    Trouble::End(_) if way == 0 => No::AnyWay(e),
                    Trouble::End(_) => No::ThisWay(Trouble::Lost(text!("it isn't there"))),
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

    fn compares(&self, steady: bool) -> bool {
        self.ways.state().look(Instant::now(), steady)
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
