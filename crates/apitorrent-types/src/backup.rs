//! Backing up a server to one file, and restoring from one.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// When backups are made by themselves, and where all of them go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent choices")]
pub struct BackupSettings {
    /// Days between two automatic backups; 0 makes none.
    pub every_days: u32,
    /// How many automatic backups stay: a new one takes the place of the oldest. Those a
    /// person made stay until a person deletes them.
    pub keep: u32,
    /// A folder on the server, as a full path. Empty for the one in the data directory.
    pub folder: String,
    /// Encrypt automatic backups with the saved passphrase. Without one, they fail.
    pub encrypt: bool,
    /// Automatic backups have the list of what is in the trash. The files stay where they are.
    pub include_trash: bool,
    /// Automatic backups have the sign-in log.
    pub include_sign_in_log: bool,
    /// Write-only: the API never sends it back (see `passphrase_set`). A settings update
    /// without it keeps the saved passphrase; an empty string removes it. It is never part of a
    /// backup.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub passphrase: Option<String>,
    /// Read-only: whether a passphrase is saved. Ignored in updates.
    pub passphrase_set: bool,
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            every_days: 0,
            keep: 5,
            folder: String::new(),
            encrypt: false,
            include_trash: false,
            include_sign_in_log: false,
            passphrase: None,
            passphrase_set: false,
        }
    }
}

/// The most days between automatic backups, and the most that stay.
pub const MAX_EVERY_DAYS: u32 = 365;
pub const MAX_KEEP: u32 = 1000;
/// The fewest characters of a backup's passphrase, and the most bytes.
pub const MIN_PASSPHRASE: usize = 8;
pub const MAX_PASSPHRASE: usize = 1024;

/// `POST /backups`: make a backup.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MakeBackupRequest {
    /// Encrypt it. Left out, it is as the settings say for automatic ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub encrypt: Option<bool>,
    /// With what. Left out, the saved passphrase.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub passphrase: Option<String>,
    /// Leave out passwords, passkeys in tracker addresses, certificates, keys, users, everything
    /// that lets someone in, the sign-in log, and the settings and data of plugins.
    pub without_secrets: bool,
    /// With the list of what is in the trash. Left out, it is as the settings say for automatic
    /// ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_trash: Option<bool>,
    /// With the sign-in log. Left out, it is as the settings say for automatic ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_sign_in_log: Option<bool>,
}

impl std::fmt::Debug for MakeBackupRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MakeBackupRequest")
            .field("encrypt", &self.encrypt)
            .field("without_secrets", &self.without_secrets)
            .finish_non_exhaustive()
    }
}

/// `GET /backups`: the backups on the server, and what is under way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Backups {
    /// The folder they are in.
    pub folder: String,
    /// Newest first.
    pub files: Vec<BackupFile>,
    /// One is being made.
    pub making: bool,
    /// Why the last one failed, or why the folder can't be read.
    pub error: Option<Text>,
    /// The restore under way, or the last one since the server started.
    pub restore: Option<RestoreStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BackupFile {
    pub name: String,
    /// When it was made (Unix milliseconds).
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub bytes: u64,
    /// Made on schedule, not by a person.
    pub automatic: bool,
    /// Opening it needs a passphrase.
    pub encrypted: bool,
    /// It was made without passwords and passkeys.
    pub without_secrets: bool,
}

/// What `POST /backups/{name}/open` and `POST /backups/upload` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OpenedBackup {
    /// Names the backup in the requests that follow. Opening another one ends it.
    pub token: String,
    /// What restoring it would do. Null: it is encrypted, and needs its passphrase first (see
    /// `POST /backups/unlock`).
    pub preview: Option<RestorePreview>,
}

/// `POST /backups/unlock`: decrypt an opened backup.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnlockBackupRequest {
    pub token: String,
    pub passphrase: String,
}

impl std::fmt::Debug for UnlockBackupRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnlockBackupRequest")
            .finish_non_exhaustive()
    }
}

/// Where files are now: `from` is a folder in the backup, and `to` the same one here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderMapping {
    pub from: String,
    pub to: String,
}

/// `POST /backups/preview`: what restoring would do, with folders at other places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PreviewRestoreRequest {
    /// From the first preview.
    pub token: String,
    #[serde(default)]
    pub folders: Vec<FolderMapping>,
    /// With the backup's settings, which say where a space may have files.
    #[serde(default)]
    pub settings: bool,
}

/// What restoring a backup would do. Nothing has changed yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestorePreview {
    /// Names the backup in the requests that follow. Reading another one ends it.
    pub token: String,
    /// When the backup was made (Unix milliseconds), and by which version.
    #[ts(type = "number")]
    pub created_at: i64,
    pub version: String,
    /// The torrents in it, and those of them that would be added.
    pub torrents: u32,
    pub to_add: u32,
    /// Those that are here already. They stay as they are.
    pub here: u32,
    /// Those that can't be added, and why. Only the first when there are very many.
    pub skipped: Vec<RestoreSkip>,
    pub skipped_total: u32,
    /// Those that would be added paused, because files the backup had aren't there or have
    /// changed.
    pub without_files: u32,
    pub spaces: Vec<RestoreSpace>,
    /// Where the torrents to add have their files.
    pub folders: Vec<RestoreFolder>,
    /// The settings that would change, by their names in `Settings`.
    pub settings: Vec<String>,
    /// The network interfaces that the backup keeps torrents to, of those that would use any
    /// interface here. Restoring never changes which ones this server and its spaces use.
    pub networks: Vec<String>,
    /// It was made without passwords and passkeys.
    pub without_secrets: bool,
    /// Those of `to_add` whose passkeys were left out. They would be added paused.
    pub without_passkeys: u32,
    pub rules: Vec<RestoreRule>,
    /// Empty where nobody signs in.
    pub users: Vec<RestoreUser>,
    pub plugins: Vec<RestorePlugin>,
    /// Everything else in it, one entry for each kind of thing that it has.
    pub more: Vec<RestoreMore>,
}

/// What a choice in [`RestoreRequest`] brings back, beside torrents, settings, rules, users, and
/// plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RestorePart {
    Downloads,
    Services,
    Extras,
    Access,
    Trash,
    SignInLog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RestoreKind {
    /// Files from links and from Usenet.
    Downloads,
    UsenetServers,
    /// Credentials saved for the servers of links.
    ServerLogins,
    /// Other servers whose shared media is shown here.
    MediaServers,
    Channels,
    Subscriptions,
    /// How TVs know this server, and its addresses on I2P.
    Identities,
    SavedFilters,
    LibraryFolders,
    /// Files in watch folders that were added already.
    WatchedFiles,
    /// How much the server and each space transferred: one for each.
    TransferTotals,
    /// Torrents that were searched for elsewhere.
    CrossSeeds,
    /// Torrents that took files from others here.
    FileReuse,
    Sessions,
    ApiTokens,
    Devices,
    /// Invitations, and links for signing in.
    Invitations,
    FileLinks,
    Trash,
    SignInLog,
}

/// Things of one kind in a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreMore {
    /// The choice that restores them.
    pub part: RestorePart,
    pub kind: RestoreKind,
    pub total: u32,
    /// Those that would be added: the others are here, have expired, or can't be used here.
    pub to_add: u32,
}

impl RestoreMore {
    pub fn new(kind: RestoreKind, total: u32, to_add: u32) -> Self {
        Self {
            part: kind.part(),
            kind,
            total,
            to_add,
        }
    }
}

impl RestoreKind {
    pub fn part(self) -> RestorePart {
        match self {
            Self::Downloads => RestorePart::Downloads,
            Self::UsenetServers
            | Self::ServerLogins
            | Self::MediaServers
            | Self::Channels
            | Self::Subscriptions
            | Self::Identities => RestorePart::Services,
            Self::SavedFilters
            | Self::LibraryFolders
            | Self::WatchedFiles
            | Self::TransferTotals
            | Self::CrossSeeds
            | Self::FileReuse => RestorePart::Extras,
            Self::Sessions
            | Self::ApiTokens
            | Self::Devices
            | Self::Invitations
            | Self::FileLinks => RestorePart::Access,
            Self::Trash => RestorePart::Trash,
            Self::SignInLog => RestorePart::SignInLog,
        }
    }
}

/// How many things of one kind were restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Restored {
    pub kind: RestoreKind,
    pub added: u32,
}

/// An automation rule in a backup. It would be added switched off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreRule {
    pub name: String,
    /// Its space's slug.
    pub space: String,
    /// The rule is here already. It stays as it is.
    pub here: bool,
    /// Why it can't be added.
    pub problem: Option<Text>,
}

/// A user in a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreUser {
    pub name: String,
    pub display_name: String,
    pub server_admin: bool,
    /// They couldn't sign in, and still couldn't.
    pub disabled: bool,
    /// They are here already, or someone else with this name is. Who is here stays the same.
    pub here: bool,
    /// Why they can't be added.
    pub problem: Option<Text>,
}

/// A plugin that was installed when the backup was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct RestorePlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    /// It is installed here, so its settings can be restored.
    pub installed: bool,
    /// The backup has settings of it.
    pub settings: bool,
    /// The backup has its code, so it can be installed here.
    pub code: bool,
    /// The backup has what it keeps.
    pub data: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreSkip {
    pub name: String,
    pub reason: Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreSpace {
    pub slug: String,
    pub name: String,
    /// There is a space with this slug here. If not, it would be created.
    pub exists: bool,
    /// Its name, description, or settings here differ from those in the backup.
    pub differs: bool,
    /// How many of its torrents would be added.
    pub to_add: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreFolder {
    /// In the backup.
    pub from: String,
    /// Here, with the mappings asked for.
    pub to: String,
    pub exists: bool,
    pub torrents: u32,
}

/// `POST /backups/restore`: restore a backup, in the background.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent choices")]
pub struct RestoreRequest {
    pub token: String,
    #[serde(default)]
    pub folders: Vec<FolderMapping>,
    /// Add the torrents that aren't here, and the spaces they are in.
    pub torrents: bool,
    /// Add all the torrents paused.
    #[serde(default)]
    pub paused: bool,
    /// Replace the settings, and those of spaces that are here, with the backup's.
    #[serde(default)]
    pub settings: bool,
    /// Add the automation rules that aren't here, switched off.
    #[serde(default)]
    pub rules: bool,
    /// Add the users who aren't here. Needs a recent sign-in.
    #[serde(default)]
    pub users: bool,
    /// Replace the settings of plugins that are installed here with the backup's.
    #[serde(default)]
    pub plugin_settings: bool,
    /// Install the plugins that aren't here, with their settings: they wait for approval. And
    /// give plugins that keep nothing here what they kept.
    #[serde(default)]
    pub plugins: bool,
    /// Add the downloads from links and Usenet that aren't here.
    #[serde(default)]
    pub downloads: bool,
    /// Add the Usenet servers, saved credentials, media servers, channels, and subscriptions that
    /// aren't here, and be the same server for TVs and on I2P, if this one is new there.
    #[serde(default)]
    pub services: bool,
    /// Add saved filters, library folders, transfer totals, and what is known about files in
    /// watch folders, cross-seeds, and reused files.
    #[serde(default)]
    pub extras: bool,
    /// Add the sessions, API tokens, paired devices, invitations, and links that aren't here, of
    /// users who are. Needs a recent sign-in.
    #[serde(default)]
    pub access: bool,
    /// List what is still in the trash.
    #[serde(default)]
    pub trash: bool,
    /// Add the sign-in log's entries. Needs a recent sign-in.
    #[serde(default)]
    pub sign_in_log: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RestoreStatus {
    pub running: bool,
    /// How many torrents are done, and of how many.
    pub done: u32,
    pub total: u32,
    pub added: u32,
    /// Those of `added` that are paused, because files aren't there or have changed.
    pub without_files: u32,
    pub skipped: Vec<RestoreSkip>,
    pub skipped_total: u32,
    pub settings_restored: bool,
    /// Those of `added` that are paused because their passkeys were left out.
    pub without_passkeys: u32,
    pub rules_added: u32,
    pub users_added: u32,
    /// How many plugins got their settings back.
    pub plugins_restored: u32,
    /// How many were installed, and wait for approval.
    pub plugins_installed: u32,
    /// Everything else, by its kind.
    pub more: Vec<Restored>,
    /// What else couldn't be restored, or needs something done, and why.
    pub problems: Vec<RestoreSkip>,
    /// Why it stopped. What was restored until then stays.
    pub error: Option<Text>,
}
