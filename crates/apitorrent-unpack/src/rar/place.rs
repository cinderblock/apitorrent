//! Files of a RAR archive, read in place.

use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use rars::crypto::rar30::Rar30Cipher;
use rars::crypto::rar50::Rar50Keys;
use rars::rar50::FileEncryption;
use rars::{ArchiveReader, VolumeMembers};

use super::{entry, failed, to_open, to_unpack};
use crate::catalog::{self, Catalog, Cipher, Extent, Growing, Needs, Place, Take};
use crate::joined::Parts;
use crate::{Error, Limits, read_failed};

/// A file in a RAR archive, to find it again.
#[derive(Debug, Clone)]
pub(crate) struct Member {
    name: Vec<u8>,
    /// The volumes it is in, and which of the first one's members it is.
    first: usize,
    last: usize,
    index: usize,
    /// Where unpacking it starts: the volume, and which of its members. That is another one
    /// when it builds on those before it.
    run: (usize, usize),
    key: Option<Key>,
}

/// How a file is encrypted.
#[derive(Debug, Clone)]
enum Key {
    Rar30(Option<[u8; 8]>),
    Rar50(FileEncryption),
}

fn derive(password: &str, e: &FileEncryption) -> Result<Rar50Keys, Error> {
    Rar50Keys::derive(password.as_bytes(), e.salt, e.kdf_count)
        .map_err(|e| Error::Damaged(e.to_string()))
}

impl Member {
    /// Whether `password` is the one, when the archive has something to check it with.
    pub fn password_matches(&self, password: &str) -> Option<bool> {
        let Some(Key::Rar50(e)) = &self.key else {
            return None;
        };
        let check = e.check_value.as_ref()?;
        let keys = derive(password, e).ok()?;
        Some(keys.check_password(check).is_ok())
    }

    pub fn cipher(&self, password: Option<&str>) -> Result<Option<Cipher>, Error> {
        let (Some(key), Some(password)) = (&self.key, password) else {
            return Ok(None);
        };
        Ok(Some(match key {
            Key::Rar30(salt) => Cipher::Rar30(Box::new(
                Rar30Cipher::new(password.as_bytes(), *salt)
                    .map_err(|e| Error::Damaged(e.to_string()))?,
            )),
            Key::Rar50(e) => Cipher::Aes256 {
                key: derive(password, e)?.key,
                iv: e.iv,
            },
        }))
    }
}

/// What a volume's header says about one of its files, beyond what every format says.
struct Header {
    data: Extent,
    /// Some files' real size is only known in their last volume.
    sized: bool,
    key: Option<Key>,
    /// Not encrypted, or with AES: any place in it can be decrypted.
    seekable: bool,
    /// It builds on what was unpacked before it.
    solid: bool,
    memory: u64,
}

fn headers(volume: &rars::Archive, part: usize) -> Vec<Header> {
    let at = |range: &std::ops::Range<usize>| Extent {
        part,
        start: range.start as u64,
        length: range.len() as u64,
    };
    if let Some(a) = volume.as_rar50() {
        let headers = a.files().map(|f| Header {
            data: at(&f.block.data_range),
            sized: f.known_unpacked_size().is_some(),
            key: f.encryption.clone().map(Key::Rar50),
            seekable: true,
            solid: f.is_solid(),
            memory: f
                .decoded_compression_info()
                .map_or(u64::MAX, |c| c.dictionary_size),
        });
        headers.collect()
    } else if let Some(a) = volume.as_rar15_40() {
        let headers = a.files().map(|f| Header {
            data: at(&f.packed_range),
            sized: f.known_unp_size().is_some(),
            key: f.is_encrypted().then_some(Key::Rar30(f.salt)),
            // Before 2.9, other ciphers.
            seekable: !f.is_encrypted() || f.unp_ver >= 29,
            // Before 2.0, only the archive as a whole says so.
            solid: f.is_solid() || (f.unp_ver < 20 && a.main.is_solid()),
            memory: 4 << 20,
        });
        headers.collect()
    } else {
        Vec::new()
    }
}

/// Put the members of the set so far in a catalog.
fn describe(
    volumes: &[rars::Archive],
    headers: &[Vec<Header>],
    set: &VolumeMembers,
    limits: &Limits,
) -> Result<Catalog, Error> {
    let encoding = rars::detect_volume_legacy_name_encoding(volumes);
    let mut catalog = Catalog::new(crate::Kind::Rar);
    // Where the files start that the next solid one builds on, and the first one's data.
    let mut run: Option<((usize, usize), u64)> = None;
    for (member, place) in set.members().iter().zip(set.places()) {
        let (first, index) = (place.first_volume, place.index_in_volume);
        // It goes on as the first file of every volume behind.
        let last = place.last_volume.unwrap_or(volumes.len() - 1);
        let pieces: Vec<&Header> = std::iter::once((first, index))
            .chain((first + 1..=last).map(|v| (v, 0)))
            .filter_map(|(v, i)| headers[v].get(i))
            .collect();
        let head = pieces.first().copied();
        let own: Vec<Extent> = pieces.iter().map(|h| h.data.clone()).collect();
        let packed: u64 = own.iter().map(|e| e.length).sum();
        let meta = &member.meta;
        let whole = if meta.is_encrypted {
            Some(packed) == meta.unpacked_size.checked_next_multiple_of(16)
        } else {
            packed == meta.unpacked_size
        };
        let pending = place.last_volume.is_none();
        let seekable = meta.is_stored && head.is_some_and(|h| h.seekable) && (whole || pending);
        // Files that are stored don't matter to those that are packed.
        let start = match run {
            Some(run) if head.is_some_and(|h| h.solid) => run,
            _ => ((first, index), head.map_or(0, |h| h.data.start)),
        };
        if !meta.is_stored && !meta.is_directory {
            run = Some(start);
        }
        let mut entry = entry(member, encoding)?;
        if pending && !head.is_some_and(|h| h.sized) {
            entry.size = 0;
        }
        let (needs, from) = if head.is_none() {
            // The oldest format, whose headers don't tell: the volumes as a whole.
            let all = Extent {
                part: last,
                start: 0,
                length: u64::MAX,
            };
            let needs = Needs::From {
                part: 0,
                start: 0,
                own: vec![all],
            };
            (needs, (0, 0))
        } else if meta.is_stored || start.0 == (first, index) {
            (Needs::Own(own), (first, index))
        } else {
            let needs = Needs::From {
                part: start.0.0,
                start: start.1,
                own,
            };
            (needs, start.0)
        };
        let listed = catalog::Listed {
            pending,
            needs,
            seekable,
            memory: head.map_or(4 << 20, |h| h.memory),
            place: Place::Rar(Member {
                name: meta.name.clone(),
                first,
                last,
                index,
                run: from,
                key: head.and_then(|h| h.key.clone()),
            }),
            entry,
        };
        catalog.add(listed, limits)?;
    }
    Ok(catalog)
}

fn parse(
    parts: &Arc<dyn Parts>,
    i: usize,
    password: Option<&str>,
    limits: &Limits,
) -> Result<rars::Archive, Error> {
    let part = parts.open(i).map_err(read_failed)?;
    ArchiveReader::read_reader_with_options(part, to_open(password, limits)).map_err(|e| failed(&e))
}

/// What is in the archive, volume by volume.
pub(crate) fn list(
    parts: &Arc<dyn Parts>,
    password: Option<&str>,
    limits: &Limits,
    growing: &mut Growing<'_>,
) -> Result<Catalog, Error> {
    let mut volumes = Vec::new();
    let mut described = Vec::new();
    let mut set = VolumeMembers::new();
    for i in 0..parts.count() {
        let volume = parse(parts, i, password, limits)?;
        set.push(&volume).map_err(|e| failed(&e))?;
        described.push(headers(&volume, i));
        volumes.push(volume);
        if i == 0 || growing.due() {
            growing.show(&describe(&volumes, &described, &set, limits)?);
        }
    }
    describe(&volumes, &described, &set, limits)
}

/// Gives what is written to it to a [`Take`], and ends the unpacking once that has enough.
struct Tap(Arc<Mutex<Tapped>>);

struct Tapped {
    take: Take,
    ended: bool,
}

impl Write for Tap {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut to = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !to.ended && (to.take)(bytes) {
            return Ok(bytes.len());
        }
        to.ended = true;
        Err(std::io::Error::other("that is enough"))
    }

    /// All of the file came and was checked, and nothing behind it is wanted.
    fn flush(&mut self) -> std::io::Result<()> {
        let mut to = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        to.ended = true;
        Err(std::io::Error::other("that is all"))
    }
}

/// Leave out the files of a volume that `keep` says no to, by which one of its files it is.
fn keep_files(volume: &mut rars::Archive, keep: impl Fn(usize) -> bool) {
    let mut i = 0;
    let mut keep = |is_file: bool| {
        let kept = !is_file || keep(i);
        i += usize::from(is_file);
        kept
    };
    match volume {
        rars::Archive::Rar50Plus(a) => a
            .blocks
            .retain(|b| keep(matches!(b, rars::rar50::Block::File(_)))),
        rars::Archive::Rar15To40(a) => a
            .blocks
            .retain(|b| keep(matches!(b, rars::rar15_40::Block::File(_)))),
        // The oldest format is always read from the start.
        _ => {}
    }
}

/// Unpack one file, from its start.
pub(crate) fn decode(
    member: &Member,
    parts: &Arc<dyn Parts>,
    password: Option<&str>,
    limits: &Limits,
    take: Take,
) -> Result<(), Error> {
    let options = to_unpack(password, limits.dictionary);
    let (first, index) = member.run;
    let mut volumes = (first..=member.last)
        .map(|i| parse(parts, i, password, limits))
        .collect::<Result<Vec<_>, _>>()?;
    // Leave only what it takes, with the file as the last one: first what is behind it, …
    let last = if member.first == member.last {
        member.index
    } else {
        0
    };
    if let Some(volume) = volumes.last_mut() {
        keep_files(volume, |i| i <= last);
    }
    // … then what is in front, and then what is left of files that start or end elsewhere.
    keep_files(&mut volumes[0], |i| i >= index);
    rars::drop_incomplete_members(&mut volumes);
    let to = Arc::new(Mutex::new(Tapped { take, ended: false }));
    let mut found = false;
    let result = rars::extract_volumes_to_with_options(&volumes, options, |meta| {
        if found || meta.is_directory || meta.name != member.name {
            return Ok(Box::new(std::io::sink()) as Box<dyn Write>);
        }
        found = true;
        Ok(Box::new(Tap(Arc::clone(&to))))
    });
    let ended = to.lock().unwrap_or_else(PoisonError::into_inner).ended;
    match result {
        _ if ended => Ok(()),
        Ok(()) => Err(Error::Damaged("the file isn't in it".to_owned())),
        Err(e) => Err(failed(&e)),
    }
}
