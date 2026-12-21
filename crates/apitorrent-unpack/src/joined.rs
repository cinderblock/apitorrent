//! One file from the parts it was cut into (`.7z.001`, `.zip.001`).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

/// Reads the parts one after the other. Only one is open at a time: there can be hundreds.
pub(crate) struct Joined {
    /// Each part and where it ends in the whole.
    parts: Vec<(PathBuf, u64)>,
    at: u64,
    open: Option<(usize, File)>,
}

impl Joined {
    pub fn new(paths: &[PathBuf]) -> io::Result<Self> {
        let mut end = 0;
        let parts = paths
            .iter()
            .map(|p| {
                end += std::fs::metadata(p)?.len();
                Ok((p.clone(), end))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            parts,
            at: 0,
            open: None,
        })
    }

    fn len(&self) -> u64 {
        self.parts.last().map_or(0, |(_, end)| *end)
    }
}

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let i = self.parts.partition_point(|(_, end)| *end <= self.at);
        let Some((path, end)) = self.parts.get(i) else {
            return Ok(0);
        };
        let start = if i == 0 { 0 } else { self.parts[i - 1].1 };
        let file = match &mut self.open {
            Some((open, file)) if *open == i => file,
            open => &mut open.insert((i, File::open(path)?)).1,
        };
        file.seek(SeekFrom::Start(self.at - start))?;
        let most = usize::try_from(end - self.at).map_or(buf.len(), |left| left.min(buf.len()));
        let n = file.read(&mut buf[..most])?;
        if n == 0 && most > 0 {
            // It was cut since its size was read.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Joined {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.len().checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_parts() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["abc", "", "defg"]
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let path = dir.path().join(i.to_string());
                std::fs::write(&path, text).unwrap();
                path
            })
            .collect();
        let mut joined = Joined::new(&paths).unwrap();
        let mut all = String::new();
        joined.read_to_string(&mut all).unwrap();
        assert_eq!(all, "abcdefg");
        joined.seek(SeekFrom::End(-5)).unwrap();
        let mut two = [0; 2];
        joined.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"cd");
        assert!(joined.seek(SeekFrom::Current(-9)).is_err());
    }
}
