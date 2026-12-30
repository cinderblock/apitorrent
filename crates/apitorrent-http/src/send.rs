//! A file as the answer to a request: the whole, or the part that is asked for.

use apitorrent_text::text;
use std::io;
use std::ops::Range;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

use apitorrent_media::MediaError;
use apitorrent_media::cache::{Cached, CopyError};
use apitorrent_media::servers::Distant;

use crate::{Slot, Slots, error};

/// How much is read at a time.
const CHUNK: u64 = 256 * 1024;
/// The first read is smaller: a player that jumps gets going sooner.
const FIRST_CHUNK: u64 = 64 * 1024;
/// How long an answer waits for its first bytes, so that it can still say why they don't come.
/// After that it starts without them. Reverse proxies give up after a minute (nginx) or later.
pub const FIRST_WAIT: Duration = Duration::from_secs(45);

/// An open file.
pub trait Contents: Send + 'static {
    /// Why a part of it can't be had.
    type Error: std::error::Error + Send + Sync + 'static;

    fn length(&self) -> u64;

    /// Up to `len` bytes from `from` on, and at least one.
    fn read(
        &mut self,
        from: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, Self::Error>> + Send;

    /// The answer that says why it can't be had.
    fn refusal(e: &Self::Error) -> Response;
}

/// Whether whoever asked for a file may still have it, while it goes out.
pub trait Grant: Send + 'static {
    fn holds(&mut self) -> impl Future<Output = bool> + Send;
}

/// For a file that nobody has to be asked about: the copy of one on another server ends by
/// itself when that server is removed.
#[derive(Debug, Clone, Copy)]
pub struct Always;

impl Grant for Always {
    fn holds(&mut self) -> impl Future<Output = bool> + Send {
        std::future::ready(true)
    }
}

impl Contents for Cached {
    type Error = CopyError;

    fn length(&self) -> u64 {
        Self::length(self)
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, CopyError> {
        Self::read(self, from, len).await
    }

    fn refusal(e: &CopyError) -> Response {
        let status = match e {
            CopyError::NotFound => StatusCode::NOT_FOUND,
            CopyError::Stalled => StatusCode::SERVICE_UNAVAILABLE,
            CopyError::Failed(why) => {
                // The reason can name a path.
                tracing::warn!(error = %why, "the copy of a file could not be sent");
                StatusCode::CONFLICT
            }
        };
        let mut r = status.into_response();
        if status == StatusCode::SERVICE_UNAVAILABLE {
            r.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("10"));
        }
        r
    }
}

impl Contents for Distant {
    type Error = MediaError;

    fn length(&self) -> u64 {
        Self::length(self)
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, MediaError> {
        Self::read(self, from, len).await
    }

    fn refusal(e: &MediaError) -> Response {
        match e {
            MediaError::NotFound | MediaError::BadSearch => StatusCode::NOT_FOUND,
            MediaError::Unreachable(_) => StatusCode::SERVICE_UNAVAILABLE,
        }
        .into_response()
    }
}

/// An open file, and who it goes to.
#[derive(Debug)]
pub struct Outgoing<'a, C, G> {
    pub file: C,
    /// Its `ETag`.
    pub tag: String,
    pub content_type: &'static str,
    /// When it was asked for.
    pub started: tokio::time::Instant,
    pub slots: &'a Slots,
    /// How long it may wait for a slot.
    pub wait: Duration,
    pub who: &'a str,
    pub access: G,
}

impl<C: Contents, G: Grant> Outgoing<'_, C, G> {
    /// The answer to a request for it: the whole, a part, or why not.
    pub async fn send(self, method: &Method, headers: &HeaderMap) -> Response {
        let Self { mut file, tag, .. } = self;
        let given = |name| {
            headers
                .get(name)
                .and_then(|v: &HeaderValue| v.to_str().ok())
        };
        if given(header::IF_NONE_MATCH).is_some_and(|v| names_tag(v, &tag)) {
            return (StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response();
        }
        let range = given(header::RANGE)
            .filter(|_| given(header::IF_RANGE).is_none_or(|v| v.trim() == tag))
            .map_or(Asked::Whole, |v| asked(v, file.length()));
        let (status, part) = match range {
            Asked::Whole => (StatusCode::OK, 0..file.length()),
            Asked::Part(part) => (StatusCode::PARTIAL_CONTENT, part),
            Asked::Beyond => return beyond(file.length()),
        };
        let mut answer = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, self.content_type)
            .header(header::CONTENT_LENGTH, part.end - part.start)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ETAG, tag);
        if status == StatusCode::PARTIAL_CONTENT {
            let what = format!("bytes {}-{}/{}", part.start, part.end - 1, file.length());
            answer = answer.header(header::CONTENT_RANGE, what);
        }
        let body = if method == Method::HEAD || part.is_empty() {
            Body::empty()
        } else {
            let Some(slot) = self.slots.take_within(self.who, self.wait).await else {
                return busy();
            };
            let first = (part.end - part.start).min(FIRST_CHUNK);
            let first = usize::try_from(first).expect("small");
            let read = file.read(part.start, first);
            let first = match tokio::time::timeout_at(self.started + FIRST_WAIT, read).await {
                Ok(Ok(bytes)) => Some(bytes),
                Ok(Err(e)) => return C::refusal(&e),
                // It comes, but slowly.
                Err(_) => None,
            };
            Sending {
                file,
                part,
                first,
                access: self.access,
                slot,
            }
            .into_body()
        };
        answer.body(body).expect("the headers are valid")
    }
}

/// The answer when there is no [`Slot`] left.
pub fn busy() -> Response {
    let r = error(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_downloads",
        text!("too many files are being downloaded or played at once"),
    );
    ([(header::RETRY_AFTER, "10")], r).into_response()
}

/// The answer to a range that starts past the end.
pub fn beyond(length: u64) -> Response {
    let mut r = error(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "bad_range",
        text!("the file is shorter than that"),
    )
    .into_response();
    let length = HeaderValue::try_from(format!("bytes */{length}")).expect("plain ASCII");
    r.headers_mut().insert(header::CONTENT_RANGE, length);
    r
}

/// An open file on its way out.
struct Sending<C, G> {
    file: C,
    /// What is left to send.
    part: Range<u64>,
    first: Option<Bytes>,
    access: G,
    slot: Slot,
}

impl<C: Contents, G: Grant> Sending<C, G> {
    fn into_body(self) -> Body {
        Body::from_stream(futures_util::stream::try_unfold(self, |mut s| async move {
            let bytes = s.next().await?;
            Ok::<_, io::Error>(bytes.map(|b| (b, s)))
        }))
    }

    /// An error ends the connection short of its length, so nobody takes it for the whole.
    async fn next(&mut self) -> io::Result<Option<Bytes>> {
        if self.part.is_empty() {
            return Ok(None);
        }
        if !self.access.holds().await {
            return Err(io::Error::other(text!("access was taken away")));
        }
        let bytes = if let Some(first) = self.first.take() {
            first
        } else {
            let len = (self.part.end - self.part.start).min(CHUNK);
            let len = usize::try_from(len).expect("small");
            self.file
                .read(self.part.start, len)
                .await
                .inspect_err(|e| tracing::debug!(error = %e, "a file ended early"))
                .map_err(io::Error::other)?
        };
        self.part.start += bytes.len() as u64;
        self.slot.sent();
        Ok(Some(bytes))
    }
}

/// Which part of a file someone wants.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Whole,
    Part(Range<u64>),
    /// None of it is in the file.
    Beyond,
}

/// What a `Range` header asks for. One that makes no sense, or names several parts, gets the
/// whole file, as the standard allows (RFC 9110, 14.2).
pub fn asked(range: &str, length: u64) -> Asked {
    let Some((unit, spec)) = range.split_once('=') else {
        return Asked::Whole;
    };
    let Some((from, to)) = spec.trim().split_once('-') else {
        return Asked::Whole;
    };
    if !unit.trim().eq_ignore_ascii_case("bytes") || spec.contains(',') {
        return Asked::Whole;
    }
    let number = |s: &str| {
        let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        // More than fits is past the end of any file.
        digits.then(|| s.parse::<u64>().unwrap_or(u64::MAX))
    };
    let (from, to) = (from.trim(), to.trim());
    let part = match (number(from), number(to)) {
        (Some(a), Some(b)) if a <= b => a..b.saturating_add(1).min(length),
        (Some(a), None) if to.is_empty() => a..length,
        (None, Some(n)) if from.is_empty() => {
            if n == 0 {
                return Asked::Beyond;
            }
            length.saturating_sub(n)..length
        }
        _ => return Asked::Whole,
    };
    if part.start < length {
        Asked::Part(part)
    } else {
        Asked::Beyond
    }
}

/// Whether an `If-None-Match` names `tag`.
fn names_tag(given: &str, tag: &str) -> bool {
    given.split(',').any(|t| {
        let t = t.trim();
        t == "*" || t.strip_prefix("W/").unwrap_or(t) == tag
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        use Asked::{Beyond, Part, Whole};
        for (range, expected) in [
            ("bytes=0-", Part(0..1000)),
            ("bytes=0-0", Part(0..1)),
            ("bytes=10-19", Part(10..20)),
            ("Bytes = 10 - 19", Part(10..20)),
            ("bytes=990-2000", Part(990..1000)),
            ("bytes=999-", Part(999..1000)),
            ("bytes=-10", Part(990..1000)),
            ("bytes=-5000", Part(0..1000)),
            ("bytes=0-99999999999999999999999", Part(0..1000)),
            ("bytes=1000-", Beyond),
            ("bytes=99999999999999999999999-", Beyond),
            ("bytes=-0", Beyond),
            ("bytes=20-10", Whole),
            ("bytes=0-1,5-6", Whole),
            ("bytes=-", Whole),
            ("bytes=+1-5", Whole),
            ("bytes=a-b", Whole),
            ("items=0-1", Whole),
            ("nonsense", Whole),
            ("", Whole),
        ] {
            assert_eq!(asked(range, 1000), expected, "{range}");
        }
        assert_eq!(asked("bytes=0-", 0), Beyond);
        assert_eq!(asked("bytes=-1", 0), Beyond);
    }

    #[test]
    fn tags() {
        assert!(names_tag("\"a\", W/\"b\"", "\"b\""));
        assert!(names_tag("*", "\"b\""));
        assert!(!names_tag("\"a\"", "\"b\""));
    }
}
