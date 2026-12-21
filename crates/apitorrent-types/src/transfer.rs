//! What a space or the whole server transferred: all-time totals, and speeds over time.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::{IntoParams, ToSchema};

/// How far back a history goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum HistoryRange {
    /// 24 hours, every five minutes.
    Day,
    /// 7 days, every hour.
    Week,
    /// 30 days, every four hours.
    Month,
    /// 365 days, every day.
    Year,
    /// Since counting began, every day, or every few when that is long ago.
    All,
}

/// `GET /transfer`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TransferQuery {
    /// How far back.
    pub range: HistoryRange,
    /// The whole server's rather than the space's. Server admins only.
    #[serde(default)]
    pub server: bool,
    /// The IANA time zone whose days `year` and `all` go by; UTC without it.
    pub zone: Option<String>,
}

/// Everything transferred since counting began. Removing a torrent takes nothing from it, and
/// one that is imported brings nothing along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TransferTotals {
    #[ts(type = "number")]
    pub downloaded: u64,
    #[ts(type = "number")]
    pub uploaded: u64,
    /// When counting began (Unix ms).
    #[ts(type = "number")]
    pub since: i64,
    /// What the totals began with, and include: what the torrents that were here by then had
    /// downloaded, besides those that came from another client.
    #[ts(type = "number")]
    pub started_with_downloaded: u64,
    /// The same, uploaded.
    #[ts(type = "number")]
    pub started_with_uploaded: u64,
}

/// What was transferred over time. The lists are as long as each other: `downloaded[i]` bytes
/// came between `starts[i]` and `starts[i + 1]`, and the last ones until `until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TransferHistory {
    pub totals: TransferTotals,
    /// Where the range starts (Unix ms). `starts` begins later when counting did.
    #[ts(type = "number")]
    pub from: i64,
    /// Now (Unix ms).
    #[ts(type = "number")]
    pub until: i64,
    #[ts(type = "number[]")]
    pub starts: Vec<i64>,
    #[ts(type = "number[]")]
    pub downloaded: Vec<u64>,
    #[ts(type = "number[]")]
    pub uploaded: Vec<u64>,
}
