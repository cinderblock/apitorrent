//! Blocklists that plugins supply (`blocklist:write`), in force beside the others.
//!
//! - Each plugin has one list, kept in `<data dir>/blocklist-<plugin id>.cache` and in force
//!   again from the next start, before any torrent connects and before the plugin runs.
//! - A plugin that fails keeps its list. One that is disabled, uninstalled, or no longer has
//!   the capability loses it: the plugin host says whose lists stay
//!   ([`Core::keep_plugin_blocklists`]).

use apitorrent_text::text;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use apitorrent_engine::ban::{Blocklist, BlocklistSource};
use apitorrent_types::blocklist::PluginBlocklist;

use super::{Loaded, parse, read_cache, write_cache};
use crate::{Core, CoreError, now_ms};

const CACHE_PREFIX: &str = "blocklist-";
const CACHE_SUFFIX: &str = ".cache";

#[derive(Debug, Default)]
pub(super) struct PluginLists {
    /// Held while a list is replaced, so one plugin's calls take effect in turn.
    change: Mutex<()>,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// The plugins that may have a list.
    allowed: BTreeSet<String>,
    /// The lists in force, by plugin.
    loaded: BTreeMap<String, Loaded>,
}

fn source(plugin: &str) -> BlocklistSource {
    BlocklistSource::Plugin(plugin.to_owned())
}

impl Core {
    fn plugin_lists(&self) -> MutexGuard<'_, State> {
        self.inner
            .blocklist
            .plugins
            .state
            .lock()
            .expect("plugin blocklists poisoned")
    }

    fn plugin_blocklist_cache(&self, plugin: &str) -> PathBuf {
        // Plugin ids are lowercase letters, digits and dashes.
        self.inner
            .config
            .data_dir
            .join(format!("{CACHE_PREFIX}{plugin}{CACHE_SUFFIX}"))
    }

    fn remove_plugin_cache(&self, plugin: &str) {
        match std::fs::remove_file(self.plugin_blocklist_cache(plugin)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(plugin, error = %e, "could not remove a plugin's cached blocklist");
            }
        }
    }

    /// Put the plugins' cached lists in force.
    pub(crate) async fn restore_plugin_blocklists(&self) {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let entries = match std::fs::read_dir(&core.inner.config.data_dir) {
                Ok(entries) => entries,
                Err(e) => {
                    tracing::warn!(error = %e, "could not look for plugins' blocklists");
                    return;
                }
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(plugin) = name
                    .to_str()
                    .and_then(|n| n.strip_prefix(CACHE_PREFIX))
                    .and_then(|n| n.strip_suffix(CACHE_SUFFIX))
                else {
                    continue;
                };
                if let Some((about, list)) = read_cache(&entry.path()) {
                    tracing::info!(plugin, ranges = list.len(), "plugin's blocklist restored");
                    core.inner.session.set_blocklist(source(plugin), list);
                    core.plugin_lists().loaded.insert(plugin.to_owned(), about);
                }
            }
        })
        .await
        .expect("blocklist task panicked");
    }

    /// Only these plugins may have a blocklist from now on; the others' lists are dropped.
    pub fn keep_plugin_blocklists(&self, plugins: &[String]) {
        let mut state = self.plugin_lists();
        state.allowed = plugins.iter().cloned().collect();
        let dropped: Vec<String> = state
            .loaded
            .keys()
            .filter(|p| !state.allowed.contains(*p))
            .cloned()
            .collect();
        for plugin in dropped {
            self.drop_plugin_blocklist(&mut state, &plugin);
            tracing::info!(plugin, "plugin's blocklist dropped");
        }
    }

    fn drop_plugin_blocklist(&self, state: &mut State, plugin: &str) {
        state.loaded.remove(plugin);
        self.inner
            .session
            .set_blocklist(source(plugin), Blocklist::default());
        self.remove_plugin_cache(plugin);
    }

    /// Replace `plugin`'s blocklist: P2P, DAT or CIDR lines; plain, gzipped or zipped. One
    /// without a readable address is refused, and the plugin's last list stays.
    pub async fn set_plugin_blocklist(
        &self,
        plugin: &str,
        bytes: Vec<u8>,
    ) -> Result<PluginBlocklist, CoreError> {
        let (core, plugin) = (self.clone(), plugin.to_owned());
        tokio::task::spawn_blocking(move || {
            let parsed = parse(bytes)
                .map_err(|e| CoreError::InvalidRequest(text!("the blocklist can't be used"; e)))?;
            let about = Loaded {
                source: format!("plugin:{plugin}"),
                updated_at: now_ms(),
                skipped: parsed.skipped,
            };
            let lists = &core.inner.blocklist.plugins;
            let _turn = lists.change.lock().expect("plugin blocklists poisoned");
            // Written before taking the lock that the status needs. Whether the plugin may
            // still have a list is settled under it.
            let cache = core.plugin_blocklist_cache(&plugin);
            if let Err(e) = write_cache(&cache, &about, &parsed.list) {
                tracing::warn!(
                    plugin,
                    error = %e,
                    "could not keep a plugin's blocklist for the next start"
                );
            }
            let mut state = core.plugin_lists();
            if !state.allowed.contains(&plugin) {
                core.remove_plugin_cache(&plugin);
                return Err(CoreError::InvalidRequest(text!(
                    "the plugin may not supply a blocklist any more"
                )));
            }
            tracing::info!(
                plugin,
                ranges = parsed.list.len(),
                skipped = parsed.skipped,
                "plugin's blocklist loaded"
            );
            core.inner
                .session
                .set_blocklist(source(&plugin), parsed.list);
            let status = core.plugin_blocklist(&plugin, &about);
            state.loaded.insert(plugin, about);
            Ok(status)
        })
        .await
        .expect("blocklist task panicked")
    }

    /// Remove `plugin`'s blocklist, if it has one.
    pub async fn clear_plugin_blocklist(&self, plugin: &str) {
        let (core, plugin) = (self.clone(), plugin.to_owned());
        tokio::task::spawn_blocking(move || {
            let lists = &core.inner.blocklist.plugins;
            let _turn = lists.change.lock().expect("plugin blocklists poisoned");
            core.drop_plugin_blocklist(&mut core.plugin_lists(), &plugin);
        })
        .await
        .expect("blocklist task panicked");
    }

    fn plugin_blocklist(&self, plugin: &str, about: &Loaded) -> PluginBlocklist {
        let ranges = self.inner.session.blocklist_len(&source(plugin));
        PluginBlocklist {
            plugin: plugin.to_owned(),
            ranges: u32::try_from(ranges).unwrap_or(u32::MAX),
            skipped: about.skipped,
            updated_at: about.updated_at,
        }
    }

    /// The plugins' lists in force, by plugin id.
    pub(super) fn plugin_blocklists(&self) -> Vec<PluginBlocklist> {
        self.plugin_lists()
            .loaded
            .iter()
            .map(|(plugin, about)| self.plugin_blocklist(plugin, about))
            .collect()
    }
}
