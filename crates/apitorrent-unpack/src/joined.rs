//! The parts of an archive, and one file from the parts it was cut into (`.7z.001`,
//! `.zip.001`).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

/// One part of an archive, open for reading. A read may wait until its bytes are here.
pub trait Part: Read + Seek + Send {}

impl<T: Read + Seek + Send> Part for T {}

/// The files an archive consists of, in order.
pub trait Parts: Send + Sync {
    fn count(&self) -> usize;
    /// The size of part `i`, all of it, also when it isn't here yet.
    fn size(&self, i: usize) -> io::Result<u64>;
    fn open(&self, i: usize) -> io::Result<Box<dyn Part>>;
}

/// Parts that are files on disk.
impl Parts for Vec<PathBuf> {
    fn count(&self) -> usize {
        self.len()
    }

    fn size(&self, i: usize) -> io::Result<u64> {
        Ok(std::fs::metadata(&self[i])?.len())
    }

    fn open(&self, i: usize) -> io::Result<Box<dyn Part>> {
        Ok(Box::new(File::open(&self[i])?))
    }
}

/// Reads the parts one after the other. Only one is open at a time: there can be hundreds.
pub(crate) struct Joined {
    parts: Arc<dyn Parts>,
    /// Where each part ends in the whole.
    ends: Arc<[u64]>,
    at: u64,
    open: Option<(usize, Box<dyn Part>)>,
}

/// Where each of `parts` ends in the whole.
pub(crate) fn ends(parts: &dyn Parts) -> io::Result<Arc<[u64]>> {
    let mut end = 0;
    (0..parts.count())
        .map(|i| {
            end += parts.size(i)?;
            Ok(end)
        })
        .collect()
}

impl Joined {
    pub fn new(parts: Arc<dyn Parts>) -> io::Result<Self> {
        Ok(Self {
            ends: ends(&*parts)?,
            parts,
            at: 0,
            open: None,
        })
    }

    fn len(&self) -> u64 {
        self.ends.last().copied().unwrap_or(0)
    }
}

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let i = self.ends.partition_point(|end| *end <= self.at);
        let Some(&end) = self.ends.get(i) else {
            return Ok(0);
        };
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        let file = match &mut self.open {
            Some((open, file)) if *open == i => file,
            open => &mut open.insert((i, self.parts.open(i)?)).1,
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
        let mut joined = Joined::new(Arc::new(paths)).unwrap();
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
