//! Several ways to the same server, such as its own address and a relay near home.
//!
//! What a way brings changes with the hour, so it is measured while a transfer goes on: now and
//! then one part comes another way, next to those that come the usual one. The speed of one
//! connection is compared, not of all of them, since both share the last stretch home. The way
//! that is clearly faster gets all the connections: they would only take room from each other,
//! and the server counts all of them.
//!
//! The first way is the server's own address. It is used unless another is clearly faster, and
//! only what comes that way counts as the server's word: a relay that knows nothing of a file
//! doesn't mean that there is none.

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_text::{Text, text};
use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::time::Instant;

use crate::{Part, Source, Trouble};

/// A connection needs this long to get up to speed,
const SETTLE: Duration = Duration::from_millis(1500);
/// unless it brought another part until this long ago.
const WARM: Duration = Duration::from_secs(1);
/// How long a speed is measured at a time,
const SAMPLE: Duration = Duration::from_secs(1);
/// and at least, at the end of a part.
const SHORT_SAMPLE: Duration = Duration::from_millis(50);
/// A way is judged after it was measured for this long.
const JUDGE: Duration = Duration::from_secs(2);
/// How long until another way is measured again: twice as long each time it isn't faster,
const AGAIN: Duration = Duration::from_mins(1);
/// up to this,
const LONGEST_AGAIN: Duration = Duration::from_mins(10);
/// and only this long when the usual way got much slower.
const SOONEST_AGAIN: Duration = Duration::from_secs(15);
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
    /// Bytes a second of one connection.
    speed: Option<f64>,
    /// How long it was measured since it was last judged.
    measured: Duration,
    /// When it was last judged.
    judged: Option<Instant>,
    /// When it is measured next, if it isn't the usual one.
    next: Option<Instant>,
    again: Duration,
    /// How many parts come this way.
    open: usize,
    /// When parts came whole, and left their connections to others.
    left: Vec<Instant>,
    rests_until: Option<Instant>,
    rest: Duration,
}

impl Way {
    fn new() -> Self {
        Self {
            speed: None,
            measured: Duration::ZERO,
            judged: None,
            next: None,
            again: AGAIN,
            open: 0,
            left: Vec::new(),
            rests_until: None,
            rest: REST,
        }
    }

    fn rests(&self, now: Instant) -> bool {
        self.rests_until.is_some_and(|t| t > now)
    }

    /// Whether the next part takes over a connection that is up to speed. That is likely, not
    /// sure: which one it gets isn't known here.
    fn takes_warm(&mut self, now: Instant) -> bool {
        self.left
            .retain(|t| now.saturating_duration_since(*t) < WARM);
        self.left.pop().is_some()
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next.is_none_or(|t| t <= now)
    }
}

#[derive(Debug)]
struct State {
    all: Vec<Way>,
    /// The usual one.
    best: usize,
    /// What the usual one brought when it was last compared.
    then: Option<f64>,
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
            then: None,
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
        s.all[s.best].speed.map(|_| s.best)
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
        if best.speed.is_none() || best.rests(now) {
            self.best = self.all.iter().position(|w| !w.rests(now)).unwrap_or(0);
        }
        self.best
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
        // Another one is measured only next to some that come the usual way: there is nothing
        // to compare it with otherwise, and someone may wait for this part.
        if self.all[usual].open < 2 {
            return usual;
        }
        let due = |n: &usize| {
            let w = &self.all[*n];
            *n != usual && w.open == 0 && !w.rests(now) && w.is_due(now)
        };
        (0..self.all.len()).find(due).unwrap_or(usual)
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
        w.speed = None;
        w.measured = Duration::ZERO;
        if way == self.best {
            self.then = None;
            self.usual(now);
        }
    }

    /// One connection brought `bytes` in this time.
    fn sample(&mut self, way: usize, bytes: u64, took: Duration, now: Instant) {
        #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
        let speed = bytes as f64 / took.as_secs_f64();
        let is_usual = way == self.best;
        let w = &mut self.all[way];
        if w.rests(now) {
            return;
        }
        // What another way brought the last time says little about now.
        let old = w.speed.filter(|_| is_usual || !w.measured.is_zero());
        // A second counts as much as all before it.
        let old_counts = 0.5_f64.powf(took.as_secs_f64());
        w.speed = Some(old.map_or(speed, |old| old * old_counts + speed * (1.0 - old_counts)));
        if is_usual {
            self.look_at_others_sooner(now);
        } else if w.is_due(now) {
            w.measured += took;
            if w.measured >= JUDGE {
                self.judge(way, now);
            }
        }
    }

    /// The usual way may have become much slower: then it is time for another.
    fn look_at_others_sooner(&mut self, now: Instant) {
        let speed = self.all[self.best].speed;
        let (Some(speed), Some(then)) = (speed, self.then) else {
            return;
        };
        if speed > then * 0.6 {
            return;
        }
        self.then = Some(speed);
        for n in (0..self.all.len()).filter(|n| *n != self.best) {
            let w = &mut self.all[n];
            let soon = w.judged.map_or(now, |t| t + SOONEST_AGAIN);
            w.next = w.next.map(|t| t.min(soon));
        }
    }

    fn judge(&mut self, way: usize, now: Instant) {
        let old = self.best;
        let (Some(speed), Some(usual)) = (self.all[way].speed, self.all[old].speed) else {
            return;
        };
        let better = speed >= usual * if way < old { ABOUT_AS_FAST } else { FASTER };
        tracing::debug!(way, speed, old, usual, better, "measured another way");
        if better {
            tracing::info!(from = old, to = way, "transfers go another way now");
            self.best = way;
            self.all.iter_mut().for_each(|w| w.again = AGAIN);
        }
        self.then = Some(if better { speed } else { usual });
        for n in [way, old] {
            let w = &mut self.all[n];
            w.measured = Duration::ZERO;
            w.judged = Some(now);
            if n != self.best {
                w.next = Some(now + w.again);
                w.again = (w.again * 2).min(LONGEST_AGAIN);
            }
        }
    }

    /// Whether there is another way that isn't known to fail.
    fn others(&self, way: usize, now: Instant) -> bool {
        let mut all = self.all.iter().enumerate();
        all.any(|(n, w)| n != way && !w.rests(now))
    }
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
        let asked = Instant::now();
        let (way, part) = self.ways.ask(coming.way, ask).await?;
        if way != coming.way {
            coming = Counted::on(&self.ways, way);
        }
        let warm = self.ways.state().all[way].takes_warm(asked);
        Ok(Measured {
            part,
            coming,
            since: Instant::now() + if warm { Duration::ZERO } else { SETTLE },
            bytes: 0,
            ended: false,
        })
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

/// A part whose speed is measured.
#[derive(Debug)]
pub struct Measured<P> {
    part: P,
    coming: Counted,
    /// Since when `bytes` came. In the future while the connection gets up to speed.
    since: Instant,
    bytes: u64,
    /// It came whole.
    ended: bool,
}

impl<P> Measured<P> {
    /// Tell what came, if that took at least this long.
    fn tell(&mut self, least: Duration) {
        let now = Instant::now();
        let took = now.saturating_duration_since(self.since);
        if took >= least {
            let Counted { ways, way } = &self.coming;
            ways.state().sample(*way, self.bytes, took, now);
            self.since = now;
            self.bytes = 0;
        }
    }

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
        match &next {
            Ok(Some(bytes)) => {
                if Instant::now() >= self.since {
                    self.bytes += bytes.len() as u64;
                }
                self.tell(SAMPLE);
            }
            Ok(None) => self.ended = true,
            Err(_) => {}
        }
        next
    }
}

impl<P> Drop for Measured<P> {
    fn drop(&mut self) {
        self.tell(SHORT_SAMPLE);
        if self.ended {
            let Counted { ways, way } = &self.coming;
            ways.state().all[*way].left.push(Instant::now());
        }
    }
}
