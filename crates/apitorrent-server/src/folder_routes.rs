//! `GET /folders?path=…`: the folders on the daemon's machine, for the folder browser that
//! picks a space's storage roots and download folder. Server admins only: they choose
//! where spaces may save, and the listing shows folder names only, never files.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};

use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;

use apitorrent_types::folders::{FolderEntry, FolderListing};
use apitorrent_types::spaces::DEFAULT_SPACE;

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::error;
use crate::space::server_admin;

/// The most folders one listing returns; a folder with more says it was cut short.
const MAX_FOLDERS: usize = 5000;

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/folders", get(list))
}

#[derive(Debug, Deserialize)]
pub(crate) struct FoldersQuery {
    #[serde(default)]
    path: Option<String>,
}

async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<FoldersQuery>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let mut known = vec![s.core.download_dir(DEFAULT_SPACE)];
    known.extend(
        s.core
            .storage_roots()
            .into_iter()
            .map(|r| PathBuf::from(r.path)),
    );
    let path = q
        .path
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    let listed = tokio::task::spawn_blocking(move || listing(path.as_deref(), &known)).await;
    match listed {
        Ok(Ok(l)) => Json(l).into_response(),
        Ok(Err(r)) => r,
        Err(e) => {
            tracing::warn!(error = %e, "listing folders failed");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "could not list the folders",
            )
            .into_response()
        }
    }
}

fn listing(path: Option<&str>, known: &[PathBuf]) -> Result<FolderListing, Response> {
    let places = places(known);
    let Some(path) = path else {
        return Ok(FolderListing {
            path: None,
            parent: None,
            folders: places.clone(),
            truncated: false,
            places,
        });
    };
    let dir = Path::new(path);
    if !dir.is_absolute() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "relative_path",
            "give the folder's full path",
        )
        .into_response());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| unreadable(path, &e))?;
    let mut folders = Vec::new();
    let mut truncated = false;
    for entry in entries.flatten() {
        // Follows links, so a link to a folder is listed as one.
        if !entry.path().is_dir() {
            continue;
        }
        // A name that isn't Unicode can't make the round trip through the page.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if folders.len() == MAX_FOLDERS {
            truncated = true;
            break;
        }
        folders.push(FolderEntry {
            path: shown(&entry.path()),
            name,
        });
    }
    folders.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(FolderListing {
        path: Some(shown(dir)),
        parent: dir.parent().map(shown),
        folders,
        truncated,
        places,
    })
}

fn unreadable(path: &str, e: &std::io::Error) -> Response {
    let (status, code, message) = match e.kind() {
        std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "no_such_folder",
            format!("there is no folder {path}"),
        ),
        std::io::ErrorKind::PermissionDenied => (
            StatusCode::FORBIDDEN,
            "folder_denied",
            format!("the server may not read {path}"),
        ),
        _ => (
            StatusCode::BAD_REQUEST,
            "unreadable_folder",
            format!("cannot read {path}: {e}"),
        ),
    };
    error(status, code, &message).into_response()
}

fn shown(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Where to start browsing: home, the download folder and the storage roots that exist,
/// then the top of the file system (`/`, or each drive on Windows).
fn places(known: &[PathBuf]) -> Vec<FolderEntry> {
    let mut out: Vec<FolderEntry> = Vec::new();
    let mut add = |name: String, path: &Path| {
        let path = shown(path);
        if path.is_empty() || out.iter().any(|p| p.path == path) {
            return;
        }
        out.push(FolderEntry { name, path });
    };
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if let Some(home) = home.map(PathBuf::from).filter(|h| h.is_dir()) {
        add("Home".to_owned(), &home);
    }
    for (i, dir) in known.iter().enumerate() {
        if dir.is_dir() {
            let name = if i == 0 {
                "Download folder".to_owned()
            } else {
                shown(dir)
            };
            add(name, dir);
        }
    }
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            let drive = format!("{}:\\", char::from(letter));
            if Path::new(&drive).is_dir() {
                add(drive.clone(), Path::new(&drive));
            }
        }
    } else {
        add("/".to_owned(), Path::new("/"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_only_sorted_by_name() {
        let root = tempfile::tempdir().unwrap();
        for d in ["beta", "Alpha", "gamma"] {
            std::fs::create_dir(root.path().join(d)).unwrap();
        }
        std::fs::write(root.path().join("file.txt"), b"x").unwrap();
        let path = shown(root.path());
        let l = listing(Some(&path), &[]).unwrap();
        let names: Vec<_> = l.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "gamma"]);
        assert_eq!(l.path.as_deref(), Some(path.as_str()));
        assert_eq!(l.parent, root.path().parent().map(shown));
        assert_eq!(l.folders[0].path, shown(&root.path().join("Alpha")));
        assert!(!l.truncated);
    }

    #[test]
    fn starts_from_places() {
        let root = tempfile::tempdir().unwrap();
        let l = listing(None, &[root.path().to_owned()]).unwrap();
        assert_eq!(l.path, None);
        assert_eq!(l.folders, l.places);
        assert!(
            l.places
                .iter()
                .any(|p| p.name == "Download folder" && p.path == shown(root.path()))
        );
    }

    #[test]
    fn refuses_relative_and_missing_folders() {
        let r = listing(Some("relative/dir"), &[]).unwrap_err();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let root = tempfile::tempdir().unwrap();
        let missing = shown(&root.path().join("nope"));
        let r = listing(Some(&missing), &[]).unwrap_err();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}
