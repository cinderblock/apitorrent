//! Getting a kept file from its server: one request at a time, for the part needed next.

use apitorrent_text::{Text, text};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_client::Answer;
use bytes::{Bytes, BytesMut};

use super::film::Film;
use super::{Cache, blocking};
use crate::media::MediaError;

/// What is written at once, unless a player waits for less.
const WRITE: usize = 256 * 1024;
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

/// Why a request ended early.
#[derive(Debug)]
enum End {
    /// It may go on later.
    Lost(Text),
    /// The server says it has no such file.
    Missing,
    /// It isn't the file it was.
    Other,
    Disk(Text),
}

impl From<MediaError> for End {
    fn from(e: MediaError) -> Self {
        match e {
            MediaError::NotFound => Self::Missing,
            e => Self::Lost(Text::from(e)),
        }
    }
}

/// Fetch what is needed of a film until nothing is.
pub(super) async fn run(cache: Arc<Cache>, film: Arc<Film>) {
    let mut pause = PAUSE;
    loop {
        let goal = {
            let mut s = film.state();
            let goal = s.goal(film.size);
            // Under the same lock, so whoever needs more from here on starts another task.
            s.fetching = goal.is_some();
            goal
        };
        let Some(goal) = goal else {
            return;
        };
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
        let ended = part(&cache, &film, goal).await;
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
            Err(End::Lost(why)) => {
                tracing::debug!(film = %film.id, %why, "a film to keep has to wait");
            }
            Err(End::Missing) => {
                if film.missing() {
                    return cache.forget(&film).await;
                }
            }
            Err(End::Other) => return cache.forget(&film).await,
            Err(End::Disk(why)) => return cache.failed(&film, why).await,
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

/// Fetch a part, or as much of it as comes before another is needed more.
async fn part(cache: &Cache, film: &Arc<Film>, goal: Range<u64>) -> Result<(), End> {
    let mut answer = ask(film, goal.clone()).await?;
    let mut at = goal.start;
    let mut unsaved = 0;
    let mut buffer = BytesMut::new();
    while at < goal.end {
        let next = tokio::time::timeout(SILENT, answer.chunk()).await;
        let (chunk, lost) = match next {
            Ok(Ok(Some(chunk))) => (chunk, None),
            Ok(Ok(None)) => (Bytes::new(), Some(text!("it ended early"))),
            Ok(Err(e)) => (Bytes::new(), Some(Text::from(e))),
            Err(_) => (Bytes::new(), Some(text!("nothing came for a while"))),
        };
        let room = goal.end - at - buffer.len() as u64;
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        buffer.extend_from_slice(&chunk[..chunk.len().min(room)]);
        let full = buffer.len() >= WRITE || at + buffer.len() as u64 == goal.end;
        if !buffer.is_empty() && (full || lost.is_some() || film.state().waits()) {
            let bytes = buffer.split().freeze();
            let length = bytes.len() as u64;
            let writing = film.clone();
            blocking(move || {
                let file = writing.open()?;
                apitorrent_engine::storage::write_all_at(&file, &bytes, at)
            })
            .await
            .map_err(|e| End::Disk(Text::from(e)))?;
            film.add(at..at + length);
            at += length;
            unsaved += length;
            if unsaved >= SAVE_EVERY {
                unsaved = 0;
                cache.save(film).await;
            }
            if film.state().turns(at, at - goal.start)
                || (!film.matters() && cache.others_matter(film))
            {
                return Ok(());
            }
        }
        if let Some(why) = lost {
            return Err(End::Lost(why));
        }
    }
    film.server.works();
    Ok(())
}

/// Ask for a part, and check that it is what comes.
async fn ask(film: &Film, part: Range<u64>) -> Result<Answer, End> {
    let range = format!("bytes={}-{}", part.start, part.end - 1);
    let answer = film.server.content(&film.there, Some(&range), None).await?;
    let number = |name| answer.header(name).and_then(|v| v.parse::<u64>().ok());
    let right = match answer.status() {
        206 => answer
            .header("content-range")
            .and_then(placed)
            .is_some_and(|(from, size)| from == part.start && size == film.size),
        200 => part.start == 0 && number("content-length") == Some(film.size),
        _ => false,
    };
    if right { Ok(answer) } else { Err(End::Other) }
}

/// Where a part starts, and how long the whole is: `bytes 5-9/20`.
fn placed(range: &str) -> Option<(u64, u64)> {
    let (part, size) = range.strip_prefix("bytes ")?.split_once('/')?;
    let (from, _) = part.split_once('-')?;
    Some((from.parse().ok()?, size.parse().ok()?))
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
                answer: ask(film, at..film.size).await.map_err(|e| match e {
                    End::Lost(why) | End::Disk(why) => MediaError::Unreachable(why),
                    End::Missing | End::Other => MediaError::NotFound,
                })?,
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
