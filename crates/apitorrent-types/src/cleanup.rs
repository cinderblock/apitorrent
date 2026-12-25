//! Clean-up rules: which of the torrents here, and what to do with them. A
//! [`RuleSpec`](crate::automation::RuleSpec) with a [`CleanupSpec`] looks at torrents instead of
//! release candidates.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::TorrentId;

/// What a clean-up rule does, and to which torrents. It acts on a torrent once: again only
/// after the torrent has stopped matching, or after the rule was changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CleanupSpec {
    pub when: CleanupWhen,
    pub action: CleanupAction,
    /// Which matching torrents go first. That matters with [`CleanupWhen::free_below`], which
    /// stops once there is enough room.
    #[serde(default)]
    pub first: CleanupOrder,
}

/// Which torrents: those for which everything given here is so. At least one condition is
/// needed besides `without_tags` and `unfinished`, which only narrow or widen the others.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct CleanupWhen {
    /// It has uploaded at least this many times what it downloaded (or its size, when it
    /// downloaded nothing).
    pub ratio: Option<f64>,
    /// It has seeded this long.
    pub seed_minutes: Option<u32>,
    /// It has seeded this long since it last uploaded anything.
    pub idle_minutes: Option<u32>,
    /// It was added this long ago.
    pub age_minutes: Option<u32>,
    /// It has any of these trackers: host names, which also cover the hosts below them.
    pub trackers: Vec<String>,
    /// It has one of these labels. An empty one means no label.
    pub labels: Vec<String>,
    /// It has any of these tags.
    pub tags: Vec<String>,
    /// It has none of these tags.
    pub without_tags: Vec<String>,
    /// It is at least this big, in bytes.
    #[ts(type = "number | null")]
    pub min_size: Option<u64>,
    /// It is at most this big, in bytes.
    #[ts(type = "number | null")]
    pub max_size: Option<u64>,
    /// The drive its files are on has less than this free, in bytes. What the trash there
    /// holds counts as free.
    #[ts(type = "number | null")]
    pub free_below: Option<u64>,
    /// Its trackers have said for this long that they don't know it. 0 believes them at once.
    pub unregistered_minutes: Option<u32>,
    /// Torrents that aren't finished count too.
    pub unfinished: bool,
}

/// What a clean-up rule does with a torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum CleanupAction {
    /// Pause it.
    Stop,
    /// Give it this label, or none.
    Label { label: Option<String> },
    /// Put these tags on it, next to those it has.
    Tag { tags: Vec<String> },
    /// Remove it and keep its files.
    Remove,
    /// Remove it, and move its files to the trash. Never deletes them for good.
    RemoveWithFiles,
}

/// Which matching torrents go first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CleanupOrder {
    /// The one added first.
    #[default]
    Oldest,
    /// The one that has gone longest without an upload.
    Idlest,
    /// The one with the highest ratio.
    Ratio,
    Largest,
}

/// Something that made a torrent match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum CleanupReason {
    Ratio {
        ratio: f64,
    },
    Seeded {
        minutes: u32,
    },
    Idle {
        minutes: u32,
    },
    Age {
        minutes: u32,
    },
    Tracker {
        host: String,
    },
    /// `None`: it has no label.
    Label {
        label: Option<String>,
    },
    Tag {
        tag: String,
    },
    Size {
        #[ts(type = "number")]
        bytes: u64,
    },
    /// What the drive has free, and what the trash on it holds.
    FreeSpace {
        #[ts(type = "number")]
        free: u64,
        #[ts(type = "number")]
        trash: u64,
    },
    /// What the tracker said, and for how long.
    Unregistered {
        host: String,
        message: String,
        minutes: u32,
    },
}

/// Why a rule leaves a torrent alone that matches as far as can be told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum CleanupHold {
    /// Its files are being checked or moved, or its file list isn't here yet.
    Busy,
    /// It has an error, so its files may not be what they seem.
    Error,
    /// Another client still has it, and may use its files.
    OtherClient { client: String },
    /// When it was added isn't known.
    AgeUnknown,
    /// It isn't running, so its trackers aren't being asked.
    NotRunning,
    /// One tracker doesn't know it, but this one didn't answer.
    TrackerSilent { host: String },
    /// Its trackers have said so for only this long.
    TrackerRecent { minutes: u32, of: u32 },
    /// The free space on its drive can't be told.
    FreeSpaceUnknown { error: Text },
    /// Files go to the system's own trash, and what that holds can't be told.
    SystemTrash,
    /// Removing its files would free nothing: they have other names on the drive, or another
    /// torrent uses them.
    FreesNothing,
    /// Those before it free enough.
    EnoughRoom,
    /// The rule has acted on it already.
    Done,
    /// Acting on it failed a moment ago; the rule tries again in a few minutes.
    Failed { error: Text },
}

/// One torrent in a dry run of a clean-up rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CleanupEntry {
    pub torrent_id: TorrentId,
    pub name: String,
    #[ts(type = "number")]
    pub size: u64,
    /// The conditions it meets.
    pub reasons: Vec<CleanupReason>,
    /// Why the rule would leave it alone now; `None`: it would act.
    pub hold: Option<CleanupHold>,
}

/// Something a clean-up rule did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CleanupLogEntry {
    pub torrent_id: TorrentId,
    pub name: String,
    #[ts(type = "number")]
    pub at: i64,
    pub action: CleanupAction,
    pub reasons: Vec<CleanupReason>,
    /// Why it couldn't; the torrent is as it was, and the rule tries again later.
    pub error: Option<Text>,
}
