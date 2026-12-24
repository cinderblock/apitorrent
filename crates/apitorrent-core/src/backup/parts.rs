//! What a backup has beside the database, each part as JSON: automation rules, users, and
//! which plugins there were. Users and plugins are in crates of their own; the server says how
//! to reach them ([`BackupSources`]).

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Weak};

use apitorrent_plugin_api::{PluginBackup, PluginService};
use apitorrent_types::automation::{RuleItem, RuleItemState};
use apitorrent_types::backup::RestoreUser;
use apitorrent_types::spaces::SpaceId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipArchive;

use super::secrets::Stripper;
use crate::automation::db::{ItemRow, RuleRow};

pub(super) const RULES: &str = "rules.json";
pub(super) const USERS: &str = "users.json";
pub(super) const PLUGINS: &str = "plugins.json";
/// Real ones are far smaller.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The people who sign in. What a backup says about one is for the implementation alone.
pub trait BackupUsers: Send + Sync + 'static {
    /// All of them, with password hashes and the public keys of passkeys, and never with
    /// sessions, tokens, or devices.
    fn export(&self) -> Result<Vec<Value>, String>;
    /// What adding them would do, in the same order.
    fn preview(&self, users: &[Value]) -> Result<Vec<RestoreUser>, String>;
    /// Add one, whose spaces have the ids here that `spaces` says. `Ok(false)` if they are
    /// here: nothing changes.
    fn add(&self, user: &Value, spaces: &HashMap<SpaceId, SpaceId>) -> Result<bool, String>;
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
    pub fn new(rule: &RuleRow, items: Vec<ItemRow>, without: Option<&mut Stripper>) -> Self {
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
                serde_json::to_value(item).expect("a rule's item serializes")
            })
            .collect();
        if let Some(without) = without {
            without.json(&mut spec);
            // An item is found by its id. One whose id has a passkey in it is no use without.
            items.retain(|item| {
                let mut changed = item.clone();
                without.json(&mut changed);
                changed == *item
            });
        }
        Self {
            id: rule.id.clone(),
            space: rule.space,
            spec,
            created_at: rule.created_at,
            items,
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
}

/// Everything a backup has beside the database.
#[derive(Debug, Default)]
pub(super) struct Parts {
    pub rules: Vec<SavedRule>,
    pub users: Vec<Value>,
    pub plugins: Vec<PluginBackup>,
}

impl Parts {
    /// Each part's name in the file, and what is in it.
    pub fn files(&self) -> [(&'static str, Vec<u8>); 3] {
        fn json<T: Serialize>(v: &T) -> Vec<u8> {
            serde_json::to_vec(v).expect("a backup's parts serialize")
        }
        [
            (RULES, json(&self.rules)),
            (USERS, json(&self.users)),
            (PLUGINS, json(&self.plugins)),
        ]
    }

    /// `Err` says what is wrong with the file.
    pub fn read<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> Result<Self, String> {
        Ok(Self {
            rules: part(zip, RULES, "rules")?,
            users: part(zip, USERS, "users")?,
            plugins: part(zip, PLUGINS, "plugins")?,
        })
    }
}

/// Older backups lack some.
fn part<R: Read + std::io::Seek, T: DeserializeOwned + Default>(
    zip: &mut ZipArchive<R>,
    name: &str,
    what: &str,
) -> Result<T, String> {
    if zip.index_for_name(name).is_none() {
        return Ok(T::default());
    }
    let bad = |e: &dyn std::fmt::Display| format!("its list of {what} can't be read: {e}");
    let mut json = Vec::new();
    zip.by_name(name)
        .map_err(|e| bad(&e))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|e| bad(&e))?;
    if json.len() as u64 > MAX_BYTES {
        return Err(bad(&"it is too large"));
    }
    serde_json::from_slice(&json).map_err(|e| bad(&e))
}
