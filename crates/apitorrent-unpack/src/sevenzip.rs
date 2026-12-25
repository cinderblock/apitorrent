//! 7z archives, with the `sevenz-rust2` crate.

pub(crate) mod place;

use apitorrent_text::text;
use std::collections::HashMap;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use sevenz_rust2::{ArchiveReader, NtTime, Password};

use crate::contents::{Entry, Planned, What};
use crate::joined::Joined;
use crate::out::Out;
use crate::{Error, Limits, Reader, read_failed};

pub(crate) struct SevenZip {
    archive: ArchiveReader<BufReader<Joined>>,
}

fn failed(e: sevenz_rust2::Error) -> Error {
    use sevenz_rust2::Error as E;
    match e {
        E::PasswordRequired => Error::PasswordNeeded,
        E::MaybeBadPassword(_) => Error::WrongPassword,
        E::UnsupportedCompressionMethod(method) => Error::Unsupported(text!(
            "it is compressed with a method that can't be read ({method})",
            method
        )),
        E::MaxMemLimited { .. } => Error::Unsupported(text!("it needs too much memory to unpack")),
        E::UnsupportedVersion { .. } | E::ExternalUnsupported | E::Unsupported(_) => {
            Error::Unsupported(text!("this kind of 7z archive can't be read"; e))
        }
        E::Io(e, _) => read_failed(e),
        e => Error::Damaged(e.to_string()),
    }
}

impl SevenZip {
    pub fn open(parts: &[PathBuf], password: Option<&str>, limits: &Limits) -> Result<Self, Error> {
        let joined = Joined::new(Arc::new(parts.to_vec())).map_err(read_failed)?;
        Ok(Self {
            archive: open(joined, password, limits)?,
        })
    }
}

/// In KiB, with a little on top for what isn't the dictionary itself.
fn memory(limits: &Limits) -> usize {
    usize::try_from(limits.dictionary / 1024 + 64 * 1024).unwrap_or(usize::MAX)
}

fn open(
    joined: Joined,
    password: Option<&str>,
    limits: &Limits,
) -> Result<ArchiveReader<BufReader<Joined>>, Error> {
    let password = password.map_or_else(Password::empty, Password::from);
    let joined = BufReader::new(joined);
    let mut archive =
        ArchiveReader::new_with_memory_limit(joined, password, memory(limits)).map_err(failed)?;
    archive.set_thread_count(1);
    Ok(archive)
}

fn entries(archive: &sevenz_rust2::Archive) -> Vec<Entry> {
    let entries = archive.files.iter().enumerate().map(|(i, file)| {
        let attributes = file.windows_attributes();
        // Unix programs keep the mode in the upper half.
        let mode = if attributes & 0x8000 == 0 {
            0
        } else {
            attributes >> 16
        };
        let what = match What::of_attributes(attributes & 0x7fff, file.is_directory()) {
            _ if file.is_anti_item() => What::Other,
            What::File | What::Folder => What::of_mode(mode, file.is_directory()),
            other => other,
        };
        let modified = file.last_modified_date();
        Entry {
            name: file.name().to_owned(),
            what,
            size: file.size(),
            modified: (modified != NtTime::default()).then(|| SystemTime::from(modified)),
            encrypted: archive.is_file_encrypted(i),
        }
    });
    entries.collect()
}

impl Reader for SevenZip {
    fn entries(&self) -> Result<Vec<Entry>, Error> {
        Ok(entries(self.archive.archive()))
    }

    fn unpack(&mut self, planned: &[Planned], out: &Out) -> Result<(), Error> {
        // Files come in the order of their data, so they are told apart by name. No two of
        // them have the same one: `contents::check` saw to that.
        let files = &self.archive.archive().files;
        let by_name: HashMap<String, Planned> = files
            .iter()
            .zip(planned)
            .filter(|(_, p)| !p.folder)
            .map(|(file, p)| (file.name().to_owned(), p.clone()))
            .collect();
        self.archive
            .for_each_entries(|file, reader| {
                if !file.is_directory() {
                    let entry = by_name
                        .get(file.name())
                        .ok_or(sevenz_rust2::Error::FileNotFound)?;
                    out.copy(entry, reader)?;
                }
                Ok(true)
            })
            .map_err(failed)
    }
}
