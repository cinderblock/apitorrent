//! Spaces: named partitions of one daemon, each with its own storage, limits, labels,
//! automation and members. Every torrent, rule and API token belongs to one.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// A space's id. The `default` space, which holds everything from before spaces, is 1.
pub type SpaceId = i64;

/// The space that holds everything created before spaces existed.
pub const DEFAULT_SPACE: SpaceId = 1;

/// [`DEFAULT_SPACE`], for `serde(default)`.
pub fn default_space() -> SpaceId {
    DEFAULT_SPACE
}

/// The slug of [`DEFAULT_SPACE`].
pub const DEFAULT_SLUG: &str = "default";

/// Named badge colors accepted in [`SpaceSettings::color`] and [`PatchSpaceRequest::color`].
/// Order matches `.space-tone-0` through `.space-tone-7` in the web UI.
pub const SPACE_COLORS: &[&str] = &[
    "slate", "blue", "green", "violet", "amber", "cyan", "rose", "indigo",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Space {
    #[ts(type = "number")]
    pub id: SpaceId,
    /// Used in URLs (`/s/<slug>/`): lowercase letters, digits and dashes.
    pub slug: String,
    pub name: String,
    pub description: String,
    pub settings: SpaceSettings,
}

/// A space's storage and limits. Zero means "no limit of its own" (the instance's still
/// apply).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SpaceSettings {
    /// Absolute directories this space may save into. Empty: anywhere (the `default`
    /// space's setting after the upgrade, so nothing changes for it).
    pub storage_roots: Vec<String>,
    /// Where new torrents go when the request names no folder. `None`: the instance's
    /// download directory for `default`; otherwise the first storage root, or a folder
    /// named after the space in the instance's download directory.
    pub download_dir: Option<String>,
    /// Folders by label: a torrent added with the label and no folder goes there.
    pub folder_rules: Vec<FolderRule>,
    /// Where its torrents' files move once complete, for those whose label's group and
    /// themselves say nothing. `None`: as the instance's. It applies to torrents that complete
    /// from then on.
    pub move_completed: Option<crate::files::MoveCompleted>,
    /// Criteria that suggest this space by default when adding a torrent.
    pub match_rules: SpaceMatchRules,
    /// The badge's one or two characters, or an emoji. `None`: the first letters of the
    /// space's name.
    pub icon: Option<String>,
    /// The badge's color: `slate`, `blue`, `green`, `violet`, `amber`, `cyan`, `rose`, or
    /// `indigo`. `None`: chosen from the space's slug.
    pub color: Option<String>,
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    /// Open peer connections across the space's torrents.
    pub max_connections: u32,
    /// Active torrents at once, as the instance's queue counts them.
    pub max_active: u32,
    pub max_active_downloads: u32,
    pub max_active_seeds: u32,
    /// The network interfaces the space's torrents use. An update without it keeps the
    /// stored ones, so a client that doesn't know this setting can't send traffic out another
    /// way; the API always gives it.
    #[ts(as = "crate::network::SpaceNetworks")]
    pub networks: Option<crate::network::SpaceNetworks>,
}

/// Criteria that associate incoming torrents with a space by default when adding.
/// Any non-empty list matches when any of its entries matches the torrent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SpaceMatchRules {
    /// Tracker hostnames or domains (`tracker.example.org`, or `example.org` for it and
    /// its subdomains).
    pub trackers: Vec<String>,
    /// Keywords or phrases matched against the torrent's name or file paths (ignoring case).
    pub keywords: Vec<String>,
    /// File extensions (`mkv`, `flac`, `iso` — leading dot optional, ignoring case) matched
    /// against files in the torrent.
    pub file_types: Vec<String>,
    /// Optional label suggested when this space is auto-matched.
    pub default_label: Option<String>,
}

/// Which criterion matched a space's auto-match rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SpaceMatchKind {
    Tracker,
    Keyword,
    FileType,
}

/// One matched rule that contributed to a space suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceMatchReason {
    pub kind: SpaceMatchKind,
    /// The configured rule that matched (e.g. `tracker.example.org`, `1080p`, `mkv`).
    pub rule: String,
}

/// A space matched by its auto-match rules for an incoming torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceSuggestion {
    #[ts(type = "number")]
    pub space_id: SpaceId,
    pub slug: String,
    pub name: String,
    pub score: u32,
    pub reasons: Vec<SpaceMatchReason>,
    pub default_label: Option<String>,
}

/// `PUT /api/v1/spaces/{slug}/match-rules`: replace a space's auto-match rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateSpaceMatchRulesRequest {
    pub match_rules: SpaceMatchRules,
}

/// Torrents with `label` go to `folder` (absolute, or relative to the space's download
/// directory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderRule {
    pub label: String,
    pub folder: String,
}

/// A space's role, held per space. Server admins (the instance's `admin` role) act as
/// `admin` in every space.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, ToSchema,
)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SpaceRole {
    Viewer,
    User,
    Admin,
}

impl SpaceRole {
    pub fn as_str(self) -> &'static str {
        match self {
            SpaceRole::Admin => "admin",
            SpaceRole::User => "user",
            SpaceRole::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "admin" => Some(SpaceRole::Admin),
            "user" => Some(SpaceRole::User),
            "viewer" => Some(SpaceRole::Viewer),
            _ => None,
        }
    }
}

/// Live counts and transfer rates for a space, shown in the space switcher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SpaceStats {
    pub torrents: u32,
    pub downloading: u32,
    pub seeding: u32,
    pub errors: u32,
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
}

/// A space as one caller sees it: with their role, storage summary, auto-match rules,
/// and live stats there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceView {
    #[ts(type = "number")]
    pub id: SpaceId,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub role: SpaceRole,
    #[serde(default)]
    pub stats: SpaceStats,
    /// The space's resolved default download folder.
    #[serde(default)]
    pub download_dir: String,
    /// Absolute folders this space may save into (empty: anywhere).
    #[serde(default)]
    pub storage_roots: Vec<String>,
    /// Label -> folder rules for this space.
    #[serde(default)]
    pub folder_rules: Vec<FolderRule>,
    /// Criteria that suggest this space by default when adding a torrent.
    #[serde(default)]
    pub match_rules: SpaceMatchRules,
    /// The badge's one or two characters, or an emoji. `None`: the first letters of the
    /// space's name.
    #[serde(default)]
    pub icon: Option<String>,
    /// The badge's color: `slate`, `blue`, `green`, `violet`, `amber`, `cyan`, `rose`, or
    /// `indigo`. `None`: chosen from the space's slug.
    #[serde(default)]
    pub color: Option<String>,
}

/// `GET /api/v1/space`: the space this request is in, and every space the caller may use
/// (for the switcher).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceContext {
    pub current: SpaceView,
    pub spaces: Vec<SpaceView>,
    /// The caller administers the whole server: every space, its members, new spaces.
    pub server_admin: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateSpaceRequest {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub settings: SpaceSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateSpaceRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub settings: SpaceSettings,
}

/// `PATCH /api/v1/spaces/{slug}`: update a space's display fields (name, description, badge
/// icon, badge color). Omitted fields stay as they are; an empty `icon` or `color` resets
/// it to automatic.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct PatchSpaceRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    /// The badge's one or two characters, or an emoji. An empty string: the first letters
    /// of the space's name again.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon: Option<String>,
    /// The badge's color: `slate`, `blue`, `green`, `violet`, `amber`, `cyan`, `rose`, or
    /// `indigo`. An empty string: chosen from the space's slug again.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
}

/// One member of a space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceMember {
    pub user_id: String,
    pub name: String,
    pub display_name: String,
    pub role: SpaceRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetMemberRequest {
    pub role: SpaceRole,
}

/// Whether `slug` may name a space: 1 to 40 of `a-z`, `0-9` and `-`, not starting or
/// ending with `-`.
pub fn valid_slug(slug: &str) -> bool {
    (1..=40).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        for ok in ["default", "tv", "a-b-2", "x"] {
            assert!(valid_slug(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "A", "a b", "a/b", "é", &"a".repeat(41)] {
            assert!(!valid_slug(bad), "{bad}");
        }
    }
}
