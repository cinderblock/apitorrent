//! Saved filters: what the torrent list was narrowed to, under a name. They belong to one user
//! in one space, and the server keeps them, so they follow the person between devices.

use apitorrent_text::{Text, text};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The most characters a saved filter's name may have.
pub const MAX_NAME: usize = 100;
/// The most saved filters one user may have in one space.
pub const MAX_SAVED: usize = 200;
/// The most values one list may have, and the most characters each may have.
const MAX_VALUES: usize = 200;
const MAX_VALUE: usize = 1000;

/// A status to filter by: a [`TorrentState`](crate::TorrentState), or `active`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum FilterStatus {
    /// Downloading or uploading something at the moment, whatever its state.
    Active,
    Metadata,
    Checking,
    Downloading,
    Seeding,
    Paused,
    Queued,
    Error,
    Moving,
}

/// Which torrents to show: those for which everything given here is so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct TorrentFilters {
    pub status: Option<FilterStatus>,
    pub exclude_statuses: Vec<FilterStatus>,
    pub label: Option<String>,
    pub exclude_labels: Vec<String>,
    /// All of them.
    pub tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub group: Option<String>,
    pub exclude_groups: Vec<String>,
    pub tracker: Option<String>,
    pub exclude_trackers: Vec<String>,
    /// What the search box says, `-word` included.
    pub search: String,
}

impl TorrentFilters {
    /// What is wrong with them, if anything is.
    pub fn check(&self) -> Result<(), Text> {
        if *self == Self::default() {
            return Err(text!("there are no filters to save"));
        }
        let lists = [
            &self.exclude_labels,
            &self.tags,
            &self.exclude_tags,
            &self.exclude_groups,
            &self.exclude_trackers,
        ];
        if self.exclude_statuses.len() > MAX_VALUES || lists.iter().any(|l| l.len() > MAX_VALUES) {
            return Err(text!("at most {most} values each", most = MAX_VALUES));
        }
        let single = [&self.label, &self.group, &self.tracker];
        let mut all = lists
            .into_iter()
            .flatten()
            .chain(single.into_iter().flatten())
            .chain([&self.search]);
        if all.any(|v| v.chars().count() > MAX_VALUE) {
            return Err(text!("at most {most} characters each", most = MAX_VALUE));
        }
        Ok(())
    }
}

/// Filters saved under a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SavedFilter {
    #[ts(type = "number")]
    pub id: i64,
    /// Unique among the user's in the space.
    pub name: String,
    pub filters: TorrentFilters,
}

/// Save filters under a name, or change saved ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SaveFilterRequest {
    pub name: String,
    pub filters: TorrentFilters,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TorrentState;

    #[test]
    fn json_shape() {
        let f = TorrentFilters {
            status: Some(FilterStatus::Seeding),
            exclude_statuses: vec![FilterStatus::Active],
            ..Default::default()
        };
        let json = serde_json::to_value(&f).unwrap();
        assert_eq!(json["status"], "seeding");
        assert_eq!(json["excludeStatuses"], serde_json::json!(["active"]));
        assert_eq!(serde_json::from_value::<TorrentFilters>(json).unwrap(), f);
        let little: TorrentFilters = serde_json::from_str(r#"{"label":"tv"}"#).unwrap();
        assert_eq!(little.label.as_deref(), Some("tv"));
        assert!(little.check().is_ok());
        assert!(serde_json::from_str::<TorrentFilters>(r#"{"status":"asleep"}"#).is_err());
    }

    #[test]
    fn every_state_can_be_filtered_by() {
        for s in [
            TorrentState::Metadata,
            TorrentState::Checking,
            TorrentState::Downloading,
            TorrentState::Seeding,
            TorrentState::Paused,
            TorrentState::Queued,
            TorrentState::Error,
            TorrentState::Moving,
        ] {
            let name = serde_json::to_value(s).unwrap();
            let status: FilterStatus = serde_json::from_value(name.clone()).unwrap();
            assert_eq!(serde_json::to_value(status).unwrap(), name);
        }
    }

    #[test]
    fn too_much_or_nothing_is_refused() {
        assert!(TorrentFilters::default().check().is_err());
        let long = TorrentFilters {
            search: "x".repeat(MAX_VALUE + 1),
            ..Default::default()
        };
        assert!(long.check().is_err());
        let many = TorrentFilters {
            tags: vec!["a".into(); MAX_VALUES + 1],
            ..Default::default()
        };
        assert!(many.check().is_err());
    }
}
