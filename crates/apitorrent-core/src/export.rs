//! The `.torrent` files of torrents that are here: one, or several in a zip.
//!
//! A `.torrent` holds its space's tracker passkeys, so it is always the one of the space asked
//! about, never that of the same torrent in another space.

use apitorrent_text::text;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Seek as _, SeekFrom, Write as _};

use apitorrent_metainfo::sanitize;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::{Core, CoreError, Key, import};

/// How many are read from the database at a time.
const BATCH: usize = 64;

impl Core {
    /// A torrent's name, and its `.torrent` file with the trackers it has now.
    pub async fn export_torrent(&self, key: &Key) -> Result<(String, Vec<u8>), CoreError> {
        let mut found = self.torrent_files(vec![key.clone()]).await?;
        Ok(found.remove(0))
    }

    /// The `.torrent` files of `keys`, in a zip: a temporary file, gone once it is closed.
    /// All of them or none: one without a `.torrent` fails the whole.
    pub async fn export_torrents(&self, keys: &[Key]) -> Result<File, CoreError> {
        if keys.is_empty() {
            return Err(CoreError::InvalidRequest(text!("no torrents were named")));
        }
        let mut seen = HashSet::new();
        let mut keys = keys.to_vec();
        keys.retain(|k| seen.insert(k.clone()));
        let waiting = {
            let pending = self.inner.pending.read().expect("pending lock poisoned");
            keys.iter().filter(|k| pending.contains_key(k)).count()
        };
        if waiting > 0 {
            return Err(no_metadata(waiting, keys.len()));
        }
        let dir = self.inner.config.data_dir.clone();
        let file = blocking(move || tempfile::tempfile_in(dir)).await?;
        // Boxed: a writer is big, and it would make every future that holds this one big.
        let mut zip = Box::new(Zip {
            out: ZipWriter::new(file),
            names: HashSet::new(),
        });
        for batch in keys.chunks(BATCH) {
            let ids: Vec<String> = batch.iter().map(|k| k.id.clone()).collect();
            let found = self.torrent_files(batch.to_vec()).await?;
            zip = blocking(move || {
                for (id, (name, bytes)) in ids.iter().zip(&found) {
                    zip.add(name, id, bytes)?;
                }
                Ok(zip)
            })
            .await?;
        }
        blocking(move || {
            let mut file = zip.out.finish()?;
            file.seek(SeekFrom::Start(0))?;
            Ok(file)
        })
        .await
    }

    /// The name and `.torrent` of each of `keys`, in their order.
    async fn torrent_files(&self, keys: Vec<Key>) -> Result<Vec<(String, Vec<u8>)>, CoreError> {
        // Its name, and its trackers where they aren't the `.torrent`'s own.
        let mut about = Vec::with_capacity(keys.len());
        {
            let pending = self.inner.pending.read().expect("pending lock poisoned");
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            for k in &keys {
                if pending.contains_key(k) {
                    return Err(no_metadata(1, 1));
                }
                let e = torrents.get(k).ok_or(CoreError::NotFound)?;
                let changed = (e.trackers != e.torrent.trackers).then(|| e.trackers.clone());
                about.push((e.name().to_owned(), changed));
            }
        }
        let files = self
            .db(move |db| {
                keys.iter()
                    .map(|k| db.torrent_file_of(k))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .await?;
        about
            .into_iter()
            .zip(files)
            .map(|((name, changed), bytes)| {
                let bytes = bytes.ok_or(CoreError::NotFound)?;
                let bytes = match changed {
                    None => bytes,
                    Some(tiers) => import::with_trackers(&bytes, &tiers).ok_or_else(|| {
                        CoreError::InvalidTorrent(text!(
                            "the stored .torrent of {name} is broken",
                            name
                        ))
                    })?,
                };
                Ok((name, bytes))
            })
            .collect()
    }
}

fn no_metadata(waiting: usize, of: usize) -> CoreError {
    CoreError::InvalidRequest(if of == 1 {
        text!("it has no .torrent file yet: the magnet link is still waiting for its metadata")
    } else {
        text!(
            "{waiting} of the {total} have no .torrent file yet: their magnet links are still \
             waiting for metadata",
            waiting,
            total = of
        )
    })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, CoreError> {
    Ok(tokio::task::spawn_blocking(f)
        .await
        .expect("writing a zip panicked")?)
}

struct Zip {
    out: ZipWriter<File>,
    /// The names in it, in lower case: it may be unpacked where case doesn't matter.
    names: HashSet<String>,
}

impl Zip {
    fn add(&mut self, name: &str, id: &str, bytes: &[u8]) -> io::Result<()> {
        let file = self.free_name(name, id);
        let options = SimpleFileOptions::default().unix_permissions(0o600);
        self.out.start_file(file, options)?;
        self.out.write_all(bytes)
    }

    /// `name` as a file name that every system takes, and that isn't in the zip yet.
    fn free_name(&mut self, name: &str, id: &str) -> String {
        let short = id.get(..8).unwrap_or(id);
        [name.to_owned(), format!("{short} {name}"), id.to_owned()]
            .into_iter()
            .map(|n| sanitize::component(format!("{n}.torrent").as_bytes()))
            .find(|n| self.names.insert(n.to_lowercase()))
            .unwrap_or_else(|| format!("{id}.{}.torrent", self.names.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_a_zip() {
        let mut z = Zip {
            out: ZipWriter::new(tempfile::tempfile().unwrap()),
            names: HashSet::new(),
        };
        let id = "0123456789abcdef";
        assert_eq!(z.free_name("Show", id), "Show.torrent");
        assert_eq!(z.free_name("show", id), "01234567 show.torrent");
        assert_eq!(z.free_name("SHOW", id), "0123456789abcdef.torrent");
        assert_eq!(z.free_name("show", id), "0123456789abcdef.3.torrent");
        let up = z.free_name("../../etc/passwd", id);
        assert!(
            !up.contains(['/', '\\']) && up.ends_with(".torrent"),
            "{up}"
        );
        let long = z.free_name(&"x".repeat(400), id);
        assert!(long.len() <= 255 && long.ends_with(".torrent"), "{long}");
    }
}
