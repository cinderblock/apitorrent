//! What is in an archive that stays packed, and reading a file of it in place.
//!
//! [`read`] makes a [`Catalog`]: the archive's files, and for each the ranges of the archive it
//! needs. It reads the headers only, and hands out what it has so far as it goes: an archive
//! may still be on its way.
//!
//! [`Catalog::open`] then gives one file. One that is stored as it is can be read at any place
//! ([`Direct`]), also when it is encrypted. Any other is unpacked from its start ([`decode`]).
//!
//! Nothing is written here, so unlike unpacking (see [`crate::contents`]) an entry that isn't
//! fit to be shown is left out, and the rest of the archive is still good.

use apitorrent_text::text;
use std::collections::HashSet;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use rars::crypto::rar30::Rar30Cipher;
use rars::crypto::rar50::Rar50Cipher;

use crate::contents::{Entry, What, shown_path};
use crate::joined::{Parts, ends};
use crate::{Error, Kind, Limits, rar, sevenzip, tarred, zipped};

/// A range of one part of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extent {
    pub part: usize,
    pub start: u64,
    pub length: u64,
}

/// A file in an archive.
#[derive(Debug, Clone)]
pub struct Inner {
    /// Its path in the archive, with `/`. No other file of the archive has it.
    pub path: String,
    /// 0 while it isn't known.
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
    /// Where in the archive it ends isn't known yet, so it can't be opened.
    pub pending: bool,
    needs: Needs,
    /// It can be read at any place, without unpacking what is before.
    pub seekable: bool,
    /// The memory it takes to unpack it.
    pub memory: u64,
    place: Place,
}

impl Inner {
    /// What it takes of the archive to read it: itself, and what comes before it in a solid
    /// block. Close to that while it is pending. In order, and an extent can end behind its
    /// part.
    pub fn needs(&self) -> Vec<Extent> {
        self.needs.extents()
    }
}

/// What it takes to read a file. There can be a lot of files and of parts, so a file only
/// lists what is its own.
#[derive(Debug, Clone)]
pub(crate) enum Needs {
    Own(Vec<Extent>),
    /// Everything from there on, up to the end of its own.
    From {
        part: usize,
        start: u64,
        own: Vec<Extent>,
    },
    /// A range of the whole that was cut into parts, which end there.
    Of {
        ends: Arc<[u64]>,
        start: u64,
        length: u64,
    },
}

impl Needs {
    fn extents(&self) -> Vec<Extent> {
        match self {
            Self::Own(own) => own.clone(),
            Self::Of {
                ends,
                start,
                length,
            } => cut(ends, *start, *length),
            Self::From { part, start, own } => {
                let Some(last) = own.last() else {
                    return Vec::new();
                };
                let extent = |i| {
                    let start = if i == *part { *start } else { 0 };
                    let end = if i == last.part {
                        last.start.saturating_add(last.length)
                    } else {
                        u64::MAX
                    };
                    Extent {
                        part: i,
                        start,
                        length: end.saturating_sub(start),
                    }
                };
                (*part..=last.part).map(extent).collect()
            }
        }
    }
}

/// How a format finds a file again.
#[derive(Debug, Clone)]
pub(crate) enum Place {
    /// It isn't known, or not yet.
    Nowhere,
    Plain,
    Rar(rar::place::Member),
    Zip(Arc<zip::read::OwnedZipFileEntry>),
    SevenZip(usize),
}

/// An entry with what [`Inner`] says beyond it.
pub(crate) struct Listed {
    pub entry: Entry,
    pub pending: bool,
    pub needs: Needs,
    pub seekable: bool,
    pub memory: u64,
    pub place: Place,
}

/// What is in an archive.
#[derive(Debug, Clone)]
pub struct Catalog {
    pub kind: Kind,
    pub files: Vec<Inner>,
    /// Entries that aren't shown: links, devices, and those whose path makes no sense.
    pub left_out: usize,
    /// The one that fits, if the archive has one.
    password: Option<String>,
    /// The parsed list of a 7z archive.
    sevenzip: Option<Arc<sevenz_rust2::Archive>>,
    seen: HashSet<String>,
}

impl Catalog {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            files: Vec::new(),
            left_out: 0,
            password: None,
            sevenzip: None,
            seen: HashSet::new(),
        }
    }

    /// Whether files in it can't be read for want of a password.
    pub fn needs_password(&self) -> bool {
        self.password.is_none() && self.files.iter().any(|f| f.encrypted)
    }

    /// The password that its files are read with, if they need one and it is known.
    pub fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    pub(crate) fn add(&mut self, listed: Listed, limits: &Limits) -> Result<(), Error> {
        let Listed { entry, .. } = listed;
        match entry.what {
            What::Folder => return Ok(()),
            What::Link | What::Other => {
                self.left_out += 1;
                return Ok(());
            }
            What::File => {}
        }
        let path = shown_path(&entry.name, limits.depth).filter(|p| !self.seen.contains(p));
        let Some(path) = path else {
            self.left_out += 1;
            return Ok(());
        };
        if self.files.len() >= limits.entries {
            return Err(Error::Refused(text!(
                "there are more than {entries} files in the archive",
                entries = limits.entries
            )));
        }
        self.seen.insert(path.clone());
        // Nothing to read, whatever the archive says about how.
        let empty = entry.size == 0 && !listed.pending;
        self.files.push(Inner {
            path,
            size: entry.size,
            modified: entry.modified,
            encrypted: entry.encrypted && !empty,
            pending: listed.pending,
            needs: if empty {
                Needs::Own(Vec::new())
            } else {
                listed.needs
            },
            seekable: listed.seekable || empty,
            memory: listed.memory,
            place: if empty { Place::Plain } else { listed.place },
        });
        Ok(())
    }

    /// Open file `i` for reading. Reads a header at most.
    pub fn open(&self, i: usize, parts: &Arc<dyn Parts>) -> Result<Opened, Error> {
        let file = self.files.get(i).filter(|f| !f.pending);
        let file = file.ok_or_else(|| Error::Unsupported(text!("the file isn't known yet")))?;
        if file.encrypted && self.password.is_none() {
            return Err(Error::PasswordNeeded);
        }
        let password = self.password.as_deref().filter(|_| file.encrypted);
        let direct = |extents, from, cipher| {
            Opened::Direct(Direct {
                extents,
                from,
                length: file.size,
                cipher,
            })
        };
        Ok(match &file.place {
            _ if !file.seekable => Opened::Decoded,
            Place::Nowhere => return Err(Error::Damaged("it ends in the middle".to_owned())),
            Place::Plain => direct(file.needs(), 0, None),
            Place::Rar(member) => {
                let cipher = member.cipher(password)?;
                direct(file.needs(), 0, cipher)
            }
            Place::Zip(entry) => {
                let start = zipped::place::data_start(entry, parts)?;
                direct(extents(&**parts, start, file.size)?, 0, None)
            }
            Place::SevenZip(index) => {
                let archive = self.sevenzip.as_ref().expect("set with its files");
                let at = sevenzip::place::stored(archive, *index, password)?;
                direct(extents(&**parts, at.start, at.length)?, at.from, at.cipher)
            }
        })
    }

    /// Unpack file `i` from its start, and give it to `take` in pieces until it says stop.
    pub fn decode(
        &self,
        i: usize,
        parts: &Arc<dyn Parts>,
        limits: &Limits,
        take: Take,
    ) -> Result<(), Error> {
        let file = &self.files[i];
        if file.encrypted && self.password.is_none() {
            return Err(Error::PasswordNeeded);
        }
        if file.memory > limits.dictionary {
            return Err(Error::Unsupported(text!(
                "it needs too much memory to unpack"
            )));
        }
        self.decode_with(i, self.password.as_deref(), parts, limits, take)
    }

    fn decode_with(
        &self,
        i: usize,
        password: Option<&str>,
        parts: &Arc<dyn Parts>,
        limits: &Limits,
        take: Take,
    ) -> Result<(), Error> {
        let file = &self.files[i];
        let password = password.filter(|_| file.encrypted);
        match &file.place {
            Place::Rar(member) => rar::place::decode(member, parts, password, limits, take),
            Place::Zip(entry) => zipped::place::decode(entry, parts, password, take),
            Place::SevenZip(index) => {
                let archive = self.sevenzip.as_ref().expect("set with its files");
                sevenzip::place::decode(archive, *index, parts, password, limits, take)
            }
            Place::Plain | Place::Nowhere => Err(Error::Unsupported(text!(
                "this kind of file can't be unpacked"
            ))),
        }
    }

    /// Whether `password` is the one, as far as that shows without unpacking everything.
    /// A file with a wrong one comes out as noise, and one that isn't also compressed gives
    /// no error for that until its end.
    fn fits(&self, password: &str, parts: &Arc<dyn Parts>, limits: &Limits) -> Result<bool, Error> {
        /// How much is unpacked to see whether it makes sense.
        const TRIAL: u64 = 4 << 20;
        let encrypted = self.files.iter().enumerate().filter(|(_, f)| f.encrypted);
        // The password's own check is as good as any file.
        let mut members = encrypted.clone().filter_map(|(_, f)| match &f.place {
            Place::Rar(member) => member.password_matches(password),
            _ => None,
        });
        if let Some(fits) = members.next() {
            return Ok(fits);
        }
        // The smallest one is over soonest, and most formats can tell only at the end.
        let known = encrypted.filter(|(_, f)| !f.pending && f.size > 0);
        let Some((i, _)) = known.min_by_key(|(_, f)| f.size) else {
            return Ok(true);
        };
        let seen = Arc::new(Mutex::new(Counts([0; 256])));
        let take: Take = {
            let seen = Arc::clone(&seen);
            Box::new(move |bytes| {
                let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                seen.add(bytes) < TRIAL
            })
        };
        match self.decode_with(i, Some(password), parts, limits, take) {
            Ok(()) => {
                let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(seen.total() < TRIAL || !seen.is_noise())
            }
            Err(e) if e.blames_password() => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// How often each byte came.
struct Counts([u64; 256]);

impl Counts {
    /// Returns how many bytes there were in all.
    fn add(&mut self, bytes: &[u8]) -> u64 {
        for &b in bytes {
            self.0[usize::from(b)] += 1;
        }
        self.total()
    }

    fn total(&self) -> u64 {
        self.0.iter().sum()
    }

    /// Whether every byte came as often as any other. Over a few megabytes even compressed
    /// video or music is far from that, and only what went through a cipher is so even.
    #[expect(clippy::cast_precision_loss, reason = "far below 2^52")]
    fn is_noise(&self) -> bool {
        let even = self.total() as f64 / 256.0;
        let off = |n: &u64| (*n as f64 - even).powi(2) / even;
        // Pearson's test. For noise it is 255 on average, with a deviation of 23.
        self.0.iter().map(off).sum::<f64>() < 500.0
    }
}

/// Gets a file's bytes as they are unpacked, and says whether to go on.
pub type Take = Box<dyn FnMut(&[u8]) -> bool + Send>;

/// Copy everything `from` has to `take`.
pub(crate) fn hand_over(from: &mut dyn io::Read, take: &mut Take) -> io::Result<()> {
    let mut buf = vec![0; 128 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if !take(&buf[..n]) {
            return Ok(());
        }
    }
}

/// A file of an archive, open for reading.
#[derive(Debug)]
pub enum Opened {
    Direct(Direct),
    /// It has to be unpacked: see [`Catalog::decode`].
    Decoded,
}

/// A file that is in the archive as it is, or only encrypted. Any part of it can be read.
#[derive(Debug, Clone)]
pub struct Direct {
    /// Where the data is that the file is in, …
    extents: Vec<Extent>,
    /// … and where the file starts in it.
    from: u64,
    pub length: u64,
    cipher: Option<Cipher>,
}

/// AES in CBC mode: each block needs the one before it, and nothing else.
#[derive(Clone)]
pub(crate) enum Cipher {
    Rar30(Box<Rar30Cipher>),
    Aes256 { key: [u8; 32], iv: [u8; 16] },
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cipher(..)")
    }
}

const BLOCK: u64 = 16;

impl Direct {
    /// The range of the data that has to be read for the file's `len` bytes from `at`.
    fn stretch(&self, at: u64, len: u64) -> Range<u64> {
        let (start, end) = (self.from + at, self.from + at + len);
        if self.cipher.is_none() {
            return start..end;
        }
        // One block more in front.
        (start / BLOCK).saturating_sub(1) * BLOCK..end.next_multiple_of(BLOCK)
    }

    /// Where to read, in order, for `len` bytes from byte `at`, which must be in the file.
    /// Goes to [`Self::finish`] in one piece.
    pub fn extents(&self, at: u64, len: u64) -> Vec<Extent> {
        let want = self.stretch(at, len);
        let mut start = 0;
        let mut out = Vec::new();
        for e in &self.extents {
            let (from, to) = (want.start.max(start), want.end.min(start + e.length));
            if from < to {
                out.push(Extent {
                    part: e.part,
                    start: e.start + (from - start),
                    length: to - from,
                });
            }
            start += e.length;
        }
        out
    }

    /// The file's `len` bytes from byte `at`, from what was read at [`Self::extents`].
    pub fn finish(&self, at: u64, len: usize, mut read: Vec<u8>) -> Result<Vec<u8>, Error> {
        let short = || Error::Damaged("it ends in the middle".to_owned());
        let want = self.stretch(at, len as u64);
        if read.len() as u64 != want.end - want.start {
            return Err(short());
        }
        let Some(cipher) = &self.cipher else {
            return Ok(read);
        };
        // At the very start the file's own first block follows the initial vector. Anywhere
        // else the first block read comes out wrong, and only serves the one behind it.
        match cipher {
            Cipher::Rar30(c) => c.clone().decrypt_in_place(&mut read).map_err(|_| short())?,
            Cipher::Aes256 { key, iv } => Rar50Cipher::new(*key, *iv)
                .decrypt_in_place(&mut read)
                .map_err(|_| short())?,
        }
        let skip = usize::try_from(self.from + at - want.start).expect("less than two blocks");
        read.drain(..skip);
        read.truncate(len);
        Ok(read)
    }
}

/// The range of the whole, from `start` on, as ranges of the parts it was cut into.
pub(crate) fn extents(parts: &dyn Parts, start: u64, length: u64) -> Result<Vec<Extent>, Error> {
    let ends = ends(parts).map_err(crate::read_failed)?;
    Ok(cut(&ends, start, length))
}

pub(crate) fn cut(ends: &[u64], start: u64, length: u64) -> Vec<Extent> {
    let stop = start.saturating_add(length);
    let mut out = Vec::new();
    let mut part_start = 0;
    for (part, &end) in ends.iter().enumerate() {
        let (from, to) = (start.max(part_start), stop.min(end));
        if from < to {
            out.push(Extent {
                part,
                start: from - part_start,
                length: to - from,
            });
        }
        part_start = end;
    }
    out
}

/// Hands out a catalog that grows, but not at every entry.
pub(crate) struct Growing<'a> {
    show: &'a mut dyn FnMut(&Catalog),
    last: Instant,
}

impl Growing<'_> {
    /// Whether it is time to show what there is.
    pub fn due(&self) -> bool {
        self.last.elapsed() >= Duration::from_millis(250)
    }

    pub fn show(&mut self, catalog: &Catalog) {
        (self.show)(catalog);
        self.last = Instant::now();
    }
}

/// Read what is in the archive in `parts`. `show` gets what is known so far, now and then.
/// `passwords` are tried in turn if it needs one. When none fits, the names are still shown,
/// unless they are encrypted too.
pub fn read(
    kind: Kind,
    parts: &Arc<dyn Parts>,
    passwords: &[String],
    limits: &Limits,
    show: &mut dyn FnMut(&Catalog),
) -> Result<Catalog, Error> {
    let mut growing = Growing {
        show,
        last: Instant::now(),
    };
    let mut list = |password: Option<&str>| match kind {
        Kind::Rar => rar::place::list(parts, password, limits, &mut growing),
        Kind::Zip => zipped::place::list(parts, limits),
        Kind::SevenZip => {
            let (mut catalog, archive) = sevenzip::place::list(parts, password, limits)?;
            catalog.sevenzip = Some(Arc::new(archive));
            Ok(catalog)
        }
        Kind::Tar => tarred::list(parts, limits, &mut growing),
    };
    let mut catalog = match list(None) {
        Ok(catalog) => catalog,
        // The names are encrypted too.
        Err(Error::PasswordNeeded) => {
            let mut failed = Error::PasswordNeeded;
            for password in passwords {
                match list(Some(password)) {
                    Ok(mut catalog) => {
                        catalog.password = Some(password.clone());
                        return Ok(catalog);
                    }
                    Err(e) if e.blames_password() => failed = Error::WrongPassword,
                    Err(e) => return Err(e),
                }
            }
            return Err(failed);
        }
        Err(e) => return Err(e),
    };
    if catalog.files.iter().any(|f| f.encrypted) {
        growing.show(&catalog);
        for password in passwords {
            if catalog.fits(password, parts, limits)? {
                catalog.password = Some(password.clone());
                break;
            }
        }
    }
    Ok(catalog)
}
