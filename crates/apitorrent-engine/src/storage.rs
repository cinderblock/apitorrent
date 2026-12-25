//! Where piece data lives.
//!
//! The engine only ever writes a piece after it has been verified, so a file never holds
//! bytes that failed a hash check. That rule is what makes it safe for several torrents to
//! share one file (see the content library in `docs/architecture.md`).
//!
//! Each file has a [`Placement`]. Wanted files live in the save directory. Unwanted files
//! never do: the bytes of theirs that arrive inside boundary pieces go to the torrent's
//! [part store](crate::parts), and a file the user deselects after it has data moves to
//! the torrent's held area, or is deleted.
//!
//! A file in the save directory can also be relocated to a path of its own (outside the
//! save directory, say, once it is complete). The torrent keeps reading and writing it
//! there.

use apitorrent_text::text;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::fileid;
use crate::filepool::FilePool;
use crate::foreign_parts::ForeignParts;
use crate::layout::{Layout, Segment};
use crate::moves;
use crate::parts::PartFile;
use crate::reserve::{self, Outcome, Reservation};

/// Where one file's bytes live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Placement {
    /// In the save directory: a file the user wants.
    #[default]
    Save,
    /// In the torrent's held area: deselected, but kept, so selecting it again needs no
    /// download.
    Held,
    /// Not a file on disk. Its bytes inside pieces the torrent keeps are in the part store.
    Parts,
}

/// Storage for one torrent's piece space. Implementations must be safe to call from several
/// disk threads at once.
pub trait Storage: Send + Sync + std::fmt::Debug {
    /// Fill `buf` with the bytes at `offset` in piece space. Pad files read as zeros.
    fn read(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;

    /// Write a verified piece.
    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()>;

    /// The current size of each file at its placement, or `None` where it doesn't exist
    /// (always `None` for [`Placement::Parts`]). Used for a quick check of resume data
    /// without hashing.
    fn file_sizes(&self) -> Vec<Option<u64>>;

    /// Each file's placement.
    fn placements(&self) -> Vec<Placement>;

    /// Bytes of heap memory the storage owns: its file table and part store's index.
    fn heap_bytes(&self) -> u64;

    /// Whether the part store holds a slot for `piece`.
    fn in_parts(&self, piece: u32) -> bool;

    /// Put `piece`, which a skipped file shares with a wanted one, in the part store, with
    /// the skipped file's bytes from where another client left them: the file itself, or
    /// that client's own part store. Those are only read. `valid` says whether the piece's
    /// bytes are right; returns whether they were found.
    fn recover_shared(&self, piece: u32, valid: &dyn Fn(&[u8]) -> bool) -> io::Result<bool> {
        let _ = (piece, valid);
        Ok(false)
    }

    /// Move file `file` to a new placement, carrying its data along.
    ///
    /// Moving to [`Placement::Parts`] deletes the file. Beforehand, its bytes within each
    /// piece in `keep` are copied to the part store; pass the boundary pieces the torrent
    /// has and still needs. Moving out of the part store writes the file's bytes from
    /// there back into a file.
    fn set_placement(&self, file: usize, to: Placement, keep: &[u32]) -> io::Result<()>;

    /// Move file `file`, which must be in the save directory, to `to`, and keep using it
    /// there. Nothing may be at `to`. A rename where possible; across volumes a copy,
    /// flushed, then the original deleted. The file is read and written as usual while it
    /// is copied.
    fn relocate(&self, file: usize, to: &Path) -> io::Result<()> {
        let _ = (file, to);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Give file `file` another name: `save` is its path in the save directory (or where it
    /// was relocated) and `held` its path in the held area. The file moves wherever it is
    /// now; nothing may be there.
    fn rename(&self, file: usize, save: &Path, held: &Path) -> io::Result<()> {
        let _ = (file, save, held);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Where file `file` is, or would be, in the held area.
    fn held_path(&self, file: usize) -> Option<PathBuf> {
        let _ = file;
        None
    }

    /// Stop a copy to another volume that is under way, and start no more. For a torrent
    /// that is stopping.
    fn stop_moves(&self) {}

    /// Where file `file` is now: `None` for the part store (or storage without paths).
    fn file_path(&self, file: usize) -> Option<PathBuf> {
        let _ = file;
        None
    }

    /// Flush written data to stable storage.
    fn sync(&self) -> io::Result<()>;

    /// Flush the written data of files `files` only. Storage that can't flush one file
    /// alone flushes everything.
    fn sync_files(&self, files: &[usize]) -> io::Result<()> {
        let _ = files;
        self.sync()
    }

    /// Create the torrent's zero-length files. They hold no pieces, so no write ever
    /// creates them.
    fn create_empty_files(&self) -> io::Result<()>;

    /// Take the whole space of files `files` on disk now, before they are written. All of them
    /// or, when they don't fit or something fails, none.
    fn reserve(&self, files: &[usize], look: bool) -> io::Result<Reservation> {
        let _ = (files, look);
        Ok(Reservation::Unsupported)
    }

    /// Stop reserving and filling, for a torrent that is stopping. A write that has to fill a
    /// gap first fails with [`io::ErrorKind::Interrupted`].
    fn stop_filling(&self) {}

    /// Which files are links to (or clones of) another torrent's copy, still shared.
    fn linked(&self) -> Vec<bool> {
        Vec::new()
    }

    /// Mark files as shared with another torrent's copy, so writes that would change them
    /// break the link first. Storage that doesn't share files ignores it.
    fn mark_linked(&self, _files: &[usize]) {}

    /// Replace file `file` in the save directory while no other I/O on it can run: `swap`
    /// gets its path and does the replacing (the content library's dedupe renames a hard
    /// link over it). The file is closed before and after, so later reads open the new
    /// file. On success the file is marked linked. Fails without calling `swap` when the
    /// file isn't in the save directory.
    fn replace_file(
        &self,
        _file: usize,
        _swap: &mut dyn FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            text!("this storage can't replace files"),
        ))
    }

    /// Replace file `file` in the save directory with another file's bytes (the content
    /// library): a hard link when `how` allows one, else a copy-on-write clone, else a copy
    /// when allowed. Whatever the file held is discarded, so the caller must know none of
    /// it is verified. A hard-linked file is copy-on-write from then on.
    fn adopt(&self, file: usize, from: &Path, how: AdoptMode) -> io::Result<Adopted> {
        let _ = (file, from, how);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Delete the torrent's held area and part store, and with `save_files` its files in the
    /// save directory too, but not those it names (another torrent uses them).
    fn delete(&self, save_files: Option<&HashSet<usize>>) -> io::Result<()>;
}

/// What [`Storage::adopt`] may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdoptMode {
    /// A hard link is allowed: the bytes are believed identical, so sharing the file is
    /// right. Otherwise the file is cloned or copied, since it will change.
    pub hard_link: bool,
    /// A plain copy is allowed where neither a link nor a clone works.
    pub allow_copy: bool,
}

/// How [`Storage::adopt`] put a file in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adopted {
    HardLink,
    Reflink,
    Copy,
}

/// What is still to be reserved on each disk, by volume, with a folder there.
type Needs = BTreeMap<u64, (PathBuf, u64)>;

/// How to take back one file's reservation.
#[derive(Debug)]
struct Undo {
    file: usize,
    /// Its length before; `None` when it wasn't there.
    before: Option<u64>,
    /// The folders made for it.
    made: Vec<PathBuf>,
}

impl Undo {
    fn nothing(file: usize) -> Self {
        Self {
            file,
            before: Some(u64::MAX),
            made: Vec::new(),
        }
    }
}

/// `dir`, or the nearest folder above it that is there.
fn existing(dir: &Path) -> io::Result<&Path> {
    dir.ancestors()
        .find(|d| d.is_dir())
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Where a torrent's files go.
#[derive(Debug, Clone)]
pub struct StoragePaths {
    /// The save directory; the torrent's file paths are relative to it.
    pub save: PathBuf,
    /// The held area for this torrent. It should be on the same volume as `save`, so that
    /// holding a file is a rename.
    pub held: PathBuf,
    /// The part store file.
    pub parts: PathBuf,
}

/// Where one file is.
#[derive(Debug, Clone)]
struct Spot {
    placement: Placement,
    /// Its path at [`Placement::Save`], if it was relocated or renamed. Else it has its own
    /// name under the save directory.
    save: Option<Box<Path>>,
    /// Its path at [`Placement::Held`], if it was renamed.
    held: Option<Box<Path>>,
}

/// Every file's path within the torrent, in one string: a torrent can have thousands of
/// files, and their full paths are mostly the same.
#[derive(Debug)]
struct Names {
    /// The paths one after another, their components separated by `/` (which a sanitised
    /// component can't contain).
    text: Box<str>,
    /// Where each path ends in `text`.
    ends: Box<[usize]>,
}

impl Names {
    fn new(relative: &[Vec<String>]) -> Self {
        let mut text = String::new();
        let ends = relative
            .iter()
            .map(|components| {
                for (i, c) in components.iter().enumerate() {
                    if i > 0 {
                        text.push('/');
                    }
                    text.push_str(c);
                }
                text.len()
            })
            .collect();
        Self {
            text: text.into(),
            ends,
        }
    }

    /// File `file`'s path under `root`.
    fn under(&self, root: &Path, file: usize) -> PathBuf {
        let start = file.checked_sub(1).map_or(0, |f| self.ends[f]);
        let mut p = root.to_path_buf();
        p.extend(self.text[start..self.ends[file]].split('/'));
        long_path(&p)
    }

    fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        heap::slice(self.text.as_bytes()) + heap::slice(&self.ends)
    }
}

#[derive(Debug)]
struct FileSlot {
    /// Held for reading during every I/O on the file, and for writing while it moves.
    placement: RwLock<Spot>,
    /// Held while opening the file, so two threads don't both open it, and while a write
    /// breaks a link, so no thread opens the old file meanwhile.
    opening: Mutex<()>,
    /// Written since its last flush. The pool may have closed the file since; flushing
    /// opens it again, which flushes everything written to it through any handle.
    dirty: AtomicBool,
    /// The file is a hard link to another torrent's copy (the content library). Writes
    /// that would change it break the link first, so the other torrent's file is never
    /// modified.
    linked: AtomicBool,
    /// Serialises writes to a linked file, so two pieces can't both unshare it and lose
    /// one write to the other's copy.
    unshare: Mutex<()>,
    /// The open handle can only read: the file is read-only, as µTorrent leaves finished
    /// ones.
    read_only: AtomicBool,
    /// While the file is copied to another volume: what was written to it since.
    written: Mutex<Option<Vec<Range<u64>>>>,
    /// The end of what this torrent wrote to it.
    end: AtomicU64,
}

/// Plain files under a download directory, opened through the session's [`FilePool`].
#[derive(Debug)]
pub struct FileStorage {
    layout: Layout,
    pool: Arc<FilePool>,
    /// This storage's files in `pool` are `(id, file index)`.
    id: u64,
    /// The save directory and the held area, as given (see [`FileStorage::root_of`]).
    save_dir: PathBuf,
    held_dir: PathBuf,
    names: Names,
    files: Vec<FileSlot>,
    parts: PartFile,
    /// Where another client may have kept its part store for this torrent.
    foreign_parts: Vec<ForeignParts>,
    /// Placement changes run one at a time. Only its holder changes where a file is.
    moving: Mutex<()>,
    /// Flushes run one at a time: a file counts as flushed from when its flush starts, so
    /// another caller must wait for it to end.
    flushing: Mutex<()>,
    /// Copies to other volumes stop (see [`Storage::stop_moves`]).
    stop_moves: AtomicBool,
    /// Files get their whole space before they are written.
    reserves: bool,
    /// The file system turned out not to reserve space.
    cant_reserve: AtomicBool,
    /// See [`Storage::stop_filling`].
    stop_filling: AtomicBool,
}

impl FileStorage {
    /// `relative` holds each file's path components, as in
    /// [`apitorrent_metainfo::FileEntry::path`]. They must already be sanitised.
    /// `placements` defaults to [`Placement::Save`] for every file.
    pub fn new(
        paths: &StoragePaths,
        layout: Layout,
        relative: &[Vec<String>],
        placements: Option<&[Placement]>,
        pool: Arc<FilePool>,
    ) -> Self {
        let files = (0..relative.len())
            .map(|i| FileSlot {
                placement: RwLock::new(Spot {
                    placement: placements
                        .and_then(|p| p.get(i).copied())
                        .unwrap_or_default(),
                    save: None,
                    held: None,
                }),
                opening: Mutex::new(()),
                dirty: AtomicBool::new(false),
                linked: AtomicBool::new(false),
                unshare: Mutex::new(()),
                read_only: AtomicBool::new(false),
                written: Mutex::new(None),
                end: AtomicU64::new(0),
            })
            .collect();
        let parts = PartFile::open(
            &paths.parts,
            layout.piece_length(),
            layout.piece_count(),
            pool.clone(),
        );
        Self {
            layout,
            id: pool.next_id(),
            pool,
            save_dir: paths.save.clone(),
            held_dir: paths.held.clone(),
            names: Names::new(relative),
            files,
            parts,
            foreign_parts: Vec::new(),
            moving: Mutex::new(()),
            stop_moves: AtomicBool::new(false),
            reserves: false,
            cant_reserve: AtomicBool::new(false),
            stop_filling: AtomicBool::new(false),
            flushing: Mutex::new(()),
        }
    }

    /// Give files their whole space on disk before they are written (see
    /// [`Storage::reserve`]).
    pub fn set_reserves(&mut self, on: bool) {
        self.reserves = on;
    }

    /// Where another client may have kept its part store for this torrent (see
    /// [`Storage::recover_shared`]).
    pub fn set_foreign_parts(&mut self, parts: Vec<ForeignParts>) {
        self.foreign_parts = parts;
    }

    /// Files relocated earlier (resume data): each `Some` is the file's path in place of
    /// its path under the save directory.
    pub fn set_locations(&self, locations: &[Option<PathBuf>]) {
        for (slot, loc) in self.files.iter().zip(locations) {
            if let Some(loc) = loc {
                slot.placement
                    .write()
                    .expect("placement lock poisoned")
                    .save = Some(long_path(loc).into());
            }
        }
    }

    /// Where file `file` is at `placement`, with `spot` its current spot (`None` for the
    /// part store).
    fn path_at(&self, file: usize, spot: &Spot, placement: Placement) -> Option<PathBuf> {
        match placement {
            Placement::Save => Some(self.save_path(file, spot)),
            Placement::Held => Some(self.held_path_of(file, spot)),
            Placement::Parts => None,
        }
    }

    fn save_path(&self, file: usize, spot: &Spot) -> PathBuf {
        match &spot.save {
            Some(p) => p.to_path_buf(),
            None => self.names.under(&self.save_dir, file),
        }
    }

    fn held_path_of(&self, file: usize, spot: &Spot) -> PathBuf {
        match &spot.held {
            Some(p) => p.to_path_buf(),
            None => self.names.under(&self.held_dir, file),
        }
    }

    fn root_of(&self, placement: Placement) -> PathBuf {
        long_path(match placement {
            Placement::Held => &self.held_dir,
            _ => &self.save_dir,
        })
    }

    /// Mark files as linked to another torrent's copy (see [`FileSlot::linked`]).
    pub fn set_linked(&self, files: &[usize]) {
        for &f in files {
            if let Some(slot) = self.files.get(f) {
                slot.linked.store(true, Ordering::Release);
            }
        }
    }

    /// Write into a file that may be shared with another torrent. Bytes that are already
    /// there are skipped; if anything would change, the link is broken first by giving
    /// this torrent a private copy of the file.
    fn write_linked(&self, file: usize, path: &Path, src: &[u8], at: u64) -> io::Result<()> {
        let slot = &self.files[file];
        let _one_writer = slot.unshare.lock().expect("unshare lock poisoned");
        let f = self
            .handle(file, || path.to_path_buf(), true)?
            .expect("created");
        if !slot.linked.load(Ordering::Acquire) {
            // Another write unshared it while we waited.
            return self.write_at(file, &f, src, at);
        }
        let mut existing = vec![0u8; src.len()];
        let same = read_exact_at(&f, &mut existing, at).is_ok() && existing == src;
        if same {
            return Ok(());
        }
        drop(f);
        {
            let _opening = slot.opening.lock().expect("opening lock poisoned");
            // Unshare: clone (copy-on-write, where the filesystem can) or copy beside it,
            // then rename the copy over the link. The other torrent keeps the original
            // inode.
            self.close(file);
            let tmp = beside(path, "apitorrent-unshare");
            let _ = std::fs::remove_file(&tmp);
            if reflink_copy::reflink(path, &tmp).is_err() {
                std::fs::copy(path, &tmp)?;
            }
            flush_copy(&tmp)?;
            std::fs::rename(&tmp, path)?;
            slot.linked.store(false, Ordering::Release);
        }
        tracing::info!(path = %path.display(), "a shared file differs here; it now has its own copy");
        let f = self
            .handle(file, || path.to_path_buf(), true)?
            .expect("created");
        self.write_at(file, &f, src, at)
    }

    /// Write to file `file` through `f`, and note it needs a flush.
    fn write_at(&self, file: usize, f: &File, src: &[u8], at: u64) -> io::Result<()> {
        let result = self.put(file, f, src, at);
        // After the write, so a flush that clears it can't run between the two and miss
        // the data.
        self.files[file].dirty.store(true, Ordering::Release);
        self.note_written(file, at..at + src.len() as u64);
        result
    }

    /// Write to file `file` through `f`, and nothing else.
    fn put(&self, file: usize, f: &File, src: &[u8], at: u64) -> io::Result<()> {
        self.files[file]
            .end
            .fetch_max(at + src.len() as u64, Ordering::AcqRel);
        self.pool
            .reserves
            .tails
            .write(f, src, at, &|| self.stop_filling.load(Ordering::Relaxed))
    }

    /// File `file` was replaced by one with data of its own, all the way to the end.
    fn note_end(&self, file: usize) {
        self.files[file]
            .end
            .fetch_max(self.layout.files()[file].length, Ordering::AcqRel);
    }

    /// Open file `file` at `path` for writing, making it if it isn't there. A new one gets its
    /// whole space if this torrent's files do and there is room for it.
    fn open_for_writing(&self, file: usize, path: &Path) -> io::Result<File> {
        if !self.reserves || self.cant_reserve.load(Ordering::Relaxed) || moves::taken(path) {
            return open_or_create(path);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let f = open_plain(path)?;
        let length = self.layout.files()[file].length;
        let floor = self.pool.reserves.floor();
        let fits = path.parent().is_some_and(|dir| {
            fs4::available_space(dir)
                .is_ok_and(|free| free.checked_sub(length).is_some_and(|rest| rest >= floor))
        });
        let stopped = || self.stop_filling.load(Ordering::Relaxed);
        if fits
            && matches!(
                reserve::reserve(&f, length, &stopped),
                Ok(Outcome::Reserved)
            )
        {
            self.pool.reserves.tails.watch(&f);
        } else {
            f.set_len(0)?;
            set_sparse(&f);
        }
        Ok(f)
    }

    /// The path of file `file` if it can have its space reserved: it is in the save directory
    /// (or relocated), and it isn't another torrent's file too.
    fn reservable(&self, file: usize, spot: &Spot) -> Option<PathBuf> {
        let span = &self.layout.files()[file];
        (spot.placement == Placement::Save
            && !span.pad
            && span.length > 0
            && !self.files[file].linked.load(Ordering::Acquire))
        .then(|| self.save_path(file, spot))
    }

    /// What files `files` still need on each disk, and which of them can be reserved at all.
    fn space_needed(&self, files: &[usize]) -> io::Result<(Needs, Vec<usize>)> {
        let mut needs = Needs::new();
        let mut volumes: HashMap<PathBuf, u64> = HashMap::new();
        let mut todo = Vec::new();
        for &i in files {
            let spot = self.files[i]
                .placement
                .read()
                .expect("placement lock poisoned");
            let Some(path) = self.reservable(i, &spot) else {
                continue;
            };
            todo.push(i);
            let length = self.layout.files()[i].length;
            let missing = match File::open(&path) {
                Ok(f) => {
                    let meta = f.metadata()?;
                    if reserve::is_sparse(&meta) {
                        continue;
                    }
                    reserve::missing(&f, &meta, length)?
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => length,
                Err(e) => return Err(e),
            };
            let Some(dir) = path.parent().filter(|_| missing > 0) else {
                continue;
            };
            let volume = if let Some(&v) = volumes.get(dir) {
                v
            } else {
                let there = existing(dir)?;
                let v = fileid::identity(there)?.volume;
                needs.entry(v).or_insert_with(|| (there.to_path_buf(), 0));
                volumes.insert(dir.to_path_buf(), v);
                v
            };
            needs.get_mut(&volume).expect("inserted").1 += missing;
        }
        Ok((needs, todo))
    }

    /// Give file `file` its space, making it if it isn't there, and note in `done` how to take
    /// that back.
    fn reserve_file(&self, file: usize, done: &mut Vec<Undo>) -> io::Result<Outcome> {
        let slot = &self.files[file];
        let spot = slot.placement.read().expect("placement lock poisoned");
        let Some(path) = self.reservable(file, &spot) else {
            // It moved, or became a link, just now.
            done.push(Undo::nothing(file));
            return Ok(Outcome::Reserved);
        };
        let path = &path;
        let _opening = slot.opening.lock().expect("opening lock poisoned");
        let before = match std::fs::metadata(path) {
            Ok(m) => Some(m.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        done.push(Undo {
            file,
            before,
            made: moves::create_parents(path)?,
        });
        let f = match open_plain(path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && make_writable(path)? => {
                open_plain(path)?
            }
            other => other?,
        };
        let length = self.layout.files()[file].length;
        let outcome = reserve::reserve(&f, length, &|| self.stop_filling.load(Ordering::Relaxed))?;
        if outcome == Outcome::Reserved {
            self.pool.reserves.tails.watch(&f);
        }
        Ok(outcome)
    }

    /// Take back what [`Self::reserve_file`] did: a file it made goes, and one that was there
    /// gets its length back. What was written since stays.
    fn undo_reserve(&self, undo: &Undo) {
        let slot = &self.files[undo.file];
        let spot = slot.placement.write().expect("placement lock poisoned");
        let Some(path) = self.reservable(undo.file, &spot) else {
            return;
        };
        let path = &path;
        self.close(undo.file);
        let written = slot.end.load(Ordering::Acquire);
        let result = if undo.before.is_none() && written == 0 {
            let gone = std::fs::remove_file(path);
            moves::remove_made(&undo.made);
            gone
        } else {
            let length = written.max(undo.before.unwrap_or(0));
            OpenOptions::new().write(true).open(path).and_then(|f| {
                if f.metadata()?.len() > length {
                    f.set_len(length)?;
                }
                Ok(())
            })
        };
        if let Err(e) = result
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), error = %e, "could not take back reserved space");
        }
    }

    /// Tell a copy of file `file` under way that these bytes of it changed. The caller
    /// holds the file's placement lock.
    fn note_written(&self, file: usize, range: Range<u64>) {
        if let Some(w) = self.files[file]
            .written
            .lock()
            .expect("written lock poisoned")
            .as_mut()
        {
            w.push(range);
        }
    }

    /// Move a file in the save directory to `to` (see [`Storage::relocate`]), and change its
    /// path in the held area to `held`. The caller holds `moving`.
    fn shift(&self, file: usize, to: &Path, held: Option<PathBuf>) -> io::Result<()> {
        let slot = &self.files[file];
        let from = self.path(file);
        let arrive = |spot: &mut Spot| {
            spot.save = Some(to.into());
            if let Some(held) = held {
                spot.held = Some(held.into());
            }
        };
        if from == to {
            arrive(&mut slot.placement.write().expect("placement lock poisoned"));
            return Ok(());
        }
        if !moves::taken(&from) {
            // Not there (yet): only its name changes.
            let mut spot = slot.placement.write().expect("placement lock poisoned");
            if moves::taken(to) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    text!("{path} already exists", path = to.display()),
                ));
            }
            if self.layout.files()[file].length == 0 {
                open_or_create(to)?;
            }
            arrive(&mut spot);
            return Ok(());
        }
        let made = moves::create_parents(to)?;
        let result = self.shift_file(file, &from, to, arrive);
        if result.is_ok() {
            prune_empty_dirs(&from, &self.root_of(Placement::Save));
        } else {
            moves::remove_made(&made);
        }
        result
    }

    fn shift_file(
        &self,
        file: usize,
        from: &Path,
        to: &Path,
        arrive: impl FnOnce(&mut Spot),
    ) -> io::Result<()> {
        let slot = &self.files[file];
        {
            let mut spot = slot.placement.write().expect("placement lock poisoned");
            let _one_writer = slot.unshare.lock().expect("unshare lock poisoned");
            self.close(file);
            if moves::rename_only(from, to)? {
                arrive(&mut spot);
                return Ok(());
            }
            // Every write from here on is noted.
            *slot.written.lock().expect("written lock poisoned") = Some(Vec::new());
        }
        // Reads and writes go on meanwhile.
        let copy = moves::Copy::start(from, to, &|| self.stop_moves.load(Ordering::Relaxed));
        let mut spot = slot.placement.write().expect("placement lock poisoned");
        let _one_writer = slot.unshare.lock().expect("unshare lock poisoned");
        let written = slot
            .written
            .lock()
            .expect("written lock poisoned")
            .take()
            .unwrap_or_default();
        self.close(file);
        copy?.finish(from, to, &written)?;
        // The copy is this torrent's own; any link to another torrent's file is gone.
        slot.linked.store(false, Ordering::Release);
        arrive(&mut spot);
        if self.reserves && !self.cant_reserve.load(Ordering::Relaxed) {
            self.keep_reserved(file, to);
        }
        Ok(())
    }

    /// Give a file that was copied to `path`, on another disk, the space it had. The copy left
    /// out what wasn't written yet. Without it, the file goes on as a sparse one.
    fn keep_reserved(&self, file: usize, path: &Path) {
        let length = self.layout.files()[file].length;
        let result = open_plain(path).and_then(|f| {
            reserve::reserve(&f, length, &|| self.stop_moves.load(Ordering::Relaxed))?;
            self.pool.reserves.tails.watch(&f);
            Ok(())
        });
        if let Err(e) = result {
            tracing::warn!(path = %path.display(), error = %e, "could not reserve a moved file's space");
        }
    }

    /// Move a file between the save directory and the held area. The held area is the
    /// torrent's own, so what is in the way there is a leftover; in the save directory
    /// nothing is replaced.
    fn hold_or_release(&self, src: &Path, dst: &Path, to: Placement) -> io::Result<()> {
        if !moves::taken(src) {
            return Ok(());
        }
        if moves::taken(dst) {
            let linked = matches!(
                (fileid::identity(src), fileid::identity(dst)),
                (Ok(a), Ok(b)) if a.same_file(&b)
            );
            if linked {
                // A move that was cut short: it is at both places.
                return std::fs::remove_file(src);
            }
            if to == Placement::Held {
                std::fs::remove_file(dst)?;
            }
        }
        moves::move_new(src, dst, &|| self.stop_moves.load(Ordering::Relaxed)).map(drop)
    }

    /// The path file `file` has in the save directory (or where it was relocated).
    pub fn path(&self, file: usize) -> PathBuf {
        let spot = self.files[file]
            .placement
            .read()
            .expect("placement lock poisoned");
        self.save_path(file, &spot)
    }

    /// File `file`, from the pool or opened now at `path`. `None` if it doesn't exist and
    /// `create` is false.
    fn handle(
        &self,
        file: usize,
        path: impl FnOnce() -> PathBuf,
        create: bool,
    ) -> io::Result<Option<Arc<File>>> {
        let key = (self.id, file);
        let slot = &self.files[file];
        let open = || {
            self.pool
                .get(key)
                .filter(|_| !(create && slot.read_only.load(Ordering::Acquire)))
        };
        if let Some(f) = open() {
            return Ok(Some(f));
        }
        let _opening = slot.opening.lock().expect("opening lock poisoned");
        if let Some(f) = open() {
            return Ok(Some(f));
        }
        let path = &path();
        let denied = |r: &io::Result<File>| matches!(r, Err(e) if e.kind() == io::ErrorKind::PermissionDenied);
        let mut read_only = false;
        let mut opened = if create {
            self.open_for_writing(file, path)
        } else {
            OpenOptions::new().read(true).write(true).open(path)
        };
        if denied(&opened) {
            if !create {
                // Reading is all that seeding and checking need.
                opened = File::open(path);
                read_only = true;
            } else if make_writable(path)? {
                opened = open_or_create(path);
            }
        }
        match opened {
            Ok(f) => {
                slot.read_only.store(read_only, Ordering::Release);
                let f = Arc::new(f);
                self.pool.insert(key, f.clone());
                Ok(Some(f))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn close(&self, file: usize) {
        self.pool.remove((self.id, file));
    }

    /// Flush the files among `files` written since their last flush, opening again any
    /// the pool closed. Not the part store.
    fn flush(&self, files: &[usize]) -> io::Result<()> {
        // Files opened here stay open until their batch is flushed, so at most a batch's
        // worth are open beyond the pool's capacity.
        const BATCH: usize = 64;
        let mut flushing = Vec::new();
        let mut handles = Vec::with_capacity(BATCH);
        let mut result = Ok(());
        for &i in files {
            let slot = &self.files[i];
            if !slot.dirty.swap(false, Ordering::AcqRel) {
                continue;
            }
            flushing.push(i);
            let spot = slot.placement.read().expect("placement lock poisoned");
            let Some(path) = self.path_at(i, &spot, spot.placement) else {
                continue;
            };
            match self.handle(i, || path, false) {
                Ok(Some(f)) => handles.push(f),
                Ok(None) => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
            drop(spot);
            if handles.len() == BATCH {
                result = sync_together(&handles);
                handles.clear();
                if result.is_err() {
                    break;
                }
            }
        }
        if result.is_ok() {
            result = sync_together(&handles);
        }
        if result.is_err() {
            for i in flushing {
                self.files[i].dirty.store(true, Ordering::Release);
            }
        }
        result
    }

    /// Close every open file, for example before moving the download.
    pub fn close_all(&self) {
        for i in 0..self.files.len() {
            self.close(i);
        }
    }

    /// Run `f` over the parts of a piece-space segment, split at piece boundaries:
    /// `(piece, offset in piece, range in the segment)`.
    fn per_piece(
        &self,
        piece_space: u64,
        len: usize,
        mut f: impl FnMut(u32, u64, std::ops::Range<usize>) -> io::Result<()>,
    ) -> io::Result<()> {
        let pl = self.layout.piece_length();
        let mut done = 0usize;
        while done < len {
            let at = piece_space + done as u64;
            let piece = u32::try_from(at / pl).expect("piece fits u32");
            let in_piece = at % pl;
            let n = usize::try_from((pl - in_piece).min((len - done) as u64)).expect("fits");
            f(piece, in_piece, done..done + n)?;
            done += n;
        }
        Ok(())
    }

    /// The segments of file `file` within `piece`.
    fn file_in_piece(&self, file: usize, piece: u32) -> Option<Segment> {
        self.layout
            .segments(
                self.layout.piece_offset(piece),
                self.layout.piece_size(piece) as usize,
            )
            .into_iter()
            .find(|s| s.file == file)
    }
}

/// Whether a read found its data: `false` when the file is missing or too short.
pub(crate) fn found(read: io::Result<()>) -> io::Result<bool> {
    use io::ErrorKind::{NotFound, UnexpectedEof};
    match read {
        Ok(()) => Ok(true),
        Err(e) if matches!(e.kind(), NotFound | UnexpectedEof) => Ok(false),
        Err(e) => Err(e),
    }
}

impl Storage for FileStorage {
    fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let files: u64 = self
            .files
            .iter()
            .map(|f| {
                let spot = f.placement.read().expect("placement lock poisoned");
                let written = f.written.lock().expect("written lock poisoned");
                let own = |p: &Option<Box<Path>>| {
                    p.as_ref()
                        .map_or(0, |p| heap::slice(p.as_os_str().as_encoded_bytes()))
                };
                own(&spot.save) + own(&spot.held) + written.as_ref().map_or(0, heap::vec)
            })
            .sum();
        // The layout's files are the torrent's, which counts them.
        heap::path(&self.save_dir)
            + heap::path(&self.held_dir)
            + self.names.heap_bytes()
            + heap::vec(&self.files)
            + files
            + self.parts.heap_bytes()
            + heap::vec(&self.foreign_parts)
            + self
                .foreign_parts
                .iter()
                .map(ForeignParts::heap_bytes)
                .sum::<u64>()
    }

    fn read(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        for Segment {
            file,
            file_offset,
            buf_offset,
            len,
            pad,
        } in self.layout.segments(offset, buf.len())
        {
            let dst = &mut buf[buf_offset..buf_offset + len];
            if pad {
                dst.fill(0);
                continue;
            }
            let spot = self.files[file]
                .placement
                .read()
                .expect("placement lock poisoned");
            if spot.placement == Placement::Parts {
                self.per_piece(offset + buf_offset as u64, len, |piece, at, range| {
                    self.parts.read(piece, at, &mut dst[range])
                })?;
                continue;
            }
            let path = || {
                self.path_at(file, &spot, spot.placement)
                    .expect("not in the part store")
            };
            match self.handle(file, path, false)? {
                Some(f) => read_exact_at(&f, dst, file_offset)?,
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        text!("{path} does not exist", path = path().display()),
                    ));
                }
            }
        }
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        for seg in self.layout.segments(offset, data.len()) {
            if seg.pad {
                continue;
            }
            let src = &data[seg.buf_offset..seg.buf_offset + seg.len];
            let spot = self.files[seg.file]
                .placement
                .read()
                .expect("placement lock poisoned");
            if spot.placement == Placement::Parts {
                self.per_piece(
                    offset + seg.buf_offset as u64,
                    seg.len,
                    |piece, at, range| self.parts.write(piece, at, &src[range]),
                )?;
                continue;
            }
            let path = || {
                self.path_at(seg.file, &spot, spot.placement)
                    .expect("not in the part store")
            };
            if self.files[seg.file].linked.load(Ordering::Acquire) {
                self.write_linked(seg.file, &path(), src, seg.file_offset)?;
            } else {
                let f = self.handle(seg.file, path, true)?.expect("created");
                self.write_at(seg.file, &f, src, seg.file_offset)?;
            }
        }
        Ok(())
    }

    fn file_sizes(&self) -> Vec<Option<u64>> {
        (0..self.files.len())
            .map(|i| {
                let spot = self.files[i]
                    .placement
                    .read()
                    .expect("placement lock poisoned");
                self.path_at(i, &spot, spot.placement)
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len())
            })
            .collect()
    }

    fn placements(&self) -> Vec<Placement> {
        self.files
            .iter()
            .map(|f| {
                f.placement
                    .read()
                    .expect("placement lock poisoned")
                    .placement
            })
            .collect()
    }

    fn in_parts(&self, piece: u32) -> bool {
        self.parts.contains(piece)
    }

    fn recover_shared(&self, piece: u32, valid: &dyn Fn(&[u8]) -> bool) -> io::Result<bool> {
        let start = self.layout.piece_offset(piece);
        let mut buf = vec![0u8; self.layout.piece_size(piece) as usize];
        // The wanted files' bytes, and which are missing.
        let mut missing = Vec::new();
        for seg in self.layout.segments(start, buf.len()) {
            if seg.pad {
                continue;
            }
            let range = seg.buf_offset..seg.buf_offset + seg.len;
            let skipped = {
                let spot = self.files[seg.file]
                    .placement
                    .read()
                    .expect("placement lock poisoned");
                (spot.placement == Placement::Parts).then(|| self.save_path(seg.file, &spot))
            };
            if let Some(path) = skipped {
                missing.push((path, seg.file_offset, range));
            } else if !found(self.read(start + range.start as u64, &mut buf[range]))? {
                return Ok(false);
            }
        }
        // Each missing part is in the skipped file itself (some clients write to it for a
        // shared piece, and it may have been there before it was skipped), or in the part
        // store. The file can hold zeros where the part store has the bytes, or the other
        // way around, so the hash decides. One that can't be read (the other client may
        // have it locked) is no worse than one that isn't there.
        let mut slots = vec![None];
        for parts in &self.foreign_parts {
            match parts.slot(piece, &self.layout) {
                Ok(slot) => slots.extend(slot.map(Some)),
                Err(e) => {
                    tracing::warn!(?parts, error = %e, "could not read another client's part store");
                }
            }
        }
        for slot in &slots {
            for files_first in [true, false] {
                let mut all = true;
                for (path, at, range) in &missing {
                    let dst = &mut buf[range.clone()];
                    let on_disk = files_first
                        && File::open(path)
                            .and_then(|f| read_exact_at(&f, dst, *at))
                            .is_ok();
                    all &= on_disk
                        || match slot {
                            Some(s) => s.read(range.start as u64, dst).is_ok(),
                            None => false,
                        };
                }
                if all && valid(&buf) {
                    // All of it at once: a slot only counts once its data is there.
                    self.parts.write(piece, 0, &buf)?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn set_placement(&self, file: usize, to: Placement, keep: &[u32]) -> io::Result<()> {
        let _one_at_a_time = self.moving.lock().expect("moving lock poisoned");
        let mut spot = self.files[file]
            .placement
            .write()
            .expect("placement lock poisoned");
        let from = spot.placement;
        if from == to || self.layout.files()[file].pad {
            spot.placement = to;
            return Ok(());
        }
        self.close(file);
        match (
            self.path_at(file, &spot, from),
            self.path_at(file, &spot, to),
        ) {
            // Save <-> held: a move.
            (Some(src), Some(dst)) => {
                self.hold_or_release(&src, &dst, to)?;
                prune_empty_dirs(&src, &self.root_of(from));
            }
            // Into the part store: keep the boundary bytes, then delete the file.
            (Some(src), None) => {
                if let Ok(f) = File::open(&src) {
                    for &piece in keep {
                        let Some(seg) = self.file_in_piece(file, piece) else {
                            continue;
                        };
                        let mut buf = vec![0u8; seg.len];
                        read_exact_at(&f, &mut buf, seg.file_offset)?;
                        self.parts.write(piece, seg.buf_offset as u64, &buf)?;
                    }
                    self.parts.sync()?;
                    drop(f);
                    std::fs::remove_file(&src)?;
                    prune_empty_dirs(&src, &self.root_of(from));
                }
            }
            // Out of the part store: write what it holds into the file.
            (None, Some(dst)) => {
                let pieces: Vec<(u32, Segment)> = self
                    .parts
                    .pieces()
                    .into_iter()
                    .filter_map(|p| self.file_in_piece(file, p).map(|s| (p, s)))
                    .collect();
                if !pieces.is_empty() {
                    let f = self.open_for_writing(file, &dst)?;
                    for &(piece, seg) in &pieces {
                        let mut buf = vec![0u8; seg.len];
                        self.parts.read(piece, seg.buf_offset as u64, &mut buf)?;
                        self.put(file, &f, &buf, seg.file_offset)?;
                    }
                    f.sync_data()?;
                }
                spot.placement = to;
                drop(spot);
                // Drop slots no other part-store file still needs.
                for (piece, _) in pieces {
                    let needed = self
                        .layout
                        .segments(
                            self.layout.piece_offset(piece),
                            self.layout.piece_size(piece) as usize,
                        )
                        .iter()
                        .any(|s| {
                            s.file != file
                                && !s.pad
                                && self.files[s.file]
                                    .placement
                                    .read()
                                    .expect("placement lock poisoned")
                                    .placement
                                    == Placement::Parts
                        });
                    if !needed {
                        self.parts.remove(piece)?;
                    }
                }
                return Ok(());
            }
            (None, None) => {}
        }
        spot.placement = to;
        Ok(())
    }

    fn relocate(&self, file: usize, to: &Path) -> io::Result<()> {
        let _one_at_a_time = self.moving.lock().expect("moving lock poisoned");
        let slot = self
            .files
            .get(file)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, text!("no such file")))?;
        let placement = slot
            .placement
            .read()
            .expect("placement lock poisoned")
            .placement;
        if placement != Placement::Save || self.layout.files()[file].pad {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                text!("only a file in the save directory can be relocated"),
            ));
        }
        self.shift(file, &long_path(to), None)
    }

    fn rename(&self, file: usize, save: &Path, held: &Path) -> io::Result<()> {
        let _one_at_a_time = self.moving.lock().expect("moving lock poisoned");
        let slot = self
            .files
            .get(file)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, text!("no such file")))?;
        let (save, held) = (long_path(save), long_path(held));
        let mut spot = slot.placement.write().expect("placement lock poisoned");
        if spot.placement == Placement::Save && !self.layout.files()[file].pad {
            drop(spot);
            return self.shift(file, &save, Some(held));
        }
        let old = self.held_path_of(file, &spot);
        if spot.placement == Placement::Held && old != held && moves::taken(&old) {
            self.close(file);
            moves::move_new(&old, &held, &|| false)?;
            prune_empty_dirs(&old, &self.root_of(Placement::Held));
        }
        spot.save = Some(save.into());
        spot.held = Some(held.into());
        Ok(())
    }

    fn held_path(&self, file: usize) -> Option<PathBuf> {
        let spot = self
            .files
            .get(file)?
            .placement
            .read()
            .expect("placement lock poisoned");
        Some(self.held_path_of(file, &spot))
    }

    fn stop_moves(&self) {
        self.stop_moves.store(true, Ordering::Relaxed);
    }

    fn file_path(&self, file: usize) -> Option<PathBuf> {
        let spot = self
            .files
            .get(file)?
            .placement
            .read()
            .expect("placement lock poisoned");
        self.path_at(file, &spot, spot.placement)
    }

    fn create_empty_files(&self) -> io::Result<()> {
        for (i, f) in self.layout.files().iter().enumerate() {
            if f.length != 0 || f.pad {
                continue;
            }
            let spot = self.files[i]
                .placement
                .read()
                .expect("placement lock poisoned");
            if spot.placement == Placement::Save {
                let path = self.save_path(i, &spot);
                if !path.exists() {
                    self.handle(i, || path, true)?;
                }
            }
        }
        Ok(())
    }

    fn reserve(&self, files: &[usize], look: bool) -> io::Result<Reservation> {
        if self.cant_reserve.load(Ordering::Relaxed) {
            return Ok(Reservation::Unsupported);
        }
        let (needs, todo) = self.space_needed(files)?;
        // In one order, so that two torrents on the same disks don't wait for each other.
        let turns: Vec<_> = needs.keys().map(|&v| self.pool.reserves.turn(v)).collect();
        let _turns: Vec<_> = turns
            .iter()
            .map(|t| t.lock().unwrap_or_else(PoisonError::into_inner))
            .collect();
        let floor = self.pool.reserves.floor();
        for (dir, needed) in needs.values() {
            let free = fs4::available_space(dir)?;
            if free.checked_sub(*needed).is_none_or(|rest| rest < floor) {
                return Ok(Reservation::NoRoom {
                    needed: *needed,
                    free,
                    floor,
                });
            }
        }
        if look {
            return Ok(Reservation::Done);
        }
        let mut all = true;
        let mut done = Vec::new();
        for i in todo {
            match self.reserve_file(i, &mut done) {
                Ok(Outcome::Reserved) => {}
                Ok(Outcome::Unsupported) => {
                    all = false;
                    let undo = done.pop().expect("just noted");
                    self.undo_reserve(&undo);
                    // One that was there may just be sparse, which says nothing of the others.
                    if undo.before.is_none() {
                        self.cant_reserve.store(true, Ordering::Relaxed);
                        break;
                    }
                }
                Err(e) => {
                    for undo in done.iter().rev() {
                        self.undo_reserve(undo);
                    }
                    return Err(e);
                }
            }
        }
        Ok(if all {
            Reservation::Done
        } else {
            Reservation::Unsupported
        })
    }

    fn stop_filling(&self) {
        self.stop_filling.store(true, Ordering::Relaxed);
    }

    fn sync(&self) -> io::Result<()> {
        let _one = self.flushing.lock().expect("flush lock poisoned");
        let all: Vec<usize> = (0..self.files.len()).collect();
        self.flush(&all)?;
        self.parts.sync()
    }

    fn sync_files(&self, files: &[usize]) -> io::Result<()> {
        let _one = self.flushing.lock().expect("flush lock poisoned");
        let parts = files.iter().any(|&i| {
            self.files[i]
                .placement
                .read()
                .expect("placement lock poisoned")
                .placement
                == Placement::Parts
        });
        self.flush(files)?;
        if parts {
            self.parts.sync()?;
        }
        Ok(())
    }

    fn linked(&self) -> Vec<bool> {
        self.files
            .iter()
            .map(|f| f.linked.load(Ordering::Acquire))
            .collect()
    }

    fn mark_linked(&self, files: &[usize]) {
        self.set_linked(files);
    }

    fn replace_file(
        &self,
        file: usize,
        swap: &mut dyn FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let slot = self
            .files
            .get(file)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, text!("no such file")))?;
        // Every read and write of the file holds the placement lock for reading, so holding
        // it for writing keeps them all out; the unshare lock keeps out a write that is
        // breaking a link.
        let spot = slot.placement.write().expect("placement lock poisoned");
        if spot.placement != Placement::Save {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                text!("the file isn't in the save directory"),
            ));
        }
        let _one_writer = slot.unshare.lock().expect("unshare lock poisoned");
        self.close(file);
        let result = swap(&self.save_path(file, &spot));
        self.close(file);
        self.note_written(file, 0..self.layout.files()[file].length);
        self.note_end(file);
        if result.is_ok() {
            slot.linked.store(true, Ordering::Release);
        }
        result
    }

    fn adopt(&self, file: usize, from: &Path, how: AdoptMode) -> io::Result<Adopted> {
        let spot = self.files[file]
            .placement
            .write()
            .expect("placement lock poisoned");
        if spot.placement != Placement::Save || self.layout.files()[file].pad {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                text!("only a file in the save directory can be adopted"),
            ));
        }
        let _one_writer = self.files[file]
            .unshare
            .lock()
            .expect("unshare lock poisoned");
        let path = &self.save_path(file, &spot);
        self.close(file);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Make it beside the target, then rename over it, so a half-made file never sits
        // at the path.
        let tmp = beside(path, "apitorrent-adopt");
        let _ = std::fs::remove_file(&tmp);
        let done = if how.hard_link && std::fs::hard_link(from, &tmp).is_ok() {
            Adopted::HardLink
        } else if reflink_copy::reflink(from, &tmp).is_ok() {
            Adopted::Reflink
        } else if how.allow_copy {
            if let Err(e) = std::fs::copy(from, &tmp) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            Adopted::Copy
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                text!("neither a link nor a clone works here, and copies are off"),
            ));
        };
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        self.files[file]
            .linked
            .store(done == Adopted::HardLink, Ordering::Release);
        self.note_written(file, 0..self.layout.files()[file].length);
        self.note_end(file);
        drop(spot);
        Ok(done)
    }

    fn delete(&self, save_files: Option<&HashSet<usize>>) -> io::Result<()> {
        self.stop_moves();
        let _one_at_a_time = self.moving.lock().expect("moving lock poisoned");
        let mut first_error = None;
        let save_root = self.root_of(Placement::Save);
        let held_root = self.root_of(Placement::Held);
        for i in 0..self.files.len() {
            let spot = self.files[i]
                .placement
                .write()
                .expect("placement lock poisoned");
            self.close(i);
            let save = save_files
                .is_some_and(|keep| !keep.contains(&i))
                .then(|| (self.save_path(i, &spot), &save_root));
            let held = Some((self.held_path_of(i, &spot), &held_root));
            for (path, root) in [save, held].into_iter().flatten() {
                match std::fs::remove_file(&path) {
                    Ok(()) => prune_empty_dirs(&path, root),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        first_error.get_or_insert(e);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir(&held_root);
        if let Err(e) = self.parts.delete() {
            first_error.get_or_insert(e);
        }
        if let Err(e) = crate::partial::remove(&crate::partial::path_for(self.parts.path())) {
            first_error.get_or_insert(e);
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl Drop for FileStorage {
    fn drop(&mut self) {
        self.pool.remove_all(self.id);
    }
}

/// Flush the written data of `handles`, many at once. A filesystem commits flushes that
/// overlap together: on an ext4 SSD, 1,000 files of 2 MiB flushed one at a time took
/// 19.6 s, and 64 at a time 1.5 s.
fn sync_together(handles: &[Arc<File>]) -> io::Result<()> {
    const AT_ONCE: usize = 64;
    if handles.len() <= 1 {
        return handles.first().map_or(Ok(()), |h| h.sync_data());
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        let flushers: Vec<_> = (0..AT_ONCE.min(handles.len()))
            .map(|_| {
                s.spawn(|| {
                    while let Some(h) = handles.get(next.fetch_add(1, Ordering::Relaxed)) {
                        h.sync_data()?;
                    }
                    Ok(())
                })
            })
            .collect();
        flushers
            .into_iter()
            .try_for_each(|f| f.join().expect("flush thread panicked"))
    })
}

/// Take Windows' read-only mark off a file, which µTorrent puts on finished ones. Returns
/// whether it had one. Elsewhere being read-only is a matter of permissions, which are left
/// as they are.
fn make_writable(path: &Path) -> io::Result<bool> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    if !cfg!(windows) || !permissions.readonly() {
        return Ok(false);
    }
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "only on Windows, where it clears the attribute and nothing else"
    )]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)?;
    Ok(true)
}

/// Flush a copy just made of a file. Copying keeps the read-only mark, and a file has to be
/// open for writing to be flushed.
pub fn flush_copy(path: &Path) -> io::Result<()> {
    make_writable(path)?;
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Where a file's new content is made before it takes the file's place: in the same folder,
/// under a name of its own that ends in `.ending`. `a.mkv` and `a.nfo` can be replaced at the same
/// time, so it goes by the whole name, and by a hash of it, since a longer name may not fit.
pub fn beside(path: &Path, ending: &str) -> PathBuf {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut h = DefaultHasher::new();
    path.file_name().hash(&mut h);
    path.with_file_name(format!(".{:016x}.{ending}", h.finish()))
}

/// Open a file for reading and writing, creating it (and its directory) if needed. A new
/// file is made sparse on Windows; see [`set_sparse`].
pub(crate) fn open_or_create(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let f = open_plain(path)?;
    if f.metadata()?.len() == 0 {
        set_sparse(&f);
    }
    Ok(f)
}

/// Open a file for reading and writing, making it if it isn't there, and leave it as it is.
fn open_plain(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Mark a file sparse, so writing far past its end doesn't make NTFS zero-fill the gap
/// first. Pieces arrive in random order, and without this the first write near the end of
/// a large file blocks for as long as it takes to write gigabytes of zeros. Other
/// platforms' filesystems leave holes on their own. Failure (FAT32, exFAT, some network
/// shares) is harmless: writes still work, just slower.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn set_sparse(f: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;

    let mut returned = 0u32;
    // SAFETY: the handle is a valid open file for the duration of the call; with no input
    // buffer FSCTL_SET_SPARSE sets the flag, and there is no output buffer or OVERLAPPED.
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "could not make a file sparse");
    }
}

#[cfg(not(windows))]
pub fn set_sparse(_: &File) {}

/// Remove the now-empty directories between `path` and `root` (both excluded).
fn prune_empty_dirs(path: &Path, root: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// On Windows, use the verbatim `\\?\` form so paths longer than `MAX_PATH` work.
///
/// A verbatim path skips Windows' own normalisation, so the path is first made absolute
/// and normalised: `/` becomes `\`, and `.` and `..` are resolved. Prefixing a path like
/// `C:/downloads/x` as-is would make `/` part of a file name, and every open would fail.
#[cfg(windows)]
pub(crate) fn long_path(p: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let Ok(abs) = std::path::absolute(p) else {
        return p.to_path_buf();
    };
    let wide: Vec<u16> = abs.as_os_str().encode_wide().collect();
    let bs = u16::from(b'\\');
    let (question, dot) = (u16::from(b'?'), u16::from(b'.'));
    // Already verbatim (`\\?\`) or a device path (`\\.\`).
    if wide.len() >= 4
        && wide[0] == bs
        && wide[1] == bs
        && (wide[2] == question || wide[2] == dot)
        && wide[3] == bs
    {
        return abs;
    }
    let mut out: Vec<u16> = Vec::with_capacity(wide.len() + 8);
    if wide.starts_with(&[bs, bs]) {
        out.extend(r"\\?\UNC\".encode_utf16());
        out.extend_from_slice(&wide[2..]);
    } else {
        out.extend(r"\\?\".encode_utf16());
        out.extend_from_slice(&wide);
    }
    PathBuf::from(OsString::from_wide(&out))
}

#[cfg(not(windows))]
pub(crate) fn long_path(p: &Path) -> PathBuf {
    p.to_path_buf()
}

#[cfg(unix)]
pub fn read_exact_at(f: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(buf, offset)
}

#[cfg(unix)]
pub fn write_all_at(f: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, offset)
}

#[cfg(windows)]
pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match f.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn write_all_at(f: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match f.seek_write(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

    fn pool() -> Arc<FilePool> {
        Arc::new(FilePool::new(64))
    }

    fn paths(save: &Path) -> StoragePaths {
        StoragePaths {
            save: save.to_path_buf(),
            held: save.join(".held"),
            parts: save.join(".parts"),
        }
    }

    #[test]
    fn write_then_read_across_files_and_pads() {
        let bytes = TorrentBuilder::new("t", Version::Hybrid)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&["a"], vec![1; 20_000]))
            .file(FileSource::from_bytes(&["b"], vec![2; 5_000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::from_info(&t.info);
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(&paths(dir.path()), layout.clone(), &rel, None, pool());

        // Write the whole piece space, pads included (their bytes are skipped).
        let mut space = vec![0u8; usize::try_from(layout.total_length()).unwrap()];
        for f in &t.info.files {
            let start = usize::try_from(f.offset).unwrap();
            let end = start + usize::try_from(f.length).unwrap();
            let fill = if f.is_pad() {
                0
            } else if f.path.last().unwrap() == "a" {
                1
            } else {
                2
            };
            space[start..end].fill(fill);
        }
        for piece in 0..layout.piece_count() {
            let off = layout.piece_offset(piece);
            let size = layout.piece_size(piece) as usize;
            let start = usize::try_from(off).unwrap();
            s.write(off, &space[start..start + size]).unwrap();
        }
        s.sync().unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("t").join("a")).unwrap(),
            vec![1; 20_000]
        );
        assert_eq!(
            std::fs::read(dir.path().join("t").join("b")).unwrap(),
            vec![2; 5_000]
        );

        let mut back = vec![0xaa; space.len()];
        s.read(0, &mut back).unwrap();
        assert_eq!(back, space);

        let sizes = s.file_sizes();
        assert_eq!(sizes[0], Some(20_000));
        assert_eq!(sizes[1], None, "the pad file is never created");
    }

    /// More files than the pool keeps open, across two torrents: each I/O opens its file
    /// again as needed, and a flush reaches files the pool has closed.
    #[test]
    fn files_past_the_pools_capacity_are_opened_again() {
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&["a"], vec![1; 20_000]))
            .file(FileSource::from_bytes(&["b"], vec![2; 20_000]))
            .file(FileSource::from_bytes(&["c"], vec![3; 20_000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let layout = Layout::from_info(&t.info);
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let pool = Arc::new(FilePool::new(2));
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let stores: Vec<FileStorage> = dirs
            .iter()
            .map(|d| FileStorage::new(&paths(d.path()), layout.clone(), &rel, None, pool.clone()))
            .collect();
        let space: Vec<u8> = [1u8, 2, 3]
            .iter()
            .flat_map(|&b| std::iter::repeat_n(b, 20_000))
            .collect();
        for s in &stores {
            s.write(0, &space).unwrap();
            assert!(pool.open_count() <= 2);
        }
        for s in &stores {
            assert!(
                s.files.iter().all(|f| f.dirty.load(Ordering::Acquire)),
                "every file waits for a flush, open or not"
            );
            s.sync().unwrap();
            assert!(s.files.iter().all(|f| !f.dirty.load(Ordering::Acquire)));
            let mut back = vec![0u8; space.len()];
            s.read(0, &mut back).unwrap();
            assert_eq!(back, space);
            assert!(pool.open_count() <= 2);
        }
        drop(stores);
        assert_eq!(pool.open_count(), 0, "a dropped storage closes its files");
    }

    /// Found in the first real-world test: a save path written with `/` (as a web UI or
    /// config file sends it) failed every write on Windows.
    #[test]
    fn save_path_with_forward_slashes_and_dot_dot() {
        let bytes = TorrentBuilder::new("t.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![7; 1000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let odd = format!("{}/sub/../sub", dir.path().display()).replace('\\', "/");
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(
            &paths(Path::new(&odd)),
            Layout::from_info(&t.info),
            &rel,
            None,
            pool(),
        );
        s.write(0, &[7; 1000]).unwrap();
        s.sync().unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("sub").join("t.bin")).unwrap(),
            vec![7; 1000]
        );
    }

    /// Writing near the end of a new file must not zero-fill everything before it.
    #[cfg(windows)]
    #[test]
    fn new_files_are_sparse() {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big");
        let f = open_or_create(&path).unwrap();
        write_all_at(&f, b"end", 4 << 30).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len(), (4 << 30) + 3);
        assert_ne!(meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE, 0);
    }

    #[cfg(windows)]
    #[test]
    fn long_path_forms() {
        assert_eq!(
            long_path(Path::new("C:/a/b/../c")),
            Path::new(r"\\?\C:\a\c")
        );
        assert_eq!(
            long_path(Path::new(r"\\server\share\x")),
            Path::new(r"\\?\UNC\server\share\x")
        );
        assert_eq!(long_path(Path::new(r"\\?\C:\a")), Path::new(r"\\?\C:\a"));
    }

    /// A file hard-linked from another torrent is never changed through the link: equal
    /// bytes are skipped, and different bytes first give this torrent its own copy.
    #[test]
    fn linked_files_are_copy_on_write() {
        let other = tempfile::tempdir().unwrap();
        let mine = tempfile::tempdir().unwrap();
        copy_on_write_case(other.path(), mine.path());
    }

    /// The same on the cloning volume CI mounts (`APITORRENT_REFLINK_DIR`, Btrfs or XFS),
    /// where the private copy is made by a reflink. Without the variable it runs in the
    /// system temp directory, which may only copy.
    #[test]
    fn unsharing_a_linked_file_reflinks_where_the_volume_clones() {
        let root = match std::env::var_os("APITORRENT_REFLINK_DIR") {
            Some(d) => {
                let root = tempfile::tempdir_in(d).unwrap();
                let probe = root.path().join("probe");
                std::fs::write(&probe, b"probe").unwrap();
                reflink_copy::reflink(&probe, root.path().join("probe-clone"))
                    .expect("APITORRENT_REFLINK_DIR should be on a volume that clones");
                root
            }
            None => tempfile::tempdir().unwrap(),
        };
        let (other, mine) = (root.path().join("other"), root.path().join("mine"));
        std::fs::create_dir(&other).unwrap();
        std::fs::create_dir(&mine).unwrap();
        copy_on_write_case(&other, &mine);
    }

    fn copy_on_write_case(other: &Path, mine: &Path) {
        let bytes = TorrentBuilder::new("x.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![5; 40_000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let original = other.join("x.bin");
        std::fs::write(&original, vec![5u8; 40_000]).unwrap();
        std::fs::hard_link(&original, mine.join("x.bin")).unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(&paths(mine), Layout::from_info(&t.info), &rel, None, pool());
        s.set_linked(&[0]);

        s.write(0, &[5; 16 * 1024]).unwrap();
        assert_eq!(s.linked(), [true], "equal bytes keep the link");

        s.write(16 * 1024, &[9; 16 * 1024]).unwrap();
        s.sync().unwrap();
        assert_eq!(s.linked(), [false]);
        let mut expected = vec![5u8; 40_000];
        expected[16 * 1024..32 * 1024].fill(9);
        assert_eq!(std::fs::read(mine.join("x.bin")).unwrap(), expected);
        assert_eq!(
            std::fs::read(&original).unwrap(),
            vec![5u8; 40_000],
            "the other torrent's file is untouched"
        );
    }

    /// Two linked files that differ only in their extension, each given its own copy at the same
    /// time: neither gets the other's bytes, and no file that was there changes.
    #[test]
    fn files_with_the_same_stem_are_unshared_apart() {
        const PIECE: usize = 16 * 1024;
        const VIDEO: usize = 64 * PIECE;
        let bytes = TorrentBuilder::new("x", Version::V1)
            .piece_length(PIECE as u64)
            .file(FileSource::from_bytes(&["a.mkv"], vec![5; VIDEO]))
            .file(FileSource::from_bytes(&["a.nfo"], vec![6; PIECE]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        for _ in 0..20 {
            let root = tempfile::tempdir().unwrap();
            let (other, mine) = (root.path().join("other"), root.path().join("mine"));
            for dir in [&other, &mine] {
                std::fs::create_dir_all(dir.join("x")).unwrap();
            }
            let theirs = [("x/a.mkv", vec![5u8; VIDEO]), ("x/a.nfo", vec![6; PIECE])];
            for (name, bytes) in &theirs {
                std::fs::write(other.join(name), bytes).unwrap();
                std::fs::hard_link(other.join(name), mine.join(name)).unwrap();
            }
            let s = FileStorage::new(
                &paths(&mine),
                Layout::from_info(&t.info),
                &rel,
                None,
                pool(),
            );
            s.set_linked(&[0, 1]);
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                for (at, byte) in [(0, 8), (VIDEO, 9)] {
                    let (s, start) = (&s, &start);
                    scope.spawn(move || {
                        start.wait();
                        s.write(at as u64, &[byte; PIECE]).unwrap();
                    });
                }
            });
            s.sync().unwrap();
            assert_eq!(s.linked(), [false, false]);
            let mut video = vec![5u8; VIDEO];
            video[..PIECE].fill(8);
            assert!(std::fs::read(mine.join("x/a.mkv")).unwrap() == video);
            assert!(std::fs::read(mine.join("x/a.nfo")).unwrap() == [9; PIECE]);
            for (name, bytes) in &theirs {
                assert!(&std::fs::read(other.join(name)).unwrap() == bytes);
            }
            assert_eq!(std::fs::read_dir(mine.join("x")).unwrap().count(), 2);
        }
    }

    /// Replacing an open file: the swap runs on the closed file, later reads see the new
    /// file, success marks it linked, and a failed swap leaves it as it was.
    #[test]
    fn replacing_a_file_closes_it_and_marks_it_linked() {
        let bytes = TorrentBuilder::new("x.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![5; 40_000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(
            &paths(dir.path()),
            Layout::from_info(&t.info),
            &rel,
            None,
            pool(),
        );
        let path = dir.path().join("x.bin");
        std::fs::write(&path, vec![5u8; 40_000]).unwrap();
        let other = dir.path().join("keeper.bin");
        std::fs::write(&other, vec![6u8; 40_000]).unwrap();
        let mut buf = [0u8; 16];
        s.read(0, &mut buf).unwrap();
        assert_eq!(buf, [5; 16]);

        let err = s
            .replace_file(0, &mut |_| Err(io::Error::other("injected")))
            .unwrap_err();
        assert_eq!(err.to_string(), "injected");
        assert_eq!(s.linked(), [false], "a failed swap marks nothing");
        s.read(0, &mut buf).unwrap();
        assert_eq!(buf, [5; 16]);

        s.replace_file(0, &mut |p| {
            let tmp = p.with_extension("tmp");
            std::fs::hard_link(&other, &tmp)?;
            std::fs::rename(&tmp, p)
        })
        .unwrap();
        assert_eq!(s.linked(), [true]);
        s.read(0, &mut buf).unwrap();
        assert_eq!(buf, [6; 16], "reads open the new file");
    }

    #[allow(clippy::cast_possible_truncation)] // a pattern
    fn storage_of(files: &[(&str, usize)], dir: &Path) -> (FileStorage, Vec<u8>) {
        let mut b = TorrentBuilder::new("t", Version::V1).piece_length(16 * 1024);
        let mut all = Vec::new();
        for (n, &(name, len)) in files.iter().enumerate() {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 7 + n) as u8 | 1).collect();
            b = b.file(FileSource::from_bytes(&[name], bytes.clone()));
            all.extend(bytes);
        }
        let t = Torrent::from_bytes(&b.build().unwrap()).unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(&paths(dir), Layout::from_info(&t.info), &rel, None, pool());
        (s, all)
    }

    /// What is written to a file while it is copied to another volume is in the copy.
    #[test]
    fn writes_go_on_while_a_file_is_copied() {
        const PIECE: usize = 16 * 1024;
        const PIECES: usize = 512;
        let dir = tempfile::tempdir().unwrap();
        let (s, mut all) = storage_of(&[("big.bin", PIECES * PIECE), ("z.bin", 10)], dir.path());
        s.write(0, &all).unwrap();
        let places = [
            dir.path().join("one").join("big.bin"),
            dir.path().join("two").join("big.bin"),
        ];
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut round = 0usize;
                let mut written = Vec::new();
                while !done.load(Ordering::Relaxed) {
                    round += 1;
                    let at = (round * 37 % PIECES) * PIECE;
                    let byte = u8::try_from(round % 255).unwrap() + 1;
                    s.write(at as u64, &[byte; PIECE]).unwrap();
                    let mut back = vec![0; PIECE];
                    s.read(at as u64, &mut back).unwrap();
                    assert!(back == [byte; PIECE], "reads see what was written");
                    written.push((at, byte));
                }
                written
            });
            for i in 0..12 {
                moves::crash::copying(|| s.relocate(0, &places[i % 2])).unwrap();
            }
            done.store(true, Ordering::Relaxed);
            let written = writer.join().unwrap();
            assert!(!written.is_empty());
            for (at, byte) in written {
                all[at..at + PIECE].fill(byte);
            }
        });
        let mut back = vec![0; all.len()];
        s.read(0, &mut back).unwrap();
        assert!(back == all, "nothing was lost");
        assert!(std::fs::read(&places[1]).unwrap() == all[..PIECES * PIECE]);
        assert!(!places[0].exists());
    }

    /// A stopped copy leaves the file where it was, and nothing else.
    #[test]
    fn a_stopped_copy_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (s, all) = storage_of(&[("a.bin", 40_000), ("z.bin", 10)], dir.path());
        s.write(0, &all).unwrap();
        let to = dir.path().join("new").join("a.bin");
        s.stop_moves();
        let err = moves::crash::copying(|| s.relocate(0, &to)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!dir.path().join("new").exists());
        let mut back = vec![0; all.len()];
        s.read(0, &mut back).unwrap();
        assert!(back == all);
    }

    /// Renaming follows the file wherever it is: in the save directory, held, or only in
    /// the part store. A file that isn't the torrent's is never replaced.
    #[test]
    fn renaming_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (s, all) = storage_of(&[("a.bin", 40_000), ("b.bin", 40_000)], dir.path());
        s.write(0, &all).unwrap();
        let read = || {
            let mut back = vec![0; all.len()];
            s.read(0, &mut back).map(|()| back == all)
        };
        let d = &dir.path().join("t");
        let held = &dir.path().join(".held").join("t");
        s.rename(
            0,
            &d.join("x").join("new.bin"),
            &held.join("x").join("new.bin"),
        )
        .unwrap();
        assert!(d.join("x/new.bin").exists() && !d.join("a.bin").exists());
        assert!(read().unwrap());

        // Held: the held copy gets the name, and comes back with it.
        s.set_placement(0, Placement::Held, &[]).unwrap();
        assert!(held.join("x/new.bin").exists());
        s.rename(0, &d.join("y.bin"), &held.join("y.bin")).unwrap();
        assert!(held.join("y.bin").exists() && !held.join("x").exists());
        assert!(!d.join("y.bin").exists());
        s.set_placement(0, Placement::Save, &[]).unwrap();
        assert!(d.join("y.bin").exists());
        assert!(read().unwrap());

        // Taken, by someone else or by the torrent itself.
        std::fs::write(d.join("theirs"), b"theirs").unwrap();
        for to in ["theirs", "b.bin"] {
            let err = s.rename(0, &d.join(to), &held.join("t")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(std::fs::read(d.join("theirs")).unwrap(), b"theirs");
        assert!(read().unwrap());

        // A held file whose place someone took meanwhile stays held.
        s.set_placement(1, Placement::Held, &[]).unwrap();
        std::fs::write(d.join("b.bin"), b"theirs").unwrap();
        s.set_placement(1, Placement::Save, &[]).unwrap_err();
        assert_eq!(std::fs::read(d.join("b.bin")).unwrap(), b"theirs");
        assert!(read().unwrap(), "read from the held area");

        // Not a file at all: only the name changes.
        s.set_placement(1, Placement::Parts, &[]).unwrap();
        s.rename(1, &d.join("c.bin"), &held.join("c.bin")).unwrap();
        assert_eq!(s.path(1), long_path(&d.join("c.bin")));
        assert!(!d.join("c.bin").exists());
    }

    /// Finished files can be read-only (µTorrent marks them so): they read as any other, and
    /// are only written to when a piece has to be.
    #[test]
    fn read_only_files_can_be_read_and_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let (s, all) = storage_of(&[("a.bin", 40_000), ("b.bin", 40_000)], dir.path());
        s.write(0, &all).unwrap();
        s.sync().unwrap();
        s.close_all();
        let path = dir.path().join("t").join("a.bin");
        let read_only = || std::fs::metadata(&path).unwrap().permissions().readonly();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();
        let mut back = vec![0; all.len()];
        s.read(0, &mut back).unwrap();
        assert!(back == all);
        assert!(read_only(), "reading changes nothing");
        if cfg!(windows) {
            s.write(0, &[9; 100]).unwrap();
            s.sync().unwrap();
            s.read(0, &mut back).unwrap();
            assert_eq!(back[..100], [9; 100]);
            assert!(back[100..] == all[100..]);
        }
        s.delete(Some(&HashSet::new())).unwrap();
        assert!(!path.exists());
    }

    /// Adopting replaces whatever the file held. A hard-linked adoption is copy-on-write
    /// afterwards; without a link it is a private file.
    #[test]
    fn adopting_a_file_links_or_copies_it() {
        let bytes = TorrentBuilder::new("x.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![5; 40_000]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let other = tempfile::tempdir().unwrap();
        let original = other.path().join("source.bin");
        std::fs::write(&original, vec![5u8; 40_000]).unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        for hard_link in [true, false] {
            let mine = tempfile::tempdir().unwrap();
            // A sparse leftover with nothing verified in it.
            std::fs::write(mine.path().join("x.bin"), vec![0u8; 100]).unwrap();
            let s = FileStorage::new(
                &paths(mine.path()),
                Layout::from_info(&t.info),
                &rel,
                None,
                pool(),
            );
            let mode = AdoptMode {
                hard_link,
                allow_copy: true,
            };
            let how = s.adopt(0, &original, mode).unwrap();
            assert_eq!(how == Adopted::HardLink, hard_link);
            assert_eq!(s.linked(), [hard_link]);
            assert_eq!(
                std::fs::read(mine.path().join("x.bin")).unwrap(),
                vec![5u8; 40_000]
            );
            s.write(0, &[9; 16 * 1024]).unwrap();
            s.sync().unwrap();
            assert_eq!(
                std::fs::read(&original).unwrap(),
                vec![5u8; 40_000],
                "the source never changes"
            );
        }
        let mine = tempfile::tempdir().unwrap();
        let s = FileStorage::new(
            &paths(mine.path()),
            Layout::from_info(&t.info),
            &rel,
            Some(&[Placement::Parts]),
            pool(),
        );
        let mode = AdoptMode {
            hard_link: true,
            allow_copy: true,
        };
        assert!(s.adopt(0, &original, mode).is_err(), "not in the save path");
    }

    /// Three files of 1 MiB, the second in a folder of its own.
    fn three(save: &Path) -> FileStorage {
        let mut b = TorrentBuilder::new("t", Version::V1).piece_length(64 * 1024);
        for path in [&["a"][..], &["dir", "b"], &["z"]] {
            b = b.file(FileSource::from_bytes(path, vec![1; 1 << 20]));
        }
        let t = Torrent::from_bytes(&b.build().unwrap()).unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let layout = Layout::from_info(&t.info);
        let mut s = FileStorage::new(&paths(save), layout, &rel, None, pool());
        s.set_reserves(true);
        s
    }

    fn has_its_space(path: &Path) -> bool {
        let f = File::open(path).unwrap();
        let meta = f.metadata().unwrap();
        meta.len() == 1 << 20 && reserve::missing(&f, &meta, 1 << 20).unwrap() == 0
    }

    #[test]
    fn reserving_takes_the_space_of_the_files_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        assert_eq!(s.reserve(&[0, 1], false).unwrap(), Reservation::Done);
        assert!(has_its_space(&s.path(0)) && has_its_space(&s.path(1)));
        assert!(!s.path(2).exists());
        s.write(2 << 16, &vec![5; 1 << 16]).unwrap();
        assert_eq!(s.reserve(&[0, 1, 2], false).unwrap(), Reservation::Done);
        let mut buf = vec![0; 1 << 16];
        s.read(2 << 16, &mut buf).unwrap();
        assert_eq!(buf, vec![5; 1 << 16]);
        s.read(1 << 16, &mut buf).unwrap();
        assert_eq!(buf, vec![0; 1 << 16], "never what was on the disk before");
        // One made by a write gets its space too.
        std::fs::remove_file(s.path(2)).unwrap();
        s.write((2 << 20) + (1 << 19), &vec![6; 1 << 16]).unwrap();
        assert!(has_its_space(&s.path(2)));
    }

    #[test]
    fn without_room_nothing_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        s.pool.reserves.set_floor(1 << 60);
        let Reservation::NoRoom { needed, floor, .. } = s.reserve(&[0, 1, 2], false).unwrap()
        else {
            panic!("there is no such disk");
        };
        assert_eq!((needed, floor), (3 << 20, 1 << 60));
        // Only looking makes nothing either way.
        assert!(matches!(
            s.reserve(&[0], true).unwrap(),
            Reservation::NoRoom { .. }
        ));
        s.pool.reserves.set_floor(0);
        assert_eq!(s.reserve(&[0], true).unwrap(), Reservation::Done);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        // What has its space already needs no more.
        s.pool.reserves.set_floor(0);
        assert_eq!(s.reserve(&[0], false).unwrap(), Reservation::Done);
        s.pool.reserves.set_floor(1 << 60);
        assert_eq!(s.reserve(&[0], false).unwrap(), Reservation::Done);
    }

    /// The disk fills up at the third file: the ones made go, and one that was there is as it
    /// was.
    #[test]
    fn a_full_disk_leaves_nothing_half_made() {
        use io::ErrorKind::StorageFull;
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        std::fs::create_dir_all(s.path(0).parent().unwrap()).unwrap();
        std::fs::write(s.path(0), [7; 5000]).unwrap();
        reserve::inject::plan(&[None, None, Some(StorageFull)]);
        assert_eq!(
            s.reserve(&[0, 1, 2], false).unwrap_err().kind(),
            StorageFull
        );
        assert_eq!(std::fs::read(s.path(0)).unwrap(), [7; 5000]);
        assert!(!s.path(1).parent().unwrap().exists());
        assert!(!s.path(2).exists());
        // What was written meanwhile stays, up to its end.
        assert_eq!(s.reserve(&[1], false).unwrap(), Reservation::Done);
        s.write((1 << 20) + (1 << 16), &vec![8; 1 << 16]).unwrap();
        s.undo_reserve(&Undo {
            file: 1,
            before: None,
            made: Vec::new(),
        });
        let left = std::fs::read(s.path(1)).unwrap();
        assert_eq!(left.len(), 2 << 16);
        assert!(left[1 << 16..].iter().all(|&b| b == 8));
    }

    #[test]
    fn where_it_cant_be_done_files_grow_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        reserve::inject::plan(&[Some(io::ErrorKind::Unsupported)]);
        assert_eq!(s.reserve(&[0, 1], false).unwrap(), Reservation::Unsupported);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(s.reserve(&[1], false).unwrap(), Reservation::Unsupported);
        s.write(0, &vec![3; 1 << 16]).unwrap();
        assert_eq!(std::fs::metadata(s.path(0)).unwrap().len(), 1 << 16);
    }

    #[test]
    fn another_torrents_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        let theirs = dir.path().join("theirs");
        std::fs::write(&theirs, [4; 3000]).unwrap();
        std::fs::create_dir_all(s.path(0).parent().unwrap()).unwrap();
        std::fs::hard_link(&theirs, s.path(0)).unwrap();
        s.mark_linked(&[0]);
        assert_eq!(s.reserve(&[0], false).unwrap(), Reservation::Done);
        assert_eq!(std::fs::read(&theirs).unwrap(), [4; 3000]);
    }

    /// Between two disks, and into another folder on the same one.
    #[test]
    fn a_reserved_file_keeps_its_space_when_it_moves() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        assert_eq!(s.reserve(&[0, 1], false).unwrap(), Reservation::Done);
        s.write(5 << 16, &vec![5; 1 << 16]).unwrap();
        let there = dir.path().join("other").join("a");
        moves::crash::copying(|| s.relocate(0, &there)).unwrap();
        assert!(has_its_space(&there));
        s.write(9 << 16, &vec![9; 1 << 16]).unwrap();
        s.relocate(1, &dir.path().join("other").join("b")).unwrap();
        assert!(has_its_space(&s.path(1)));
        let mut want = vec![0; 1 << 20];
        want[5 << 16..6 << 16].fill(5);
        want[9 << 16..10 << 16].fill(9);
        assert!(std::fs::read(&there).unwrap() == want);
        // Held and selected again.
        s.set_placement(0, Placement::Held, &[]).unwrap();
        s.set_placement(0, Placement::Save, &[]).unwrap();
        assert!(has_its_space(&there));
    }

    /// The bytes of a skipped file go from the part store into a file with all its space.
    #[test]
    fn a_file_from_the_part_store_gets_its_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = three(dir.path());
        s.set_placement(1, Placement::Parts, &[]).unwrap();
        s.write(1 << 20, &vec![2; 1 << 16]).unwrap();
        assert_eq!(
            s.reserve(&[1], false).unwrap(),
            Reservation::Done,
            "nothing to do"
        );
        assert!(!s.path(1).exists());
        s.set_placement(1, Placement::Save, &[]).unwrap();
        assert!(has_its_space(&s.path(1)));
        let bytes = std::fs::read(s.path(1)).unwrap();
        assert!(bytes[..1 << 16].iter().all(|&b| b == 2));
        assert!(bytes[1 << 16..].iter().all(|&b| b == 0));
    }

    #[test]
    fn reading_missing_files_fails_cleanly() {
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![1; 100]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let rel: Vec<Vec<String>> = t.info.files.iter().map(|f| f.path.clone()).collect();
        let s = FileStorage::new(
            &paths(dir.path()),
            Layout::from_info(&t.info),
            &rel,
            None,
            pool(),
        );
        let mut buf = [0u8; 100];
        assert_eq!(
            s.read(0, &mut buf).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
