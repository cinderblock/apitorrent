//! The revisioned state store behind `/api/v1/sync`.
//!
//! Every change bumps the revision by one and is broadcast as a patch. A subscriber gets a
//! snapshot and a receiver atomically, so it sees every patch after its snapshot and no
//! patch twice. Summaries are keyed by space and torrent id; a subscriber watching one
//! space filters the patches (see [`Patch::for_space`]), so it may see revisions skip; the
//! sync socket numbers its patches itself for that reason.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock};

use tokio::sync::broadcast;

use apitorrent_text::Text;
use apitorrent_types::spaces::{SpaceId, SpaceStats};
use apitorrent_types::{TorrentState, TorrentSummary};

use crate::Key;

/// How many patches a slow subscriber may fall behind before it must resynchronise.
const BACKLOG: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub revision: u64,
    /// When it was made, in Unix milliseconds: whoever gets it may do so later.
    pub at: i64,
    pub upserted: Vec<TorrentSummary>,
    pub removed: Vec<Key>,
}

impl Patch {
    /// The part of the patch about one space (all of it for `None`), or `None` when that
    /// part is empty.
    pub fn for_space(&self, space: Option<SpaceId>) -> Option<Patch> {
        let Some(space) = space else {
            return Some(self.clone());
        };
        let upserted: Vec<TorrentSummary> = self
            .upserted
            .iter()
            .filter(|s| s.space == space)
            .cloned()
            .collect();
        let removed: Vec<Key> = self
            .removed
            .iter()
            .filter(|k| k.space == space)
            .cloned()
            .collect();
        (!upserted.is_empty() || !removed.is_empty()).then_some(Patch {
            revision: self.revision,
            at: self.at,
            upserted,
            removed,
        })
    }
}

#[derive(Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub torrents: Vec<TorrentSummary>,
}

#[derive(Debug, Default)]
struct Inner {
    revision: u64,
    torrents: BTreeMap<Key, TorrentSummary>,
}

fn key_of(s: &TorrentSummary) -> Key {
    Key::new(s.space, s.id.clone())
}

#[derive(Debug)]
pub struct Store {
    inner: RwLock<Inner>,
    tx: broadcast::Sender<Arc<Patch>>,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// Heap bytes of each torrent's summary: its slot in the map and what it owns.
    pub fn heap_by_key(&self) -> HashMap<Key, u64> {
        use apitorrent_memory::heap;
        let opt = |s: &Option<String>| s.as_ref().map_or(0, heap::string);
        let strings = |v: &Vec<String>| heap::vec(v) + v.iter().map(heap::string).sum::<u64>();
        let origin = |o: &Option<apitorrent_types::ImportOrigin>| {
            o.as_ref().map_or(0, |o| heap::string(&o.config_dir))
        };
        // A B-tree node holds up to 11 entries and is about two thirds full.
        let slot = (size_of::<(Key, TorrentSummary)>() as u64) * 3 / 2;
        let inner = self.inner.read().expect("store lock poisoned");
        inner
            .torrents
            .iter()
            .map(|(k, s)| {
                let bytes = slot
                    + heap::string(&k.id)
                    + heap::string(&s.id)
                    + heap::string(&s.name)
                    + opt(&s.root)
                    + opt(&s.unfinished_dir)
                    + opt(&s.low_space_on)
                    + opt(&s.info_hash_v1)
                    + opt(&s.info_hash_v2)
                    + opt(&s.label)
                    + strings(&s.tags)
                    + heap::string(&s.save_path)
                    + s.error.as_ref().map_or(0, Text::heap_size)
                    + opt(&s.group)
                    + opt(&s.superseded_by)
                    + origin(&s.waiting_in)
                    + origin(&s.leftover_in)
                    + strings(&s.trackers);
                (k.clone(), bytes)
            })
            .collect()
    }

    pub fn new() -> Self {
        Self {
            inner: RwLock::new(Inner::default()),
            tx: broadcast::channel(BACKLOG).0,
        }
    }

    /// Replace summaries and remove ids. Only real changes count: an upsert identical to the
    /// stored summary is dropped, and nothing is broadcast if nothing changed.
    pub fn apply(&self, upserted: Vec<TorrentSummary>, removed: Vec<Key>) {
        let mut inner = self.inner.write().expect("store lock poisoned");
        let upserted: Vec<TorrentSummary> = upserted
            .into_iter()
            .filter(|s| inner.torrents.get(&key_of(s)) != Some(s))
            .collect();
        let removed: Vec<Key> = removed
            .into_iter()
            .filter(|id| inner.torrents.contains_key(id))
            .collect();
        if upserted.is_empty() && removed.is_empty() {
            return;
        }
        for s in &upserted {
            inner.torrents.insert(key_of(s), s.clone());
        }
        for id in &removed {
            inner.torrents.remove(id);
        }
        inner.revision += 1;
        // Sending under the lock keeps patches in revision order for every subscriber.
        let _ = self.tx.send(Arc::new(Patch {
            revision: inner.revision,
            at: crate::now_ms(),
            upserted,
            removed,
        }));
    }

    /// A snapshot of one space (or every space) and every patch after it.
    pub fn subscribe(&self, space: Option<SpaceId>) -> (Snapshot, broadcast::Receiver<Arc<Patch>>) {
        let inner = self.inner.read().expect("store lock poisoned");
        let rx = self.tx.subscribe();
        (
            Snapshot {
                revision: inner.revision,
                torrents: inner
                    .torrents
                    .values()
                    .filter(|s| space.is_none_or(|sp| s.space == sp))
                    .cloned()
                    .collect(),
            },
            rx,
        )
    }

    pub fn get(&self, key: &Key) -> Option<TorrentSummary> {
        self.inner
            .read()
            .expect("store lock poisoned")
            .torrents
            .get(key)
            .cloned()
    }

    pub fn list(&self, space: Option<SpaceId>) -> Vec<TorrentSummary> {
        self.inner
            .read()
            .expect("store lock poisoned")
            .torrents
            .values()
            .filter(|s| space.is_none_or(|sp| s.space == sp))
            .cloned()
            .collect()
    }

    pub fn revision(&self) -> u64 {
        self.inner.read().expect("store lock poisoned").revision
    }

    /// Per-space torrent counts and live transfer rates, computed in one pass.
    pub fn space_stats(&self) -> HashMap<SpaceId, SpaceStats> {
        let inner = self.inner.read().expect("store lock poisoned");
        let mut out: HashMap<SpaceId, SpaceStats> = HashMap::new();
        for t in inner.torrents.values() {
            let s = out.entry(t.space).or_default();
            s.torrents = s.torrents.saturating_add(1);
            match t.state {
                TorrentState::Downloading | TorrentState::Metadata => {
                    s.downloading = s.downloading.saturating_add(1);
                }
                TorrentState::Seeding => {
                    s.seeding = s.seeding.saturating_add(1);
                }
                TorrentState::Error => {
                    s.errors = s.errors.saturating_add(1);
                }
                _ => {}
            }
            s.download_rate = s.download_rate.saturating_add(t.download_rate);
            s.upload_rate = s.upload_rate.saturating_add(t.upload_rate);
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use apitorrent_types::TorrentState;

    pub(crate) fn summary(id: &str, peers: u32) -> TorrentSummary {
        TorrentSummary {
            id: id.into(),
            space: 1,
            name: id.into(),
            info_hash_v1: None,
            info_hash_v2: None,
            state: TorrentState::Downloading,
            progress: 0.0,
            size: 0,
            pieces_have: 0,
            pieces_total: 1,
            downloaded: 0,
            uploaded: 0,
            download_rate: 0,
            upload_rate: 0,
            peers,
            seeds: 0,
            added_at: 0,
            completed_at: None,
            imported_at: None,
            label: None,
            tags: Vec::new(),
            save_path: String::new(),
            private: false,
            network: apitorrent_types::i2p::TorrentNetwork::Internet,
            error: None,
            certificate_problem: None,
            queue_position: 0,
            forced: false,
            group: None,
            superseded_by: None,
            superseded_by_update: false,
            waiting_in: None,
            leftover_in: None,
            root: None,
            unfinished_dir: None,
            low_space_on: None,
            reservation: None,
            all_skipped: false,
            trackers: Vec::new(),
            tracker_seeds: None,
            tracker_leechers: None,
            download_limit: 0,
            upload_limit: 0,
            seeding_secs: 0,
            library_bytes: 0,
        }
    }

    #[test]
    fn revisions_and_dedup() {
        let store = Store::new();
        let (snap, mut rx) = store.subscribe(None);
        assert_eq!(snap.revision, 0);
        store.apply(vec![summary("a", 1)], vec![]);
        store.apply(vec![summary("a", 1)], vec![]); // unchanged: no revision
        store.apply(vec![summary("a", 2)], vec![]);
        store.apply(vec![], vec![Key::new(1, "missing")]); // nothing to remove: no revision
        store.apply(vec![], vec![Key::new(1, "a")]);
        let revs: Vec<u64> =
            std::iter::from_fn(|| rx.try_recv().ok().map(|p| p.revision)).collect();
        assert_eq!(revs, [1, 2, 3]);
        assert_eq!(store.revision(), 3);
        assert_eq!(
            store.list(None),
            [] as [apitorrent_types::TorrentSummary; 0]
        );
    }

    #[test]
    fn spaces_are_apart() {
        let store = Store::new();
        let other = TorrentSummary {
            space: 2,
            ..summary("a", 5)
        };
        store.apply(vec![summary("a", 1), other.clone()], vec![]);
        assert_eq!(store.list(None).len(), 2, "the same id in two spaces");
        assert_eq!(store.list(Some(2)), std::slice::from_ref(&other));
        let (snap, mut rx) = store.subscribe(Some(1));
        assert_eq!(snap.torrents.len(), 1);
        store.apply(vec![], vec![Key::new(2, "a")]);
        let patch = rx.try_recv().unwrap();
        assert!(patch.for_space(Some(1)).is_none(), "nothing about space 1");
        assert_eq!(
            patch.for_space(Some(2)).unwrap().removed,
            [Key::new(2, "a")]
        );
        assert_eq!(store.get(&Key::new(1, "a")).unwrap().peers, 1);
    }

    #[test]
    fn space_stats_aggregates_per_space() {
        let store = Store::new();
        store.apply(
            vec![
                TorrentSummary {
                    space: 1,
                    state: TorrentState::Downloading,
                    download_rate: 1_000,
                    upload_rate: 200,
                    ..summary("a", 1)
                },
                TorrentSummary {
                    space: 1,
                    state: TorrentState::Error,
                    ..summary("b", 0)
                },
                TorrentSummary {
                    space: 2,
                    state: TorrentState::Seeding,
                    upload_rate: 5_000,
                    ..summary("a", 3)
                },
            ],
            vec![],
        );
        let stats = store.space_stats();
        assert_eq!(
            stats[&1],
            SpaceStats {
                torrents: 2,
                downloading: 1,
                seeding: 0,
                errors: 1,
                download_rate: 1_000,
                upload_rate: 200,
            }
        );
        assert_eq!(
            stats[&2],
            SpaceStats {
                torrents: 1,
                downloading: 0,
                seeding: 1,
                errors: 0,
                download_rate: 0,
                upload_rate: 5_000,
            }
        );
    }
}
