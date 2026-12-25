//! The files of the machine a client is on: this one, or another ([`Machine`]).
//!
//! What reads a client's files is ordinary code that asks for one file after the other. Over
//! a connection to another continent that would take minutes, and nobody could say beforehand
//! which files it will want. So [`Files::look`] runs that code on what was fetched so far, and
//! notes what it asked for that wasn't there yet. All of that is fetched at once, and the code
//! runs again from the start, until it asked for nothing new. Only that run's result counts,
//! and it takes about as many rounds as files name other files.
//!
//! What was fetched is kept in a folder that only this user can read, until the last
//! [`Files`] of it is gone. Nothing is fetched twice, so everything read through one of them
//! is of about the same moment. For a later one, start again with [`Files::of_other`].

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use futures_util::stream::{self, StreamExt as _, TryStreamExt as _};

use crate::machine::{Kind, Machine, MachineError, Stat};

/// What is fetched at once.
const AT_ONCE: usize = 64;
/// With this many files of one folder to look at, listing the folder is quicker.
const WORTH_LISTING: usize = 8;
/// How often files that belong together are fetched again when one changed meanwhile.
const TRIES: u32 = 5;
/// Links that lead to links, before they count as going in circles.
const MOST_LINKS: usize = 40;

/// Where a client's files are read from.
#[derive(Debug, Clone, Default)]
pub struct Files(Option<Arc<Other>>);

/// The same machine at the same moment.
impl PartialEq for Files {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for Files {}

/// Why another machine's files couldn't be read.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum LookError {
    Machine(#[from] MachineError),
    Here(#[from] io::Error),
}

impl LookError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Machine(e) => e.text(),
            Self::Here(why) => text!("couldn't keep a copy of its files here"; why),
        }
    }
}

apitorrent_text::told!(LookError);

/// What is known about a file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub is_dir: bool,
    pub is_file: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Whose it is, by number, where there are such numbers.
    pub uid: Option<u32>,
}

impl From<Stat> for Meta {
    fn from(s: Stat) -> Self {
        Self {
            is_dir: s.kind == Kind::Dir,
            is_file: s.kind == Kind::File,
            size: s.size,
            modified: s.modified,
            uid: s.uid,
        }
    }
}

impl From<&std::fs::Metadata> for Meta {
    fn from(m: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let uid = Some(std::os::unix::fs::MetadataExt::uid(m));
        #[cfg(not(unix))]
        let uid = None;
        Self {
            is_dir: m.is_dir(),
            is_file: m.is_file(),
            size: m.len(),
            modified: m.modified().ok(),
            uid,
        }
    }
}

/// Something in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
}

impl Files {
    /// This machine's.
    #[must_use]
    pub fn here() -> Self {
        Self(None)
    }

    /// Another machine's, of which nothing is known yet. Copies are kept under `folder`,
    /// which has to be there.
    ///
    /// # Errors
    ///
    /// Nothing can be written there.
    pub fn of_other(folder: &Path) -> io::Result<Self> {
        Ok(Self(Some(Arc::new(Other {
            copies: private_dir().prefix("other-machine-").tempdir_in(folder)?,
            next: AtomicU64::new(0),
            known: Mutex::default(),
            wanted: Mutex::default(),
        }))))
    }

    #[must_use]
    pub fn is_here(&self) -> bool {
        self.0.is_none()
    }

    /// Whether they are on Windows. Another machine is taken to run Linux.
    #[must_use]
    pub fn on_windows(&self) -> bool {
        self.is_here() && cfg!(windows)
    }

    #[must_use]
    pub fn on_mac(&self) -> bool {
        self.is_here() && cfg!(target_os = "macos")
    }

    #[must_use]
    pub fn on_linux(&self) -> bool {
        !self.is_here() || cfg!(target_os = "linux")
    }

    /// Run `read` on `machine`'s files, which these must be, until it has all it asks for.
    /// It runs several times, so it must only read. On this machine's files it runs once.
    ///
    /// # Errors
    ///
    /// The connection was lost, or the copies can't be written. That a file isn't there, or
    /// may not be read, is for `read` to deal with.
    ///
    /// # Panics
    ///
    /// When `read` does.
    pub async fn look<T, F>(&self, machine: &dyn Machine, read: F) -> Result<T, LookError>
    where
        T: Send + 'static,
        F: Fn(&Self) -> T + Send + Sync + 'static,
    {
        let read = Arc::new(read);
        loop {
            let (files, run) = (self.clone(), read.clone());
            let out = tokio::task::spawn_blocking(move || run(&files))
                .await
                .expect("reading a client's files panicked");
            let Some(other) = &self.0 else {
                return Ok(out);
            };
            let wanted = std::mem::take(&mut *other.wanted.lock().expect("lock poisoned"));
            if wanted.is_empty() {
                return Ok(out);
            }
            other.fetch(machine, wanted).await?;
        }
    }

    /// As [`std::fs::read`].
    ///
    /// # Errors
    ///
    /// As [`std::fs::read`].
    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        match &self.0 {
            None => std::fs::read(path),
            Some(o) => std::fs::read(o.copy_of(path, &[])?),
        }
    }

    /// As [`std::fs::read_to_string`].
    ///
    /// # Errors
    ///
    /// As [`std::fs::read_to_string`].
    pub fn read_to_string(&self, path: &Path) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))
    }

    /// A file that can be opened here, with those of `beside` that are there (as they are
    /// named with these endings), all as they were at one moment. `None` for this machine's:
    /// they can change at any time.
    ///
    /// # Errors
    ///
    /// The file can't be read, or it kept changing.
    pub fn together(&self, path: &Path, beside: &[&str]) -> io::Result<Option<PathBuf>> {
        let Some(o) = &self.0 else { return Ok(None) };
        o.copy_of(path, beside).map(Some)
    }

    /// Whether a file starts with this byte.
    #[must_use]
    pub fn starts_with(&self, path: &Path, byte: u8) -> bool {
        use std::io::Read as _;
        let mut first = [0; 1];
        let copy = match &self.0 {
            None => Ok(path.to_path_buf()),
            Some(o) => o.copy_of(path, &[]),
        };
        copy.and_then(std::fs::File::open)
            .is_ok_and(|mut f| f.read_exact(&mut first).is_ok())
            && first == [byte]
    }

    /// As [`std::fs::metadata`]: of what a link leads to.
    ///
    /// # Errors
    ///
    /// As [`std::fs::metadata`].
    pub fn metadata(&self, path: &Path) -> io::Result<Meta> {
        match &self.0 {
            None => std::fs::metadata(path).map(|m| Meta::from(&m)),
            Some(o) => o.stat(&there(path)?),
        }
    }

    #[must_use]
    pub fn exists(&self, path: &Path) -> bool {
        self.metadata(path).is_ok()
    }

    #[must_use]
    pub fn is_dir(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_dir)
    }

    #[must_use]
    pub fn is_file(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_file)
    }

    /// When a file was last written.
    #[must_use]
    pub fn written_at(&self, path: &Path) -> Option<SystemTime> {
        self.metadata(path).ok()?.modified
    }

    /// What is in a directory. What can't be looked at is left out.
    ///
    /// # Errors
    ///
    /// As [`std::fs::read_dir`].
    pub fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>> {
        match &self.0 {
            None => Ok(std::fs::read_dir(path)?
                .flatten()
                .map(|e| Entry {
                    name: e.file_name().to_string_lossy().into_owned(),
                    path: e.path(),
                })
                .collect()),
            Some(o) => {
                let dir = there(path)?;
                Ok(o.list(&dir)?
                    .into_iter()
                    .map(|name| Entry {
                        path: PathBuf::from(joined(&dir, &name)),
                        name,
                    })
                    .collect())
            }
        }
    }

    /// As [`std::fs::read_link`].
    ///
    /// # Errors
    ///
    /// As [`std::fs::read_link`].
    pub fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        match &self.0 {
            None => std::fs::read_link(path),
            Some(o) => match o.link(&there(path)?)? {
                Some(to) => Ok(PathBuf::from(to)),
                None => Err(ErrorKind::InvalidInput.into()),
            },
        }
    }

    /// The path with links resolved, or as it is when it can't be reached.
    #[must_use]
    pub fn canonical(&self, path: &Path) -> PathBuf {
        match &self.0 {
            None => crate::system::canonical(path),
            Some(o) => match there(path) {
                Ok(p) => PathBuf::from(o.resolved(&p).unwrap_or(p)),
                Err(_) => path.to_path_buf(),
            },
        }
    }
}

/// A temporary folder that only this user can open: clients keep passwords in their files.
pub(crate) fn private_dir() -> tempfile::Builder<'static, 'static> {
    #[allow(unused_mut, reason = "only Unix has these permissions")]
    let mut dir = tempfile::Builder::new();
    #[cfg(unix)]
    dir.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    dir
}

/// Another machine's files, as far as they were fetched.
#[derive(Debug)]
struct Other {
    copies: tempfile::TempDir,
    /// The next copy's name.
    next: AtomicU64,
    known: Mutex<Known>,
    wanted: Mutex<BTreeSet<Ask>>,
}

/// Something that is asked of the machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Ask {
    Stat(String),
    List(String),
    Link(String),
    /// The contents, and those of the files named with these endings.
    Copy(String, Vec<String>),
}

type Said<T> = Result<T, Failed>;

#[derive(Debug, Default)]
struct Known {
    stats: HashMap<String, Said<Meta>>,
    /// Without what is known of links in it: they aren't followed.
    lists: HashMap<String, Said<BTreeMap<String, Option<Meta>>>>,
    links: HashMap<String, Said<Option<String>>>,
    copies: HashMap<(String, Vec<String>), Said<PathBuf>>,
}

/// An [`io::Error`] that can be given more than once.
#[derive(Debug, Clone)]
struct Failed(ErrorKind, String);

impl From<Failed> for io::Error {
    fn from(f: Failed) -> Self {
        Self::new(f.0, f.1)
    }
}

/// What the machine answered, unless the connection broke.
fn said<T>(r: Result<T, MachineError>) -> Result<Said<T>, MachineError> {
    let kind = match &r {
        Ok(_) | Err(MachineError::Lost(_)) => return r.map(Ok),
        Err(MachineError::NotThere(_)) => ErrorKind::NotFound,
        Err(MachineError::NoAccess(_)) => ErrorKind::PermissionDenied,
        Err(_) => ErrorKind::Other,
    };
    Ok(r.map_err(|e| Failed(kind, e.to_string())))
}

fn not_there(path: &str) -> Failed {
    Failed(ErrorKind::NotFound, format!("{path} isn't there"))
}

/// A path as the other machine writes it. A Windows machine here joins with `\`.
fn there(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, text!("a name that isn't UTF-8")))?;
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    };
    if !text.starts_with('/') {
        return Err(not_there(&text).into());
    }
    let parts: Vec<&str> = text
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    Ok(format!("/{}", parts.join("/")))
}

fn joined(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// The directory a path is in, and its name there.
fn split(path: &str) -> Option<(&str, &str)> {
    let (dir, name) = path.rsplit_once('/')?;
    (!name.is_empty()).then_some((if dir.is_empty() { "/" } else { dir }, name))
}

impl Known {
    /// Whether what is known of the directories around it says that it isn't there.
    fn is_missing(&self, path: &str) -> bool {
        let mut at = path;
        while let Some((dir, name)) = split(at) {
            if name != ".."
                && let Some(Ok(list)) = self.lists.get(dir)
                && !list.contains_key(name)
            {
                return true;
            }
            at = dir;
        }
        false
    }

    /// What its directory's list says it is, unless it is a link.
    fn listed(&self, path: &str) -> Option<Meta> {
        let (dir, name) = split(path)?;
        *self.lists.get(dir)?.as_ref().ok()?.get(name)?
    }
}

impl Other {
    /// `known`'s answer; or else it is noted, and the run that asked is for nothing.
    fn ask<T>(&self, ask: Ask, known: impl FnOnce(&Known) -> Option<Said<T>>) -> io::Result<T> {
        if let Some(said) = known(&self.known.lock().expect("lock poisoned")) {
            return said.map_err(io::Error::from);
        }
        self.wanted.lock().expect("lock poisoned").insert(ask);
        Err(io::Error::other(text!("it wasn't fetched yet")))
    }

    fn stat(&self, path: &str) -> io::Result<Meta> {
        self.ask(Ask::Stat(path.to_owned()), |k| {
            k.stats
                .get(path)
                .cloned()
                .or_else(|| k.listed(path).map(Ok))
                .or_else(|| k.is_missing(path).then(|| Err(not_there(path))))
        })
    }

    fn list(&self, path: &str) -> io::Result<Vec<String>> {
        self.ask(Ask::List(path.to_owned()), |k| {
            k.lists
                .get(path)
                .map(|l| l.clone().map(|l| l.into_keys().collect()))
                .or_else(|| k.is_missing(path).then(|| Err(not_there(path))))
        })
    }

    /// Where a link leads; `None` for what isn't one.
    fn link(&self, path: &str) -> io::Result<Option<String>> {
        self.ask(Ask::Link(path.to_owned()), |k| {
            k.links
                .get(path)
                .cloned()
                .or_else(|| k.listed(path).map(|_| Ok(None)))
                .or_else(|| k.is_missing(path).then(|| Err(not_there(path))))
        })
    }

    fn copy_of(&self, path: &Path, beside: &[&str]) -> io::Result<PathBuf> {
        let path = there(path)?;
        let beside: Vec<String> = beside.iter().map(|&b| b.to_owned()).collect();
        let key = (path, beside);
        self.ask(Ask::Copy(key.0.clone(), key.1.clone()), |k| {
            k.copies
                .get(&key)
                .cloned()
                .or_else(|| k.is_missing(&key.0).then(|| Err(not_there(&key.0))))
        })
    }

    /// `path` without links; `None` when there is nothing.
    fn resolved(&self, path: &str) -> Option<String> {
        // All of them are asked about at once, rather than one after the other.
        let mut done = String::new();
        let mut left: Vec<String> = path.split('/').rev().map(str::to_owned).collect();
        let mut links = 0;
        let mut waiting = false;
        while let Some(part) = left.pop() {
            match part.as_str() {
                "" | "." => continue,
                ".." => {
                    done.truncate(done.rfind('/').unwrap_or(0));
                    continue;
                }
                _ => {}
            }
            let next = format!("{done}/{part}");
            match self.link(&next) {
                Ok(None) => done = next,
                Ok(Some(to)) => {
                    links += 1;
                    if links > MOST_LINKS {
                        return None;
                    }
                    if to.starts_with('/') {
                        done.clear();
                    }
                    left.extend(to.split('/').rev().map(str::to_owned));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => return None,
                Err(_) => {
                    waiting = true;
                    done = next;
                }
            }
        }
        (!waiting).then(|| {
            if done.is_empty() {
                "/".to_owned()
            } else {
                done
            }
        })
    }

    async fn fetch(&self, machine: &dyn Machine, wanted: BTreeSet<Ask>) -> Result<(), LookError> {
        // Many in one folder: its list says it all, but for links.
        let mut in_folder: HashMap<&str, usize> = HashMap::new();
        for ask in &wanted {
            if let Ask::Stat(path) = ask
                && let Some((dir, _)) = split(path)
            {
                *in_folder.entry(dir).or_default() += 1;
            }
        }
        let mut lists: BTreeSet<String> = in_folder
            .into_iter()
            .filter(|&(_, n)| n >= WORTH_LISTING)
            .map(|(dir, _)| dir.to_owned())
            .collect();
        let mut others = Vec::new();
        for ask in wanted {
            match ask {
                Ask::List(path) => {
                    lists.insert(path);
                }
                other => others.push(other),
            }
        }
        {
            let known = self.known.lock().expect("lock poisoned");
            lists.retain(|path| !known.lists.contains_key(path));
        }
        stream::iter(lists)
            .map(|path| self.fetch_list(machine, path))
            .buffer_unordered(AT_ONCE)
            .try_collect::<()>()
            .await?;
        {
            // Those that a list now answers.
            let known = self.known.lock().expect("lock poisoned");
            others.retain(|ask| match ask {
                Ask::Stat(path) => known.listed(path).is_none() && !known.is_missing(path),
                _ => true,
            });
        }
        stream::iter(others)
            .map(|ask| self.fetch_one(machine, ask))
            .buffer_unordered(AT_ONCE)
            .try_collect::<()>()
            .await
    }

    async fn fetch_list(&self, machine: &dyn Machine, path: String) -> Result<(), LookError> {
        let list = said(machine.list(&path).await)?.map(|entries| {
            entries
                .into_iter()
                .map(|e| {
                    // What isn't one of these may be something it didn't say, too.
                    let plain = matches!(e.stat.kind, Kind::File | Kind::Dir);
                    (e.name, plain.then(|| Meta::from(e.stat)))
                })
                .collect()
        });
        let mut known = self.known.lock().expect("lock poisoned");
        known.lists.insert(path, list);
        Ok(())
    }

    async fn fetch_one(&self, machine: &dyn Machine, ask: Ask) -> Result<(), LookError> {
        match ask {
            Ask::Stat(path) => {
                let stat = match said(machine.stat(&path).await)? {
                    Ok(Some(s)) => Ok(Meta::from(s)),
                    Ok(None) => Err(not_there(&path)),
                    Err(e) => Err(e),
                };
                let mut known = self.known.lock().expect("lock poisoned");
                known.stats.insert(path, stat);
            }
            Ask::Link(path) => {
                let link = match said(machine.read_link(&path).await)? {
                    Ok(to) => Ok(Some(to)),
                    Err(e) if e.0 == ErrorKind::Other => Ok(None),
                    Err(e) => Err(e),
                };
                let mut known = self.known.lock().expect("lock poisoned");
                known.links.insert(path, link);
            }
            Ask::Copy(path, beside) => {
                let copy = self.copy(machine, &path, &beside).await?;
                let mut known = self.known.lock().expect("lock poisoned");
                known.copies.insert((path, beside), copy);
            }
            Ask::List(path) => self.fetch_list(machine, path).await?,
        }
        Ok(())
    }

    /// Copy a file and what is beside it.
    async fn copy(
        &self,
        machine: &dyn Machine,
        path: &str,
        beside: &[String],
    ) -> Result<Said<PathBuf>, LookError> {
        for _ in 0..TRIES {
            let copy = self
                .copies
                .path()
                .join(self.next.fetch_add(1, Ordering::Relaxed).to_string());
            if beside.is_empty() {
                let done = said_or_here(copy_to(machine, path, &copy).await)?;
                return Ok(done.map(|()| copy));
            }
            let before = marks(machine, path, beside).await?;
            if let Err(e) = said_or_here(copy_to(machine, path, &copy).await)? {
                return Ok(Err(e));
            }
            for ending in beside {
                let mut to = copy.clone().into_os_string();
                to.push(ending);
                let from = format!("{path}{ending}");
                match said_or_here(copy_to(machine, &from, Path::new(&to)).await)? {
                    Err(e) if e.0 != ErrorKind::NotFound => return Ok(Err(e)),
                    _ => {}
                }
            }
            if marks(machine, path, beside).await? == before {
                return Ok(Ok(copy));
            }
        }
        Ok(Err(Failed(
            ErrorKind::Other,
            format!("{path} kept changing while it was read. Try again"),
        )))
    }
}

/// How each of these is now.
async fn marks(
    machine: &dyn Machine,
    path: &str,
    beside: &[String],
) -> Result<Vec<Said<Option<Mark>>>, LookError> {
    let mut out = Vec::with_capacity(beside.len() + 1);
    for ending in std::iter::once("").chain(beside.iter().map(String::as_str)) {
        let stat = said(machine.stat(&format!("{path}{ending}")).await)?;
        out.push(stat.map(|s| s.map(|s| (s.size, s.modified))));
    }
    Ok(out)
}

/// A file's size and when it was written.
type Mark = (u64, Option<SystemTime>);

impl PartialEq for Failed {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

fn said_or_here<T>(r: Result<T, LookError>) -> Result<Said<T>, LookError> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(LookError::Machine(e)) => Ok(said(Err(e))?),
        Err(e) => Err(e),
    }
}

async fn copy_to(machine: &dyn Machine, from: &str, to: &Path) -> Result<(), LookError> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut contents = machine.read(from, 0, None).await?;
    let mut file = tokio::fs::File::create(to).await?;
    let mut buffer = vec![0; 64 << 10];
    loop {
        let n = match contents.read(&mut buffer).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let other = || MachineError::Other(text!("{from}", from; e));
                let said = MachineError::behind(&e).cloned();
                return Err(said.unwrap_or_else(other).into());
            }
        };
        file.write_all(&buffer[..n]).await?;
    }
    file.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
