//! Other clients' part stores, read only: where they keep the bytes of skipped files that
//! share a piece with a wanted one. An imported torrent's shared pieces are filled in from
//! there, so they aren't downloaded again.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use apitorrent_metainfo::InfoHashes;

use crate::layout::Layout;
use crate::storage::{found, long_path, read_exact_at};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// libtorrent's (qBittorrent and Deluge): a header of big-endian `u32`s (piece count,
    /// piece length, then each piece's slot, or all ones for none), padded to a multiple of
    /// 1024 bytes, and then the slots.
    Libtorrent,
    /// µTorrent's and BitTorrent's: a little-endian `u32` for each piece, its slot + 1 or 0
    /// for none, and then the slots. There is no official description: this is what
    /// µTorrent 3.6.0 writes.
    Utorrent,
}

/// Another client's part store for a torrent, which may not be there. Its slots are a piece
/// long each. One holds a piece's bytes at their offsets in the piece, and only those of
/// skipped files mean anything.
#[derive(Debug)]
pub struct ForeignParts {
    path: PathBuf,
    format: Format,
}

impl ForeignParts {
    /// Where the clients would keep a torrent's: see [`Self::names`].
    pub fn of(
        save: &Path,
        folder: Option<&str>,
        hashes: &InfoHashes,
        layout: &Layout,
    ) -> Vec<Self> {
        let of = |name: Vec<String>| {
            let format = if name.len() == 1 {
                Format::Libtorrent
            } else {
                Format::Utorrent
            };
            let path = name.iter().fold(save.to_path_buf(), |p, n| p.join(n));
            Self {
                path: long_path(&path),
                format,
            }
        };
        let names = Self::names(folder, hashes, layout);
        names.into_iter().map(of).collect()
    }

    /// Their paths in the save directory: libtorrent has one named after the info-hash (the
    /// v2 one, cut to 20 bytes, if there is one), and µTorrent one in the torrent's own
    /// folder, `folder`, named after its size.
    pub fn names(folder: Option<&str>, hashes: &InfoHashes, layout: &Layout) -> Vec<Vec<String>> {
        let v2 = hashes.get_v2().map(|h| h.to_hex()[..40].to_owned());
        let v1 = hashes.get_v1().map(|h| h.to_hex());
        let ids = v2.into_iter().chain(v1);
        let mut out: Vec<Vec<String>> = ids.map(|id| vec![format!(".{id}.parts")]).collect();
        if let Some(folder) = folder {
            let size = layout.total_length();
            out.extend(
                ["uTorrent", "BitTorrent"]
                    .map(|name| vec![folder.to_owned(), format!("~{name}PartFile_{size:X}.dat")]),
            );
        }
        out
    }

    /// Bytes of heap memory it owns.
    pub fn heap_bytes(&self) -> u64 {
        apitorrent_memory::heap::path(&self.path)
    }

    /// The slot of `piece`. `None` when there is no such file, it is another torrent's, or it
    /// lacks the piece.
    pub fn slot(&self, piece: u32, layout: &Layout) -> io::Result<Option<Slot>> {
        let file = match File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let (count, length) = (layout.piece_count(), layout.piece_length());
        let word = |index: u64| -> io::Result<Option<[u8; 4]>> {
            let mut b = [0u8; 4];
            Ok(found(read_exact_at(&file, &mut b, index * 4))?.then_some(b))
        };
        let (slot, slots) = match self.format {
            Format::Libtorrent => {
                let shape = [word(0)?, word(1)?].map(|w| w.map(u32::from_be_bytes));
                if shape != [Some(count), u32::try_from(length).ok()] {
                    return Ok(None);
                }
                let slot = word(2 + u64::from(piece))?.map(u32::from_be_bytes);
                (slot, ((2 + u64::from(count)) * 4).next_multiple_of(1024))
            }
            Format::Utorrent => {
                let slot = word(u64::from(piece))?.map(u32::from_le_bytes);
                (slot.and_then(|s| s.checked_sub(1)), u64::from(count) * 4)
            }
        };
        let Some(slot) = slot.filter(|&s| s < count) else {
            return Ok(None);
        };
        let at = slots + u64::from(slot) * length;
        Ok(Some(Slot { file, at }))
    }
}

/// One piece's place in a [`ForeignParts`].
#[derive(Debug)]
pub struct Slot {
    file: File,
    at: u64,
}

impl Slot {
    /// Read `buf.len()` bytes at `offset` within the piece.
    pub fn read(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        read_exact_at(&self.file, buf, self.at + offset)
    }
}
