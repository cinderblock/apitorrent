//! The programs the daemon runs when something happens to a torrent.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// `GET /programs`: which programs run, by full path; null where none does. For showing only:
/// the daemon's options (`--on-added`, `--on-finished`) set them, and nothing in the API can.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramsStatus {
    pub on_added: Option<String>,
    pub on_finished: Option<String>,
}
