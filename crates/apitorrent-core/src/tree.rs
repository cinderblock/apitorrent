//! A torrent's files as other programs get to see them: an archive that is complete and can be
//! read is a folder with its files, in place of the files it consists of.

use std::collections::{BTreeMap, HashSet};
use std::ops::Bound;
use std::time::Duration;

use apitorrent_unpack::Found;

use crate::content::ContentError;
use crate::unpack::{archives_of, wanted};
use crate::{Core, Key};

/// How long to wait for what is in the archives. One that takes longer is shown as the files it
/// consists of, this once.
const ARCHIVES: Duration = Duration::from_secs(20);

/// A file as others see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    pub size: u64,
    /// Unix time in milliseconds, if the archive it is in says.
    pub modified: Option<i64>,
    /// All of it is here.
    pub finished: bool,
    /// The file of the torrent, or the first part of the archive it is in.
    pub file: usize,
    /// Its number in that archive.
    pub inside: Option<usize>,
}

/// A torrent's files by their paths, with `/`.
#[derive(Debug, Clone, Default)]
pub struct Tree {
    /// The torrent's name as shown.
    pub name: String,
    files: BTreeMap<String, TreeFile>,
}

/// What is at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    File(TreeFile),
    Folder(Folder),
}

/// What is in a folder, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    /// The folders in it with a finished file somewhere.
    pub folders: Vec<String>,
    /// The finished files in it.
    pub files: Vec<(String, TreeFile)>,
    /// The files in it and in its folders that aren't finished. Not shown.
    pub unfinished: usize,
}

impl Tree {
    /// The folder that all of its files are in, finished or not, if there is one.
    pub fn only_folder(&self) -> Option<&str> {
        // Sorted by path: what the first and the last share, all do.
        let (first, _) = self.files.first_key_value()?.0.split_once('/')?;
        let (last, _) = self.files.last_key_value()?.0.split_once('/')?;
        (first == last).then_some(first)
    }

    /// What is at `path`, the empty one for the top. Unfinished files are only counted.
    pub fn at(&self, path: &str) -> Option<Node> {
        if let Some(f) = self.files.get(path) {
            return f.finished.then(|| Node::File(f.clone()));
        }
        let prefix = match path {
            "" => String::new(),
            path => format!("{path}/"),
        };
        let from = (Bound::Included(prefix.as_str()), Bound::Unbounded);
        let mut there = self
            .files
            .range::<str, _>(from)
            .take_while(|(p, _)| p.starts_with(&prefix))
            .peekable();
        there.peek()?;
        let mut out = Folder::default();
        for (p, f) in there {
            if !f.finished {
                out.unfinished += 1;
                continue;
            }
            match p[prefix.len()..].split_once('/') {
                None => out.files.push((p[prefix.len()..].to_owned(), f.clone())),
                Some((folder, _)) => {
                    // Sorted by path, those of one folder come together.
                    if out.folders.last().is_none_or(|last| last != folder) {
                        out.folders.push(folder.to_owned());
                    }
                }
            }
        }
        Some(Node::Folder(out))
    }
}

/// The folder that stands for an archive whose first part is at `path`.
pub(crate) fn listed_as(path: &str, archive: &Found) -> String {
    let own = archive.folder.rsplit('/').next().unwrap_or_default();
    match path.rsplit_once('/') {
        Some((above, _)) => format!("{above}/{own}"),
        None => own.to_owned(),
    }
}

impl Core {
    /// A torrent's files as other programs see them.
    pub async fn tree(&self, key: &Key) -> Result<Tree, ContentError> {
        let contents = self.contents(key).await?;
        // An archive of which only some files are downloaded is shown with those.
        let (found, some) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(ContentError::NotFound)?;
            let some: HashSet<usize> = e.files.picks.iter().map(|p| p.archive as usize).collect();
            (archives_of(e, |i| wanted(e, i)).1, some)
        };
        let mut files: BTreeMap<usize, _> =
            contents.files.into_iter().map(|f| (f.index, f)).collect();
        let whole = found.into_iter().filter(|f| {
            let here = |i| files.get(i).is_some_and(|f| f.finished);
            f.problem.is_none() && (some.contains(&f.parts[0]) || f.parts.iter().all(here))
        });
        let whole: Vec<_> = whole.collect();
        let mut out = BTreeMap::new();
        let firsts: Vec<usize> = whole.iter().map(|f| f.parts[0]).collect();
        for (archive, inside) in whole
            .iter()
            .zip(self.all_inside(key, &firsts, ARCHIVES).await)
        {
            let Some(inside) = inside else {
                continue;
            };
            let first = archive.parts[0];
            let folder = listed_as(&files[&first].path.join("/"), archive);
            for part in &archive.parts {
                files.remove(part);
            }
            for (number, f) in inside.into_iter().enumerate().filter(|(_, f)| f.finished) {
                let file = TreeFile {
                    size: f.size,
                    modified: f.modified,
                    finished: true,
                    file: first,
                    inside: Some(number),
                };
                out.insert(format!("{folder}/{}", f.path), file);
            }
        }
        for (index, f) in files {
            let file = TreeFile {
                size: f.length,
                modified: None,
                finished: f.finished,
                file: index,
                inside: None,
            };
            out.insert(f.path.join("/"), file);
        }
        // A name can't be a file's and a folder's at once. Only an archive has such.
        let folders: Vec<String> = out
            .keys()
            .filter(|p| {
                let below = format!("{p}/");
                let from = (Bound::Included(below.as_str()), Bound::Unbounded);
                let next = out.range::<str, _>(from).next();
                next.is_some_and(|(p, _)| p.starts_with(&below))
            })
            .cloned()
            .collect();
        for path in folders {
            out.remove(&path);
        }
        Ok(Tree {
            name: contents.name,
            files: out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_show_what_is_finished() {
        let file = |finished, file| TreeFile {
            size: 1,
            modified: None,
            finished,
            file,
            inside: None,
        };
        let tree = Tree {
            name: "Show".to_owned(),
            files: [
                ("Show/a.mkv", true),
                ("Show/b.mkv", false),
                ("Show/extras/c.jpg", true),
                ("Show/extras/more/d.jpg", true),
                ("Show/extras-2/e.jpg", true),
                ("Show/later/f.mkv", false),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (p, finished))| (p.to_owned(), file(finished, i)))
            .collect(),
        };
        let folder = |path| match tree.at(path) {
            Some(Node::Folder(f)) => {
                let files: Vec<_> = f.files.into_iter().map(|(n, _)| n).collect();
                (f.folders, files, f.unfinished)
            }
            other => panic!("{path}: {other:?}"),
        };
        let owned = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
        assert_eq!(folder(""), (owned(&["Show"]), vec![], 2));
        assert_eq!(
            folder("Show"),
            (owned(&["extras-2", "extras"]), owned(&["a.mkv"]), 2)
        );
        assert_eq!(
            folder("Show/extras"),
            (owned(&["more"]), owned(&["c.jpg"]), 0)
        );
        assert_eq!(folder("Show/later"), (vec![], vec![], 1));
        assert_eq!(tree.at("Show/a.mkv"), Some(Node::File(file(true, 0))));
        for path in ["Show/b.mkv", "Show/nothing", "Sho", "Show/", "/", ".."] {
            assert_eq!(tree.at(path), None, "{path}");
        }
    }
}
