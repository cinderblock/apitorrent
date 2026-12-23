//! An info dictionary whose piece hashes can leave memory while nothing needs them.
//!
//! The v1 piece hashes are most of what a torrent's metadata takes, and a torrent that only
//! seeds hardly ever needs them: they check pieces, and answer peers that ask for the
//! metadata. Once a torrent is [shelved](Dictionary::shelve), its dictionary is read back
//! from where it is stored when something needs it, and stays only while in use or
//! [kept](Dictionary::keep). The rest of the dictionary (names, sizes) always stays, so
//! only the hashes ever wait for a disk.

use std::io;
use std::ops::{Deref, Range};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use apitorrent_bencode::DecodeOptions;

use crate::hash::{InfoHashes, Sha1Hash, Sha256Hash};

/// Where a shelved torrent's `.torrent` file is stored.
pub trait TorrentSource: Send + Sync {
    /// Read the whole `.torrent` file. Blocks, so it is called off the async runtime.
    fn read(&self) -> io::Result<Vec<u8>>;
}

/// The exact bytes of an info dictionary.
///
/// A box in an `Arc`, not an `Arc<[u8]>`: a `Weak` to that would keep all of its memory.
#[derive(PartialEq, Eq)]
pub struct RawInfo(Box<[u8]>);

impl Deref for RawInfo {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for RawInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RawInfo({} bytes)", self.0.len())
    }
}

/// What stays in memory of a shelved dictionary.
struct Shelf {
    source: Arc<dyn TorrentSource>,
    /// The dictionary with an empty `pieces` string.
    rest: Arc<[u8]>,
    /// The first four bytes of some pieces' hashes, sorted by piece.
    samples: Box<[(u32, [u8; 4])]>,
}

struct Held {
    /// The whole dictionary: until it is shelved, and while it is kept.
    raw: Option<Arc<RawInfo>>,
    /// The copy read last, which may still be in use.
    lent: Weak<RawInfo>,
    keepers: usize,
    shelf: Option<Shelf>,
}

impl Held {
    fn raw(&self) -> Option<Arc<RawInfo>> {
        self.raw.clone().or_else(|| self.lent.upgrade())
    }
}

pub(crate) struct Dictionary {
    len: usize,
    hashes: InfoHashes,
    /// Where the `pieces` string lies: whole hashes, or empty.
    pieces: Range<usize>,
    held: Mutex<Held>,
    /// Taken while reading, so that those who need it at once share one read.
    reading: Mutex<()>,
}

impl Dictionary {
    pub fn new(raw: &[u8], hashes: InfoHashes, pieces: Range<usize>) -> Self {
        Self {
            len: raw.len(),
            hashes,
            pieces,
            held: Mutex::new(Held {
                raw: Some(Arc::new(RawInfo(raw.into()))),
                lent: Weak::new(),
                keepers: 0,
                shelf: None,
            }),
            reading: Mutex::new(()),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        // Every change under the lock is whole, so a panic elsewhere spoils nothing.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn pieces(&self) -> Range<usize> {
        self.pieces.clone()
    }

    /// The dictionary, if it is in memory now. Never blocks on a disk.
    pub fn in_memory(&self) -> Option<Arc<RawInfo>> {
        self.held().raw()
    }

    /// The dictionary, read back if it isn't in memory. It stays there at least as long as
    /// the answer does.
    pub fn raw(&self) -> io::Result<Arc<RawInfo>> {
        if let Some(raw) = self.in_memory() {
            return Ok(raw);
        }
        let _reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        let source = {
            let held = self.held();
            if let Some(raw) = held.raw() {
                return Ok(raw);
            }
            held.shelf
                .as_ref()
                .expect("only a shelved dictionary leaves memory")
                .source
                .clone()
        };
        let raw = Arc::new(self.info_of(&source.read()?)?);
        let mut held = self.held();
        held.lent = Arc::downgrade(&raw);
        if held.keepers > 0 {
            held.raw = Some(raw.clone());
        }
        Ok(raw)
    }

    /// This dictionary out of a `.torrent` file. Another one, or a damaged one, is an error.
    fn info_of(&self, torrent: &[u8]) -> io::Result<RawInfo> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
        let (root, _) = apitorrent_bencode::decode_prefix(torrent, &DecodeOptions::lenient())
            .map_err(|e| bad(&format!("the stored torrent no longer parses: {e}")))?;
        let info = root
            .as_dict()
            .and_then(|root| root.get_dict(b"info"))
            .ok_or_else(|| bad("the stored torrent has no info dictionary"))?
            .raw();
        let same = match self.hashes.get_v1() {
            Some(v1) => Sha1Hash::digest(info) == v1,
            None => self.hashes.get_v2() == Some(Sha256Hash::digest(info)),
        };
        if !same {
            return Err(bad("the stored torrent doesn't match its info-hash"));
        }
        Ok(RawInfo(info.into()))
    }

    /// The names and sizes: the dictionary, or what stays of it, with an empty `pieces`.
    pub fn with_names<T>(&self, f: impl FnOnce(&[u8]) -> T) -> T {
        let held = self.held();
        if let Some(raw) = held.raw() {
            drop(held);
            return f(&raw);
        }
        let rest = held.shelf.as_ref().expect("shelved").rest.clone();
        drop(held);
        f(&rest)
    }

    /// The first bytes of a piece's hash, if they are in memory.
    pub fn sample(&self, piece: usize) -> Option<[u8; 4]> {
        let held = self.held();
        if let Some(raw) = held.raw() {
            let hashes = raw[self.pieces.clone()].as_chunks::<20>().0;
            return hashes.get(piece).map(first_bytes);
        }
        let samples = &held.shelf.as_ref()?.samples;
        let piece = u32::try_from(piece).ok()?;
        let at = samples.binary_search_by_key(&piece, |s| s.0).ok()?;
        Some(samples[at].1)
    }

    pub fn shelve(&self, source: Arc<dyn TorrentSource>, samples: &[u32]) {
        if self.pieces.is_empty() {
            return; // Nothing worth reading back.
        }
        let mut held = self.held();
        if held.shelf.is_some() {
            return;
        }
        let raw = held.raw.clone().expect("whole until it is shelved");
        let hashes = raw[self.pieces.clone()].as_chunks::<20>().0;
        let mut samples: Vec<(u32, [u8; 4])> = samples
            .iter()
            .filter_map(|&p| Some((p, first_bytes(hashes.get(p as usize)?))))
            .collect();
        samples.sort_unstable();
        samples.dedup();
        // `pieces` is written as its length, a colon and the hashes.
        let head = &raw[..self.pieces.start - 1];
        let digits = head.iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let rest = [&head[..head.len() - digits], b"0:", &raw[self.pieces.end..]].concat();
        held.shelf = Some(Shelf {
            source,
            rest: rest.into(),
            samples: samples.into(),
        });
        held.lent = Arc::downgrade(&raw);
        if held.keepers == 0 {
            held.raw = None;
        }
    }

    pub fn keep(self: &Arc<Self>) -> Keep {
        let mut held = self.held();
        held.keepers += 1;
        if held.raw.is_none() {
            held.raw = held.lent.upgrade();
        }
        drop(held);
        Keep(self.clone())
    }

    /// Bytes of memory it takes now.
    pub fn memory_size(&self) -> usize {
        let held = self.held();
        let raw = if held.raw.is_some() || held.lent.strong_count() > 0 {
            self.len
        } else {
            0
        };
        let shelf = held
            .shelf
            .as_ref()
            .map_or(0, |s| s.rest.len() + size_of_val(&*s.samples));
        size_of::<Self>() + raw + shelf
    }
}

fn first_bytes(hash: &[u8; 20]) -> [u8; 4] {
    [hash[0], hash[1], hash[2], hash[3]]
}

impl PartialEq for Dictionary {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.hashes == other.hashes
    }
}

impl Eq for Dictionary {}

impl std::fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Dictionary({} bytes)", self.len)
    }
}

/// While one of these lives, the dictionary stays in memory once something has read it.
/// Making one reads nothing.
#[derive(Debug)]
pub struct Keep(Arc<Dictionary>);

impl Drop for Keep {
    fn drop(&mut self) {
        let mut held = self.0.held();
        held.keepers -= 1;
        if held.keepers == 0 && held.shelf.is_some() {
            held.raw = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::sanitize::Naming;
    use crate::{FileSource, Torrent, TorrentBuilder, Version};

    /// A stored `.torrent` that counts how often it is read.
    struct Stored(Mutex<Vec<u8>>, AtomicUsize);

    impl TorrentSource for Stored {
        fn read(&self) -> io::Result<Vec<u8>> {
            self.1.fetch_add(1, Ordering::Relaxed);
            Ok(self.0.lock().unwrap().clone())
        }
    }

    fn torrent(version: Version, name: &str) -> (Torrent, Arc<Stored>) {
        let bytes = TorrentBuilder::new(name, version)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&["a?"], vec![1; 400_000]))
            .file(FileSource::from_bytes(&["b"], vec![2; 5]))
            .build()
            .unwrap();
        let t = Torrent::from_bytes(&bytes).unwrap();
        (t, Arc::new(Stored(Mutex::new(bytes), AtomicUsize::new(0))))
    }

    #[test]
    fn a_shelved_dictionary_is_read_back_whole() {
        for version in [Version::V1, Version::Hybrid] {
            let (t, stored) = torrent(version, "t");
            let info = &t.info;
            let whole = info.raw().unwrap().to_vec();
            let hash = info.v1_pieces.get(3).unwrap();
            let before = info.memory_size();
            info.shelve(stored.clone(), &[]);
            assert!(info.raw_in_memory().is_none());
            assert!(info.memory_size() < before, "{version:?}");
            assert_eq!(info.raw_len(), whole.len());

            assert_eq!(info.v1_pieces.get(3).unwrap(), hash);
            assert_eq!(info.raw().unwrap()[..], whole[..]);
            assert_eq!(stored.1.load(Ordering::Relaxed), 2, "nothing kept it");
            assert!(info.raw_in_memory().is_none());
        }
    }

    #[test]
    fn what_is_kept_or_in_use_is_read_once() {
        let (t, stored) = torrent(Version::V1, "t");
        let reads = || stored.1.load(Ordering::Relaxed);
        let keep = t.info.keep();
        t.info.shelve(stored.clone(), &[]);
        t.info.raw().unwrap();
        assert_eq!(reads(), 0, "kept from before");
        drop(keep);
        assert!(t.info.raw_in_memory().is_none());

        let keep = t.info.keep();
        assert_eq!(reads(), 0, "keeping reads nothing");
        t.info.raw().unwrap();
        t.info.raw().unwrap();
        assert_eq!(reads(), 1);
        drop(keep);

        let used = t.info.raw().unwrap();
        t.info.v1_pieces.get(0).unwrap();
        assert_eq!(reads(), 2, "shared while in use");
        // One kept meanwhile outlives the use.
        let _keep = t.info.keep();
        drop(used);
        assert!(t.info.raw_in_memory().is_some());
    }

    #[test]
    fn names_and_samples_stay() {
        // A name of dots is replaced by the info-hash, which covers the pieces too.
        for name in ["t", ".."] {
            let (t, stored) = torrent(Version::V1, name);
            let info = &t.info;
            let paths = info.paths(Naming::Verbatim).unwrap();
            let samples: Vec<_> = (0..3).map(|p| info.v1_pieces.sample(p)).collect();
            info.shelve(stored.clone(), &[2, 0, 2, 9_999]);
            assert_eq!(info.paths(Naming::Verbatim).unwrap(), paths);
            assert_eq!(info.exact_name(), name.as_bytes());
            assert_eq!(info.v1_pieces.sample(0), samples[0]);
            assert_eq!(info.v1_pieces.sample(1), None);
            assert_eq!(info.v1_pieces.sample(2), samples[2]);
            assert_eq!(stored.1.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn another_or_a_damaged_torrent_is_an_error() {
        let (t, stored) = torrent(Version::V1, "t");
        t.info.shelve(stored.clone(), &[]);
        *stored.0.lock().unwrap() = torrent(Version::V1, "u").1.0.lock().unwrap().clone();
        assert!(t.info.raw().is_err());
        *stored.0.lock().unwrap() = b"junk".to_vec();
        assert!(t.info.v1_pieces.get(0).is_err());
    }

    #[test]
    fn a_v2_torrent_stays_whole() {
        let (t, stored) = torrent(Version::V2, "t");
        t.info.shelve(stored, &[]);
        assert!(t.info.raw_in_memory().is_some());
    }
}
