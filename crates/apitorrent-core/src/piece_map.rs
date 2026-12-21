//! The piece map: where a torrent's pieces stand, kept up to date for whoever looks at it.
//!
//! While someone looks, the server keeps the last map and when each piece last changed, so
//! that it can answer with the changes since any revision, whoever asks. A map nobody has
//! asked for in a while is dropped.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;

use apitorrent_engine::{PieceMap, TorrentHandle};
use apitorrent_types::pieces::PieceMapUpdate;

use crate::{Core, CoreError, Key, TorrentId, now_ms};

/// A map isn't read from the engine more often than this, however many look at it.
const FRESH: Duration = Duration::from_millis(500);
/// How long a map is kept after the last look.
const KEEP: Duration = Duration::from_secs(30);

/// The byte that stands for pieces that didn't change (see [`PieceMapUpdate::runs`]). The
/// engine never says it of a piece: a skipped one's availability is always 0.
const UNCHANGED: u8 = 0xFF;

/// The maps being looked at.
#[derive(Debug, Default)]
pub(crate) struct PieceMaps(Mutex<HashMap<TorrentId, Watched>>);

#[derive(Debug)]
struct Watched {
    pieces: Vec<u8>,
    /// For each piece, how long after `base` it last changed, in revisions.
    changed: Vec<u32>,
    base: u64,
    revision: u64,
    seeds: u32,
    read: Instant,
    asked: Instant,
}

impl Watched {
    /// Revisions start at the time, so that they are never those of a map dropped before, even
    /// by an earlier run of the server.
    fn new(map: PieceMap, base: u64) -> Self {
        let now = Instant::now();
        Self {
            changed: vec![0; map.pieces.len()],
            pieces: map.pieces,
            base,
            revision: base,
            seeds: map.seeds,
            read: now,
            asked: now,
        }
    }

    fn update(&mut self, map: PieceMap) {
        self.read = Instant::now();
        self.seeds = map.seeds;
        if map.pieces == self.pieces {
            return;
        }
        self.revision += 1;
        let at = u32::try_from(self.revision - self.base).unwrap_or(u32::MAX);
        for ((old, new), changed) in self
            .pieces
            .iter_mut()
            .zip(map.pieces)
            .zip(&mut self.changed)
        {
            if *old != new {
                *old = new;
                *changed = at;
            }
        }
    }

    /// What changed since a revision, or all of it when that isn't one of this map's.
    fn since(&self, since: Option<u64>) -> PieceMapUpdate {
        let since = since.filter(|s| (self.base..=self.revision).contains(s));
        let runs = match since {
            None => runs(self.pieces.iter().copied()),
            Some(since) => {
                let since = u32::try_from(since - self.base).unwrap_or(u32::MAX);
                runs(
                    self.pieces
                        .iter()
                        .zip(&self.changed)
                        .map(|(&p, &at)| if at > since { p } else { UNCHANGED }),
                )
            }
        };
        PieceMapUpdate {
            revision: self.revision,
            whole: since.is_none(),
            count: u32::try_from(self.pieces.len()).unwrap_or(u32::MAX),
            seeds: self.seeds,
            runs: base64::engine::general_purpose::STANDARD.encode(runs),
        }
    }
}

/// Runs of the same byte: its length in LEB128, then the byte.
fn runs(bytes: impl Iterator<Item = u8>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut end = |value: u8, mut len: u32| {
        while len >= 0x80 {
            out.push(len.to_le_bytes()[0] | 0x80);
            len >>= 7;
        }
        out.push(len.to_le_bytes()[0]);
        out.push(value);
    };
    let mut run: Option<(u8, u32)> = None;
    for b in bytes {
        match &mut run {
            Some((value, len)) if *value == b => *len += 1,
            _ => {
                if let Some((value, len)) = run.replace((b, 1)) {
                    end(value, len);
                }
            }
        }
    }
    if let Some((value, len)) = run {
        end(value, len);
    }
    out
}

impl PieceMaps {
    fn get(&self, id: &TorrentId, since: Option<u64>, fresh: bool) -> Option<PieceMapUpdate> {
        let mut maps = self.0.lock().expect("piece maps lock poisoned");
        let map = maps.get_mut(id)?;
        if fresh && map.read.elapsed() > FRESH {
            return None;
        }
        map.asked = Instant::now();
        Some(map.since(since))
    }

    fn put(&self, id: &TorrentId, map: PieceMap) {
        let mut maps = self.0.lock().expect("piece maps lock poisoned");
        match maps.get_mut(id) {
            Some(old) if old.pieces.len() == map.pieces.len() => old.update(map),
            _ => {
                let base = u64::try_from(now_ms()).unwrap_or(0);
                maps.insert(id.clone(), Watched::new(map, base));
            }
        }
    }

    /// Let go of the maps nobody looks at any more.
    pub(crate) fn tidy(&self) {
        let mut maps = self.0.lock().expect("piece maps lock poisoned");
        if !maps.is_empty() {
            maps.retain(|_, m| m.asked.elapsed() < KEEP);
            if maps.is_empty() {
                *maps = HashMap::new();
            }
        }
    }
}

impl Core {
    /// Where a torrent's pieces stand: what changed since `since`, a revision an earlier answer
    /// gave, or all of them. `None` while that isn't known: its files are being checked, or it
    /// still waits for its metadata.
    pub async fn piece_map(
        &self,
        key: &Key,
        since: Option<u64>,
    ) -> Result<Option<PieceMapUpdate>, CoreError> {
        let Some(handle) = self.piece_handle(key)? else {
            return Ok(None);
        };
        let maps = &self.inner.piece_maps;
        if let Some(answer) = maps.get(&key.id, since, true) {
            return Ok(Some(answer));
        }
        let Some(map) = handle.piece_map().await else {
            return Ok(None);
        };
        maps.put(&key.id, map);
        Ok(maps.get(&key.id, since, false))
    }

    /// Where a torrent's pieces stand now. `None` as for [`Core::piece_map`].
    pub(crate) async fn pieces(&self, key: &Key) -> Result<Option<PieceMap>, CoreError> {
        match self.piece_handle(key)? {
            Some(handle) => Ok(handle.piece_map().await),
            None => Ok(None),
        }
    }

    /// `None` for a magnet link that still waits for its metadata.
    fn piece_handle(&self, key: &Key) -> Result<Option<TorrentHandle>, CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        match torrents.get(key) {
            Some(e) => Ok(Some(e.handle.clone())),
            None if self.inner.store.get(key).is_some() => Ok(None),
            None => Err(CoreError::NotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pieces: &[u8]) -> PieceMap {
        PieceMap {
            pieces: pieces.to_vec(),
            seeds: 1,
        }
    }

    /// Apply an answer to what a client has, as the web UI does.
    fn apply(have: &mut Vec<u8>, u: &PieceMapUpdate) {
        if u.whole {
            *have = vec![UNCHANGED; u.count as usize];
        }
        let runs = base64::engine::general_purpose::STANDARD
            .decode(&u.runs)
            .unwrap();
        let (mut at, mut i) = (0, 0);
        while i < runs.len() {
            let (mut len, mut shift) = (0usize, 0);
            loop {
                let b = runs[i];
                i += 1;
                len |= usize::from(b & 0x7f) << shift;
                shift += 7;
                if b < 0x80 {
                    break;
                }
            }
            if runs[i] != UNCHANGED {
                have[at..at + len].fill(runs[i]);
            }
            i += 1;
            at += len;
        }
        assert_eq!(at, have.len());
    }

    #[test]
    fn run_lengths() {
        assert!(runs([].into_iter()).is_empty());
        assert_eq!(runs([7, 7, 9].into_iter()), [2, 7, 1, 9]);
        assert_eq!(runs(vec![5; 127].into_iter()), [127, 5]);
        assert_eq!(runs(vec![5; 300].into_iter()), [0xAC, 0x02, 5]);
    }

    #[test]
    fn everyone_gets_what_they_miss() {
        let mut watched = Watched::new(map(&[0; 1000]), 1_000_000);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let first = watched.since(None);
        apply(&mut a, &first);
        assert!(first.whole);

        let mut now = [0; 1000];
        now[300] = 0x80;
        watched.update(map(&now));
        let second = watched.since(Some(first.revision));
        assert!(!second.whole && second.revision == first.revision + 1);
        apply(&mut b, &watched.since(None));
        assert_eq!(b, now);

        now[300] = 0x40;
        now[999] = 3;
        watched.update(map(&now));
        // A is two behind, and B one.
        apply(&mut a, &watched.since(Some(first.revision)));
        apply(&mut b, &watched.since(Some(second.revision)));
        assert_eq!((a.as_slice(), b.as_slice()), (&now[..], &now[..]));

        // Nothing new: the same revision, and one run.
        let same = watched.revision;
        watched.update(map(&now));
        let none = watched.since(Some(same));
        assert_eq!((none.revision, none.runs.len()), (same, 4));
        // A revision of another map (from before a restart, say) gets everything.
        assert!(watched.since(Some(5)).whole);
        assert!(watched.since(Some(same + 1)).whole);
    }

    /// What a page has to receive, for the largest torrents.
    #[test]
    fn stays_small_at_a_hundred_thousand_pieces() {
        // The worst there is: every piece unlike its neighbours.
        let worst: Vec<u8> = (0..100_000u32).map(|i| (i % 50) as u8).collect();
        let mut watched = Watched::new(map(&worst), 1);
        assert!(watched.since(None).runs.len() <= 270_000);
        // A second's work at 100 MiB/s, in pieces of 1 MiB.
        let mut next = worst;
        for i in 0..100 {
            next[i * 991] = 0x80;
        }
        watched.update(map(&next));
        assert!(watched.since(Some(1)).runs.len() < 1_200);
        // One that is complete.
        let done = Watched::new(map(&vec![0x80; 100_000]), 1);
        assert_eq!(done.since(None).runs.len(), 8);
    }
}
