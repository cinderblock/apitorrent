//! Taking a file's whole space on disk before its data arrives.
//!
//! Each system has a call for it, and none of the calls used here writes the file's bytes:
//! `fallocate` on Linux, `F_PREALLOCATE` on macOS, and on Windows the length of a file that
//! isn't sparse. Some file systems refuse, and some agree and do nothing, so the file is asked
//! afterwards how much it really has. Where the space can't be had, the file stays sparse.
//!
//! What was reserved and not written yet reads as zeros. On Windows, `SetFileValidData` would
//! show what was on the disk before, so it is never used, and [`Tails`] deals with the price of
//! doing without it.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What came of reserving one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// It has all its space.
    Reserved,
    /// The file system can't, or doesn't. Or the file is a sparse one on Windows, which can't
    /// have space it doesn't use.
    Unsupported,
}

/// What came of reserving files with [`crate::storage::Storage::reserve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reservation {
    /// All of them have their space.
    Done,
    /// Some can't have it, and grow as they are written.
    Unsupported,
    /// They don't fit, or leave less free than the floor. Nothing was reserved.
    NoRoom {
        /// What they still need on that disk.
        needed: u64,
        free: u64,
        /// What is to stay free there.
        floor: u64,
    },
}

/// What reserving shares across a session's torrents.
#[derive(Debug, Default)]
pub(crate) struct Reserves {
    /// Bytes to leave free on every disk.
    floor: AtomicU64,
    /// One torrent at a time reserves on a disk, so that two don't count the same free space.
    turns: Mutex<HashMap<u64, Arc<Mutex<()>>>>,
    pub(crate) tails: Tails,
}

impl Reserves {
    pub(crate) fn floor(&self) -> u64 {
        self.floor.load(Ordering::Relaxed)
    }

    pub(crate) fn set_floor(&self, bytes: u64) {
        self.floor.store(bytes, Ordering::Relaxed);
    }

    /// The lock to hold while reserving on `volume`.
    pub(crate) fn turn(&self, volume: u64) -> Arc<Mutex<()>> {
        self.turns
            .lock()
            .expect("turns lock poisoned")
            .entry(volume)
            .or_default()
            .clone()
    }
}

/// Files too small to tell: file systems keep little ones in places of their own.
const TELLING: u64 = 64 * 1024;

/// Give `f`, which will be `length` bytes long, all its space. What it holds stays. On an
/// error it may have some of the space, and another length than before.
pub(crate) fn reserve(f: &File, length: u64, stopped: &dyn Fn() -> bool) -> io::Result<Outcome> {
    let meta = f.metadata()?;
    if missing(f, &meta, length)? == 0 {
        return Ok(Outcome::Reserved);
    }
    if is_sparse(&meta) {
        return Ok(Outcome::Unsupported);
    }
    #[cfg(test)]
    if let Some(e) = inject::next() {
        return if refused(&e) {
            Ok(Outcome::Unsupported)
        } else {
            Err(e)
        };
    }
    match claim(f, &meta, length, stopped) {
        Ok(()) if length < TELLING || missing(f, &f.metadata()?, length)? == 0 => {
            Ok(Outcome::Reserved)
        }
        Ok(()) => Ok(Outcome::Unsupported),
        Err(e) if refused(&e) => Ok(Outcome::Unsupported),
        Err(e) => Err(e),
    }
}

/// How much of `length` bytes the file has no space for yet; 0 also means that it is as long
/// as that.
pub(crate) fn missing(f: &File, meta: &Metadata, length: u64) -> io::Result<u64> {
    let missing = length.saturating_sub(allocated(f, meta)?);
    Ok(if meta.len() < length {
        missing.max(1)
    } else {
        missing
    })
}

/// Make `to`, an empty file that `from` is about to be copied to, as long as that one, with
/// space of its own if `from` has it. Best effort: the copy itself says when the disk is full.
pub(crate) fn like(from: &File, to: &File) -> io::Result<()> {
    let meta = from.metadata()?;
    #[cfg(windows)]
    if is_sparse(&meta) {
        crate::storage::set_sparse(to);
    }
    // Linux fills the holes afterwards. macOS can't.
    #[cfg(target_os = "macos")]
    if meta.len() > 0 && missing(from, &meta, meta.len())? == 0 {
        let _ = claim(to, &to.metadata()?, meta.len(), &|| false);
    }
    to.set_len(meta.len())
}

/// The error of a file system that has no such call.
fn refused(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    #[cfg(unix)]
    {
        use rustix::io::Errno;
        [
            Errno::OPNOTSUPP,
            Errno::NOTSUP,
            Errno::NOSYS,
            Errno::NOTTY,
            Errno::INVAL,
        ]
        .iter()
        .any(|no| e.raw_os_error() == Some(no.raw_os_error()))
    }
    #[cfg(not(unix))]
    {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
        [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED]
            .iter()
            .any(|&no| e.raw_os_error().and_then(|c| u32::try_from(c).ok()) == Some(no))
    }
}

/// The error of work that was told to stop.
#[cfg(any(target_os = "linux", target_os = "android", windows))]
fn told_to_stop() -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        apitorrent_text::text!("stopped"),
    )
}

/// A step at a time, so that a file system that takes long over it can be stopped. Not glibc's
/// `posix_fallocate`: that one writes the whole file where there is no other way.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn claim(f: &File, _: &Metadata, length: u64, stopped: &dyn Fn() -> bool) -> io::Result<()> {
    use rustix::fs::{FallocateFlags, fallocate};
    const STEP: u64 = 4 << 30;
    let mut at = 0;
    while at < length {
        if stopped() {
            return Err(told_to_stop());
        }
        let n = STEP.min(length - at);
        rustix::io::retry_on_intr(|| fallocate(f, FallocateFlags::empty(), at, n))?;
        at += n;
    }
    Ok(())
}

/// It adds to the end of what the file has, so holes before that stay holes.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn claim(f: &File, meta: &Metadata, length: u64, _: &dyn Fn() -> bool) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let more = length.saturating_sub(allocated(f, meta)?);
    if more > 0 {
        let mut store = libc::fstore_t {
            fst_flags: libc::F_ALLOCATEALL,
            fst_posmode: libc::F_PEOFPOSMODE,
            fst_offset: 0,
            fst_length: libc::off_t::try_from(more).map_err(io::Error::other)?,
            fst_bytesalloc: 0,
        };
        // SAFETY: the descriptor is open for the duration of the call, and `store` is the
        // structure this command reads and writes.
        if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_PREALLOCATE, &raw mut store) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    if meta.len() < length {
        f.set_len(length)?;
    }
    Ok(())
}

/// NTFS and `ReFS` give a file that isn't sparse the space for its whole length at once.
#[cfg(windows)]
fn claim(f: &File, meta: &Metadata, length: u64, stopped: &dyn Fn() -> bool) -> io::Result<()> {
    if stopped() {
        return Err(told_to_stop());
    }
    if meta.len() < length {
        f.set_len(length)?;
    }
    Ok(())
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
fn claim(_: &File, _: &Metadata, _: u64, _: &dyn Fn() -> bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// How much of the disk the file takes.
#[cfg(unix)]
#[allow(clippy::unnecessary_wraps, reason = "Windows has to ask")]
fn allocated(_: &File, meta: &Metadata) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(meta.blocks() * 512)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn allocated(f: &File, _: &Metadata) -> io::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is a valid open file for the duration of the call, and `info` is the
    // structure this class fills, with its size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            f.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            u32::try_from(size_of::<FILE_STANDARD_INFO>()).expect("small"),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::try_from(info.AllocationSize).unwrap_or(0))
}

/// Whether it is marked as a file that has only the space it uses. Only Windows has the mark.
#[cfg(windows)]
pub(crate) fn is_sparse(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
    meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0
}

#[cfg(not(windows))]
pub(crate) fn is_sparse(_: &Metadata) -> bool {
    false
}

/// `bytes` for an error message.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut unit = 0;
    let mut whole = bytes;
    let mut rest = 0;
    while whole >= 1024 && unit + 1 < UNITS.len() {
        rest = whole % 1024;
        whole /= 1024;
        unit += 1;
    }
    if unit == 0 {
        return format!("{whole} {}", UNITS[unit]);
    }
    format!("{whole}.{} {}", rest * 10 / 1024, UNITS[unit])
}

/// Reserved files on Windows whose end wasn't written yet.
///
/// What writers of one file hold while they write.
#[cfg(windows)]
type Turn = Arc<Mutex<()>>;

/// Windows knows how far a file was written. A write past that makes it fill the gap with zeros
/// first, all in that one call, and nobody can read the file until it is done. In a file of
/// 50 GB on a hard disk that is minutes, and the threads waiting to read it serve every other
/// torrent too. So writes to these files take turns, and close the gap in steps before they
/// write.
///
/// A file is known by its identity, not its path: two torrents can write one file, and it can
/// be renamed meanwhile.
#[derive(Debug, Default)]
pub(crate) struct Tails {
    #[cfg(windows)]
    files: Mutex<HashMap<(u64, u128), Turn>>,
    /// How many there are, so that writes don't have to ask while there are none.
    #[cfg(windows)]
    count: std::sync::atomic::AtomicUsize,
}

#[cfg(not(windows))]
#[allow(clippy::unused_self, reason = "Windows needs it")]
impl Tails {
    pub(crate) fn watch(&self, _: &File) {}

    pub(crate) fn write(
        &self,
        f: &File,
        data: &[u8],
        at: u64,
        _: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        crate::storage::write_all_at(f, data, at)
    }
}

#[cfg(windows)]
impl Tails {
    /// The most Windows gets to fill in one call.
    pub(crate) const STEP: u64 = 64 << 20;

    /// `f` was reserved: look after it until its end is written.
    pub(crate) fn watch(&self, f: &File) {
        if !matches!(written_to(f), Ok((to, length)) if to < length) {
            return;
        }
        if let Ok(id) = crate::fileid::identity_of(f) {
            let mut files = self.files.lock().expect("tails lock poisoned");
            files.entry((id.volume, id.index)).or_default();
            self.count.store(files.len(), Ordering::Release);
        }
    }

    /// Write `data` at `at`. Fails with [`io::ErrorKind::Interrupted`] when `stopped` says so
    /// before there was anything to write.
    pub(crate) fn write(
        &self,
        f: &File,
        data: &[u8],
        at: u64,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let watched = if self.count.load(Ordering::Acquire) == 0 {
            None
        } else {
            crate::fileid::identity_of(f).ok().and_then(|id| {
                let key = (id.volume, id.index);
                let files = self.files.lock().expect("tails lock poisoned");
                files.get(&key).cloned().map(|turn| (key, turn))
            })
        };
        let Some((key, turn)) = watched else {
            return crate::storage::write_all_at(f, data, at);
        };
        let _turn = turn.lock().expect("tail lock poisoned");
        let rest = Self::close_gap(f, at, stopped)?;
        crate::storage::write_all_at(f, data, at)?;
        if rest.is_none_or(|length| at + data.len() as u64 >= length) {
            let mut files = self.files.lock().expect("tails lock poisoned");
            files.remove(&key);
            self.count.store(files.len(), Ordering::Release);
        }
        Ok(())
    }

    /// Bring what was written of `f` to within a step of `at`. Returns the file's length while
    /// its end isn't written, and `None` when there is nothing left to look after.
    ///
    /// Zeros go only where Windows says nothing was written, and the caller has the file's
    /// turn, so nothing is there or can get there meanwhile.
    fn close_gap(f: &File, at: u64, stopped: &dyn Fn() -> bool) -> io::Result<Option<u64>> {
        /// Windows takes no notice of a single zero byte.
        const ZEROS: [u8; 4096] = [0; 4096];
        let mut before = None;
        loop {
            // Another file system may not know. Then its way is as good as any.
            let Ok((to, length)) = written_to(f) else {
                return Ok(None);
            };
            if to >= length {
                return Ok(None);
            }
            if to + Self::STEP >= at {
                return Ok(Some(length));
            }
            if before.is_some_and(|b| to <= b) {
                return Ok(None); // It doesn't move.
            }
            if stopped() {
                return Err(told_to_stop());
            }
            before = Some(to);
            crate::storage::write_all_at(f, &ZEROS, to + Self::STEP - ZEROS.len() as u64)?;
        }
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }
}

/// How far `f` was written, and its length.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn written_to(f: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        FILE_REGION_INFO, FILE_REGION_INPUT, FILE_REGION_USAGE_VALID_CACHED_DATA,
        FSCTL_QUERY_FILE_REGIONS,
    };

    /// `FILE_REGION_OUTPUT` with room for more than one region. A file that isn't sparse has
    /// at most two: what was written, and the rest.
    #[repr(C)]
    #[derive(Default)]
    struct Output {
        flags: u32,
        total: u32,
        count: u32,
        reserved: u32,
        regions: [FILE_REGION_INFO; 4],
    }

    let length = f.metadata()?.len();
    let input = FILE_REGION_INPUT {
        FileOffset: 0,
        Length: i64::try_from(length).map_err(io::Error::other)?,
        DesiredUsage: FILE_REGION_USAGE_VALID_CACHED_DATA,
    };
    let mut out = Output::default();
    let mut returned = 0u32;
    // SAFETY: the handle is a valid open file for the duration of the call; both buffers are
    // the structures this code takes, with their sizes, and there is no OVERLAPPED.
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_QUERY_FILE_REGIONS,
            (&raw const input).cast(),
            u32::try_from(size_of::<FILE_REGION_INPUT>()).expect("small"),
            (&raw mut out).cast(),
            u32::try_from(size_of::<Output>()).expect("small"),
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let count = (out.count as usize).min(out.regions.len());
    let end = out.regions[..count]
        .iter()
        .find(|r| r.Usage & FILE_REGION_USAGE_VALID_CACHED_DATA == 0)
        .map_or(length, |r| u64::try_from(r.FileOffset).unwrap_or(0));
    Ok((end, length))
}

/// Errors for the next files reserved on this thread, as a full disk would give.
#[cfg(test)]
pub(crate) mod inject {
    use std::cell::RefCell;
    use std::io;

    thread_local! {
        static NEXT: RefCell<Vec<Option<io::ErrorKind>>> = const { RefCell::new(Vec::new()) };
    }

    /// The first file goes the first way, and so on; `None` is as usual.
    pub(crate) fn plan(errors: &[Option<io::ErrorKind>]) {
        NEXT.set(errors.iter().rev().copied().collect());
    }

    pub(super) fn next() -> Option<io::Error> {
        NEXT.with_borrow_mut(Vec::pop).flatten().map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{read_exact_at, write_all_at};
    use std::fs::OpenOptions;

    const NEVER: &dyn Fn() -> bool = &|| false;
    const MIB: u64 = 1 << 20;

    fn new(dir: &std::path::Path) -> File {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.join("f"))
            .unwrap()
    }

    fn zeros(f: &File, at: u64, len: usize) -> bool {
        let mut buf = vec![1; len];
        read_exact_at(f, &mut buf, at).unwrap();
        buf.iter().all(|&b| b == 0)
    }

    /// Every system the tests run on has a file system that can.
    #[test]
    fn a_new_file_gets_its_space_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        assert_eq!(reserve(&f, 20 * MIB, NEVER).unwrap(), Outcome::Reserved);
        let has = || missing(&f, &f.metadata().unwrap(), 20 * MIB).unwrap() == 0;
        assert!(has());
        assert_eq!(f.metadata().unwrap().len(), 20 * MIB);
        assert!(zeros(&f, 0, 4096) && zeros(&f, 20 * MIB - 4096, 4096));
        write_all_at(&f, &[7; 4096], 20 * MIB - 4096).unwrap();
        write_all_at(&f, &[8; 4096], 5 * MIB).unwrap();
        f.sync_all().unwrap();
        assert!(has(), "a write in the middle or at the end takes none away");
        assert!(zeros(&f, 5 * MIB + 4096, 4096));
        // Again changes nothing.
        assert_eq!(reserve(&f, 20 * MIB, NEVER).unwrap(), Outcome::Reserved);
        let mut buf = [0; 4096];
        read_exact_at(&f, &mut buf, 5 * MIB).unwrap();
        assert_eq!(buf, [8; 4096]);
    }

    #[test]
    fn what_a_file_holds_stays() {
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        write_all_at(&f, &vec![9; 100_000], 0).unwrap();
        assert_eq!(reserve(&f, 8 * MIB, NEVER).unwrap(), Outcome::Reserved);
        let mut buf = vec![0; 100_000];
        read_exact_at(&f, &mut buf, 0).unwrap();
        assert!(buf.iter().all(|&b| b == 9));
        assert!(zeros(&f, 100_000, 4096));
        // One that is longer than it should be isn't cut.
        assert_eq!(reserve(&f, MIB, NEVER).unwrap(), Outcome::Reserved);
        assert_eq!(f.metadata().unwrap().len(), 8 * MIB);
    }

    #[test]
    fn it_can_be_stopped() {
        if cfg!(target_os = "macos") {
            return; // One call, which takes no time on its file systems.
        }
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        let e = reserve(&f, MIB, &|| true).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        assert_eq!(f.metadata().unwrap().len(), 0);
    }

    #[test]
    fn sizes_for_people() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(52 * (1 << 30) + (1 << 29)), "52.5 GiB");
        assert_eq!(size(u64::MAX), "16777215.9 TiB");
    }

    #[cfg(windows)]
    #[test]
    fn a_sparse_file_stays_one() {
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        crate::storage::set_sparse(&f);
        assert_eq!(reserve(&f, 8 * MIB, NEVER).unwrap(), Outcome::Unsupported);
        assert_eq!(f.metadata().unwrap().len(), 0);
    }

    /// The gap closes in steps, and what is written on the way there stays.
    #[cfg(windows)]
    #[test]
    fn a_far_write_closes_the_gap_in_steps() {
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        let length = 3 * Tails::STEP;
        assert_eq!(reserve(&f, length, NEVER).unwrap(), Outcome::Reserved);
        assert_eq!(written_to(&f).unwrap(), (0, length));
        let tails = Tails::default();
        tails.watch(&f);
        assert_eq!(tails.count(), 1);
        tails.write(&f, &[1; 1000], 0, NEVER).unwrap();
        tails.write(&f, &[2; 1000], 5 * MIB, NEVER).unwrap();
        // Told to stop on the way: nothing is written.
        let asked = std::cell::Cell::new(0);
        let stop = || asked.replace(asked.get() + 1) == 1;
        let e = tails
            .write(&f, &[3; 1000], length - 2000, &stop)
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        assert!(zeros(&f, length - 2000, 2000));
        assert!(written_to(&f).unwrap().0 < 2 * Tails::STEP);
        tails.write(&f, &[3; 1000], length - 2000, NEVER).unwrap();
        assert_eq!(tails.count(), 1, "the last 1,000 bytes are missing");
        tails.write(&f, &[4; 1000], length - 1000, NEVER).unwrap();
        tails.write(&f, &[5; 1000], 9 * MIB, NEVER).unwrap();
        assert_eq!(tails.count(), 0);
        for (at, byte) in [
            (0, 1),
            (5 * MIB, 2),
            (9 * MIB, 5),
            (length - 2000, 3),
            (length - 1000, 4),
        ] {
            let mut buf = [0; 1000];
            read_exact_at(&f, &mut buf, at).unwrap();
            assert_eq!(buf, [byte; 1000], "at {at}");
        }
        assert!(zeros(&f, 1000, 4096) && zeros(&f, Tails::STEP - 4096, 8192));
    }

    /// Writers of one file, in any order, lose nothing to the zeros.
    #[cfg(windows)]
    #[test]
    fn writers_at_once_lose_nothing() {
        const BLOCK: u64 = MIB;
        let dir = tempfile::tempdir().unwrap();
        let f = new(dir.path());
        let blocks = 4 * Tails::STEP / BLOCK;
        reserve(&f, blocks * BLOCK, NEVER).unwrap();
        let tails = Tails::default();
        tails.watch(&f);
        let next = AtomicU64::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= blocks {
                            return;
                        }
                        // Any order, each block once.
                        let block = i * 97 % blocks;
                        let byte = u8::try_from(block % 255).unwrap() + 1;
                        tails
                            .write(&f, &vec![byte; 1 << 20], block * BLOCK, NEVER)
                            .unwrap();
                    }
                });
            }
        });
        assert_eq!(tails.count(), 0);
        let mut buf = vec![0; 1 << 20];
        for block in 0..blocks {
            read_exact_at(&f, &mut buf, block * BLOCK).unwrap();
            let byte = u8::try_from(block % 255).unwrap() + 1;
            assert!(buf.iter().all(|&b| b == byte), "block {block}");
        }
    }
}
