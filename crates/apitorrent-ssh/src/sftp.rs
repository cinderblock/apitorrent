//! The files there, over SFTP. Only what reads is used.

use apitorrent_text::{Text, text};
use std::io::Cursor;
use std::sync::Arc;

use apitorrent_import::machine::{Contents, Entry, Kind, MachineError, Stat};
use futures_util::stream::{self, Stream, StreamExt as _};
use russh::client::Handle;
use russh_sftp::client::error::Error;
use russh_sftp::client::rawsession::Limits;
use russh_sftp::client::{Config, RawSftpSession};
use russh_sftp::protocol::{File, FileAttributes, OpenFlags, SftpHandle, StatusCode};
use tokio_util::io::StreamReader;

use crate::Checker;

/// Reads on their way at once. With the 255 KiB that current servers send for each, that is as
/// much as a fast line to another continent holds.
const READS: usize = 64;
/// The most to ask for in one read: what fits in a packet of 256 KiB, the most there is.
const CHUNK: u64 = (256 << 10) - 13;
/// For one answer. On a slow line, all the reads before it come first.
const TIMEOUT_SECS: u64 = 120;

pub(crate) struct Files {
    session: Arc<RawSftpSession>,
    /// How much to ask for in one read.
    chunk: u64,
}

impl Files {
    pub(crate) async fn open(handle: &Handle<Checker>) -> Result<Self, Text> {
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| Text::of(&e))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| Text::of(&e))?;
        let config = Config {
            request_timeout_secs: TIMEOUT_SECS,
            ..Config::default()
        };
        let mut session = RawSftpSession::new_with_config(channel.into_stream(), config);
        let version = session.init().await.map_err(Text::raw)?;
        let mut chunk = CHUNK;
        if version
            .extensions
            .get("limits@openssh.com")
            .is_some_and(|v| v == "1")
        {
            let limits = session.limits().await.map_err(Text::raw)?;
            let limits = Limits::from(limits);
            session.set_limits(limits);
            for most in [
                limits.read_len,
                limits.packet_len.map(|l| l.saturating_sub(13)),
            ] {
                chunk = chunk.min(most.unwrap_or(CHUNK)).max(1);
            }
        }
        Ok(Self {
            session: Arc::new(session),
            chunk,
        })
    }

    pub(crate) async fn home(&self) -> Result<String, MachineError> {
        let home = self.session.realpath(".").await;
        let home = home.map_err(|e| failed("the home directory", e))?;
        only_name("the home directory", home.files)
    }

    pub(crate) async fn stat(&self, path: &str) -> Result<Stat, MachineError> {
        let meta = self.session.stat(path).await.map_err(|e| failed(path, e))?;
        Ok(stat(&meta.attrs))
    }

    pub(crate) async fn list(&self, path: &str) -> Result<Vec<Entry>, MachineError> {
        let dir = self.session.opendir(path).await;
        let dir = self.opened(dir.map_err(|e| failed(path, e))?.handle);
        let mut out = Vec::new();
        loop {
            let some = match self.session.readdir(dir.handle.clone()).await {
                Ok(some) => some.files,
                Err(Error::Status(s)) if s.status_code == StatusCode::Eof => return Ok(out),
                Err(e) => return Err(failed(path, e)),
            };
            for entry in some {
                match entry.filename.into_string() {
                    Ok(name) if name == "." || name == ".." => {}
                    Ok(name) => out.push(Entry {
                        name,
                        stat: stat(&entry.attrs),
                    }),
                    Err(name) => tracing::debug!(%path, ?name, "left out: the name isn't UTF-8"),
                }
            }
        }
    }

    pub(crate) async fn read_link(&self, path: &str) -> Result<String, MachineError> {
        let to = self.session.readlink(path).await;
        only_name(path, to.map_err(|e| failed(path, e))?.files)
    }

    pub(crate) async fn read(
        &self,
        path: &str,
        from: u64,
        len: Option<u64>,
    ) -> Result<Contents, MachineError> {
        let none = FileAttributes::empty();
        let file = self.session.open(path, OpenFlags::READ, none).await;
        let file = Arc::new(self.opened(file.map_err(|e| failed(path, e))?.handle));
        let (chunk, path) = (self.chunk, Arc::<str>::from(path));
        // Where each read starts and how much it asks for, up to `len` in all.
        let chunks = (0..).map_while(move |i: u64| {
            let at = i * chunk;
            let len = len.map_or(chunk, |len| chunk.min(len.saturating_sub(at)));
            (len > 0).then_some((from + at, len))
        });
        let mut reads = stream::iter(chunks).map(move |(at, len)| {
            let (file, path) = (file.clone(), path.clone());
            async move {
                let bytes = file.read(at, len).await.map_err(|e| failed(&path, e))?;
                let ended = (bytes.len() as u64) < len;
                Ok((bytes, ended))
            }
        });
        if len.is_some() {
            return Ok(reader(reads.buffered(READS)));
        }
        // Most files end within the first read, which then goes alone.
        let first = reads
            .next()
            .await
            .expect("without a length, there is always more to ask for")
            .await;
        let first = stream::iter([first]);
        Ok(reader(first.chain(reads.buffered(READS))))
    }

    fn opened(&self, handle: SftpHandle) -> Opened {
        Opened {
            session: self.session.clone(),
            handle,
        }
    }
}

/// A file or directory that is closed there when this goes.
struct Opened {
    session: Arc<RawSftpSession>,
    handle: SftpHandle,
}

impl Opened {
    /// `len` bytes from `at` on, or fewer when the file ends. Servers may give less at once.
    async fn read(&self, at: u64, len: u64) -> Result<Vec<u8>, Error> {
        let mut out: Vec<u8> = Vec::new();
        while (out.len() as u64) < len {
            let got = out.len() as u64;
            let left = u32::try_from(len - got).expect("a chunk is small");
            let some = self.session.read(self.handle.clone(), at + got, left);
            match some.await {
                Ok(some) if some.data.is_empty() => break,
                Ok(some) if out.is_empty() => out = some.data,
                Ok(some) => out.extend(some.data),
                Err(Error::Status(s)) if s.status_code == StatusCode::Eof => break,
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (session, handle) = (self.session.clone(), self.handle.clone());
        runtime.spawn(async move { session.close(handle).await });
    }
}

/// What was read, and whether the file ended there.
type Chunk = Result<(Vec<u8>, bool), MachineError>;

/// The chunks as one, up to the one that says it is the last.
fn reader(chunks: impl Stream<Item = Chunk> + Send + 'static) -> Contents {
    let bytes = stream::unfold(Some(chunks.boxed()), |chunks| async {
        let mut chunks = chunks?;
        match chunks.next().await? {
            Ok((bytes, ended)) => Some((Ok(Cursor::new(bytes)), (!ended).then_some(chunks))),
            Err(e) => Some((Err(std::io::Error::from(e)), None)),
        }
    });
    Box::new(StreamReader::new(bytes.boxed()))
}

/// The one name in an answer about `of`.
fn only_name(of: &str, files: Vec<File>) -> Result<String, MachineError> {
    let Some(file) = files.into_iter().next() else {
        return Err(MachineError::Other(text!(
            "no answer about {path}",
            path = of
        )));
    };
    file.filename.into_string().map_err(|name| {
        MachineError::Other(text!(
            "{path} is {name}, which isn't UTF-8",
            path = of,
            name = name.to_string()
        ))
    })
}

fn stat(meta: &FileAttributes) -> Stat {
    // Without permissions, there is no telling what it is.
    let kind = match meta.permissions {
        Some(_) if meta.is_symlink() => Kind::Link,
        Some(_) if meta.is_dir() => Kind::Dir,
        Some(_) if meta.is_regular() => Kind::File,
        _ => Kind::Other,
    };
    Stat {
        kind,
        size: meta.size.unwrap_or(0),
        modified: meta.modified().ok(),
        uid: meta.uid,
    }
}

fn failed(what: &str, e: Error) -> MachineError {
    match e {
        Error::Status(s) if s.status_code == StatusCode::NoSuchFile => {
            MachineError::NotThere(what.to_owned())
        }
        Error::Status(s) if s.status_code == StatusCode::PermissionDenied => {
            MachineError::NoAccess(what.to_owned())
        }
        Error::Status(s)
            if matches!(
                s.status_code,
                StatusCode::ConnectionLost | StatusCode::NoConnection
            ) =>
        {
            MachineError::Lost(Text::raw(s.error_message))
        }
        // All that these say is that no answer came, or that it was cut off.
        Error::Timeout | Error::IO(_) | Error::UnexpectedBehavior(_) => {
            MachineError::Lost(Text::raw(e))
        }
        e => MachineError::Other(text!("{what}", what; e)),
    }
}
