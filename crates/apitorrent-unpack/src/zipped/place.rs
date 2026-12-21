//! Files of a ZIP archive, read in place.

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use zip::read::{OwnedZipFileEntry, ZipReadOptions};
use zip::{CompressionMethod, ZipArchive};

use super::{entry, failed};
use crate::catalog::{self, Catalog, Needs, Place, Take};
use crate::joined::{Joined, Parts, ends};
use crate::{Error, Limits, read_failed};

/// The size of the header in front of a file, without its name and extra fields.
const HEADER: usize = 30;

pub(crate) fn list(parts: &Arc<dyn Parts>, limits: &Limits) -> Result<Catalog, Error> {
    let joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let archive = ZipArchive::new(BufReader::new(joined)).map_err(failed)?;
    let ends = ends(&**parts).map_err(read_failed)?;
    let mut catalog = Catalog::new(crate::Kind::Zip);
    for i in 0..archive.len() {
        // Only what the list at the end says: the header before each file may not be here.
        let file = archive.by_index_data(i).map_err(failed)?;
        // The extra fields in that header can be others than in the list.
        let header = (HEADER + file.name_raw().len()) as u64 + 1024;
        let length = header.saturating_add(file.compressed_size());
        let method = file.compression();
        let entry = entry(&file)?;
        let whole = file.size() == file.compressed_size();
        let listed = catalog::Listed {
            pending: false,
            needs: Needs::Of {
                ends: Arc::clone(&ends),
                start: file.header_start(),
                length,
            },
            seekable: method == CompressionMethod::Stored && !entry.encrypted && whole,
            memory: match method {
                CompressionMethod::Stored | CompressionMethod::Deflated => 1 << 20,
                _ => 32 << 20,
            },
            place: Place::Zip(Arc::new(OwnedZipFileEntry::from(file))),
            entry,
        };
        catalog.add(listed, limits)?;
    }
    Ok(catalog)
}

/// Where a file's data starts. The header in front of it says how long it is itself.
pub(crate) fn data_start(file: &OwnedZipFileEntry, parts: &Arc<dyn Parts>) -> Result<u64, Error> {
    let mut joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let start = file.header_start();
    joined.seek(SeekFrom::Start(start)).map_err(read_failed)?;
    let mut header = [0; HEADER];
    joined.read_exact(&mut header).map_err(read_failed)?;
    if header[..4] != *b"PK\x03\x04" {
        return Err(Error::Damaged("a file isn't where it should be".to_owned()));
    }
    let two = |at: usize| u64::from(u16::from_le_bytes([header[at], header[at + 1]]));
    Ok(start + HEADER as u64 + two(26) + two(28))
}

pub(crate) fn decode(
    file: &OwnedZipFileEntry,
    parts: &Arc<dyn Parts>,
    password: Option<&str>,
    mut take: Take,
) -> Result<(), Error> {
    let joined = Joined::new(Arc::clone(parts)).map_err(read_failed)?;
    let mut joined = BufReader::new(joined);
    let options = ZipReadOptions::new().password(password.map(str::as_bytes));
    let entry = file.as_ref();
    let mut file = entry.with_reader(&mut joined, options).map_err(failed)?;
    catalog::hand_over(&mut file, &mut take).map_err(read_failed)
}
