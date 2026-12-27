//! What is in a torrent's files, for downloading and playing them: whole, or while they
//! download.
//!
//! A file is reached by its torrent, in one space, and its number there, never by a path. A
//! space gets what it wanted itself: a file it skipped stays closed to it, even when another
//! space with the same torrent has it.

use apitorrent_text::{Text, text};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

pub use apitorrent_engine::CantRead;
use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::{FileReader, TorrentHandle};
use bytes::Bytes;

use crate::inside::{OpenInside, Which};
use crate::{Core, Entry, Key};

/// How long a reader waits for its torrent to come back after it restarted on moved files, or on
/// another space's (see `Core::move_swarm`).
const RESTART: Duration = Duration::from_secs(10);

/// How long it waits for a torrent that is being checked: one that just started, and knows what
/// it has, looks like that for a moment too.
const START: Duration = Duration::from_secs(1);

/// How often it looks again meanwhile.
const AGAIN: Duration = Duration::from_millis(100);

/// Why a file, or a part of it, can't be had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum ContentError {
    /// No such torrent in the space, or no such file in the torrent.
    NotFound,
    /// A magnet link whose files aren't known yet.
    NoMetadata,
    /// The file on disk is a link to somewhere that isn't the torrent's.
    LeadsOutside,
    /// The archive the file is in needs a password, and none is known.
    PasswordNeeded,
    WrongPassword,
    /// The archive the file is in can't be read.
    Archive(Text),
    /// What is in the archive isn't known yet.
    Reading,
    /// There is no memory left to unpack one more.
    Busy,
    Cant(#[from] CantRead),
}

impl ContentError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotFound => text!("no such file"),
            Self::NoMetadata => text!("the torrent's files aren't known yet"),
            Self::LeadsOutside => {
                text!("the file on disk is a link that leads outside the torrent's folder")
            }
            Self::PasswordNeeded => text!("the archive needs a password"),
            Self::WrongPassword => text!("no password that is known fits the archive"),
            Self::Archive(why) => why.clone(),
            Self::Reading => text!("the archive is still being read"),
            Self::Busy => text!("too many files are being unpacked at once"),
            Self::Cant(e) => e.text(),
        }
    }
}

apitorrent_text::told!(ContentError);

impl ContentError {
    /// What the API calls it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::NoMetadata => "no_metadata",
            Self::LeadsOutside => "file_leads_outside",
            Self::PasswordNeeded => "archive_password_needed",
            Self::WrongPassword => "archive_wrong_password",
            Self::Archive(_) => "archive_failed",
            Self::Reading => "archive_reading",
            Self::Busy => "archive_busy",
            Self::Cant(e) => match e {
                CantRead::Checking => "file_checking",
                CantRead::Stopped => "file_stopped",
                CantRead::NoSpace => "file_no_space",
                CantRead::Skipped => "file_skipped",
                CantRead::NoPeers => "file_no_peers",
                CantRead::Stalled | CantRead::Gone => "file_stalled",
                CantRead::OutOfRange => "bad_range",
                CantRead::Failed(_) => "file_failed",
            },
        }
    }
}

/// A torrent's file, as far as serving it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentFile {
    pub index: usize,
    /// Its path as shown, with the torrent's folder.
    pub path: Vec<String>,
    pub length: u64,
    /// The space wants it, and all of it is here.
    pub finished: bool,
}

/// A torrent's files, for downloading several at once.
#[derive(Debug, Clone)]
pub struct Contents {
    /// The torrent's name as shown.
    pub name: String,
    pub files: Vec<ContentFile>,
}

/// The pieces of a torrent that are here.
pub(crate) struct Have {
    layout: Layout,
    /// How many there are before each piece, and in all.
    before: Vec<u32>,
}

impl Have {
    /// The pieces that a range of a file is in. The range may end behind the file.
    pub(crate) fn pieces(&self, file: usize, start: u64, length: u64) -> Range<u32> {
        let span = &self.layout.files()[file];
        let end = start.saturating_add(length).min(span.length);
        if start >= end {
            return 0..0;
        }
        let piece = |at: u64| {
            let piece = (span.offset + at) / self.layout.piece_length();
            u32::try_from(piece).expect("piece index fits u32")
        };
        piece(start)..piece(end - 1) + 1
    }

    /// Of the pieces that a range of a file is in, how many are here, and how many there are.
    /// The range may end behind the file.
    pub(crate) fn count(&self, file: usize, start: u64, length: u64) -> (u32, u32) {
        let r = self.pieces(file, start, length);
        let before = |piece: u32| self.before[piece as usize];
        (before(r.end) - before(r.start), r.end - r.start)
    }

    /// How long a file is.
    pub(crate) fn length(&self, file: usize) -> u64 {
        self.layout.files()[file].length
    }
}

/// One file, open for reading. What it reads is fetched first; dropping it ends that.
pub struct OpenFile {
    core: Core,
    key: Key,
    index: usize,
    /// The file's name as shown, without its folder.
    pub name: String,
    pub length: u64,
    reader: FileReader,
}

impl std::fmt::Debug for OpenFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenFile")
            .field("key", &self.key)
            .field("index", &self.index)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// A file of a torrent, or one in an archive in it, open for reading.
#[derive(Debug)]
pub enum Open {
    File(Box<OpenFile>),
    Inside(Box<OpenInside>),
}

impl Open {
    /// Its name as shown, without its folder.
    pub fn name(&self) -> &str {
        match self {
            Self::File(f) => &f.name,
            Self::Inside(f) => &f.name,
        }
    }

    pub fn length(&self) -> u64 {
        match self {
            Self::File(f) => f.length,
            Self::Inside(f) => f.length,
        }
    }

    /// Its number in its archive.
    pub fn number(&self) -> Option<usize> {
        match self {
            Self::File(_) => None,
            Self::Inside(f) => Some(f.number()),
        }
    }

    /// See [`OpenFile::read`] and [`OpenInside::read`].
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        match self {
            Self::File(f) => f.read(from, len).await,
            Self::Inside(f) => f.read(from, len).await,
        }
    }
}

/// Where a file is, for a space that may read it.
struct Found {
    handle: TorrentHandle,
    path: Vec<String>,
    length: u64,
    /// The torrent runs for this space: it may be made to download.
    runs: bool,
    /// Its files are being moved, here or in another space.
    moving: bool,
    /// Folders its files may be in.
    folders: Vec<PathBuf>,
}

impl Core {
    /// Open file `index` of a torrent.
    pub async fn open_file(&self, key: &Key, index: usize) -> Result<OpenFile, ContentError> {
        let found = self.find_inside(key, index).await?;
        Ok(OpenFile {
            core: self.clone(),
            key: key.clone(),
            index,
            name: found.path.last().cloned().unwrap_or_default(),
            length: found.length,
            reader: found.handle.read_file(index),
        })
    }

    /// Open file `index` of a torrent, or a file in the archive whose first part that is.
    pub async fn open(
        &self,
        key: &Key,
        index: usize,
        inside: Option<Which<'_>>,
    ) -> Result<Open, ContentError> {
        Ok(match inside {
            None => Open::File(Box::new(self.open_file(key, index).await?)),
            Some(which) => Open::Inside(Box::new(self.open_inside(key, index, which).await?)),
        })
    }

    /// A torrent's files, and which of them are finished.
    pub async fn contents(&self, key: &Key) -> Result<Contents, ContentError> {
        let (torrent, handle, paths, priorities, name) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or_else(|| self.why_missing(key))?;
            (
                e.torrent.clone(),
                e.handle.clone(),
                Self::shown_paths(e).now,
                e.file_priorities.clone(),
                e.name().to_owned(),
            )
        };
        let have = handle.have().await.ok_or(CantRead::Checking)?;
        let layout = Layout::from_info(&torrent.info);
        let files = torrent
            .info
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_pad())
            .map(|(index, f)| ContentFile {
                index,
                path: split(&paths[index]),
                length: f.length,
                finished: wanted(&priorities, index) && is_here(&layout, &have, index),
            })
            .collect();
        Ok(Contents { name, files })
    }

    /// The pieces of a torrent that are here.
    pub(crate) async fn have_of(&self, key: &Key) -> Result<Have, ContentError> {
        let (torrent, handle) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or_else(|| self.why_missing(key))?;
            (e.torrent.clone(), e.handle.clone())
        };
        let have = handle.have().await.ok_or(CantRead::Checking)?;
        let mut before = vec![0];
        let mut n = 0;
        for piece in 0..have.len() {
            n += u32::from(have.get(piece));
            before.push(n);
        }
        Ok(Have {
            layout: Layout::from_info(&torrent.info),
            before,
        })
    }

    /// Whether the space may read file `index` of a torrent.
    pub(crate) fn may_read(&self, key: &Key, index: usize) -> Result<(), ContentError> {
        self.find_file(key, index).map(|_| ())
    }

    /// A file that is in one of the torrent's folders. While it moves there is a moment when the
    /// torrent still has the old place and its folder is the new one, which is waited out.
    async fn find_inside(&self, key: &Key, index: usize) -> Result<Found, ContentError> {
        let since = Instant::now();
        loop {
            let found = self.find_file(key, index)?;
            match stays_inside(&found, index).await {
                Err(ContentError::LeadsOutside) if found.moving && since.elapsed() < RESTART => {}
                other => return other.map(|()| found),
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    fn why_missing(&self, key: &Key) -> ContentError {
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        if pending.contains_key(key) {
            ContentError::NoMetadata
        } else {
            ContentError::NotFound
        }
    }

    fn find_file(&self, key: &Key, index: usize) -> Result<Found, ContentError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let Some(e) = torrents.get(key) else {
            return Err(self.why_missing(key));
        };
        let file = e.torrent.info.files.get(index);
        let file = file.filter(|f| !f.is_pad()).ok_or(ContentError::NotFound)?;
        if !wanted(&e.file_priorities, index) {
            return Err(CantRead::Skipped.into());
        }
        // The files may be those of another space with the same torrent.
        let same = || torrents.iter().filter(|(k, _)| k.id == key.id);
        let mut folders: Vec<PathBuf> = same().flat_map(|(_, e)| own_folders(e, index)).collect();
        folders.extend(self.storage_roots().into_iter().map(|r| r.path.into()));
        Ok(Found {
            handle: e.handle.clone(),
            path: split(&Self::shown_paths(e).now[index]),
            length: file.length,
            runs: !e.paused && !e.queued,
            moving: same().any(|(_, e)| e.moving),
            folders,
        })
    }
}

impl OpenFile {
    /// `len` bytes from byte `from`, once they are here. What isn't yet is fetched, with what
    /// comes after it; a torrent that is stopped in this space only gives what it has.
    ///
    /// Whether the space may still read the file is checked every time.
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        self.read_until(from, len, u64::MAX).await
    }

    /// Like [`Self::read`], but nothing from byte `until` on is fetched ahead.
    pub(crate) async fn read_until(
        &mut self,
        from: u64,
        len: usize,
        until: u64,
    ) -> Result<Bytes, ContentError> {
        let mut since: Option<Instant> = None;
        let mut gone = false;
        loop {
            let found = if since.is_some() {
                let found = self.core.find_inside(&self.key, self.index).await?;
                self.reader = found.handle.read_file(self.index);
                found
            } else {
                self.core.find_file(&self.key, self.index)?
            };
            let answer = if found.runs {
                self.reader.read_until(from, len, until).await
            } else {
                self.reader.read_here(from, len).await
            };
            match answer {
                // Its torrent restarted, on files that were moved or on another space's, and may
                // not know yet what it has.
                Err(why @ (CantRead::Gone | CantRead::Checking)) => {
                    gone |= matches!(why, CantRead::Gone);
                    let most = if gone || found.moving { RESTART } else { START };
                    if since.get_or_insert_with(Instant::now).elapsed() >= most {
                        return Err(why.into());
                    }
                }
                other => return Ok(other?),
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// Have bytes `from` to `until` fetched, without waiting for them. What keeps them from
    /// coming shows when they are read.
    pub(crate) async fn prepare(&mut self, from: u64, until: u64) {
        let runs = self.core.find_file(&self.key, self.index);
        if from < until && runs.is_ok_and(|f| f.runs) {
            let _ = self.reader.prepare(from, until).await;
        }
    }
}

pub(crate) fn wanted(priorities: &[u8], index: usize) -> bool {
    priorities.get(index).is_none_or(|&p| p > 0)
}

pub(crate) fn is_here(layout: &Layout, have: &Bitfield, index: usize) -> bool {
    layout.files()[index].length == 0 || layout.file_pieces(index).all(|p| have.get(p))
}

pub(crate) fn split(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

/// The folders an entry's file may be in: its save path, and where that file was put.
fn own_folders(e: &Entry, index: usize) -> Vec<PathBuf> {
    let mut folders = vec![e.save_path.clone()];
    let placed = [e.files.unfinished_at(index), e.files.moved_to(index)];
    folders.extend(
        placed
            .into_iter()
            .flatten()
            .filter_map(|p| Path::new(p).parent().map(Path::to_path_buf)),
    );
    folders
}

/// Refuse a file that is a link, or lies behind one, to anywhere else than the torrent's
/// folders and the storage roots.
async fn stays_inside(found: &Found, index: usize) -> Result<(), ContentError> {
    let handle = found.handle.clone();
    let folders = found.folders.clone();
    let check = move || {
        // Without a path, its data is in the daemon's own folder.
        let path = handle.file_paths().get(index).cloned().flatten();
        path.is_none_or(|p| inside(&p, &folders))
    };
    if tokio::task::spawn_blocking(check).await.unwrap_or(false) {
        Ok(())
    } else {
        Err(ContentError::LeadsOutside)
    }
}

/// Whether `path`, with every link in it followed, is in one of `folders`. Touches the disk.
fn inside(path: &Path, folders: &[PathBuf]) -> bool {
    let Some(path) = real(path) else {
        return false;
    };
    folders
        .iter()
        .filter_map(|f| real(f))
        .any(|f| path.starts_with(f))
}

/// `path` with every link in it followed. What of it isn't there yet can't be a link, and is
/// kept as it is below the real name of the rest: on Windows and macOS even a plain folder's
/// real name differs from the one it is known by. `None` for a link to nowhere.
fn real(path: &Path) -> Option<PathBuf> {
    let there = path.ancestors().find(|p| p.symlink_metadata().is_ok())?;
    let to_come = path.strip_prefix(there).ok()?;
    // Without the folders before it on disk, there is no telling where a `..` leads.
    let plain = |c| matches!(c, Component::Normal(_));
    if !to_come.components().all(plain) {
        return None;
    }
    Some(there.canonicalize().ok()?.join(to_come))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_stays_in_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (ours, theirs) = (dir.path().join("ours"), dir.path().join("theirs"));
        std::fs::create_dir_all(ours.join("pack")).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(ours.join("pack/a"), "a").unwrap();
        std::fs::write(theirs.join("secret"), "s").unwrap();
        let only = [ours.clone()];
        assert!(inside(&ours.join("pack/a"), &only));
        assert!(inside(&ours.join("pack/not there yet"), &only));
        assert!(!inside(&theirs.join("secret"), &only));
        assert!(!inside(&ours.join("pack/../../theirs/secret"), &only));
        assert!(!inside(&ours.join("not there/../../theirs/secret"), &only));
        assert!(inside(&theirs.join("secret"), &[ours, theirs]));
    }

    /// Such as the one for unfinished files, before the first piece.
    #[test]
    fn a_folder_may_be_yet_to_come() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("unfinished");
        let only = [folder.clone()];
        for _ in 0..2 {
            assert!(inside(&folder.join("pack/a.part"), &only));
            assert!(!inside(&dir.path().join("beside"), &only));
            assert!(!inside(&dir.path().join("unfinished too/a"), &only));
            // And once it is there.
            std::fs::create_dir_all(&folder).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (ours, theirs) = (dir.path().join("ours"), dir.path().join("theirs"));
        std::fs::create_dir_all(ours.join("pack")).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(ours.join("pack/a"), "a").unwrap();
        std::fs::write(theirs.join("secret"), "s").unwrap();
        symlink(theirs.join("secret"), ours.join("file")).unwrap();
        symlink(&theirs, ours.join("folder")).unwrap();
        symlink(ours.join("pack/a"), ours.join("fine")).unwrap();
        symlink(ours.join("nowhere"), ours.join("broken")).unwrap();
        symlink(&ours, dir.path().join("alias")).unwrap();
        let only = [ours.clone()];
        assert!(!inside(&ours.join("file"), &only));
        assert!(!inside(&ours.join("folder/secret"), &only));
        assert!(!inside(&ours.join("folder/new"), &only));
        assert!(!inside(&ours.join("broken"), &only));
        assert!(inside(&ours.join("fine"), &only));
        // The folder itself may be reached through a link.
        let alias = dir.path().join("alias");
        assert!(inside(&alias.join("pack/a"), std::slice::from_ref(&alias)));
        // Also when it isn't there yet.
        let to_come = alias.join("to come");
        assert!(inside(&to_come.join("a"), &[to_come]));
    }
}
