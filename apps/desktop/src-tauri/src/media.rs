//! A torrent's files for the window's player.
//!
//! The page can't reach the server itself, and a custom protocol answers in one go. So the
//! player gets a file a part at a time (`206`, as it asks for ranges anyway), while the app
//! keeps the server's answer open between parts: that keeps the file's pieces coming ahead of
//! the rest, as one connection from a browser does.

use apitorrent_text::Text;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, Manager as _, Runtime};
use tokio::sync::broadcast;

use crate::backend::Answer;
use crate::state::AppState;

/// The protocol's name; the page's address for it is in `web/src/desktop/bridge.ts`, and the
/// content security policy in `tauri.conf.json` allows it as media only.
pub const SCHEME: &str = "apitorrent-media";

/// The most one answer holds.
const PART: usize = 1024 * 1024;

/// How long to go on filling a part once there is something to play.
const FILL_FOR: Duration = Duration::from_millis(250);

/// How long an answer stays open for a player that has read enough for now.
const KEEP: Duration = Duration::from_secs(30);

/// Open answers for one file. A player reads a file's index from its end and then goes back;
/// where it was before that is of no more use.
const PER_FILE: usize = 2;

/// An answer that stopped at the end of a part.
struct Open {
    path: String,
    /// Where in the file the rest starts.
    at: u64,
    total: u64,
    kind: String,
    /// Read, but over the size of the part before.
    left: Bytes,
    answer: Answer,
    since: Instant,
}

/// The answers kept open.
#[derive(Clone)]
pub struct Media {
    open: Arc<Mutex<Vec<Open>>>,
    /// Files whose player closed; `None` for every one.
    closed: broadcast::Sender<Option<String>>,
}

impl Default for Media {
    fn default() -> Self {
        Self {
            open: Arc::default(),
            closed: broadcast::channel(16).0,
        }
    }
}

impl Media {
    /// The player of the file at `path` closed: nothing more is read for it.
    pub fn close(&self, path: &str) {
        self.open
            .lock()
            .expect("not poisoned")
            .retain(|o| o.path != path);
        let _ = self.closed.send(Some(path.to_owned()));
    }

    /// Nothing more is read, for any player.
    pub fn close_all(&self) {
        self.open.lock().expect("not poisoned").clear();
        let _ = self.closed.send(None);
    }

    fn take(&self, path: &str, at: u64) -> Option<Open> {
        let mut open = self.open.lock().expect("not poisoned");
        let i = open.iter().position(|o| o.path == path && o.at == at)?;
        Some(open.remove(i))
    }

    fn keep(&self, o: Open) {
        let mut open = self.open.lock().expect("not poisoned");
        while open.iter().filter(|x| x.path == o.path).count() >= PER_FILE {
            let oldest = open
                .iter()
                .enumerate()
                .filter(|(_, x)| x.path == o.path)
                .min_by_key(|(_, x)| x.since)
                .map(|(i, _)| i)
                .expect("there are some");
            open.remove(oldest);
        }
        open.push(o);
        drop(open);
        let all = Arc::clone(&self.open);
        tokio::spawn(async move {
            tokio::time::sleep(KEEP + Duration::from_millis(100)).await;
            all.lock()
                .expect("not poisoned")
                .retain(|o| o.since.elapsed() < KEEP);
        });
    }
}

/// Whether an API path is one file's content: `…/torrents/<id>/files/<n>/content`, or for a file
/// in an archive `…/files/<n>/archive/<number>/content`.
pub fn is_file_content(path: &str) -> bool {
    let parts = || {
        let (_, rest) = path.split_once("/api/v1/torrents/")?;
        let (id, rest) = rest.split_once("/files/")?;
        Some((id, rest.strip_suffix("/content")?))
    };
    apitorrent_client::is_api_path(path)
        && parts().is_some_and(|(id, file)| {
            let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
            let (n, inner) = file.split_once("/archive/").unwrap_or((file, "0"));
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && number(n)
                && number(inner)
        })
}

/// The one range a player asks for: where it starts, and its last byte if it says.
fn range(asked: Option<&str>) -> Option<(u64, Option<u64>)> {
    let Some(asked) = asked else {
        return Some((0, None));
    };
    let (from, to) = asked.trim().strip_prefix("bytes=")?.split_once('-')?;
    let from = from.parse().ok()?;
    if to.is_empty() {
        return Some((from, None));
    }
    let to = to.parse().ok()?;
    (to >= from).then_some((from, Some(to)))
}

/// The length of the whole file, from `bytes 5-9/10`.
fn total(content_range: &str) -> Option<u64> {
    content_range.rsplit_once('/')?.1.parse().ok()
}

fn refuse(status: StatusCode) -> Response<Vec<u8>> {
    let mut r = Response::new(Vec::new());
    *r.status_mut() = status;
    r
}

/// Answer the window's player.
pub async fn answer<R: Runtime>(app: &AppHandle<R>, req: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let path = percent_encoding::percent_decode_str(req.uri().path())
        .decode_utf8()
        .map(|p| p.trim_start_matches('/').to_owned())
        .unwrap_or_default();
    let path = format!("/{path}");
    if req.method() != tauri::http::Method::GET || !is_file_content(&path) {
        return refuse(StatusCode::NOT_FOUND);
    }
    let asked = req
        .headers()
        .get(header::RANGE)
        .map(|v| v.to_str().unwrap_or_default());
    let Some((from, to)) = range(asked) else {
        return refuse(StatusCode::RANGE_NOT_SATISFIABLE);
    };
    let state = app.state::<AppState>();
    let mut closed = state.media.closed.subscribe();
    let gone = async {
        while let Ok(p) = closed.recv().await {
            if p.is_none_or(|p| p == path) {
                break;
            }
        }
    };
    tokio::select! {
        r = part(&state, &path, from, to) => r,
        () = gone => refuse(StatusCode::GONE),
    }
}

async fn part(state: &AppState, path: &str, from: u64, to: Option<u64>) -> Response<Vec<u8>> {
    let kept = state.media.take(path, from);
    let mut open = match kept {
        Some(open) => open,
        None => match start(state, path, from).await {
            Ok(open) => open,
            Err(status) => return refuse(status),
        },
    };
    // Only what a player plays: the rest of a torrent's files have no business in the window.
    if !open.kind.starts_with("video/") && !open.kind.starts_with("audio/") {
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let last = to.map_or(open.total, |to| open.total.min(to.saturating_add(1)));
    let want = usize::try_from(last.saturating_sub(from)).map_or(PART, |n| n.min(PART));
    let Ok(body) = fill(&mut open, want).await else {
        // The player asks again, and hears then what is wrong.
        return refuse(StatusCode::BAD_GATEWAY);
    };
    if body.is_empty() {
        return refuse(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    open.at = from + body.len() as u64;
    let r = Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, &open.kind)
        .header(
            header::CONTENT_RANGE,
            format!("bytes {from}-{}/{}", open.at - 1, open.total),
        )
        .header(header::CONTENT_LENGTH, body.len())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'",
        )
        .body(body)
        .expect("the headers are valid");
    if open.at < open.total {
        open.since = Instant::now();
        state.media.keep(open);
    }
    r
}

/// Ask the server for the file from `from` on.
async fn start(state: &AppState, path: &str, from: u64) -> Result<Open, StatusCode> {
    let answer = match state.backend().await {
        Ok(b) => b.open(path, Some(&format!("bytes={from}-")), None).await,
        Err(e) => Err(e),
    };
    let answer = answer.map_err(|e| {
        tracing::warn!(error = %e, "couldn't read a file for the player");
        StatusCode::BAD_GATEWAY
    })?;
    if answer.status() != 206 {
        let status = match answer.status() {
            s @ 400.. => StatusCode::from_u16(s).unwrap_or(StatusCode::BAD_GATEWAY),
            _ => StatusCode::BAD_GATEWAY,
        };
        return Err(status);
    }
    let total = answer
        .header(header::CONTENT_RANGE.as_str())
        .and_then(total)
        .ok_or(StatusCode::BAD_GATEWAY)?;
    let kind = answer
        .header(header::CONTENT_TYPE.as_str())
        .unwrap_or_default()
        .to_owned();
    Ok(Open {
        path: path.to_owned(),
        at: from,
        total,
        kind,
        left: Bytes::new(),
        answer,
        since: Instant::now(),
    })
}

/// Read up to `want` bytes: at least one, however long that takes, and then what comes soon.
async fn fill(open: &mut Open, want: usize) -> Result<Vec<u8>, Text> {
    let mut body = Vec::with_capacity(want);
    let mut until = None;
    while body.len() < want {
        if open.left.is_empty() {
            let next = match until {
                None => open.answer.chunk().await?,
                Some(until) => match tokio::time::timeout_at(until, open.answer.chunk()).await {
                    Ok(next) => next?,
                    Err(_) => break,
                },
            };
            let Some(next) = next else { break };
            open.left = next;
            until.get_or_insert_with(|| tokio::time::Instant::now() + FILL_FOR);
        }
        let n = open.left.len().min(want - body.len());
        body.extend_from_slice(&open.left.split_to(n));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_files_content_is_played() {
        assert!(is_file_content("/api/v1/torrents/0a9f/files/12/content"));
        assert!(is_file_content(
            "/s/tv/api/v1/torrents/0a9f/files/0/content"
        ));
        assert!(is_file_content(
            "/api/v1/torrents/0a9f/files/12/archive/3/content"
        ));
        for other in [
            "/api/v1/settings",
            "/api/v1/torrents/0a9f/files/12/archive",
            "/api/v1/torrents/0a9f/files/12/archive/content",
            "/api/v1/torrents/0a9f/files/12/archive/3/archive/4/content",
            "/api/v1/torrents/0a9f/archive",
            "/api/v1/torrents/0a9f/files/x/content",
            "/api/v1/torrents/0a9f/files//content",
            "/api/v1/torrents/../files/1/content",
            "/api/v1/torrents/0a9f/files/1/../content",
            "/api/v1/torrents/0a9f/files/1/content?x=/content",
            "https://example.com/api/v1/torrents/0a9f/files/1/content",
        ] {
            assert!(!is_file_content(other), "{other}");
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(range(None), Some((0, None)));
        assert_eq!(range(Some("bytes=0-")), Some((0, None)));
        assert_eq!(range(Some("bytes=5-9")), Some((5, Some(9))));
        for bad in ["bytes=9-5", "bytes=-5", "items=0-", "bytes=0-1,4-5", ""] {
            assert_eq!(range(Some(bad)), None, "{bad}");
        }
        assert_eq!(total("bytes 5-9/10"), Some(10));
        assert_eq!(total("bytes 5-9/*"), None);
    }

    fn kept(path: &str, at: u64, since: Instant) -> Open {
        Open {
            path: path.to_owned(),
            at,
            total: 100,
            kind: "video/mp4".to_owned(),
            left: Bytes::new(),
            answer: Answer::of(206, &[b"abc", b"defgh"]),
            since,
        }
    }

    #[tokio::test]
    async fn a_part_ends_where_it_should_and_the_next_goes_on() {
        let mut open = kept("/a", 0, Instant::now());
        assert_eq!(fill(&mut open, 5).await.unwrap(), b"abcde");
        assert_eq!(fill(&mut open, 5).await.unwrap(), b"fgh");
        assert_eq!(fill(&mut open, 5).await.unwrap(), b"");
    }

    #[tokio::test]
    async fn few_answers_stay_open() {
        let media = Media::default();
        let now = Instant::now();
        for (path, at) in [("/a", 1), ("/b", 1), ("/a", 2), ("/a", 3)] {
            media.keep(kept(path, at, now + Duration::from_millis(at)));
        }
        assert!(media.take("/a", 1).is_none(), "the oldest made room");
        assert!(media.take("/a", 2).is_some());
        assert!(media.take("/a", 2).is_none(), "it is in use");
        media.close("/a");
        assert!(media.take("/a", 3).is_none());
        assert!(media.take("/b", 1).is_some());
    }
}
