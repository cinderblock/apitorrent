//! ZIP archives, with the `zip` crate.

pub(crate) mod place;

use apitorrent_text::text;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use zip::ZipArchive;
use zip::extra_fields::ExtraField;
use zip::read::ZipFileEntry;
use zip::result::ZipError;

use crate::contents::{Entry, Planned, What};
use crate::joined::Joined;
use crate::out::Out;
use crate::{Error, Reader, read_failed};

pub(crate) struct Zip {
    archive: ZipArchive<BufReader<Joined>>,
    entries: Vec<Entry>,
    password: Option<String>,
}

fn failed(e: ZipError) -> Error {
    match e {
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Error::PasswordNeeded,
        ZipError::InvalidPassword => Error::WrongPassword,
        ZipError::UnsupportedArchive(why) => {
            Error::Unsupported(text!("this kind of ZIP archive can't be read: {why}", why))
        }
        ZipError::CompressionMethodNotSupported(method) => Error::Unsupported(text!(
            "it is compressed with a method that can't be read ({method})",
            method
        )),
        ZipError::InvalidArchive(why) => Error::Damaged(why.to_string()),
        ZipError::Io(e) => read_failed(e),
        e => Error::Damaged(e.to_string()),
    }
}

/// What the list at the end of the archive says about a file. The time isn't in it.
fn entry(file: &ZipFileEntry<'_>) -> Result<Entry, Error> {
    let decoded = file.name().map_err(failed)?;
    // Programs that write UTF-8 without saying so.
    let name = match std::str::from_utf8(file.name_raw()) {
        Ok(utf8) if !utf8.is_ascii() => utf8.to_owned(),
        _ => decoded.into_owned(),
    };
    let folder = file.is_dir() || name.ends_with('\\');
    Ok(Entry {
        what: What::of_mode(file.unix_mode().unwrap_or(0), folder),
        name,
        size: file.size(),
        modified: None,
        encrypted: file.encrypted(),
    })
}

impl Zip {
    pub fn open(parts: &[PathBuf], password: Option<&str>) -> Result<Self, Error> {
        let joined = Joined::new(Arc::new(parts.to_vec())).map_err(read_failed)?;
        let mut archive = ZipArchive::new(BufReader::new(joined)).map_err(failed)?;
        let entries = (0..archive.len())
            .map(|i| {
                let file = archive.by_index_raw(i).map_err(failed)?;
                let modified = file.extra_data_fields().find_map(|f| match f {
                    ExtraField::ExtendedTimestamp(t) => t.mod_time(),
                    _ => None,
                });
                Ok(Entry {
                    modified: modified
                        .map(|secs| UNIX_EPOCH + Duration::from_secs(u64::from(secs))),
                    ..entry(&file.entry())?
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            archive,
            entries,
            password: password.map(str::to_owned),
        })
    }
}

impl Reader for Zip {
    fn entries(&self) -> Result<Vec<Entry>, Error> {
        Ok(self.entries.clone())
    }

    fn unpack(&mut self, planned: &[Planned], out: &Out) -> Result<(), Error> {
        for (i, entry) in planned.iter().enumerate().filter(|(_, p)| !p.folder) {
            let mut file = match &self.password {
                Some(password) if entry.encrypted => {
                    self.archive.by_index_decrypt(i, password.as_bytes())
                }
                _ => self.archive.by_index(i),
            }
            .map_err(failed)?;
            out.copy(entry, &mut file).map_err(read_failed)?;
        }
        Ok(())
    }
}
