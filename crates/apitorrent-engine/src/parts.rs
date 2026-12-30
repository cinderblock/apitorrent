//! The part store: bytes of unwanted files that arrive as part of a piece the torrent
//! still needs.
//!
//! A piece at a file boundary can hold the end of a wanted file and the start of an
//! unwanted one. The whole piece has to be downloaded and verified, but the unwanted
//! file's bytes must not appear in the save directory. They go here instead, so the piece
//! stays verifiable and seedable.
//!
//! # Format
//!
//! One file per torrent:
//!
//! ```text
//! header   magic "APTPARTS", version u32, piece_length u64, piece_count u32 (little endian)
//! table    piece_count × u32: slot index + 1, or 0 when the piece has no slot
//! (padding to a 4 KiB boundary)
//! slots    piece_length bytes each, holding a piece's bytes at their in-piece offsets
//! ```
//!
//! Only the ranges that belong to unwanted files count; the rest of a slot is usually sparse
//! or zero. A slot's data is written and flushed before its table entry, so a
//! crash can only lose a slot, never leave a table entry pointing at garbage. Resume
//! validation then notices the missing slot and drops the piece.

use apitorrent_text::text;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::filepool::{FilePool, Key};
use crate::storage::{long_path, open_or_create, read_exact_at, set_sparse, write_all_at};

const MAGIC: &[u8; 8] = b"APTPARTS";
const VERSION: u32 = 1;
const HEADER_SIZE: usize = 8 + 4 + 8 + 4;
const HEADER_LEN: u64 = HEADER_SIZE as u64;
const ALIGN: u64 = 4096;

#[derive(Debug)]
struct State {
    /// The file on disk is ours: it has this torrent's shape and its table is loaded.
    ours: bool,
    /// The file couldn't be opened when the store was (too many open files, say). It is
    /// loaded on the first write rather than replaced, so its slots aren't lost.
    unopened: bool,
    /// Written since the last flush.
    dirty: bool,
    /// The slot of each piece that has one. Few do: only those shared with a skipped file.
    table: BTreeMap<u32, u32>,
    free: BTreeSet<u32>,
    slot_count: u32,
}

impl State {
    fn adopt(&mut self, table: BTreeMap<u32, u32>) {
        let used: BTreeSet<u32> = table.values().copied().collect();
        self.slot_count = used.last().map_or(0, |&s| s + 1);
        self.free = (0..self.slot_count).filter(|s| !used.contains(s)).collect();
        self.table = table;
        self.ours = true;
        self.unopened = false;
    }
}

/// One torrent's part store. Safe to use from several disk threads at once: slot I/O runs
/// without the lock, which only guards the table. The file is opened through the
/// session's [`FilePool`].
#[derive(Debug)]
pub struct PartFile {
    path: PathBuf,
    piece_length: u64,
    piece_count: u32,
    pool: Arc<FilePool>,
    key: Key,
    state: Mutex<State>,
}

impl PartFile {
    /// Bytes of heap memory it owns: its path and slot table.
    pub fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let state = self.state.lock().expect("part file lock poisoned");
        heap::path(&self.path) + heap::btree_map(&state.table) + heap::btree_set(&state.free)
    }

    /// Open the part store at `path`, or prepare an empty one. The file is only created on
    /// the first write. A file with a different shape (another torrent's, or a damaged
    /// one) is treated as empty and replaced on the first write.
    pub fn open(path: &Path, piece_length: u64, piece_count: u32, pool: Arc<FilePool>) -> Self {
        let path = long_path(path);
        let key = (pool.next_id(), 0);
        let mut state = State {
            ours: false,
            unopened: false,
            dirty: false,
            table: BTreeMap::new(),
            free: BTreeSet::new(),
            slot_count: 0,
        };
        match Self::load(&path, piece_length, piece_count) {
            Ok(Some((file, table))) => {
                state.adopt(table);
                pool.insert(key, Arc::new(file));
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not open the part store; trying again on the first write");
                state.unopened = true;
            }
        }
        Self {
            path,
            piece_length,
            piece_count,
            pool,
            key,
            state: Mutex::new(state),
        }
    }

    /// The store's file and table. `Ok(None)` when there is no file or it isn't ours (a
    /// damaged one, or another torrent's); `Err` only when it couldn't be opened.
    fn load(
        path: &Path,
        piece_length: u64,
        piece_count: u32,
    ) -> io::Result<Option<(File, BTreeMap<u32, u32>)>> {
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut header = [0u8; HEADER_SIZE];
        if read_exact_at(&file, &mut header, 0).is_err() {
            return Ok(None);
        }
        let version = u32::from_le_bytes(header[8..12].try_into().expect("4 bytes"));
        let len = u64::from_le_bytes(header[12..20].try_into().expect("8 bytes"));
        let count = u32::from_le_bytes(header[20..24].try_into().expect("4 bytes"));
        if &header[..8] != MAGIC
            || version != VERSION
            || len != piece_length
            || count != piece_count
        {
            return Ok(None);
        }
        let mut raw = vec![0u8; piece_count as usize * 4];
        if read_exact_at(&file, &mut raw, HEADER_LEN).is_err() {
            return Ok(None);
        }
        let entries = raw.as_chunks::<4>().0.iter();
        let table = (0..)
            .zip(entries.map(|c| u32::from_le_bytes(*c)))
            .filter_map(|(piece, entry)| Some((piece, entry.checked_sub(1)?)))
            .collect();
        Ok(Some((file, table)))
    }

    /// Where the store's file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn slots_start(&self) -> u64 {
        (HEADER_LEN + u64::from(self.piece_count) * 4).next_multiple_of(ALIGN)
    }

    fn slot_offset(&self, slot: u32) -> u64 {
        self.slots_start() + u64::from(slot) * self.piece_length
    }

    /// Whether the piece has a slot.
    pub fn contains(&self, piece: u32) -> bool {
        let state = self.state.lock().expect("parts lock poisoned");
        state.table.contains_key(&piece)
    }

    /// The pieces that have a slot.
    pub fn pieces(&self) -> Vec<u32> {
        let state = self.state.lock().expect("parts lock poisoned");
        state.table.keys().copied().collect()
    }

    /// Read `buf.len()` bytes at `offset` within `piece`.
    pub fn read(&self, piece: u32, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let (file, slot) = {
            let state = self.state.lock().expect("parts lock poisoned");
            match state.table.get(&piece) {
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        text!("piece {piece} is not in the part store", piece),
                    ));
                }
                Some(&slot) => (self.handle()?, slot),
            }
        };
        read_exact_at(&file, buf, self.slot_offset(slot) + offset)
    }

    /// Write `data` at `offset` within `piece`, giving the piece a slot if it has none.
    pub fn write(&self, piece: u32, offset: u64, data: &[u8]) -> io::Result<()> {
        debug_assert!(offset + data.len() as u64 <= self.piece_length);
        let (file, slot, new) = {
            let mut state = self.state.lock().expect("parts lock poisoned");
            let file = self.file(&mut state)?;
            state.dirty = true;
            match state.table.get(&piece) {
                None => {
                    let slot = if let Some(s) = state.free.pop_first() {
                        s
                    } else {
                        state.slot_count += 1;
                        state.slot_count - 1
                    };
                    // Reserved in memory at once, so a concurrent write to the same piece
                    // uses the same slot. On disk the entry comes after the data.
                    state.table.insert(piece, slot);
                    (file, slot, true)
                }
                Some(&slot) => (file, slot, false),
            }
        };
        let result = write_all_at(&file, data, self.slot_offset(slot) + offset).and_then(|()| {
            if new {
                file.sync_data()?;
                write_all_at(
                    &file,
                    &(slot + 1).to_le_bytes(),
                    HEADER_LEN + u64::from(piece) * 4,
                )?;
            }
            Ok(())
        });
        if new && result.is_err() {
            let mut state = self.state.lock().expect("parts lock poisoned");
            state.table.remove(&piece);
            state.free.insert(slot);
        }
        result
    }

    /// Drop a piece's slot. The space is reused by later writes.
    pub fn remove(&self, piece: u32) -> io::Result<()> {
        let mut state = self.state.lock().expect("parts lock poisoned");
        let Some(&slot) = state.table.get(&piece) else {
            return Ok(());
        };
        let file = self.handle()?;
        state.dirty = true;
        write_all_at(
            &file,
            &0u32.to_le_bytes(),
            HEADER_LEN + u64::from(piece) * 4,
        )?;
        state.table.remove(&piece);
        state.free.insert(slot);
        // Shrink when the last slots are free, and delete the file once it's empty.
        while state.slot_count > 0 {
            let last = state.slot_count - 1;
            if !state.free.remove(&last) {
                break;
            }
            state.slot_count = last;
        }
        if state.slot_count == 0 {
            state.ours = false;
            state.dirty = false;
            state.free.clear();
            drop(file);
            self.pool.remove(self.key);
            std::fs::remove_file(&self.path).or_else(ignore_missing)?;
        } else {
            file.set_len(self.slot_offset(state.slot_count))?;
        }
        Ok(())
    }

    /// Delete the store and everything in it.
    pub fn delete(&self) -> io::Result<()> {
        let mut state = self.state.lock().expect("parts lock poisoned");
        self.pool.remove(self.key);
        state.ours = false;
        state.unopened = false;
        state.dirty = false;
        state.table.clear();
        state.free.clear();
        state.slot_count = 0;
        std::fs::remove_file(&self.path).or_else(ignore_missing)
    }

    /// Whether something was written since the last flush.
    pub fn is_dirty(&self) -> bool {
        let state = self.state.lock().expect("parts lock poisoned");
        state.ours && state.dirty
    }

    /// Flush what was written since the last flush.
    pub fn sync(&self) -> io::Result<()> {
        let file = {
            let mut state = self.state.lock().expect("parts lock poisoned");
            if !state.ours || !std::mem::take(&mut state.dirty) {
                return Ok(());
            }
            match self.handle() {
                Ok(f) => f,
                Err(e) => {
                    state.dirty = true;
                    return Err(e);
                }
            }
        };
        let result = file.sync_data();
        if result.is_err() {
            self.state.lock().expect("parts lock poisoned").dirty = true;
        }
        result
    }

    /// The open file, opened again if the pool closed it. Only for a store that is ours.
    fn handle(&self) -> io::Result<Arc<File>> {
        if let Some(f) = self.pool.get(self.key) {
            return Ok(f);
        }
        let f = Arc::new(OpenOptions::new().read(true).write(true).open(&self.path)?);
        self.pool.insert(self.key, f.clone());
        Ok(f)
    }

    /// The file for a write, created if there is none.
    fn file(&self, state: &mut State) -> io::Result<Arc<File>> {
        if state.ours {
            return self.handle();
        }
        if state.unopened {
            // It couldn't be opened before; load it now rather than replace it.
            if let Some((file, table)) =
                Self::load(&self.path, self.piece_length, self.piece_count)?
            {
                state.adopt(table);
                let file = Arc::new(file);
                self.pool.insert(self.key, file.clone());
                return Ok(file);
            }
            state.unopened = false;
        }
        // Replaces whatever is there: a damaged store or another torrent's.
        let file = open_or_create(&self.path)?;
        file.set_len(0)?;
        set_sparse(&file);
        let mut header = Vec::with_capacity(HEADER_SIZE);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&VERSION.to_le_bytes());
        header.extend_from_slice(&self.piece_length.to_le_bytes());
        header.extend_from_slice(&self.piece_count.to_le_bytes());
        write_all_at(&file, &header, 0)?;
        file.set_len(self.slots_start())?;
        let file = Arc::new(file);
        self.pool.insert(self.key, file.clone());
        state.ours = true;
        state.table.clear();
        state.free.clear();
        state.slot_count = 0;
        Ok(file)
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        self.pool.remove(self.key);
    }
}

fn ignore_missing(e: io::Error) -> io::Result<()> {
    if e.kind() == io::ErrorKind::NotFound {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Arc<FilePool> {
        Arc::new(FilePool::new(16))
    }

    #[test]
    fn write_read_reopen_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.parts");
        let p = PartFile::open(&path, 1024, 10, pool());
        assert!(!path.exists(), "created lazily");
        p.write(7, 100, &[7; 50]).unwrap();
        p.write(2, 0, &[2; 1024]).unwrap();
        p.write(7, 900, &[8; 124]).unwrap();
        assert_eq!(p.pieces(), [2, 7]);
        p.sync().unwrap();
        drop(p);

        let p = PartFile::open(&path, 1024, 10, pool());
        let mut buf = [0u8; 50];
        p.read(7, 100, &mut buf).unwrap();
        assert_eq!(buf, [7; 50]);
        let mut buf = [0u8; 124];
        p.read(7, 900, &mut buf).unwrap();
        assert_eq!(buf, [8; 124]);
        assert!(p.read(3, 0, &mut buf).is_err());

        // Piece 2 took slot 1 (7 wrote first); freeing 7 leaves slot 0 for reuse.
        p.remove(7).unwrap();
        assert!(!p.contains(7));
        p.write(4, 0, &[4; 10]).unwrap();
        let mut buf = [0u8; 1024];
        p.read(2, 0, &mut buf).unwrap();
        assert_eq!(buf, [2; 1024], "other slots are untouched");

        p.remove(2).unwrap();
        p.remove(4).unwrap();
        assert!(!path.exists(), "an empty store is deleted");
    }

    #[test]
    fn a_store_of_another_shape_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.parts");
        let p = PartFile::open(&path, 1024, 10, pool());
        p.write(1, 0, &[1; 10]).unwrap();
        drop(p);
        let p = PartFile::open(&path, 2048, 10, pool());
        assert!(p.pieces().is_empty());
        std::fs::write(&path, b"garbage").unwrap();
        let p = PartFile::open(&path, 1024, 10, pool());
        assert!(p.pieces().is_empty());
        p.write(3, 0, &[3; 4]).unwrap();
        let mut buf = [0u8; 4];
        p.read(3, 0, &mut buf).unwrap();
        assert_eq!(buf, [3; 4]);
    }
}
