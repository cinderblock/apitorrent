//! Watch folders: folders on the server whose `.torrent`, `.magnet`, and `.nzb` files are added.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::{DEFAULT_SPACE, SpaceId};
use crate::{AddSource, AddTorrentRequest, SeedLimits, TorrentLimits, UnwantedPolicy, files};

/// A folder on the server that is looked through every few seconds. The folders in it aren't.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WatchFolder {
    /// Its full path on the server. Two watch folders can't have the same one.
    pub path: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// The space its torrents go to.
    #[serde(default = "default_space")]
    #[ts(type = "number")]
    pub space: SpaceId,
    /// How its torrents are added.
    #[serde(default)]
    pub options: AddOptions,
    #[serde(default)]
    pub after: AfterAdding,
}

fn enabled() -> bool {
    true
}

fn default_space() -> SpaceId {
    DEFAULT_SPACE
}

/// What becomes of a file in a watch folder once its torrent is here. One that isn't a
/// torrent is renamed to end in `.failed`, whatever this says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AfterAdding {
    /// Renamed to end in `.added`.
    #[default]
    Rename,
    Delete,
    /// Left as it is. The server remembers it, and adds it again only if it changes.
    Leave,
}

/// An [`AddTorrentRequest`] for torrents that aren't known yet: without its source, and
/// without priorities for its files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent add-time flags")]
pub struct AddOptions {
    /// `None`: the folder the label's rule names, or the space's download folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub save_path: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tags: Vec<String>,
    /// `false`: [`crate::Settings::skip_files`] doesn't apply.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skip_files: Option<bool>,
    /// `None`: as [`crate::Settings::top_folder`] says.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_folder: Option<files::TopFolder>,
    #[ts(as = "Option<UnwantedPolicy>", optional)]
    pub unwanted_policy: UnwantedPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limits: Option<TorrentLimits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seed_limits: Option<SeedLimits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_order: Option<files::FileOrder>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub sequential: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub first_last: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub super_seed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub move_completed: Option<files::MoveCompleted>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unpack: Option<crate::unpack::Unpack>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub queue_top: bool,
    /// `None`: as its trackers suggest (see [`AddTorrentRequest::network`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub network: Option<crate::i2p::TorrentNetwork>,
}

impl AddOptions {
    /// The request that adds `source` this way.
    #[must_use]
    pub fn request(self, source: AddSource) -> AddTorrentRequest {
        // Every field is named, so an option added to the request isn't forgotten here.
        let Self {
            save_path,
            paused,
            label,
            tags,
            skip_files,
            top_folder,
            unwanted_policy,
            limits,
            seed_limits,
            file_order,
            sequential,
            first_last,
            super_seed,
            move_completed,
            unpack,
            queue_top,
            network,
        } = self;
        AddTorrentRequest {
            source,
            save_path,
            paused,
            label,
            tags,
            file_priorities: None,
            skip_files,
            top_folder,
            unwanted_policy,
            limits,
            seed_limits,
            file_order,
            sequential,
            first_last,
            super_seed,
            move_completed,
            unpack,
            queue_top,
            certificate: None,
            network,
        }
    }
}

/// `GET /watch-folders`: how a watch folder that is on is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WatchFolderStatus {
    /// [`WatchFolder::path`].
    pub path: String,
    /// When it was last looked through (Unix milliseconds); null before the first time.
    #[ts(type = "number | null")]
    pub checked_at: Option<i64>,
    /// Why it can't be looked through.
    pub problem: Option<Text>,
    /// The files handled since the server started and those waiting, newest first: the last
    /// few.
    pub files: Vec<WatchedFile>,
}

/// A file in a watch folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WatchedFile {
    pub name: String,
    pub state: WatchedState,
    /// What went wrong, if anything did.
    pub message: Option<Text>,
    /// Since when (Unix milliseconds).
    #[ts(type = "number")]
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum WatchedState {
    Added,
    /// Its torrent was here already.
    AlreadyHere,
    /// It isn't a torrent.
    Failed,
    /// It couldn't be added for now, and is tried again.
    Retrying,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_the_request_without_its_source() {
        let all = serde_json::json!({
            "savePath": "/data/tv",
            "paused": true,
            "label": "tv",
            "tags": ["hd"],
            "skipFiles": false,
            "topFolder": "never",
            "unwantedPolicy": "delete",
            "limits": { "downloadRate": 1024, "uploadRate": 0, "maxConnections": 5, "uploadSlots": 2 },
            "seedLimits": { "ratio": 2.0, "seedMinutes": 60, "idleMinutes": 0, "action": "pause" },
            "fileOrder": { "by": "name" },
            "sequential": true,
            "firstLast": true,
            "superSeed": true,
            "moveCompleted": { "enabled": true, "to": "/done", "when": "eachFile", "rules": [] },
            "unpack": { "enabled": true, "to": "/unpacked" },
            "queueTop": true,
        });
        let options: AddOptions = serde_json::from_value(all.clone()).unwrap();
        assert_eq!(serde_json::to_value(&options).unwrap(), all);

        let source = AddSource::Magnet {
            uri: "magnet:?".into(),
        };
        let mut request = serde_json::to_value(options.request(source.clone())).unwrap();
        let fields = request.as_object_mut().unwrap();
        fields.remove("source");
        fields.remove("filePriorities");
        assert_eq!(request, all);

        assert_eq!(
            AddOptions::default().request(source.clone()),
            AddTorrentRequest::new(source)
        );
    }

    #[test]
    fn a_path_is_enough() {
        let f: WatchFolder = serde_json::from_str(r#"{ "path": "/watch" }"#).unwrap();
        assert!(f.enabled);
        assert_eq!((f.space, f.after), (DEFAULT_SPACE, AfterAdding::Rename));
        assert_eq!(f.options, AddOptions::default());
    }
}
