//! Where the process's memory goes (see [`apitorrent_types::memory`]).
//!
//! The system says how much the process uses, split into private memory and memory backed
//! by files; the counting allocator says how much of the private memory is in Rust's live
//! allocations; V8 and SQLite say what they allocate outside it. The rest of the private
//! memory is what the allocator keeps for reuse, and threads' stacks.
//!
//! Rust's live allocations are then split by owner: each space is charged what its
//! torrents hold (pieces, metadata, live state, connections) and its own plugin instances;
//! the DHT, uTP and the blocklists measure themselves. What no part claims is `heap`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use apitorrent_memory::heap;
use apitorrent_plugin_api::InstanceMemory;
use apitorrent_text::Text;
use apitorrent_types::memory::{MemoryItem, MemoryKind, MemoryPart, MemoryUsage, SpaceMemory};
use apitorrent_types::spaces::SpaceId;

use crate::{Core, Entry, Key};

/// What one torrent of one space holds.
#[derive(Debug, Clone, Copy)]
struct Held<'a> {
    space: SpaceId,
    /// The swarm, whose pieces, live state and connections all its entries share.
    swarm: &'a str,
    pieces: u64,
    state: u64,
    connections: u64,
    /// Which copy of the metadata: entries may share one or each have their own.
    copy: usize,
    metadata: u64,
    /// The core's own record of the entry, and its summary for the web UI: never shared.
    records: u64,
}

/// What the plugins hold, split by whose they are.
#[derive(Debug, Default)]
struct PluginBytes {
    /// By space, for space-aware plugins' instances.
    by_space: HashMap<SpaceId, u64>,
    /// The server-wide instances, by plugin name.
    global: Vec<MemoryItem>,
    /// What every instance holds through Rust's allocator.
    rust: u64,
    /// What every instance's engine holds outside it.
    engine: u64,
}

fn plugin_bytes(instances: &[InstanceMemory]) -> PluginBytes {
    let mut out = PluginBytes::default();
    let mut global: HashMap<&str, u64> = HashMap::new();
    for i in instances {
        let bytes = i.engine + i.rust;
        out.rust += i.rust;
        out.engine += i.engine;
        match i.space {
            Some(s) => *out.by_space.entry(s).or_default() += bytes,
            None => *global.entry(&i.name).or_default() += bytes,
        }
    }
    out.global = global
        .into_iter()
        .map(|(name, bytes)| MemoryItem {
            name: name.to_owned(),
            bytes,
        })
        .collect();
    out.global
        .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Bytes SQLite holds: its page caches, schemas and prepared statements, for every
/// database the process has open.
#[allow(unsafe_code)]
fn sqlite_bytes() -> u64 {
    // SAFETY: a thread-safe read of SQLite's global memory counter; it takes no arguments.
    let used = unsafe { rusqlite::ffi::sqlite3_memory_used() };
    u64::try_from(used).unwrap_or(0)
}

/// The server's own parts, from what was measured.
#[derive(Debug, Default)]
struct Measured {
    resident: Option<u64>,
    private: Option<u64>,
    heap_live: Option<u64>,
    sqlite: u64,
    /// Bytes outside Rust's allocator that the parts count (plugins' engines).
    engine: u64,
    /// Bytes in Rust's allocator that the spaces and parts count.
    rust_counted: u64,
    other_spaces: u64,
    plugins: Vec<MemoryItem>,
    dht: u64,
    utp: u64,
    blocklist: u64,
}

impl Measured {
    fn parts(self) -> Vec<MemoryPart> {
        let Some(resident) = self.resident else {
            return Vec::new();
        };
        let part = |kind, bytes| MemoryPart {
            kind,
            bytes,
            items: Vec::new(),
        };
        let plugins: u64 = self.plugins.iter().map(|i| i.bytes).sum();
        let mut parts = vec![
            part(MemoryKind::OtherSpaces, self.other_spaces),
            MemoryPart {
                kind: MemoryKind::Plugins,
                bytes: plugins,
                items: self.plugins,
            },
            part(MemoryKind::Dht, self.dht),
            part(MemoryKind::Utp, self.utp),
            part(MemoryKind::Blocklist, self.blocklist),
            part(MemoryKind::Database, self.sqlite),
        ];
        let outside = self.engine + self.sqlite;
        match (self.heap_live, self.private) {
            (Some(live), Some(private)) => {
                parts.push(part(
                    MemoryKind::Heap,
                    live.saturating_sub(self.rust_counted),
                ));
                parts.push(part(
                    MemoryKind::Allocator,
                    private.saturating_sub(live + outside),
                ));
                parts.push(part(MemoryKind::Program, resident.saturating_sub(private)));
            }
            (Some(live), None) => {
                parts.push(part(
                    MemoryKind::Heap,
                    live.saturating_sub(self.rust_counted),
                ));
                parts.push(part(
                    MemoryKind::Unmeasured,
                    resident.saturating_sub(live + outside),
                ));
            }
            (None, _) => parts.push(part(
                MemoryKind::Unmeasured,
                resident.saturating_sub(self.rust_counted + outside),
            )),
        }
        parts
    }
}

/// Physical memory the process uses, in bytes, where the system says.
pub fn process_memory() -> Option<u64> {
    apitorrent_memory::process().map(|p| p.resident)
}

impl Core {
    /// The process's memory: what the torrents and plugin `instances` of `spaces` hold of
    /// it, with `here` first, and the server's own parts. Only those spaces are named: pass
    /// the ones the caller may use; the rest are counted together.
    pub async fn memory_usage(
        &self,
        here: SpaceId,
        spaces: &[SpaceId],
        instances: &[InstanceMemory],
    ) -> MemoryUsage {
        let names: Vec<(SpaceId, String)> = self
            .spaces()
            .into_iter()
            .filter(|s| spaces.contains(&s.id))
            .map(|s| (s.id, s.name))
            .collect();
        let session = &self.inner.session;
        let engine = session.heap().await;
        let plugins = plugin_bytes(instances);
        let summaries = self.inner.store.heap_by_key();
        let (spaces, counts) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let held = torrents.iter().map(|(k, e)| {
                let heap = e.handle.heap();
                Held {
                    space: k.space,
                    swarm: &k.id,
                    pieces: heap.pieces,
                    state: heap.state,
                    connections: heap.connections,
                    copy: Arc::as_ptr(&e.torrent).addr(),
                    metadata: e.metadata_bytes + e.torrent.info.memory_size() as u64,
                    records: record_bytes(k, e) + summaries.get(k).copied().unwrap_or(0),
                }
            });
            by_space(here, names, held)
        };
        let (mut spaces, counts) = (spaces, counts);
        let mut hidden_plugins = 0;
        for (space, bytes) in &plugins.by_space {
            match spaces.iter_mut().find(|s| s.id == *space) {
                Some(s) => s.plugins += bytes,
                None => hidden_plugins += bytes,
            }
        }
        let process = apitorrent_memory::process();
        let dht = engine.dht.unwrap_or(0);
        let measured = Measured {
            resident: process.map(|p| p.resident),
            private: process.and_then(|p| p.private),
            heap_live: apitorrent_memory::heap_live(),
            sqlite: sqlite_bytes(),
            engine: plugins.engine,
            rust_counted: counts.visible
                + counts.hidden
                + plugins.rust
                + dht
                + engine.utp
                + engine.filter,
            other_spaces: counts.hidden + hidden_plugins,
            plugins: plugins.global,
            dht,
            utp: engine.utp,
            blocklist: engine.filter,
        };
        MemoryUsage {
            process: process.map(|p| p.resident),
            pieces_used: session.memory_used(),
            pieces_limit: session.memory_limit(),
            shared: spaces.iter().map(|s| s.total() - s.plugins).sum::<u64>() > counts.visible,
            server: measured.parts(),
            spaces,
        }
    }
}

/// Heap bytes of the core's own record of a torrent in a space (the metadata aside): its
/// slot in the torrents map and what the record owns.
fn record_bytes(key: &Key, e: &Entry) -> u64 {
    let strings = |v: &Vec<String>| heap::vec(v) + v.iter().map(heap::string).sum::<u64>();
    let files = &e.files;
    let numbered =
        |v: &Vec<(u32, String)>| heap::vec(v) + v.iter().map(|(_, s)| heap::string(s)).sum::<u64>();
    (size_of::<(Key, Entry)>() as u64) * 8 / 7
        + heap::string(&key.id)
        + heap::path(&e.save_path)
        + heap::vec(&e.trackers)
        + e.trackers.iter().map(strings).sum::<u64>()
        + heap::vec(&e.placed)
        + e.label.as_ref().map_or(0, heap::string)
        + strings(&e.tags)
        + heap::vec(&e.file_priorities)
        + e.file_paths
            .as_ref()
            .map_or(0, |p| heap::vec(p) + p.iter().map(strings).sum::<u64>())
        + heap::vec(&files.sequential)
        + heap::vec(&files.stay)
        + numbered(&files.moved)
        + numbered(&files.strays)
        + numbered(&files.unfinished)
        + files.name.as_ref().map_or(0, heap::string)
        + heap::map(&e.move_errors)
        + e.move_errors.values().map(Text::heap_size).sum::<u64>()
        + e.move_error.as_ref().map_or(0, Text::heap_size)
}

/// What the spaces' torrents hold together, with memory shared between entries counted
/// once.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    /// What the named spaces hold.
    visible: u64,
    /// What the other spaces hold besides that.
    hidden: u64,
}

/// Add up `held` for each of the named spaces, `here` first and then the largest, and the
/// bytes the named and the other spaces hold, with shared memory counted once.
fn by_space<'a>(
    here: SpaceId,
    names: Vec<(SpaceId, String)>,
    held: impl Iterator<Item = Held<'a>>,
) -> (Vec<SpaceMemory>, Counts) {
    let mut spaces: HashMap<SpaceId, SpaceMemory> = names
        .into_iter()
        .map(|(id, name)| {
            let empty = SpaceMemory {
                id,
                name,
                pieces: 0,
                metadata: 0,
                torrents: 0,
                connections: 0,
                plugins: 0,
            };
            (id, empty)
        })
        .collect();
    // The named spaces first, so what they share with the others is theirs.
    let (visible, hidden): (Vec<Held>, Vec<Held>) =
        held.partition(|h| spaces.contains_key(&h.space));
    let mut counts = Counts::default();
    let (mut swarms, mut copies) = (HashSet::new(), HashSet::new());
    let mut once = |h: &Held<'a>| {
        let mut bytes = h.records;
        if swarms.insert(h.swarm) {
            bytes += h.pieces + h.state + h.connections;
        }
        if copies.insert(h.copy) {
            bytes += h.metadata;
        }
        bytes
    };
    for h in &visible {
        let s = spaces.get_mut(&h.space).expect("partitioned by it");
        s.pieces += h.pieces;
        s.metadata += h.metadata;
        s.torrents += h.state + h.records;
        s.connections += h.connections;
        counts.visible += once(h);
    }
    for h in &hidden {
        counts.hidden += once(h);
    }
    let mut spaces: Vec<SpaceMemory> = spaces.into_values().collect();
    spaces.sort_by(|a, b| {
        (b.id == here)
            .cmp(&(a.id == here))
            .then(b.total().cmp(&a.total()))
            .then_with(|| a.name.cmp(&b.name))
    });
    (spaces, counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(space: SpaceId, swarm: &str, pieces: u64, copy: usize, metadata: u64) -> Held<'_> {
        Held {
            space,
            swarm,
            pieces,
            state: 1,
            connections: 2,
            copy,
            metadata,
            records: 3,
        }
    }

    #[test]
    fn spaces_are_added_up_and_shared_memory_counts_once() {
        let names = vec![(1, "One".into()), (2, "Two".into()), (3, "Three".into())];
        let (spaces, counts) = by_space(
            2,
            names,
            [
                held(1, "a", 100, 1, 10),
                // The same torrent in two spaces: one swarm, each with its own metadata.
                held(2, "a", 100, 2, 10),
                held(3, "b", 500, 3, 5),
                // And one sharing a copy of the metadata.
                held(1, "b", 500, 3, 5),
                // A space the caller may not use, sharing a swarm with a named one.
                held(9, "c", 7000, 4, 7000),
                held(9, "a", 100, 5, 10),
            ]
            .into_iter(),
        );
        let got: Vec<(SpaceId, u64, u64, u64, u64)> = spaces
            .iter()
            .map(|s| (s.id, s.pieces, s.metadata, s.torrents, s.connections))
            .collect();
        // The current space first, then the largest.
        assert_eq!(
            got,
            [(2, 100, 10, 4, 2), (1, 600, 15, 8, 4), (3, 500, 5, 4, 2)]
        );
        // Swarms a and b once (pieces, state, connections), metadata copies 1, 2 and 3,
        // and every entry's own records.
        assert_eq!(counts.visible, (100 + 3) + 10 + 10 + (500 + 3) + 5 + 4 * 3);
        // Space 9's swarm c and its own records and metadata; swarm a is counted already.
        assert_eq!(counts.hidden, (7000 + 3) + 7000 + 10 + 2 * 3);
    }

    #[test]
    fn parts_add_up_to_the_process() {
        let m = Measured {
            resident: Some(1000),
            private: Some(800),
            heap_live: Some(500),
            sqlite: 20,
            engine: 100,
            rust_counted: 300,
            other_spaces: 0,
            plugins: vec![MemoryItem {
                name: "RSS".into(),
                bytes: 130,
            }],
            dht: 40,
            utp: 10,
            blocklist: 5,
        };
        let parts = m.parts();
        let get = |k| parts.iter().find(|p| p.kind == k).unwrap().bytes;
        assert_eq!(get(MemoryKind::Heap), 200);
        assert_eq!(get(MemoryKind::Allocator), 800 - 500 - 100 - 20);
        assert_eq!(get(MemoryKind::Program), 200);
        assert!(parts.iter().all(|p| p.kind != MemoryKind::Unmeasured));
    }

    #[test]
    fn without_a_counting_allocator_the_rest_is_unmeasured() {
        let m = Measured {
            resident: Some(1000),
            private: Some(800),
            heap_live: None,
            sqlite: 20,
            engine: 100,
            rust_counted: 300,
            ..Measured::default()
        };
        let parts = m.parts();
        let get = |k| parts.iter().find(|p| p.kind == k).map(|p| p.bytes);
        assert_eq!(get(MemoryKind::Unmeasured), Some(1000 - 300 - 120));
        assert_eq!(get(MemoryKind::Heap), None);
        assert!(Measured::default().parts().is_empty());
    }
}
