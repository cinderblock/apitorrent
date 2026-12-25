//! Files that aren't complete yet: a folder of their own, an ending on their names, or both
//! (see [`UnfinishedFiles`]). Decided when a torrent is added; `files` gives a completed file
//! its own name, and brings the files to their final place once all of them are complete.

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use apitorrent_metainfo::{Torrent, sanitize};
use apitorrent_types::files::UnfinishedFiles;

use crate::files::{FileOptions, finished_name};
use crate::{Core, Entry};

/// What unfinished files' names end in.
const ENDING: &str = ".part";

/// How much of the torrent's name its folder has, in bytes. The rest of the path needs room.
const FOLDER_NAME_BYTES: usize = 80;

/// How much of the torrent's id tells it from another one of the same name.
const ID_CHARS: usize = 12;

/// Reject a folder that can't be used.
pub(crate) fn validate(u: &UnfinishedFiles) -> Result<(), Text> {
    let folder = u.folder.trim();
    if !folder.is_empty() && !Path::new(folder).is_absolute() {
        return Err(text!(
            "the folder for unfinished files must be a full path, and \"{folder}\" isn't",
            folder
        ));
    }
    Ok(())
}

/// The folder for unfinished files, when there is one.
pub(crate) fn folder(u: &UnfinishedFiles) -> Option<PathBuf> {
    let folder = u.folder.trim();
    (!folder.is_empty()).then(|| PathBuf::from(folder))
}

/// Set up a new torrent's unfinished files: `layout` is every file's path below the save
/// path, and the files in `stay` are at their final place already. Returns the layout when
/// names in it got the ending.
pub(crate) fn begin(
    u: &UnfinishedFiles,
    torrent: &Torrent,
    id: &str,
    layout: &[Vec<String>],
    stay: &HashSet<usize>,
    options: &mut FileOptions,
) -> Option<Vec<Vec<String>>> {
    let files = &torrent.info.files;
    // An empty file is complete from the start.
    let unfinished: Vec<usize> = (0..files.len())
        .filter(|i| !files[*i].is_pad() && files[*i].length > 0 && !stay.contains(i))
        .collect();
    let mut names = layout.to_vec();
    let ending = u.ending.then(|| ending_for(layout, id)).flatten();
    if let Some(ending) = &ending {
        for &i in &unfinished {
            if let Some(name) = names[i].last_mut()
                && name.len() + ending.len() <= sanitize::MAX_COMPONENT_BYTES
            {
                name.push_str(ending);
            }
        }
    }
    let marked = names != layout;
    if marked {
        options.unfinished_ending = ending;
    }
    if let Some(folder) = folder(u)
        && !unfinished.is_empty()
    {
        let own = folder.join(folder_name(&torrent.info.name, id));
        for &i in &unfinished {
            let at = names[i].iter().fold(own.clone(), |p, c| p.join(c));
            options.set_unfinished(i, Some(&at));
        }
        options.unfinished_dir = Some(own.to_string_lossy().into_owned());
    }
    marked.then_some(names)
}

impl Core {
    /// Where each of an entry's files is for now, when that isn't its final place: in the
    /// folder for unfinished files, or under a name with the ending. Empty when all are at
    /// their final place.
    pub(crate) fn unfinished_paths(e: &Entry) -> Vec<Option<String>> {
        let ending = e.files.unfinished_ending.as_deref();
        if e.files.unfinished.is_empty() && ending.is_none() {
            return Vec::new();
        }
        Self::entry_places(e, &e.save_path)
            .into_iter()
            .enumerate()
            .map(|(i, at)| {
                let marked = ending.is_some_and(|ending| {
                    at.file_name()
                        .is_some_and(|n| finished_name(&n.to_string_lossy(), ending).is_some())
                });
                let away = marked || e.files.unfinished_at(i).is_some();
                (away && e.files.moved_to(i).is_none()).then(|| at.to_string_lossy().into_owned())
            })
            .collect()
    }
}

/// Remove the folders that files which left the folder for unfinished files left empty, up to
/// the torrent's own one there (`dir`). Touches the disk.
pub(crate) fn prune(dir: &Path, left: &[PathBuf]) {
    let left: Vec<PathBuf> = left
        .iter()
        .filter(|p| p.starts_with(dir))
        .cloned()
        .collect();
    if let Some(folder) = dir.parent() {
        crate::relocate::prune_empty_dirs(&left, folder);
    }
}

/// An ending none of the torrent's own names has, so that no real name is ever cut.
fn ending_for(layout: &[Vec<String>], id: &str) -> Option<String> {
    let used = |ending: &str| {
        layout
            .iter()
            .filter_map(|p| p.last())
            .any(|n| n.to_lowercase().ends_with(ending))
    };
    [ENDING.to_owned(), format!(".{}{ENDING}", short(id))]
        .into_iter()
        .find(|e| !used(e))
}

/// A torrent's own folder in the one for unfinished files: two torrents bound for different
/// places may hold a file of the same name.
fn folder_name(name: &str, id: &str) -> String {
    let name = sanitize::component(name.as_bytes());
    let mut end = name.len().min(FOLDER_NAME_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} [{}]", name[..end].trim_end(), short(id))
}

fn short(id: &str) -> &str {
    id.get(..ID_CHARS).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

    const ID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn torrent(files: &[(&str, usize)]) -> (Torrent, Vec<Vec<String>>) {
        let mut b = TorrentBuilder::new("Show", Version::V1).piece_length(16 * 1024);
        for (path, len) in files {
            let parts: Vec<&str> = path.split('/').collect();
            b = b.file(FileSource::from_bytes(&parts, vec![1; *len]));
        }
        let t = Torrent::from_bytes(&b.build().unwrap()).unwrap();
        let layout = t.info.files.iter().map(|f| f.path.clone()).collect();
        (t, layout)
    }

    fn joined(names: &[Vec<String>]) -> Vec<String> {
        names.iter().map(|n| n.join("/")).collect()
    }

    #[cfg(windows)]
    const FOLDER: &str = r"C:\unfinished";
    #[cfg(not(windows))]
    const FOLDER: &str = "/unfinished";

    fn setting(folder: &str, ending: bool) -> UnfinishedFiles {
        UnfinishedFiles {
            folder: folder.into(),
            ending,
        }
    }

    #[test]
    fn off_changes_nothing() {
        let (t, layout) = torrent(&[("a", 10), ("b", 10)]);
        let mut o = FileOptions::default();
        let names = begin(
            &UnfinishedFiles::default(),
            &t,
            ID,
            &layout,
            &HashSet::new(),
            &mut o,
        );
        assert_eq!((names, o), (None, FileOptions::default()));
    }

    #[test]
    fn unfinished_files_get_the_ending_and_the_folder() {
        let (t, layout) = torrent(&[("a", 10), ("empty", 0), ("here", 10)]);
        let here = layout.iter().position(|p| p[1] == "here").unwrap();
        let mut o = FileOptions::default();
        let names = begin(
            &setting(FOLDER, true),
            &t,
            ID,
            &layout,
            &HashSet::from([here]),
            &mut o,
        )
        .unwrap();
        let mut names = joined(&names);
        names.sort();
        assert_eq!(names, ["Show/a.part", "Show/empty", "Show/here"]);
        assert_eq!(o.unfinished_ending.as_deref(), Some(".part"));
        let own = Path::new(FOLDER).join("Show [0123456789ab]");
        assert_eq!(o.unfinished_dir.as_deref(), own.to_str());
        assert_eq!(o.unfinished.len(), 1);
        assert_eq!(
            Path::new(&o.unfinished[0].1),
            own.join("Show").join("a.part")
        );
    }

    #[test]
    fn a_real_name_is_never_cut() {
        let (t, layout) = torrent(&[("a", 10), ("b.PART", 10)]);
        let mut o = FileOptions::default();
        let names = begin(&setting("", true), &t, ID, &layout, &HashSet::new(), &mut o).unwrap();
        assert_eq!(
            joined(&names),
            ["Show/a.0123456789ab.part", "Show/b.PART.0123456789ab.part"]
        );
        assert!(o.unfinished.is_empty() && o.unfinished_dir.is_none());
    }

    #[test]
    fn long_names() {
        let long = "x".repeat(sanitize::MAX_COMPONENT_BYTES);
        let (t, layout) = torrent(&[(long.as_str(), 10), ("b", 10)]);
        let mut o = FileOptions::default();
        let names = begin(&setting("", true), &t, ID, &layout, &HashSet::new(), &mut o).unwrap();
        assert!(names.iter().any(|n| n[1] == long), "no room for the ending");
        assert_eq!(
            folder_name(&"é".repeat(100), ID),
            format!("{} [0123456789ab]", "é".repeat(FOLDER_NAME_BYTES / 2))
        );
    }

    #[test]
    fn the_folder_is_a_full_path() {
        assert!(validate(&setting("", true)).is_ok());
        assert!(validate(&setting(FOLDER, false)).is_ok());
        assert!(validate(&setting("unfinished", false)).is_err());
    }
}
