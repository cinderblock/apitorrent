//! The trash on disk: which folder a file goes to, moving it there, putting it back, and
//! deleting it for good. Nothing here ever copies a file, or replaces one.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use apitorrent_engine::{fileid, moves};
use serde::{Deserialize, Serialize};

/// The folder the trash is in, at the top of a storage folder or of another drive in it.
pub const FOLDER: &str = ".apitorrent-trash";

/// Whether a path leads into a trash.
pub fn inside(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(FOLDER))
}

/// One file in the trash: where it was, and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trashed {
    pub from: PathBuf,
    pub at: PathBuf,
    pub bytes: u64,
    /// What deleting it frees: nothing while the file has another name on the disk (a hard
    /// link), or for all but one of its names when they went to the trash together.
    pub frees: u64,
}

/// What an item is about to be, found out before anything moves.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    pub files: Vec<Trashed>,
    /// The item's folders: one per drive, each made by [`plan`] and empty until files move.
    pub folders: Vec<PathBuf>,
}

/// How many of each file's names go, by volume and index.
#[derive(Debug, Default)]
struct Names(HashMap<(u64, u128), u64>);

impl Names {
    /// See [`Trashed::frees`]. Each name is asked about once.
    fn frees(&mut self, file: &Path, meta: &std::fs::Metadata) -> u64 {
        if !meta.is_file() {
            return 0;
        }
        let Ok(id) = fileid::identity(file) else {
            return 0;
        };
        let going = self.0.entry((id.volume, id.index)).or_default();
        *going += 1;
        if *going == id.links {
            allocated(meta)
        } else {
            0
        }
    }
}

/// What deleting all of `files` would free. Files that aren't there, or can't be asked about,
/// free nothing.
pub(crate) fn frees(files: &[PathBuf]) -> u64 {
    let mut names = Names::default();
    let once: HashSet<&PathBuf> = files.iter().collect();
    once.into_iter()
        .filter_map(|f| Some(names.frees(f, &std::fs::symlink_metadata(f).ok()?)))
        .fold(0, u64::saturating_add)
}

/// Find a trash for each of `files` that is there, on the drive it is on. `tops` are the
/// folders a trash may be at the top of; a file in none of them has it beside itself. `name`
/// is what the item's folders are called.
///
/// Each place is tried with an empty file first, so a drive that only looks like the same one
/// (a bind mount, a union of drives) is found out here.
pub(crate) fn plan(files: &[PathBuf], tops: &[PathBuf], name: &str) -> io::Result<Plan> {
    let mut out = Plan::default();
    // Where the files of a folder go: the trash's parent.
    let mut chosen: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut names = Names::default();
    let mut seen = HashSet::new();
    let result = files.iter().try_for_each(|file| {
        if !seen.insert(file) {
            return Ok(());
        }
        let meta = match std::fs::symlink_metadata(file) {
            Ok(m) if m.is_dir() => return Ok(()),
            Ok(m) => m,
            Err(e) if is_gone(&e) => return Ok(()),
            Err(e) => return Err(about(file, &e)),
        };
        let Some(dir) = file.parent() else {
            return Ok(());
        };
        let top = if let Some(top) = chosen.get(dir) {
            top.clone()
        } else {
            let top = top_for(dir, tops, name, &mut out.folders)?;
            chosen.insert(dir.to_path_buf(), top.clone());
            top
        };
        let below = file.strip_prefix(&top).expect("the top is above the file");
        let frees = names.frees(file, &meta);
        out.files.push(Trashed {
            from: file.clone(),
            at: top.join(FOLDER).join(name).join(below),
            bytes: meta.len(),
            frees,
        });
        Ok(())
    });
    match result {
        Ok(()) => Ok(out),
        Err(e) => {
            remove_folders(&out.folders);
            Err(e)
        }
    }
}

/// What a file takes up: less than its length when parts of it were never written.
#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    (meta.blocks() * 512).min(meta.len())
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// The highest folder above the files in `dir` that has, or can have, a trash they can be
/// renamed to. Makes the item's folder there.
fn top_for(
    dir: &Path,
    tops: &[PathBuf],
    name: &str,
    folders: &mut Vec<PathBuf>,
) -> io::Result<PathBuf> {
    let volume = fileid::identity(dir).map_err(|e| about(dir, &e))?.volume;
    let base = tops
        .iter()
        .filter(|t| dir.starts_with(t))
        .min_by_key(|t| t.components().count())
        .map_or(dir, PathBuf::as_path);
    let mut above: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| d.starts_with(base))
        .collect();
    above.reverse();
    let mut why = None;
    for top in above {
        if !fileid::identity(top).is_ok_and(|id| id.volume == volume) {
            continue;
        }
        let folder = top.join(FOLDER).join(name);
        let new = !folders.contains(&folder);
        let made = if new { make(&folder) } else { Ok(()) };
        match made.and_then(|()| probe(dir, &folder)) {
            Ok(()) => {
                if new {
                    folders.push(folder);
                }
                return Ok(top.to_path_buf());
            }
            Err(e) => {
                if new {
                    remove_folders(&[folder]);
                }
                why = Some(e);
            }
        }
    }
    let why = why.unwrap_or_else(|| io::Error::other(text!("no folder above it is on its drive")));
    Err(io::Error::new(
        why.kind(),
        format!("files in {} can't go to a trash: {why}", dir.display()),
    ))
}

/// Make an item's folder. It must be new, and the trash a folder of its own, not a link to
/// somewhere else.
fn make(folder: &Path) -> io::Result<()> {
    let trash = folder.parent().expect("an item is in a trash");
    match std::fs::create_dir(trash) {
        Ok(()) => private(trash),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if !is_own_folder(trash) {
        return Err(io::Error::other(text!(
            "{folder} isn't a folder",
            folder = trash.display()
        )));
    }
    std::fs::create_dir(folder)
}

/// Whether it is a folder itself, rather than a link to one.
fn is_own_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// What was removed is nobody else's business on a shared server.
#[cfg(unix)]
fn private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn private(_: &Path) {}

/// What the files that [`probe`] tries a place with are called.
const PROBE: &str = ".apitorrent-probe-";

/// Rename an empty file from `dir` to `folder` and delete it.
fn probe(dir: &Path, folder: &Path) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        "{PROBE}{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (from, to) = (dir.join(&name), folder.join(&name));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&from)?;
    let renamed = moves::rename_new(&from, &to);
    std::fs::remove_file(if renamed.is_ok() { &to } else { &from })?;
    renamed
}

/// Files that couldn't move, and why.
#[derive(Debug)]
pub(crate) struct Failed {
    pub error: Text,
    /// Files that did move and couldn't go back.
    pub stuck: Vec<Trashed>,
}

/// Move every file to the trash, or none of them.
pub(crate) fn move_in(files: &[Trashed]) -> Result<(), Failed> {
    for (i, f) in files.iter().enumerate() {
        match rename(&f.from, &f.at) {
            Ok(()) => {}
            // Someone took it since, so it isn't there to be removed.
            Err(e) if is_gone(&e) && !moves::taken(&f.from) => {}
            Err(e) => {
                return Err(Failed {
                    error: about(&f.from, &e).into(),
                    stuck: move_back(&files[..i]).into_iter().map(|(f, _)| f).collect(),
                });
            }
        }
    }
    Ok(())
}

/// Put files back where they were. Returns those that stay in the trash, and why. A file that
/// isn't in the trash is none of these.
pub(crate) fn move_back(files: &[Trashed]) -> Vec<(Trashed, Text)> {
    let mut stuck = Vec::new();
    for f in files.iter().rev() {
        if !moves::taken(&f.at) {
            continue;
        }
        if let Err(e) = rename(&f.at, &f.from) {
            stuck.push((f.clone(), about(&f.from, &e).into()));
        }
    }
    stuck.reverse();
    stuck
}

/// Rename within a drive, making the folders above. Never replaces a file, never copies one.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let made = moves::create_parents(to)?;
    moves::rename_new(from, to).inspect_err(|_| moves::remove_made(&made))
}

/// Delete files of an item for good. Only the files listed, and only in the item's own
/// `folders`: if one of those was replaced by a link, nothing in it is touched. Returns the
/// files that stay, and why.
pub(crate) fn delete(files: &[Trashed], folders: &[PathBuf]) -> Vec<(Trashed, Text)> {
    let mut stay = Vec::new();
    // Whether each folder is really where it seems to be.
    let mut real: HashMap<&Path, bool> = HashMap::new();
    for f in files {
        let Some(dir) = f.at.parent() else { continue };
        let ok = *real
            .entry(dir)
            .or_insert_with(|| folders.iter().any(|folder| really_in(dir, folder)));
        let result = match std::fs::symlink_metadata(&f.at) {
            Err(e) if is_gone(&e) => continue,
            Err(e) => Err(e),
            Ok(_) if !ok => Err(io::Error::other(text!(
                "it isn't in the trash's own folder"
            ))),
            Ok(m) if m.is_dir() => Err(io::Error::other(text!("a folder is in its place"))),
            Ok(_) => std::fs::remove_file(&f.at),
        };
        if let Err(e) = result {
            stay.push((f.clone(), about(&f.at, &e).into()));
        }
    }
    stay
}

/// The item's folder that `f` is in, if it is really in a trash below one of `tops`, and would
/// go back to where that trash's files are from.
pub(crate) fn folder_of(f: &Trashed, tops: &[PathBuf]) -> Option<PathBuf> {
    if !(crate::spaces::plain(&f.at) && crate::spaces::plain(&f.from)) {
        return None;
    }
    let trash =
        f.at.ancestors()
            .filter(|a| a.file_name().is_some_and(|n| n == FOLDER))
            .last()?;
    let top = trash.parent()?;
    let mut below = f.at.strip_prefix(trash).ok()?.components();
    let folder = trash.join(below.next()?);
    let below = below.as_path();
    let there = std::fs::symlink_metadata(&f.at).is_ok_and(|m| !m.is_dir() && m.len() == f.bytes);
    let ok = there
        && f.from == top.join(below)
        && tops.iter().any(|t| top.starts_with(t))
        && really_in(f.at.parent()?, &folder);
    ok.then_some(folder)
}

/// Whether `dir` is in an item's `folder` with no link on the way there from the trash.
fn really_in(dir: &Path, folder: &Path) -> bool {
    let Ok(below) = dir.strip_prefix(folder) else {
        return false;
    };
    let mut at = folder.to_path_buf();
    folder.parent().is_some_and(is_own_folder)
        && is_own_folder(&at)
        && below.components().all(|c| {
            at.push(c);
            is_own_folder(&at)
        })
}

/// Remove what files left of an item's folders, and then the trash, as far as they are
/// empty. Never deletes a file.
pub(crate) fn remove_folders(folders: &[PathBuf]) {
    for folder in folders {
        let Some(trash) = folder.parent().filter(|t| is_own_folder(t)) else {
            continue;
        };
        if is_own_folder(folder) {
            remove_empty(folder);
        }
        let _ = std::fs::remove_dir(trash);
    }
}

/// Remove what a server that was killed before anything moved left in the trash of `top`: empty
/// folders, and the empty file it tried the place with.
pub(crate) fn tidy(top: &Path) {
    let trash = top.join(FOLDER);
    if !is_own_folder(&trash) {
        return;
    }
    let below = |dir: &Path| -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir)
            .map(|entries| entries.flatten().collect())
            .unwrap_or_default()
    };
    for item in below(&trash) {
        if !item.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for f in below(&item.path()) {
            if f.file_name().to_string_lossy().starts_with(PROBE)
                && f.metadata().is_ok_and(|m| m.is_file() && m.len() == 0)
            {
                let _ = std::fs::remove_file(f.path());
            }
        }
        remove_empty(&item.path());
    }
    let _ = std::fs::remove_dir(&trash);
}

/// Remove `dir` if there is nothing but empty folders in it, or those of them that are empty.
fn remove_empty(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// The folders and files that hold `files` and nothing else, going up to but not including any
/// of `tops`: what someone would pick to throw all of them away. A folder with anything else in
/// it stays, and so does one that is a link.
pub(crate) fn whole(files: &[PathBuf], tops: &[PathBuf]) -> Vec<PathBuf> {
    let set: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
    let mut known: HashMap<PathBuf, bool> = HashMap::new();
    let mut out = Vec::new();
    let mut picked = HashSet::new();
    for file in files.iter().filter(|f| moves::taken(f)) {
        let best = file
            .ancestors()
            .skip(1)
            .take_while(|dir| {
                tops.iter().any(|t| *dir != t && dir.starts_with(t))
                    && holds_only(dir, &set, &mut known)
            })
            .last()
            .unwrap_or(file);
        if picked.insert(best.to_path_buf()) {
            out.push(best.to_path_buf());
        }
    }
    out
}

fn holds_only(dir: &Path, set: &HashSet<&Path>, known: &mut HashMap<PathBuf, bool>) -> bool {
    if let Some(&k) = known.get(dir) {
        return k;
    }
    let only = is_own_folder(dir)
        && std::fs::read_dir(dir).is_ok_and(|mut entries| {
            entries.all(|e| {
                e.is_ok_and(|e| {
                    let path = e.path();
                    match e.file_type() {
                        Ok(t) if t.is_dir() => holds_only(&path, set, known),
                        Ok(_) => set.contains(path.as_path()),
                        Err(_) => false,
                    }
                })
            })
        });
    known.insert(dir.to_path_buf(), only);
    only
}

fn is_gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The error with the path it is about, unless it says that already.
fn about(path: &Path, e: &io::Error) -> io::Error {
    let text = e.to_string();
    if text.contains(&*path.to_string_lossy()) {
        return io::Error::new(e.kind(), text);
    }
    io::Error::new(e.kind(), format!("{}: {text}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Every file below `dir`, with `/`.
    fn tree(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), root, out);
                } else {
                    let p = e.path();
                    let below = p.strip_prefix(root).unwrap().to_string_lossy();
                    out.push(below.replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    #[test]
    fn tidying_deletes_nothing_of_anyones() {
        let t = tempfile::tempdir().unwrap();
        let trash = t.path().join(FOLDER);
        std::fs::create_dir_all(trash.join("empty/a/b")).unwrap();
        write(&trash.join("tried").join(format!("{PROBE}1-1")), b"");
        tidy(t.path());
        assert!(!trash.exists());
        write(&trash.join("tried").join(format!("{PROBE}1-1")), b"");
        write(&trash.join("one").join(format!("{PROBE}1-1")), b"not ours");
        write(&trash.join("two/empty"), b"");
        write(&trash.join("three"), b"");
        tidy(t.path());
        let kept = [&*format!("one/{PROBE}1-1"), "three", "two/empty"];
        assert_eq!(tree(&trash), kept);
        tidy(&trash);
        assert_eq!(tree(&trash), kept);
    }

    /// Bytes, and what deleting them frees.
    fn sums(files: &[Trashed]) -> (u64, u64) {
        files
            .iter()
            .fold((0, 0), |(b, f), x| (b + x.bytes, f + x.frees))
    }

    #[cfg(unix)]
    fn link_dir(to: &Path, at: &Path) {
        std::os::unix::fs::symlink(to, at).unwrap();
    }

    /// A junction, which needs no privilege.
    #[cfg(windows)]
    fn link_dir(to: &Path, at: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(at)
            .arg(to)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[test]
    fn there_and_back() {
        let t = tempfile::tempdir().unwrap();
        let top = t.path().join("downloads");
        let (a, b) = (top.join("Show/a"), top.join("Show/x/b"));
        write(&a, b"aa");
        write(&b, b"bbb");
        write(&top.join("other"), b"o");
        let files = [a.clone(), b.clone(), top.join("Show/missing"), a.clone()];
        let p = plan(&files, std::slice::from_ref(&top), "item").unwrap();
        assert_eq!((p.files.len(), sums(&p.files).0), (2, 5));
        assert_eq!(p.folders, [top.join(FOLDER).join("item")]);
        // Planning moves nothing, and leaves no probe behind.
        assert_eq!(tree(&top), ["Show/a", "Show/x/b", "other"]);

        move_in(&p.files).unwrap();
        assert_eq!(
            tree(&top),
            [
                ".apitorrent-trash/item/Show/a",
                ".apitorrent-trash/item/Show/x/b",
                "other"
            ]
        );
        // Something new is where one of them was: it stays, and so does the file in the trash.
        write(&a, b"new");
        let stuck = move_back(&p.files);
        assert_eq!(stuck.len(), 1);
        assert_eq!(stuck[0].0.from, a);
        assert_eq!(std::fs::read(&a).unwrap(), b"new");
        assert_eq!(std::fs::read(&b).unwrap(), b"bbb");
        std::fs::remove_file(&a).unwrap();
        assert!(move_back(&p.files).is_empty());
        remove_folders(&p.folders);
        assert_eq!(tree(&top), ["Show/a", "Show/x/b", "other"]);
        assert!(!top.join(FOLDER).exists());
    }

    #[test]
    fn all_or_nothing() {
        let t = tempfile::tempdir().unwrap();
        let top = t.path().to_path_buf();
        let (a, b) = (top.join("a"), top.join("b"));
        write(&a, b"a");
        write(&b, b"b");
        let p = plan(&[a, b], std::slice::from_ref(&top), "item").unwrap();
        // Something is in the way of the second one.
        write(&p.files[1].at, b"in the way");
        let failed = move_in(&p.files).unwrap_err();
        assert!(failed.stuck.is_empty(), "{failed:?}");
        assert_eq!(tree(&top), [".apitorrent-trash/item/b", "a", "b"]);
        assert_eq!(std::fs::read(&p.files[1].at).unwrap(), b"in the way");
    }

    #[test]
    fn hard_links_free_nothing_until_the_last_one() {
        let t = tempfile::tempdir().unwrap();
        let top = t.path().to_path_buf();
        let (a, b, kept) = (top.join("a"), top.join("b"), top.join("kept"));
        write(&a, &[1; 8192]);
        std::fs::hard_link(&a, &b).unwrap();
        let both = plan(&[a.clone(), b], std::slice::from_ref(&top), "both").unwrap();
        assert_eq!(sums(&both.files), (16384, 8192));
        std::fs::hard_link(&a, &kept).unwrap();
        let one = plan(&[a], std::slice::from_ref(&top), "one").unwrap();
        assert_eq!(sums(&one.files), (8192, 0));
        move_in(&one.files).unwrap();
        assert!(delete(&one.files, &one.folders).is_empty());
        assert_eq!(std::fs::read(&kept).unwrap(), [1; 8192]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_goes_itself_and_what_it_leads_to_stays() {
        let t = tempfile::tempdir().unwrap();
        let (top, outside) = (t.path().join("downloads"), t.path().join("outside"));
        write(&outside.join("precious"), b"p");
        std::fs::create_dir_all(&top).unwrap();
        let link = top.join("link");
        std::os::unix::fs::symlink(outside.join("precious"), &link).unwrap();
        let p = plan(
            std::slice::from_ref(&link),
            std::slice::from_ref(&top),
            "item",
        )
        .unwrap();
        move_in(&p.files).unwrap();
        assert!(delete(&p.files, &p.folders).is_empty());
        assert!(!moves::taken(&link));
        assert_eq!(std::fs::read(outside.join("precious")).unwrap(), b"p");
    }

    #[test]
    fn a_trash_that_is_a_link_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let (top, outside) = (t.path().join("downloads"), t.path().join("outside"));
        write(&outside.join("precious"), b"p");
        write(&top.join("a"), b"a");
        link_dir(&outside, &top.join(FOLDER));
        let e = plan(&[top.join("a")], std::slice::from_ref(&top), "item").unwrap_err();
        assert!(e.to_string().contains("can't go to a trash"), "{e}");
        assert_eq!(tree(&outside), ["precious"]);
        assert!(top.join("a").exists());
    }

    #[test]
    fn deleting_takes_only_what_is_listed_and_never_follows_a_link() {
        let t = tempfile::tempdir().unwrap();
        let (top, outside) = (t.path().join("downloads"), t.path().join("outside"));
        for f in ["Show/a", "Show/b"] {
            write(&top.join(f), b"x");
        }
        let files = [top.join("Show/a"), top.join("Show/b")];
        let p = plan(&files, std::slice::from_ref(&top), "item").unwrap();
        move_in(&p.files).unwrap();
        // Someone put a file of theirs beside ours.
        let theirs = p.folders[0].join("Show/theirs");
        write(&theirs, b"t");
        assert!(delete(&p.files[..1], &p.folders).is_empty());
        remove_folders(&p.folders);
        assert!(theirs.exists() && p.files[1].at.exists());
        // The item's inner folder became a link to one with a file of the same name.
        write(&outside.join("b"), b"precious");
        std::fs::rename(p.folders[0].join("Show"), t.path().join("away")).unwrap();
        link_dir(&outside, &p.folders[0].join("Show"));
        assert_eq!(delete(&p.files, &p.folders).len(), 1);
        remove_folders(&p.folders);
        assert_eq!(std::fs::read(outside.join("b")).unwrap(), b"precious");
        // A file that isn't in the item's folders is never deleted, whatever the list says.
        let elsewhere = Trashed {
            at: outside.join("b"),
            ..p.files[0].clone()
        };
        assert_eq!(delete(&[elsewhere], &p.folders).len(), 1);
        assert!(outside.join("b").exists());
    }

    #[test]
    fn outside_the_storage_folders_it_goes_beside_the_file() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("done/a");
        write(&file, b"a");
        let p = plan(&[file], &[t.path().join("downloads")], "item").unwrap();
        assert_eq!(p.folders, [t.path().join("done").join(FOLDER).join("item")]);
        assert!(inside(&p.folders[0]) && !inside(t.path()));
    }

    #[test]
    fn a_whole_folder_only_when_all_of_it_goes() {
        let t = tempfile::tempdir().unwrap();
        let top = t.path().join("downloads");
        for f in ["Show/a", "Show/x/b", "Mixed/c", "Mixed/y/d", "Mixed/theirs"] {
            write(&top.join(f), b"x");
        }
        // Joined name by name: these are compared with what the folders list.
        let files: Vec<PathBuf> = ["Show/a", "Show/x/b", "Mixed/c", "Mixed/y/d", "gone"]
            .iter()
            .map(|f| f.split('/').fold(top.clone(), |p, c| p.join(c)))
            .collect();
        let tops = [top.clone()];
        assert_eq!(
            whole(&files, &tops),
            [
                top.join("Show"),
                top.join("Mixed").join("c"),
                top.join("Mixed").join("y")
            ]
        );
        // The storage folder itself never goes.
        std::fs::remove_file(top.join("Mixed").join("theirs")).unwrap();
        assert_eq!(whole(&files, &tops), [top.join("Show"), top.join("Mixed")]);
        // Outside of them, only files.
        assert_eq!(whole(&files[..1], &[]), [files[0].clone()]);
    }
}
