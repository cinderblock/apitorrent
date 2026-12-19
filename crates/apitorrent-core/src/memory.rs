//! How much memory the process uses, and what each space's torrents hold of it (see
//! [`apitorrent_types::memory`]).
//!
//! The allocator doesn't know about spaces, so a space is charged only for what belongs to
//! its torrents and can be counted: pieces being downloaded and the metadata. Connections,
//! the DHT, the database, plugins and the program itself stay in `other`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use apitorrent_types::memory::{MemoryUsage, SpaceMemory};
use apitorrent_types::spaces::SpaceId;

use crate::Core;

/// What one torrent of one space holds.
#[derive(Debug, Clone, Copy)]
struct Held<'a> {
    space: SpaceId,
    /// The swarm, whose pieces all its entries share.
    swarm: &'a str,
    pieces: u64,
    /// Which copy of the metadata: entries may share one or each have their own.
    copy: usize,
    metadata: u64,
}

impl Core {
    /// The process's memory, and what the torrents of `spaces` hold of it, with `here`
    /// first. Only those spaces are named: pass the ones the caller may use.
    pub fn memory_usage(&self, here: SpaceId, spaces: &[SpaceId]) -> MemoryUsage {
        let names: Vec<(SpaceId, String)> = self
            .spaces()
            .into_iter()
            .filter(|s| spaces.contains(&s.id))
            .map(|s| (s.id, s.name))
            .collect();
        let process = memory_stats::memory_stats().and_then(|m| u64::try_from(m.physical_mem).ok());
        let session = &self.inner.session;
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let held = torrents.iter().map(|(k, e)| Held {
            space: k.space,
            swarm: &k.id,
            pieces: e.handle.memory_used(),
            copy: Arc::as_ptr(&e.torrent).addr(),
            metadata: e.metadata_bytes,
        });
        let (spaces, once) = by_space(here, names, held);
        MemoryUsage {
            process,
            pieces_used: session.memory_used(),
            pieces_limit: session.memory_limit(),
            shared: spaces.iter().map(SpaceMemory::total).sum::<u64>() > once,
            other: process.map(|p| p.saturating_sub(once)),
            spaces,
        }
    }
}

/// Add up `held` for each of the named spaces, `here` first and then the largest, and the
/// bytes they hold together with shared memory counted once.
fn by_space<'a>(
    here: SpaceId,
    names: Vec<(SpaceId, String)>,
    held: impl Iterator<Item = Held<'a>>,
) -> (Vec<SpaceMemory>, u64) {
    let mut spaces: HashMap<SpaceId, SpaceMemory> = names
        .into_iter()
        .map(|(id, name)| {
            let empty = SpaceMemory {
                id,
                name,
                pieces: 0,
                metadata: 0,
            };
            (id, empty)
        })
        .collect();
    let mut once = 0;
    let (mut swarms, mut copies) = (HashSet::new(), HashSet::new());
    for h in held {
        let Some(s) = spaces.get_mut(&h.space) else {
            continue;
        };
        s.pieces += h.pieces;
        s.metadata += h.metadata;
        if swarms.insert(h.swarm) {
            once += h.pieces;
        }
        if copies.insert(h.copy) {
            once += h.metadata;
        }
    }
    let mut spaces: Vec<SpaceMemory> = spaces.into_values().collect();
    spaces.sort_by(|a, b| {
        (b.id == here)
            .cmp(&(a.id == here))
            .then(b.total().cmp(&a.total()))
            .then_with(|| a.name.cmp(&b.name))
    });
    (spaces, once)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(space: SpaceId, swarm: &str, pieces: u64, copy: usize, metadata: u64) -> Held<'_> {
        Held {
            space,
            swarm,
            pieces,
            copy,
            metadata,
        }
    }

    #[test]
    fn spaces_are_added_up_and_shared_memory_counts_once() {
        let names = vec![(1, "One".into()), (2, "Two".into()), (3, "Three".into())];
        let (spaces, once) = by_space(
            2,
            names,
            [
                held(1, "a", 100, 1, 10),
                // The same torrent in two spaces: one swarm, each with its own metadata.
                held(2, "a", 100, 2, 10),
                held(3, "b", 500, 3, 5),
                // And one sharing a copy of the metadata.
                held(1, "b", 500, 3, 5),
                // A space the caller may not use.
                held(9, "c", 7000, 4, 7000),
            ]
            .into_iter(),
        );
        let got: Vec<(SpaceId, u64, u64)> = spaces
            .iter()
            .map(|s| (s.id, s.pieces, s.metadata))
            .collect();
        // The current space first, then the largest.
        assert_eq!(got, [(2, 100, 10), (1, 600, 15), (3, 500, 5)]);
        assert_eq!(once, 100 + 10 + 10 + 500 + 5);
    }
}
