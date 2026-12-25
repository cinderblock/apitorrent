//! Files in the storage folders that no torrent uses.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// `GET /leftovers`: the last look for files no torrent uses, or the one under way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Leftovers {
    pub state: LeftoversState,
    /// When it ended (Unix milliseconds).
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
    /// Why it failed.
    pub error: Option<Text>,
    /// The folders it looked in.
    pub folders: Vec<String>,
    /// How many files it has looked at.
    #[ts(type = "number")]
    pub seen: u64,
    /// The files no torrent uses, by path. Only the biggest when there are very many.
    pub files: Vec<LeftoverFile>,
    /// How many there are, and their size, with those not in `files`.
    #[ts(type = "number")]
    pub found: u64,
    #[ts(type = "number")]
    pub found_bytes: u64,
    /// What it left out, and what it couldn't find out, one sentence each.
    pub notes: Vec<Text>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LeftoversState {
    /// Nobody has looked since the server started.
    #[default]
    None,
    Looking,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LeftoverFile {
    pub path: String,
    #[ts(type = "number")]
    pub bytes: u64,
    /// When it last changed (Unix milliseconds).
    #[ts(type = "number")]
    pub modified_at: i64,
}

/// `POST /leftovers/trash`: move some of them to the trash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrashLeftoversRequest {
    /// As `Leftovers.files` has them. Each is looked at again first, and one that changed, or
    /// that a torrent uses by now, stays.
    pub paths: Vec<String>,
}
