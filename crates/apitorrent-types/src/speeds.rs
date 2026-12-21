//! Alternative speed limits: a second pair of server-wide limits, with a switch and a weekly
//! schedule. `Settings.altSpeeds` holds the limits and the schedule, `PUT /alt-speeds` is the
//! switch, and `SessionStats.altSpeeds` says which limits are in force.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The alternative limits, and when they replace the usual ones. Limits of spaces, groups
/// and torrents apply either way.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AltSpeeds {
    /// Bytes per second; 0 means unlimited.
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    pub schedule: SpeedSchedule,
}

/// The times of the week the alternative limits are on, in the server's time zone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SpeedSchedule {
    pub enabled: bool,
    /// They may overlap.
    pub periods: Vec<SpeedPeriod>,
}

/// A part of the day, on some days of the week.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpeedPeriod {
    /// The days it starts on.
    pub days: Vec<Weekday>,
    /// Minutes after midnight, 0 to 1439.
    pub start: u16,
    /// Minutes after midnight, 0 to 1439. At or before `start`, it ends the next day: equal
    /// times are a full 24 hours.
    pub end: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

/// Which limits are in force, and until when.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools)] // independent facts about one switch
pub struct AltSpeedsStatus {
    /// The alternative limits are in force.
    pub on: bool,
    /// Whether the alternative limits differ from the usual ones, so switching does
    /// something.
    pub differs: bool,
    /// The alternative limits, in bytes per second; 0 means unlimited.
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    /// The schedule is on.
    pub scheduled: bool,
    /// The switch was used, and holds against the schedule until the schedule's next change.
    pub held: bool,
    /// When the schedule next turns them on or off (Unix milliseconds); null without a
    /// schedule, or when it never changes.
    #[ts(type = "number | null")]
    pub next_change_at: Option<i64>,
    /// The server's time zone, which the schedule follows: an IANA name such as
    /// `America/Los_Angeles`. `UTC` when the server has none set.
    pub time_zone: String,
    /// That zone's offset from UTC now, in minutes (east is positive).
    pub utc_offset_minutes: i32,
}

/// `PUT /alt-speeds`: turn the alternative limits on or off. With a schedule, it holds until
/// the schedule's next change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AltSpeedsRequest {
    pub on: bool,
}
