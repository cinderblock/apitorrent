//! Fetches a large file in parts, over as many connections as make it faster.
//!
//! [`run`] asks a [`Source`] for parts and gives what comes to a [`Target`], which says what it
//! needs next. How many connections there are follows from how fast it goes ([`Lanes`]), and
//! changes with it. What is needed first comes first: parts are given out from the front, and a
//! player that jumps gets its part before anything else.
//!
//! This crate knows neither HTTP nor files. A way to the server is a kind of [`Source`], and
//! [`Routes`] is one made of several, of which it takes the fastest.

mod board;
mod lanes;
mod ranges;
mod ways;

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_text::{Text, text};
use bytes::{Bytes, BytesMut};
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::sync::Notify;
use tokio::time::Instant;

use board::Board;
pub use lanes::{Lanes, MOST};
pub use ranges::Ranges;
pub use ways::{Measured, No, Routes, Ways};

/// What is given to the target at once, unless a player waits for less.
const WRITE: usize = 256 * 1024;
/// How often it is looked at how it goes.
const LOOK: Duration = Duration::from_millis(250);
/// How long to wait before another connection is tried after one broke off: twice as long each
/// time,
const PAUSE: Duration = Duration::from_secs(1);
/// up to this.
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Why a part doesn't come, or not all of it.
#[derive(Debug)]
pub enum Trouble<E> {
    /// It may come later.
    Lost(Text),
    /// The server says there are too many connections.
    Busy(Text),
    /// The transfer can't go on.
    End(E),
}

/// Where parts of one file come from.
pub trait Source: Sync {
    type Part: Part;
    /// Why a transfer ends for good.
    type End: Send;

    /// Ask for a part. Dropping it ends it.
    fn open(
        &self,
        part: Range<u64>,
    ) -> impl Future<Output = Result<Self::Part, Trouble<Self::End>>> + Send;

    /// Called a few times a second. `full`: all connections there should be are at work, so the
    /// speed says something about the way.
    fn look(&self, _lanes: &Lanes, _full: bool) -> Look {
        Look::Free
    }
}

/// What a source with several ways makes of the number of connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// It is up to the transfer.
    Free,
    /// Ways are being compared, with this many.
    Keep(usize),
    /// Another way is the usual one now, and did well with this many.
    From(usize),
}

/// A part on its way.
pub trait Part: Send {
    /// The next bytes; `None` at its end. It mustn't wait forever.
    fn next(&mut self) -> impl Future<Output = Result<Option<Bytes>, Text>> + Send;
}

/// Someone who reads the file while it comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reader {
    pub at: u64,
    /// What is at `at` isn't here.
    pub waits: bool,
}

/// Where parts go.
pub trait Target<E>: Sync {
    /// The part that is needed next and isn't in `coming`.
    fn next(&self, coming: &Ranges) -> Option<Range<u64>>;

    /// Take what came for `at`.
    fn take(&self, at: u64, bytes: Bytes) -> impl Future<Output = Result<(), E>> + Send;

    /// Who reads it, the one that waits longest first.
    fn readers(&self) -> Vec<Reader> {
        Vec::new()
    }

    /// Someone began to wait for a part.
    fn wanted(&self) -> impl Future<Output = ()> + Send {
        std::future::pending()
    }

    /// Something else has to go first: end soon.
    fn yields(&self) -> bool {
        false
    }
}

/// Why [`run`] ended before the target had all it needs.
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped<E> {
    /// Nothing comes any more. It may later.
    Lost(Text),
    End(E),
}

struct Shared {
    board: Mutex<Board>,
    /// Bytes that came and were wanted.
    received: AtomicU64,
    /// Some claims were cut.
    cut: Notify,
}

impl Shared {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The connections whose claims were cut may wait for something.
    fn tell(&self, cut: bool) {
        if cut {
            self.cut.notify_waiters();
        }
    }
}

/// Fetch what `to` needs, until it needs nothing more or gives way ([`Target::yields`]). `lanes`
/// is what was learned about the way so far; keep it for the next time.
///
/// It may be dropped at any time. What wasn't given to the target yet is lost then.
pub async fn run<S: Source, T: Target<S::End>>(
    from: &S,
    to: &T,
    lanes: &mut Lanes,
) -> Result<(), Stopped<S::End>> {
    let shared = Shared {
        board: Mutex::default(),
        received: AtomicU64::new(0),
        cut: Notify::new(),
    };
    let mut going = FuturesUnordered::new();
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut speed = Speed::default();
    let mut pause = PAUSE;
    let mut not_before = None;
    loop {
        let now = Instant::now();
        let ends = to.yields();
        if !ends && not_before.is_none_or(|t| t <= now) {
            let mut board = shared.board();
            while board.busy() < lanes.count() {
                let each = speed.of_one();
                let mut next = to.next(&board.coming());
                if next.is_none() && board.split(each, now) {
                    shared.tell(true);
                    next = to.next(&board.coming());
                }
                let Some(gap) = next else { break };
                let (lane, part) = board.claim(gap, each, now);
                going.push(fetch(from, to, &shared, lane, part));
            }
        }
        if going.is_empty() {
            let again = not_before.filter(|t| !ends && *t > now);
            let Some(again) = again.filter(|_| to.next(&Ranges::default()).is_some()) else {
                return Ok(());
            };
            // One broke off, and the others came to their end before it may be tried again.
            tokio::select! {
                () = tokio::time::sleep_until(again) => {}
                () = to.wanted() => {}
            }
            continue;
        }
        tokio::select! {
            Some((lane, ended)) = going.next() => {
                let mut board = shared.board();
                board.done(lane);
                let (left, now) = (board.busy(), Instant::now());
                let why = match ended {
                    Ok(()) => {
                        pause = PAUSE;
                        continue;
                    }
                    Err(Trouble::End(why)) => return Err(Stopped::End(why)),
                    Err(Trouble::Lost(why)) => {
                        lanes.lost(left);
                        why
                    }
                    Err(Trouble::Busy(why)) => {
                        lanes.refused(now, left);
                        why
                    }
                };
                tracing::debug!(%why, left, "a connection of a transfer ended early");
                if left == 0 {
                    // It is up to the caller when to try again.
                    return Err(Stopped::Lost(why));
                }
                not_before = Some(now + pause);
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
            () = to.wanted() => {}
            _ = look.tick() => {
                let received = shared.received.load(Ordering::Relaxed);
                let busy = shared.board().busy();
                match from.look(lanes, busy == lanes.count()) {
                    Look::Free => {
                        lanes.give_back();
                        lanes.look(now, received, busy);
                    }
                    Look::Keep(count) => lanes.lend(count),
                    Look::From(count) => lanes.begin(count),
                }
                speed.look(now, received, busy);
            }
        }
        let now = Instant::now();
        let mut board = shared.board();
        if to.yields() {
            board.stop();
            shared.tell(true);
            continue;
        }
        let readers = to.readers();
        let waiting: Vec<_> = readers.iter().filter(|r| r.waits).copied().collect();
        let free = lanes.count().saturating_sub(board.busy());
        let cut = board.give_up_stalled(now) | board.make_way(&waiting, &readers, free, now);
        shared.tell(cut);
    }
}

/// Fetch one part, or as much of it as is still wanted.
async fn fetch<S: Source, T: Target<S::End>>(
    from: &S,
    to: &T,
    shared: &Shared,
    lane: u64,
    part: Range<u64>,
) -> (u64, Result<(), Trouble<S::End>>) {
    let work = async {
        let (mut at, end) = (part.start, part.end);
        let Some(answer) = wanted(shared, lane, from.open(part)).await else {
            return Ok(());
        };
        let mut answer = answer?;
        let mut buffer = BytesMut::new();
        loop {
            let (mut over, mut lost) = (false, None);
            match wanted(shared, lane, answer.next()).await {
                None => over = true,
                Some(Ok(Some(chunk))) => {
                    let (n, last) = shared.board().came(lane, chunk.len(), Instant::now());
                    shared.received.fetch_add(n as u64, Ordering::Relaxed);
                    buffer.extend_from_slice(&chunk[..n]);
                    over = last;
                }
                Some(Ok(None)) => lost = Some(text!("it ended early")),
                Some(Err(why)) => lost = Some(why),
            }
            let now = over || lost.is_some() || buffer.len() >= WRITE;
            if !buffer.is_empty() && (now || to.readers().iter().any(|r| r.waits)) {
                let bytes = buffer.split().freeze();
                let n = bytes.len() as u64;
                shared.board().writes(lane);
                to.take(at, bytes).await.map_err(Trouble::End)?;
                shared.board().wrote(lane, n, Instant::now());
                at += n;
            }
            if over {
                // Only an answer that was read to its end leaves its connection to the next.
                if at == end {
                    let _ = tokio::time::timeout(LOOK, answer.next()).await;
                }
                return Ok(());
            }
            if let Some(why) = lost {
                return Err(Trouble::Lost(why));
            }
        }
    };
    (lane, work.await)
}

/// What `work` gives; `None` once nothing more is wanted of this connection.
async fn wanted<T>(shared: &Shared, lane: u64, work: impl Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    loop {
        // Before the look, so that no cut is missed.
        let mut cut = std::pin::pin!(shared.cut.notified());
        cut.as_mut().enable();
        if shared.board().over(lane) {
            return None;
        }
        tokio::select! {
            biased;
            out = &mut work => return Some(out),
            () = cut => {}
        }
    }
}

/// How fast it goes, over the last few seconds.
#[derive(Debug, Default)]
struct Speed {
    since: Option<(Instant, u64)>,
    /// Bytes a second of one connection.
    each: Option<f64>,
}

impl Speed {
    fn look(&mut self, now: Instant, received: u64, busy: usize) {
        let Some((since, before)) = self.since else {
            self.since = Some((now, received));
            return;
        };
        let took = now.saturating_duration_since(since);
        if took < Duration::from_secs(1) || busy == 0 {
            return;
        }
        self.since = Some((now, received));
        #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
        let each = (received - before) as f64 / took.as_secs_f64() / busy as f64;
        self.each = Some(self.each.map_or(each, |old| f64::midpoint(old, each)));
    }

    fn of_one(&self) -> Option<f64> {
        self.each
    }
}

#[cfg(test)]
mod tests;
