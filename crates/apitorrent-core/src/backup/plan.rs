//! What becomes of one torrent of a backup: where its files are now, and whether what the
//! backup says about them still holds. Only looks at files, never changes one.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::fileid;
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::files::MoveCompleted;
use apitorrent_types::spaces::SpaceId;

use crate::db::TorrentRow;
use crate::db::backup::Extras;
use crate::files::{FileOptions, finished_name};
use crate::{
    client_import, import, naming_from_byte, pack_indices, spaces, trash, unpack, unpack_indices,
};

/// Clocks of file servers differ, and writes take a moment.
const LEEWAY: Duration = Duration::from_secs(60);

/// Where a space's torrents may have files.
#[derive(Debug, Clone)]
pub(super) struct Target {
    /// Its id here; negative while it has yet to be created.
    pub space: SpaceId,
    pub slug: String,
    pub roots: Vec<String>,
    /// Folders for unfinished files, which needn't be in the roots.
    pub unfinished: Vec<PathBuf>,
}

/// A torrent ready to be added.
#[derive(Debug)]
pub(super) struct Planned {
    pub row: TorrentRow,
    /// `None` for a magnet link that waits for its metadata.
    pub torrent: Option<Arc<Torrent>>,
    pub files: FileOptions,
    pub extras: Extras,
    /// Check the pieces `have` lacks.
    pub check_missing: bool,
    /// What it has; `None` to check all of it. The row has it only once nothing is left to
    /// check.
    pub have: Option<Bitfield>,
    /// Files the backup had aren't there, or have changed: it is paused.
    pub without_files: bool,
    /// Its passkey was left out of the backup: it is paused.
    pub without_passkey: bool,
}

/// `path` with the mappings applied, as a path of this system.
pub(super) fn here(path: &str, map: &[(String, String)]) -> PathBuf {
    let mapped = import::remap(path, map);
    // Its own separators throughout.
    Path::new(&mapped).components().collect()
}

pub(super) fn here_string(path: &str, map: &[(String, String)]) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    here(path, map).to_string_lossy().into_owned()
}

pub(super) fn move_completed_here(m: &mut MoveCompleted, map: &[(String, String)]) {
    m.to = here_string(&m.to, map);
    for r in &mut m.rules {
        r.to = here_string(&r.to, map);
    }
}

impl Target {
    /// `path` from the backup, if the space's torrents may use it.
    pub(super) fn place(&self, path: &str, map: &[(String, String)]) -> Result<PathBuf, Text> {
        let at = here(path, map);
        if !at.is_absolute() {
            return Err(text!("{path} isn't a full path on this server", path));
        }
        if !spaces::plain(&at) || trash::inside(&at) {
            return Err(text!(
                "{path} can't be used because it contains \"..\" or is in the trash",
                path = at.display()
            ));
        }
        if client_import::root_of(&self.roots, &at).is_none()
            && !self.unfinished.iter().any(|u| at.starts_with(u))
        {
            return Err(text!(
                "{path} is outside the storage roots of space {slug}",
                path = at.display(),
                slug = self.slug
            ));
        }
        Ok(at)
    }

    /// Plan `row`, from a backup made at `made_at`. `Err` says why it can't be added.
    pub(super) fn plan(
        &self,
        mut row: TorrentRow,
        mut extras: Extras,
        map: &[(String, String)],
        made_at: i64,
    ) -> Result<Planned, Text> {
        row.space = self.space;
        if let Some(i) = &mut extras.imported {
            i.key.space = self.space;
            // The other client still runs it.
            row.paused |= i.taken_over_at.is_none() && !i.leftover;
        }
        row.save_path = self
            .place(&row.save_path, map)?
            .to_string_lossy()
            .into_owned();
        // Known only once the torrent is really added.
        let held_path = row.held_path.take();
        if row
            .trackers
            .as_deref()
            .is_some_and(|t| serde_json::from_str::<Vec<Vec<String>>>(t).is_err())
        {
            row.trackers = None;
        }
        let mut files: FileOptions = extras
            .files
            .as_deref()
            .and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default();
        if let Some(m) = &mut files.move_completed {
            move_completed_here(m, map);
            let ok = std::iter::once(&m.to)
                .chain(m.rules.iter().map(|r| &r.to))
                .all(|to| to.is_empty() || self.place(to, &[]).is_ok());
            if !ok {
                files.move_completed = None;
            }
        }
        extras.unpacks = unpack::restored(&extras.unpacks, |p| self.place(p, map));
        if let Some(u) = &mut files.unpack {
            u.to = here_string(&u.to, map);
            if !u.to.is_empty() && self.place(&u.to, &[]).is_err() {
                files.unpack = None;
            }
        }
        if row.torrent.is_empty() {
            return waiting(row, files, extras);
        }
        let torrent = Torrent::from_bytes(&row.torrent)
            .map_err(|e| text!("its .torrent in the backup is broken"; e))?;
        let hashes = torrent.info.info_hashes();
        if hashes.id_string() != row.id {
            return Err(text!(
                "its .torrent in the backup belongs to another torrent"
            ));
        }
        row.info_hash_v1 = hashes.get_v1().map(|h| h.to_hex());
        row.info_hash_v2 = hashes.get_v2().map(|h| h.to_hex());
        let count = torrent.info.files.len();
        row.file_priorities = row.file_priorities.filter(|p| p.len() == count);
        row.placements = row.placements.filter(|p| p.len() == count);
        self.places(&mut files, count, map)?;
        let pieces = u32::try_from(torrent.info.piece_count()).expect("fits");
        let have = row
            .have
            .as_deref()
            .and_then(|b| Bitfield::from_bytes(b, pieces));
        row.held_path = held_path;
        let mut planned = Planned {
            row,
            torrent: Some(Arc::new(torrent)),
            files,
            extras,
            check_missing: false,
            have,
            without_files: false,
            without_passkey: false,
        };
        planned.look(made_at)?;
        Ok(planned)
    }

    /// The places of files that aren't in the save path.
    fn places(
        &self,
        files: &mut FileOptions,
        count: usize,
        map: &[(String, String)],
    ) -> Result<(), Text> {
        for list in [&mut files.moved, &mut files.strays, &mut files.unfinished] {
            list.retain(|(f, _)| (*f as usize) < count);
            for (_, at) in list {
                *at = self.place(at, map)?.to_string_lossy().into_owned();
            }
        }
        let count = u32::try_from(count).expect("fits");
        files.stay.retain(|&(from, to)| from < to && to <= count);
        if let Some(dir) = &mut files.unfinished_dir {
            *dir = self.place(dir, map)?.to_string_lossy().into_owned();
        }
        if files
            .unfinished_ending
            .as_deref()
            .is_some_and(|e| !usable(&format!("x{e}")))
        {
            files.unfinished_ending = None;
        }
        Ok(())
    }
}

/// A magnet link that waits for its metadata.
fn waiting(mut row: TorrentRow, mut files: FileOptions, extras: Extras) -> Result<Planned, Text> {
    let same = row
        .magnet
        .as_deref()
        .and_then(|uri| Magnet::parse(uri).ok())
        .is_some_and(|m| m.info_hashes.id_string() == row.id);
    if !same {
        return Err(text!("its magnet link in the backup is broken"));
    }
    files.moved.clear();
    files.stay.clear();
    files.strays.clear();
    files.unfinished.clear();
    files.unfinished_dir = None;
    files.unfinished_ending = None;
    row.have = None;
    row.placements = None;
    row.file_priorities = None;
    row.file_paths = None;
    row.linked = None;
    row.held_path = None;
    Ok(Planned {
        row,
        torrent: None,
        files,
        extras,
        check_missing: false,
        have: None,
        without_files: false,
        without_passkey: false,
    })
}

/// Whether `name` is one part of a path, and leads nowhere else.
fn usable(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(std::path::Component::Normal(p)) if p == name)
        && parts.next().is_none()
        && !name.contains('\0')
        && !(cfg!(windows) && name.contains(':'))
}

/// A file as it is found.
struct There {
    at: PathBuf,
    /// In the save path, rather than where the backup says.
    home: bool,
    /// It has lost the ending of an unfinished file.
    renamed: bool,
    meta: std::fs::Metadata,
}

impl Planned {
    /// Look for every file it had, and see whether it is still as it was.
    fn look(&mut self, made_at: i64) -> Result<(), Text> {
        let torrent = self.torrent.clone().expect("only with its metadata");
        let list = &torrent.info.files;
        let own_names = || {
            torrent
                .info
                .paths(naming_from_byte(self.row.naming))
                .unwrap_or_else(|_| list.iter().map(|f| f.path.clone()).collect())
        };
        let mut names: Vec<Vec<String>> = match self.row.file_paths.as_deref() {
            None => own_names(),
            Some(json) => serde_json::from_str(json)
                .map_err(|e| text!("its file names in the backup can't be read"; e))?,
        };
        if names.len() != list.len()
            || names
                .iter()
                .any(|n| n.is_empty() || !n.iter().all(|c| usable(c)))
        {
            return Err(text!("its file names in the backup can't be used"));
        }
        let made_at = UNIX_EPOCH + Duration::from_millis(u64::try_from(made_at).unwrap_or(0));
        let before = made_at.checked_sub(LEEWAY).unwrap_or(UNIX_EPOCH);
        let after = made_at + LEEWAY;
        let save = PathBuf::from(&self.row.save_path);
        let places = self.files.locations(list.len());
        let mut linked = self
            .row
            .linked
            .as_deref()
            .map(unpack_indices)
            .unwrap_or_default();
        let ending = self.files.unfinished_ending.clone();
        let ending = ending.as_deref();
        let (mut missing, mut changed, mut check, mut renamed) = (false, false, false, false);
        for (i, f) in list.iter().enumerate() {
            if f.is_pad() || f.length == 0 || f.symlink_target.is_some() || !self.saved(i) {
                continue;
            }
            let (some, all) = self.had(f.offset, f.end(), torrent.info.piece_length);
            let elsewhere = places.as_ref().and_then(|p| p[i].as_deref());
            let Some(there) = find(&save, &names[i], elsewhere, ending) else {
                missing |= some;
                continue;
            };
            if there.home || there.renamed {
                self.files.now_at(i, &there);
                if there.renamed {
                    strip(&mut names[i], ending);
                    renamed = true;
                }
            }
            let written = there.meta.modified().unwrap_or(SystemTime::now());
            if all {
                changed |= there.meta.len() != f.length || written > after;
                continue;
            }
            check |= written > before || there.home || there.renamed;
            // Another torrent may have the same file: writing to it takes a copy first.
            if fileid::identity(&there.at).map_or(true, |id| id.links > 1) && !linked.contains(&i) {
                linked.push(i);
                check = true;
            }
        }
        if renamed {
            self.row.file_paths = Some(serde_json::to_string(&names).expect("names serialize"));
            let left = self.files.unfinished_ending.as_deref().is_some_and(|e| {
                names
                    .iter()
                    .any(|n| n.last().is_some_and(|n| n.ends_with(e)))
            });
            if !left {
                self.files.unfinished_ending = None;
            }
        }
        if self.files.unfinished.is_empty() && self.files.strays.is_empty() {
            self.files.unfinished_dir = None;
        }
        if !linked.is_empty() {
            self.row.linked = Some(pack_indices(&linked));
        }
        self.without_files = missing || changed;
        if self.without_files {
            self.row.paused = true;
        }
        if changed {
            self.have = None;
        } else if check && !missing && self.have.is_some() {
            self.check_missing = true;
        }
        if changed || self.check_missing {
            // Until that is done, the next start checks all of it.
            self.row.have = None;
        }
        Ok(())
    }

    /// Whether a file is in its place, rather than in the held area or the part store.
    fn saved(&self, file: usize) -> bool {
        match (&self.row.placements, &self.row.file_priorities) {
            (Some(p), _) => p[file] == 0,
            (None, Some(p)) => p[file] > 0,
            (None, None) => true,
        }
    }

    /// Whether it had any piece of the bytes from `start` to `end`, and whether all of them.
    fn had(&self, start: u64, end: u64, piece: u64) -> (bool, bool) {
        let Some(have) = &self.have else {
            // It was being checked when the backup was made.
            let any = self.row.downloaded_total > 0 || self.row.completed.at().is_some();
            return (any, false);
        };
        let at = |byte: u64| u32::try_from(byte / piece).unwrap_or(u32::MAX);
        let (mut some, mut all) = (false, true);
        for p in at(start)..=at(end - 1) {
            let had = p < have.len() && have.get(p);
            some |= had;
            all &= had;
        }
        (some, all)
    }
}

impl FileOptions {
    /// Note that a file was found somewhere else than recorded.
    fn now_at(&mut self, file: usize, there: &There) {
        let is = |f: &u32| *f as usize == file;
        for list in [&mut self.moved, &mut self.strays, &mut self.unfinished] {
            if there.home {
                list.retain(|(f, _)| !is(f));
            }
            for (_, at) in list.iter_mut().filter(|(f, _)| is(f)) {
                *at = there.at.to_string_lossy().into_owned();
            }
        }
    }
}

fn strip(name: &mut [String], ending: Option<&str>) {
    if let (Some(last), Some(ending)) = (name.last_mut(), ending)
        && let Some(finished) = finished_name(last, ending)
    {
        *last = finished.to_owned();
    }
}

/// Look for a file where the backup says it is, and where it went if it was completed since:
/// without the ending of an unfinished one, and from the folder for those to the save path.
fn find(
    save: &Path,
    name: &[String],
    elsewhere: Option<&Path>,
    ending: Option<&str>,
) -> Option<There> {
    let join = |name: &[String]| name.iter().fold(save.to_path_buf(), |p, c| p.join(c));
    let mut finished = name.to_vec();
    strip(&mut finished, ending);
    let recorded = elsewhere.map_or_else(|| join(name), Path::to_path_buf);
    let own = recorded.file_name().and_then(|n| n.to_str());
    let bare = own
        .zip(ending)
        .and_then(|(n, e)| finished_name(n, e))
        .map(|n| recorded.with_file_name(n));
    let mut places = vec![(recorded, false, false)];
    places.extend(bare.map(|at| (at, false, true)));
    if elsewhere.is_some() {
        places.push((join(name), true, false));
        places.push((join(&finished), true, finished != name));
    }
    places.into_iter().find_map(|(at, home, renamed)| {
        let meta = std::fs::metadata(&at)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        Some(There {
            at,
            home,
            renamed,
            meta,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_lead_elsewhere_are_refused() {
        for ok in ["a", "a b.mkv", "..a", "...", "ü"] {
            assert!(usable(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "/", "/etc", "a/..", "a\0"] {
            assert!(!usable(bad), "{bad}");
        }
        if cfg!(windows) {
            for bad in ["C:", "a:b", "a\\b", "\\\\s\\s"] {
                assert!(!usable(bad), "{bad}");
            }
        }
    }

    #[test]
    fn places_stay_in_the_roots() {
        let abs = |p: &str| {
            if cfg!(windows) {
                format!("C:\\srv\\{}", p.replace('/', "\\"))
            } else {
                format!("/srv/{p}")
            }
        };
        let t = Target {
            space: 1,
            slug: "tv".into(),
            roots: vec![abs("tv")],
            unfinished: vec![abs("unfinished").into()],
        };
        let map = [(abs("old"), abs("tv/new")), ("D:\\x".into(), abs("tv"))];
        assert_eq!(
            t.place(&abs("old/show"), &map),
            Ok(PathBuf::from(abs("tv/new/show")))
        );
        assert_eq!(
            t.place("D:\\x\\show", &map),
            Ok(PathBuf::from(abs("tv/show")))
        );
        assert!(t.place(&abs("unfinished/a"), &map).is_ok());
        for bad in [
            abs("tvshows"),
            abs("music"),
            abs("tv/../music"),
            abs("tv/.apitorrent-trash/a"),
            "tv/show".into(),
            String::new(),
        ] {
            assert!(t.place(&bad, &map).is_err(), "{bad}");
        }
        // A space that may save anywhere still needs a real place.
        let any = Target {
            roots: Vec::new(),
            ..t
        };
        assert!(any.place(&abs("music"), &map).is_ok());
        assert!(any.place(&abs("a/../b"), &map).is_err());
    }
}
