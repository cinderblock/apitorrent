//! Reading a file's bytes while the torrent runs, downloaded or not.
//!
//! A [`FileReader`] asks the torrent for a range of a file, and gets it once every piece of it
//! is here: verified and written. For the pieces that are missing, the picker puts those from
//! the reader's place on before all others, up to the end of its window. Dropping the reader
//! ends that.
//!
//! Every byte comes through the torrent's storage, which knows where each file is: renamed,
//! moved, or in the folder for unfinished files.

use apitorrent_text::{Text, text};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::sync::oneshot;

use super::{ActorMsg, Command, TorrentActor, TorrentHandle};
use crate::layout::Layout;
use crate::picker::{Picker, ReaderKey};

/// How far ahead of its reader a file is fetched: this much, and [`AHEAD_PIECES`] at least.
/// About ten seconds of the highest rates video has (25 Mbit/s), and a minute of common ones.
const AHEAD: u64 = 32 * 1024 * 1024;
const AHEAD_PIECES: u32 = 4;
/// How long a reader waits for a piece before it is asked of a second peer too.
const OVERDUE: Duration = Duration::from_secs(3);

/// Why a range of a file can't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum CantRead {
    /// The torrent's files are being checked: what is here isn't known yet.
    Checking,
    /// Some of it isn't downloaded, and the torrent doesn't run.
    Stopped,
    /// Some of it isn't downloaded, and the torrent waits for free disk space.
    NoSpace,
    /// The file isn't downloaded, because nobody wants it.
    Skipped,
    /// Some of it isn't downloaded, and no peer is connected.
    NoPeers,
    /// Some of it isn't downloaded, and none of the connected peers sends it.
    Stalled,
    /// There is no such range in the torrent.
    OutOfRange,
    /// The torrent stopped with an error, or its files can't be read.
    Failed(Text),
    /// The torrent isn't running here any more: removed, or restarted on other files.
    Gone,
}

impl CantRead {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Checking => text!("the torrent's files are being checked"),
            Self::Stopped => text!("the torrent is stopped"),
            Self::NoSpace => text!("the disk is too full to download more"),
            Self::Skipped => text!("the file is skipped"),
            Self::NoPeers => text!("no peer is connected"),
            Self::Stalled => text!("no connected peer sends this part"),
            Self::OutOfRange => text!("not a part of the file"),
            Self::Failed(why) => why.clone(),
            Self::Gone => text!("the torrent is gone"),
        }
    }
}

apitorrent_text::told!(CantRead);

/// Reads one file of a torrent (see the module docs).
#[derive(Debug)]
pub struct FileReader {
    handle: TorrentHandle,
    file: usize,
    key: ReaderKey,
    /// The torrent holds the other end, and forgets the reader once this one is gone.
    alive: Arc<()>,
}

impl TorrentHandle {
    /// Read file `file`. Nothing is asked for until the reader is.
    pub fn read_file(&self, file: usize) -> FileReader {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        FileReader {
            handle: self.clone(),
            file,
            key: NEXT.fetch_add(1, Ordering::Relaxed),
            alive: Arc::new(()),
        }
    }
}

impl FileReader {
    /// How much is fetched ahead of a reader, in bytes.
    pub const AHEAD: u64 = AHEAD;

    /// Wait until `len` bytes from byte `from` of the file are here, and move on to them: what
    /// `mode` says of what comes after is fetched next. Returns where they are in the torrent's
    /// piece space.
    async fn wait(&self, from: u64, len: u64, mode: Mode) -> Result<u64, CantRead> {
        let (reply, answer) = oneshot::channel();
        let ask = Ask {
            key: self.key,
            alive: Arc::downgrade(&self.alive),
            file: self.file,
            from,
            len,
            mode,
            reply,
        };
        self.handle
            .tx
            .send(ActorMsg::Command(Command::Read(ask)))
            .await
            .map_err(|_| CantRead::Gone)?;
        answer.await.unwrap_or(Err(CantRead::Gone))
    }

    /// `len` bytes from byte `from` of the file, once they are here.
    pub async fn read(&self, from: u64, len: usize) -> Result<Bytes, CantRead> {
        self.take(from, len, Mode::Ahead(u64::MAX)).await
    }

    /// Like [`Self::read`], but nothing from byte `until` of the file on is fetched ahead.
    pub async fn read_until(&self, from: u64, len: usize, until: u64) -> Result<Bytes, CantRead> {
        self.take(from, len, Mode::Ahead(until)).await
    }

    /// Fetch bytes `from` to `until` of the file, for later: this doesn't wait for them.
    pub async fn prepare(&self, from: u64, until: u64) -> Result<(), CantRead> {
        self.wait(from, 1, Mode::Prepare(until)).await.map(|_| ())
    }

    /// `len` bytes from byte `from` of the file, if they are here: [`CantRead::Stopped`] when
    /// not. For a reader that may not make the torrent download.
    pub async fn read_here(&self, from: u64, len: usize) -> Result<Bytes, CantRead> {
        self.take(from, len, Mode::Here).await
    }

    async fn take(&self, from: u64, len: usize, mode: Mode) -> Result<Bytes, CantRead> {
        if len == 0 {
            return Ok(Bytes::new());
        }
        let at = self.wait(from, len as u64, mode).await?;
        let storage = self.handle.storage.clone();
        // Not on the threads that read for peers: a slow disk or many readers would hold up
        // uploads.
        tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u8; len];
            storage.read(at, &mut buf).map(|()| Bytes::from(buf))
        })
        .await
        .map_err(|e| CantRead::Failed(Text::raw(e)))?
        .map_err(|e| CantRead::Failed(text!("the file can't be read"; e)))
    }
}

/// What a reader does about what isn't here.
#[derive(Debug, Clone, Copy)]
enum Mode {
    /// Nothing is fetched or waited for.
    Here,
    /// It is fetched, and then what comes after, up to that byte of the file.
    Ahead(u64),
    /// The same, and it isn't waited for.
    Prepare(u64),
}

/// What a [`FileReader`] asks its torrent for.
#[derive(Debug)]
pub(crate) struct Ask {
    key: ReaderKey,
    alive: Weak<()>,
    file: usize,
    from: u64,
    len: u64,
    mode: Mode,
    reply: oneshot::Sender<Result<u64, CantRead>>,
}

/// A reader the torrent knows of.
#[derive(Debug)]
pub(super) struct Reader {
    key: ReaderKey,
    alive: Weak<()>,
    waiting: Option<Waiting>,
}

impl Reader {
    /// Whether it has what it asked for last.
    pub(super) fn served(&self) -> bool {
        self.waiting.is_none()
    }
}

#[derive(Debug)]
struct Waiting {
    pieces: Range<u32>,
    /// Where the bytes are in piece space.
    at: u64,
    since: Instant,
    /// When something of it last arrived.
    progress: Instant,
    reply: oneshot::Sender<Result<u64, CantRead>>,
}

fn missing(picker: &Picker, pieces: &Range<u32>) -> Option<u32> {
    pieces.clone().find(|&p| !picker.have().get(p))
}

/// The pieces to fetch first for a reader that needs those from `start` on, in a file whose
/// pieces end before `end`.
fn window(layout: &Layout, start: u32, end: u32) -> Range<u32> {
    let pieces = AHEAD.div_ceil(layout.piece_length().max(1));
    let pieces = u32::try_from(pieces).unwrap_or(u32::MAX).max(AHEAD_PIECES);
    start..start.saturating_add(pieces).min(end)
}

impl TorrentActor {
    pub(super) fn on_read(&mut self, ask: Ask) {
        let Some(span) = self.layout.files().get(ask.file) else {
            let _ = ask.reply.send(Err(CantRead::OutOfRange));
            return;
        };
        let end = ask.from.checked_add(ask.len);
        if span.pad || ask.len == 0 || end.is_none_or(|e| e > span.length) {
            let _ = ask.reply.send(Err(CantRead::OutOfRange));
            return;
        }
        let at = span.offset + ask.from;
        let piece = |byte: u64| {
            u32::try_from(byte / self.layout.piece_length()).expect("piece index fits u32")
        };
        let pieces = piece(at)..piece(at + ask.len - 1) + 1;
        let until = match ask.mode {
            Mode::Here => None,
            Mode::Ahead(until) | Mode::Prepare(until) => Some(until),
        };
        let ahead = until.map(|until| {
            let until = until.clamp(ask.from + ask.len, span.length);
            let end = piece(span.offset + until - 1) + 1;
            window(&self.layout, pieces.start, end)
        });
        self.forget_readers();
        let Some(picker) = self.picker.as_mut() else {
            let why = match &self.error {
                Some(e) => CantRead::Failed(e.clone()),
                None => CantRead::Checking,
            };
            let _ = ask.reply.send(Err(why));
            return;
        };
        // With nothing ahead to fetch, the picker needn't know of it.
        let ahead = ahead.filter(|a| missing(picker, a).is_some());
        let moved = picker.set_reader(ask.key, ahead);
        let here = missing(picker, &pieces).is_none();
        if !here && until.is_none() {
            let _ = ask.reply.send(Err(CantRead::Stopped));
            return;
        }
        let i = self.readers.iter().position(|r| r.key == ask.key);
        let i = i.unwrap_or_else(|| {
            self.readers.push(Reader {
                key: ask.key,
                alive: ask.alive,
                waiting: None,
            });
            self.readers.len() - 1
        });
        if here || matches!(ask.mode, Mode::Prepare(_)) {
            self.readers[i].waiting = None;
            let _ = ask.reply.send(Ok(at));
        } else {
            let now = Instant::now();
            self.readers[i].waiting = Some(Waiting {
                pieces,
                at,
                since: now,
                progress: now,
                reply: ask.reply,
            });
            // It may be plain already that it can't come.
            self.answer_readers();
        }
        if moved {
            self.fill_all();
        }
    }

    /// Something of `piece` arrived.
    pub(super) fn readers_progress(&mut self, piece: u32) {
        let waiting = self.readers.iter_mut().filter_map(|r| r.waiting.as_mut());
        for w in waiting.filter(|w| w.pieces.contains(&piece)) {
            w.progress = Instant::now();
        }
    }

    /// Answer the readers whose range is here, or can't come.
    pub(super) fn answer_readers(&mut self) {
        for i in 0..self.readers.len() {
            let Some(w) = &self.readers[i].waiting else {
                continue;
            };
            let Some(answer) = self.reader_answer(w) else {
                continue;
            };
            let w = self.readers[i].waiting.take().expect("it waits");
            let _ = w.reply.send(answer.map(|()| w.at));
        }
    }

    /// `None` while it is still worth waiting.
    fn reader_answer(&self, w: &Waiting) -> Option<Result<(), CantRead>> {
        if let Some(e) = &self.error {
            return Some(Err(CantRead::Failed(e.clone())));
        }
        let Some(picker) = &self.picker else {
            return Some(Err(CantRead::Checking));
        };
        let Some(next) = missing(picker, &w.pieces) else {
            return Some(Ok(()));
        };
        if w.pieces
            .clone()
            .any(|p| !picker.have().get(p) && picker.priority(p) == 0)
        {
            return Some(Err(CantRead::Skipped));
        }
        if !self.running() {
            return Some(Err(CantRead::Stopped));
        }
        if self.holding {
            return Some(Err(CantRead::NoSpace));
        }
        // A web seed's piece shows up only when it is whole.
        let fetching = self.webseeds.values().any(|s| s.piece == Some(next));
        if fetching || w.progress.elapsed() < self.shared.config.reader_patience {
            return None;
        }
        let connected = self.peers.values().any(|p| p.tx.is_some());
        Some(Err(if connected {
            CantRead::Stalled
        } else {
            CantRead::NoPeers
        }))
    }

    /// Once a tick: forget readers that are gone, give up on what doesn't come, and ask a
    /// second peer for what is late.
    pub(super) fn tick_readers(&mut self) {
        if self.readers.is_empty() {
            return;
        }
        self.forget_readers();
        self.answer_readers();
        if let Some(picker) = self.picker.as_mut() {
            for r in &self.readers {
                if r.waiting
                    .as_ref()
                    .is_some_and(|w| w.since.elapsed() >= OVERDUE)
                {
                    picker.set_overdue(r.key);
                }
            }
        }
    }

    /// Forget the readers that were dropped.
    fn forget_readers(&mut self) {
        let picker = &mut self.picker;
        self.readers.retain(|r| {
            let alive = r.alive.strong_count() > 0;
            if !alive && let Some(picker) = picker {
                picker.set_reader(r.key, None);
            }
            alive
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

    #[test]
    fn the_window_is_32_mib_or_four_pieces() {
        let layout = |piece: u64| {
            let t = TorrentBuilder::new("t", Version::V1)
                .piece_length(piece)
                .file(FileSource::from_bytes(&[], vec![0; 1]))
                .build()
                .unwrap();
            Layout::from_info(&Torrent::from_bytes(&t).unwrap().info)
        };
        let mib = 1024 * 1024;
        assert_eq!(window(&layout(mib), 5, 1000), 5..37);
        assert_eq!(window(&layout(mib), 5, 10), 5..10);
        assert_eq!(window(&layout(16 * mib), 5, 1000), 5..9);
    }
}
