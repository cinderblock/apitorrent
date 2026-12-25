//! RAR archives, with the `rars` crate.

pub(crate) mod place;

use apitorrent_text::text;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rars::{ArchiveMember, ArchiveReadOptions, ArchiveReader, AttrSource, ErrorKind};

use crate::contents::{Entry, Planned, What};
use crate::out::Out;
use crate::{Error, Limits, Reader, name_of, read_failed};

pub(crate) struct Rar {
    /// Every volume, in order.
    volumes: Vec<rars::Archive>,
    members: Vec<ArchiveMember>,
    password: Option<String>,
    dictionary: u64,
}

fn failed(e: &rars::Error) -> Error {
    match e.kind() {
        ErrorKind::PasswordRequired => Error::PasswordNeeded,
        ErrorKind::BadPassword => Error::WrongPassword,
        ErrorKind::UnsupportedFeature => {
            Error::Unsupported(text!("this kind of RAR archive can't be read"; e))
        }
        ErrorKind::ResourceLimit => {
            Error::Unsupported(text!("it needs too much memory to unpack"; e))
        }
        ErrorKind::Io => read_failed(std::io::Error::other(e.to_string())),
        _ => Error::Damaged(e.to_string()),
    }
}

fn to_open<'a>(password: Option<&'a str>, limits: &Limits) -> ArchiveReadOptions<'a> {
    ArchiveReadOptions::with_optional_password(password.map(str::as_bytes))
        // The headers of one volume: a few more than there may be files.
        .with_max_header_count(limits.entries as u64 + 1000)
        .with_max_header_bytes(256 << 20)
}

fn to_unpack(password: Option<&str>, dictionary: u64) -> ArchiveReadOptions<'_> {
    ArchiveReadOptions::with_optional_password(password.map(str::as_bytes))
        .with_max_rar50_dictionary_bytes(dictionary)
        .with_strict_member_sizes(true)
        // Never the programs that old archives can bring along to filter their data.
        .with_rar3_vm_programs(false)
}

impl Rar {
    pub fn open(parts: &[PathBuf], password: Option<&str>, limits: &Limits) -> Result<Self, Error> {
        let options = to_open(password, limits);
        let volumes = parts
            .iter()
            .map(|path| {
                ArchiveReader::read_path_with_options(path, options).map_err(|e| failed(&e))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(last) = volumes.last()
            && last.has_next_volume() == Some(true)
        {
            let next = volumes[0]
                .volume_path(&parts[0], volumes.len())
                .map_or_else(|| "the next part".to_owned(), |path| name_of(&path));
            return Err(Error::MissingPart(next));
        }
        let members = rars::volume_members(&volumes).map_err(|e| failed(&e))?;
        Ok(Self {
            volumes,
            members,
            password: password.map(str::to_owned),
            dictionary: limits.dictionary,
        })
    }
}

fn what(member: &ArchiveMember) -> What {
    let meta = &member.meta;
    if meta.is_redirection {
        return What::Link;
    }
    let attributes = u32::try_from(meta.file_attr).unwrap_or(u32::MAX);
    match meta.attr_source() {
        AttrSource::Unix => What::of_mode(attributes, meta.is_directory),
        AttrSource::Dos => What::of_attributes(attributes, meta.is_directory),
        _ if meta.is_directory => What::Folder,
        _ => What::File,
    }
}

fn modified(member: &ArchiveMember) -> Option<SystemTime> {
    let at = member.meta.modification_time()?;
    let secs = u64::try_from(at.unix_seconds()).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(secs, at.nanoseconds()))
}

fn entry(
    member: &ArchiveMember,
    encoding: Option<rars::filename::LegacyNameEncoding>,
) -> Result<Entry, Error> {
    let name = member.decoded_name(encoding).map_err(|e| failed(&e))?;
    Ok(Entry {
        name: String::from_utf8_lossy(&name).into_owned(),
        what: what(member),
        size: member.meta.unpacked_size,
        modified: modified(member),
        encrypted: member.meta.is_encrypted,
    })
}

impl Reader for Rar {
    fn entries(&self) -> Result<Vec<Entry>, Error> {
        // Older archives keep names in the code page of the system they were made on.
        let encoding = rars::detect_volume_legacy_name_encoding(&self.volumes);
        self.members.iter().map(|m| entry(m, encoding)).collect()
    }

    fn unpack(&mut self, planned: &[Planned], out: &Out) -> Result<(), Error> {
        let total = planned.iter().map(|p| p.size).sum();
        let options =
            to_unpack(self.password.as_deref(), self.dictionary).with_max_total_output_bytes(total);
        let mut next = self.members.iter().zip(planned);
        rars::extract_volumes_to_with_options(&self.volumes, options, |meta| {
            // Every member comes, in order: links, the only ones it leaves out, were refused.
            let (member, entry) = next
                .next()
                .filter(|(member, _)| member.meta.name == meta.name)
                .ok_or(rars::Error::EntryNotFound)?;
            Ok(if member.meta.is_directory {
                Box::new(std::io::sink()) as Box<dyn Write>
            } else {
                Box::new(out.file(entry)?)
            })
        })
        .map_err(|e| failed(&e))
    }
}
