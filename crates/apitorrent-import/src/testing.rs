//! For tests: a folder here that is taken for another machine.

#![allow(clippy::missing_panics_doc, reason = "tests are meant to")]

use apitorrent_text::Text;
use std::fmt::Debug;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt as _, ReadBuf};
use tokio::net::TcpStream;

use crate::ClientState;
use crate::files::{Files, Meta};
use crate::machine::{
    Answer, Contents, Entry as Listed, Kind, Listener, Machine, MachineError, Stat, Stream,
};
use crate::system::Places;

/// A machine whose files are those in a folder here.
#[derive(Debug)]
pub struct Folder {
    pub root: PathBuf,
    /// Everything it was asked for.
    pub asked: AtomicUsize,
    /// The connection broke.
    pub lost: AtomicBool,
    /// The connection breaks once this many more bytes were read.
    pub breaks_after: AtomicUsize,
    /// It breaks instead of answering once this many more requests were answered.
    pub requests_left: AtomicUsize,
    /// It never connects to anything for us.
    pub no_dialing: bool,
    /// Written to while it is copied, this many times.
    pub busy: Mutex<Option<(String, u32)>>,
}

impl Default for Folder {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            asked: AtomicUsize::new(0),
            lost: AtomicBool::new(false),
            breaks_after: AtomicUsize::new(usize::MAX),
            requests_left: AtomicUsize::new(usize::MAX),
            no_dialing: false,
            busy: Mutex::default(),
        }
    }
}

/// Fails with this the first time it is read.
struct Broken(Option<MachineError>);

impl AsyncRead for Broken {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(self.0.take().map_or(Ok(()), |e| Err(e.into())))
    }
}

impl Folder {
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            ..Self::default()
        }
    }

    fn at(&self, path: &str) -> Result<PathBuf, MachineError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.request()?;
        Ok(self.root.join(path.trim_start_matches('/')))
    }

    /// The connection breaks.
    pub fn break_now(&self) {
        self.lost.store(true, Ordering::Relaxed);
    }

    #[must_use]
    pub fn requests_left(&self) -> usize {
        self.requests_left.load(Ordering::Relaxed)
    }

    fn request(&self) -> Result<(), MachineError> {
        match self.requests_left.load(Ordering::Relaxed) {
            usize::MAX => {}
            0 => self.break_now(),
            n => self.requests_left.store(n - 1, Ordering::Relaxed),
        }
        if self.lost.load(Ordering::Relaxed) {
            return Err(MachineError::Lost(Text::raw("pulled the plug")));
        }
        Ok(())
    }

    #[must_use]
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::Relaxed)
    }
}

fn failed(path: &str, e: &io::Error) -> MachineError {
    match e.kind() {
        ErrorKind::NotFound => MachineError::NotThere(path.to_owned()),
        ErrorKind::PermissionDenied => MachineError::NoAccess(path.to_owned()),
        _ => MachineError::Other(Text::raw(e)),
    }
}

fn stat(m: &std::fs::Metadata) -> Stat {
    let seen = Meta::from(m);
    Stat {
        kind: if m.is_dir() {
            Kind::Dir
        } else if m.is_file() {
            Kind::File
        } else if m.is_symlink() {
            Kind::Link
        } else {
            Kind::Other
        },
        size: seen.size,
        modified: seen.modified,
        uid: seen.uid,
    }
}

impl Machine for Folder {
    fn name(&self) -> &'static str {
        "a folder"
    }

    fn connected(&self) -> bool {
        !self.lost.load(Ordering::Relaxed)
    }

    fn home(&self) -> Answer<'_, String> {
        Box::pin(async { Ok("/home/me".to_owned()) })
    }

    fn stat<'a>(&'a self, path: &'a str) -> Answer<'a, Option<Stat>> {
        Box::pin(async move {
            match std::fs::metadata(self.at(path)?) {
                Ok(m) => Ok(Some(stat(&m))),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(failed(path, &e)),
            }
        })
    }

    fn list<'a>(&'a self, path: &'a str) -> Answer<'a, Vec<Listed>> {
        Box::pin(async move {
            let entries = std::fs::read_dir(self.at(path)?).map_err(|e| failed(path, &e))?;
            Ok(entries
                .flatten()
                .filter_map(|e| {
                    Some(Listed {
                        name: e.file_name().into_string().ok()?,
                        stat: stat(&e.metadata().ok()?),
                    })
                })
                .collect())
        })
    }

    fn read_link<'a>(&'a self, path: &'a str) -> Answer<'a, String> {
        Box::pin(async move {
            let to = std::fs::read_link(self.at(path)?).map_err(|e| failed(path, &e))?;
            Ok(to.into_os_string().into_string().unwrap())
        })
    }

    fn read<'a>(&'a self, path: &'a str, from: u64, len: Option<u64>) -> Answer<'a, Contents> {
        Box::pin(async move {
            let at = self.at(path)?;
            let bytes = std::fs::read(&at).map_err(|e| failed(path, &e))?;
            if let Some((busy, times)) = &mut *self.busy.lock().unwrap()
                && busy == path
                && *times > 0
            {
                *times -= 1;
                std::fs::write(&at, [&bytes[..], b"+"].concat()).unwrap();
            }
            let from = usize::try_from(from).unwrap().min(bytes.len());
            let mut bytes = bytes[from..].to_vec();
            bytes.truncate(len.map_or(usize::MAX, |l| usize::try_from(l).unwrap()));
            let left = self.breaks_after.load(Ordering::Relaxed);
            if bytes.len() > left {
                self.lost.store(true, Ordering::Relaxed);
                bytes.truncate(left);
                let e = MachineError::Lost(Text::raw("pulled the plug"));
                return Ok(Box::new(io::Cursor::new(bytes).chain(Broken(Some(e)))) as Contents);
            }
            if left != usize::MAX {
                self.breaks_after
                    .store(left - bytes.len(), Ordering::Relaxed);
            }
            Ok(Box::new(io::Cursor::new(bytes)) as Contents)
        })
    }

    fn dial<'a>(&'a self, to: &'a Listener) -> Answer<'a, Box<dyn Stream>> {
        Box::pin(async move {
            if self.no_dialing {
                return Err(MachineError::NoDialing);
            }
            self.request()?;
            let refused = |_| MachineError::NothingListens(to.clone());
            match to {
                Listener::Tcp { host, port } => {
                    let s = TcpStream::connect((host.as_str(), *port)).await;
                    Ok(Box::new(s.map_err(refused)?) as Box<dyn Stream>)
                }
                #[cfg(unix)]
                Listener::Unix { path } => {
                    let s = tokio::net::UnixStream::connect(self.at(path)?).await;
                    Ok(Box::new(s.map_err(refused)?) as Box<dyn Stream>)
                }
                #[cfg(not(unix))]
                Listener::Unix { .. } => Err(MachineError::NothingListens(to.clone())),
            }
        })
    }
}

fn wait<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

/// What `read` says of files on this machine. Where paths are like another machine's, it is
/// also checked to say the same of them as if they were there.
///
/// # Panics
///
/// When they differ, or it fails.
pub fn from_both<E: Debug + Send + 'static>(
    read: impl Fn(&Places) -> Result<ClientState, E> + Send + Sync + 'static,
) -> ClientState {
    let here = read(&Places::default()).unwrap();
    if cfg!(target_os = "linux") {
        let copies = tempfile::tempdir().unwrap();
        let mut there = wait(Files::of_other(copies.path()).unwrap().look(
            &Folder::new(Path::new("/")),
            move |files| {
                read(&Places {
                    files: files.clone(),
                    ..Places::default()
                })
            },
        ))
        .unwrap()
        .unwrap();
        for (t, h) in there.torrents.iter_mut().zip(&here.torrents) {
            // Counted up to now by one that seeds.
            if t.seeding_secs.abs_diff(h.seeding_secs) < 60 {
                t.seeding_secs = h.seeding_secs;
            }
        }
        assert_eq!(there.torrents, here.torrents);
        assert_eq!(there.settings, here.settings);
        assert_eq!(there.label_options, here.label_options);
        // The system's own words for what is wrong differ.
        assert_eq!(there.warnings.len(), here.warnings.len());
    }
    here
}
