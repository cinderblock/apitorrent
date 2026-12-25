//! Finding a torrent's archives, and unpacking them safely.
//!
//! Archives come from strangers. Everything one says about its contents is checked before
//! the first byte is written ([`contents`]), and what it then unpacks to is held to that
//! ([`out`]). An archive with anything wrong in it is refused as a whole, and nothing in it
//! is ever run, linked to, or made executable.
//!
//! Files can also be read out of an archive that stays packed, while it downloads:
//! [`Catalog`].
//!
//! Each format is behind [`Reader`], so nothing outside its module knows which one it is.

mod catalog;
mod contents;
mod find;
mod joined;
mod out;
mod rar;
mod sevenzip;
mod tarred;
#[cfg(test)]
mod tests;
mod zipped;

use apitorrent_text::{Text, ToValue as _, text};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use catalog::{Catalog, Direct, Extent, Inner, Opened, Take, read as read_catalog};
pub use contents::{Contents, File};
use contents::{Entry, Planned};
pub use find::{Found, Kind, Listed, Problem, find};
pub use joined::{Part, Parts};
use out::Out;

/// What an archive may unpack to.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Files and folders in it.
    pub entries: usize,
    /// Folders in folders.
    pub depth: usize,
    /// The size of its files: this much, …
    pub bytes: u64,
    /// … and this many times the size of the archive on top.
    pub ratio: u64,
    /// The memory a format's dictionary may take.
    pub dictionary: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 100_000,
            depth: 32,
            bytes: 1 << 30,
            ratio: 100,
            dictionary: 1 << 30,
        }
    }
}

/// Follows an archive being unpacked, and can stop it.
pub trait Watch: Send + Sync {
    /// Whether to stop.
    fn stopped(&self) -> bool;
    /// `done` of `total` bytes are unpacked.
    fn progress(&self, done: u64, total: u64);
    /// Whether the disk has room for `more` bytes. The error says why not.
    fn room(&self, more: u64) -> Result<(), Text>;
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    Stopped,
    PasswordNeeded,
    WrongPassword,
    MissingPart(String),
    /// Something in it that isn't unpacked, on purpose.
    Refused(Text),
    NoRoom(Text),
    /// Something in it that can't be read here.
    Unsupported(Text),
    Damaged(String),
    Io {
        doing: Text,
        #[source]
        error: std::io::Error,
    },
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Stopped => text!("stopped"),
            Self::PasswordNeeded => text!("it needs a password"),
            Self::WrongPassword => {
                text!("no password that was entered fits, or the archive is damaged")
            }
            Self::MissingPart(file) => text!("{file} is missing", file),
            Self::Refused(why) => why.clone(),
            Self::NoRoom(why) => why.clone(),
            Self::Unsupported(why) => why.clone(),
            Self::Damaged(why) => text!("the archive is damaged"; why),
            Self::Io { doing, error } => doing.clone().with_detail(error.to_value()),
        }
    }
}

apitorrent_text::told!(Error);

impl Error {
    fn io(doing: Text, error: std::io::Error) -> Self {
        Self::Io { doing, error }
    }

    /// Whether another password may help. A format without a check of its own for passwords
    /// only finds that the contents make no sense.
    fn blames_password(&self) -> bool {
        matches!(
            self,
            Self::PasswordNeeded | Self::WrongPassword | Self::Damaged(_)
        )
    }
}

/// An archive that is open for reading.
trait Reader {
    /// What it says is in it, in the order that [`Reader::unpack`] unpacks it.
    fn entries(&self) -> Result<Vec<Entry>, Error>;

    /// Unpack every file to `out`, in any order.
    fn unpack(&mut self, planned: &[Planned], out: &Out) -> Result<(), Error>;
}

fn open(
    kind: Kind,
    parts: &[PathBuf],
    password: Option<&str>,
    limits: &Limits,
) -> Result<Box<dyn Reader>, Error> {
    Ok(match kind {
        Kind::Rar => Box::new(rar::Rar::open(parts, password, limits)?),
        Kind::Zip => Box::new(zipped::Zip::open(parts, password)?),
        Kind::SevenZip => Box::new(sevenzip::SevenZip::open(parts, password, limits)?),
        Kind::Tar => {
            return Err(Error::Unsupported(text!(
                "a TAR archive is only read in place"
            )));
        }
    })
}

/// Open an archive that needs a password with the first of `passwords` that may be the right
/// one, and drop those up to it.
fn open_next(
    kind: Kind,
    parts: &[PathBuf],
    passwords: &mut Vec<String>,
    limits: &Limits,
) -> Result<Box<dyn Reader>, Error> {
    let mut failed = Error::PasswordNeeded;
    while !passwords.is_empty() {
        let password = passwords.remove(0);
        match open(kind, parts, Some(&password), limits) {
            Err(e) if e.blames_password() => failed = Error::WrongPassword,
            other => return other,
        }
    }
    Err(failed)
}

/// An archive whose contents were read and found safe to unpack.
pub struct Archive {
    kind: Kind,
    parts: Vec<PathBuf>,
    limits: Limits,
    reader: Box<dyn Reader>,
    planned: Vec<Planned>,
    contents: Contents,
    /// Passwords to try after the one it is open with.
    more: Vec<String>,
}

impl fmt::Debug for Archive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Archive")
            .field("kind", &self.kind)
            .field("parts", &self.parts)
            .field("contents", &self.contents)
            .finish_non_exhaustive()
    }
}

impl Archive {
    /// Open the archive with the parts at `parts`, in order, and check what is in it.
    /// `passwords` are tried in turn if it needs one.
    pub fn open(
        kind: Kind,
        parts: Vec<PathBuf>,
        passwords: &[String],
        limits: Limits,
    ) -> Result<Self, Error> {
        let mut size = 0u64;
        for part in &parts {
            let meta = std::fs::metadata(part).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Error::MissingPart(name_of(part)),
                _ => Error::io(text!("couldn't read {file}", file = name_of(part)), e),
            })?;
            size = size.saturating_add(meta.len());
        }
        let mut more = passwords.to_vec();
        let reader = match open(kind, &parts, None, &limits) {
            Ok(reader) if reader.entries()?.iter().any(|e| e.encrypted) => {
                open_next(kind, &parts, &mut more, &limits)?
            }
            // The list of its files is encrypted too.
            Err(Error::PasswordNeeded) => open_next(kind, &parts, &mut more, &limits)?,
            other => {
                more.clear();
                other?
            }
        };
        let (planned, contents) = contents::check(reader.entries()?, size, &limits)?;
        Ok(Self {
            kind,
            parts,
            limits,
            reader,
            planned,
            contents,
            more,
        })
    }

    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    /// Unpack it into the new folder `into`, whose parent is there. When this fails, the
    /// folder is left behind with whatever is in it.
    pub fn unpack(mut self, into: &Path, watch: &Arc<dyn Watch>) -> Result<(), Error> {
        let making = |e| Error::io(text!("couldn't make {what}", what = into.display()), e);
        loop {
            watch.room(self.contents.bytes).map_err(Error::NoRoom)?;
            std::fs::create_dir(into).map_err(making)?;
            let out = Out::new(into, self.contents.bytes, Arc::clone(watch));
            let result = out.folders(&self.planned).and_then(|()| {
                let result = self.reader.unpack(&self.planned, &out);
                // What stopped the writing says more than the format's reader makes of it.
                out.error().map_or(result, Err)?;
                out.complete(&self.planned)
            });
            match result {
                Err(e) if e.blames_password() && !self.more.is_empty() => {
                    // Only this loop writes in it, so nothing else goes with it.
                    std::fs::remove_dir_all(into).map_err(making)?;
                    self.reader = open_next(self.kind, &self.parts, &mut self.more, &self.limits)?;
                }
                Err(Error::Damaged(_)) if self.is_encrypted() => {
                    return Err(Error::WrongPassword);
                }
                other => return other,
            }
        }
    }

    fn is_encrypted(&self) -> bool {
        self.planned.iter().any(|p| p.encrypted)
    }
}

/// An error from reading an archive: the disk's, or what a format's reader found in it.
fn read_failed(e: std::io::Error) -> Error {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::InvalidData | K::InvalidInput | K::UnexpectedEof | K::Other => {
            Error::Damaged(e.to_string())
        }
        _ => Error::io(text!("couldn't read the archive"), e),
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
