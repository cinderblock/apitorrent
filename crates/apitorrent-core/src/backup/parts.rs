//! What a backup has beside the database, each part as JSON: automation rules, channels, users
//! and what lets them in, and plugins. Users and plugins are in crates of their own; the server
//! says how to reach them ([`BackupSources`]).

use apitorrent_text::{Text, storing, text};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Weak};

use apitorrent_plugin_api::{PluginBackup, PluginService};
use apitorrent_types::automation::{RuleItem, RuleItemState};
use apitorrent_types::backup::{RestoreMore, RestoreUser};
use apitorrent_types::cleanup::CleanupLogEntry;
use apitorrent_types::spaces::SpaceId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipArchive;

use super::secrets::Stripper;
use crate::automation::db::ItemRow;
use crate::automation::rules::RuleToSave;
use crate::automation::saved::SavedChannels;

pub(super) const RULES: &str = "rules.json";
pub(super) const USERS: &str = "users.json";
pub(super) const PLUGINS: &str = "plugins.json";
pub(super) const CHANNELS: &str = "channels.json";
pub(super) const ACCESS: &str = "access.json";
pub(super) const SIGN_IN_LOG: &str = "sign-in-log.json";
/// Each plugin may keep some megabytes. No other part gets near.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// The ids here of the users and spaces in a backup.
#[derive(Debug, Clone, Default)]
pub struct IdsHere {
    pub users: HashMap<String, String>,
    pub spaces: HashMap<SpaceId, SpaceId>,
}

/// The people who sign in, and what lets them in. What a backup says about them is for the
/// implementation alone.
pub trait BackupUsers: Send + Sync + 'static {
    /// All of them, with password hashes and the public keys of passkeys.
    fn export(&self) -> Result<Vec<Value>, Text>;
    /// What adding them would do, in the same order.
    fn preview(&self, users: &[Value]) -> Result<Vec<RestoreUser>, Text>;
    /// Add one, whose spaces have the ids here that `spaces` says. `Ok(false)` if they are
    /// here: nothing changes.
    fn add(&self, user: &Value, spaces: &HashMap<SpaceId, SpaceId>) -> Result<bool, Text>;
    /// The ids here of those of them who are here, by their ids in the backup.
    fn ids(&self, users: &[Value]) -> Result<HashMap<String, String>, Text>;
    /// Their sessions, API tokens, paired devices, invitations, and links.
    fn export_access(&self) -> Result<Value, Text>;
    /// Add what isn't here and still counts. `dry`: only say what would be added.
    fn add_access(
        &self,
        access: &Value,
        ids: &IdsHere,
        dry: bool,
    ) -> Result<Vec<RestoreMore>, Text>;
    /// The sign-in log.
    fn export_log(&self) -> Result<Value, Text>;
    /// Add the entries that aren't here. `dry`: only say how many that would be.
    fn add_log(&self, log: &Value, ids: &IdsHere, dry: bool) -> Result<RestoreMore, Text>;
}

/// Where backups get what isn't the core's.
#[derive(Clone, Default)]
pub struct BackupSources {
    /// `None` where nobody signs in.
    pub users: Option<Arc<dyn BackupUsers>>,
    /// `None` when plugins are off. They hold the core, so it doesn't hold them.
    pub plugins: Option<Weak<dyn PluginService>>,
}

impl std::fmt::Debug for BackupSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupSources")
            .field("users", &self.users.is_some())
            .field("plugins", &self.plugins.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedRule {
    pub id: String,
    /// Its id in the backup's database.
    pub space: SpaceId,
    /// A `RuleSpec`, of the version that made the backup.
    pub spec: Value,
    pub created_at: i64,
    /// [`SavedItem`]s.
    #[serde(default)]
    pub items: Vec<Value>,
    /// [`SavedCleanup`]s, oldest first.
    #[serde(default)]
    pub cleanups: Vec<Value>,
}

/// Something a clean-up rule did.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedCleanup {
    #[serde(flatten)]
    entry: CleanupLogEntry,
    /// The torrent has matched ever since.
    live: bool,
}

/// Something a rule took.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedItem {
    #[serde(flatten)]
    item: RuleItem,
    updated_at: i64,
    #[serde(default)]
    files_pending: bool,
}

impl SavedRule {
    /// `without`: leave out what may be a secret.
    pub fn new(saved: RuleToSave, without: Option<&mut Stripper>) -> Self {
        let RuleToSave {
            rule,
            items,
            cleanups,
        } = saved;
        let mut spec = serde_json::to_value(&rule.spec).expect("a rule serializes");
        let mut items: Vec<Value> = items
            .into_iter()
            .map(|r| {
                let item = RuleItem {
                    // It may quote an address.
                    error: None,
                    ..r.item
                };
                let item = SavedItem {
                    item,
                    updated_at: r.updated_at,
                    files_pending: r.files_pending,
                };
                storing(|| serde_json::to_value(item)).expect("a rule's item serializes")
            })
            .collect();
        let mut cleanups: Vec<Value> = cleanups
            .into_iter()
            .map(|(entry, live)| {
                let c = SavedCleanup { entry, live };
                storing(|| serde_json::to_value(c)).expect("what a rule did serializes")
            })
            .collect();
        if let Some(without) = without {
            without.json(&mut spec);
            for c in &mut cleanups {
                without.json(c);
            }
            // An item is found by its id. One whose id has a passkey in it is no use without.
            items.retain(|item| {
                let mut changed = item.clone();
                without.json(&mut changed);
                changed == *item
            });
        }
        Self {
            id: rule.id,
            space: rule.space,
            spec,
            created_at: rule.created_at,
            items,
            cleanups,
        }
    }

    pub fn name(&self) -> String {
        self.spec["name"].as_str().unwrap_or(&self.id).to_owned()
    }

    pub fn valid_id(&self) -> bool {
        (1..=64).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    /// What it took, for a space where `here` says which torrents there are. Without a torrent
    /// that is gone, the rule may take the release again.
    pub fn items(&self, here: impl Fn(&str) -> bool) -> Vec<ItemRow> {
        self.items
            .iter()
            .filter_map(|v| serde_json::from_value::<SavedItem>(v.clone()).ok())
            .filter(|i| match i.item.state {
                RuleItemState::Gone | RuleItemState::Superseded => true,
                RuleItemState::Active => i.item.torrent_id.as_deref().is_some_and(&here),
                RuleItemState::Failed => false,
            })
            .map(|i| ItemRow {
                item: i.item,
                updated_at: i.updated_at,
                // The next pass finds it out.
                rank: None,
                files_pending: i.files_pending,
            })
            .collect()
    }

    /// What it did, for a space where `here` says which torrents there are.
    pub fn cleanups(&self, here: impl Fn(&str) -> bool) -> Vec<(CleanupLogEntry, bool)> {
        self.cleanups
            .iter()
            .filter_map(|v| serde_json::from_value::<SavedCleanup>(v.clone()).ok())
            .map(|c| {
                let live = c.live && here(&c.entry.torrent_id);
                (c.entry, live)
            })
            .collect()
    }
}

/// Everything a backup has beside the database.
#[derive(Debug, Default)]
pub(super) struct Parts {
    pub rules: Vec<SavedRule>,
    pub users: Vec<Value>,
    pub plugins: Vec<PluginBackup>,
    pub channels: SavedChannels,
    /// Null: it has none.
    pub access: Value,
    /// Null: it has none.
    pub sign_in_log: Value,
}

impl Parts {
    /// Each part's name in the file, and what is in it.
    pub fn files(&self) -> std::io::Result<Vec<(&'static str, Vec<u8>)>> {
        fn json<T: Serialize>(v: &T) -> Vec<u8> {
            storing(|| serde_json::to_vec(v)).expect("a backup's parts serialize")
        }
        let files = vec![
            (RULES, json(&self.rules)),
            (USERS, json(&self.users)),
            (PLUGINS, json(&self.plugins)),
            (CHANNELS, json(&self.channels)),
            (ACCESS, json(&self.access)),
            (SIGN_IN_LOG, json(&self.sign_in_log)),
        ];
        // Better now than when someone needs it.
        match files.iter().find(|(_, json)| json.len() as u64 > MAX_BYTES) {
            Some((name, _)) => Err(std::io::Error::other(text!(
                "{name} is too large for a backup",
                name
            ))),
            None => Ok(files),
        }
    }

    /// `Err` says what is wrong with the file.
    pub fn read<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> Result<Self, Text> {
        Ok(Self {
            rules: part(zip, RULES, &text!("rules"))?,
            users: part(zip, USERS, &text!("users"))?,
            plugins: part(zip, PLUGINS, &text!("plugins"))?,
            channels: part(zip, CHANNELS, &text!("channels"))?,
            access: part(zip, ACCESS, &text!("sessions and API tokens"))?,
            sign_in_log: part(zip, SIGN_IN_LOG, &text!("sign-ins"))?,
        })
    }
}

/// Older backups lack some.
fn part<R: Read + std::io::Seek, T: DeserializeOwned + Default>(
    zip: &mut ZipArchive<R>,
    name: &str,
    what: &Text,
) -> Result<T, Text> {
    if zip.index_for_name(name).is_none() {
        return Ok(T::default());
    }
    let bad = |e: &dyn std::fmt::Display| text!("a list in it can't be read ({what})", what; e);
    let mut json = Vec::new();
    zip.by_name(name)
        .map_err(|e| bad(&e))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|e| bad(&e))?;
    if json.len() as u64 > MAX_BYTES {
        return Err(text!("a list in it is too large ({what})", what));
    }
    serde_json::from_slice(&json).map_err(|e| bad(&e))
}
