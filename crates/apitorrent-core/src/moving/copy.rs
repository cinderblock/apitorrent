//! Copying one torrent's pieces from another machine to here.
//!
//! What is fetched is checked against the torrent's hashes before it is written, so what is
//! here is always right, and what was copied before is found by checking it. Pieces the
//! client there doesn't have aren't fetched. Nothing is written there.
//!
//! Until the torrent starts here, its files are in a folder of their own, named after their
//! places in the torrent: names there can still change.

use apitorrent_text::{Text, text};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::filepool::FilePool;
use apitorrent_engine::foreign_parts::ForeignParts;
use apitorrent_engine::layout::{Layout, Segment};
use apitorrent_engine::storage::{FileStorage, Placement, Storage as _, StoragePaths};
use apitorrent_engine::verify::{PieceHashes, Verdict};
use apitorrent_import::machine::{Contents, Machine, MachineError};
use apitorrent_metainfo::Torrent;
use futures_util::stream::{self, StreamExt as _, TryStreamExt as _};
use tokio::io::AsyncReadExt as _;

/// Fetched in one go, and how many of those at once.
const RUN: u64 = 8 << 20;
const RUNS: usize = 4;
/// Files of up to this much are fetched whole, this many at once: opening a file costs a
/// round trip.
const SMALL: usize = 256 << 10;
const FILES: usize = 24;
/// How often a piece is fetched before it counts as damaged there.
const TRIES: u32 = 3;

/// Why copying stopped.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub(crate) enum CopyError {
    Stopped,
    /// The connection broke: go on with a new one.
    Lost(MachineError),
    Here(io::Error),
}

impl CopyError {
    /// What to tell a person.
    pub(crate) fn text(&self) -> Text {
        match self {
            Self::Stopped => text!("stopped"),
            Self::Lost(e) => e.text(),
            Self::Here(why) => text!("couldn't write it here"; why),
        }
    }
}

apitorrent_text::told!(CopyError);

/// Where a torrent's data is on the other machine.
#[derive(Debug)]
pub(crate) struct Theirs {
    pub machine: Arc<dyn Machine>,
    /// Each file's path; `None` for one that isn't there.
    pub files: Vec<Option<String>>,
    /// Copies of the part stores its client may keep for it.
    pub parts: Vec<ForeignParts>,
}

/// A torrent's data here, while it isn't all here yet.
#[derive(Debug)]
pub(crate) struct Ours {
    layout: Layout,
    hashes: PieceHashes,
    storage: FileStorage,
    placements: Vec<Placement>,
}

/// What a run got: the pieces that were wrong or couldn't be read.
type Failed = Vec<u32>;

impl Ours {
    /// In `folder`, each file named after its place in the torrent.
    pub(crate) fn in_folder(torrent: &Torrent, folder: &Path, placements: Vec<Placement>) -> Self {
        let names: Vec<Vec<String>> = (0..torrent.info.files.len())
            .map(|i| vec![i.to_string()])
            .collect();
        Self::at(torrent, folder, &names, folder, placements)
    }

    /// With the files named `names` in `save`, and the rest in `folder`.
    pub(crate) fn at(
        torrent: &Torrent,
        save: &Path,
        names: &[Vec<String>],
        folder: &Path,
        placements: Vec<Placement>,
    ) -> Self {
        let layout = Layout::from_info(&torrent.info);
        let paths = StoragePaths {
            save: save.to_path_buf(),
            held: folder.join("held"),
            parts: folder.join("parts"),
        };
        Self {
            hashes: PieceHashes::new(torrent),
            storage: FileStorage::new(
                &paths,
                layout.clone(),
                names,
                Some(&placements),
                Arc::new(FilePool::new(32)),
            ),
            layout,
            placements,
        }
    }

    #[cfg(test)]
    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    fn valid(&self, piece: u32, data: &[u8]) -> bool {
        self.hashes
            .verify(piece, data)
            .inspect_err(|e| tracing::error!(piece, error = %e, "could not check a piece"))
            .is_ok_and(|v| v == Verdict::Valid)
    }

    /// Which of `pieces` are here, by checking them. Reads the disk.
    pub(crate) fn check(
        &self,
        pieces: &Bitfield,
        stop: &AtomicBool,
    ) -> Result<Bitfield, CopyError> {
        let mut good = Bitfield::new(pieces.len());
        let mut buf = Vec::new();
        for piece in pieces.iter_ones() {
            if stop.load(Ordering::Relaxed) {
                return Err(CopyError::Stopped);
            }
            buf.resize(self.layout.piece_size(piece) as usize, 0);
            match self.storage.read(self.layout.piece_offset(piece), &mut buf) {
                Ok(()) if self.valid(piece, &buf) => {
                    good.set(piece);
                }
                Ok(()) => {}
                Err(e) if missing(&e) => {}
                Err(e) => return Err(CopyError::Here(e)),
            }
        }
        Ok(good)
    }

    /// Everything written is on the disk, and the files without a byte are there too.
    pub(crate) fn finish(&self) -> io::Result<()> {
        self.storage.create_empty_files()?;
        self.storage.sync()
    }

    /// Close the files, for them to be moved.
    pub(crate) fn close(&self) {
        self.storage.close_all();
    }

    /// Whether a piece has bytes of a file that isn't kept as one.
    fn is_shared(&self, piece: u32) -> bool {
        self.segments(piece)
            .iter()
            .any(|s| !s.pad && self.placements[s.file] == Placement::Parts)
    }

    fn segments(&self, piece: u32) -> Vec<Segment> {
        let size = self.layout.piece_size(piece) as usize;
        self.layout.segments(self.layout.piece_offset(piece), size)
    }

    /// `pieces` in runs of neighbours that are fetched in one go. A shared one goes alone.
    fn runs(&self, pieces: &Bitfield) -> Vec<Range<u32>> {
        let most = u32::try_from(RUN / self.layout.piece_length().max(1))
            .unwrap_or(u32::MAX)
            .max(1);
        let mut out: Vec<Range<u32>> = Vec::new();
        let mut alone = true;
        for piece in pieces.iter_ones() {
            let shared = self.is_shared(piece);
            match out.last_mut() {
                Some(r) if !alone && !shared && r.end == piece && r.len() < most as usize => {
                    r.end += 1;
                }
                _ => out.push(piece..piece + 1),
            }
            alone = shared;
        }
        out
    }
}

fn missing(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
    )
}

/// Fetch `pieces`, each up to `tries` times, adding those that are right to `have`. `copied`
/// hears of the bytes as they are written.
///
/// Returns the pieces that are damaged there, or can't be read.
pub(crate) async fn fetch(
    ours: &Arc<Ours>,
    theirs: &Theirs,
    pieces: &Bitfield,
    have: &Mutex<Bitfield>,
    tries: u32,
    stop: &AtomicBool,
    copied: &(dyn Fn(u64) + Sync),
) -> Result<Vec<u32>, CopyError> {
    let mut wanted = Bitfield::new(pieces.len());
    {
        let have = have.lock().expect("pieces lock poisoned");
        for p in pieces.iter_ones().filter(|&p| !have.get(p)) {
            wanted.set(p);
        }
    }
    let mut failed = Vec::new();
    for _ in 0..tries {
        failed = stream::iter(ours.runs(&wanted))
            .map(|run| fetch_run(ours, theirs, run, have, stop, copied))
            .buffer_unordered(RUNS)
            .try_fold(Vec::new(), |mut all, some| async {
                all.extend(some);
                Ok(all)
            })
            .await?;
        if failed.is_empty() {
            break;
        }
        wanted = Bitfield::new(pieces.len());
        for &p in &failed {
            wanted.set(p);
        }
    }
    failed.sort_unstable();
    Ok(failed)
}

/// As [`fetch`], as often as makes sense for pieces the client says it has.
pub(crate) async fn fetch_all(
    ours: &Arc<Ours>,
    theirs: &Theirs,
    pieces: &Bitfield,
    have: &Mutex<Bitfield>,
    stop: &AtomicBool,
    copied: &(dyn Fn(u64) + Sync),
) -> Result<Vec<u32>, CopyError> {
    fetch(ours, theirs, pieces, have, TRIES, stop, copied).await
}

/// One file's share of a run, as it is fetched.
enum Part {
    /// Zeros, that no file holds.
    Pad,
    Whole(Vec<u8>),
    Flowing(Contents),
    /// It isn't there, may not be read, or ended early.
    Broken,
}

impl Part {
    /// The next `buf.len()` bytes, the ones from `at` on. Whether there were that many.
    async fn read(
        &mut self,
        at: usize,
        buf: &mut [u8],
        stop: &AtomicBool,
    ) -> Result<bool, CopyError> {
        match self {
            Self::Pad => buf.fill(0),
            Self::Whole(bytes) => match bytes.get(at..at + buf.len()) {
                Some(b) => buf.copy_from_slice(b),
                None => return Ok(false),
            },
            Self::Flowing(contents) => {
                for some in buf.chunks_mut(SMALL) {
                    if stop.load(Ordering::Relaxed) {
                        return Err(CopyError::Stopped);
                    }
                    match contents.read_exact(some).await {
                        Ok(_) => {}
                        Err(e) => {
                            *self = Self::Broken;
                            return lost(&e).map_or(Ok(false), |e| Err(CopyError::Lost(e)));
                        }
                    }
                }
            }
            Self::Broken => return Ok(false),
        }
        Ok(true)
    }
}

/// The connection's failure behind an error in reading a file, if that is what it was.
fn lost(e: &io::Error) -> Option<MachineError> {
    let e = MachineError::behind(e)?;
    matches!(e, MachineError::Lost(_)).then(|| e.clone())
}

/// Open `len` bytes of a file from `at` on, and fetch them already when they are few.
async fn open(theirs: &Theirs, file: usize, at: u64, len: usize) -> Result<Part, CopyError> {
    let Some(path) = &theirs.files[file] else {
        return Ok(Part::Broken);
    };
    let mut contents = match theirs.machine.read(path, at, Some(len as u64)).await {
        Ok(c) => c,
        Err(e @ MachineError::Lost(_)) => return Err(CopyError::Lost(e)),
        Err(e) => {
            tracing::debug!(%path, error = %e, "couldn't open it there");
            return Ok(Part::Broken);
        }
    };
    if len > SMALL {
        return Ok(Part::Flowing(contents));
    }
    // An unfinished file can end early. What there is of it counts.
    let mut bytes = Vec::with_capacity(len);
    match contents.read_to_end(&mut bytes).await {
        Ok(_) => Ok(Part::Whole(bytes)),
        Err(e) => lost(&e).map_or(Ok(Part::Whole(bytes)), |e| Err(CopyError::Lost(e))),
    }
}

async fn fetch_run(
    ours: &Arc<Ours>,
    theirs: &Theirs,
    run: Range<u32>,
    have: &Mutex<Bitfield>,
    stop: &AtomicBool,
    copied: &(dyn Fn(u64) + Sync),
) -> Result<Failed, CopyError> {
    if stop.load(Ordering::Relaxed) {
        return Err(CopyError::Stopped);
    }
    let layout = &ours.layout;
    if ours.is_shared(run.start) {
        let right = fetch_shared(ours, theirs, run.start).await?;
        if right {
            have.lock().expect("pieces lock poisoned").set(run.start);
            copied(u64::from(layout.piece_size(run.start)));
            return Ok(Vec::new());
        }
        return Ok(run.collect());
    }
    let start = layout.piece_offset(run.start);
    let len: usize = run.clone().map(|p| layout.piece_size(p) as usize).sum();
    // Opened ahead of being read, in the torrent's order.
    let mut parts = stream::iter(layout.segments(start, len))
        .map(|s| async move {
            let part = if s.pad {
                Part::Pad
            } else {
                open(theirs, s.file, s.file_offset, s.len).await?
            };
            Ok::<_, CopyError>((s, part))
        })
        .buffered(FILES);
    let mut now: Option<(Segment, Part)> = None;
    let mut failed = Vec::new();
    for piece in run {
        let size = layout.piece_size(piece) as usize;
        let from = usize::try_from(layout.piece_offset(piece) - start).expect("fits");
        let mut buf = vec![0; size];
        let (mut filled, mut whole) = (0, true);
        while filled < size {
            let at = from + filled;
            let next = match &now {
                Some((s, _)) => s.buf_offset + s.len <= at,
                None => true,
            };
            if next {
                now = Some(parts.try_next().await?.expect("the files cover the pieces"));
            }
            let (s, part) = now.as_mut().expect("set above");
            let within = at - s.buf_offset;
            let some = (s.len - within).min(size - filled);
            whole &= part
                .read(within, &mut buf[filled..filled + some], stop)
                .await?;
            filled += some;
        }
        if whole && write(ours, piece, buf).await? {
            have.lock().expect("pieces lock poisoned").set(piece);
            copied(size as u64);
        } else {
            failed.push(piece);
        }
    }
    Ok(failed)
}

/// Write a piece, if it is right.
async fn write(ours: &Arc<Ours>, piece: u32, data: Vec<u8>) -> Result<bool, CopyError> {
    let ours = ours.clone();
    tokio::task::spawn_blocking(move || {
        if !ours.valid(piece, &data) {
            return Ok(false);
        }
        ours.storage
            .write(ours.layout.piece_offset(piece), &data)
            .map_err(CopyError::Here)?;
        Ok(true)
    })
    .await
    .expect("writing a piece panicked")
}

/// A piece that a skipped file shares with a wanted one: the skipped file's bytes are in the
/// file itself or in the client's part store, and only the hash says in which.
async fn fetch_shared(ours: &Arc<Ours>, theirs: &Theirs, piece: u32) -> Result<bool, CopyError> {
    let mut buf = vec![0; ours.layout.piece_size(piece) as usize];
    let segments = ours.segments(piece);
    let mut skipped = Vec::new();
    let mut in_files = true;
    for s in segments.iter().filter(|s| !s.pad) {
        let to = &mut buf[s.buf_offset..s.buf_offset + s.len];
        let mut part = open(theirs, s.file, s.file_offset, s.len).await?;
        let read = part.read(0, to, &AtomicBool::new(false)).await?;
        if ours.placements[s.file] == Placement::Parts {
            in_files &= read;
            skipped.push((s.buf_offset, s.len));
        } else if !read {
            return Ok(false);
        }
    }
    if in_files && write(ours, piece, buf.clone()).await? {
        return Ok(true);
    }
    for parts in &theirs.parts {
        let Ok(Some(slot)) = parts.slot(piece, &ours.layout) else {
            continue;
        };
        let read = skipped
            .iter()
            .all(|&(at, len)| slot.read(at as u64, &mut buf[at..at + len]).is_ok());
        if read && write(ours, piece, buf.clone()).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Copy the part stores a client may keep in `save`, a folder there, to `folder` here.
pub(crate) async fn fetch_parts(
    machine: &dyn Machine,
    torrent: &Torrent,
    save: &str,
    names: &[Vec<String>],
    folder: &Path,
) -> Result<Vec<ForeignParts>, CopyError> {
    let layout = Layout::from_info(&torrent.info);
    let hashes = torrent.info.info_hashes();
    let own = names.first().filter(|n| n.len() > 1).map(|n| n[0].as_str());
    for name in ForeignParts::names(own, &hashes, &layout) {
        let path = format!("{}/{}", save.trim_end_matches('/'), name.join("/"));
        let mut contents = match machine.read(&path, 0, None).await {
            Ok(c) => c,
            Err(e @ MachineError::Lost(_)) => return Err(CopyError::Lost(e)),
            Err(_) => continue,
        };
        let to: PathBuf = name.iter().fold(folder.to_path_buf(), |p, n| p.join(n));
        let made = async {
            tokio::fs::create_dir_all(to.parent().expect("in a folder")).await?;
            tokio::fs::File::create(&to).await
        };
        let mut file = made.await.map_err(CopyError::Here)?;
        let copied = tokio::io::copy(&mut contents, &mut file).await;
        if let Err(e) = copied {
            return Err(lost(&e).map_or(CopyError::Here(e), CopyError::Lost));
        }
        let flushed = tokio::io::AsyncWriteExt::flush(&mut file).await;
        flushed.map_err(CopyError::Here)?;
    }
    Ok(ForeignParts::of(folder, own, &hashes, &layout))
}

#[cfg(test)]
mod tests;
