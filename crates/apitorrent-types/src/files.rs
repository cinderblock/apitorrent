//! How a torrent's files download and where they go when complete: the file order,
//! sequential files, and moving completed files.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The order a torrent's files download in. A strong preference, not a rule: within a
/// priority, the first unfinished file's pieces are asked for first, but peers that don't
/// have them still supply later files. Explicit priorities come first.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", tag = "by")]
#[ts(export)]
pub enum FileOrder {
    /// No preference between files: rarest pieces first.
    #[default]
    Off,
    /// By path, numbers compared by value (`ep2` before `ep10`).
    Name,
    SmallestFirst,
    LargestFirst,
    /// As listed in the torrent.
    Torrent,
    /// This list of file indexes first, in this order, then the rest by name. Only for a
    /// torrent's own order; as a default it means no preference.
    Manual {
        files: Vec<u32>,
    },
}

/// When completed files move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MoveWhen {
    /// Each file as soon as it is complete, before the rest of the torrent.
    #[default]
    EachFile,
    /// Every file once the whole torrent is (Deluge's "move completed").
    WholeTorrent,
}

/// Files matching `pattern` go to `to` instead of the default destination.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MoveRule {
    /// A glob over the file's path inside the torrent, with `/` between folders: `*`
    /// within a name, `**` across folders, `?` one character, case ignored. Without a `/`
    /// it matches the file name alone, at any depth (`*.mkv`).
    pub pattern: String,
    /// Where matching files go. Empty keeps them where they are.
    pub to: String,
}

/// Moving completed files out of the save directory. A moved file keeps its path relative
/// to the save directory under its destination, and keeps seeding from there.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MoveCompleted {
    pub enabled: bool,
    /// Where files go that no rule sends elsewhere. Empty leaves them in place.
    pub to: String,
    pub when: MoveWhen,
    /// Checked in order; the first match decides.
    pub rules: Vec<MoveRule>,
}

impl MoveCompleted {
    /// Whether this moves anything at all.
    pub fn active(&self) -> bool {
        self.enabled && (!self.to.is_empty() || self.rules.iter().any(|r| !r.to.is_empty()))
    }
}

/// `PUT /torrents/{id}/file-order`: the torrent's own file order. `null` follows its
/// group's or the instance's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetFileOrderRequest {
    pub order: Option<FileOrder>,
}

/// `PUT /torrents/{id}/sequential`: download these files front to back, to read them while
/// they download. Files not listed keep their setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetSequentialRequest {
    pub files: Vec<SequentialFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SequentialFile {
    /// [`crate::TorrentFile::index`].
    pub index: u32,
    pub sequential: bool,
    /// The byte the reader needs next (a player's position). Downloading continues from
    /// there to the end, then from the start. 0 when omitted.
    #[ts(type = "number")]
    #[serde(default)]
    pub from: u64,
}

/// `PUT /torrents/{id}/first-last`: fetch each wanted file's first and last piece before
/// the rest of its priority, so files can be previewed (a player reads a container's header
/// and often its index at the end) before they complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetFirstLastRequest {
    pub on: bool,
}

/// `PUT /torrents/{id}/super-seed`: super-seeding (BEP 16), for the first seed of a new
/// torrent. Once complete, it shows each peer a piece or two at a time, the rarest it
/// lacks, and another once it has one, so fewer bytes leave this seed before the swarm
/// holds a full copy. It applies to peers that connect afterwards. Once others seed too,
/// it only slows things down: turn it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetSuperSeedRequest {
    pub on: bool,
}

/// What happens to files until they are complete. Both parts apply to torrents and downloads
/// from links added from then on: those already here, and those imported from another client,
/// stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct UnfinishedFiles {
    /// A folder on the server unfinished files are in; empty for none. Each torrent has its
    /// own folder in there. Its files go to their final place together, once every wanted
    /// one is complete, or on their own where move-when-complete sends them one by one.
    pub folder: String,
    /// Unfinished files' names end in `.part`.
    pub ending: bool,
}

/// How far a torrent is with reserving its files' space (see
/// [`crate::Settings::reserve_space`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Reservation {
    /// Under way. Nothing downloads until it is done.
    Reserving,
    /// Every file it downloads has its whole space.
    Reserved,
    /// The file system can't, so the files take space as they download.
    Unsupported,
}

/// Files new torrents leave out, however they arrive: from the dialog, a watch folder, a rule,
/// or a plugin. Torrents already here, and those imported from another client, keep theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SkipFiles {
    pub enabled: bool,
    /// File globs as in [`crate::automation::FileSelection`]: `*.nfo` matches names in any
    /// folder, and one with a `/` matches the whole path inside the torrent.
    pub patterns: Vec<String>,
}

/// The folder a new torrent's files share at the top. Where leaving it out, or adding one, would
/// put a file where something else is, the torrent keeps the layout it has itself (see
/// [`crate::TorrentDetail::top_folder_clash`]). Imported torrents keep theirs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TopFolder {
    /// As the torrent has it: a folder for several files, and none for a single one.
    #[default]
    AsIs,
    /// A single file gets one too, named after it.
    Always,
    /// The files go straight into the save folder. Folders inside the top one stay.
    Never,
}

/// `PUT /torrents/{id}/name`: show the torrent under another name. `null` (or nothing but
/// spaces) goes back to its own. Its files keep their names, and peers and trackers see no
/// difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetNameRequest {
    pub name: Option<String>,
}

/// `POST /torrents/{id}/rename`: rename a file or a folder of the torrent, on disk, while it
/// goes on seeding. Both are whole paths as in [`crate::TorrentFile::path`], so a file can
/// also go to another folder of the torrent's save path. Refused, with nothing changed,
/// when a name wouldn't work on every system or is taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RenamePathRequest {
    /// A file, or a folder above some.
    pub from: String,
    pub to: String,
}

/// `PUT /torrents/{id}/move-completed`: the torrent's own setting. `null` follows its
/// group's or the instance's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetMoveCompletedRequest {
    pub settings: Option<MoveCompleted>,
}
