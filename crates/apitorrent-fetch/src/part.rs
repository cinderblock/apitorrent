//! The unfinished file.

use apitorrent_text::text;
use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};

use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

/// An unfinished file, open for writing at its end.
#[derive(Debug)]
pub(crate) struct Part {
    file: File,
    len: u64,
}

impl Part {
    /// Open the file at `path`, or make it, and cut it to `len` bytes: what is known to be
    /// good. It has fewer if it was shorter.
    pub async fn open(path: &Path, len: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .await?;
        let len = len.min(file.metadata().await?.len());
        let mut part = Self { file, len };
        part.cut(len).await?;
        Ok(part)
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Keep only the first `len` bytes.
    pub async fn cut(&mut self, len: u64) -> io::Result<()> {
        self.file.flush().await?;
        self.file.set_len(len).await?;
        self.file.seek(SeekFrom::Start(len)).await?;
        self.len = len;
        Ok(())
    }

    /// The bytes from `from` to the end.
    pub async fn tail(&mut self, from: u64) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(from)).await?;
        let mut out = Vec::new();
        self.file.read_to_end(&mut out).await?;
        Ok(out)
    }

    pub async fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.file.write_all(data).await?;
        self.len += data.len() as u64;
        Ok(())
    }

    /// Wait until all of it is on the disk.
    pub async fn sync(&mut self) -> io::Result<()> {
        self.file.flush().await?;
        self.file.sync_data().await
    }
}

/// Give a finished file its place: `name` in `dir`, or `name (2)` and so on when that is
/// taken. Never replaces a file. Both must be on the same disk.
pub fn settle(part: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    // The rename replaces our own empty file.
    let path = claim(dir, name)?;
    if let Err(e) = std::fs::rename(part, &path) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Make an empty file, so that nothing else can take its name: `name` in `dir`, or `name (2)`
/// and so on when that is taken.
pub fn claim(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let (stem, ending) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    for n in 1..10_000 {
        let path = dir.join(match n {
            1 => name.to_owned(),
            n => format!("{stem} ({n}){ending}"),
        });
        match std::fs::File::create_new(&path) {
            Ok(_) => return Ok(path),
            // Windows says something else about a folder of that name.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists || path.is_dir() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        text!("there are too many files called \"{name}\"", name),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let put = |text: &str, name: &str| {
            let part = dir.join("x.part");
            std::fs::write(&part, text).unwrap();
            let at = settle(&part, dir, name).unwrap();
            assert!(!part.exists());
            assert_eq!(std::fs::read_to_string(&at).unwrap(), text);
            at.file_name().unwrap().to_str().unwrap().to_owned()
        };
        assert_eq!(put("1", "a.iso"), "a.iso");
        assert_eq!(put("2", "a.iso"), "a (2).iso");
        assert_eq!(put("3", "a.iso"), "a (3).iso");
        assert_eq!(put("4", ".env"), ".env");
        assert_eq!(put("5", ".env"), ".env (2)");
        std::fs::create_dir(dir.join("b")).unwrap();
        assert_eq!(put("6", "b"), "b (2)");
        assert_eq!(std::fs::read_to_string(dir.join("a.iso")).unwrap(), "1");
    }
}
