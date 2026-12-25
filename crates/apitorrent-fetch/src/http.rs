//! Files from links, over HTTP and HTTPS.
//!
//! [`Http::open`] asks for a link and says what is there, without reading more than the
//! beginning. Its answer can go straight into a [`Link`], so that a link that works once is
//! asked for once.
//!
//! A download that was interrupted asks for the rest with `Range`. That the file is still the
//! same one is known from its `ETag` or `Last-Modified` (`If-Range`), and from its size. A
//! server that gives neither is asked for the last bytes again, and they are compared.

use apitorrent_text::{Text, text};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use apitorrent_tracker::guarded::{Answer, OpenError, Opened, PublicFetch};
use apitorrent_tracker::reqwest::header::{
    ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue,
    IF_RANGE, LAST_MODIFIED, RANGE, RETRY_AFTER,
};
use apitorrent_tracker::reqwest::{Response, StatusCode};
use url::Url;

use crate::part::Part;
use crate::{Backend, Checksum, Ended, Logins, Progress, Saved, Stopped, Work, file_name};

/// How long a server may take to begin its answer.
const ANSWER_WAIT: Duration = Duration::from_secs(45);
/// How long a server may send nothing in the middle of a file.
const IDLE: Duration = Duration::from_secs(60);
/// Between tries, doubling up to the maximum.
const BACKOFF: (Duration, Duration) = (Duration::from_secs(5), Duration::from_mins(10));
/// The longest wait a server can ask for.
const MAX_RETRY_AFTER: Duration = Duration::from_hours(24);
/// How much is fetched again to see that the file is the same.
const OVERLAP: u64 = 64 << 10;
/// How often what arrived is put on the disk for sure.
const SYNC_EVERY: u64 = 64 << 20;
/// How much of a file is looked at to tell what it is.
const HEAD: usize = 512;

/// Asks for links.
#[derive(Debug, Clone)]
pub struct Http {
    fetch: PublicFetch,
    waits: Waits,
}

#[derive(Debug, Clone, Copy)]
struct Waits {
    answer: Duration,
    idle: Duration,
    backoff: (Duration, Duration),
}

/// What a link leads to.
#[derive(Debug)]
pub enum Found {
    Magnet(String),
    File(Box<First>),
}

/// The answer to a link, with the beginning of the file read.
#[derive(Debug)]
pub struct First {
    answer: Answer,
    /// The beginning of the body, which is no longer in `answer`.
    head: Vec<u8>,
    /// The whole body is in `head`.
    ended: bool,
}

impl First {
    /// What the file is called.
    pub fn name(&self) -> String {
        file_name(self.answer.response.headers(), &self.answer.url)
    }

    pub fn size(&self) -> Option<u64> {
        length(self.answer.response.headers())
    }

    /// The first bytes of the file: up to 512, or fewer if it is shorter.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    pub fn is_web_page(&self) -> bool {
        is_web_page(self.answer.response.headers(), &self.head)
    }

    /// Where it is, after redirects.
    pub fn url(&self) -> &Url {
        &self.answer.url
    }

    /// Read all of it into memory, up to `max` bytes. The error is worded for the user.
    pub async fn read(self, max: usize) -> Result<Vec<u8>, Text> {
        let Self {
            answer,
            head: mut out,
            ended,
        } = self;
        let over = || text!("the download is over the limit of {max} bytes", max);
        if ended {
            return if out.len() > max {
                Err(over())
            } else {
                Ok(out)
            };
        }
        let mut response = answer.response;
        let read = async {
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| Text::of(&e.without_url()))?
            {
                if out.len() + chunk.len() > max {
                    return Err(over());
                }
                out.extend_from_slice(&chunk);
            }
            Ok(out)
        };
        answer.line.hold(read).await?
    }
}

/// Why a try failed.
#[derive(Debug)]
enum Failed {
    /// Trying again may help, after this long if the server said so.
    ForNow(Text, Option<Duration>),
    /// It won't.
    ForGood(Stopped),
    /// The file has to be fetched from the start.
    StartOver(Text),
}

impl From<std::io::Error> for Failed {
    fn from(e: std::io::Error) -> Self {
        Self::ForGood(Stopped::Disk(Text::from(e)))
    }
}

fn no_ranges() -> Text {
    text!("the server can't send the rest of a file, only all of it")
}

fn changed_there() -> Text {
    text!("the file on the server changed")
}

impl Http {
    /// Through `fetch`, whose timeout must leave time for a whole file.
    pub fn new(fetch: PublicFetch) -> Self {
        Self {
            fetch,
            waits: Waits {
                answer: ANSWER_WAIT,
                idle: IDLE,
                backoff: BACKOFF,
            },
        }
    }

    /// Ask for `url`, signing in with `logins` where there are some for a server.
    pub async fn open(&self, url: &Url, logins: &Logins) -> Result<Found, Stopped> {
        match self.ask(url, logins, &HeaderMap::new()).await {
            Ok(Opened::Magnet(uri)) => Ok(Found::Magnet(uri)),
            Ok(Opened::Answer(answer)) => match self.first(answer).await {
                Ok(first) => Ok(Found::File(Box::new(first))),
                Err(e) => Err(e.now()),
            },
            Err(e) => Err(e.now()),
        }
    }

    async fn ask(&self, url: &Url, logins: &Logins, extra: &HeaderMap) -> Result<Opened, Failed> {
        let headers = |url: &Url| {
            let mut headers = logins.headers(url);
            headers.extend(extra.clone());
            // The file as it is, so that byte ranges mean the same every time.
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
            headers
        };
        let opened = tokio::time::timeout(self.waits.answer, self.fetch.open(url.clone(), headers))
            .await
            .map_err(|_| Failed::ForNow(text!("the server didn't answer in time"), None))?;
        match opened {
            Ok(opened) => Ok(opened),
            Err(OpenError::Refused(e)) => Err(Failed::ForGood(Stopped::Refused(e))),
            Err(OpenError::Failed(e)) => Err(Failed::ForNow(e, None)),
        }
    }

    /// Read the beginning of a whole file's answer.
    async fn first(&self, mut answer: Answer) -> Result<First, Failed> {
        check_status(&answer.response)?;
        let mut head = Vec::new();
        let mut ended = false;
        while head.len() < HEAD && !ended {
            match self.chunk(&mut answer).await? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => ended = true,
            }
        }
        Ok(First {
            answer,
            head,
            ended,
        })
    }

    async fn chunk(&self, answer: &mut Answer) -> Result<Option<Vec<u8>>, Failed> {
        let line = answer.line.clone();
        let next = line.hold(answer.response.chunk());
        match tokio::time::timeout(self.waits.idle, next).await {
            Err(_) => Err(Failed::ForNow(text!("the server stopped sending"), None)),
            Ok(Err(changed)) => Err(Failed::ForNow(changed, None)),
            Ok(Ok(Err(e))) => Err(Failed::ForNow(Text::of(&e.without_url()), None)),
            Ok(Ok(Ok(chunk))) => Ok(chunk.map(Vec::from)),
        }
    }
}

impl Failed {
    /// For someone who waits for the answer: there is no second try.
    fn now(self) -> Stopped {
        match self {
            Self::ForGood(s) => s,
            Self::ForNow(e, _) => Stopped::Refused(e),
            Self::StartOver(e) => Stopped::Refused(e),
        }
    }
}

/// Whether an answer has the file, or part of it.
fn check_status(response: &Response) -> Result<(), Failed> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let said = text!(
        "the server answered HTTP {status}",
        status = status.to_string()
    );
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Failed::ForGood(Stopped::NeedsLogin(said))
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_EARLY | StatusCode::TOO_MANY_REQUESTS => {
            Failed::ForNow(said, retry_after(response.headers()))
        }
        s if s.is_server_error() => Failed::ForNow(said, retry_after(response.headers())),
        _ => Failed::ForGood(Stopped::Refused(said)),
    })
}

/// How long the server asks to wait: seconds, or a date.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = text(headers, &RETRY_AFTER)?;
    let wait = match value.trim().parse() {
        Ok(seconds) => Duration::from_secs(seconds),
        Err(_) => httpdate::parse_http_date(value.trim())
            .ok()?
            .duration_since(SystemTime::now())
            .unwrap_or_default(),
    };
    Some(wait.min(MAX_RETRY_AFTER))
}

fn text<'a>(
    headers: &'a HeaderMap,
    name: &apitorrent_tracker::reqwest::header::HeaderName,
) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// The length of the body.
fn length(headers: &HeaderMap) -> Option<u64> {
    text(headers, &CONTENT_LENGTH)?.trim().parse().ok()
}

/// `Content-Range: bytes 100-199/200`: where the part begins, and the whole size.
fn content_range(headers: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let value = text(headers, &CONTENT_RANGE)?
        .trim()
        .strip_prefix("bytes ")?;
    let (range, total) = value.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    Some((start, total.trim().parse().ok()))
}

fn is_web_page(headers: &HeaderMap, head: &[u8]) -> bool {
    let typed = text(headers, &CONTENT_TYPE).is_some_and(|t| {
        let t = t.split(';').next().unwrap_or_default().trim();
        t.eq_ignore_ascii_case("text/html") || t.eq_ignore_ascii_case("application/xhtml+xml")
    });
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let head = head.trim_ascii_start();
    let starts = |tag: &[u8]| {
        head.get(..tag.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(tag))
    };
    typed || starts(b"<!doctype html") || starts(b"<html")
}

/// A file from a link.
#[derive(Debug)]
pub struct Link {
    http: Http,
    url: Url,
    logins: Logins,
    /// A web page is what is wanted.
    web_page: bool,
    checksum: Option<Checksum>,
    /// The answer that [`Http::open`] got, for the first try.
    first: Mutex<Option<Box<First>>>,
}

impl Link {
    pub fn new(http: Http, url: Url, logins: Logins) -> Self {
        Self {
            http,
            url,
            logins,
            web_page: false,
            checksum: None,
            first: Mutex::new(None),
        }
    }

    /// Save a web page too, instead of stopping at one.
    #[must_use]
    pub fn web_page(mut self, wanted: bool) -> Self {
        self.web_page = wanted;
        self
    }

    /// Check the file against this when all of it is here.
    #[must_use]
    pub fn checksum(mut self, checksum: Option<Checksum>) -> Self {
        self.checksum = checksum;
        self
    }

    /// Begin with this answer to the link, rather than asking again.
    #[must_use]
    pub fn starting_with(self, first: Box<First>) -> Self {
        *self.first.lock().expect("just made") = Some(first);
        self
    }

    async fn get(&self, work: &Work) -> Result<Ended, Stopped> {
        let progress = &*work.progress;
        let disk = |e: std::io::Error| Stopped::Disk(Text::from(e));
        let mut part = Part::open(&work.part, progress.saved().written)
            .await
            .map_err(disk)?;
        progress.set_here(part.len());
        let ended = tokio::select! {
            biased;
            () = work.stop.cancelled() => Ok(Ended::Paused),
            done = self.tries(work, &mut part) => done.map(|()| Ended::Complete),
        };
        // However it ended, what arrived counts.
        part.sync().await.map_err(disk)?;
        progress.change(|n| {
            n.saved.written = part.len();
            n.waiting = None;
        });
        drop(part);
        if ended == Ok(Ended::Complete) {
            self.verify(work).await?;
        }
        ended
    }

    /// Try until all of it is here, or until trying again won't help.
    async fn tries(&self, work: &Work, part: &mut Part) -> Result<(), Stopped> {
        let progress = &*work.progress;
        let disk = |e: std::io::Error| Stopped::Disk(Text::from(e));
        let (shortest, longest) = self.http.waits.backoff;
        let mut backoff = shortest;
        // The furthest it has been. Only getting further makes the next wait short again: a
        // server that breaks off at the same place each time isn't asked all the time.
        let mut furthest = part.len();
        let mut started_over = false;
        loop {
            let (why, wait) = match self.attempt(work, part).await {
                Ok(()) => return Ok(()),
                Err(Failed::ForGood(stopped)) => return Err(stopped),
                Err(Failed::StartOver(why)) => {
                    start_over(progress, part, why.clone())
                        .await
                        .map_err(disk)?;
                    if !std::mem::replace(&mut started_over, true) {
                        continue;
                    }
                    (why, None)
                }
                Err(Failed::ForNow(why, wait)) => (why, wait),
            };
            part.sync().await.map_err(disk)?;
            if part.len() > furthest {
                furthest = part.len();
                backoff = shortest;
                started_over = false;
            }
            let wait = wait.unwrap_or(backoff).max(backoff);
            tracing::debug!(%why, ?wait, "a download will be tried again");
            progress.change(|n| {
                n.saved.written = part.len();
                n.waiting = Some(why);
            });
            tokio::time::sleep(wait).await;
            backoff = (backoff * 2).min(longest);
        }
    }

    /// Get the rest of the file. `Ok` when all of it is here.
    async fn attempt(&self, work: &Work, part: &mut Part) -> Result<(), Failed> {
        let progress = &*work.progress;
        let saved = progress.saved();
        let have = part.len();
        if have > 0 && saved.total == Some(have) {
            return Ok(());
        }
        let first = self.first.lock().expect("never poisoned").take();
        if have == 0 {
            let first = match first {
                Some(first) => *first,
                None => match self.ask(&HeaderMap::new()).await? {
                    Opened::Answer(answer) => self.http.first(answer).await?,
                    Opened::Magnet(_) => return Err(not_a_file()),
                },
            };
            return self.whole(first, work, part).await;
        }

        let known = saved.validator();
        let from = if known.is_some() {
            have
        } else {
            have.saturating_sub(OVERLAP)
        };
        let mut headers = HeaderMap::new();
        let range = HeaderValue::from_str(&format!("bytes={from}-")).expect("digits");
        headers.insert(RANGE, range);
        if let Some(known) = known {
            headers.insert(IF_RANGE, known);
        }
        let answer = match self.ask(&headers).await? {
            Opened::Answer(answer) => answer,
            Opened::Magnet(_) => return Err(not_a_file()),
        };
        match answer.response.status() {
            StatusCode::PARTIAL_CONTENT => {}
            // It has nothing after what is here. That is the end, if nothing said how long
            // the file is.
            StatusCode::RANGE_NOT_SATISFIABLE => {
                let whole = text(answer.response.headers(), &CONTENT_RANGE)
                    .and_then(|v| v.trim().strip_prefix("bytes */"))
                    .and_then(|n| n.parse().ok());
                return if saved.total.is_none() && whole == Some(have) {
                    progress.change(|n| n.saved.total = whole);
                    Ok(())
                } else {
                    Err(Failed::StartOver(changed_there()))
                };
            }
            // All of it, because it changed, or because this server knows no ranges. The
            // answer may also be a page for signing in again; then what is here stays.
            _ => {
                let had_ranges = answer.response.headers().contains_key("accept-ranges");
                let first = self.http.first(answer).await?;
                if first.is_web_page() && !self.web_page {
                    return Err(Failed::ForGood(Stopped::WebPage));
                }
                let why = if had_ranges {
                    changed_there()
                } else {
                    no_ranges()
                };
                start_over(progress, part, why).await?;
                return self.whole(first, work, part).await;
            }
        }
        let headers = answer.response.headers();
        let Some((start, total)) = content_range(headers) else {
            return Err(Failed::StartOver(no_ranges()));
        };
        let same = |old: Option<&String>, name| {
            let new = text(headers, name);
            old.is_none() || new.is_none() || old.map(String::as_str) == new
        };
        if start != from {
            return Err(Failed::StartOver(no_ranges()));
        }
        if (saved.total.is_some() && total.is_some() && saved.total != total)
            || !same(saved.etag.as_ref(), &ETAG)
            || !same(saved.last_modified.as_ref(), &LAST_MODIFIED)
        {
            return Err(Failed::StartOver(changed_there()));
        }
        if total.is_some() {
            progress.change(|n| n.saved.total = total);
        }
        let again = part.tail(from).await?;
        self.body(answer, &again, work, part).await
    }

    async fn ask(&self, headers: &HeaderMap) -> Result<Opened, Failed> {
        self.http.ask(&self.url, &self.logins, headers).await
    }

    /// Save a file from its beginning.
    async fn whole(&self, first: First, work: &Work, part: &mut Part) -> Result<(), Failed> {
        if first.is_web_page() && !self.web_page {
            return Err(Failed::ForGood(Stopped::WebPage));
        }
        let progress = &*work.progress;
        let headers = first.answer.response.headers();
        let owned = |name| text(headers, name).map(str::to_owned);
        let saved = Saved {
            written: 0,
            total: length(headers),
            etag: owned(&ETAG),
            last_modified: owned(&LAST_MODIFIED),
        };
        progress.change(|n| {
            n.saved = saved;
            n.waiting = None;
        });
        self.take(&first.head, work, part).await?;
        if first.ended {
            return complete(progress, part);
        }
        self.body(first.answer, &[], work, part).await
    }

    /// Save the body of an answer, which begins with bytes that are here already.
    async fn body(
        &self,
        mut answer: Answer,
        mut again: &[u8],
        work: &Work,
        part: &mut Part,
    ) -> Result<(), Failed> {
        let progress = &*work.progress;
        progress.change(|n| n.waiting = None);
        let mut synced = part.len();
        while let Some(chunk) = self.http.chunk(&mut answer).await? {
            let known = again.len().min(chunk.len());
            if chunk[..known] != again[..known] {
                return Err(Failed::StartOver(changed_there()));
            }
            again = &again[known..];
            if known > 0 {
                self.pace(known, work).await;
            }
            self.take(&chunk[known..], work, part).await?;
            if part.len() - synced >= SYNC_EVERY {
                part.sync().await?;
                synced = part.len();
                progress.change(|n| n.saved.written = synced);
            }
        }
        complete(progress, part)
    }

    /// Write what arrived, and wait as the limits say.
    async fn take(&self, data: &[u8], work: &Work, part: &mut Part) -> Result<(), Failed> {
        if data.is_empty() {
            return Ok(());
        }
        if let Some(total) = work.progress.total()
            && part.len() + data.len() as u64 > total
        {
            return Err(Failed::StartOver(changed_there()));
        }
        part.write(data).await?;
        work.progress.set_here(part.len());
        self.pace(data.len(), work).await;
        Ok(())
    }

    async fn pace(&self, n: usize, work: &Work) {
        let n = n as u64;
        work.progress.count_received(n);
        let wait = (work.pace)(n);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    async fn verify(&self, work: &Work) -> Result<(), Stopped> {
        let Some(checksum) = self.checksum.clone() else {
            return Ok(());
        };
        let path = work.part.clone();
        let right = tokio::task::spawn_blocking(move || checksum.matches(&path))
            .await
            .map_err(|e| Stopped::Disk(Text::raw(e)))?
            .map_err(|e| Stopped::Disk(Text::from(e)))?;
        if right {
            Ok(())
        } else {
            Err(Stopped::Checksum(text!(
                "the file doesn't have the checksum it should have"
            )))
        }
    }
}

impl Backend for Link {
    fn run<'a>(
        &'a self,
        work: &'a Work,
    ) -> Pin<Box<dyn Future<Output = Result<Ended, Stopped>> + Send + 'a>> {
        Box::pin(self.get(work))
    }
}

impl Saved {
    /// What `If-Range` can be asked with. A weak `ETag` says only that two versions are as
    /// good as each other, not that their bytes are the same.
    fn validator(&self) -> Option<HeaderValue> {
        let strong = self.etag.as_deref().filter(|t| !t.starts_with("W/"));
        let known = strong.or(self.last_modified.as_deref())?;
        HeaderValue::from_str(known).ok()
    }
}

/// Forget what is here.
async fn start_over(progress: &Progress, part: &mut Part, why: Text) -> std::io::Result<()> {
    part.cut(0).await?;
    progress.set_here(0);
    progress.change(|n| {
        n.saved = Saved::default();
        n.restarted = Some(why);
    });
    Ok(())
}

fn not_a_file() -> Failed {
    Failed::ForGood(Stopped::Refused(text!(
        "the link leads to a magnet link now, not to a file"
    )))
}

/// At the end of an answer: whether that was the end of the file.
fn complete(progress: &Progress, part: &Part) -> Result<(), Failed> {
    match progress.total() {
        Some(total) if part.len() < total => Err(Failed::ForNow(
            text!("the connection ended before the file did"),
            None,
        )),
        Some(_) => Ok(()),
        None => {
            progress.change(|n| n.saved.total = Some(part.len()));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
