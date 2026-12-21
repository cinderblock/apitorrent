//! The piece map: where each piece of a torrent stands.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::{IntoParams, ToSchema};

/// What changed in a torrent's piece map since the revision that was asked for, or all of it.
///
/// Each piece is one byte. The high two bits are its state: 0 missing, 1 downloading, 2 here,
/// 3 not wanted. The low six bits of a missing or downloading piece are how many of the
/// connected peers have it, not counting `seeds`; 63 stands for 63 or more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PieceMapUpdate {
    /// Pass it as `since` to ask for the next changes.
    #[ts(type = "number")]
    pub revision: u64,
    /// `runs` covers every piece, rather than the changed ones.
    pub whole: bool,
    /// How many pieces the torrent has.
    pub count: u32,
    /// Connected peers that have every piece.
    pub seeds: u32,
    /// The pieces in order, as runs of equal bytes, in base64: each run is its length (LEB128)
    /// and the byte. The byte 255 stands for pieces that didn't change.
    pub runs: String,
}

/// Which changes to a piece map are asked for (`GET /torrents/{id}/pieces`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PieceMapQuery {
    /// The revision the caller has. Without it, or when the server no longer knows it, the
    /// answer is the whole map.
    pub since: Option<u64>,
}
