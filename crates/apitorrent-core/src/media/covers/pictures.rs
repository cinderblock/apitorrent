//! Covers that were fetched, kept on disk for the next time.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use sha2::{Digest as _, Sha256};

/// The most that all of them take.
const MOST: u64 = 512 << 20;
/// Nothing from TMDB may be kept for more than six months.
const KEPT_FOR: Duration = Duration::from_hours(150 * 24);

/// A picture's type, from what it starts with; `None` when it isn't one that players show.
pub(super) fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}

fn path(dir: &Path, key: &str) -> PathBuf {
    dir.join(hex::encode(&Sha256::digest(key.as_bytes())[..16]))
}

/// The picture kept under `key`.
pub(super) async fn get(dir: &Path, key: &str) -> Option<Bytes> {
    let path = path(dir, key);
    let read = tokio::task::spawn_blocking(move || std::fs::read(path));
    let bytes = read.await.expect("reading a cover panicked").ok()?;
    mime(&bytes).map(|_| bytes.into())
}

/// Keep a picture. When that fails, it is fetched again the next time.
pub(super) async fn put(dir: &Path, key: &str, bytes: Bytes) {
    let (dir, path) = (dir.to_owned(), path(dir, key));
    let write = move || {
        std::fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        io::Write::write_all(&mut tmp, &bytes)?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok::<_, io::Error>(())
    };
    let written = tokio::task::spawn_blocking(write).await;
    if let Err(e) = written.expect("keeping a cover panicked") {
        tracing::warn!(error = %e, "couldn't keep a cover");
    }
}

/// Delete what is too old, and the oldest of what is too much.
pub(super) fn tidy(dir: &Path, now: SystemTime) -> io::Result<()> {
    tidy_to(dir, now, MOST)
}

fn tidy_to(dir: &Path, now: SystemTime, most: u64) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    let mut all = Vec::new();
    for e in entries {
        let e = e?;
        // One that is being written may be gone by now.
        let Ok(about) = e.metadata() else { continue };
        if about.is_file() {
            all.push((about.modified()?, about.len(), e.path()));
        }
    }
    // The newest first.
    all.sort_unstable_by(|a, b| b.cmp(a));
    let mut size = 0;
    for (at, length, path) in all {
        size += length;
        let old = now.duration_since(at).is_ok_and(|age| age >= KEPT_FOR);
        if old || size > most {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];

    #[tokio::test]
    async fn kept_until_it_is_old() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pictures");
        assert_eq!(get(&dir, "a").await, None);
        put(&dir, "a", JPEG.into()).await;
        put(&dir, "b", b"no picture".as_slice().into()).await;
        assert_eq!(get(&dir, "a").await.as_deref(), Some(JPEG));
        assert_eq!(get(&dir, "b").await, None);
        let now = SystemTime::now();
        tidy(&dir, now).unwrap();
        assert!(get(&dir, "a").await.is_some());
        tidy(&dir, now + KEPT_FOR + Duration::from_mins(1)).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // And no more than there is room for.
        for key in ["a", "b", "c"] {
            put(&dir, key, JPEG.into()).await;
        }
        tidy_to(&dir, now, 2 * JPEG.len() as u64).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        tidy(&root.path().join("none"), now).unwrap();
    }
}
