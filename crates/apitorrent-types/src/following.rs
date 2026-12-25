//! Going on importing: the torrents another client gets after an import.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::{ClientKind, ImportOptions, ImportSkip, PathMapping};

/// `POST /api/v1/import/following`: import the torrents a client on this machine gets from now
/// on, as they appear there. The same installation again changes the choices, and leaves out
/// what was left out before too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FollowRequest {
    pub client: ClientKind,
    /// The client's config directory on the machine running apitorrent.
    pub config_dir: String,
    /// As in an import.
    #[serde(default)]
    pub path_map: Vec<PathMapping>,
    /// What of each torrent comes over. The client's own settings aren't taken again.
    #[serde(default)]
    pub options: ImportOptions,
    /// Take each new torrent over: stop it there, then run it here if it ran there. Otherwise
    /// it waits, paused here, until it is taken over by hand.
    #[serde(default)]
    pub take_over: bool,
    /// Torrents the client has now that stay out, by info-hash. Whatever else it has that the
    /// space doesn't is imported too.
    #[serde(default)]
    pub leave_out: Vec<String>,
}

/// A client whose new torrents are imported as they appear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FollowedClient {
    #[ts(type = "number")]
    pub id: i64,
    pub client: ClientKind,
    pub config_dir: String,
    pub take_over: bool,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub since: i64,
    /// How many torrents came in this way.
    pub imported: u32,
    /// When the last one did, in Unix milliseconds.
    #[ts(type = "number | null")]
    pub last_import: Option<i64>,
    /// When its files were last read, in Unix milliseconds; null if not since the server
    /// started.
    #[ts(type = "number | null")]
    pub last_checked: Option<i64>,
    /// Why its new torrents can't be read now. It is tried again.
    pub problem: Option<Text>,
    /// New torrents that couldn't be imported or taken over yet, and why. They are tried again.
    pub waiting: Vec<ImportSkip>,
    /// What else couldn't be read at the last look, such as a torrent it was just saving.
    pub warnings: Vec<Text>,
}

/// `PUT /api/v1/import/following/{id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateFollowRequest {
    /// For the torrents that come in from now on.
    pub take_over: bool,
}
