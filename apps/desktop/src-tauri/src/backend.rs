//! The active connection, Remote or Local, behind one interface: API requests and the sync
//! socket.

use std::sync::Arc;

use std::time::Duration;

use bytes::Bytes;

use apitorrent_client::{RawResponse, Remote, SyncSocket};
use apitorrent_server::EmbeddedStream;
use apitorrent_types::backup::RestorePreview;
use apitorrent_types::{ApiError, StorageRoot};

use crate::local::LocalNode;

/// Why the server refused, in its own words when it gave any.
pub fn problem(answer: &RawResponse) -> String {
    serde_json::from_slice::<ApiError>(&answer.body).map_or_else(
        |_| format!("the server answered {}", answer.status),
        |e| e.message,
    )
}

/// The server ends a file it can't go on with sooner than this, so a longer silence is a
/// connection that went away.
const SILENCE: Duration = Duration::from_secs(120);

/// The most that is read of an answer that says what is wrong.
const MAX_PROBLEM: usize = 64 * 1024;

/// An answer that is read a piece at a time, however long it is.
pub enum Answer {
    Remote(apitorrent_client::Answer),
    Local(EmbeddedStream),
    #[cfg(test)]
    Made {
        status: u16,
        headers: Vec<(&'static str, String)>,
        chunks: std::collections::VecDeque<Bytes>,
    },
}

impl Answer {
    pub fn status(&self) -> u16 {
        match self {
            Self::Remote(a) => a.status(),
            Self::Local(a) => a.status(),
            #[cfg(test)]
            Self::Made { status, .. } => *status,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        match self {
            Self::Remote(a) => a.header(name),
            Self::Local(a) => a.header(name),
            #[cfg(test)]
            Self::Made { headers, .. } => headers
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.as_str()),
        }
    }

    /// The next piece of the body; `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, String> {
        let next = async {
            match self {
                Self::Remote(a) => a.chunk().await.map_err(|e| e.to_string()),
                Self::Local(a) => a.chunk().await.map_err(|e| e.to_string()),
                #[cfg(test)]
                Self::Made { chunks, .. } => Ok(chunks.pop_front()),
            }
        };
        tokio::time::timeout(SILENCE, next)
            .await
            .map_err(|_| "the server stopped answering".to_owned())?
    }

    /// The whole answer, for one that isn't a file.
    pub async fn read(&mut self) -> Result<RawResponse, String> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_PROBLEM {
                break;
            }
        }
        Ok(RawResponse {
            status: self.status(),
            content_type: self.header("content-type").map(str::to_owned),
            body,
        })
    }
}

#[cfg(test)]
impl Answer {
    pub fn of(status: u16, chunks: &[&'static [u8]]) -> Self {
        Self::Made {
            status,
            headers: Vec::new(),
            chunks: chunks.iter().map(|c| Bytes::from_static(c)).collect(),
        }
    }

    pub fn with_header(mut self, name: &'static str, value: &str) -> Self {
        if let Self::Made { headers, .. } = &mut self {
            headers.push((name, value.to_owned()));
        }
        self
    }
}

#[derive(Debug, Clone)]
pub enum Backend {
    Remote(Remote),
    Local(Arc<LocalNode>),
}

impl Backend {
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<RawResponse, String> {
        match self {
            Self::Remote(r) => r
                .request(method, path, body, content_type)
                .await
                .map_err(|e| e.to_string()),
            Self::Local(node) => {
                if !apitorrent_client::is_api_path(path) {
                    return Err(format!("not an API path: {path}"));
                }
                let r = node
                    .embedded
                    .request(method, path, body, content_type)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(RawResponse {
                    status: r.status,
                    content_type: r.content_type,
                    body: r.body,
                })
            }
        }
    }

    /// Get an API path and read the answer as it comes, from byte `range` on when it is given
    /// (as in a `Range` header). With `if_range` it is only that part while it still has this
    /// tag, else all of it.
    pub async fn open(
        &self,
        path: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Answer, String> {
        match self {
            Self::Remote(r) => r
                .open(path, range, if_range)
                .await
                .map(Answer::Remote)
                .map_err(|e| e.to_string()),
            Self::Local(node) => {
                if !apitorrent_client::is_api_path(path) {
                    return Err(format!("not an API path: {path}"));
                }
                node.embedded
                    .open(path, range, if_range)
                    .await
                    .map(Answer::Local)
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Write the backup `name`, at the API path `path`, to `out`.
    pub async fn save_backup(
        &self,
        path: &str,
        name: &str,
        mut out: std::fs::File,
    ) -> Result<(), String> {
        match self {
            Self::Remote(r) => {
                let mut out = tokio::fs::File::from_std(out);
                match r.download(path, &mut out).await {
                    Ok(None) => Ok(()),
                    Ok(Some(answer)) => Err(problem(&answer)),
                    Err(e) => Err(e.to_string()),
                }
            }
            Self::Local(node) => {
                let mut from = node
                    .core
                    .open_backup(name)
                    .await
                    .map_err(|e| e.to_string())?;
                tokio::task::spawn_blocking(move || std::io::copy(&mut from, &mut out))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }

    /// Have the server read a backup: what restoring it would do.
    pub async fn open_backup(
        &self,
        path: &str,
        file: std::fs::File,
    ) -> Result<RestorePreview, String> {
        match self {
            Self::Remote(r) => {
                let answer = r
                    .upload(path, file, "application/zip")
                    .await
                    .map_err(|e| e.to_string())?;
                if answer.status != 200 {
                    return Err(problem(&answer));
                }
                serde_json::from_slice(&answer.body).map_err(|e| e.to_string())
            }
            Self::Local(node) => node.core.read_backup(file).await.map_err(|e| e.to_string()),
        }
    }

    /// The sync socket of `space` (`None`: the user's default space); with `chunks`, a
    /// large snapshot comes in parts.
    pub async fn sync(&self, space: Option<&str>, chunks: bool) -> Result<SyncSocket, String> {
        match self {
            Self::Remote(r) => r.sync_with(space, chunks).await.map_err(|e| e.to_string()),
            Self::Local(node) => {
                let path = apitorrent_client::sync_path(space).map_err(|e| e.to_string())?;
                // Over the in-process connection only the path and query matter, and the
                // host passes the server's loopback check.
                let query = if chunks { "?chunks=1" } else { "" };
                let url = format!("ws://localhost{path}{query}");
                let io = node.embedded.connect().map_err(|e| e.to_string())?;
                apitorrent_client::remote::websocket_over(Box::new(io), &url, None)
                    .await
                    .map_err(|e| e.to_string())
            }
        }
    }

    pub async fn roots(&self) -> Result<Vec<StorageRoot>, String> {
        if let Self::Local(node) = self {
            return Ok(node.core.storage_roots());
        }
        let resp = self.request("GET", "/api/v1/roots", None, None).await?;
        match resp.status {
            200 => serde_json::from_slice(&resp.body).map_err(|e| e.to_string()),
            // An older daemon without storage roots: nothing to verify against.
            404 => Ok(Vec::new()),
            s => Err(format!(
                "the server answered {s}: {}",
                String::from_utf8_lossy(&resp.body)
            )),
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }
}
