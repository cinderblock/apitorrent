//! The files there, over SFTP. Only what reads is used.

use apitorrent_import::machine::{Contents, Entry, Kind, MachineError, Stat};
use russh::client::Handle;
use russh_sftp::client::error::Error;
use russh_sftp::client::fs::Metadata;
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::StatusCode;
use tokio::io::{AsyncSeekExt as _, SeekFrom};

use crate::Checker;

/// Reads on their way at once. With the 255 KiB that current servers send for each, that is as
/// much as a fast line to another continent holds.
const READS: usize = 64;
/// For one answer. On a slow line, all the reads before it come first.
const TIMEOUT_SECS: u64 = 120;

pub(crate) struct Files(SftpSession);

impl Files {
    pub(crate) async fn open(handle: &Handle<Checker>) -> Result<Self, String> {
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| e.to_string())?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| e.to_string())?;
        let config = Config {
            max_concurrent_reads: READS,
            request_timeout_secs: TIMEOUT_SECS,
            ..Config::default()
        };
        SftpSession::new_with_config(channel.into_stream(), config)
            .await
            .map(Self)
            .map_err(|e| e.to_string())
    }

    pub(crate) async fn home(&self) -> Result<String, MachineError> {
        let home = self
            .0
            .canonicalize(".")
            .await
            .map_err(|e| failed("the home directory", e))?;
        home.into_string()
            .map_err(|home| MachineError::Other(format!("the name of {home} isn't UTF-8")))
    }

    pub(crate) async fn stat(&self, path: &str) -> Result<Stat, MachineError> {
        let meta = self.0.metadata(path).await.map_err(|e| failed(path, e))?;
        Ok(stat(&meta))
    }

    pub(crate) async fn list(&self, path: &str) -> Result<Vec<Entry>, MachineError> {
        let dir = self.0.read_dir(path).await.map_err(|e| failed(path, e))?;
        let mut out = Vec::new();
        for entry in dir {
            match entry.file_name().into_string() {
                Ok(name) if name == "." || name == ".." => {}
                Ok(name) => out.push(Entry {
                    name,
                    stat: stat(&entry.metadata()),
                }),
                Err(name) => tracing::debug!(%path, ?name, "left out: the name isn't UTF-8"),
            }
        }
        Ok(out)
    }

    pub(crate) async fn read_link(&self, path: &str) -> Result<String, MachineError> {
        let to = self.0.read_link(path).await.map_err(|e| failed(path, e))?;
        to.into_string()
            .map_err(|to| MachineError::Other(format!("{path} points to {to}, which isn't UTF-8")))
    }

    pub(crate) async fn read(&self, path: &str, from: u64) -> Result<Contents, MachineError> {
        let mut file = self.0.open(path).await.map_err(|e| failed(path, e))?;
        if from > 0 {
            file.seek(SeekFrom::Start(from))
                .await
                .map_err(|e| MachineError::Other(format!("{path}: {e}")))?;
        }
        Ok(Box::new(file))
    }
}

fn stat(meta: &Metadata) -> Stat {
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
            MachineError::Lost(s.error_message)
        }
        e => MachineError::Other(format!("{what}: {e}")),
    }
}
