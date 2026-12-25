//! `GET /folders?path=…`: the folders on the daemon's machine, for the folder browser that
//! picks a space's storage roots and download folder, and with `files=true` their files, to
//! pick what to make a torrent of. Server admins only: they choose where spaces may save.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use apitorrent_text::text;
use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_types::folders::{FileInFolder, FolderEntry, FolderListing};
use apitorrent_types::spaces::DEFAULT_SPACE;

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::error;
use crate::space::server_admin;

/// The most folders one listing returns, and the most files; a folder with more says it was
/// cut short.
const MAX_FOLDERS: usize = 5000;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default().routes(routes!(list))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct FoldersQuery {
    /// The folder to look in; without it, the places to start from.
    #[serde(default)]
    path: Option<String>,
    /// List the files as well.
    #[serde(default)]
    files: bool,
}

/// The folders on the server, for picking one.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/folders",
    operation_id = "listFolders",
    tag = "Settings",
    params(FoldersQuery),
    responses((status = 200, body = FolderListing))
)]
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
    let listed =
        tokio::task::spawn_blocking(move || listing(path.as_deref(), q.files, &known)).await;
    match listed {
        Ok(Ok(l)) => Json(l).into_response(),
        Ok(Err(r)) => r,
        Err(e) => {
            tracing::warn!(error = %e, "listing folders failed");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                text!("could not list the folders"),
            )
            .into_response()
        }
    }
}

fn listing(
    path: Option<&str>,
    with_files: bool,
    known: &[PathBuf],
) -> Result<FolderListing, Response> {
    let places = places(known);
    let Some(path) = path else {
        return Ok(FolderListing {
            path: None,
            parent: None,
            folders: places.clone(),
            files: Vec::new(),
            truncated: false,
            places,
        });
    };
    let dir = Path::new(path);
    if !dir.is_absolute() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "relative_path",
            text!("give the folder's full path"),
        )
        .into_response());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| unreadable(path, &e))?;
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut truncated = false;
    for entry in entries.flatten() {
        // Follows links, so a link to a folder is listed as one.
        let Ok(kind) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if !(kind.is_dir() || (with_files && kind.is_file())) {
            continue;
        }
        // A name that isn't Unicode can't make the round trip through the page.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if kind.is_file() {
            if files.len() == MAX_FOLDERS {
                truncated = true;
            } else {
                files.push(FileInFolder {
                    path: shown(&entry.path()),
                    name,
                    size: kind.len(),
                });
            }
            continue;
        }
        if folders.len() == MAX_FOLDERS {
            truncated = true;
            if with_files {
                continue;
            }
            break;
        }
        folders.push(FolderEntry {
            path: shown(&entry.path()),
            name,
        });
    }
    folders.sort_by_cached_key(|f| (f.name.to_lowercase(), f.name.clone()));
    files.sort_by_cached_key(|f| (f.name.to_lowercase(), f.name.clone()));
    Ok(FolderListing {
        path: Some(shown(dir)),
        parent: dir.parent().map(shown),
        folders,
        files,
        truncated,
        places,
    })
}

fn unreadable(path: &str, e: &std::io::Error) -> Response {
    let (status, code, message) = match e.kind() {
        std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "no_such_folder",
            text!("there is no folder {path}", path),
        ),
        std::io::ErrorKind::PermissionDenied => (
            StatusCode::FORBIDDEN,
            "folder_denied",
            text!("the server may not read {path}", path),
        ),
        _ => (
            StatusCode::BAD_REQUEST,
            "unreadable_folder",
            text!("cannot read {path}", path; e),
        ),
    };
    error(status, code, message).into_response()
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
        let l = listing(Some(&path), false, &[]).unwrap();
        let names: Vec<_> = l.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "gamma"]);
        assert_eq!(l.path.as_deref(), Some(path.as_str()));
        assert_eq!(l.parent, root.path().parent().map(shown));
        assert_eq!(l.folders[0].path, shown(&root.path().join("Alpha")));
        assert!(l.files.is_empty());
        assert!(!l.truncated);

        let l = listing(Some(&path), true, &[]).unwrap();
        assert_eq!(l.folders.len(), 3);
        assert_eq!(l.files.len(), 1);
        assert_eq!((l.files[0].name.as_str(), l.files[0].size), ("file.txt", 1));
        assert_eq!(l.files[0].path, shown(&root.path().join("file.txt")));
    }

    #[test]
    fn starts_from_places() {
        let root = tempfile::tempdir().unwrap();
        let l = listing(None, false, &[root.path().to_owned()]).unwrap();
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
        let r = listing(Some("relative/dir"), false, &[]).unwrap_err();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let root = tempfile::tempdir().unwrap();
        let missing = shown(&root.path().join("nope"));
        let r = listing(Some(&missing), false, &[]).unwrap_err();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}
