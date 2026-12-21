//! TAR archives, with the `tar` crate. Nothing in them is compressed: every file is there as it
//! is, behind a header of its own.

use std::io::BufReader;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use tar::EntryType;

use crate::catalog::{self, Catalog, Growing, Needs, Place};
use crate::contents::{Entry, What};
use crate::joined::{Joined, Parts, ends};
use crate::{Error, Limits, read_failed};

fn what(kind: EntryType) -> What {
    match kind {
        EntryType::Regular | EntryType::Continuous => What::File,
        EntryType::Directory => What::Folder,
        EntryType::Link | EntryType::Symlink => What::Link,
        // Also a file with holes, whose data isn't in one piece.
        _ => What::Other,
    }
}

/// What is in the archive, header by header.
pub(crate) fn list(
    parts: &Arc<dyn Parts>,
    limits: &Limits,
    growing: &mut Growing<'_>,
) -> Result<Catalog, Error> {
    let joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let ends = ends(&**parts).map_err(read_failed)?;
    // No more than a header: the next one can be far away.
    let mut archive = tar::Archive::new(BufReader::with_capacity(512, joined));
    let mut catalog = Catalog::new(crate::Kind::Tar);
    for file in archive.entries_with_seek().map_err(read_failed)? {
        let file = file.map_err(read_failed)?;
        let header = file.header();
        let modified = header.mtime().ok().map(Duration::from_secs);
        let entry = Entry {
            name: String::from_utf8_lossy(&file.path_bytes()).into_owned(),
            what: what(header.entry_type()),
            size: file.size(),
            modified: modified.and_then(|at| UNIX_EPOCH.checked_add(at)),
            encrypted: false,
        };
        let listed = catalog::Listed {
            pending: false,
            needs: Needs::Of {
                ends: Arc::clone(&ends),
                start: file.raw_file_position(),
                length: file.size(),
            },
            seekable: true,
            memory: 0,
            place: Place::Plain,
            entry,
        };
        catalog.add(listed, limits)?;
        if catalog.files.len() == 1 || growing.due() {
            growing.show(&catalog);
        }
    }
    Ok(catalog)
}
