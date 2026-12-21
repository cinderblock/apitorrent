//! The active connection, Remote or Local, behind one interface: API requests and the sync
//! socket.

use std::sync::Arc;

use apitorrent_client::{RawResponse, Remote, SyncSocket};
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
