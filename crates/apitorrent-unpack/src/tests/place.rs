//! Archives read in place.

use std::collections::BTreeSet;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Mutex;

use super::*;
use crate::catalog::Take;

const BLOCK: u64 = 512;

type Blocks = BTreeSet<(usize, u64)>;

/// An archive whose bytes come only when they are read, as in a download.
struct Coming {
    parts: Vec<Vec<u8>>,
    here: Arc<Mutex<Blocks>>,
}

impl Parts for Coming {
    fn count(&self) -> usize {
        self.parts.len()
    }

    fn size(&self, i: usize) -> io::Result<u64> {
        Ok(self.parts[i].len() as u64)
    }

    fn open(&self, i: usize) -> io::Result<Box<dyn Part>> {
        Ok(Box::new(One {
            part: i,
            at: 0,
            bytes: self.parts[i].clone(),
            here: Arc::clone(&self.here),
        }))
    }
}

struct One {
    part: usize,
    at: u64,
    bytes: Vec<u8>,
    here: Arc<Mutex<Blocks>>,
}

impl Read for One {
    /// Fetches the block at hand if it isn't here, and gives that and what is here behind it.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = (self.bytes.len() as u64).saturating_sub(self.at);
        let most = left.min(buf.len() as u64);
        if most == 0 {
            return Ok(0);
        }
        let mut here = self.here.lock().unwrap();
        here.insert((self.part, self.at / BLOCK));
        let mut end = (self.at / BLOCK + 1) * BLOCK;
        while end < self.at + most && here.contains(&(self.part, end / BLOCK)) {
            end += BLOCK;
        }
        let n = usize::try_from((end - self.at).min(most)).unwrap();
        let at = usize::try_from(self.at).unwrap();
        buf[..n].copy_from_slice(&self.bytes[at..at + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for One {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => (self.bytes.len() as u64).checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

struct Set {
    parts: Arc<dyn Parts>,
    here: Arc<Mutex<Blocks>>,
}

fn coming(parts: &[Vec<u8>]) -> Set {
    let here = Arc::default();
    Set {
        parts: Arc::new(Coming {
            parts: parts.to_vec(),
            here: Arc::clone(&here),
        }),
        here,
    }
}

fn list(set: &Set, kind: Kind, passwords: &[&str]) -> Result<Catalog, Error> {
    let passwords: Vec<_> = passwords.iter().map(|&p| p.to_owned()).collect();
    read_catalog(
        kind,
        &set.parts,
        &passwords,
        &Limits::default(),
        &mut |_| {},
    )
}

/// Up to `most` bytes of a file that has to be unpacked.
fn decode(set: &Set, catalog: &Catalog, i: usize, most: usize) -> Result<Vec<u8>, Error> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let take: Take = {
        let out = Arc::clone(&out);
        Box::new(move |bytes| {
            let mut out = out.lock().unwrap();
            out.extend_from_slice(bytes);
            out.len() < most
        })
    };
    catalog.decode(i, &set.parts, &Limits::default(), take)?;
    Ok(std::mem::take(&mut out.lock().unwrap()))
}

fn range(set: &Set, file: &Direct, at: u64, len: usize) -> Vec<u8> {
    let mut read = Vec::new();
    for e in file.extents(at, len as u64) {
        let mut part = set.parts.open(e.part).unwrap();
        part.seek(SeekFrom::Start(e.start)).unwrap();
        part.take(e.length).read_to_end(&mut read).unwrap();
    }
    file.finish(at, len, read).unwrap()
}

/// List the archive, read every file of it, and see that only what was announced is read.
fn check(
    what: &str,
    kind: Kind,
    parts: &[Vec<u8>],
    passwords: &[&str],
    expected: &[(&str, Vec<u8>)],
    seekable: bool,
) {
    let set = coming(parts);
    let catalog = list(&set, kind, passwords).unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!(catalog.files.len(), expected.len(), "{what}");
    assert!(!catalog.needs_password(), "{what}");
    let listed = set.here.lock().unwrap().clone();
    for (name, bytes) in expected {
        let what = format!("{what}, {name}");
        let i = catalog.files.iter().position(|f| f.path == *name);
        let i = i.unwrap_or_else(|| panic!("{what}: isn't there"));
        let file = &catalog.files[i];
        assert_eq!(file.size, bytes.len() as u64, "{what}");
        assert!(!file.pending, "{what}");
        // What doesn't get smaller is stored even so.
        let packs = !bytes.is_empty() && bytes.iter().all(|&b| b == bytes[0]);
        if seekable || packs {
            assert_eq!(file.seekable, seekable, "{what}");
        }

        set.here.lock().unwrap().clone_from(&listed);
        match catalog.open(i, &set.parts).unwrap() {
            Opened::Direct(direct) => {
                assert!(file.seekable, "{what}");
                assert_eq!(direct.length, file.size, "{what}");
                assert!(range(&set, &direct, 0, bytes.len()) == *bytes, "{what}");
                for seed in 0..40.min(bytes.len()) {
                    let at = seed * 7919 % bytes.len();
                    let len = (seed * 104_729 % 5000).min(bytes.len() - at);
                    let found = range(&set, &direct, at as u64, len);
                    assert!(found == bytes[at..at + len], "{what}: {len} from {at}");
                }
            }
            Opened::Decoded => {
                assert!(!file.seekable, "{what}");
                let found = decode(&set, &catalog, i, usize::MAX);
                let found = found.unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert!(found == *bytes, "{what}");
                let some = decode(&set, &catalog, i, 1).unwrap();
                assert!(!some.is_empty() && bytes.starts_with(&some), "{what}");
            }
        }
        let mut needed = listed.clone();
        for e in file.needs() {
            let end = e.start.saturating_add(e.length);
            let end = end.min(parts[e.part].len() as u64);
            needed.extend((e.start / BLOCK..end.div_ceil(BLOCK)).map(|b| (e.part, b)));
        }
        let read = set.here.lock().unwrap();
        let extra: Vec<_> = read.difference(&needed).collect();
        assert!(extra.is_empty(), "{what}: also read {extra:?}");
    }
}

fn ascii() -> Vec<(&'static str, Vec<u8>)> {
    let mut files = files();
    files.retain(|(name, _)| name.is_ascii());
    files.push(("last.bin", noise(9, 30_001)));
    files
}

#[test]
fn older_rars_are_read_in_place() {
    rars(ArchiveVersion::Rar29);
}

#[test]
fn rars_are_read_in_place() {
    rars(ArchiveVersion::Rar50);
}

fn rars(version: ArchiveVersion) {
    let files = ascii();
    for (store, solid) in [(true, false), (false, false), (false, true)] {
        for password in [None, Some("right")] {
            for hidden in [false, true] {
                if hidden && password.is_none() {
                    continue;
                }
                for size in [None, Some(20_000)] {
                    let what = format!(
                        "{version:?} store {store} solid {solid} {password:?} hidden {hidden} {size:?}"
                    );
                    let builder = Builder::new(version)
                        .store(store)
                        .solid(solid)
                        .password(password.map(|p| p.as_bytes().to_vec()))
                        .header_encryption(hidden)
                        .volume_size(size);
                    let builder = rar(builder, &files);
                    let volumes = match size {
                        None => builder.to_bytes().map(|b| vec![b]),
                        Some(_) => builder.build_volumes(None),
                    };
                    let volumes = volumes.unwrap_or_else(|e| panic!("{what}: {e}"));
                    let passwords: &[&str] = match password {
                        None => &[],
                        Some(_) => &["wrong", "right"],
                    };
                    check(&what, Kind::Rar, &volumes, passwords, &files, store);
                }
            }
        }
    }
}

#[test]
fn zips_are_read_in_place() {
    let files = files();
    let stored = SimpleFileOptions::DEFAULT.compression_method(CompressionMethod::Stored);
    for (what, options, passwords, seekable) in [
        ("stored", stored, &[][..], true),
        ("deflated", DEFLATED, &[], false),
        (
            "stored, AES",
            stored.with_aes_encryption(AesMode::Aes256, "right"),
            &["wrong", "right"],
            false,
        ),
        (
            "deflated, AES",
            DEFLATED.with_aes_encryption(AesMode::Aes128, "right"),
            &["wrong", "right"],
            false,
        ),
    ] {
        let bytes = zip(options, &files);
        let cut = cut(&bytes, 20_000);
        check(what, Kind::Zip, &[bytes], passwords, &files, seekable);
        check(what, Kind::Zip, &cut, passwords, &files, seekable);
    }
}

#[test]
fn sevenzips_are_read_in_place() {
    let files = files();
    for (method, seekable) in [
        (EncoderMethod::COPY, true),
        (EncoderMethod::LZMA2, false),
        (EncoderMethod::LZMA, false),
    ] {
        for (password, hidden) in [(None, false), (Some("right"), false), (Some("right"), true)] {
            let what = format!("{method:?} {password:?} hidden {hidden}");
            let bytes = sevenzip_with(method, password, hidden, &files);
            let passwords: &[&str] = match password {
                None => &[],
                Some(_) => &["wrong", "right"],
            };
            let cut = cut(&bytes, 20_000);
            check(&what, Kind::SevenZip, &[bytes], passwords, &files, seekable);
            check(&what, Kind::SevenZip, &cut, passwords, &files, seekable);
        }
    }
}

fn tar(files: &[(&str, Vec<u8>)]) -> tar::Builder<Vec<u8>> {
    let mut out = tar::Builder::new(Vec::new());
    for (name, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(1_600_000_000);
        out.append_data(&mut header, name, &bytes[..]).unwrap();
    }
    out
}

#[test]
fn tars_are_read_in_place() {
    let mut files = files();
    let long = format!("{}long.bin", "folder/".repeat(20));
    files.push((&long, noise(7, 100_000)));
    let bytes = tar(&files).into_inner().unwrap();
    let set = coming(std::slice::from_ref(&bytes));
    let mut shown = Vec::new();
    let show = &mut |c: &Catalog| shown.push(c.files.len());
    let catalog = read_catalog(Kind::Tar, &set.parts, &[], &Limits::default(), show).unwrap();
    assert_eq!(shown[0], 1);
    // Only the headers, …
    assert!(set.here.lock().unwrap().len() <= 3 * files.len() + 2);
    let secs = catalog.files[0].modified.unwrap();
    let secs = secs.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(secs.as_secs(), 1_600_000_000);
    // … and then only the file.
    let last = catalog.files.len() - 1;
    assert_eq!(catalog.files[last].needs().len(), 1);
    assert_eq!(catalog.files[last].needs()[0].length, 100_000);
    check("tar", Kind::Tar, &[bytes], &[], &files, true);

    // It isn't unpacked to a copy.
    let e = Dir::new()
        .unpack(Kind::Tar, &[vec![0; 1024]], &[])
        .unwrap_err();
    assert!(matches!(e, Error::Unsupported(_)), "{e:?}");
}

#[test]
fn what_makes_no_sense_is_left_out() {
    let mut out = tar(&[("fine", b"x".to_vec()), ("fine", b"again".to_vec())]);
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    out.append_link(&mut link, "link", "/etc").unwrap();
    let set = coming(&[out.into_inner().unwrap()]);
    let catalog = list(&set, Kind::Tar, &[]).unwrap();
    assert_eq!((catalog.files.len(), catalog.left_out), (1, 2));

    let files = [("fine", b"x".to_vec()), ("../escaped", b"x".to_vec())];
    for (kind, bytes) in [
        (Kind::Zip, zip(DEFLATED, &files)),
        (Kind::SevenZip, sevenzip(None, false, &files)),
    ] {
        let set = coming(&[bytes]);
        let catalog = list(&set, kind, &[]).unwrap();
        assert_eq!(catalog.files[0].path, "fine", "{kind:?}");
        assert_eq!((catalog.files.len(), catalog.left_out), (1, 1), "{kind:?}");
        assert_eq!(decode(&set, &catalog, 0, 10).unwrap(), b"x", "{kind:?}");
    }
}

#[test]
fn volumes_that_arent_here_yet() {
    let files = vec![
        ("first.bin", noise(3, 30_000)),
        ("big.bin", noise(4, 100_000)),
        ("small.txt", b"x".to_vec()),
    ];
    for version in [ArchiveVersion::Rar29, ArchiveVersion::Rar50] {
        let builder = Builder::new(version).store(true).volume_size(Some(20_000));
        let volumes = rar(builder, &files).build_volumes(None).unwrap();
        assert!(volumes.len() > 5);
        let set = coming(&volumes[..3]);
        let catalog = list(&set, Kind::Rar, &[]).unwrap();
        let names: Vec<_> = catalog.files.iter().map(|f| &*f.path).collect();
        assert_eq!(names, ["first.bin", "big.bin"], "{version:?}");
        assert!(!catalog.files[0].pending && catalog.files[1].pending);
        assert_eq!(catalog.files[1].size, 100_000, "{version:?}");
        assert!(catalog.files[1].seekable, "{version:?}");
        let Opened::Direct(first) = catalog.open(0, &set.parts).unwrap() else {
            panic!("it is stored");
        };
        assert!(range(&set, &first, 0, 30_000) == files[0].1);
        assert!(catalog.open(1, &set.parts).is_err());

        // What is known is shown on the way: after the first volume, at the least.
        let set = coming(&volumes);
        let mut shown = Vec::new();
        let show = &mut |c: &Catalog| shown.push(c.clone());
        read_catalog(Kind::Rar, &set.parts, &[], &Limits::default(), show).unwrap();
        assert_eq!(shown[0].files[0].path, "first.bin");
        assert!(shown[0].files[0].pending);
        // Only the headers were read for that.
        let read = set.here.lock().unwrap().len();
        assert!(read <= 4 * volumes.len(), "{version:?}: {read} blocks");
    }
}

#[test]
fn a_wrong_password_shows() {
    let files = ascii();
    let right = || Some(b"right".to_vec());
    let secret = |version, hidden| {
        let builder = Builder::new(version).password(right());
        let builder = builder.store(true).header_encryption(hidden);
        rar(builder, &files).to_bytes().unwrap()
    };
    for (what, kind, bytes) in [
        ("RAR 4", Kind::Rar, secret(ArchiveVersion::Rar29, false)),
        ("RAR 5", Kind::Rar, secret(ArchiveVersion::Rar50, false)),
        (
            "ZIP",
            Kind::Zip,
            zip(
                DEFLATED.with_aes_encryption(AesMode::Aes256, "right"),
                &files,
            ),
        ),
        (
            "7z",
            Kind::SevenZip,
            sevenzip_with(EncoderMethod::COPY, Some("right"), false, &files),
        ),
    ] {
        for passwords in [&[][..], &["wrong"]] {
            let set = coming(std::slice::from_ref(&bytes));
            // The names are there all the same.
            let catalog = list(&set, kind, passwords).unwrap();
            assert_eq!(catalog.files.len(), files.len(), "{what}");
            assert!(catalog.needs_password(), "{what}");
            let i = catalog.files.iter().position(|f| f.encrypted).unwrap();
            let e = catalog.open(i, &set.parts).unwrap_err();
            assert!(matches!(e, Error::PasswordNeeded), "{what}: {e:?}");
        }
    }
    for version in [ArchiveVersion::Rar29, ArchiveVersion::Rar50] {
        let set = coming(&[secret(version, true)]);
        let e = list(&set, Kind::Rar, &[]).unwrap_err();
        assert!(matches!(e, Error::PasswordNeeded), "{version:?}: {e:?}");
        let e = list(&set, Kind::Rar, &["wrong"]).unwrap_err();
        assert!(matches!(e, Error::WrongPassword), "{version:?}: {e:?}");
    }
}

/// A file that is stored, in a format that can tell only at its end whether the password was
/// the right one.
#[test]
fn a_large_file_isnt_read_to_its_end_for_its_password() {
    let text: Vec<u8> = (0..1_500_000u32)
        .flat_map(|i| i.wrapping_mul(2_654_435_761).to_string().into_bytes())
        .collect();
    assert!(text.len() > 12 << 20);
    let files = vec![("large.txt", text)];
    let builder = Builder::new(ArchiveVersion::Rar29).store(true);
    let builder = builder.password(Some(b"right".to_vec()));
    let bytes = rar(builder, &files).to_bytes().unwrap();
    for (kind, bytes) in [
        (Kind::Rar, bytes),
        (
            Kind::SevenZip,
            sevenzip_with(EncoderMethod::COPY, Some("right"), false, &files),
        ),
    ] {
        let set = coming(std::slice::from_ref(&bytes));
        assert!(list(&set, kind, &["wrong"]).unwrap().needs_password());
        assert!(
            !list(&set, kind, &["wrong", "right"])
                .unwrap()
                .needs_password()
        );
        let read = set.here.lock().unwrap().len() as u64 * BLOCK;
        assert!(read < 6 << 20, "{kind:?}: {read}");
    }
}
