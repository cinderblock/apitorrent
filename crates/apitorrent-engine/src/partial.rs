//! Pieces a torrent had started when it stopped.
//!
//! The engine writes a piece to its files only once it has verified, so the blocks of a
//! piece still downloading live in memory. A graceful stop saves them here, next to the
//! part store, and the next start picks up where it left off instead of downloading them
//! again. They never go into the torrent's files: unverified bytes would break the rule
//! that lets torrents share files. Whatever is loaded is checked against the piece's hash
//! once the rest of it arrives, like any download.
//!
//! # Format
//!
//! ```text
//! header   magic "APTPARTL", version u32, piece_length u64, piece_count u32,
//!          piece count u32 (little endian)
//! each     piece u32, then a bitmap of its blocks (one bit each, lowest first),
//!          then the bytes of each block whose bit is set, in order
//! ```
//!
//! The file is written beside its final name and renamed into place, so it is either
//! whole or absent. One that doesn't match the torrent's shape is ignored.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use crate::layout::{BLOCK_LEN, Layout};

const MAGIC: &[u8; 8] = b"APTPARTL";
const VERSION: u32 = 1;

/// One started piece: its received blocks' indices, and the piece buffer holding them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub piece: u32,
    pub blocks: Vec<u32>,
    pub data: Vec<u8>,
}

/// Where the started pieces of the torrent whose part store is at `parts` are kept.
pub fn path_for(parts: &Path) -> PathBuf {
    parts.with_extension("partial")
}

/// Save `pieces` at `path`, replacing what was there. With nothing to save, the file is
/// removed.
pub fn save(path: &Path, layout: &Layout, pieces: &[Started]) -> io::Result<()> {
    if pieces.is_empty() {
        return remove(path);
    }
    let tmp = path.with_extension("partial-new");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let written = (|| {
        let mut w = BufWriter::new(File::create(&tmp)?);
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&layout.piece_length().to_le_bytes())?;
        w.write_all(&layout.piece_count().to_le_bytes())?;
        w.write_all(&u32::try_from(pieces.len()).expect("fits").to_le_bytes())?;
        for p in pieces {
            let count = layout.blocks_in_piece(p.piece);
            let mut bitmap = vec![0u8; count.div_ceil(8) as usize];
            for &b in &p.blocks {
                bitmap[(b / 8) as usize] |= 1 << (b % 8);
            }
            w.write_all(&p.piece.to_le_bytes())?;
            w.write_all(&bitmap)?;
            for b in 0..count {
                if bitmap[(b / 8) as usize] & (1 << (b % 8)) != 0 {
                    let at = (b * BLOCK_LEN) as usize;
                    let len = layout.block_size(p.piece, b) as usize;
                    w.write_all(&p.data[at..at + len])?;
                }
            }
        }
        let f = w.into_inner().map_err(io::IntoInnerError::into_error)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)
}

/// The pieces saved at `path`, if it holds any for this layout. A file of another shape
/// or a damaged one gives nothing.
pub fn load(path: &Path, layout: &Layout) -> io::Result<Vec<Started>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    match read(&mut BufReader::new(file), layout) {
        Ok(pieces) => Ok(pieces),
        Err(e)
            if e.kind() == io::ErrorKind::InvalidData
                || e.kind() == io::ErrorKind::UnexpectedEof =>
        {
            tracing::warn!(path = %path.display(), error = %e, "ignoring a damaged file of started pieces");
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Remove the file at `path`, if there is one.
pub fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn read(r: &mut impl Read, layout: &Layout) -> io::Result<Vec<Started>> {
    fn u32_of(r: &mut impl Read) -> io::Result<u32> {
        let mut b = [0u8; 4];
        r.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    let mut len = [0u8; 8];
    let version = u32_of(r)?;
    r.read_exact(&mut len)?;
    let piece_count = u32_of(r)?;
    if &magic != MAGIC
        || version != VERSION
        || u64::from_le_bytes(len) != layout.piece_length()
        || piece_count != layout.piece_count()
    {
        return Err(bad("another torrent's, or another version's"));
    }
    let n = u32_of(r)?;
    if n > piece_count {
        return Err(bad("more pieces than the torrent has"));
    }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let piece = u32_of(r)?;
        if piece >= piece_count {
            return Err(bad("a piece past the end"));
        }
        let count = layout.blocks_in_piece(piece);
        let mut bitmap = vec![0u8; count.div_ceil(8) as usize];
        r.read_exact(&mut bitmap)?;
        let mut data = vec![0u8; layout.piece_size(piece) as usize];
        let mut blocks = Vec::new();
        for b in 0..count {
            if bitmap[(b / 8) as usize] & (1 << (b % 8)) != 0 {
                let at = (b * BLOCK_LEN) as usize;
                let len = layout.block_size(piece, b) as usize;
                r.read_exact(&mut data[at..at + len])?;
                blocks.push(b);
            }
        }
        out.push(Started {
            piece,
            blocks,
            data,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

    fn layout(piece_kib: u64) -> Layout {
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(piece_kib * 1024)
            .file(FileSource::from_bytes(&[], vec![0; 100_000]))
            .build()
            .unwrap();
        Layout::from_info(&Torrent::from_bytes(&bytes).unwrap().info)
    }

    #[test]
    fn saves_and_loads_started_pieces() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_for(&dir.path().join("t.parts"));
        let layout = layout(64);
        // Piece 1 is the short last one (100,000 - 65,536 bytes): its last block is short.
        let mut last = vec![0u8; layout.piece_size(1) as usize];
        let tail = (2 * BLOCK_LEN) as usize;
        last[tail..].fill(9);
        last[..BLOCK_LEN as usize].fill(8);
        let mut first = vec![0u8; layout.piece_size(0) as usize];
        first[BLOCK_LEN as usize..2 * BLOCK_LEN as usize].fill(7);
        let pieces = vec![
            Started {
                piece: 0,
                blocks: vec![1],
                data: first,
            },
            Started {
                piece: 1,
                blocks: vec![0, 2],
                data: last,
            },
        ];
        save(&path, &layout, &pieces).unwrap();
        assert_eq!(load(&path, &layout).unwrap(), pieces);

        assert!(
            load(&path, &self::layout(32)).unwrap().is_empty(),
            "another shape"
        );
        std::fs::write(&path, b"APTPARTL garbage").unwrap();
        assert!(load(&path, &layout).unwrap().is_empty(), "damaged");

        save(&path, &layout, &[]).unwrap();
        assert!(!path.exists(), "nothing to save removes the file");
        assert!(load(&path, &layout).unwrap().is_empty());
    }
}
