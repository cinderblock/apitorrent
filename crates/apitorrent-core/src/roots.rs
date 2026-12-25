//! Storage roots and their marker files.
//!
//! A root is a directory the instance downloads into. For now that is the download
//! directory; per-root settings come with the content library's roots. Each root gets a
//! random id, stored per path, and a `.apitorrent-root` marker holding it. A desktop client
//! that maps the root to a local path (a network share) reads the marker through that path
//! before it trusts the mapping, so "open folder" never lands in the wrong place.

use apitorrent_text::{Text, text};
use std::path::Path;

use apitorrent_tracker::{Strict, unbound_http_client};
use apitorrent_types::share::ShareLocator;
use apitorrent_types::{LocatorCheck, RootMarker, StorageRoot};

use crate::db::Database;

fn meta_key(path: &str) -> String {
    format!("storage_root:{path}")
}

/// A root's share locators, by root id (a moved root is a new root, and starts without).
fn locators_key(id: &str) -> String {
    format!("storage_root_locators:{id}")
}

/// The root's saved share locators. A value that doesn't parse (written by a newer
/// version, say) is ignored with a warning rather than failing the start.
fn load_locators(db: &Database, id: &str) -> rusqlite::Result<Vec<String>> {
    let Some(json) = db.meta(&locators_key(id))? else {
        return Ok(Vec::new());
    };
    Ok(serde_json::from_str(&json).unwrap_or_else(|e| {
        tracing::warn!(root = id, error = %e, "stored share locators don't parse; ignoring them");
        Vec::new()
    }))
}

/// Save a root's share locators, already checked and normalised
/// ([`apitorrent_types::share::normalise_locators`]).
pub(crate) fn save_locators(db: &Database, id: &str, locators: &[String]) -> rusqlite::Result<()> {
    let json = serde_json::to_string(locators).expect("strings always serialise");
    db.set_meta(&locators_key(id), &json)
}

/// The root at `dir`, with the id made the first time `dir` was a root. A root moved to a
/// new path is a new root with a new id, so a mapping to the old location stops verifying.
pub(crate) fn root_for(db: &Database, dir: &Path) -> rusqlite::Result<StorageRoot> {
    let path = std::path::absolute(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .display()
        .to_string();
    let key = meta_key(&path);
    let id = if let Some(id) = db.meta(&key)? {
        id
    } else {
        let bytes: [u8; 16] = rand::random();
        let id = bytes.iter().fold(String::with_capacity(32), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        db.set_meta(&key, &id)?;
        id
    };
    let locators = load_locators(db, &id)?;
    Ok(StorageRoot { id, path, locators })
}

/// Write the root's marker, unless it already holds this id. A failure is only logged: a
/// read-only download directory shouldn't stop the instance; mappings to it just won't
/// verify.
pub(crate) fn write_marker(root: &StorageRoot) {
    let dir = Path::new(&root.path);
    let marker = dir.join(RootMarker::FILE_NAME);
    if std::fs::read(&marker)
        .ok()
        .and_then(|b| RootMarker::parse(&b))
        .is_some_and(|m| m.id == root.id)
    {
        return;
    }
    let json =
        serde_json::to_vec_pretty(&RootMarker::new(&root.id)).expect("a marker always serialises");
    // Write then rename, so a client never reads half a marker.
    let tmp = dir.join(format!("{}.tmp", RootMarker::FILE_NAME));
    let result = std::fs::write(&tmp, &json).and_then(|()| std::fs::rename(&tmp, &marker));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(
            path = %marker.display(),
            error = %e,
            "could not write the storage root marker; desktop path mappings to this root \
             can't be verified"
        );
    }
}

/// A marker is a few dozen bytes; anything much bigger isn't one.
const MAX_MARKER_BYTES: usize = 4096;

/// Fetch `<locator>/.apitorrent-root` and compare its id with the root's. Every outcome is
/// a message for the admin rather than an error: the check is advisory.
pub(crate) async fn check_web_locator(id: &str, locator: &ShareLocator) -> LocatorCheck {
    let Some(url) = locator.web_marker_url() else {
        return failed(text!("It isn't a web locator."));
    };
    let client = match unbound_http_client(Strict {
        user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")),
        timeout: std::time::Duration::from_secs(15),
        connect_timeout: std::time::Duration::from_secs(10),
    }) {
        Ok(c) => c,
        Err(e) => return failed(text!("Couldn't check it"; e)),
    };
    let mut response = match client.get(&url).send().await {
        Ok(r) => r,
        Err(e) => {
            return failed(text!(
                "The daemon couldn't fetch {url}: {why}. Links still show: browsers may reach \
                 it where the daemon can't.",
                url,
                why = Text::of(&e)
            ));
        }
    };
    let status = response.status();
    match status.as_u16() {
        200 => {}
        401 | 403 => {
            return failed(text!(
                "{url} answered HTTP {status}: the server needs a sign-in or refuses \
                 dotfiles, so it can't be checked from here. Links still show.",
                url,
                status = status.to_string()
            ));
        }
        404 => {
            return failed(text!(
                "{url} wasn't found (HTTP 404): the URL may not be this folder, or the \
                 server hides dotfiles.",
                url
            ));
        }
        _ => {
            return failed(text!(
                "{url} answered HTTP {status}.",
                url,
                status = status.to_string()
            ));
        }
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_MARKER_BYTES {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                return failed(text!(
                    "Reading {url} failed: {why}",
                    url,
                    why = Text::of(&e)
                ));
            }
        }
    }
    match RootMarker::parse(&body) {
        Some(m) if m.id == id => LocatorCheck {
            verified: true,
            message: text!("Serves this folder: its marker file matches."),
        },
        Some(_) => failed(text!(
            "{url} is another storage root's marker, so this URL serves a different folder.",
            url
        )),
        None => failed(text!(
            "{url} answered, but not with this folder's marker file: the URL may serve \
             another folder, or answer every path with one page.",
            url
        )),
    }
}

fn failed(message: Text) -> LocatorCheck {
    LocatorCheck {
        verified: false,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_per_path_and_markers_are_written() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Database::open(&tmp.path().join("db")).unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        let ra = root_for(&db, &a).unwrap();
        assert_eq!(root_for(&db, &a).unwrap(), ra);
        let rb = root_for(&db, &b).unwrap();
        assert_ne!(ra.id, rb.id);
        assert_eq!(ra.id.len(), 32);

        write_marker(&ra);
        let marker = std::fs::read(a.join(RootMarker::FILE_NAME)).unwrap();
        assert_eq!(RootMarker::parse(&marker).unwrap().id, ra.id);
        // A wrong marker (a copied directory, say) is corrected.
        std::fs::write(a.join(RootMarker::FILE_NAME), b"{}").unwrap();
        write_marker(&ra);
        let marker = std::fs::read(a.join(RootMarker::FILE_NAME)).unwrap();
        assert_eq!(RootMarker::parse(&marker).unwrap().id, ra.id);
        assert!(!a.join(".apitorrent-root.tmp").exists());
    }

    #[test]
    fn locators_are_saved_and_reloaded() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Database::open(&tmp.path().join("db")).unwrap();
        let root = root_for(&db, tmp.path()).unwrap();
        assert!(root.locators.is_empty());
        let saved = vec![r"\\nas\t".to_owned(), "nfs://nas/srv/t".to_owned()];
        save_locators(&db, &root.id, &saved).unwrap();
        assert_eq!(root_for(&db, tmp.path()).unwrap().locators, saved);
        // Junk in the database is ignored, not fatal.
        db.set_meta(&locators_key(&root.id), "{").unwrap();
        assert!(root_for(&db, tmp.path()).unwrap().locators.is_empty());
    }
}
