//! The folder as a file system of its own, through FUSE. `fuser` speaks to the kernel itself;
//! there is no C library.
//!
//! The kernel's requests come in on one thread, which only hands them on: they are answered on
//! the daemon's runtime, so a slow one keeps no other waiting.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use apitorrent_core::Core;
use apitorrent_core::content::{CantRead, ContentError, Open};
use fuser::{
    BackgroundSession, Config, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags,
    Generation, INodeNo, InitFlags, KernelConfig, LockOwner, MountOption, OpenAccMode, OpenFlags,
    ReplyAttr, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, Request,
    SessionACL,
};
use rustix::mount::{UnmountFlags, unmount};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::view::{Entry, FRESH, Place, View};

/// How long a read may take. What is read is on the disk; unpacking up to it takes time.
const PATIENCE: Duration = Duration::from_secs(120);

/// Why the folder can't be shown.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum MountError {
    Folder(#[source] io::Error),
    NotEmpty,
    Leftover(#[source] io::Error),
    Mount(#[source] io::Error),
}

impl MountError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Folder(why) => Text::from(why),
            Self::NotEmpty => text!("the folder isn't empty"),
            Self::Leftover(why) => {
                text!("what an earlier run left mounted there can't be unmounted"; why)
            }
            Self::Mount(why) => {
                text!("it can't be mounted (this needs FUSE, and the right to use it)"; why)
            }
        }
    }
}

apitorrent_text::told!(MountError);

/// The folder, for as long as this lives. Dropping it blocks until it is gone.
#[derive(Debug)]
pub struct Mounted {
    _session: BackgroundSession,
    ended: Arc<AtomicBool>,
}

impl Mounted {
    /// Someone else unmounted it.
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

/// Show the finished files of `core` in the folder `at`, which must be empty, and is made if only
/// it is missing: to its own user, or to every user of this machine.
///
/// Must be called on the runtime that `core` lives on. Blocks for a moment.
pub fn mount(core: Core, at: &Path, everyone: bool) -> Result<Mounted, MountError> {
    clear(at)?;
    if let Err(e) = std::fs::create_dir(at)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(MountError::Folder(e));
    }
    let mut there = std::fs::read_dir(at).map_err(MountError::Folder)?;
    if there.next().is_some() {
        return Err(MountError::NotEmpty);
    }
    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::FSName("apitorrent".to_owned()),
        MountOption::Subtype("apitorrent".to_owned()),
        MountOption::RO,
        MountOption::NoSuid,
        MountOption::NoDev,
        MountOption::NoExec,
        MountOption::NoAtime,
        // The kernel then checks who may read, by what `attributes` says.
        MountOption::DefaultPermissions,
    ];
    if everyone {
        config.acl = SessionACL::All;
    }
    let ended = Arc::new(AtomicBool::new(false));
    let files = Files {
        ended: ended.clone(),
        at: at.to_owned(),
        view: Arc::new(View::new(core)),
        runtime: Handle::current(),
        known: Arc::new(Known::new(everyone)),
        next: AtomicU64::new(1),
        folders: Arc::default(),
        open: Arc::default(),
    };
    let session = fuser::spawn_mount(files, at, &config).map_err(MountError::Mount)?;
    Ok(Mounted {
        _session: session,
        ended,
    })
}

/// Unmount what a daemon that was killed left behind: a folder that answers nothing.
fn clear(at: &Path) -> Result<(), MountError> {
    let dead = rustix::io::Errno::NOTCONN.raw_os_error();
    match std::fs::metadata(at) {
        Ok(_) => return Ok(()),
        Err(e) if e.raw_os_error() == Some(dead) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(MountError::Folder(e)),
    }
    if unmount(at, UnmountFlags::DETACH).is_ok() {
        return Ok(());
    }
    // Only root may, but the one who mounted it can ask FUSE's helper.
    let mut helper = Command::new("fusermount3");
    let done = helper.args(["-u", "-z", "--"]).arg(at).output();
    let done = done.map_err(MountError::Leftover)?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    Err(MountError::Leftover(io::Error::other(said)))
}

/// The places the kernel has been told of, by number.
struct Known {
    /// Numbers are hashes with a key of this run. A place has the same one all along, also when
    /// the kernel forgot it, and no one can make two places share one.
    keys: RandomState,
    /// With how often the kernel was told.
    places: Mutex<HashMap<u64, (Place, u64)>>,
    uid: u32,
    gid: u32,
    everyone: bool,
}

impl Known {
    fn new(everyone: bool) -> Self {
        Self {
            keys: RandomState::new(),
            places: Mutex::default(),
            uid: rustix::process::geteuid().as_raw(),
            gid: rustix::process::getegid().as_raw(),
            everyone,
        }
    }

    fn number(&self, place: &Place) -> INodeNo {
        match place {
            Place::Top => INodeNo::ROOT,
            place => match self.keys.hash_one(place) {
                // Taken, or not a number for a file.
                n @ (0 | 1) => INodeNo(n + 2),
                n => INodeNo(n),
            },
        }
    }

    fn place(&self, number: INodeNo) -> Result<Place, Errno> {
        if number == INodeNo::ROOT {
            return Ok(Place::Top);
        }
        let places = self.places.lock().expect("poisoned");
        let known = places.get(&number.0);
        known.map(|(p, _)| p.clone()).ok_or(Errno::ESTALE)
    }

    /// The kernel is about to be told of `place`.
    fn tell(&self, place: &Place) {
        let mut places = self.places.lock().expect("poisoned");
        let known = places.entry(self.number(place).0);
        known.or_insert_with(|| (place.clone(), 0)).1 += 1;
    }

    fn forget(&self, number: INodeNo, times: u64) {
        let mut places = self.places.lock().expect("poisoned");
        if let Some((_, told)) = places.get_mut(&number.0) {
            *told = told.saturating_sub(times);
            if *told == 0 {
                places.remove(&number.0);
            }
        }
    }

    fn attributes(&self, e: &Entry) -> FileAttr {
        let time = Duration::from_millis(e.modified.max(0).unsigned_abs());
        let time = SystemTime::UNIX_EPOCH + time;
        let size = e.file.as_ref().map_or(0, |f| f.size);
        let others = if self.everyone { 0o777 } else { 0o700 };
        let (kind, perm, nlink) = match e.file {
            Some(_) => (FileType::RegularFile, 0o444, 1),
            None => (FileType::Directory, 0o555, 2),
        };
        FileAttr {
            ino: self.number(&e.place),
            size,
            blocks: size.div_ceil(512),
            atime: time,
            mtime: time,
            ctime: time,
            crtime: time,
            kind,
            perm: perm & others,
            nlink,
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 128 * 1024,
            flags: 0,
        }
    }
}

/// A part of a file that the kernel waits for.
struct Wanted {
    from: u64,
    len: usize,
    reply: ReplyData,
}

type Listing = Arc<Vec<(String, INodeNo, FileType)>>;

struct Files {
    ended: Arc<AtomicBool>,
    at: PathBuf,
    view: Arc<View>,
    runtime: Handle,
    known: Arc<Known>,
    /// The next handle's number.
    next: AtomicU64,
    /// The open folders, as they were when they were opened.
    folders: Arc<Mutex<HashMap<u64, Listing>>>,
    /// The open files. Each is read by a task of its own, in the order that the kernel asks:
    /// one that is unpacked can't go back.
    open: Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Wanted>>>>,
}

impl Files {
    fn handle(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
}

impl Filesystem for Files {
    fn init(&mut self, _: &Request, config: &mut KernelConfig) -> io::Result<()> {
        // It reads ahead one request after the other then, and not several in any order.
        config.remove_capabilities(InitFlags::FUSE_ASYNC_READ);
        Ok(())
    }

    fn destroy(&self) {
        self.ended.store(true, Ordering::Relaxed);
        tracing::info!(folder = %self.at.display(), "the read-only folder is unmounted");
    }

    fn lookup(&self, _: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let folder = match self.known.place(parent) {
            Ok(p) => p,
            Err(e) => return reply.error(e),
        };
        // Every name in there is Unicode.
        let Some(name) = name.to_str().map(str::to_owned) else {
            return reply.error(Errno::ENOENT);
        };
        let (view, known) = (self.view.clone(), self.known.clone());
        self.runtime.spawn(async move {
            match view.find(&folder, &name).await {
                Ok(e) => {
                    known.tell(&e.place);
                    reply.entry(&FRESH, &known.attributes(&e), Generation(0));
                }
                Err(e) => reply.error(number(&e)),
            }
        });
    }

    fn forget(&self, _: &Request, ino: INodeNo, nlookup: u64) {
        self.known.forget(ino, nlookup);
    }

    fn getattr(&self, _: &Request, ino: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        let place = match self.known.place(ino) {
            Ok(p) => p,
            Err(e) => return reply.error(e),
        };
        let (view, known) = (self.view.clone(), self.known.clone());
        self.runtime.spawn(async move {
            match view.entry(&place).await {
                Ok(e) => reply.attr(&FRESH, &known.attributes(&e)),
                Err(e) => reply.error(number(&e)),
            }
        });
    }

    fn opendir(&self, _: &Request, ino: INodeNo, _: OpenFlags, reply: ReplyOpen) {
        let place = match self.known.place(ino) {
            Ok(p) => p,
            Err(e) => return reply.error(e),
        };
        let (view, known) = (self.view.clone(), self.known.clone());
        let (folders, handle) = (self.folders.clone(), self.handle());
        self.runtime.spawn(async move {
            let there = match view.list(&place).await {
                Ok(there) => there,
                Err(e) => return reply.error(number(&e)),
            };
            let kind = |e: &Entry| match e.file {
                Some(_) => FileType::RegularFile,
                None => FileType::Directory,
            };
            let dots = [".", ".."].map(|n| (n.to_owned(), ino, FileType::Directory));
            let named = there.into_iter();
            let named = named.map(|(name, e)| (name, known.number(&e.place), kind(&e)));
            let all = Arc::new(dots.into_iter().chain(named).collect());
            folders.lock().expect("poisoned").insert(handle, all);
            reply.opened(FileHandle(handle), FopenFlags::empty());
        });
    }

    fn readdir(
        &self,
        _: &Request,
        _: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let listing = self.folders.lock().expect("poisoned").get(&fh.0).cloned();
        let Some(listing) = listing else {
            return reply.error(Errno::EBADF);
        };
        // What the kernel is given with each entry is where to go on behind it.
        for (next, (name, number, kind)) in (1..).zip(&*listing) {
            if next > offset && reply.add(*number, next, *kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _: &Request, _: INodeNo, fh: FileHandle, _: OpenFlags, reply: ReplyEmpty) {
        self.folders.lock().expect("poisoned").remove(&fh.0);
        reply.ok();
    }

    fn open(&self, _: &Request, ino: INodeNo, flags: OpenFlags, _: bool, reply: ReplyOpen) {
        if flags.acc_mode() != OpenAccMode::O_RDONLY {
            return reply.error(Errno::EROFS);
        }
        let place = match self.known.place(ino) {
            Ok(p) => p,
            Err(e) => return reply.error(e),
        };
        let (view, open, handle) = (self.view.clone(), self.open.clone(), self.handle());
        self.runtime.spawn(async move {
            match view.open(&place).await {
                Ok(file) => {
                    let (tell, told) = mpsc::unbounded_channel();
                    open.lock().expect("poisoned").insert(handle, tell);
                    tokio::spawn(answer(file, told));
                    // A finished file never changes: what the kernel has of it stays good.
                    reply.opened(FileHandle(handle), FopenFlags::FOPEN_KEEP_CACHE);
                }
                Err(e) => {
                    tracing::warn!(?place, error = %e, "could not open a file for another program");
                    reply.error(number(&e));
                }
            }
        });
    }

    fn read(
        &self,
        _: &Request,
        _: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let open = self.open.lock().expect("poisoned");
        let Some(file) = open.get(&fh.0) else {
            return reply.error(Errno::EBADF);
        };
        let wanted = Wanted {
            from: offset,
            len: size as usize,
            reply,
        };
        if let Err(mpsc::error::SendError(w)) = file.send(wanted) {
            w.reply.error(Errno::EIO);
        }
    }

    fn release(
        &self,
        _: &Request,
        _: INodeNo,
        fh: FileHandle,
        _: OpenFlags,
        _: Option<LockOwner>,
        _: bool,
        reply: ReplyEmpty,
    ) {
        self.open.lock().expect("poisoned").remove(&fh.0);
        reply.ok();
    }

    fn statfs(&self, _: &Request, _: INodeNo, reply: ReplyStatfs) {
        // There is no room in it, and none to be had.
        reply.statfs(0, 0, 0, 0, 0, 4096, 255, 4096);
    }
}

/// Answer what is asked about an open file, until it is closed.
async fn answer(mut file: Open, mut asked: mpsc::UnboundedReceiver<Wanted>) {
    while let Some(w) = asked.recv().await {
        let read = tokio::time::timeout(PATIENCE, read(&mut file, w.from, w.len)).await;
        match read {
            Ok(Ok(bytes)) => w.reply.data(&bytes),
            Ok(Err(e)) => {
                let file = file.name();
                tracing::warn!(file, error = %e, "could not read a file for another program");
                w.reply.error(number(&e));
            }
            Err(_) => {
                let file = file.name();
                tracing::warn!(file, "reading a file for another program took too long");
                w.reply.error(Errno::ETIMEDOUT);
            }
        }
    }
}

/// `len` bytes of `file` from byte `from`; fewer only at its end, or the kernel would take the
/// rest for zeros.
async fn read(file: &mut Open, from: u64, len: usize) -> Result<Vec<u8>, ContentError> {
    let end = file.length().min(from.saturating_add(len as u64));
    let mut out = Vec::with_capacity(len);
    let mut at = from;
    while at < end {
        let left = usize::try_from(end - at).expect("at most `len`");
        let bytes = file.read(at, left).await?;
        if bytes.is_empty() {
            return Err(CantRead::OutOfRange.into());
        }
        at += bytes.len() as u64;
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

/// What a program is told.
fn number(e: &ContentError) -> Errno {
    match e {
        ContentError::NotFound | ContentError::NoMetadata => Errno::ENOENT,
        ContentError::Cant(CantRead::Skipped) => Errno::ENOENT,
        // Not that it is gone: a media server would drop it from its library.
        ContentError::Cant(CantRead::Checking) | ContentError::Reading | ContentError::Busy => {
            Errno::EBUSY
        }
        ContentError::PasswordNeeded | ContentError::WrongPassword | ContentError::LeadsOutside => {
            Errno::EACCES
        }
        ContentError::Archive(_) | ContentError::Cant(_) => Errno::EIO,
    }
}
