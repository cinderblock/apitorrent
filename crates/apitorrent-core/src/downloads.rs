//! Downloads that aren't torrents: files from links (see [`apitorrent_fetch`]), and posts from
//! Usenet (see [`crate::usenet`]).
//!
//! They wait in one queue with the space's torrents, or have slots of their own
//! ([`DownloadSettings::own_slots`]), and draw from the same speed limits. `apply_queue`
//! decides which run; [`Core::run_downloads`] starts and stops them.
//!
//! Credentials are kept per space and server. They go to that server only.
//!
//! [`DownloadSettings::own_slots`]: apitorrent_types::downloads::DownloadSettings::own_slots

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_engine::limits::{Bucket, Direction, Throttle};
use apitorrent_fetch::http::{First, Found, Http, Link};
use apitorrent_fetch::{
    Backend as _, Checksum, Ended, Login, Logins, Origin, Progress, Saved, Stopped, Work, split_url,
};
use apitorrent_metainfo::sanitize;
use apitorrent_plugin_api::AppEvent;
use apitorrent_tracker::Strict;
use apitorrent_tracker::guarded::PublicFetch;
use apitorrent_types::downloads::{
    AddDownloadRequest, AddDownloadResponse, DownloadKind, DownloadProblem, DownloadState,
    DownloadSummary, EditDownloadRequest, InspectLinkRequest, LinkPreview, SavedLogin, ServerLogin,
};
use apitorrent_types::files::UnfinishedFiles;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::trash::TrashReason;
use apitorrent_types::{AddSource, AddTorrentRequest, QueueSettings, TorrentLimits};
use apitorrent_usenet::nzb::{Nzb, looks_like_nzb};
use apitorrent_usenet::post::{Step, Steps};
use base64::Engine as _;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::automation::MAX_METAINFO;
use crate::db::downloads::DownloadRow;
use crate::settings::QueueItem;
use crate::trash::{RemovedFiles, ToTrash};
use crate::usenet::{self, MAX_NZB, read_nzb};
use crate::{Core, CoreError, Key, engine_limits, engine_space, now_ms, settings, storage, tags};

/// For one request with its whole body: files are large and lines slow. The backend has
/// limits of its own for a server that sends nothing.
const TIMEOUT: Duration = Duration::from_hours(24 * 30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// For reading a `.torrent` or an `.nzb` file, which is small.
const TORRENT_TIMEOUT: Duration = Duration::from_secs(45);
/// How long the answer to a link that was looked at is kept, and how many are.
const PARK_FOR: Duration = Duration::from_mins(2);
const MAX_PARKED: usize = 32;
/// What tells a download in the queue from a torrent, whose key starts with its space.
const QUEUE_PREFIX: &str = "download/";

/// All downloads, and the limit they share.
#[derive(Default)]
pub(crate) struct Downloads {
    map: Mutex<BTreeMap<String, Entry>>,
    /// The limit for all of them together, if they have one.
    limit: Arc<SharedLimit>,
    /// Answers to links that were looked at and may be added soon. Oldest first.
    parked: Mutex<Vec<Parked>>,
    /// Marked when something may have changed: every second while any is unfinished.
    changes: tokio::sync::watch::Sender<()>,
    events: Events,
}

/// What happened to them, for `events`.
struct Events(broadcast::Sender<AppEvent>);

impl Default for Events {
    fn default() -> Self {
        Self(broadcast::channel(crate::events::BACKLOG).0)
    }
}

struct Parked {
    space: SpaceId,
    url: Url,
    /// The credentials it was asked for with, other than saved ones.
    own: Option<Login>,
    since: Instant,
    first: Box<First>,
}

impl Parked {
    fn is_for(&self, space: SpaceId, url: &Url, own: Option<&Login>) -> bool {
        self.space == space && self.url == *url && self.own.as_ref() == own
    }
}

/// What a link led to.
enum Led {
    Torrent(AddSource),
    Post(Box<Post>),
    File(Box<First>),
}

/// An NZB file, read.
pub(crate) struct Post {
    pub raw: Vec<u8>,
    pub nzb: Nzb,
    /// What the file is called.
    pub file: Option<String>,
}

struct SharedLimit(Bucket);

impl Default for SharedLimit {
    fn default() -> Self {
        Self(Bucket::new(0))
    }
}

struct Entry {
    row: DownloadRow,
    progress: Arc<Progress>,
    throttle: Arc<Throttle>,
    /// It has a turn in the queue.
    turn: bool,
    /// It is being removed, and doesn't start again.
    removing: bool,
    /// There since it was started, until it has stopped.
    running: Option<Running>,
    /// The answer to the link it was added with, for its first run.
    first: Option<Box<First>>,
    rate: Rate,
    /// What is being done for a Usenet post.
    steps: Arc<Steps>,
    /// What of it the database has.
    kept: Saved,
}

struct Running {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

/// Bytes per second, over the last few seconds.
struct Rate {
    seen: u64,
    at: Instant,
    now: f64,
}

impl Rate {
    fn new() -> Self {
        Self {
            seen: 0,
            at: Instant::now(),
            now: 0.0,
        }
    }

    fn look(&mut self, received: u64) {
        let passed = self.at.elapsed().as_secs_f64();
        if passed < 0.5 {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let lately = received.saturating_sub(self.seen) as f64 / passed;
        // Half of the difference each second.
        self.now += (lately - self.now) * (1.0 - 0.5f64.powf(passed));
        (self.seen, self.at) = (received, Instant::now());
    }

    fn get(&self) -> u64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = self.now.max(0.0) as u64;
        whole
    }
}

fn to_login(login: ServerLogin) -> Result<Login, CoreError> {
    let login = match login {
        ServerLogin::Basic { username, password } => Login::Basic { username, password },
        ServerLogin::Bearer { token } => Login::Bearer { token },
        ServerLogin::Header { name, value } => Login::Header { name, value },
        ServerLogin::Cookies { value } => Login::Cookies { value },
    };
    login
        .header()
        .map_err(|e| CoreError::InvalidRequest(text!("the credentials can't be used"; e)))?;
    Ok(login)
}

fn kind_of(login: &Login) -> apitorrent_types::downloads::LoginKind {
    use apitorrent_types::downloads::LoginKind;
    match login {
        Login::Basic { .. } => LoginKind::Basic,
        Login::Bearer { .. } => LoginKind::Bearer,
        Login::Header { .. } => LoginKind::Header,
        Login::Cookies { .. } => LoginKind::Cookies,
    }
}

/// The link, and the credentials to use for it: `login`, or those in the link itself, which
/// are taken out of it.
fn parse_link(link: &str, login: Option<ServerLogin>) -> Result<(Url, Option<Login>), CoreError> {
    let mut url = Url::parse(link.trim())
        .map_err(|e| CoreError::InvalidRequest(text!("it isn't a URL"; e)))?;
    let in_url = split_url(&mut url);
    url.set_fragment(None);
    let own = login.map(to_login).transpose()?.or(in_url);
    Ok((url, own))
}

fn origin(server: &str) -> Result<Origin, CoreError> {
    Origin::parse(server).ok_or_else(|| {
        CoreError::InvalidRequest(text!(
            "that isn't a server's address: it looks like https://files.example"
        ))
    })
}

fn problem(stopped: &Stopped) -> DownloadProblem {
    match stopped {
        Stopped::NeedsLogin(_) => DownloadProblem::NeedsLogin,
        Stopped::WebPage => DownloadProblem::WebPage,
        Stopped::Refused(_) => DownloadProblem::Refused,
        Stopped::Checksum(_) => DownloadProblem::Checksum,
        Stopped::NewsServer(_) => DownloadProblem::NewsServer,
        Stopped::Incomplete(_) => DownloadProblem::Incomplete,
        Stopped::NeedsPassword(_) => DownloadProblem::NeedsPassword,
        Stopped::CantUnpack(_) => DownloadProblem::CantUnpack,
        Stopped::Disk(_) => DownloadProblem::Disk,
    }
}

impl Entry {
    /// Whether it wants a turn in the queue.
    fn wants_to_run(&self) -> bool {
        !self.row.paused
            && !self.removing
            && self.row.completed_at.is_none()
            && self.row.problem.is_none()
    }

    /// The folder it is written in for now.
    fn folder(&self) -> &Path {
        Path::new(&self.row.file).parent().unwrap_or(Path::new(""))
    }

    fn summary(&self, no_room: bool) -> DownloadSummary {
        let row = &self.row;
        let waiting = self.progress.waiting();
        let (step, step_done) = self.steps.now();
        let state = if row.completed_at.is_some() {
            DownloadState::Complete
        } else if row.problem.is_some() {
            DownloadState::Error
        } else if row.paused {
            DownloadState::Paused
        } else if self.running.is_none() || !self.turn {
            DownloadState::Queued
        } else if waiting.is_some() {
            DownloadState::Retrying
        } else {
            match step {
                Step::Downloading => DownloadState::Downloading,
                Step::Checking => DownloadState::Checking,
                Step::Unpacking => DownloadState::Unpacking,
            }
        };
        let message = match state {
            DownloadState::Error => row.problem.as_ref().map(|(_, why)| why.clone()),
            DownloadState::Retrying => waiting,
            DownloadState::Queued if no_room => {
                Some(text!("the disk it goes to has too little free space left"))
            }
            DownloadState::Downloading => self
                .progress
                .restarted()
                .map(|why| text!("it began again from the start: {why}", why)),
            _ => None,
        };
        DownloadSummary {
            id: row.id.clone(),
            space: row.space,
            kind: row.kind,
            name: row.name.clone(),
            host: Url::parse(&row.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default(),
            state,
            problem: row.problem.as_ref().map(|(p, _)| *p),
            message,
            size: self.progress.total(),
            done: self.progress.here(),
            step_done: step_done
                .filter(|_| matches!(state, DownloadState::Checking | DownloadState::Unpacking)),
            download_rate: if self.running.is_some() {
                self.rate.get()
            } else {
                0
            },
            save_path: row.save_path.clone(),
            label: row.label.clone(),
            tags: row.tags.clone(),
            queue_position: row.queue_position,
            forced: row.forced,
            rate_limit: row.rate_limit,
            added_at: row.added_at,
            completed_at: row.completed_at,
        }
    }
}

impl Core {
    fn downloads_map(&self) -> MutexGuard<'_, BTreeMap<String, Entry>> {
        self.inner
            .downloads
            .map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The downloads from the last run. They start with the next pass of the queue.
    pub(crate) async fn restore_downloads(&self) -> Result<(), CoreError> {
        let rows = self.db(|db| db.downloads()).await?;
        for mut row in rows {
            // It stopped between giving the file its name and writing that down.
            if row.completed_at.is_none()
                && let Some(total) = row.saved.total
                && row.saved.written == total
                && !Path::new(&row.file).exists()
            {
                let at = Path::new(&row.save_path).join(&row.name);
                if std::fs::metadata(&at).is_ok_and(|m| m.is_file() && m.len() == total) {
                    row.file = at.to_string_lossy().into_owned();
                    row.completed_at = Some(now_ms());
                    let kept = row.clone();
                    self.db(move |db| db.put_download(&kept)).await?;
                }
            }
            let entry = self.download_entry(row, None);
            self.downloads_map().insert(entry.row.id.clone(), entry);
        }
        self.download_settings_changed();
        Ok(())
    }

    fn download_entry(&self, row: DownloadRow, first: Option<Box<First>>) -> Entry {
        let s = self.settings();
        let throttle = self.inner.session.download_throttle(
            Some(&engine_space(row.space)),
            settings::group_for(&s, row.label.as_deref()),
            engine_limits(TorrentLimits {
                download_rate: row.rate_limit,
                ..TorrentLimits::default()
            }),
        );
        Entry {
            progress: Progress::from_saved(row.saved.clone()),
            throttle: Arc::new(throttle),
            turn: false,
            removing: false,
            running: None,
            first,
            rate: Rate::new(),
            steps: Arc::default(),
            kept: row.saved.clone(),
            row,
        }
    }

    /// Use the downloads' own speed limit, and the groups their labels select now.
    pub(crate) fn download_settings_changed(&self) {
        let s = self.settings();
        self.inner
            .downloads
            .limit
            .0
            .set_rate(s.downloads.download_rate);
        for e in self.downloads_map().values() {
            let group = settings::group_for(&s, e.row.label.as_deref())
                .and_then(|name| self.inner.session.group(name));
            e.throttle.set_group(group);
        }
    }

    pub fn downloads(&self, space: Option<SpaceId>) -> Vec<DownloadSummary> {
        self.downloads_map()
            .values()
            .filter(|e| space.is_none_or(|s| e.row.space == s))
            .map(|e| e.summary(self.waits_for_room(e.folder())))
            .collect()
    }

    /// Asks for links as the space's torrent traffic goes: its network interfaces, and the
    /// proxy.
    fn link_client(&self, space: SpaceId) -> Result<Http, CoreError> {
        let strict = Strict {
            user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")),
            timeout: TIMEOUT,
            connect_timeout: CONNECT_TIMEOUT,
        };
        let net = self.inner.session.net_of(Some(&engine_space(space)));
        PublicFetch::new(net, strict, self.tracker_proxy())
            .map(Http::new)
            .map_err(|e| CoreError::Fetch(Text::from(e)))
    }

    /// The space's saved credentials, and those of one download before them.
    async fn logins_for(
        &self,
        space: SpaceId,
        url: &Url,
        own: Option<Login>,
    ) -> Result<Logins, CoreError> {
        let mut logins = Logins::default();
        for (server, login, _) in self.db(move |db| db.logins(space)).await? {
            logins.add(server, login);
        }
        if let (Some(login), Some(server)) = (own, Origin::of(url)) {
            logins.add(server, login);
        }
        Ok(logins)
    }

    /// Ask for a link, and download the file there. When it leads to a torrent, that is added.
    pub async fn add_download(
        &self,
        space: SpaceId,
        add: AddDownloadRequest,
    ) -> Result<AddDownloadResponse, CoreError> {
        let checksum = add
            .checksum
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .map(str::parse::<Checksum>)
            .transpose()
            .map_err(|e| CoreError::InvalidRequest(Text::from(e)))?;
        let tags = tags::checked(&add.tags)?;
        let save_path =
            self.resolve_save_path(space, add.save_path.as_deref(), add.label.as_deref())?;

        if let Some(nzb) = &add.nzb {
            if !add.url.is_empty() {
                return Err(url_and_nzb());
            }
            let (raw, nzb) = read_nzb(from_base64(nzb)?).await?;
            let post = Post {
                raw,
                nzb,
                file: None,
            };
            return self.add_post(space, add, post).await;
        }
        let (url, own) = parse_link(&add.url, add.login.clone())?;
        let parked = self.take_parked(space, &url, own.as_ref());
        let led = match parked {
            Some(first) => Led::File(first),
            None => self.follow_link(space, &url, own.clone()).await?,
        };
        // They worked, so they are worth keeping.
        if add.save_login
            && let (Some(login), Some(server)) = (own.clone(), Origin::of(&url))
        {
            self.db(move |db| db.put_login(space, &server, &login, now_ms()))
                .await?;
        }
        let first = match led {
            Led::Torrent(source) => return self.add_torrent_from_link(space, add, source).await,
            Led::Post(post) => return self.add_post(space, add, *post).await,
            Led::File(first) => first,
        };
        if first.is_web_page() && !add.web_page {
            return Err(link_error(&Stopped::WebPage));
        }

        let name = add.name.filter(|n| !n.trim().is_empty()).map_or_else(
            || first.name(),
            |n| sanitize::component(n.trim().as_bytes()),
        );
        let id = hex::encode(rand::random::<[u8; 8]>());
        let (dir, wanted, of) = (save_path.clone(), name.clone(), id.clone());
        let unfinished = self.settings().unfinished;
        let file =
            tokio::task::spawn_blocking(move || while_it_comes(&unfinished, &dir, &wanted, &of))
                .await
                .map_err(std::io::Error::other)?;
        // It may have got a number.
        let name = match file.file_name() {
            Some(n) if !unfinished_name(&file, &save_path, &id) => n.to_string_lossy().into_owned(),
            _ => name,
        };
        let row = DownloadRow {
            space,
            kind: DownloadKind::Link,
            files: Vec::new(),
            url: url.into(),
            name,
            save_path: save_path.to_string_lossy().into_owned(),
            file: file.to_string_lossy().into_owned(),
            label: add.label,
            tags,
            added_at: now_ms(),
            completed_at: None,
            paused: add.paused,
            forced: false,
            queue_position: self.next_queue_position(space),
            rate_limit: 0,
            web_page: add.web_page,
            checksum: checksum.map(|c| c.to_string()),
            login: own.filter(|_| !add.save_login),
            password: None,
            saved: Saved::default(),
            problem: None,
            id: id.clone(),
        };
        let kept = row.clone();
        self.db(move |db| db.put_download(&kept)).await?;
        // A paused one asks again when it starts: the server wouldn't wait that long.
        self.start_download(row, (!add.paused).then_some(first))
            .await;
        // One that has to wait asks again later, instead of keeping the server waiting.
        if let Some(e) = self.downloads_map().get_mut(&id) {
            e.first = None;
        }
        Ok(AddDownloadResponse::Download { id })
    }

    /// A new download, which the database has, joins the queue.
    async fn start_download(&self, row: DownloadRow, first: Option<Box<First>>) {
        let entry = self.download_entry(row, first);
        let download = entry.summary(false);
        self.downloads_map().insert(download.id.clone(), entry);
        // Before it can finish.
        self.download_event(AppEvent::DownloadAdded { download });
        self.apply_queue().await;
        self.downloads_changed();
    }

    /// Add a download from a backup, with its NZB file if it needs one. The caller asks for
    /// [`Self::saved_downloads_added`] after the last.
    pub(crate) async fn add_saved_download(
        &self,
        row: DownloadRow,
        nzb: Option<Vec<u8>>,
    ) -> Result<(), CoreError> {
        let kept = row.clone();
        self.db(move |db| {
            if let Some(nzb) = nzb {
                db.put_download_post(&kept.id, &nzb)?;
            }
            db.put_download(&kept)
        })
        .await?;
        let entry = self.download_entry(row, None);
        self.downloads_map().insert(entry.row.id.clone(), entry);
        Ok(())
    }

    pub(crate) async fn saved_downloads_added(&self) {
        self.apply_queue().await;
        self.downloads_changed();
    }

    /// Download what an NZB file lists.
    pub(crate) async fn add_post(
        &self,
        space: SpaceId,
        add: AddDownloadRequest,
        post: Post,
    ) -> Result<AddDownloadResponse, CoreError> {
        let tags = tags::checked(&add.tags)?;
        let password = add.password.filter(|p| !p.is_empty());
        check_password(password.as_deref())?;
        let save_path =
            self.resolve_save_path(space, add.save_path.as_deref(), add.label.as_deref())?;
        if !self.has_news_servers() {
            return Err(link_error(&Stopped::NewsServer(text!(
                "no Usenet server is set up"
            ))));
        }
        let name = match add.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => sanitize::component(name.as_bytes()),
            _ => usenet::title(&post.nzb, post.file.as_deref()),
        };
        let id = hex::encode(rand::random::<[u8; 8]>());
        let folder = crate::unfinished::folder(&self.settings().unfinished);
        let file = folder
            .unwrap_or_else(|| save_path.clone())
            .join(part_name(&name, &id));
        let row = DownloadRow {
            space,
            kind: DownloadKind::Usenet,
            files: Vec::new(),
            url: String::new(),
            name,
            save_path: save_path.to_string_lossy().into_owned(),
            file: file.to_string_lossy().into_owned(),
            label: add.label,
            tags,
            added_at: now_ms(),
            completed_at: None,
            paused: add.paused,
            forced: false,
            queue_position: self.next_queue_position(space),
            rate_limit: 0,
            web_page: false,
            checksum: None,
            login: None,
            password,
            saved: Saved {
                total: Some(usenet::wanted(&post.nzb).1),
                ..Saved::default()
            },
            problem: None,
            id: id.clone(),
        };
        let kept = row.clone();
        self.db(move |db| {
            db.put_download_post(&kept.id, &post.raw)?;
            db.put_download(&kept)
        })
        .await?;
        self.start_download(row, None).await;
        Ok(AddDownloadResponse::Download { id })
    }

    /// What a link leads to, or an NZB file lists, without downloading it. The answer to one that leads to a file is
    /// kept for a while, for [`Core::add_download`]: some links work only once.
    pub async fn inspect_link(
        &self,
        space: SpaceId,
        req: InspectLinkRequest,
    ) -> Result<LinkPreview, CoreError> {
        if let Some(pick) = &req.result {
            if !req.url.is_empty() || req.nzb.is_some() {
                return Err(CoreError::InvalidRequest(text!(
                    "give only one of `url`, `nzb`, and `result`"
                )));
            }
            return self.inspect_result(space, pick).await;
        }
        if let Some(nzb) = &req.nzb {
            if !req.url.is_empty() {
                return Err(url_and_nzb());
            }
            let (_, nzb) = read_nzb(from_base64(nzb)?).await?;
            return Ok(preview_post(&nzb, req.file.as_deref(), None));
        }
        let (url, own) = parse_link(&req.url, req.login)?;
        let first = match self.follow_link(space, &url, own.clone()).await? {
            Led::Torrent(source) => return Ok(LinkPreview::Torrent { source }),
            Led::Post(post) => {
                let raw = base64::engine::general_purpose::STANDARD.encode(&post.raw);
                return Ok(preview_post(&post.nzb, post.file.as_deref(), Some(raw)));
            }
            Led::File(first) => first,
        };
        let preview = LinkPreview::File {
            name: first.name(),
            size: first.size(),
            web_page: first.is_web_page(),
        };
        let mut parked = self.parked();
        parked.retain(|p| !p.is_for(space, &url, own.as_ref()));
        if parked.len() >= MAX_PARKED {
            parked.remove(0);
        }
        parked.push(Parked {
            space,
            url,
            own,
            since: Instant::now(),
            first,
        });
        Ok(preview)
    }

    /// What an NZB file that a search found lists, with the file itself.
    pub(crate) async fn preview_nzb(
        &self,
        bytes: Vec<u8>,
        title: &str,
    ) -> Result<LinkPreview, CoreError> {
        let (raw, nzb) = read_nzb(bytes).await?;
        let raw = base64::engine::general_purpose::STANDARD.encode(raw);
        Ok(preview_post(&nzb, Some(title), Some(raw)))
    }

    /// The NZB file at a link.
    pub(crate) async fn nzb_at(&self, space: SpaceId, url: &str) -> Result<Vec<u8>, CoreError> {
        let (url, _) = parse_link(url, None)?;
        match self.follow_link(space, &url, None).await? {
            Led::Post(post) => Ok(post.raw),
            Led::Torrent(_) | Led::File(_) => {
                Err(CoreError::Fetch(text!("it doesn't lead to an NZB file")))
            }
        }
    }

    fn parked(&self) -> MutexGuard<'_, Vec<Parked>> {
        self.inner
            .downloads
            .parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn take_parked(&self, space: SpaceId, url: &Url, own: Option<&Login>) -> Option<Box<First>> {
        let mut parked = self.parked();
        let at = parked.iter().position(|p| p.is_for(space, url, own))?;
        Some(parked.remove(at).first)
    }

    /// Ask for a link. A torrent file is read whole.
    async fn follow_link(
        &self,
        space: SpaceId,
        url: &Url,
        own: Option<Login>,
    ) -> Result<Led, CoreError> {
        if url.scheme() == "magnet" {
            return Ok(Led::Torrent(AddSource::Magnet {
                uri: url.to_string(),
            }));
        }
        let logins = self.logins_for(space, url, own).await?;
        let first = match self.link_client(space)?.open(url, &logins).await {
            Ok(Found::Magnet(uri)) => return Ok(Led::Torrent(AddSource::Magnet { uri })),
            Ok(Found::File(first)) => first,
            Err(stopped) => return Err(link_error(&stopped)),
        };
        let is_post = looks_like_nzb(first.head());
        let most = if is_post { MAX_NZB } else { MAX_METAINFO };
        let small = first
            .size()
            .is_none_or(|n| usize::try_from(n).is_ok_and(|n| n <= most));
        if !(is_post || is_torrent(first.head())) || !small {
            return Ok(Led::File(first));
        }
        let name = first.name();
        let bytes = tokio::time::timeout(TORRENT_TIMEOUT, first.read(most))
            .await
            .map_err(|_| CoreError::Fetch(text!("the server sends the file too slowly")))?
            .map_err(CoreError::Fetch)?;
        if is_post {
            let (raw, nzb) = read_nzb(bytes).await?;
            return Ok(Led::Post(Box::new(Post {
                raw,
                nzb,
                file: Some(name),
            })));
        }
        Ok(Led::Torrent(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }))
    }

    async fn add_torrent_from_link(
        &self,
        space: SpaceId,
        add: AddDownloadRequest,
        source: AddSource,
    ) -> Result<AddDownloadResponse, CoreError> {
        let torrent = AddTorrentRequest {
            save_path: add.save_path,
            paused: add.paused,
            label: add.label,
            tags: add.tags,
            ..AddTorrentRequest::new(source)
        };
        let id = self.add(space, torrent).await?;
        Ok(AddDownloadResponse::Torrent { id })
    }

    /// Change a download, and write that down. `NotFound` unless it is in `space`.
    async fn change_download(
        &self,
        space: SpaceId,
        id: &str,
        change: impl FnOnce(&mut Entry) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let row = {
            let mut map = self.downloads_map();
            let e = map
                .get_mut(id)
                .filter(|e| e.row.space == space)
                .ok_or(CoreError::NotFound)?;
            change(e)?;
            e.row.clone()
        };
        self.db(move |db| db.put_download(&row)).await?;
        self.apply_queue().await;
        self.downloads_changed();
        Ok(())
    }

    pub async fn pause_download(&self, space: SpaceId, id: &str) -> Result<(), CoreError> {
        self.change_download(space, id, |e| {
            e.row.paused = true;
            e.row.forced = false;
            Ok(())
        })
        .await
    }

    /// Let it run when its turn comes, or at once by force. One that stopped with an error
    /// tries again.
    pub async fn resume_download(
        &self,
        space: SpaceId,
        id: &str,
        force: bool,
    ) -> Result<(), CoreError> {
        self.change_download(space, id, |e| {
            // The whole file is there, and is the wrong one.
            if matches!(&e.row.problem, Some((DownloadProblem::Checksum, _))) {
                e.row.saved = Saved::default();
                e.kept = Saved::default();
                e.progress = Progress::from_saved(Saved::default());
                e.rate = Rate::new();
            }
            e.row.paused = false;
            e.row.problem = None;
            e.row.forced = force;
            Ok(())
        })
        .await
    }

    /// Sign in with other credentials from now on, and go on.
    pub async fn sign_in_download(
        &self,
        space: SpaceId,
        id: &str,
        login: ServerLogin,
        save: bool,
    ) -> Result<(), CoreError> {
        let login = to_login(login)?;
        let url = {
            let map = self.downloads_map();
            let e = map.get(id).filter(|e| e.row.space == space);
            e.ok_or(CoreError::NotFound)?.row.url.clone()
        };
        if save {
            let (server, login) = (origin(&url)?, login.clone());
            self.db(move |db| db.put_login(space, &server, &login, now_ms()))
                .await?;
        }
        self.change_download(space, id, |e| {
            e.row.login = (!save).then_some(login);
            Ok(())
        })
        .await?;
        self.resume_download(space, id, false).await
    }

    /// Try this password on the archives of a Usenet post, and go on if it stopped for one.
    pub async fn set_download_password(
        &self,
        space: SpaceId,
        id: &str,
        password: String,
    ) -> Result<(), CoreError> {
        check_password(Some(&password))?;
        let mut stopped = false;
        self.change_download(space, id, |e| {
            if e.row.kind != DownloadKind::Usenet || e.row.completed_at.is_some() {
                return Err(CoreError::InvalidRequest(text!(
                    "only an unfinished Usenet download can be given a password"
                )));
            }
            stopped = matches!(&e.row.problem, Some((DownloadProblem::NeedsPassword, _)));
            e.row.password = Some(password);
            Ok(())
        })
        .await?;
        if stopped {
            self.resume_download(space, id, false).await?;
        }
        Ok(())
    }

    /// Change a download's label, tags, or own limit; what isn't given stays. Its file stays
    /// where it is.
    pub async fn edit_download(
        &self,
        space: SpaceId,
        id: &str,
        edit: EditDownloadRequest,
    ) -> Result<(), CoreError> {
        self.change_download(space, id, |e| {
            if let Some(tags) = &edit.tags {
                e.row.tags = tags.apply(&e.row.tags).map_err(CoreError::InvalidRequest)?;
            }
            if let Some(label) = edit.label {
                let label = label.trim();
                e.row.label = (!label.is_empty()).then(|| label.to_owned());
            }
            if let Some(rate) = edit.rate_limit {
                e.row.rate_limit = rate;
                e.throttle.set_download_rate(rate);
            }
            Ok(())
        })
        .await?;
        // The label chooses the group.
        self.download_settings_changed();
        Ok(())
    }

    /// The link of a download, which may hold a secret: for those who may change it.
    pub fn download_url(&self, space: SpaceId, id: &str) -> Result<String, CoreError> {
        let map = self.downloads_map();
        let e = map.get(id).filter(|e| e.row.space == space);
        match e.ok_or(CoreError::NotFound)?.row.url.as_str() {
            "" => Err(CoreError::InvalidRequest(text!("it isn't from a link"))),
            url => Ok(url.to_owned()),
        }
    }

    /// Forget a download. `files` says what becomes of its file, or of what is there of an
    /// unfinished one. One that a torrent uses stays.
    pub async fn remove_download(
        &self,
        space: SpaceId,
        id: &str,
        files: RemovedFiles,
    ) -> Result<(), CoreError> {
        // Let it stop first: it may be about to finish.
        let task = {
            let mut map = self.downloads_map();
            let e = map
                .get_mut(id)
                .filter(|e| e.row.space == space && !e.removing)
                .ok_or(CoreError::NotFound)?;
            e.removing = true;
            e.running.as_mut().and_then(|r| {
                r.stop.cancel();
                r.task.take()
            })
        };
        if let Some(task) = task {
            let _ = task.await;
        }
        let removed = self.remove_stopped(space, id, files).await;
        if removed.is_err()
            && let Some(e) = self.downloads_map().get_mut(id)
        {
            e.removing = false;
        }
        self.apply_queue().await;
        removed
    }

    async fn remove_stopped(
        &self,
        space: SpaceId,
        id: &str,
        files: RemovedFiles,
    ) -> Result<(), CoreError> {
        let row = {
            let map = self.downloads_map();
            map.get(id).ok_or(CoreError::NotFound)?.row.clone()
        };
        if row.kind == DownloadKind::Usenet {
            self.remove_post_files(space, &row, files).await?;
            return self.forget_download(row.id).await;
        }
        let file = PathBuf::from(&row.file);
        let shared = self
            .used_elsewhere(&Key::new(space, id), std::slice::from_ref(&file))
            .await;
        if shared.is_empty() {
            let nothing = row.completed_at.is_none()
                && matches!(tokio::fs::metadata(&file).await, Ok(m) if m.len() == 0);
            match files {
                // It only held the name.
                _ if nothing => tokio::fs::remove_file(&file).await?,
                RemovedFiles::Keep => {}
                RemovedFiles::Trash => {
                    let what = ToTrash {
                        name: row.name,
                        reason: TrashReason::DownloadRemoved,
                        space: Some(space),
                        source: row.save_path.into(),
                        files: vec![file],
                    };
                    self.move_to_trash(what, None).await?;
                }
                RemovedFiles::Delete => match tokio::fs::remove_file(&file).await {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                },
            }
        }
        self.forget_download(row.id).await
    }

    async fn forget_download(&self, id: String) -> Result<(), CoreError> {
        let gone = id.clone();
        self.db(move |db| db.remove_download(&gone)).await?;
        self.downloads_map().remove(&id);
        self.downloads_changed();
        Ok(())
    }

    /// The files of a finished post go as `files` says, and the folder with them when nothing
    /// else is in it. Those a torrent uses stay. An unfinished one is all that is in its folder.
    async fn remove_post_files(
        &self,
        space: SpaceId,
        row: &DownloadRow,
        files: RemovedFiles,
    ) -> Result<(), CoreError> {
        let folder = PathBuf::from(&row.file);
        if row.completed_at.is_none() {
            return match files {
                RemovedFiles::Keep => Ok(()),
                RemovedFiles::Delete => self.clear_post(folder).await,
                RemovedFiles::Trash => self.trash_unfinished_post(row, folder).await,
            };
        }
        let mut own: Vec<PathBuf> = row.files.iter().map(|f| folder.join(f)).collect();
        let shared = self.used_elsewhere(&Key::new(space, &*row.id), &own).await;
        let mut n = 0;
        own.retain(|_| {
            n += 1;
            !shared.contains(&(n - 1))
        });
        match files {
            RemovedFiles::Keep => return Ok(()),
            RemovedFiles::Trash => {
                let what = ToTrash {
                    name: row.name.clone(),
                    reason: TrashReason::DownloadRemoved,
                    space: Some(space),
                    source: folder.clone(),
                    files: own,
                };
                self.move_to_trash(what, None).await?;
            }
            RemovedFiles::Delete => {
                for file in own {
                    match tokio::fs::remove_file(&file).await {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                        _ => {}
                    }
                }
            }
        }
        // Only those that are empty.
        let inside: Vec<PathBuf> = row.files.iter().map(|f| folder.join(f)).collect();
        tokio::task::spawn_blocking(move || {
            crate::relocate::prune_empty_dirs(&inside, &folder);
            let _ = std::fs::remove_dir(&folder);
        })
        .await
        .map_err(std::io::Error::other)?;
        Ok(())
    }

    async fn trash_unfinished_post(
        &self,
        row: &DownloadRow,
        folder: PathBuf,
    ) -> Result<(), CoreError> {
        let root = folder.clone();
        let inside = tokio::task::spawn_blocking(move || {
            let mut all = Vec::new();
            files_below(&root, &mut all).map(|()| all)
        })
        .await
        .map_err(std::io::Error::other)??;
        let what = ToTrash {
            name: row.name.clone(),
            reason: TrashReason::DownloadRemoved,
            space: Some(row.space),
            source: folder.clone(),
            files: inside.clone(),
        };
        self.move_to_trash(what, None).await?;
        // Only the folders that are empty.
        tokio::task::spawn_blocking(move || {
            crate::relocate::prune_empty_dirs(&inside, &folder);
            let _ = std::fs::remove_dir(&folder);
        })
        .await
        .map_err(std::io::Error::other)?;
        Ok(())
    }

    /// The servers the space has credentials for.
    pub async fn saved_logins(&self, space: SpaceId) -> Result<Vec<SavedLogin>, CoreError> {
        let all = self.db(move |db| db.logins(space)).await?;
        Ok(all
            .into_iter()
            .map(|(server, login, saved_at)| SavedLogin {
                server: server.to_string(),
                kind: kind_of(&login),
                saved_at,
            })
            .collect())
    }

    pub async fn save_login(
        &self,
        space: SpaceId,
        server: &str,
        login: ServerLogin,
    ) -> Result<(), CoreError> {
        self.space(space)?;
        let (server, login) = (origin(server)?, to_login(login)?);
        self.db(move |db| db.put_login(space, &server, &login, now_ms()))
            .await
    }

    pub async fn forget_login(&self, space: SpaceId, server: &str) -> Result<(), CoreError> {
        let server = origin(server)?;
        if self.db(move |db| db.remove_login(space, &server)).await? {
            Ok(())
        } else {
            Err(CoreError::NotFound)
        }
    }

    /// The downloads that wait for a turn, by space, for the queue to plan with.
    pub(crate) fn queued_downloads(&self) -> Vec<(SpaceId, QueueItem)> {
        self.downloads_map()
            .values()
            .filter(|e| e.wants_to_run())
            .map(|e| {
                let item = QueueItem {
                    id: format!("{QUEUE_PREFIX}{}", e.row.id),
                    position: e.row.queue_position,
                    finished: false,
                    forced: e.row.forced,
                    slow: false,
                    no_room: self.waits_for_room(e.folder()),
                };
                (e.row.space, item)
            })
            .collect()
    }

    /// Which downloads run when they have slots of their own.
    pub(crate) fn plan_own_slots(items: &[(SpaceId, QueueItem)], slots: u32) -> HashSet<String> {
        let items: Vec<QueueItem> = items.iter().map(|(_, i)| i.clone()).collect();
        let own = QueueSettings {
            max_active_downloads: slots,
            ..QueueSettings::default()
        };
        settings::plan(&items, &own)
    }

    /// Each download of a space with its place in the queue.
    pub(crate) fn download_places(&self, space: SpaceId) -> Vec<(u32, Key)> {
        self.downloads_map()
            .values()
            .filter(|e| e.row.space == space)
            .map(|e| (e.row.queue_position, Key::new(space, e.row.id.clone())))
            .collect()
    }

    /// Give the downloads among `positions` their new places. The caller stores them.
    pub(crate) fn place_downloads(&self, positions: &[(Key, u32)]) {
        let mut map = self.downloads_map();
        for (key, position) in positions {
            if let Some(e) = map.get_mut(&key.id) {
                e.row.queue_position = *position;
            }
        }
        drop(map);
        self.downloads_changed();
    }

    /// Where a space's queue ends, as far as downloads go.
    pub(crate) fn downloads_end(&self, space: SpaceId) -> u32 {
        self.downloads_map()
            .values()
            .filter(|e| e.row.space == space)
            .map(|e| e.row.queue_position + 1)
            .max()
            .unwrap_or(0)
    }

    /// Every download's file, but not that of `except`: where it is, and where it will be.
    pub(crate) fn download_files(&self, except: Option<&str>) -> Vec<PathBuf> {
        self.downloads_map()
            .values()
            .filter(|e| except != Some(e.row.id.as_str()))
            .flat_map(|e| {
                let file = PathBuf::from(&e.row.file);
                let inside: Vec<PathBuf> = e.row.files.iter().map(|f| file.join(f)).collect();
                let place = Path::new(&e.row.save_path).join(&e.row.name);
                inside.into_iter().chain([file, place])
            })
            .collect()
    }

    /// The folders of unfinished Usenet posts.
    pub(crate) fn unfinished_posts(&self) -> Vec<PathBuf> {
        self.downloads_map()
            .values()
            .filter(|e| e.row.kind == DownloadKind::Usenet && e.row.completed_at.is_none())
            .map(|e| PathBuf::from(&e.row.file))
            .collect()
    }

    /// The news servers changed. Posts that are downloading go on with the new ones, and so do
    /// those that stopped because no server worked.
    pub(crate) async fn news_downloads_start_over(&self) -> Result<(), CoreError> {
        let mut changed = Vec::new();
        for e in self.downloads_map().values_mut() {
            if e.row.kind != DownloadKind::Usenet {
                continue;
            }
            if let Some(running) = &e.running {
                // The next pass of the queue starts it again.
                running.stop.cancel();
            }
            if matches!(&e.row.problem, Some((DownloadProblem::NewsServer, _))) {
                e.row.problem = None;
                changed.push(e.row.clone());
            }
        }
        self.db(move |db| changed.iter().try_for_each(|row| db.put_download(row)))
            .await?;
        self.apply_queue().await;
        self.downloads_changed();
        Ok(())
    }

    /// The folders that unfinished downloads are written in.
    pub(crate) fn download_folders(&self) -> Vec<PathBuf> {
        self.downloads_map()
            .values()
            .filter(|e| e.wants_to_run())
            .map(|e| e.folder().to_path_buf())
            .collect()
    }

    /// Start the downloads whose turn it is, and stop the others. `active` has the queue's
    /// ids; `None` lets all of them run.
    pub(crate) fn run_downloads(&self, active: Option<&HashSet<String>>) {
        if self.stopping() {
            return;
        }
        let mut map = self.downloads_map();
        for e in map.values_mut() {
            let turn = active.is_none_or(|a| a.contains(&format!("{QUEUE_PREFIX}{}", e.row.id)));
            e.turn = turn && e.wants_to_run() && !self.waits_for_room(e.folder());
            match (&e.running, e.turn) {
                (Some(running), false) => running.stop.cancel(),
                // One that is still stopping starts with a later pass.
                (None, true) => self.run_download(e),
                _ => {}
            }
        }
    }

    fn run_download(&self, e: &mut Entry) {
        let stop = CancellationToken::new();
        let limit = self.inner.downloads.limit.clone();
        let throttle = e.throttle.clone();
        let steps = e.steps.clone();
        let work = Work {
            part: PathBuf::from(&e.row.file),
            pace: Arc::new(move |n| {
                throttle.count_downloaded(n);
                throttle
                    .reserve(Direction::Download, n)
                    .max(limit.0.reserve(n))
            }),
            progress: e.progress.clone(),
            stop: stop.clone(),
        };
        let (core, row, first) = (self.clone(), e.row.clone(), e.first.take());
        let task = tokio::spawn(async move {
            let ended = core.download(&row, first, &work, steps).await;
            core.download_ended(&row, ended).await;
        });
        e.running = Some(Running {
            stop,
            task: Some(task),
        });
    }

    async fn download(
        &self,
        row: &DownloadRow,
        first: Option<Box<First>>,
        work: &Work,
        steps: Arc<Steps>,
    ) -> Result<Ended, Stopped> {
        if let Some(folder) = work.part.parent() {
            tokio::fs::create_dir_all(folder)
                .await
                .map_err(|e| Stopped::Disk(Text::from(e)))?;
        }
        if row.kind == DownloadKind::Usenet {
            return self.fetch_post(row, work, steps).await;
        }
        let refused = |e: CoreError| Stopped::Refused(Text::of(&e));
        let url = Url::parse(&row.url).map_err(|e| Stopped::Refused(Text::raw(e)))?;
        let logins = self.logins_for(row.space, &url, row.login.clone()).await;
        let http = self.link_client(row.space).map_err(refused)?;
        let mut link = Link::new(http, url, logins.map_err(refused)?)
            .web_page(row.web_page)
            .checksum(row.checksum.as_deref().and_then(|c| c.parse().ok()));
        if let Some(first) = first {
            link = link.starting_with(first);
        }
        link.run(work).await
    }

    /// A run of a download is over. Its file gets its name if it is complete.
    async fn download_ended(&self, row: &DownloadRow, ended: Result<Ended, Stopped>) {
        let placed = match ended {
            Ok(Ended::Paused) => Ok(None),
            Ok(Ended::Complete) if row.kind == DownloadKind::Usenet => self
                .place_post(row)
                .await
                .map(|done| Some((done.folder, done.files))),
            Ok(Ended::Complete) => {
                let (file, dir, name) = (row.file.clone(), row.save_path.clone(), row.name.clone());
                tokio::task::spawn_blocking(move || place(Path::new(&file), Path::new(&dir), &name))
                    .await
                    .unwrap_or_else(|e| Err(std::io::Error::other(e)))
                    .map(|at| Some((at, Vec::new())))
                    .map_err(|e| Stopped::Disk(Text::from(e)))
            }
            Err(stopped) => Err(stopped),
        };
        let unfinished = PathBuf::from(&row.file);
        let mut finished = false;
        let mut failed = false;
        let (row, download) = {
            let mut map = self.downloads_map();
            let Some(e) = map.get_mut(&row.id) else {
                return;
            };
            e.running = None;
            e.row.saved = e.progress.saved();
            e.kept = e.row.saved.clone();
            match placed {
                Ok(None) => {}
                Ok(Some((at, files))) => {
                    e.row.files = files;
                    if let Some(name) = at.file_name() {
                        e.row.name = name.to_string_lossy().into_owned();
                    }
                    e.row.file = at.to_string_lossy().into_owned();
                    e.row.completed_at = Some(now_ms());
                    e.row.forced = false;
                    // Nobody has to sign in for it any more.
                    e.row.login = None;
                    e.row.password = None;
                    finished = true;
                }
                Err(stopped) => {
                    tracing::info!(name = %e.row.name, why = %stopped, "a download stopped");
                    e.row.problem = Some((problem(&stopped), stopped.text()));
                    failed = true;
                }
            }
            (e.row.clone(), e.summary(false))
        };
        self.downloads_changed();
        let post = finished && row.kind == DownloadKind::Usenet;
        let written = self.db(move |db| {
            db.put_download(&row)?;
            if post {
                db.remove_download_post(&row.id)?;
            }
            Ok(())
        });
        match written.await {
            // Now nobody needs the folder it was downloaded in.
            Ok(()) if post => {
                if let Err(e) = self.clear_post(unfinished).await {
                    tracing::warn!(error = %e, "couldn't remove an unfinished download's folder");
                }
            }
            Ok(()) => {}
            Err(e) => tracing::error!(error = %e, "couldn't write down how a download ended"),
        }
        if finished {
            self.download_event(AppEvent::DownloadFinished { download });
        } else if failed {
            self.download_event(AppEvent::DownloadFailed { download });
        }
    }

    /// Work out the rates, and let go of answers nobody came back for. Every second.
    pub(crate) fn look_at_downloads(&self) {
        self.parked().retain(|p| p.since.elapsed() < PARK_FOR);
        // Why one waits can change without anything of its own changing.
        let mut unfinished = false;
        for e in self.downloads_map().values_mut() {
            if e.running.is_some() {
                e.rate.look(e.progress.received());
            }
            unfinished |= e.wants_to_run() || e.running.is_some();
        }
        if unfinished {
            self.downloads_changed();
        }
    }

    /// Told when [`Core::downloads`] may answer otherwise than before.
    pub fn watch_downloads(&self) -> tokio::sync::watch::Receiver<()> {
        self.inner.downloads.changes.subscribe()
    }

    fn download_event(&self, event: AppEvent) {
        // Nobody listening is fine.
        let _ = self.inner.downloads.events.0.send(event);
    }

    /// What happens to files from links, in every space, from now on.
    pub(crate) fn download_events(&self) -> broadcast::Receiver<AppEvent> {
        self.inner.downloads.events.0.subscribe()
    }

    fn downloads_changed(&self) {
        self.inner.downloads.changes.send_replace(());
    }

    /// Write down how far the downloads are.
    pub(crate) async fn save_downloads(&self) -> Result<(), CoreError> {
        let changed: Vec<(String, Saved)> = self
            .downloads_map()
            .values_mut()
            .filter_map(|e| {
                let saved = e.progress.saved();
                (saved != e.kept).then(|| {
                    e.kept = saved.clone();
                    (e.row.id.clone(), saved)
                })
            })
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        self.db(move |db| {
            changed
                .iter()
                .try_for_each(|(id, saved)| db.save_download(id, saved))
        })
        .await
    }

    /// Stop all of them, and wait until what arrived is on the disk and written down.
    pub(crate) async fn stop_downloads(&self) {
        self.parked().clear();
        let tasks: Vec<JoinHandle<()>> = self
            .downloads_map()
            .values_mut()
            .filter_map(|e| {
                let running = e.running.as_mut()?;
                running.stop.cancel();
                running.task.take()
            })
            .collect();
        for task in tasks {
            let _ = task.await;
        }
    }
}

/// What someone who asked for a link is told.
fn check_password(password: Option<&str>) -> Result<(), CoreError> {
    let password: Vec<String> = password.map(str::to_owned).into_iter().collect();
    crate::unpack::validate_passwords(&password).map_err(CoreError::InvalidRequest)
}

fn link_error(stopped: &Stopped) -> CoreError {
    CoreError::Link(problem(stopped), stopped.text())
}

fn url_and_nzb() -> CoreError {
    CoreError::InvalidRequest(text!("give either `url` or `nzb`, not both"))
}

fn preview_post(post: &Nzb, file: Option<&str>, nzb: Option<String>) -> LinkPreview {
    let (files, size) = usenet::wanted(post);
    LinkPreview::Usenet {
        name: usenet::title(post, file),
        files,
        size,
        nzb,
    }
}

fn from_base64(text: &str) -> Result<Vec<u8>, CoreError> {
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|_| CoreError::InvalidRequest(text!("`nzb` isn't base64")))
}

/// A `.torrent` file is a bencoded dictionary: `d`, and its first key's length.
fn is_torrent(head: &[u8]) -> bool {
    let Some(rest) = head.strip_prefix(b"d") else {
        return false;
    };
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    (1..=4).contains(&digits) && rest.get(digits) == Some(&b':')
}

/// Where the file `name` from a link is until all of it is here: in its place in `dir` from the
/// start, unless the settings want it elsewhere, or under another name. That it is empty then
/// holds the place.
fn while_it_comes(u: &UnfinishedFiles, dir: &Path, name: &str, id: &str) -> PathBuf {
    let folder = crate::unfinished::folder(u).unwrap_or_else(|| dir.to_owned());
    if !u.ending {
        let claimed =
            std::fs::create_dir_all(&folder).and_then(|()| apitorrent_fetch::claim(&folder, name));
        match claimed {
            Ok(file) => return file,
            // The download will say so.
            Err(e) => tracing::debug!(error = %e, "couldn't make a download's file yet"),
        }
    }
    folder.join(part_name(name, id))
}

/// Whether a file from a link isn't in its place yet.
fn unfinished_name(file: &Path, dir: &Path, id: &str) -> bool {
    let ending = format!(".{}.part", &id[..8]);
    file.parent() != Some(dir) || file.to_string_lossy().ends_with(&ending)
}

/// The unfinished file's name. Two downloads of the same name don't share one.
pub(crate) fn part_name(name: &str, id: &str) -> String {
    let ending = format!(".{}.part", &id[..8]);
    let mut end = name.len().min(sanitize::MAX_COMPONENT_BYTES - ending.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ending}", &name[..end])
}

/// Give a complete file its name in its folder, which may be on another disk.
fn place(file: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    if file == dir.join(name) {
        // It has been there all the time.
        return Ok(file.to_owned());
    }
    std::fs::create_dir_all(dir)?;
    if file.parent() == Some(dir) || storage::same_volume(file, dir) {
        return apitorrent_fetch::settle(file, dir, name);
    }
    let near = dir.join(file.file_name().unwrap_or(name.as_ref()));
    let copied = std::fs::copy(file, &near)
        .and_then(|_| std::fs::File::options().write(true).open(&near)?.sync_all())
        .and_then(|()| apitorrent_fetch::settle(&near, dir, name));
    match copied {
        Ok(at) => {
            if let Err(e) = std::fs::remove_file(file) {
                tracing::warn!(error = %e, "couldn't remove a copied download's unfinished file");
            }
            Ok(at)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&near);
            Err(e)
        }
    }
}

/// Every file in `dir` and its folders. Links aren't followed, and a folder that isn't there has
/// none.
fn files_below(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files_below(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torrents_are_told_by_their_beginning() {
        assert!(is_torrent(b"d8:announce35:http"));
        assert!(is_torrent(b"d13:announce-list"));
        for other in [&b"data"[..], b"d", b"d:", b"PK\x03\x04", b"d12345:x", b""] {
            assert!(!is_torrent(other), "{other:?}");
        }
    }

    #[test]
    fn unfinished_names_fit() {
        assert_eq!(
            part_name("a.iso", "0123456789abcdef"),
            "a.iso.01234567.part"
        );
        let long = part_name(&"é".repeat(127), "0123456789abcdef");
        assert!(long.len() <= sanitize::MAX_COMPONENT_BYTES);
        assert!(long.ends_with("é.01234567.part"));
    }

    #[test]
    fn own_slots_go_by_the_queue() {
        let item = |id: &str, position, forced| {
            let item = QueueItem {
                id: id.into(),
                position,
                finished: false,
                forced,
                slow: false,
                no_room: false,
            };
            (1, item)
        };
        let items = [
            item("c", 3, false),
            item("a", 1, false),
            item("b", 2, false),
        ];
        let run = |items: &[_], slots| {
            let mut ids: Vec<String> = Core::plan_own_slots(items, slots).into_iter().collect();
            ids.sort();
            ids.join("")
        };
        assert_eq!(run(&items, 2), "ab");
        assert_eq!(run(&items, 0), "abc");
        let forced = [item("c", 3, true), item("a", 1, false), item("b", 2, false)];
        assert_eq!(run(&forced, 1), "c");
    }
}
