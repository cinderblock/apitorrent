//! Getting a kept file from its server, over as many connections as help
//! ([`apitorrent_transfer`]): what a player needs first, then the rest.

use apitorrent_text::{Text, text};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use apitorrent_client::Answer;
use apitorrent_transfer::{Lanes, Part, Ranges, Reader, Routes, Source, Stopped, Target, Trouble};
use bytes::Bytes;

use super::film::Film;
use super::{Cache, blocking};
use crate::MediaError;
use crate::servers::{Addresses, Sent, answered};

/// A server that sends nothing for this long is asked again.
const SILENT: Duration = Duration::from_mins(1);
/// How long to wait before asking again after a failure: twice as long each time,
const PAUSE: Duration = Duration::from_secs(1);
/// up to this while someone plays the film,
const PLAYING_PAUSE: Duration = Duration::from_secs(15);
/// and up to this while nobody does.
const LONGEST_PAUSE: Duration = Duration::from_mins(1);
/// How long a film nobody plays waits before it looks whether it is its turn.
const TURN: Duration = Duration::from_secs(5);
/// What is here is written down after this much more of it.
const SAVE_EVERY: u64 = 256 * 1024 * 1024;

/// Why a film can't be fetched any more.
#[derive(Debug)]
pub(super) enum End {
    /// The server answered with this status, and not with the file.
    Said(u16),
    /// It isn't the file it was.
    Other,
    Disk(Text),
}

/// Fetch what is needed of a film until nothing is.
pub(super) async fn run(cache: Arc<Cache>, film: Arc<Film>) {
    let mut pause = PAUSE;
    let mut lanes = Lanes::default();
    let to = Here {
        cache: &cache,
        film: &film,
        unsaved: AtomicU64::new(0),
    };
    loop {
        let more = {
            let mut s = film.state();
            // Under the same lock, so whoever needs more from here on starts another task.
            s.fetching = s.goal(film.size, &Ranges::default()).is_some();
            s.fetching
        };
        if !more {
            return;
        }
        // Those that nobody plays come one at a time, and only while nobody waits for another.
        let turn = if film.matters() {
            None
        } else {
            let turn = cache.background.try_lock().ok();
            if turn.is_none() || cache.others_matter(&film) {
                drop(turn);
                rest(&film, TURN).await;
                continue;
            }
            turn
        };
        let before = film.state().have.total();
        let from = there(&film);
        let ended = apitorrent_transfer::run(&from, &to, &mut lanes).await;
        drop(turn);
        if film.state().have.total() > before {
            pause = PAUSE;
        }
        match ended {
            Ok(()) => {
                if film.complete() {
                    cache.finished(&film).await;
                }
                continue;
            }
            Err(Stopped::Lost(why)) => {
                tracing::debug!(film = %film.id, %why, "a film to keep has to wait");
                // Not one of its addresses works. That it can't be asked over UDP says nothing.
                let over_tcp = |s: &&There<'_>| !s.addresses.is_udp(s.way);
                let mut over_tcp = from.sources.iter().filter(over_tcp).peekable();
                let unasked = |s: &There<'_>| s.unasked.load(Ordering::Relaxed);
                if over_tcp.peek().is_some() && over_tcp.all(unasked) {
                    film.server.lost(&MediaError::Unreachable(why));
                }
            }
            Err(Stopped::End(End::Said(status))) => {
                let gone = matches!(film.server.sends(status), Err(MediaError::NotFound));
                if gone && film.missing() {
                    return cache.forget(&film).await;
                }
            }
            Err(Stopped::End(End::Other)) => return cache.forget(&film).await,
            Err(Stopped::End(End::Disk(why))) => return cache.failed(&film, why).await,
        }
        rest(&film, pause).await;
        let most = if film.matters() {
            PLAYING_PAUSE
        } else {
            LONGEST_PAUSE
        };
        pause = (pause * 2).min(most);
    }
}

/// Wait, but not much longer once a player needs something.
async fn rest(film: &Film, time: Duration) {
    if tokio::time::timeout(time, film.wanted.notified())
        .await
        .is_ok()
    {
        tokio::time::sleep(PAUSE.min(time)).await;
    }
}

/// A film's server, all the ways to it.
fn there(film: &Film) -> Routes<There<'_>> {
    let addresses = film.server.addresses();
    let there = |way| There {
        film,
        addresses: addresses.clone(),
        way,
        unasked: AtomicBool::new(false),
    };
    Routes {
        ways: addresses.ways.clone(),
        sources: (0..addresses.ways.count()).map(there).collect(),
    }
}

/// A film's server, one of the ways to it.
struct There<'a> {
    film: &'a Film,
    addresses: Arc<Addresses>,
    way: usize,
    /// It couldn't even be asked the last time.
    unasked: AtomicBool,
}

impl Source for There<'_> {
    type Part = Coming;
    type End = End;

    async fn open(&self, part: Range<u64>) -> Result<Coming, Trouble<End>> {
        let range = in_words(&part);
        let lost = |e: MediaError| Trouble::Lost(Text::from(e));
        self.film.server.is_here().map_err(lost)?;
        let asked = self
            .addresses
            .ask_content(self.way, &self.film.there, Some(&range));
        let asked = asked.await;
        let unasked = matches!(asked, Err(MediaError::Unreachable(_)));
        self.unasked.store(unasked, Ordering::Relaxed);
        let answer = asked.map_err(lost)?;
        let header = |name: &str| answer.header(name).map(str::to_owned);
        check(self.film, &part, answer.status(), header)?;
        Ok(Coming(answer))
    }
}

/// A part of a film, on its way.
struct Coming(Sent);

impl Part for Coming {
    async fn next(&mut self) -> Result<Option<Bytes>, Text> {
        match tokio::time::timeout(SILENT, self.0.chunk()).await {
            Ok(next) => next,
            Err(_) => Err(text!("nothing came for a while")),
        }
    }
}

/// The copy of a film.
struct Here<'a> {
    cache: &'a Cache,
    film: &'a Arc<Film>,
    /// How much came since it was last written down what is here.
    unsaved: AtomicU64,
}

impl Target<End> for Here<'_> {
    fn next(&self, coming: &Ranges) -> Option<Range<u64>> {
        self.film.state().goal(self.film.size, coming)
    }

    async fn take(&self, at: u64, bytes: Bytes) -> Result<(), End> {
        let length = bytes.len() as u64;
        let film = self.film.clone();
        blocking(move || {
            let file = film.open()?;
            apitorrent_disk::write_all_at(&file, &bytes, at)
        })
        .await
        .map_err(|e| End::Disk(Text::from(e)))?;
        self.film.add(at..at + length);
        if self.unsaved.fetch_add(length, Ordering::Relaxed) + length >= SAVE_EVERY {
            self.unsaved.store(0, Ordering::Relaxed);
            self.cache.save(self.film).await;
        }
        Ok(())
    }

    fn readers(&self) -> Vec<Reader> {
        self.film.state().reading()
    }

    fn wanted(&self) -> impl Future<Output = ()> + Send {
        self.film.wanted.notified()
    }

    fn yields(&self) -> bool {
        !self.film.matters() && self.cache.others_matter(self.film)
    }
}

/// As a request asks for it.
fn in_words(part: &Range<u64>) -> String {
    format!("bytes={}-{}", part.start, part.end - 1)
}

/// Whether what comes is the part that was asked for.
fn check(
    film: &Film,
    part: &Range<u64>,
    status: u16,
    header: impl Fn(&str) -> Option<String>,
) -> Result<(), Trouble<End>> {
    match status {
        200 | 206 | 416 => film.server.works(),
        // Whoever said it may not be the server.
        400 | 401 | 403 | 404 => return Err(Trouble::End(End::Said(status))),
        429 | 503 => return Err(Trouble::Busy(Text::from(answered(status)))),
        _ => return Err(Trouble::Lost(Text::from(answered(status)))),
    }
    let number = |name| header(name).and_then(|v| v.parse::<u64>().ok());
    let right = match status {
        206 => header("content-range")
            .and_then(|r| placed(&r))
            .is_some_and(|(from, size)| from == part.start && size == film.size),
        200 => part.start == 0 && number("content-length") == Some(film.size),
        _ => false,
    };
    if right {
        Ok(())
    } else {
        Err(Trouble::End(End::Other))
    }
}

/// Where a part starts, and how long the whole is: `bytes 5-9/20`.
fn placed(range: &str) -> Option<(u64, u64)> {
    let (part, size) = range.strip_prefix("bytes ")?.split_once('/')?;
    let (from, _) = part.split_once('-')?;
    Some((from.parse().ok()?, size.parse().ok()?))
}

/// All that comes from `at` on.
async fn rest_from(film: &Film, at: u64) -> Result<Answer, MediaError> {
    let part = at..film.size;
    let range = in_words(&part);
    let asked = film.server.ask_content(&film.there, Some(&range), None);
    let answer = asked.await.inspect_err(|e| film.server.lost(e))?;
    film.server.sends(answer.status())?;
    let header = |name: &str| answer.header(name).map(str::to_owned);
    check(film, &part, answer.status(), header).map_err(|e| match e {
        Trouble::Lost(why) | Trouble::Busy(why) => MediaError::Unreachable(why),
        Trouble::End(_) => MediaError::NotFound,
    })?;
    Ok(answer)
}

/// A file passed on from its server, for a player that already gets it when it can't be kept
/// any longer.
pub(super) struct Direct {
    answer: Answer,
    at: u64,
    left: Bytes,
}

impl Direct {
    /// The next bytes from `at` on; `None` when the server sends no more.
    pub async fn read(
        from: &mut Option<Self>,
        film: &Film,
        at: u64,
        most: usize,
    ) -> Result<Option<Bytes>, MediaError> {
        let going = from.take().filter(|d| d.at == at);
        let mut d = match going {
            Some(d) => d,
            None => Self {
                answer: rest_from(film, at).await?,
                at,
                left: Bytes::new(),
            },
        };
        while d.left.is_empty() {
            let next = tokio::time::timeout(SILENT, d.answer.chunk()).await;
            let lost = |why: Text| MediaError::Unreachable(why);
            let next = next
                .map_err(|_| lost(text!("nothing came for a while")))?
                .map_err(|e| lost(Text::from(e)))?;
            match next {
                Some(bytes) => d.left = bytes,
                None => return Ok(None),
            }
        }
        let bytes = d.left.split_to(d.left.len().min(most));
        d.at += bytes.len() as u64;
        *from = Some(d);
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_part_is() {
        assert_eq!(placed("bytes 5-9/20"), Some((5, 20)));
        for bad in ["bytes */20", "bytes 5-9/*", "5-9/20", "bytes 5/20"] {
            assert_eq!(placed(bad), None, "{bad}");
        }
    }
}
