//! Whole archives, made here, unpacked to a real folder.

mod place;

use apitorrent_text::Text;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use rars::{ArchiveVersion, Builder};
use sevenz_rust2::encoder_options::AesEncoderOptions;
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

use super::*;

/// Lets everything through, up to `room` and `stop_at` bytes.
struct Meter {
    done: AtomicU64,
    room: u64,
    stop_at: u64,
}

impl Watch for Meter {
    fn stopped(&self) -> bool {
        self.done.load(Relaxed) >= self.stop_at
    }

    fn progress(&self, done: u64, _: u64) {
        self.done.store(done, Relaxed);
    }

    fn room(&self, more: u64) -> Result<(), Text> {
        if more <= self.room {
            Ok(())
        } else {
            Err(Text::raw("the disk is too full"))
        }
    }
}

fn meter(room: u64, stop_at: u64) -> Arc<dyn Watch> {
    Arc::new(Meter {
        done: AtomicU64::new(0),
        room,
        stop_at,
    })
}

/// Bytes that hardly compress, so that volumes fill up.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[3]
        })
        .collect()
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("read me.txt", b"hello".to_vec()),
        ("a folder/noise.bin", noise(1, 50_000)),
        ("a folder/zeros.bin", vec![0; 200_000]),
        ("ünïcode/日本.txt", noise(2, 3000)),
        ("empty", Vec::new()),
    ]
}

struct Dir(TempDir);

impl Dir {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// Write the parts of an archive, and name them.
    fn parts(&self, names: &[&str], parts: &[Vec<u8>]) -> Vec<PathBuf> {
        assert_eq!(names.len(), parts.len());
        let write = |(name, bytes): (&&str, &Vec<u8>)| {
            std::fs::write(self.at(name), bytes).unwrap();
            self.at(name)
        };
        names.iter().zip(parts).map(write).collect()
    }

    fn unpack(&self, kind: Kind, parts: &[Vec<u8>], passwords: &[&str]) -> Result<(), Error> {
        let names: Vec<_> = (0..parts.len()).map(|i| format!("in.{i}")).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let passwords: Vec<_> = passwords.iter().map(|&p| p.to_owned()).collect();
        let parts = self.parts(&names, parts);
        Archive::open(kind, parts, &passwords, Limits::default())?
            .unpack(&self.at("out"), &meter(u64::MAX, u64::MAX))
    }

    fn check(&self, expected: &[(&str, Vec<u8>)]) {
        for (name, bytes) in expected {
            let found = std::fs::read(self.at("out").join(name)).unwrap();
            assert!(found == *bytes, "{name}");
        }
        assert_eq!(count(&self.at("out")), expected.len());
    }
}

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| if p.is_dir() { count(&p) } else { 1 })
        .sum()
}

fn rar(builder: Builder, files: &[(&str, Vec<u8>)]) -> Builder {
    let mut builder = builder;
    for (name, bytes) in files {
        builder
            .add_bytes(name.as_bytes().to_vec(), bytes.clone(), None, None)
            .unwrap();
    }
    builder
}

fn zip(options: SimpleFileOptions, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        out.start_file(*name, options).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn sevenzip(password: Option<&str>, hidden: bool, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    sevenzip_with(EncoderMethod::LZMA2, password, hidden, files)
}

fn sevenzip_with(
    method: EncoderMethod,
    password: Option<&str>,
    hidden: bool,
    files: &[(&str, Vec<u8>)],
) -> Vec<u8> {
    let mut out = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let aes = password.map(|p| AesEncoderOptions::new(Password::from(p)).into());
    let method = EncoderConfiguration::new(method);
    out.set_content_methods(aes.into_iter().chain([method]).collect());
    out.set_encrypt_header(hidden);
    // One block for all, as 7-Zip makes them.
    let (entries, readers) = files
        .iter()
        .filter(|(_, bytes)| !bytes.is_empty())
        .map(|(name, bytes)| {
            let reader = sevenz_rust2::SourceReader::new(Cursor::new(bytes.clone()));
            (ArchiveEntry::new_file(name), reader)
        })
        .unzip();
    out.push_archive_entries(entries, readers).unwrap();
    for (name, _) in files.iter().filter(|(_, bytes)| bytes.is_empty()) {
        out.push_archive_entry(ArchiveEntry::new_file(name), None::<Cursor<Vec<u8>>>)
            .unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn cut(bytes: &[u8], size: usize) -> Vec<Vec<u8>> {
    bytes.chunks(size).map(<[u8]>::to_vec).collect()
}

const DEFLATED: SimpleFileOptions =
    SimpleFileOptions::DEFAULT.compression_method(CompressionMethod::Deflated);

#[test]
fn every_format_unpacks() {
    let files = files();
    for version in [ArchiveVersion::Rar29, ArchiveVersion::Rar50] {
        for solid in [false, true] {
            // Older RARs keep other names than ASCII in a field of their own, which the
            // builder leaves to its caller.
            let files: Vec<_> = files
                .iter()
                .filter(|(name, _)| version == ArchiveVersion::Rar50 || name.is_ascii())
                .cloned()
                .collect();
            let dir = Dir::new();
            let bytes = rar(Builder::new(version).solid(solid), &files)
                .to_bytes()
                .unwrap();
            dir.unpack(Kind::Rar, &[bytes], &[]).unwrap();
            dir.check(&files);
        }
    }

    let dir = Dir::new();
    let bytes = zip(DEFLATED, &files);
    dir.unpack(Kind::Zip, std::slice::from_ref(&bytes), &[])
        .unwrap();
    dir.check(&files);
    let dir = Dir::new();
    dir.unpack(Kind::Zip, &cut(&bytes, 20_000), &[]).unwrap();
    dir.check(&files);

    let dir = Dir::new();
    let bytes = sevenzip(None, false, &files);
    dir.unpack(Kind::SevenZip, std::slice::from_ref(&bytes), &[])
        .unwrap();
    dir.check(&files);
    let dir = Dir::new();
    dir.unpack(Kind::SevenZip, &cut(&bytes, 20_000), &[])
        .unwrap();
    dir.check(&files);
}

#[test]
fn rar_volumes_are_read_as_one() {
    let files = vec![("big.bin", noise(3, 100_000)), ("small.txt", b"x".to_vec())];
    let volumes = rar(
        Builder::new(ArchiveVersion::Rar50).volume_size(Some(20_000)),
        &files,
    )
    .build_volumes(None)
    .unwrap();
    assert!(volumes.len() > 4);
    let dir = Dir::new();
    dir.unpack(Kind::Rar, &volumes, &[]).unwrap();
    dir.check(&files);

    // The last one isn't there, which only the volume before it can tell.
    let dir = Dir::new();
    let names: Vec<_> = (1..volumes.len())
        .map(|i| format!("x.part{i}.rar"))
        .collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let parts = dir.parts(&names, &volumes[..volumes.len() - 1]);
    let e = Archive::open(Kind::Rar, parts, &[], Limits::default()).unwrap_err();
    let last = format!("x.part{}.rar", volumes.len());
    assert!(
        matches!(&e, Error::MissingPart(name) if *name == last),
        "{e:?}"
    );
}

#[test]
fn passwords_are_tried_in_turn() {
    let files = files();
    let ascii: Vec<_> = files
        .iter()
        .filter(|(n, _)| n.is_ascii())
        .cloned()
        .collect();
    let secret = |version, hidden| {
        let builder = Builder::new(version)
            .password(Some(b"right".to_vec()))
            .header_encryption(hidden);
        rar(builder, &ascii).to_bytes().unwrap()
    };
    let aes = DEFLATED.with_aes_encryption(AesMode::Aes256, "right");
    for (what, kind, bytes) in [
        ("RAR 4", Kind::Rar, secret(ArchiveVersion::Rar29, false)),
        (
            "RAR 4, names",
            Kind::Rar,
            secret(ArchiveVersion::Rar29, true),
        ),
        ("RAR 5", Kind::Rar, secret(ArchiveVersion::Rar50, false)),
        (
            "RAR 5, names",
            Kind::Rar,
            secret(ArchiveVersion::Rar50, true),
        ),
        ("ZIP", Kind::Zip, zip(aes, &ascii)),
        ("7z", Kind::SevenZip, sevenzip(Some("right"), false, &ascii)),
        (
            "7z, names",
            Kind::SevenZip,
            sevenzip(Some("right"), true, &ascii),
        ),
    ] {
        let archive = [bytes];
        let dir = Dir::new();
        dir.unpack(kind, &archive, &["wrong", "not this", "right", "other"])
            .unwrap_or_else(|e| panic!("{what}: {e:?}"));
        dir.check(&ascii);

        let e = Dir::new().unpack(kind, &archive, &[]).unwrap_err();
        assert!(matches!(e, Error::PasswordNeeded), "{what}: {e:?}");
        let e = Dir::new()
            .unpack(kind, &archive, &["wrong", "no"])
            .unwrap_err();
        assert!(matches!(e, Error::WrongPassword), "{what}: {e:?}");
    }
}

#[test]
fn links_are_refused_in_every_format() {
    let mut links = Vec::new();
    for version in [ArchiveVersion::Rar29, ArchiveVersion::Rar50] {
        let mut builder = Builder::new(version);
        builder
            .add_unix_symlink(b"link".to_vec(), b"/etc".to_vec(), false, None, None)
            .unwrap();
        links.push((Kind::Rar, builder.to_bytes().unwrap()));
    }
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    out.add_symlink("link", "/etc", DEFLATED).unwrap();
    links.push((Kind::Zip, out.finish().unwrap().into_inner()));
    let mut out = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let mut entry = ArchiveEntry::new_file("link");
    entry.has_windows_attributes = true;
    entry.windows_attributes = 0x8000 | (0o120_777 << 16);
    out.push_archive_entry(entry, Some(Cursor::new(b"/etc".to_vec())))
        .unwrap();
    links.push((Kind::SevenZip, out.finish().unwrap().into_inner()));

    for (kind, bytes) in links {
        let dir = Dir::new();
        let e = dir.unpack(kind, &[bytes], &[]).unwrap_err();
        assert!(e.to_string().ends_with("is a link"), "{kind:?}: {e}");
        assert!(!dir.at("out").exists());
    }
}

#[test]
fn an_archive_cant_write_elsewhere() {
    for name in [
        "../escaped",
        "a/../../escaped",
        "/tmp/escaped",
        r"..\escaped",
        r"C:\escaped",
    ] {
        let files = [("fine", b"x".to_vec()), (name, b"x".to_vec())];
        for (kind, bytes) in [
            (Kind::Zip, zip(DEFLATED, &files)),
            (Kind::SevenZip, sevenzip(None, false, &files)),
        ] {
            let dir = Dir::new();
            let e = dir.unpack(kind, &[bytes], &[]).unwrap_err();
            assert!(matches!(e, Error::Refused(_)), "{kind:?} {name}: {e:?}");
            assert!(!dir.at("out").exists() && !dir.at("escaped").exists());
        }
    }
}

#[test]
fn a_size_that_isnt_true_is_caught() {
    let bytes = zip(DEFLATED, &[("bomb", vec![0; 5_000_000])]);
    let size = 5_000_000u32.to_le_bytes();
    // Both headers say how large the file is. Make it look small.
    let mut lying = bytes.clone();
    for at in 0..lying.len() - 4 {
        if lying[at..at + 4] == size {
            lying[at..at + 4].copy_from_slice(&100u32.to_le_bytes());
        }
    }
    assert_ne!(bytes, lying);
    let dir = Dir::new();
    let e = dir.unpack(Kind::Zip, &[lying], &[]).unwrap_err();
    assert!(matches!(e, Error::Damaged(_)), "{e:?}");
    assert!(std::fs::metadata(dir.at("out/bomb")).unwrap().len() <= 100);

    // And an honest one is refused before anything is written.
    let limits = Limits {
        bytes: 1000,
        ratio: 10,
        ..Limits::default()
    };
    let parts = dir.parts(&["bomb.zip"], &[bytes]);
    let e = Archive::open(Kind::Zip, parts, &[], limits).unwrap_err();
    assert!(matches!(e, Error::Refused(_)), "{e:?}");
}

#[test]
fn damage_a_full_disk_and_a_stop_end_it() {
    let files = [("noise", noise(4, 3_000_000))];
    let bytes = rar(Builder::new(ArchiveVersion::Rar50), &files)
        .to_bytes()
        .unwrap();
    let dir = Dir::new();
    let parts = dir.parts(&["a.rar"], std::slice::from_ref(&bytes));
    let unpack = |to: &str, watch| {
        Archive::open(Kind::Rar, parts.clone(), &[], Limits::default())
            .unwrap()
            .unpack(&dir.at(to), &watch)
    };
    let e = unpack("full", meter(2_000_000, u64::MAX)).unwrap_err();
    assert!(matches!(e, Error::NoRoom(_)), "{e:?}");
    assert!(!dir.at("full").exists());
    let e = unpack("stopped", meter(u64::MAX, 1_000_000)).unwrap_err();
    assert!(matches!(e, Error::Stopped), "{e:?}");
    // A folder that is there already is left alone.
    std::fs::create_dir(dir.at("taken")).unwrap();
    assert!(unpack("taken", meter(u64::MAX, u64::MAX)).is_err());

    let mut damaged = bytes;
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0xff;
    let e = Dir::new().unpack(Kind::Rar, &[damaged], &[]).unwrap_err();
    assert!(matches!(e, Error::Damaged(_)), "{e:?}");
    for kind in [Kind::Rar, Kind::Zip, Kind::SevenZip] {
        let e = Dir::new()
            .unpack(kind, &[noise(5, 1000)], &["x"])
            .unwrap_err();
        assert!(matches!(e, Error::Damaged(_)), "{kind:?}: {e:?}");
    }
}

#[cfg(unix)]
#[test]
fn nothing_becomes_executable() {
    use std::os::unix::fs::PermissionsExt;
    let bytes = zip(
        DEFLATED.unix_permissions(0o4777),
        &[("run", b"#!/bin/sh".to_vec())],
    );
    let dir = Dir::new();
    dir.unpack(Kind::Zip, &[bytes], &[]).unwrap();
    let mode = std::fs::metadata(dir.at("out/run"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o7111, 0);
}

#[test]
fn times_are_kept() {
    let at = rars::Timestamp::from_unix_seconds(1_600_000_000);
    let mut builder = Builder::new(ArchiveVersion::Rar50);
    builder
        .add_bytes(b"old".to_vec(), b"x".to_vec(), Some(at), None)
        .unwrap();
    let dir = Dir::new();
    dir.unpack(Kind::Rar, &[builder.to_bytes().unwrap()], &[])
        .unwrap();
    let modified = std::fs::metadata(dir.at("out/old"))
        .unwrap()
        .modified()
        .unwrap();
    let secs = modified
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(secs, 1_600_000_000);
}
