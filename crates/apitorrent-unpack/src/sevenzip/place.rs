//! Files of a 7z archive, read in place.

use apitorrent_text::text;
use std::io::{self, BufReader, Read};
use std::sync::Arc;

use sevenz_rust2::{Archive, ArchiveEntry, Block, BlockDecoder, Password};
use sha2::{Digest, Sha256};

use super::{entries, failed, memory, open};
use crate::catalog::{self, Catalog, Cipher, Needs, Place, Take};
use crate::joined::{Joined, Parts, ends};
use crate::{Error, Limits, read_failed};

/// The methods this module cares about, by their ids.
const COPY: &[u8] = &[0x00];
const LZMA2: &[u8] = &[0x21];
const LZMA: &[u8] = &[0x03, 0x01, 0x01];
const PPMD: &[u8] = &[0x03, 0x04, 0x01];
const AES: &[u8] = &[0x06, 0xf1, 0x07, 0x01];

/// Whether a block's data is there as it is, but for encryption.
fn is_stored(block: &Block) -> bool {
    let mut ids = block
        .coders
        .iter()
        .map(sevenz_rust2::Coder::encoder_method_id);
    let plain = ids.clone().all(|id| id == COPY || id == AES);
    plain && ids.by_ref().filter(|id| *id == AES).count() <= 1
}

/// The memory it takes to unpack a block.
fn dictionary(block: &Block) -> u64 {
    let of = |c: &sevenz_rust2::Coder| {
        let p = c.properties();
        let size = || {
            let bytes = p.get(1..5).and_then(|b| b.try_into().ok());
            bytes.map_or(1 << 20, |b| u64::from(u32::from_le_bytes(b)))
        };
        match c.encoder_method_id() {
            LZMA | PPMD => size(),
            LZMA2 => match p.first() {
                Some(&bits) if bits < 40 => (2 | u64::from(bits & 1)) << (bits / 2 + 11),
                _ => 1 << 32,
            },
            _ => 1 << 20,
        }
    };
    block.coders.iter().map(of).sum()
}

/// Where the packed data of a block starts in the archive, and its size.
fn packed(archive: &Archive, block: usize) -> Option<(u64, u64)> {
    /// What is before the packed data.
    const HEADER: u64 = 32;
    let map = &archive.stream_map;
    let first = *map.block_first_pack_stream_index().get(block)?;
    let streams = archive.blocks.get(block)?.packed_streams().len().max(1);
    let start = HEADER
        .checked_add(archive.pack_pos())?
        .checked_add(*map.pack_stream_offsets().get(first)?)?;
    let sizes = archive.pack_sizes().get(first..first + streams)?;
    let length = sizes.iter().try_fold(0u64, |sum, s| sum.checked_add(*s))?;
    Some((start, length))
}

pub(crate) fn list(
    parts: &Arc<dyn Parts>,
    password: Option<&str>,
    limits: &Limits,
) -> Result<(Catalog, Archive), Error> {
    let joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let archive = open(joined, password, limits)?.archive().clone();
    let ends = ends(&**parts).map_err(read_failed)?;
    let mut catalog = Catalog::new(crate::Kind::SevenZip);
    for (i, entry) in entries(&archive).into_iter().enumerate() {
        let block = archive.stream_map.file_block_index.get(i).copied();
        let at = block.flatten().and_then(|b| {
            let (start, length) = packed(&archive, b)?;
            Some((archive.blocks.get(b)?, start, length))
        });
        let listed = match at {
            Some((block, start, length)) => catalog::Listed {
                pending: false,
                needs: Needs::Of {
                    ends: Arc::clone(&ends),
                    start,
                    length,
                },
                seekable: is_stored(block),
                memory: dictionary(block),
                place: Place::SevenZip(i),
                entry,
            },
            None => catalog::Listed {
                pending: false,
                needs: Needs::Own(Vec::new()),
                seekable: true,
                memory: 0,
                place: Place::Nowhere,
                entry,
            },
        };
        catalog.add(listed, limits)?;
    }
    Ok((catalog, archive))
}

fn lost() -> Error {
    Error::Damaged("the file isn't in it".to_owned())
}

/// The block a file is in, and the first file in that.
fn block_of(archive: &Archive, file: usize) -> Result<(usize, usize), Error> {
    let map = &archive.stream_map;
    let block = map.file_block_index.get(file).copied().flatten();
    let block = block.ok_or_else(lost)?;
    let first = map.block_first_file_index.get(block).ok_or_else(lost)?;
    Ok((block, *first))
}

/// Where a stored file is: the data of its block, the file's place in that, and the key.
pub(crate) struct Stored {
    pub start: u64,
    pub length: u64,
    pub from: u64,
    pub cipher: Option<Cipher>,
}

pub(crate) fn stored(
    archive: &Archive,
    file: usize,
    password: Option<&str>,
) -> Result<Stored, Error> {
    let (block, first) = block_of(archive, file)?;
    let (start, length) = packed(archive, block).ok_or_else(lost)?;
    let before = archive.files.get(first..file).ok_or_else(lost)?;
    let coders = &archive.blocks[block].coders;
    let aes = coders.iter().find(|c| c.encoder_method_id() == AES);
    Ok(Stored {
        start,
        length,
        from: before
            .iter()
            .filter(|f| f.has_stream())
            .map(ArchiveEntry::size)
            .sum(),
        cipher: aes
            .map(|c| key(c.properties(), password.unwrap_or_default()))
            .transpose()?,
    })
}

/// The key and initial vector of an encrypted block, from its properties.
fn key(properties: &[u8], password: &str) -> Result<Cipher, Error> {
    let odd = || Error::Damaged("its encryption makes no sense".to_owned());
    let (&[first, second], rest) = properties.split_first_chunk().ok_or_else(odd)?;
    let salt = usize::from((first >> 7) + (second >> 4));
    let vector = usize::from(((first >> 6) & 1) + (second & 15));
    let (salt, rest) = rest.split_at_checked(salt).ok_or_else(odd)?;
    let given = rest.get(..vector).ok_or_else(odd)?;
    let mut iv = [0; 16];
    iv[..vector].copy_from_slice(given);
    let rounds = first & 0x3f;
    // More only comes from someone who wants to keep this machine busy.
    if rounds > 24 {
        return Err(Error::Unsupported(text!(
            "its password takes too long to check"
        )));
    }
    let password = Password::from(password);
    let mut hash = Sha256::new();
    for round in 0..1u64 << rounds {
        hash.update(salt);
        hash.update(password.as_slice());
        hash.update(round.to_le_bytes());
    }
    Ok(Cipher::Aes256 {
        key: hash.finalize().into(),
        iv,
    })
}

/// Unpack one file, and before it what is in front of it in its block.
pub(crate) fn decode(
    archive: &Archive,
    file: usize,
    parts: &Arc<dyn Parts>,
    password: Option<&str>,
    limits: &Limits,
    mut take: Take,
) -> Result<(), Error> {
    let (block, mut at) = block_of(archive, file)?;
    let joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let mut joined = BufReader::new(joined);
    let password = password.map_or_else(Password::empty, Password::from);
    let memory = memory(limits);
    let mut each = |_: &ArchiveEntry, data: &mut dyn Read| {
        let it = at == file;
        at += 1;
        if it {
            catalog::hand_over(data, &mut take)?;
        } else {
            io::copy(data, &mut io::sink())?;
        }
        Ok(!it)
    };
    BlockDecoder::new_with_memory_limit(1, memory, block, archive, &password, &mut joined)
        .for_each_entries(&mut each)
        .map(|_| ())
        .map_err(failed)
}
