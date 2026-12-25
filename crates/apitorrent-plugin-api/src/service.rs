//! What the HTTP server asks of the plugin host.

use apitorrent_text::{Text, text};
use apitorrent_types::plugins::{
    InstallPluginResponse, PluginBundle, PluginCaller, PluginInfo, PluginLogEntry, PluginRouteAuth,
    PluginSettings,
};

use apitorrent_types::spaces::SpaceId;

use crate::BoxFuture;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum PluginError {
    NotFound,
    InvalidRequest(Text),
    Conflict(Text),
    /// The plugin isn't running, so it can't answer.
    NotRunning(Text),
    /// The plugin has no route for this method and path.
    NoRoute,
    /// The plugin took too long to answer.
    Timeout,
    /// The route needs apitorrent's sign-in and the request had none.
    Unauthenticated,
    Internal(Text),
}

impl PluginError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotFound => text!("no such plugin"),
            Self::InvalidRequest(why) => why.clone(),
            Self::Conflict(why) => why.clone(),
            Self::NotRunning(why) => why.clone(),
            Self::NoRoute => text!("the plugin has no such route"),
            Self::Timeout => text!("the plugin did not answer in time"),
            Self::Unauthenticated => text!("sign in first"),
            Self::Internal(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(PluginError);

impl PluginError {
    /// A stable code for API clients.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Conflict(_) => "conflict",
            Self::NotRunning(_) => "plugin_not_running",
            Self::NoRoute => "no_route",
            Self::Timeout => "plugin_timeout",
            Self::Unauthenticated => "unauthenticated",
            Self::Internal(_) => "internal",
        }
    }
}

/// A request to one of a plugin's routes. The server strips credentials (`Cookie`,
/// `Authorization`) before a plugin sees the headers.
#[derive(Debug, Clone)]
pub struct PluginHttpRequest {
    pub method: String,
    /// Relative to `/api/v1/plugins/<id>`, starting with `/`.
    pub path: String,
    /// The query string, without `?`.
    pub query: Option<String>,
    /// The URL the client used, for building links (`https://host/api/v1/plugins/<id>/…`).
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Who called, if the request signed in to apitorrent. Always set on routes apitorrent
    /// authenticates; on routes the plugin authenticates (see [`PluginRouteAuth`]) it is
    /// `None` for clients that only hold the plugin's own credentials.
    pub caller: Option<PluginCaller>,
    /// The space the request is in. A space-aware plugin's instance there answers it.
    pub space: apitorrent_types::spaces::SpaceId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What one running plugin instance holds in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceMemory {
    /// The plugin's id.
    pub plugin: String,
    /// Its display name.
    pub name: String,
    /// The space of a space-aware plugin's instance; `None` for a plugin's one instance.
    pub space: Option<SpaceId>,
    /// Bytes its JavaScript engine holds outside Rust's allocator: the JavaScript heap and
    /// the engine's own allocations.
    pub engine: u64,
    /// Bytes it holds through Rust's allocator: its `ArrayBuffer`s and kept log entries.
    pub rust: u64,
}

/// What an instance of a plugin keeps.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginData {
    /// Of a space-aware plugin. The default one is also that of a plugin's only instance.
    pub space: SpaceId,
    /// Its key-value data. Each value is JSON.
    pub entries: Vec<(String, String)>,
    /// When its scheduled jobs ran last (Unix milliseconds).
    #[serde(default)]
    pub jobs: Vec<(String, i64)>,
}

/// It may hold secrets.
impl std::fmt::Debug for PluginData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginData")
            .field("space", &self.space)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// What a backup has of a plugin.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBackup {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    /// The settings as they are stored, with secrets. Null: left out.
    #[serde(default)]
    pub settings: serde_json::Value,
    /// Those of a space-aware plugin's instances in other spaces than the default one.
    #[serde(default)]
    pub spaces: Vec<(SpaceId, serde_json::Value)>,
    /// What installs it.
    #[serde(default)]
    pub bundle: Option<PluginBundle>,
    #[serde(default)]
    pub data: Vec<PluginData>,
}

impl std::fmt::Debug for PluginBackup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginBackup")
            .field("id", &self.id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Plugin management and routing, as the HTTP server uses it.
pub trait PluginService: Send + Sync + 'static {
    fn list(&self) -> Vec<PluginInfo>;
    /// What each running instance holds in memory.
    fn memory(&self) -> Vec<InstanceMemory>;
    fn get(&self, id: &str) -> Result<PluginInfo, PluginError>;
    /// The plugins with their code, settings, and data, for a backup. Of one with two versions,
    /// the approved one.
    fn backup(&self) -> Result<Vec<PluginBackup>, PluginError>;
    /// Give an instance what it kept when a backup was made. `Ok(false)` if it keeps something
    /// already: nothing changes.
    fn restore_data(&self, id: String, data: PluginData) -> BoxFuture<Result<bool, PluginError>>;
    /// Install a new plugin, or a new version of an installed one. A new plugin, or a
    /// version that asks for more than was granted, waits for [`Self::approve`].
    fn install(
        &self,
        bundle: PluginBundle,
    ) -> BoxFuture<Result<InstallPluginResponse, PluginError>>;
    /// Grant the pending version's capabilities and make it the active version. `version`
    /// must name the pending version, so an admin approves what they looked at.
    fn approve(&self, id: String, version: String) -> BoxFuture<Result<PluginInfo, PluginError>>;
    fn set_enabled(&self, id: String, enabled: bool) -> BoxFuture<Result<PluginInfo, PluginError>>;
    /// Stop the plugin and delete its code, settings and data.
    fn uninstall(&self, id: String) -> BoxFuture<Result<(), PluginError>>;
    /// Log entries after `after` (all retained entries when `None`), oldest first.
    /// Log entries of the plugin's instance in `space` (its only one, for a plugin that
    /// isn't space-aware).
    fn logs(
        &self,
        id: &str,
        space: SpaceId,
        after: Option<u64>,
    ) -> Result<Vec<PluginLogEntry>, PluginError>;
    /// Settings of the plugin's instance in `space` (see [`Self::logs`]).
    fn settings(&self, id: &str, space: SpaceId) -> Result<PluginSettings, PluginError>;
    fn set_settings(
        &self,
        id: String,
        space: SpaceId,
        values: serde_json::Value,
    ) -> BoxFuture<Result<PluginSettings, PluginError>>;
    /// Whether the plugin runs an instance per space (its manifest says `spaceAware`).
    fn space_aware(&self, id: &str) -> bool {
        let _ = id;
        false
    }
    /// Whether its settings can open the server's own network to it (its manifest has
    /// `localNetworkFromSettings`), so that only server admins may change them.
    fn reaches_local_network(&self, id: &str) -> bool {
        let _ = id;
        false
    }
    /// Spaces were created or deleted: start and stop space-aware plugins' instances.
    fn spaces_changed(&self) -> BoxFuture<()> {
        Box::pin(async {})
    }
    /// How the route that serves `method` and `path` (relative to the plugin's prefix)
    /// authenticates, or `None` when the running plugin declares no such route. The server
    /// asks before authenticating a request to a plugin route.
    fn route_auth(&self, id: &str, method: &str, path: &str) -> Option<PluginRouteAuth>;
    /// Hand a request to the plugin's route handler.
    fn http(
        &self,
        id: String,
        req: PluginHttpRequest,
    ) -> BoxFuture<Result<PluginHttpResponse, PluginError>>;
    /// Stop every plugin, giving each a moment to run its `stop` hook.
    fn shutdown(&self) -> BoxFuture<()>;
}
