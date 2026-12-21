//! The server's own log, as its admins see it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS, ToSchema,
)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// One line of the server's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogEntry {
    /// Increases by one per line; pass the last one seen as `after` to ask for more.
    #[ts(type = "number")]
    pub seq: u64,
    /// Unix time in milliseconds.
    #[ts(type = "number")]
    pub time: i64,
    pub level: LogLevel,
    /// The part of the program it came from, such as `apitorrent_engine::torrent`.
    pub target: String,
    /// The message and its fields, without secrets.
    pub message: String,
}

/// The newest lines of the server's log. They are kept in memory, so a restart starts afresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ServerLogPage {
    /// When the server started (Unix ms). When it changes, so did the numbering.
    #[ts(type = "number")]
    pub started: i64,
    /// Lines since then are missing: older ones made room for newer ones.
    pub incomplete: bool,
    /// Oldest first.
    pub entries: Vec<LogEntry>,
}
