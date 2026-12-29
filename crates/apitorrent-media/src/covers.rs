//! Covers: what one is, and those that were fetched, kept on disk ([`pictures`]).

pub mod pictures;

use std::path::Path;

use bytes::Bytes;
use tokio::sync::Semaphore;

use crate::MediaError;
use crate::servers::Server;

/// A cover, whole.
#[derive(Debug, Clone)]
pub struct Cover {
    /// Another picture has another one.
    pub name: String,
    pub mime: &'static str,
    pub bytes: Bytes,
}

impl Cover {
    pub fn new(name: String, bytes: Bytes) -> Result<Self, MediaError> {
        let mime = pictures::mime(&bytes).ok_or(MediaError::NotFound)?;
        Ok(Self { name, mime, bytes })
    }
}

/// Whether what another server calls a picture can be part of an address here.
pub(crate) fn is_name(name: &str) -> bool {
    let known = name
        .rsplit_once('.')
        .is_some_and(|(stem, ending)| !stem.is_empty() && matches!(ending, "jpg" | "png"));
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    known && name.len() <= 200 && name.bytes().all(plain)
}

/// The cover `name` of something on another server, by its id `there`: the one kept in `dir`, or
/// else the server's, which is kept then. `going` limits how many are fetched at once.
pub async fn passed_on(
    server: &Server,
    there: &str,
    name: &str,
    small: bool,
    dir: &Path,
    going: &Semaphore,
) -> Result<Cover, MediaError> {
    if server.refuses() {
        return Err(MediaError::NotFound);
    }
    let key = format!("{} {name} {small}", server.id());
    if let Some(bytes) = pictures::get(dir, &key).await {
        return Cover::new(name.to_owned(), bytes);
    }
    let _one = going.acquire().await;
    // Someone else may have fetched it meanwhile.
    if let Some(bytes) = pictures::get(dir, &key).await {
        return Cover::new(name.to_owned(), bytes);
    }
    let (sent, bytes) = server.cover(there, small).await?;
    let cover = Cover::new(name.to_owned(), bytes)?;
    // Not another one that it has by now.
    if sent.as_deref() == Some(name) {
        pictures::put(dir, &key, cover.bytes.clone()).await;
    }
    Ok(cover)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_name("a1B2.jpg") && is_name("a-b_c.png"));
        for bad in ["", ".jpg", "a.svg", "a", "../a.jpg", "a b.jpg", "a?x.jpg"] {
            assert!(!is_name(bad), "{bad}");
        }
    }
}
