//! What is in a torrent's files, over HTTP: one file, whole or in parts, also while it
//! downloads; and several finished ones as one zip.
//!
//! The files come from strangers, and this is the web UI's own origin. So an answer never says
//! more about a file than its name does, never runs as a page (it is an attachment, in a
//! sandbox, and browsers may not guess at its type), and stays out of shared caches.
//!
//! What goes out here isn't BitTorrent traffic: it counts in no torrent's totals or ratio, and
//! no speed limit holds it back. What a reader makes the torrent download counts as always.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use tokio::sync::watch;

use apitorrent_auth::{Auth, Principal};
use apitorrent_core::content::{CantRead, ContentError, Open};
use apitorrent_core::in_use::{InUse, Use};
use apitorrent_core::inside::Which;
use apitorrent_core::media::{Cached, OpenMedia, View};
use apitorrent_core::{Core, Key};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::unpack::{ArchiveContents, SetArchiveFilesRequest};

use crate::authn::RequestCtx;
use crate::download::attachment;
use crate::openapi::Binary;
use crate::routes::error;
use crate::space::Here;
use crate::{AppState, AuthMode, zip_stream};

/// How much is read at a time.
const CHUNK: u64 = 256 * 1024;
/// The first read is smaller: a player that jumps gets going sooner.
const FIRST_CHUNK: u64 = 64 * 1024;
/// How long an answer waits for its first bytes, so that it can still say why they don't come.
/// After that it starts without them. Reverse proxies give up after a minute (nginx) or later.
const FIRST_WAIT: Duration = Duration::from_secs(45);

/// How many files may be on their way out at once.
const MOST: usize = 64;
/// Of those, how many for one person or one link: a player holds a few connections open.
const MOST_EACH: usize = 16;

/// The files on their way out, by who gets them.
#[derive(Debug, Clone)]
pub(crate) struct Slots {
    now: Arc<Mutex<HashMap<String, usize>>>,
    in_use: InUse,
    most: usize,
    most_each: usize,
}

/// Held as long as an answer goes out.
#[derive(Debug)]
pub(crate) struct Slot {
    all: Slots,
    who: String,
    held: Use,
}

impl Slot {
    /// More of the answer went out.
    pub(crate) fn sent(&self) {
        self.held.sent();
    }
}

impl Slots {
    /// Those for people who use the API or the web UI.
    pub(crate) fn for_people(in_use: &InUse) -> Self {
        Self::new(in_use, MOST, MOST_EACH)
    }

    /// `most` at once, and `most_each` for each who gets them.
    pub(crate) fn new(in_use: &InUse, most: usize, most_each: usize) -> Self {
        Self {
            now: Arc::default(),
            in_use: in_use.clone(),
            most,
            most_each,
        }
    }

    /// How many have at least one.
    pub(crate) fn holders(&self) -> usize {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.len()
    }

    /// Take one, or wait up to `wait` for one to be free.
    pub(crate) async fn take_within(&self, who: &str, wait: Duration) -> Option<Slot> {
        let until = tokio::time::Instant::now() + wait;
        loop {
            let slot = self.take(who);
            if slot.is_some() || tokio::time::Instant::now() >= until {
                return slot;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub(crate) fn take(&self, who: &str) -> Option<Slot> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = now.get(who).copied().unwrap_or(0);
        if mine >= self.most_each || now.values().sum::<usize>() >= self.most {
            return None;
        }
        now.insert(who.to_owned(), mine + 1);
        Some(Slot {
            all: self.clone(),
            who: who.to_owned(),
            held: self.in_use.start(),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut now = self.all.now.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = now.get_mut(&self.who) {
            *n -= 1;
            if *n == 0 {
                now.remove(&self.who);
            }
        }
    }
}

/// Whether whoever asked for a file may still have it, while it goes out: signing out, a
/// revoked token, or leaving the space ends it.
#[derive(Debug)]
pub(crate) struct Access {
    who: Option<Watched>,
    shared: Option<Shared>,
}

/// A file that is had because it is shared media: it goes out as long as it is.
#[derive(Debug)]
struct Shared {
    core: Core,
    view: View,
    id: String,
    /// The settings when it was last looked at.
    seen: u64,
}

#[derive(Debug)]
struct Watched {
    auth: Auth,
    changes: watch::Receiver<u64>,
    holder: Holder,
}

#[derive(Debug)]
enum Holder {
    Caller(Principal, SpaceId),
    /// A link, by its id.
    Link(String),
}

impl Access {
    pub(crate) fn of(s: &AppState, principal: Option<&Principal>, space: SpaceId) -> Self {
        let who = match (&s.auth, principal) {
            (AuthMode::Enabled(auth), Some(p)) => Some(Watched {
                auth: auth.clone(),
                changes: auth.revocations(),
                holder: Holder::Caller(p.clone(), space),
            }),
            _ => None,
        };
        Self { who, shared: None }
    }

    pub(crate) fn link(auth: &Auth, id: String) -> Self {
        Self {
            who: Some(Watched {
                auth: auth.clone(),
                changes: auth.revocations(),
                holder: Holder::Link(id),
            }),
            shared: None,
        }
    }

    /// For a TV, which doesn't sign in: as long as `id` is shared media.
    pub(crate) fn tv(core: &Core, id: &str) -> Self {
        Self::tv_elsewhere().while_shared(core, View::All, id)
    }

    /// For a TV that plays the copy of a file on another server, which looks after that itself.
    pub(crate) fn tv_elsewhere() -> Self {
        Self {
            who: None,
            shared: None,
        }
    }

    /// The same, but only as long as `id` is shared media.
    pub(crate) fn while_shared(mut self, core: &Core, view: View, id: &str) -> Self {
        self.shared = Some(Shared {
            core: core.clone(),
            view,
            id: id.to_owned(),
            seen: core.media_settings_version(),
        });
        self
    }

    pub(crate) async fn holds(&mut self) -> bool {
        if !self.who.as_mut().is_none_or(Watched::holds) {
            return false;
        }
        match &mut self.shared {
            Some(s) => s.holds().await,
            None => true,
        }
    }
}

impl Shared {
    async fn holds(&mut self) -> bool {
        let now = self.core.media_settings_version();
        if now == self.seen {
            return true;
        }
        self.seen = now;
        self.core.media_file(self.view, &self.id).await.is_ok()
    }
}

impl Watched {
    fn holds(&mut self) -> bool {
        if !self.changes.has_changed().unwrap_or(true) {
            return true;
        }
        self.changes.mark_unchanged();
        match &self.holder {
            Holder::Caller(p, space) => {
                self.auth.still_valid(p).unwrap_or(false)
                    && (p.server_admin() || matches!(self.auth.space_role(p, *space), Ok(Some(_))))
            }
            Holder::Link(id) => self.auth.link_works(id).unwrap_or(false),
        }
    }
}

/// A file of a torrent, or a part of it.
///
/// With a `Range` header it answers with that part, so downloads resume and players jump. A
/// part that isn't downloaded yet is fetched before everything else, and sent as soon as it is
/// verified. When it can't come, because the torrent is stopped or no peer is connected, the
/// answer is an error that says so.
#[utoipa::path(
    get,
    path = "/torrents/{id}/files/{index}/content",
    operation_id = "getFileContent",
    tag = "Torrents",
    responses(
        (status = 200, description = "The whole file.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 206, description = "The part asked for.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 304, description = "The file is the one named in `If-None-Match`."),
    )
)]
pub(crate) async fn file(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path((id, index)): Path<(String, usize)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let key = here.key(id);
    let access = Access::of(&s, ctx.principal.as_ref(), key.space);
    send_file(
        &s,
        &key,
        (index, None),
        &method,
        &headers,
        &who(&ctx),
        access,
    )
    .await
}

/// The most files of an archive in one answer.
const MOST_LISTED: usize = 5000;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ContentsQuery {
    /// Skip files with a lower number.
    #[serde(default)]
    from: usize,
    /// The most files to list: 5000, which is also the limit, when it is left out.
    limit: Option<usize>,
}

/// What is in an archive.
///
/// The file is the archive's first part, as `TorrentArchive.parts` has it. Its contents are read
/// where they are, also while it downloads: what lists them is fetched before everything else,
/// and nothing is unpacked to disk. Ask again while the state is `reading`; it stops being read
/// half a minute after nobody asks.
#[utoipa::path(
    get,
    path = "/torrents/{id}/files/{index}/archive",
    operation_id = "getArchiveContents",
    tag = "Torrents",
    params(ContentsQuery),
    responses((status = 200, body = ArchiveContents))
)]
pub(crate) async fn contents(
    State(s): State<AppState>,
    here: Here,
    Path((id, index)): Path<(String, usize)>,
    Query(q): Query<ContentsQuery>,
) -> Response {
    let most = q.limit.unwrap_or(MOST_LISTED).min(MOST_LISTED);
    let key = here.key(id);
    match s.core.archive_contents(&key, index, q.from, most).await {
        Ok(c) => Json(c).into_response(),
        Err(e) => refusal(&e),
    }
}

/// Choose which files of an archive to download.
///
/// Only the pieces that those files take are downloaded, and those that say what is in the
/// archive. A file in a solid block takes all that is before it in the block too. The archive
/// itself keeps its priority, and is never finished; the torrent is, once it has what is wanted.
#[utoipa::path(
    put,
    path = "/torrents/{id}/files/{index}/archive/wanted",
    operation_id = "setArchiveFiles",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_archive_files(
    State(s): State<AppState>,
    here: Here,
    Path((id, index)): Path<(String, usize)>,
    Json(req): Json<SetArchiveFilesRequest>,
) -> Response {
    let key = here.key(id);
    match s.core.pick_inside(&key, index, req.files.as_deref()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refusal(&e),
    }
}

/// A file in an archive, or a part of it.
///
/// It answers as `getFileContent` does. A file that is stored in the archive without
/// compression, encrypted or not, is read at any place. Any other is unpacked from its start on
/// while it is sent, so a part further on takes longer.
#[utoipa::path(
    get,
    path = "/torrents/{id}/files/{index}/archive/{number}/content",
    operation_id = "getArchivedFileContent",
    tag = "Torrents",
    responses(
        (status = 200, description = "The whole file.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 206, description = "The part asked for.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 304, description = "The file is the one named in `If-None-Match`."),
    )
)]
pub(crate) async fn archived_file(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path((id, index, number)): Path<(String, usize, usize)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let key = here.key(id);
    let access = Access::of(&s, ctx.principal.as_ref(), key.space);
    let what = (index, Some(Which::Number(number)));
    send_file(&s, &key, what, &method, &headers, &who(&ctx), access).await
}

fn who(ctx: &RequestCtx) -> String {
    let id = ctx.principal.as_ref().map_or("", |p| &p.user.id);
    format!("user {id}")
}

/// Answer a request for file `index` of `key`, or one in the archive that starts there, by
/// someone who may have it.
pub(crate) async fn send_file(
    s: &AppState,
    key: &Key,
    (index, inside): (usize, Option<Which<'_>>),
    method: &Method,
    headers: &HeaderMap,
    who: &str,
    access: Access,
) -> Response {
    let started = tokio::time::Instant::now();
    let open = s.core.open(key, index, inside);
    let file = match tokio::time::timeout_at(started + FIRST_WAIT, open).await {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => return refusal(&e),
        Err(_) => {
            let message = text!("what is in the archive is still being read");
            let r = error(StatusCode::SERVICE_UNAVAILABLE, "archive_reading", message);
            return ([(header::RETRY_AFTER, "10")], r).into_response();
        }
    };
    // What a torrent's file holds never changes: its hash is in the torrent's id.
    let number = file.number().map_or(String::new(), |n| format!("-{n}"));
    let name = file.name().to_owned();
    let answer = Outgoing {
        tag: format!("\"{}-{index}{number}\"", key.id),
        content_type: content_type(&name),
        file: Source::Torrent(file),
        started,
        slots: &s.slots,
        wait: Duration::ZERO,
        who,
        access,
    }
    .send(method, headers)
    .await;
    if answer.status().is_success() {
        guarded(answer, &name)
    } else {
        answer
    }
}

/// What a file is read from.
pub(crate) enum Source {
    Torrent(Open),
    Media(OpenMedia),
    /// The copy of one on another server.
    Copy(Cached),
}

impl Source {
    fn length(&self) -> u64 {
        match self {
            Self::Torrent(f) => f.length(),
            Self::Media(f) => f.length(),
            Self::Copy(f) => f.length(),
        }
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        match self {
            Self::Torrent(f) => f.read(from, len).await,
            Self::Media(f) => f.read(from, len).await,
            Self::Copy(f) => f.read(from, len).await,
        }
    }
}

/// An open file, and who it goes to.
pub(crate) struct Outgoing<'a> {
    pub file: Source,
    /// Its `ETag`.
    pub tag: String,
    pub content_type: &'static str,
    /// When it was asked for.
    pub started: tokio::time::Instant,
    pub slots: &'a Slots,
    /// How long it may wait for a slot.
    pub wait: Duration,
    pub who: &'a str,
    pub access: Access,
}

impl Outgoing<'_> {
    /// The answer to a request for it: the whole, a part, or why not.
    pub(crate) async fn send(self, method: &Method, headers: &HeaderMap) -> Response {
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
                Ok(Err(e)) => return refusal(&e),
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

/// The headers that keep a stranger's file from being more than a file (see the module docs).
pub(crate) fn guarded(mut answer: Response, name: &str) -> Response {
    let h = answer.headers_mut();
    h.insert(header::CONTENT_DISPOSITION, text(attachment(name)));
    let fixed = [
        (
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'",
        ),
        (
            header::CACHE_CONTROL,
            // A proxy that compresses would break the ranges.
            "private, no-cache, no-transform",
        ),
    ];
    for (name, value) in fixed {
        h.insert(name, HeaderValue::from_static(value));
    }
    for (name, value) in [
        ("cross-origin-resource-policy", "same-origin"),
        // nginx: pass it on as it comes, or a player's jumps wait for its buffer.
        ("x-accel-buffering", "no"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    answer
}

fn text(value: String) -> HeaderValue {
    HeaderValue::try_from(value).expect("plain ASCII")
}

pub(crate) fn busy() -> Response {
    let r = error(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_downloads",
        text!("too many files are being downloaded or played at once"),
    );
    ([(header::RETRY_AFTER, "10")], r).into_response()
}

/// An open file on its way out.
struct Sending {
    file: Source,
    /// What is left to send.
    part: Range<u64>,
    first: Option<Bytes>,
    access: Access,
    slot: Slot,
}

impl Sending {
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

/// Why a file can't be had, as an answer.
pub(crate) fn refusal(e: &ContentError) -> Response {
    const LATER: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    const NO: StatusCode = StatusCode::CONFLICT;
    let status = match e {
        ContentError::NotFound => StatusCode::NOT_FOUND,
        ContentError::Busy
        | ContentError::Reading
        | ContentError::Cant(
            CantRead::Checking | CantRead::NoPeers | CantRead::Stalled | CantRead::Gone,
        ) => LATER,
        ContentError::Cant(CantRead::OutOfRange) => StatusCode::RANGE_NOT_SATISFIABLE,
        ContentError::Cant(CantRead::Failed(why)) => {
            // The reason can name a path, which isn't for whoever has a link.
            tracing::warn!(error = %why, "a file could not be sent");
            return error(NO, e.code(), text!("the torrent has an error")).into_response();
        }
        _ => NO,
    };
    let mut r = error(status, e.code(), e.text()).into_response();
    if status == LATER {
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("10"));
    }
    r
}

#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Whole,
    Part(Range<u64>),
    Beyond,
}

/// What a `Range` header asks for. One that makes no sense, or names several parts, gets the
/// whole file, as the standard allows (RFC 9110, 14.2).
fn asked(range: &str, length: u64) -> Asked {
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

/// A file's type by its ending, and only if it is something to play. Anything else is just
/// bytes, whatever it may claim to be.
fn content_type(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map_or("", |(_, e)| e);
    match ending.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "mpg" | "mpeg" | "vob" => "video/mpeg",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "weba" => "audio/webm",
        "mka" => "audio/x-matroska",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ArchiveQuery {
    /// The files, by number: `0-99,105`. All finished ones when it is left out.
    files: Option<String>,
}

/// Finished files of a torrent, in one zip.
///
/// It is made while it is sent, without compression, and its size is known from the start.
/// Files that aren't finished can't be in it. To go on with one that broke off, send its `ETag`
/// in `If-Range`: without that, a `Range` that doesn't begin at the start gets the whole zip.
#[utoipa::path(
    get,
    path = "/torrents/{id}/archive",
    operation_id = "getArchive",
    tag = "Torrents",
    params(
        ArchiveQuery,
        ("Range" = Option<String>, Header, description = "One range of bytes."),
        ("If-Range" = Option<String>, Header, description = "The `ETag` of the zip to go on with."),
    ),
    responses(
        (status = 200, description = "The whole zip.", body = Binary, content_type = "application/zip"),
        (status = 206, description = "The part asked for.", body = Binary, content_type = "application/zip"),
    )
)]
pub(crate) async fn archive(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Query(q): Query<ArchiveQuery>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let key = here.key(id);
    let contents = match s.core.contents(&key).await {
        Ok(c) => c,
        Err(e) => return refusal(&e),
    };
    let bad = |code, message: Text| error(StatusCode::BAD_REQUEST, code, message).into_response();
    let mut files = contents.files;
    if let Some(list) = &q.files {
        let Some(ranges) = numbers(list) else {
            return bad(
                "invalid_request",
                text!("expected file numbers, such as 0-9,12"),
            );
        };
        files.retain(|f| ranges.iter().any(|r| r.contains(&f.index)));
        if files.iter().any(|f| !f.finished) {
            return error(
                StatusCode::CONFLICT,
                "file_unfinished",
                text!("some of these files aren't finished"),
            )
            .into_response();
        }
    } else {
        files.retain(|f| f.finished);
    }
    if files.is_empty() {
        return error(
            StatusCode::CONFLICT,
            "nothing_finished",
            text!("none of the files are finished"),
        )
        .into_response();
    }
    let (name, items) = zip_stream::items(&contents.name, files);
    let given = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    // The same zip again, when the same files would go in it.
    let before = given(header::IF_RANGE)
        .and_then(|tag| zip_stream::Zip::tagged(&key.id, &items, tag.trim()));
    let goes_on = before.is_some();
    let zip = before.unwrap_or_else(|| zip_stream::Zip::new(items, std::time::SystemTime::now()));
    let length = zip.length();
    let part = match given(header::RANGE).map_or(Asked::Whole, |v| asked(v, length)) {
        // Without its tag, what came before may have been of another zip.
        Asked::Part(part) if goes_on || part.start == 0 => Some(part),
        Asked::Beyond if goes_on => return beyond(length),
        _ => None,
    };
    let mut answer = Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, zip.tag(&key.id));
    if let Some(part) = &part {
        let what = format!("bytes {}-{}/{length}", part.start, part.end - 1);
        answer = answer
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, what);
    }
    let part = part.unwrap_or(0..length);
    let answer = answer.header(header::CONTENT_LENGTH, part.end - part.start);
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let Some(slot) = s.slots.take(&who(&ctx)) else {
            return busy();
        };
        let access = Access::of(&s, ctx.principal.as_ref(), key.space);
        let from = zip_stream::Source {
            core: s.core.clone(),
            key,
            checksums: s.checksums.clone(),
        };
        zip.into_body(from, part, access, slot)
    };
    let answer = answer.body(body).expect("the headers are valid");
    guarded(answer, &format!("{name}.zip"))
}

/// The answer to a range that starts past the end.
fn beyond(length: u64) -> Response {
    let mut r = error(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "bad_range",
        text!("the file is shorter than that"),
    )
    .into_response();
    let length = format!("bytes */{length}");
    r.headers_mut().insert(header::CONTENT_RANGE, text(length));
    r
}

/// `0-99,105` as ranges.
fn numbers(list: &str) -> Option<Vec<std::ops::RangeInclusive<usize>>> {
    list.split(',')
        .map(|part| {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            Some(from.trim().parse().ok()?..=to.trim().parse().ok()?)
        })
        .collect()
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
    fn only_things_to_play_have_a_type() {
        for name in [
            "a.html", "a.svg", "a.xhtml", "a.js", "a.pdf", "mp4", "a.", "",
        ] {
            assert_eq!(content_type(name), "application/octet-stream", "{name}");
        }
        assert_eq!(content_type("Film.MP4"), "video/mp4");
        assert_eq!(content_type("a.html.mkv"), "video/x-matroska");
    }

    #[test]
    fn tags() {
        assert!(names_tag("\"a\", W/\"b\"", "\"b\""));
        assert!(names_tag("*", "\"b\""));
        assert!(!names_tag("\"a\"", "\"b\""));
    }

    #[test]
    fn slots_run_out_and_come_back() {
        let in_use = InUse::default();
        let slots = Slots::for_people(&in_use);
        let mut one: Vec<_> = (0..MOST_EACH).map(|_| slots.take("a").unwrap()).collect();
        assert!(slots.take("a").is_none());
        assert_eq!(slots.holders(), 1);
        let others: Vec<_> = (0..MOST - MOST_EACH)
            .map(|i| slots.take(&format!("b{}", i / MOST_EACH)).unwrap())
            .collect();
        assert!(slots.take("c").is_none());
        one.pop();
        assert!(slots.take("c").is_some());
        assert!(in_use.is_open());
        drop((one, others));
        assert_eq!(slots.holders(), 0);
        assert!(!in_use.is_open());
    }

    #[test]
    fn file_numbers() {
        assert_eq!(numbers("3,5"), Some(vec![3..=3, 5..=5]));
        assert_eq!(numbers("0-9,12"), Some(vec![0..=9, 12..=12]));
        for bad in ["", "a", "1,", "1-2-3", "-1"] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
    }
}
