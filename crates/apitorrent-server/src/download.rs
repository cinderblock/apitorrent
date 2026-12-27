//! Answers that a browser saves as a file.

use std::io::{self, Read as _};

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};

use apitorrent_core::Core;

const CHUNK: usize = 256 * 1024;

/// `body`, to be saved as `name`. Never kept in a cache: these files hold secrets.
pub(crate) fn save_as(name: &str, content_type: &'static str, body: impl Into<Body>) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type.to_owned()),
            (header::CONTENT_DISPOSITION, attachment(name)),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        body.into(),
    )
        .into_response()
}

/// An open file as a body, read as it is sent.
pub(crate) fn file_body(core: &Core, file: std::fs::File) -> Body {
    let start = (file, core.sending().start());
    Body::from_stream(futures_util::stream::try_unfold(
        start,
        |(file, held)| async move {
            tokio::task::spawn_blocking(move || {
                let mut buf = Vec::with_capacity(CHUNK);
                (&file).take(CHUNK as u64).read_to_end(&mut buf)?;
                held.sent();
                Ok::<_, io::Error>((!buf.is_empty()).then(|| (Bytes::from(buf), (file, held))))
            })
            .await
            .map_err(io::Error::other)?
        },
    ))
}

/// A `Content-Disposition` that saves as `name`: its exact spelling for browsers that know
/// RFC 5987 (all current ones), and an ASCII stand-in.
pub(crate) fn attachment(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| if plain(c) || c == ' ' { c } else { '_' })
        .collect();
    let exact = encoded(name);
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{exact}")
}

fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}

/// `name` as one part of a URL's path.
pub(crate) fn encoded(name: &str) -> String {
    use std::fmt::Write as _;
    let mut exact = String::new();
    for b in name.bytes() {
        if plain(char::from(b)) {
            exact.push(char::from(b));
        } else {
            let _ = write!(exact, "%{b:02X}");
        }
    }
    exact
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_in_headers() {
        assert_eq!(
            attachment("Ubuntu 26.04.torrent"),
            "attachment; filename=\"Ubuntu 26.04.torrent\"; \
             filename*=UTF-8''Ubuntu%2026.04.torrent"
        );
        assert_eq!(
            attachment("é\"\r\n"),
            "attachment; filename=\"____\"; filename*=UTF-8''%C3%A9%22%0D%0A"
        );
    }
}
