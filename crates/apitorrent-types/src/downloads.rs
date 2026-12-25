//! Downloads that aren't torrents: files from links, and posts from Usenet.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::AddSource;
use crate::search::SearchPick;
use crate::spaces::SpaceId;
use crate::tags::TagEdit;

/// What a download is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DownloadState {
    Downloading,
    /// Something failed that may pass by itself: it tries again later. `message` says what.
    Retrying,
    /// All of a Usenet post that can be had is here. Its files are being checked, and repaired
    /// if they need it.
    Checking,
    /// The archives of a Usenet post are being unpacked.
    Unpacking,
    /// Waiting for its turn in the queue.
    Queued,
    Paused,
    Complete,
    /// Stopped until someone does something. `problem` and `message` say why.
    Error,
}

/// Where a download comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DownloadKind {
    /// A file from a link.
    #[default]
    Link,
    /// The files an NZB file lists, from the news servers.
    Usenet,
}

/// Why a download stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DownloadProblem {
    /// The server wants credentials, or refuses the ones it got.
    NeedsLogin,
    /// The link leads to a web page, often one for signing in.
    WebPage,
    /// The server doesn't give the file.
    Refused,
    /// The file doesn't have the checksum it should have.
    Checksum,
    /// No news server works, or lets apitorrent in.
    NewsServer,
    /// The news servers don't have all of it.
    Incomplete,
    /// The archives in it need a password that isn't known.
    NeedsPassword,
    /// The archives in it can't be unpacked.
    CantUnpack,
    /// The file couldn't be written.
    Disk,
}

/// A download, as lists show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DownloadSummary {
    pub id: String,
    #[ts(type = "number")]
    pub space: SpaceId,
    #[serde(default)]
    pub kind: DownloadKind,
    /// The name of the file, or of the folder a Usenet post gets.
    pub name: String,
    /// The server it comes from, empty for a Usenet post. The link itself may hold a secret: only those who may change
    /// the download can ask for it.
    pub host: String,
    pub state: DownloadState,
    pub problem: Option<DownloadProblem>,
    /// Why it stopped, waits to try again, or last began again from the start.
    pub message: Option<Text>,
    /// The file's size, once the server said it.
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    /// Bytes of the file that are here.
    #[ts(type = "number")]
    pub done: u64,
    /// How much of the checking or unpacking is done, from 0 to 1.
    pub step_done: Option<f64>,
    #[ts(type = "number")]
    pub download_rate: u64,
    /// The folder it goes to.
    pub save_path: String,
    pub label: Option<String>,
    pub tags: Vec<String>,
    pub queue_position: u32,
    /// The queue always lets it run.
    pub forced: bool,
    /// Its own limit, in bytes per second. 0 is none.
    #[ts(type = "number")]
    pub rate_limit: u64,
    /// In ms since the Unix epoch.
    #[ts(type = "number")]
    pub added_at: i64,
    #[ts(type = "number | null")]
    pub completed_at: Option<i64>,
}

/// How to sign in to a server. It is never given back.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum ServerLogin {
    /// A user name and a password (HTTP Basic).
    Basic { username: String, password: String },
    /// `Authorization: Bearer …`.
    Bearer { token: String },
    /// A header of any name, such as `X-Api-Key`.
    Header { name: String, value: String },
    /// A `Cookie` header, as a signed-in browser sends it.
    Cookies { value: String },
}

/// Secrets stay out of logs.
impl std::fmt::Debug for ServerLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerLogin({:?})", self.kind())
    }
}

impl ServerLogin {
    pub fn kind(&self) -> LoginKind {
        match self {
            Self::Basic { .. } => LoginKind::Basic,
            Self::Bearer { .. } => LoginKind::Bearer,
            Self::Header { .. } => LoginKind::Header,
            Self::Cookies { .. } => LoginKind::Cookies,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LoginKind {
    Basic,
    Bearer,
    Header,
    Cookies,
}

/// A server with saved credentials, without them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SavedLogin {
    /// Scheme, host, and port: `https://files.example`. They are sent nowhere else.
    pub server: String,
    pub kind: LoginKind,
    #[ts(type = "number")]
    pub saved_at: i64,
}

/// Credentials to save for a server, in place of those it had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SaveLoginRequest {
    /// The server, or any URL there.
    pub server: String,
    pub login: ServerLogin,
}

/// How downloads that aren't torrents share the queue and the speed limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct DownloadSettings {
    /// Run this many at once, whatever the torrents do. `None`: they wait in one queue with
    /// the torrents, for the same slots. 0 is no limit.
    pub own_slots: Option<u32>,
    /// All of them together, in bytes per second, below the limits for everything. 0 is no
    /// limit of their own.
    #[ts(type = "number")]
    pub download_rate: u64,
}

/// `POST /downloads`: download what a link leads to.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AddDownloadRequest {
    /// A link to a file, a `.torrent` file, an `.nzb` file, or a magnet link. It may have a
    /// user name and a password in it. Empty with `nzb`.
    #[serde(skip_serializing_if = "String::is_empty")]
    #[ts(as = "Option<String>", optional)]
    pub url: String,
    /// An `.nzb` file, in base64, instead of a link: download what it lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub nzb: Option<String>,
    /// The password of the archives in a Usenet post. Tried after the one in the NZB file, and
    /// before those in the settings. Forgotten when the download is done.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub password: Option<String>,
    /// Another name for the file than the server gives it, or for the folder of a Usenet post.
    /// A torrent keeps its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Defaults to the space's download folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub save_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub paused: bool,
    /// Download it even if it is a web page. Otherwise that is refused with `web_page`: it is
    /// often a page for signing in, where the file should be.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub web_page: bool,
    /// The SHA-1, SHA-256, or SHA-512 the file has to have, in hex.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checksum: Option<String>,
    /// For the link's server. Without it, those saved for the server are used.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub login: Option<ServerLogin>,
    /// Save the credentials for the space's other downloads from the server, if they work.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub save_login: bool,
}

/// What a link led to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum AddDownloadResponse {
    /// A file or a Usenet post, which is a download now.
    Download { id: String },
    /// A torrent, which was added as any other.
    Torrent { id: String },
}

/// `POST /downloads/{id}/resume`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ResumeDownloadRequest {
    /// Run it whatever the queue says.
    pub force: bool,
}

/// `PUT /downloads/{id}/login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DownloadLoginRequest {
    pub login: ServerLogin,
    /// Save them for the space's other downloads from the server, too.
    #[serde(default)]
    pub save: bool,
}

/// Secrets stay out of logs: the link may be one, too.
impl std::fmt::Debug for AddDownloadRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddDownloadRequest")
            .field("name", &self.name)
            .field("save_path", &self.save_path)
            .finish_non_exhaustive()
    }
}

/// `PUT /downloads/{id}/password`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DownloadPasswordRequest {
    /// The password of the archives in a Usenet post. It is never given back.
    pub password: String,
}

/// Secrets stay out of logs.
impl std::fmt::Debug for DownloadPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadPasswordRequest")
            .finish_non_exhaustive()
    }
}

/// `PATCH /downloads/{id}`: what isn't given stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct EditDownloadRequest {
    /// Empty for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tags: Option<TagEdit>,
    /// In bytes per second. 0 is no limit of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(type = "number", optional)]
    pub rate_limit: Option<u64>,
}

/// `GET /downloads/{id}/link`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DownloadLink {
    pub url: String,
}

/// `POST /downloads/inspect`: what does a link or a search result lead to, or what does an NZB file
/// list?
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct InspectLinkRequest {
    /// Empty with `nzb` or `result`.
    #[serde(skip_serializing_if = "String::is_empty")]
    #[ts(as = "Option<String>", optional)]
    pub url: String,
    /// For the link's server. Without it, those saved for the server are used.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub login: Option<ServerLogin>,
    /// An `.nzb` file, in base64, instead of a link.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub nzb: Option<String>,
    /// What the `.nzb` file is called: often the best name for what it lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file: Option<String>,
    /// A search result, instead of either. The server knows its link.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result: Option<SearchPick>,
}

/// What a link leads to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum LinkPreview {
    /// A torrent. Look into it, and add it, with `source`.
    Torrent { source: AddSource },
    /// A file. Added within two minutes, with the same credentials, its server isn't asked
    /// again.
    #[serde(rename_all = "camelCase")]
    File {
        name: String,
        #[ts(type = "number | null")]
        size: Option<u64>,
        /// It is a web page, which is only downloaded with `webPage`.
        web_page: bool,
    },
    /// An NZB file. Add what it lists with the same link, or with `nzb`.
    Usenet {
        name: String,
        /// How many files it lists, those for repairs left out.
        files: usize,
        /// About how large they are together.
        #[ts(type = "number")]
        size: u64,
        /// The NZB file that a link or a search result led to, in base64. `null` for one that was
        /// sent.
        nzb: Option<String>,
    },
}
