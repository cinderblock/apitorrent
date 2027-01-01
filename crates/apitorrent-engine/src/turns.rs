//! Taking turns at a tracker. A start with thousands of torrents has an announce due for each
//! at the same moment; the tracker gets them a few at a time.
//!
//! - Each tracker has lines of its own, so a slow one holds up nobody else's announces.
//! - Torrents that want peers stand in one line and seeds in another, so a download doesn't
//!   wait for thousands of seeds.
//! - A turn ends with the answer, or after [`TURN`]. A tracker that is down then delays a
//!   torrent's move to its next tracker only a little, however many torrents it has.
//! - A `stopped` doesn't wait. It takes what the same peer still has in line there out of it
//!   ([`Turns::withdraw`]), or the tracker would hear that it is back.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Semaphore;
use url::Url;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_wire::PeerId;

/// Announces under way at once, for each line.
const AT_ONCE: usize = 50;
/// How long an announce without an answer keeps others waiting.
const TURN: Duration = Duration::from_secs(1);

/// The lines at every tracker.
#[derive(Debug, Default)]
pub(crate) struct Turns {
    /// By the tracker, and whether the line is for those that want peers.
    lines: Mutex<HashMap<(String, bool), Arc<Line>>>,
}

#[derive(Debug)]
struct Line {
    turns: Semaphore,
    waiting: Mutex<Waiting>,
}

#[derive(Debug, Default)]
struct Waiting {
    /// Tells apart what one peer has in line for one hash.
    last: u64,
    places: BTreeSet<Ticket>,
}

/// The hash, the peer id, and a number.
type Ticket = ([u8; 20], [u8; 20], u64);

/// A place in line. Dropping it gives it up.
#[derive(Debug)]
pub(crate) struct Place {
    line: Arc<Line>,
    ticket: Ticket,
}

impl Line {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Turns {
    fn lines(&self) -> MutexGuard<'_, HashMap<(String, bool), Arc<Line>>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Get in line at the tracker at `url`.
    pub(crate) fn line_up(
        &self,
        url: &str,
        hash: Sha1Hash,
        peer: PeerId,
        wants_peers: bool,
    ) -> Place {
        let mut lines = self.lines();
        let key = (tracker(url), wants_peers);
        let line = if let Some(line) = lines.get(&key) {
            line.clone()
        } else {
            // Trackers come and go with the torrents. Nobody is in a line that only we have.
            lines.retain(|_, l| Arc::strong_count(l) > 1);
            let line = Arc::new(Line {
                turns: Semaphore::new(AT_ONCE),
                waiting: Mutex::default(),
            });
            lines.insert(key, line.clone());
            line
        };
        drop(lines);
        let mut waiting = line.waiting();
        waiting.last += 1;
        let ticket = (hash.0, peer.0, waiting.last);
        waiting.places.insert(ticket);
        drop(waiting);
        Place { line, ticket }
    }

    /// Take what `peer` still has in line for `hash` at the tracker at `url` out of it.
    pub(crate) fn withdraw(&self, url: &str, hash: Sha1Hash, peer: PeerId) {
        let tracker = tracker(url);
        for wants_peers in [false, true] {
            let line = self.lines().get(&(tracker.clone(), wants_peers)).cloned();
            if let Some(line) = line {
                let mut waiting = line.waiting();
                let theirs = (hash.0, peer.0, 0)..=(hash.0, peer.0, u64::MAX);
                let gone: Vec<Ticket> = waiting.places.range(theirs).copied().collect();
                for ticket in gone {
                    waiting.places.remove(&ticket);
                }
            }
        }
    }
}

impl Place {
    /// Wait for a turn, then do `work`. `None` if it was withdrawn before its turn came. Thousands
    /// may wait, and an announce takes some 15 KB, so there is none until then.
    pub(crate) async fn take<F: Future>(self, work: impl FnOnce() -> F) -> Option<F::Output> {
        let turn = (self.line.turns.acquire().await).expect("a line is never closed");
        if !self.line.waiting().places.remove(&self.ticket) {
            return None;
        }
        let mut work = Box::pin(work());
        if let Ok(done) = tokio::time::timeout(TURN, &mut work).await {
            return Some(done);
        }
        drop(turn);
        Some(work.await)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.line.waiting().places.remove(&self.ticket);
    }
}

/// Which tracker a URL is of: its host and port. The path may be a user's own.
fn tracker(url: &str) -> String {
    let parsed = Url::parse(url).ok();
    let at = parsed.as_ref().and_then(|u| {
        let port = u.port_or_known_default().unwrap_or(0);
        Some(format!("{}:{port}", u.host_str()?.to_ascii_lowercase()))
    });
    // One that can't be read fails as soon as it is announced to.
    at.unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::task::yield_now;
    use tokio::time::Instant;

    use super::*;

    const SLOW: &str = "http://slow.example/0123/announce";
    const OTHER: &str = "http://other.example/announce";
    const PEER: PeerId = PeerId([1; 20]);

    fn hash(n: usize) -> Sha1Hash {
        let mut h = [0; 20];
        h[..8].copy_from_slice(&(n as u64).to_be_bytes());
        Sha1Hash(h)
    }

    /// Put `n` seeds in line whose announces are never answered. Returns how many have gone.
    async fn unanswered(turns: &Turns, n: usize) -> Arc<AtomicUsize> {
        let gone = Arc::new(AtomicUsize::new(0));
        for i in 0..n {
            let place = turns.line_up(SLOW, hash(i), PEER, false);
            let gone = gone.clone();
            tokio::spawn(place.take(async move || {
                gone.fetch_add(1, Ordering::SeqCst);
                pending::<()>().await;
            }));
        }
        settle().await;
        gone
    }

    /// Let every task run as far as it can without time passing.
    async fn settle() {
        for _ in 0..10 {
            yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_few_go_at_a_time_and_one_without_an_answer_ends_its_turn() {
        let turns = Turns::default();
        let gone = unanswered(&turns, 3 * AT_ONCE).await;
        assert_eq!(gone.load(Ordering::SeqCst), AT_ONCE);
        for n in [2, 3] {
            tokio::time::advance(TURN + Duration::from_millis(1)).await;
            settle().await;
            assert_eq!(gone.load(Ordering::SeqCst), n * AT_ONCE);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_lets_the_next_go_at_once() {
        let turns = Turns::default();
        let start = Instant::now();
        let all: Vec<_> = (0..10 * AT_ONCE)
            .map(|i| {
                let place = turns.line_up(SLOW, hash(i), PEER, false);
                tokio::spawn(place.take(|| tokio::time::sleep(Duration::from_millis(10))))
            })
            .collect();
        for one in all {
            assert_eq!(one.await.unwrap(), Some(()));
        }
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test(start_paused = true)]
    async fn downloads_and_other_trackers_dont_wait_for_a_line_of_seeds() {
        let turns = Turns::default();
        unanswered(&turns, 3 * AT_ONCE).await;
        let start = Instant::now();
        for (url, wants_peers) in [(SLOW, true), (OTHER, false)] {
            let place = turns.line_up(url, hash(0), PEER, wants_peers);
            assert_eq!(place.take(async || { 1 }).await, Some(1));
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_withdrawn_never_goes() {
        let turns = Turns::default();
        unanswered(&turns, AT_ONCE).await;
        let ours = turns.line_up(SLOW, hash(1000), PEER, false);
        let theirs = turns.line_up(SLOW, hash(1000), PeerId([2; 20]), false);
        turns.withdraw(SLOW, hash(1000), PEER);
        // It started again since.
        let again = turns.line_up(SLOW, hash(1000), PEER, false);
        assert_eq!(ours.take(async || { 1 }).await, None);
        assert_eq!(theirs.take(async || { 2 }).await, Some(2));
        assert_eq!(again.take(async || { 3 }).await, Some(3));
    }

    #[tokio::test]
    async fn nothing_is_kept_of_an_empty_line() {
        let turns = Turns::default();
        let place = turns.line_up(SLOW, hash(0), PEER, false);
        let line = place.line.clone();
        drop(place);
        assert!(line.waiting().places.is_empty());
        drop(line);
        let _other = turns.line_up(OTHER, hash(0), PEER, false);
        assert_eq!(turns.lines().len(), 1);
    }

    #[test]
    fn a_tracker_is_its_host_and_port() {
        assert_eq!(tracker(SLOW), "slow.example:80");
        assert_eq!(tracker("https://Slow.example/x"), "slow.example:443");
        assert_eq!(tracker("udp://slow.example:6969"), "slow.example:6969");
        assert_eq!(tracker("nonsense"), "nonsense");
    }
}
