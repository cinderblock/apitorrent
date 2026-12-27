//! Saving a file over as many connections as make it faster ([`apitorrent_transfer`]).
//!
//! The file has its full length from the start, with holes where nothing came yet. It fills from
//! the front, so that it can be watched while it comes. Its end comes early: many films have
//! their index there.

use std::ops::Range;
use std::sync::PoisonError;

use apitorrent_transfer::{Part, Source, Target, Trouble as Lost};
use bytes::Bytes;

use super::{
    Answer, Ask, End, Lanes, Links, Mutex, NoAnswer, Problem, Ranges, SILENCE, SYNC_EVERY, Save,
    Saves, Signal, Stopped, Text, Trouble, cant_write, io, may_pass, refusal, refused, strong_tag,
    text, unless_told, watch,
};
use crate::saving::Refusal;
use std::fs::File;
use std::sync::Arc;
use std::time::Instant;

const MIB: u64 = 1 << 20;
/// The end of a file comes after this much of its start,
const HEAD: u64 = 8 * MIB;
/// and is this long.
const TAIL: u64 = 8 * MIB;

/// What became of asking for a file in parts.
pub(super) enum Asked {
    Saved(tokio::fs::File),
    /// The server can't send parts of it, or can't tell whether they are of the same file.
    NoParts(tokio::fs::File),
}

/// Why it doesn't go on.
enum Why {
    End(End),
    /// It isn't the file it was.
    Changed,
}

/// A file on its server.
struct There<'a> {
    links: &'a Links,
    save: &'a Save,
    tag: &'a str,
    total: u64,
    /// The server's last refusal.
    refusal: Mutex<Option<Refusal>>,
}

impl Source for There<'_> {
    type Part = Coming;
    type End = Why;

    async fn open(&self, part: Range<u64>) -> Result<Coming, Lost<Why>> {
        let ask = (self.links.ask)(Ask {
            profile: self.save.profile.clone(),
            path: self.save.path.clone(),
            range: Some(format!("bytes={}-{}", part.start, part.end - 1)),
            tag: Some(self.tag.to_owned()),
        });
        let answer = match tokio::time::timeout(super::ANSWER_WITHIN, ask).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(NoAnswer::Away)) => return Err(Lost::End(Why::End(End::Told(Signal::Away)))),
            Ok(Err(NoAnswer::Removed)) => {
                let why = text!("the connection it came from was removed from the app");
                return Err(Lost::End(Why::End(End::Failed(Problem::new(why)))));
            }
            Ok(Err(NoAnswer::Failed(why))) => return Err(Lost::Lost(why)),
            Err(_) => return Err(Lost::Lost(text!("the server didn't answer"))),
        };
        match answer.status() {
            206 => {
                let is = format!("bytes {}-{}/{}", part.start, part.end - 1, self.total);
                if answer.header("content-range") == Some(&is) {
                    Ok(Coming(answer))
                } else {
                    Err(Lost::End(Why::Changed))
                }
            }
            200 | 416 => Err(Lost::End(Why::Changed)),
            status => {
                let why = refusal(answer).await.map_err(Lost::Lost)?;
                if !may_pass(status) {
                    return Err(Lost::End(Why::End(End::Failed(why.into()))));
                }
                let said = why.message.clone();
                *self.refusal.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
                Err(if matches!(status, 429 | 503) {
                    Lost::Busy(said)
                } else {
                    Lost::Lost(said)
                })
            }
        }
    }
}

/// A part on its way.
struct Coming(Answer);

impl Part for Coming {
    async fn next(&mut self) -> Result<Option<Bytes>, Text> {
        match tokio::time::timeout(SILENCE, self.0.chunk()).await {
            Ok(next) => next,
            Err(_) => Err(text!("the server stopped answering")),
        }
    }
}

/// The file on this computer.
struct Here<'a> {
    saves: &'a Saves,
    save: &'a Save,
    file: Arc<File>,
    total: u64,
    have: Mutex<Ranges>,
    /// When what is here was last made safe.
    synced: Mutex<Instant>,
}

impl Here<'_> {
    fn have(&self) -> Ranges {
        let have = self.have.lock().unwrap_or_else(PoisonError::into_inner);
        have.clone()
    }

    /// Make what is here safe from a crash.
    async fn sync(&self) -> io::Result<()> {
        // What comes meanwhile may not be.
        let have = self.have();
        let file = self.file.clone();
        blocking(move || file.sync_data()).await?;
        self.saves.is_safe(self.save.id, have);
        Ok(())
    }

    fn sync_is_due(&self) -> bool {
        let mut synced = self.synced.lock().unwrap_or_else(PoisonError::into_inner);
        let due = synced.elapsed() >= SYNC_EVERY;
        if due {
            *synced = Instant::now();
        }
        due
    }
}

impl Target<Why> for Here<'_> {
    fn next(&self, coming: &Ranges) -> Option<Range<u64>> {
        let mut all = self.have();
        all.extend(coming);
        next(&all, self.total)
    }

    async fn take(&self, at: u64, bytes: Bytes) -> Result<(), Why> {
        let part = at..at + bytes.len() as u64;
        let failed = |e: io::Error| match cant_write(self.save, &e) {
            Trouble::End(end) => Why::End(end),
            Trouble::Again(_) => unreachable!("a disk isn't asked again"),
        };
        let file = self.file.clone();
        blocking(move || apitorrent_engine::storage::write_all_at(&file, &bytes, at))
            .await
            .map_err(failed)?;
        let here = {
            let mut have = self.have.lock().unwrap_or_else(PoisonError::into_inner);
            have.add(part);
            have.total()
        };
        self.saves.is_at(self.save.id, here);
        if self.sync_is_due() {
            self.sync().await.map_err(failed)?;
            self.saves.changed();
        }
        Ok(())
    }
}

/// The part that is needed next of a file of which `have` is here: its start, then its end, then
/// the rest in order.
fn next(have: &Ranges, total: u64) -> Option<Range<u64>> {
    let gap = have.gap_from(0, total)?;
    if total <= 4 * (HEAD + TAIL) {
        return Some(gap);
    }
    if gap.start < HEAD {
        return Some(gap.start..gap.end.min(HEAD));
    }
    have.gap_from(total - TAIL, total).or(Some(gap))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .expect("writing a file panicked")
}

impl Saves {
    /// Save what is missing of a file, over several connections. `have` is on the disk.
    pub(super) async fn in_parts(
        &self,
        save: &Save,
        have: Ranges,
        out: tokio::fs::File,
        told: &mut watch::Receiver<Signal>,
        lanes: &mut Lanes,
    ) -> Result<Asked, Trouble> {
        let failed = |e: io::Error| cant_write(save, &e);
        let known = save.tag.clone().zip(save.total);
        let (tag, total, have) = match known {
            Some((tag, total)) => (tag, total, have),
            None => match self.look(save, told).await? {
                Some((tag, total)) => (tag, total, Ranges::default()),
                None => return Ok(Asked::NoParts(out)),
            },
        };
        let there = out.metadata().await.map_err(failed)?.len();
        let file = Arc::new(out.into_std().await);
        if have.total() == 0 || there != total {
            let file = file.clone();
            let whole = have.total() == 0;
            blocking(move || {
                if whole {
                    // Whatever was in it.
                    file.set_len(0)?;
                }
                // Its end is written before its middle.
                apitorrent_engine::storage::set_sparse(&file);
                file.set_len(total)
            })
            .await
            .map_err(failed)?;
        }
        self.begins(save.id, &have, Some(total), Some(tag.clone()));

        let from = There {
            links: self.0.links.get().expect("set before any starts"),
            save,
            tag: &tag,
            total,
            refusal: Mutex::default(),
        };
        let to = Here {
            saves: self,
            save,
            file: file.clone(),
            total,
            have: Mutex::new(have),
            synced: Mutex::new(Instant::now()),
        };
        let ended = unless_told(told, apitorrent_transfer::run(&from, &to, lanes)).await;
        // What came is kept, however it ended.
        let synced = to.sync().await;
        match ended {
            Err(signal) => Err(Trouble::End(End::Told(signal))),
            Ok(Ok(())) => {
                synced.map_err(failed)?;
                drop(to);
                let file = Arc::into_inner(file).expect("nothing is written any more");
                Ok(Asked::Saved(tokio::fs::File::from_std(file)))
            }
            Ok(Err(Stopped::Lost(why))) => {
                let refusal = from.refusal.into_inner();
                let refusal = refusal.unwrap_or_else(PoisonError::into_inner);
                // With the server's code for it, if that is why.
                let why = match refusal.filter(|r| r.message == why) {
                    Some(refusal) => refusal.into(),
                    None => Problem::new(why),
                };
                Err(Trouble::Again(why))
            }
            Ok(Err(Stopped::End(Why::End(end)))) => Err(Trouble::End(end)),
            Ok(Err(Stopped::End(Why::Changed))) => {
                self.forget(save.id);
                Err(Trouble::Again(Problem::new(text!(
                    "the file on the server changed"
                ))))
            }
        }
    }

    /// Ask for the first byte: the file's tag and its length, if parts of it can be had.
    async fn look(
        &self,
        save: &Save,
        told: &mut watch::Receiver<Signal>,
    ) -> Result<Option<(String, u64)>, Trouble> {
        let first = Some("bytes=0-0".to_owned());
        let answer = self.ask(save, first, None, told).await?;
        match answer.status() {
            206 => {
                let range = answer.header("content-range").unwrap_or_default();
                let total = range
                    .strip_prefix("bytes 0-0/")
                    .and_then(|n| n.parse().ok());
                Ok(strong_tag(&answer).zip(total))
            }
            // All of it; or it is empty, and has no first byte.
            200 | 416 => Ok(None),
            _ => Err(refused(answer, told).await),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_then_the_end_then_the_rest() {
        let total = 1000 * MIB;
        let mut have = Ranges::default();
        let mut step = |part: Range<u64>| {
            assert_eq!(next(&have, total), Some(part.clone()));
            have.add(part);
        };
        step(0..HEAD);
        step(total - TAIL..total);
        step(HEAD..total - TAIL);
        assert_eq!(next(&have, total), None);
        // A small one just comes.
        assert_eq!(next(&Ranges::default(), 50 * MIB), Some(0..50 * MIB));
        assert_eq!(next(&Ranges::default(), 0), None);
    }
}
