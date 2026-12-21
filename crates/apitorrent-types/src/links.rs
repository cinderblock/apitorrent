//! Links to one file of a torrent, for programs that can't sign in, such as video players.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::SpaceId;

/// How long a link works when the request doesn't say.
pub const DEFAULT_HOURS: u32 = 24;
/// The longest a link may work.
pub const MAX_HOURS: u32 = 30 * 24;
/// The most working links one user may have.
pub const MAX_LINKS: usize = 500;

/// Make a link to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateLinkRequest {
    /// The torrent's id.
    pub torrent: String,
    /// The file's number in the torrent, as in `TorrentFile.index`.
    pub file: u32,
    /// How long it works, up to 720. 24 when it is left out.
    #[serde(default)]
    pub hours: Option<u32>,
}

/// A link that still works. The link itself is only shown when it is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileLink {
    pub id: String,
    #[ts(type = "number")]
    pub space: SpaceId,
    /// The torrent's id.
    pub torrent: String,
    /// The file's number in the torrent.
    pub file: u32,
    /// The file's name when the link was made.
    pub name: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub expires_at: i64,
}

/// A link that was just made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreatedLink {
    /// Where the file is, at the address this request came to. Whoever has it can download the
    /// file until it expires or is revoked.
    pub url: String,
    /// The same without the address: its path below the server's.
    pub path: String,
    pub link: FileLink,
}
