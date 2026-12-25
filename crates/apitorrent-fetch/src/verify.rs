//! Checking a file against the checksum its publisher gives.

use apitorrent_text::{Text, text};
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::str::FromStr;

use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

/// A checksum in hex, told apart by its length: SHA-1, SHA-256, or SHA-512.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checksum(Vec<u8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub struct BadChecksum;

impl BadChecksum {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        text!(
            "that isn't a SHA-1, SHA-256, or SHA-512 checksum: those have 40, 64, or 128 hex digits"
        )
    }
}

apitorrent_text::told!(BadChecksum);

impl FromStr for Checksum {
    type Err = BadChecksum;

    /// With or without the kind in front (`sha256:…`).
    fn from_str(s: &str) -> Result<Self, BadChecksum> {
        let s = s.trim();
        let (kind, digits) = s.split_once(':').unwrap_or(("", s));
        let bytes = hex::decode(digits.trim()).map_err(|_| BadChecksum)?;
        let sum = Self(bytes);
        match sum.kind() {
            Some(k) if kind.is_empty() || kind.replace('-', "").eq_ignore_ascii_case(k) => Ok(sum),
            _ => Err(BadChecksum),
        }
    }
}

impl std::fmt::Display for Checksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = self.kind().unwrap_or_default();
        write!(f, "{kind}:{}", hex::encode(&self.0))
    }
}

impl Checksum {
    fn kind(&self) -> Option<&'static str> {
        match self.0.len() {
            20 => Some("sha1"),
            32 => Some("sha256"),
            64 => Some("sha512"),
            _ => None,
        }
    }

    /// Whether the file has this checksum. Reads all of it.
    pub(crate) fn matches(&self, path: &Path) -> std::io::Result<bool> {
        Ok(match self.0.len() {
            20 => digest::<Sha1>(path)? == self.0,
            32 => digest::<Sha256>(path)? == self.0,
            _ => digest::<Sha512>(path)? == self.0,
        })
    }
}

fn digest<D: Digest>(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut hash = D::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().to_vec());
        }
        hash.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "abc").unwrap();
        for sum in [
            "a9993e364706816aba3e25717850c26c9cd0d89d",
            "SHA-256: BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
        ] {
            let sum: Checksum = sum.parse().unwrap();
            assert!(sum.matches(&file).unwrap(), "{sum}");
            assert_eq!(sum.to_string().parse(), Ok(sum));
        }
        let other: Checksum = "00".repeat(64).parse().unwrap();
        assert!(!other.matches(&file).unwrap());
        for bad in ["", "abc", "md5:900150983cd24fb0d6963f7d28e17f72"] {
            assert_eq!(bad.parse::<Checksum>(), Err(BadChecksum), "{bad}");
        }
        let wrong_kind = format!("sha512:{}", "00".repeat(32));
        assert_eq!(wrong_kind.parse::<Checksum>(), Err(BadChecksum));
    }
}
