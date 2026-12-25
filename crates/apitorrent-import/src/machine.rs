//! Another machine that a client to import from runs on: what the import needs of it, however
//! it is reached. `apitorrent-ssh` is the way there is.
//!
//! Files there can only be read: there is nothing here to write one with. The one thing an
//! import changes there is that it asks a client to stop torrents, over [`Machine::dial`], as
//! it would ask one on this machine.
//!
//! Paths are as that machine writes them, with `/`. A name there that isn't UTF-8 is left out
//! of [`Machine::list`], and can't be asked for.

use apitorrent_text::{Text, text};
use std::fmt;
use std::io;
use std::pin::Pin;
use std::time::SystemTime;

use tokio::io::{AsyncRead, AsyncWrite};

/// What asking a [`Machine`] something gives, later.
pub type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, MachineError>> + Send + 'a>>;

/// A file's contents, read from first to last.
pub type Contents = Box<dyn AsyncRead + Send + Unpin>;

/// Both ways of a connection.
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// One connection to another machine.
pub trait Machine: Send + Sync + fmt::Debug {
    /// What the user called it, for messages.
    fn name(&self) -> &str;

    /// Whether the connection still stands. Once it doesn't, everything fails with
    /// [`MachineError::Lost`]: connect again.
    fn connected(&self) -> bool;

    /// The account's home directory.
    fn home(&self) -> Answer<'_, String>;

    /// What is at `path`, following links; `None` when nothing is.
    fn stat<'a>(&'a self, path: &'a str) -> Answer<'a, Option<Stat>>;

    /// What is in a directory, without `.` and `..`. Links aren't followed.
    fn list<'a>(&'a self, path: &'a str) -> Answer<'a, Vec<Entry>>;

    /// Where a link points, as it is written in the link.
    fn read_link<'a>(&'a self, path: &'a str) -> Answer<'a, String>;

    /// A file's contents, from the byte at `from` on: `len` bytes, or all of them. Nothing
    /// beyond is fetched. When the connection breaks, reading fails with an error that has
    /// [`MachineError::Lost`] in it (see [`MachineError::behind`]).
    fn read<'a>(&'a self, path: &'a str, from: u64, len: Option<u64>) -> Answer<'a, Contents>;

    /// Connect to something that listens there, as if from there.
    fn dial<'a>(&'a self, to: &'a Listener) -> Answer<'a, Box<dyn Stream>>;
}

/// What is known about a file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Whose it is, by number.
    pub uid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    /// A socket, a device, or something the machine didn't say.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub stat: Stat,
}

/// Something that listens for connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listener {
    Tcp { host: String, port: u16 },
    Unix { path: String },
}

impl fmt::Display for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp { host, port } if host.contains(':') => write!(f, "[{host}]:{port}"),
            Self::Tcp { host, port } => write!(f, "{host}:{port}"),
            Self::Unix { path } => f.write_str(path),
        }
    }
}

apitorrent_text::named!(Listener);

/// Why a machine didn't do it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum MachineError {
    NotThere(String),
    NoAccess(String),
    /// OpenSSH says the same of a socket when it doesn't allow connections to sockets.
    NothingListens(Listener),
    /// It never lets this account through to what listens there.
    NoDialing,
    /// The connection broke. Trying again on a new one can work.
    Lost(Text),
    Other(Text),
}

impl MachineError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotThere(path) => text!("{path} isn't there", path),
            Self::NoAccess(path) => text!("this account may not read {path}", path),
            Self::NothingListens(address) => text!("nothing answers at {address} there", address),
            Self::NoDialing => text!("it doesn't allow connections to what runs there"),
            Self::Lost(why) => text!("the connection was lost"; why),
            Self::Other(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(MachineError);

impl MachineError {
    /// What a machine said, when that is what is behind an error in reading a file.
    #[must_use]
    pub fn behind(e: &io::Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }
}

impl From<MachineError> for io::Error {
    fn from(e: MachineError) -> Self {
        let kind = match &e {
            MachineError::NotThere(_) => io::ErrorKind::NotFound,
            MachineError::NoAccess(_) => io::ErrorKind::PermissionDenied,
            MachineError::Lost(_) => io::ErrorKind::ConnectionAborted,
            _ => io::ErrorKind::Other,
        };
        Self::new(kind, e)
    }
}
