//! Downloads that aren't torrents.
//!
//! A [`Backend`] gets one download from somewhere into a file, and carries on where an
//! earlier try left off. [`http`] is the first: a file from a link. The caller decides when
//! a download runs, how fast it may go ([`Pace`]), and where it goes.
//!
//! What a download needs to carry on is its [`Saved`], which the caller keeps, and the file
//! so far. The two agree after a crash as well: only bytes that are on the disk for sure are
//! counted in it.

pub mod http;
mod login;
mod name;
mod part;
mod verify;

use apitorrent_text::{Text, text};
use std::fmt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub use login::{BadLogin, Login, Logins, Origin, split_url};
pub use name::file_name;
pub use part::{claim, settle};
pub use verify::{BadChecksum, Checksum};

/// How fast a download may go: called with a number of bytes that arrived, it says how long
/// to wait before reading more.
pub type Pace = Arc<dyn Fn(u64) -> Duration + Send + Sync>;

/// Gets downloads of one kind.
pub trait Backend: Send + Sync + fmt::Debug {
    /// Get the download, trying again for as long as that may help, or until it is told to
    /// stop ([`Work::stop`]). Dropping the future stops it too, but what arrived last may
    /// then have to be fetched again.
    fn run<'a>(
        &'a self,
        work: &'a Work,
    ) -> Pin<Box<dyn Future<Output = Result<Ended, Stopped>> + Send + 'a>>;
}

/// One download, for a [`Backend`].
pub struct Work {
    /// The unfinished file, or folder for what has several. It has all of the download when the backend is done; giving it
    /// its name is up to the caller (see [`settle`]).
    pub part: PathBuf,
    pub pace: Pace,
    pub progress: Arc<Progress>,
    /// Cancelled to pause it.
    pub stop: CancellationToken,
}

/// How [`Backend::run`] ended when nothing was wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// All of it is here.
    Complete,
    /// It was told to stop.
    Paused,
}

impl fmt::Debug for Work {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Work").finish_non_exhaustive()
    }
}

/// How far a download is. Shared with the caller, who may look at any time.
#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes received since this was made, those fetched again included.
    received: AtomicU64,
    /// Bytes of the file that are here.
    here: AtomicU64,
    now: Mutex<Now>,
}

#[derive(Debug, Default, Clone)]
struct Now {
    saved: Saved,
    waiting: Option<Text>,
    restarted: Option<Text>,
}

/// What a download needs to carry on after a restart, besides its unfinished file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Saved {
    /// Bytes of the file that are on the disk for sure.
    pub written: u64,
    /// The size of the whole file, once the server said it.
    pub total: Option<u64>,
    /// How the server names this version of the file.
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Progress {
    /// Of a download that was here before.
    pub fn from_saved(saved: Saved) -> Arc<Self> {
        Arc::new(Self {
            received: AtomicU64::new(0),
            here: AtomicU64::new(saved.written),
            now: Mutex::new(Now {
                saved,
                ..Now::default()
            }),
        })
    }

    /// Bytes received since this was made: what a rate is worked out from.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// Bytes of the file that are here, some of them maybe not on the disk yet.
    pub fn here(&self) -> u64 {
        self.here.load(Ordering::Relaxed)
    }

    pub fn total(&self) -> Option<u64> {
        self.read(|n| n.saved.total)
    }

    /// Why it waits before it tries again, worded for the user.
    pub fn waiting(&self) -> Option<Text> {
        self.read(|n| n.waiting.clone())
    }

    /// Why it last began again from the start, worded for the user.
    pub fn restarted(&self) -> Option<Text> {
        self.read(|n| n.restarted.clone())
    }

    /// What to keep for carrying on later.
    pub fn saved(&self) -> Saved {
        self.read(|n| n.saved.clone())
    }

    /// For a [`Backend`]: `n` more bytes came.
    pub fn count_received(&self, n: u64) {
        self.received.fetch_add(n, Ordering::Relaxed);
    }

    /// For a [`Backend`]: this much of the download is here.
    pub fn set_here(&self, n: u64) {
        self.here.store(n, Ordering::Relaxed);
    }

    /// For a [`Backend`]: this much is on the disk for sure.
    pub fn set_written(&self, n: u64) {
        self.change(|now| now.saved.written = n);
    }

    /// For a [`Backend`]: how much there is.
    pub fn set_total(&self, total: Option<u64>) {
        self.change(|n| n.saved.total = total);
    }

    /// For a [`Backend`]: why it waits, worded for the user. `None` when it doesn't.
    pub fn set_waiting(&self, why: Option<Text>) {
        self.change(|n| n.waiting = why);
    }

    fn read<T>(&self, f: impl FnOnce(&Now) -> T) -> T {
        f(&self.now.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn change(&self, f: impl FnOnce(&mut Now)) {
        f(&mut self.now.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// Why a download stopped for good, until the user does something. Worded for the user;
/// a link may hold a secret, so none is quoted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum Stopped {
    /// The server wants to know who asks, or refuses whoever did.
    NeedsLogin(Text),
    /// There is a web page where the file should be: often one for signing in.
    WebPage,
    /// The server says it has no such file, or won't give it.
    Refused(Text),
    /// The file came, and isn't the one that was asked for.
    Checksum(Text),
    /// No news server works, or lets us in.
    NewsServer(Text),
    /// Not all of a Usenet post can be had.
    Incomplete(Text),
    /// Its archives need a password that isn't known.
    NeedsPassword(Text),
    /// Its archives can't be unpacked.
    CantUnpack(Text),
    /// The unfinished file couldn't be written.
    Disk(Text),
}

impl Stopped {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NeedsLogin(why) => why.clone(),
            Self::WebPage => {
                text!("the link leads to a web page, not to a file. You may need to sign in there")
            }
            Self::Refused(why) => why.clone(),
            Self::Checksum(why) => why.clone(),
            Self::NewsServer(why) => why.clone(),
            Self::Incomplete(why) => why.clone(),
            Self::NeedsPassword(why) => why.clone(),
            Self::CantUnpack(why) => text!("couldn't unpack it"; why),
            Self::Disk(why) => text!("couldn't write the file"; why),
        }
    }
}

apitorrent_text::told!(Stopped);
