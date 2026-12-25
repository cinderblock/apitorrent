//! Pack switchover with tracker adapters (see the architecture doc, "Pack switchover").
//!
//! Every [`RETIRE_EVERY`](crate) the core looks at torrents whose trackers report errors:
//!
//! - **Is it unregistered?** For a tracker a `tracker-adapter` plugin covers, the adapter
//!   decides, and the built-in patterns ([`crate::library::is_unregistered`]) don't apply.
//!   For any other tracker the built-in patterns do.
//! - **Superseded and unregistered:** it is retired (removed, files kept: the torrent that
//!   superseded it holds the same data).
//! - **Unregistered, nothing supersedes it yet, and an adapter covers the tracker:** the
//!   adapter's `findPack` may name the pack that holds its files. The core adds that pack
//!   next to it (same folder, same label). Library matching reuses the files, the pack
//!   supersedes the single once its check proves them, and a later pass retires the
//!   single.
//! - **No pack either:** the adapter's `findUpdate` may name the newer version that replaced
//!   it on the tracker. If the space doesn't have that version, `fetchUpdate` supplies it.
//!   The two are linked, and once the newer one is complete the `updatedVersions` setting
//!   says what happens to the old one.
//!
//! A torrent is asked about at most once per [`PACK_RETRY`]. One that is only on I2P never is:
//! adapters look things up on the ordinary network.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use apitorrent_engine::TorrentHandle;
use apitorrent_metainfo::Torrent;
use apitorrent_plugin_api::{PackFile, PackQuery, TrackerAdapters, UnregisteredQuery, UpdateFetch};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::library::UpdatedVersions;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentDetail, TorrentId, TorrentState};
use base64::Engine as _;

use crate::{Core, CoreError, Key, library};

/// How long before a torrent whose pack or newer version wasn't found is asked about again.
pub const PACK_RETRY: Duration = Duration::from_hours(6);

/// The core's tracker adapters, and which torrents it has asked them about.
#[derive(Default)]
pub(crate) struct AdapterState {
    adapters: RwLock<Option<Arc<dyn TrackerAdapters>>>,
    asked: Mutex<HashMap<Key, Instant>>,
}

impl std::fmt::Debug for AdapterState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdapterState")
            .field(
                "adapters",
                &self
                    .adapters
                    .read()
                    .expect("adapters lock poisoned")
                    .is_some(),
            )
            .finish_non_exhaustive()
    }
}

/// What has replaced a torrent, in the same space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Link {
    None,
    /// A pack that holds all of its files.
    Pack(TorrentId),
    /// A newer version.
    Update(TorrentId),
}

impl Link {
    pub(crate) fn target(&self) -> Option<&TorrentId> {
        match self {
            Link::None => None,
            Link::Pack(by) | Link::Update(by) => Some(by),
        }
    }
}

/// What one pass needs to know about a torrent.
struct Candidate {
    id: Key,
    name: String,
    handle: TorrentHandle,
    link: Link,
    only_i2p: bool,
}

/// Whether a torrent's trackers know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Known {
    /// One does, or none has said it doesn't: a tracker that is down says nothing.
    Yes,
    /// Every one says it doesn't. The first of them, and its words.
    No { host: String, message: String },
    /// One says it doesn't, and this one hasn't answered.
    Unsure { host: String },
}

impl Core {
    /// Whether a torrent's trackers still know it, as of their last answers.
    pub(crate) async fn known_to_trackers(&self, key: &Key, name: &str) -> Known {
        let Ok(handle) = self.handle(key) else {
            return Known::Yes;
        };
        let adapters = self.tracker_adapters().filter(|_| !self.only_on_i2p(key));
        let (mut gone, mut silent) = (None, None);
        for t in handle.trackers_of(Some(key.engine())).await {
            if t.unused {
                continue;
            }
            let host = || crate::client_import::tracker_host(&t.url).unwrap_or_default();
            let Some(message) = t.error.as_ref().map(ToString::to_string) else {
                if t.peers.is_some() {
                    return Known::Yes;
                }
                silent.get_or_insert_with(host);
                continue;
            };
            let unknown = match adapters.as_ref().filter(|a| a.covers(&t.url)) {
                // An adapter that fails to answer says nothing.
                Some(a) => a
                    .unregistered(UnregisteredQuery {
                        torrent: key.id.clone(),
                        name: name.to_owned(),
                        tracker: t.url.clone(),
                        message: message.clone(),
                    })
                    .await
                    .unwrap_or(false),
                None => library::is_unregistered(&message),
            };
            if unknown {
                gone.get_or_insert_with(|| (host(), message.clone()));
            } else {
                silent.get_or_insert_with(host);
            }
        }
        match (gone, silent) {
            (None, _) => Known::Yes,
            (Some(_), Some(host)) => Known::Unsure { host },
            (Some((host, message)), None) => Known::No { host, message },
        }
    }

    /// Use these tracker adapters (the plugin host's), or none.
    pub fn set_tracker_adapters(&self, adapters: Option<Arc<dyn TrackerAdapters>>) {
        *self
            .inner
            .adapters
            .adapters
            .write()
            .expect("adapters lock poisoned") = adapters;
    }

    fn only_on_i2p(&self, key: &Key) -> bool {
        self.inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .get(key)
            .is_some_and(|e| e.network == TorrentNetwork::I2p)
    }

    fn tracker_adapters(&self) -> Option<Arc<dyn TrackerAdapters>> {
        self.inner
            .adapters
            .adapters
            .read()
            .expect("adapters lock poisoned")
            .clone()
    }
}

/// One pass of pack switchover; see the module docs.
pub(crate) async fn retire_superseded(core: &Core) {
    let library = core.settings().library;
    let adapters = core.tracker_adapters();
    let candidates: Vec<Candidate> = core
        .inner
        .torrents
        .read()
        .expect("torrents lock poisoned")
        .iter()
        // The client these came from may still run them, with the same files.
        .filter(|(_, e)| e.waiting_in.is_none())
        .map(|(id, e)| Candidate {
            id: id.clone(),
            name: e.torrent.info.name.clone(),
            handle: e.handle.clone(),
            link: e.superseded.clone(),
            only_i2p: e.network == TorrentNetwork::I2p,
        })
        .collect();
    for mut c in candidates {
        let adapters = adapters.as_ref().filter(|_| !c.only_i2p);
        if let Link::Update(by) = &c.link
            && !core.taken(&Key::new(c.id.space, by.clone()))
        {
            // The newer version was removed; there may be another.
            c.link = Link::None;
        }
        let wanted = match &c.link {
            // Without adapters an unlinked torrent can't lead anywhere.
            Link::None => adapters.is_some(),
            Link::Pack(_) => library.retire_superseded,
            Link::Update(by) => {
                library.updated_versions != UpdatedVersions::KeepSeeding
                    && is_complete(core, &Key::new(c.id.space, by.clone()))
            }
        };
        if !wanted {
            continue;
        }
        // `Some(covering tracker)` once a tracker says the torrent is gone.
        let mut gone: Option<Option<String>> = None;
        for t in c.handle.trackers_of(Some(c.id.engine())).await {
            let Some(message) = t.error.as_ref().map(ToString::to_string) else {
                continue;
            };
            let covering = adapters.filter(|a| a.covers(&t.url));
            let verdict = match covering {
                Some(a) => a
                    .unregistered(UnregisteredQuery {
                        torrent: c.id.id.clone(),
                        name: c.name.clone(),
                        tracker: t.url.clone(),
                        message: message.clone(),
                    })
                    .await
                    // An adapter that fails to answer doesn't retire anything.
                    .unwrap_or(false),
                // Built-in patterns only decide retirements, never lookups.
                None => c.link != Link::None && library::is_unregistered(&message),
            };
            if verdict {
                gone = Some(covering.is_some().then(|| t.url.clone()));
                break;
            }
        }
        let Some(covered_by) = gone else {
            continue;
        };
        match &c.link {
            Link::Pack(_) => {
                tracing::info!(id = %c.id, "retiring a superseded torrent its tracker no longer knows");
                if let Err(e) = core.remove(&c.id, false).await {
                    tracing::warn!(id = %c.id, error = %e, "could not retire");
                }
            }
            Link::Update(by) => {
                let delete = library.updated_versions == UpdatedVersions::RemoveDeleteFiles
                    && !shares_files(core, &c.id);
                tracing::info!(id = %c.id, %by, delete_files = delete, "removing a torrent its newer version has replaced");
                if let Err(e) = core.remove(&c.id, delete).await {
                    tracing::warn!(id = %c.id, error = %e, "could not remove an updated torrent");
                }
            }
            Link::None => {
                if let (Some(a), Some(tracker)) = (adapters, covered_by) {
                    find_replacement(core, a.as_ref(), &c, tracker, library.retire_superseded)
                        .await;
                }
            }
        }
    }
    // Forget torrents that are gone.
    let torrents = core.inner.torrents.read().expect("torrents lock poisoned");
    core.inner
        .adapters
        .asked
        .lock()
        .expect("asked lock poisoned")
        .retain(|id, at| torrents.contains_key(id) && at.elapsed() < PACK_RETRY);
}

/// Whether every piece of a torrent is here and checked.
fn is_complete(core: &Core, key: &Key) -> bool {
    core.store().get(key).is_some_and(|s| {
        s.error.is_none()
            && s.pieces_total > 0
            && s.pieces_have == s.pieces_total
            && matches!(
                s.state,
                TorrentState::Seeding | TorrentState::Paused | TorrentState::Queued
            )
    })
}

/// Whether any other torrent, in any space, uses a path this one does.
fn shares_files(core: &Core, key: &Key) -> bool {
    let torrents = core.inner.torrents.read().expect("torrents lock poisoned");
    let Some(entry) = torrents.get(key) else {
        return true;
    };
    let mine: HashSet<_> = Core::entry_paths(entry).into_iter().collect();
    torrents
        .iter()
        .filter(|(k, _)| *k != key)
        .flat_map(|(_, e)| Core::entry_paths(e))
        .any(|p| mine.contains(&p))
}

/// Ask the adapter what replaced `c`: the pack that holds its files, else a newer version.
async fn find_replacement(
    core: &Core,
    adapters: &dyn TrackerAdapters,
    c: &Candidate,
    tracker: String,
    packs: bool,
) {
    {
        let mut asked = core
            .inner
            .adapters
            .asked
            .lock()
            .expect("asked lock poisoned");
        if asked.get(&c.id).is_some_and(|at| at.elapsed() < PACK_RETRY) {
            return;
        }
        asked.insert(c.id.clone(), Instant::now());
    }
    let detail = match core.detail(&c.id).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(id = %c.id, error = %e, "could not describe a torrent for a lookup");
            return;
        }
    };
    let query = PackQuery {
        torrent: c.id.id.clone(),
        name: detail.summary.name.clone(),
        info_hash_v1: detail.summary.info_hash_v1.clone(),
        info_hash_v2: detail.summary.info_hash_v2.clone(),
        tracker,
        files: detail
            .files
            .iter()
            .map(|f| PackFile {
                path: f.path.clone(),
                length: f.length,
            })
            .collect(),
    };
    if packs && let Some(source) = adapters.find_pack(query.clone()).await {
        match core.add(c.id.space, beside(&detail, source)).await {
            Ok(pack) => tracing::info!(
                id = %c.id,
                %pack,
                "added the pack that replaces an unregistered torrent"
            ),
            Err(CoreError::Duplicate) => {
                tracing::debug!(id = %c.id, "the pack that replaces this torrent is already here");
            }
            Err(e) => {
                tracing::warn!(id = %c.id, error = %e, "could not add the pack a tracker adapter named");
            }
        }
        return;
    }
    update(core, adapters, c, &detail, query).await;
}

/// Link `c` to the newer version its adapter names, adding that version if it isn't here.
async fn update(
    core: &Core,
    adapters: &dyn TrackerAdapters,
    c: &Candidate,
    detail: &TorrentDetail,
    query: PackQuery,
) {
    let tracker = query.tracker.clone();
    let Some(newer) = adapters.find_update(query).await else {
        tracing::debug!(id = %c.id, "the tracker adapter knows nothing that replaces this torrent");
        return;
    };
    let hash = newer.info_hash.to_ascii_lowercase();
    let has_hash = |v1: Option<&str>, v2: Option<&str>| {
        [v1, v2]
            .into_iter()
            .flatten()
            .any(|h| h.eq_ignore_ascii_case(&hash))
    };
    if has_hash(
        detail.summary.info_hash_v1.as_deref(),
        detail.summary.info_hash_v2.as_deref(),
    ) {
        return;
    }
    let here = core
        .list(Some(c.id.space))
        .into_iter()
        .find(|t| has_hash(t.info_hash_v1.as_deref(), t.info_hash_v2.as_deref()))
        .map(|t| t.id);
    let by = if let Some(id) = here {
        id
    } else {
        let fetch = UpdateFetch {
            tracker,
            info_hash: hash.clone(),
            name: newer.name.clone(),
        };
        let Some(source) = adapters.fetch_update(fetch).await else {
            tracing::info!(id = %c.id, newer = %newer.name, "a newer version exists, but its adapter could not supply it");
            return;
        };
        if !is_torrent(&source, &hash) {
            tracing::warn!(id = %c.id, newer = %newer.name, "a tracker adapter supplied a different torrent than the one it named");
            return;
        }
        match core.add(c.id.space, beside(detail, source)).await {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!(id = %c.id, newer = %newer.name, error = %e, "could not add a newer version");
                return;
            }
        }
    };
    let (key, to) = (c.id.clone(), by.clone());
    if let Err(e) = core.db(move |db| db.set_superseded(&key, &to, true)).await {
        tracing::warn!(id = %c.id, error = %e, "could not record a newer version");
        return;
    }
    if let Some(e) = core
        .inner
        .torrents
        .write()
        .expect("torrents lock poisoned")
        .get_mut(&c.id)
    {
        e.superseded = Link::Update(by.clone());
    }
    core.refresh_one(&c.id);
    tracing::info!(id = %c.id, %by, newer = %newer.name, "linked a dropped torrent to its newer version");
}

/// A request to add `source` next to a torrent: same folder, label, tags, and networks.
fn beside(detail: &TorrentDetail, source: AddSource) -> AddTorrentRequest {
    AddTorrentRequest {
        save_path: Some(detail.summary.save_path.clone()),
        label: detail.summary.label.clone(),
        tags: detail.summary.tags.clone(),
        network: Some(detail.summary.network),
        ..AddTorrentRequest::new(source)
    }
}

/// Whether `source` is the torrent with this info-hash (lowercase hex).
fn is_torrent(source: &AddSource, hash: &str) -> bool {
    match source {
        AddSource::Magnet { uri } => uri.to_ascii_lowercase().contains(hash),
        AddSource::TorrentFile { data } => base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()
            .and_then(|bytes| Torrent::from_bytes(&bytes).ok())
            .is_some_and(|t| {
                let hashes = t.info.info_hashes();
                hashes.get_v1().is_some_and(|h| h.to_hex() == hash)
                    || hashes.get_v2().is_some_and(|h| h.to_hex() == hash)
            }),
        // Adapters hand over the torrent itself.
        AddSource::Url { .. } | AddSource::Search { .. } => false,
    }
}
