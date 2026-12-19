//! Moving files without ever replacing one, and telling afterwards how far a move got.
//!
//! The rename itself refuses when something is already at the new place, so nothing can
//! slip in between a check and the rename. Across volumes a file is copied beside its new
//! place under a name of our own ([`copying_path`]), flushed, renamed, and only then is the
//! original deleted. So at every moment one of the two places holds the whole file, and
//! [`settle`] can tell which after a crash.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::fileid;
use crate::storage::{long_path, set_sparse};

/// The ending of a copy that isn't finished. Only a move makes files with it.
const COPYING: &str = ".apitorrent-moving";

/// The longest file name most filesystems take, in bytes.
const MAX_NAME: usize = 255;

/// How [`move_new`] moved a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    Renamed,
    /// Copied, then the original deleted (across volumes).
    Copied,
}

/// What a file looked like before it moved, to know it again after a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub volume: u64,
    /// As text: JSON numbers don't hold 128 bits.
    #[serde(with = "as_text")]
    pub index: u128,
    pub length: u64,
    /// Last changed, in Unix milliseconds.
    pub modified: i64,
}

mod as_text {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    #[allow(clippy::trivially_copy_pass_by_ref)] // serde's signature
    pub fn serialize<S: Serializer>(v: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        String::deserialize(d)?.parse().map_err(D::Error::custom)
    }
}

impl Mark {
    /// The file at `path` as it is now; `None` when there is none.
    pub fn of(path: &Path) -> Option<Self> {
        let path = long_path(path);
        let meta = std::fs::metadata(&path)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        let id = fileid::identity(&path).ok()?;
        Some(Self {
            volume: id.volume,
            index: id.index,
            length: meta.len(),
            modified: meta.modified().map_or(0, unix_ms),
        })
    }

    fn same_file(&self, other: &Self) -> bool {
        self.volume == other.volume && self.index == other.index
    }

    /// The same size, and the same time as far as filesystems keep it (FAT counts in steps
    /// of two seconds).
    fn looks_like(&self, other: &Self) -> bool {
        self.length == other.length && self.modified.abs_diff(other.modified) <= 2000
    }
}

fn unix_ms(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => i64::try_from(e.duration().as_millis()).map_or(i64::MIN, |ms| -ms),
    }
}

/// Where a copy to `to` is written until it is complete.
pub fn copying_path(to: &Path) -> PathBuf {
    let name = to.file_name().unwrap_or_default();
    if name.len() + COPYING.len() <= MAX_NAME {
        let mut name = name.to_os_string();
        name.push(COPYING);
        return to.with_file_name(name);
    }
    let hash = Sha1::digest(name.as_encoded_bytes());
    let mut short = String::with_capacity(16 + COPYING.len());
    for b in hash.iter().take(8) {
        let _ = std::fmt::Write::write_fmt(&mut short, format_args!("{b:02x}"));
    }
    short.push_str(COPYING);
    to.with_file_name(short)
}

/// Whether anything is at `path`, a broken symbolic link included.
pub fn taken(path: &Path) -> bool {
    std::fs::symlink_metadata(long_path(path)).is_ok()
}

fn already_exists(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} already exists", plain(path)),
    )
}

/// `path` for people: without Windows' `\\?\` prefix.
fn plain(path: &Path) -> String {
    let s = path.display().to_string();
    if let Some(share) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => rest.to_owned(),
        None => s,
    }
}

/// Rename `from` to `to` on one volume, refusing when anything is at `to`. Changing only
/// the case of a name works where names ignore case.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (&long_path(from), &long_path(to));
    // Looking first isn't what keeps a file from being replaced, with one exception: Windows
    // takes another hard link to the same file for the file itself.
    if taken(to) {
        return match alias(from, to) {
            Alias::Name => std::fs::rename(from, to),
            Alias::Folder => Ok(()),
            Alias::No => Err(already_exists(to)),
        };
    }
    rename_no_replace(from, to).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => already_exists(to),
        _ => e,
    })
}

/// Whether both paths name one directory entry: they differ in case only, where names
/// ignore it.
pub fn same_entry(a: &Path, b: &Path) -> bool {
    alias(&long_path(a), &long_path(b)) != Alias::No
}

/// How two paths can name one directory entry, where names ignore case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alias {
    No,
    /// The file name differs in case.
    Name,
    /// Only a folder above it does, so the file is where it should be.
    Folder,
}

fn alias(from: &Path, to: &Path) -> Alias {
    let same = |a: &Path, b: &Path| matches!((fileid::identity(a), fileid::identity(b)), (Ok(a), Ok(b)) if a.same_file(&b));
    let (Some(from_dir), Some(to_dir)) = (from.parent(), to.parent()) else {
        return Alias::No;
    };
    if !same(from, to) || !same(from_dir, to_dir) {
        return Alias::No;
    }
    if from.file_name() == to.file_name() {
        return Alias::Folder;
    }
    // Two hard links of one file in one folder are two entries: then `to` is listed.
    let listed = std::fs::read_dir(to_dir).map_or(true, |entries| {
        entries
            .filter_map(Result::ok)
            .any(|e| Some(e.file_name().as_os_str()) == to.file_name())
    });
    if listed { Alias::No } else { Alias::Name }
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios"
))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // The filesystem (NFS, some FUSE ones) can't do it in one step.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => link_then_unlink(from, to),
        Err(e) => Err(e.into()),
    }
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))
))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    link_then_unlink(from, to)
}

/// Making a hard link refuses when `to` is taken, too. Where there are no hard links
/// either, all that is left is to look first.
#[cfg(unix)]
fn link_then_unlink(from: &Path, to: &Path) -> io::Result<()> {
    use io::ErrorKind as K;
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from).inspect_err(|_| {
            let _ = std::fs::remove_file(to);
        }),
        Err(e) if matches!(e.kind(), K::AlreadyExists | K::CrossesDevices | K::NotFound) => Err(e),
        Err(_) if taken(to) => Err(already_exists(to)),
        Err(_) => std::fs::rename(from, to),
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // Without MOVEFILE_REPLACE_EXISTING it fails when `to` exists.
    // SAFETY: both are null-terminated UTF-16 strings that outlive the call.
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Flush a folder, so the names in it survive a power cut. Not every filesystem can, and
/// Windows has no such call (its renames are written through).
pub fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Make the folders above `path`, and return the ones that weren't there, deepest first.
pub fn create_parents(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut made = Vec::new();
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.as_os_str().is_empty() || taken(d) {
            break;
        }
        made.push(d.to_path_buf());
        dir = d.parent();
    }
    if let Some(d) = made.first() {
        std::fs::create_dir_all(long_path(d))?;
        for above in made.iter().filter_map(|d| d.parent()) {
            sync_dir(above);
        }
    }
    Ok(made)
}

/// Take back folders [`create_parents`] made, as far as they are empty.
pub fn remove_made(made: &[PathBuf]) {
    for d in made {
        if std::fs::remove_dir(long_path(d)).is_err() {
            break;
        }
    }
}

/// Whether a failed rename may work as a copy instead: another volume, or a filesystem that
/// refuses to rename for its own reasons.
fn copy_instead(e: &io::Error) -> bool {
    use io::ErrorKind as K;
    !matches!(
        e.kind(),
        K::AlreadyExists
            | K::NotFound
            | K::PermissionDenied
            | K::StorageFull
            | K::ReadOnlyFilesystem
            | K::NotADirectory
            | K::InvalidFilename
            | K::Interrupted
    )
}

/// The error of a move that was told to stop.
fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "the move was stopped")
}

/// Move the file at `from`, which nothing writes to meanwhile, to `to`, where nothing may
/// be. A failed move leaves it where it was. `cancelled` is asked now and then during a
/// copy; a cancelled move fails with [`io::ErrorKind::Interrupted`].
pub fn move_new(from: &Path, to: &Path, cancelled: &dyn Fn() -> bool) -> io::Result<Moved> {
    let (from, to) = (&long_path(from), &long_path(to));
    let made = create_parents(to)?;
    let result = match rename_only(from, to) {
        Ok(true) => Ok(Moved::Renamed),
        Ok(false) => Copy::start(from, to, cancelled)
            .and_then(|copy| copy.finish(from, to, &[]))
            .map(|()| Moved::Copied),
        Err(e) => Err(e),
    };
    if result.is_err() {
        remove_made(&made);
    }
    result
}

/// Rename `from` to `to`; `false` when it has to be copied instead (and `to` is free).
pub(crate) fn rename_only(from: &Path, to: &Path) -> io::Result<bool> {
    step("rename");
    match across_volumes().map_or_else(|| rename_new(from, to), Err) {
        Ok(()) => {
            step("renamed");
            sync_parents(from, to);
            Ok(true)
        }
        Err(e) if copy_instead(&e) => {
            if taken(to) {
                return Err(already_exists(to));
            }
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

fn sync_parents(from: &Path, to: &Path) {
    if let Some(d) = to.parent() {
        sync_dir(d);
    }
    if from.parent() != to.parent()
        && let Some(d) = from.parent()
    {
        sync_dir(d);
    }
}

/// A file's copy beside its new place, not there yet.
#[derive(Debug)]
pub(crate) struct Copy {
    path: PathBuf,
}

impl Copy {
    /// Copy `from` to [`copying_path`] of `to` and flush it. A leftover there is replaced:
    /// only a move makes files of that name.
    pub(crate) fn start(from: &Path, to: &Path, cancelled: &dyn Fn() -> bool) -> io::Result<Self> {
        let path = copying_path(to);
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let copy = Self { path };
        step("copy");
        let written = copy.fill(from, cancelled);
        step("copied");
        if let Err(e) = written {
            copy.discard();
            return Err(e);
        }
        Ok(copy)
    }

    fn fill(&self, from: &Path, cancelled: &dyn Fn() -> bool) -> io::Result<()> {
        // Two volumes as the rename sees it can still be one filesystem (subvolumes, bind
        // mounts), which may clone. Tests of copying mustn't (macOS always could).
        if across_volumes().is_none() && reflink_copy::reflink(from, &self.path).is_ok() {
            return OpenOptions::new().write(true).open(&self.path)?.sync_all();
        }
        let mut src = File::open(from)?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)?;
        set_sparse(&dst);
        dst.set_len(src.metadata()?.len())?;
        let mut buf = vec![0u8; 1 << 20];
        let mut at = 0u64;
        loop {
            if cancelled() {
                return Err(stopped());
            }
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            // Holes stay holes: an unfinished file may be mostly empty.
            if buf[..n].iter().any(|&b| b != 0) {
                dst.seek(SeekFrom::Start(at))?;
                dst.write_all(&buf[..n])?;
            }
            at += n as u64;
            step("copying");
        }
        dst.sync_all()
    }

    /// Bring the copy up to date with what was `written` to `from` since it started, put it
    /// at `to`, and delete `from`. On failure `from` is untouched and the copy is gone.
    pub(crate) fn finish(self, from: &Path, to: &Path, written: &[Range<u64>]) -> io::Result<()> {
        let ready = self.catch_up(from, written);
        step("caught up");
        if let Err(e) = ready.and_then(|()| rename_new(&self.path, to)) {
            self.discard();
            return Err(e);
        }
        sync_parents(&self.path, to);
        step("in place");
        if let Err(e) = std::fs::remove_file(from) {
            // Two copies would be one too many: take the new one back.
            let _ = std::fs::remove_file(to);
            return Err(io::Error::new(
                e.kind(),
                format!("could not delete the original after copying it: {e}"),
            ));
        }
        step("original deleted");
        sync_parents(from, from);
        Ok(())
    }

    fn catch_up(&self, from: &Path, written: &[Range<u64>]) -> io::Result<()> {
        let mut src = File::open(from)?;
        let meta = src.metadata()?;
        let mut dst = OpenOptions::new().write(true).open(&self.path)?;
        dst.set_len(meta.len())?;
        for r in written {
            src.seek(SeekFrom::Start(r.start))?;
            dst.seek(SeekFrom::Start(r.start))?;
            io::copy(
                &mut Read::by_ref(&mut src).take(r.end.saturating_sub(r.start)),
                &mut dst,
            )?;
        }
        #[cfg(unix)]
        dst.set_permissions(meta.permissions())?;
        if let Ok(t) = meta.modified() {
            // Not every filesystem keeps it. Then a crash right after leaves two copies.
            let _ = dst.set_modified(t);
        }
        dst.sync_all()
    }

    pub(crate) fn discard(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Where a file is after a move that may have been cut short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// At its new place.
    Arrived,
    /// Still at its old one.
    Stayed,
}

/// Find out how far the move of a file from `from` to `to` got, where nothing was at `to`
/// when it began and the file looked like `mark` (`None`: there was no file). Tidies up what
/// the move left: an unfinished copy, or the original of a finished one. A file at `to`
/// that isn't the one that moved is never touched, nor used.
pub fn settle(from: &Path, to: &Path, mark: Option<&Mark>) -> Settled {
    let (from, to) = (&long_path(from), &long_path(to));
    let copying = copying_path(to);
    if let Err(e) = std::fs::remove_file(&copying)
        && e.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(path = %copying.display(), error = %e, "could not delete an unfinished copy");
    }
    let Some(mark) = mark else {
        return if taken(to) {
            Settled::Stayed
        } else {
            Settled::Arrived
        };
    };
    match (Mark::of(from), Mark::of(to)) {
        (Some(_), None) => Settled::Stayed,
        (None, None) => {
            // Neither is there: a drive may be missing. Their folders tell which.
            let dir = |p: &Path| p.parent().is_some_and(Path::is_dir);
            if dir(to) && !dir(from) {
                Settled::Stayed
            } else {
                Settled::Arrived
            }
        }
        (None, Some(there)) => {
            let ours = there.same_file(mark)
                || there.looks_like(mark)
                || (there.length == mark.length && there.volume != mark.volume);
            if ours {
                Settled::Arrived
            } else {
                Settled::Stayed
            }
        }
        (Some(here), Some(there)) => {
            let linked = here.same_file(&there);
            if linked && alias(from, to) != Alias::No {
                // Only the case of a name was to change.
                return match rename_new(from, to) {
                    Ok(()) => Settled::Arrived,
                    Err(_) => Settled::Stayed,
                };
            }
            // The copy got its name, or the second link was made; the original was next.
            let ours = linked || (there.looks_like(mark) && same_samples(from, to));
            if !ours {
                return Settled::Stayed;
            }
            if let Err(e) = std::fs::remove_file(from) {
                tracing::warn!(path = %from.display(), error = %e, "could not delete the original of a moved file");
            }
            Settled::Arrived
        }
    }
}

/// Whether two files of one size hold the same bytes in blocks spread over them. Enough for
/// a file already known by its size and time, without reading all of it.
fn same_samples(a: &Path, b: &Path) -> bool {
    const BLOCK: u64 = 64 * 1024;
    const BLOCKS: u64 = 64;
    let same = || -> io::Result<bool> {
        let (mut a, mut b) = (File::open(a)?, File::open(b)?);
        let last = a.metadata()?.len().saturating_sub(BLOCK);
        let (mut x, mut y) = (Vec::new(), Vec::new());
        for i in 0..BLOCKS {
            let at = last / (BLOCKS - 1) * i + last % (BLOCKS - 1) * i / (BLOCKS - 1);
            for (f, buf) in [(&mut a, &mut x), (&mut b, &mut y)] {
                buf.clear();
                f.seek(SeekFrom::Start(at))?;
                f.take(BLOCK).read_to_end(buf)?;
            }
            if x != y {
                return Ok(false);
            }
        }
        Ok(true)
    };
    same().unwrap_or(false)
}

/// A point where a crash leaves the disk in a state of its own. Tests stop there.
#[cfg(not(test))]
#[inline]
fn step(_: &str) {}

/// Tests make every move a copy, as between two volumes.
#[cfg(not(test))]
#[inline]
fn across_volumes() -> Option<io::Error> {
    None
}

#[cfg(test)]
use crash::{across_volumes, step};

/// Stopping a move at one of its steps, as a crash would: nothing after it runs.
#[cfg(test)]
pub(crate) mod crash {
    use std::cell::Cell;

    thread_local! {
        static AT: Cell<Option<&'static str>> = const { Cell::new(None) };
        static COPY: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn step(name: &str) {
        if AT.get() == Some(name) {
            AT.set(None);
            std::panic::resume_unwind(Box::new("crashed"));
        }
    }

    /// Run `f` with every move a copy, as between two volumes.
    pub(crate) fn copying<T>(f: impl FnOnce() -> T) -> T {
        COPY.set(true);
        let out = f();
        COPY.set(false);
        out
    }

    pub(super) fn across_volumes() -> Option<std::io::Error> {
        COPY.get()
            .then(|| std::io::ErrorKind::CrossesDevices.into())
    }

    /// Run `f` and crash at `at`. Whether it got there.
    pub(crate) fn at(at: &'static str, f: impl FnOnce()) -> bool {
        AT.set(Some(at));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        AT.set(None);
        COPY.set(false);
        result.is_err()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEVER: &dyn Fn() -> bool = &|| false;

    /// More than one block of the copy, with a hole in the middle.
    fn contents() -> Vec<u8> {
        let mut v: Vec<u8> = (0..3usize << 20)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        v[1 << 20..2 << 20].fill(0);
        v
    }

    /// Every file below `dir`, by its path, `/`-separated.
    fn files(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            if e.path().is_dir() {
                out.extend(files(&e.path()).iter().map(|f| format!("{name}/{f}")));
            } else {
                out.push(name);
            }
        }
        out.sort();
        out
    }

    #[test]
    fn moves_by_renaming_or_copying() {
        for copy in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let (from, to) = (t.path().join("a.bin"), t.path().join("x/y/b.bin"));
            std::fs::write(&from, contents()).unwrap();
            let before = Mark::of(&from).unwrap();
            let run = || move_new(&from, &to, NEVER).unwrap();
            let how = if copy { crash::copying(run) } else { run() };
            assert_eq!(how, if copy { Moved::Copied } else { Moved::Renamed });
            assert!(std::fs::read(&to).unwrap() == contents());
            assert!(Mark::of(&to).unwrap().looks_like(&before), "keeps its time");
            assert_eq!(files(t.path()), ["x/y/b.bin"]);
        }
    }

    #[test]
    fn never_replaces_anything() {
        for copy in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let (from, to) = (t.path().join("a"), t.path().join("b"));
            std::fs::write(&from, b"ours").unwrap();
            std::fs::write(&to, b"theirs").unwrap();
            let refused = |to: &Path| {
                let run = || move_new(&from, to, NEVER).unwrap_err();
                if copy { crash::copying(run) } else { run() }
            };
            let err = refused(&to);
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(err.to_string().ends_with("b already exists"), "{err}");
            assert!(!err.to_string().contains(r"\\?\"), "{err}");
            assert_eq!(std::fs::read(&from).unwrap(), b"ours");
            assert_eq!(std::fs::read(&to).unwrap(), b"theirs");
            assert_eq!(files(t.path()), ["a", "b"]);

            // An empty folder, or another link to the very same file, is in the way too.
            let (dir, link) = (t.path().join("dir"), t.path().join("link"));
            std::fs::create_dir(&dir).unwrap();
            refused(&dir);
            std::fs::hard_link(&from, &link).unwrap();
            refused(&link);
            assert!(dir.is_dir() && from.exists() && link.exists());
        }
    }

    #[test]
    fn the_case_of_a_name_can_change() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("Name.bin"), t.path().join("name.BIN"));
        std::fs::write(&from, b"ours").unwrap();
        move_new(&from, &to, NEVER).unwrap();
        assert_eq!(files(t.path()), ["name.BIN"]);
        assert_eq!(std::fs::read(&to).unwrap(), b"ours");
    }

    #[test]
    fn a_failed_or_stopped_move_leaves_nothing_behind() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("a"), t.path().join("new/folder/b"));
        std::fs::write(&from, contents()).unwrap();
        let err = crash::copying(|| move_new(&from, &to, &|| true)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(files(t.path()), ["a"]);
        assert!(!t.path().join("new").exists());
        move_new(&t.path().join("missing"), &to, NEVER).unwrap_err();
        assert!(!t.path().join("new").exists());
    }

    #[test]
    fn long_names_get_a_short_copy() {
        let long = "n".repeat(250);
        let p = copying_path(&Path::new("dir").join(&long));
        assert!(p.file_name().unwrap().len() < 60, "{}", p.display());
        assert_eq!(p.parent(), Some(Path::new("dir")));
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("a"), b"x").unwrap();
        crash::copying(|| move_new(&t.path().join("a"), &t.path().join(&long), NEVER)).unwrap();
        assert_eq!(files(t.path()), [long]);
    }

    /// Whatever step a crash hits, one whole file is left, and it is known which.
    #[test]
    fn a_crash_at_any_step_loses_nothing() {
        use Settled::{Arrived, Stayed};
        let steps = [
            ("rename", false, Stayed),
            ("renamed", false, Arrived),
            ("rename", true, Stayed),
            ("copy", true, Stayed),
            ("copying", true, Stayed),
            ("copied", true, Stayed),
            ("caught up", true, Stayed),
            ("in place", true, Arrived),
            ("original deleted", true, Arrived),
            ("never", true, Arrived),
        ];
        for (at, copy, expected) in steps {
            let t = tempfile::tempdir().unwrap();
            let (from, to) = (t.path().join("a.bin"), t.path().join("new/b.bin"));
            std::fs::write(&from, contents()).unwrap();
            std::fs::write(t.path().join("theirs"), b"theirs").unwrap();
            let mark = Mark::of(&from).unwrap();
            let run = || {
                move_new(&from, &to, NEVER).unwrap();
            };
            let crashed = crash::at(at, || if copy { crash::copying(run) } else { run() });
            assert_eq!(crashed, at != "never", "{at}");
            // Starting may be cut short as well: settling twice says the same.
            for _ in 0..2 {
                assert_eq!(settle(&from, &to, Some(&mark)), expected, "{at}");
            }
            let left = if expected == Arrived {
                "new/b.bin"
            } else {
                "a.bin"
            };
            assert_eq!(files(t.path()), [left, "theirs"], "{at}");
            assert!(std::fs::read(t.path().join(left)).unwrap() == contents());
            if expected == Stayed {
                move_new(&from, &to, NEVER).unwrap();
                assert!(std::fs::read(&to).unwrap() == contents());
            }
        }
    }

    /// A file someone else put at the new place is neither used nor touched, and ours is
    /// kept.
    #[test]
    fn settling_leaves_other_files_alone() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("a"), t.path().join("b"));
        std::fs::write(&from, b"ours").unwrap();
        let mark = Mark::of(&from).unwrap();
        // The same size and time, other bytes.
        std::fs::write(&to, b"them").unwrap();
        let time = std::fs::metadata(&from).unwrap().modified().unwrap();
        let theirs = OpenOptions::new().write(true).open(&to).unwrap();
        theirs.set_modified(time).unwrap();
        drop(theirs);
        assert_eq!(settle(&from, &to, Some(&mark)), Settled::Stayed);
        assert_eq!(std::fs::read(&from).unwrap(), b"ours");
        assert_eq!(std::fs::read(&to).unwrap(), b"them");
        // Ours is gone, and what is there isn't it.
        std::fs::remove_file(&from).unwrap();
        std::fs::write(&to, b"something else").unwrap();
        assert_eq!(settle(&from, &to, Some(&mark)), Settled::Stayed);
        assert_eq!(std::fs::read(&to).unwrap(), b"something else");
        // There never was one of ours.
        assert_eq!(settle(&from, &to, None), Settled::Stayed);
        std::fs::remove_file(&to).unwrap();
        assert_eq!(settle(&from, &to, None), Settled::Arrived);
    }

    /// Two links, as a rename leaves them where the filesystem can't do it in one step.
    #[test]
    fn a_half_made_rename_is_finished() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("a"), t.path().join("b"));
        std::fs::write(&from, b"ours").unwrap();
        let mark = Mark::of(&from).unwrap();
        std::fs::hard_link(&from, &to).unwrap();
        assert_eq!(settle(&from, &to, Some(&mark)), Settled::Arrived);
        assert_eq!(files(t.path()), ["b"]);
        assert_eq!(std::fs::read(&to).unwrap(), b"ours");
    }

    #[test]
    fn a_mark_survives_json() {
        let m = Mark {
            volume: u64::MAX,
            index: u128::MAX,
            length: 1,
            modified: -1,
        };
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Mark>(&json).unwrap(), m);
    }
}
