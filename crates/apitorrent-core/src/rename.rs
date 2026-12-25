//! Renaming a torrent, its files, and its folders, while it goes on seeding.
//!
//! A torrent's name is only how it is shown. Files and folders are renamed on disk, by their
//! path in the torrent's layout; the torrent's own data (its pieces, its info-hash) has
//! nothing to do with either. New names must work on every system, since a folder is often
//! shared with others, and they never replace anything.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::moves;
use apitorrent_metainfo::{Torrent, sanitize};

use crate::files::finished_name;
use crate::journal::{FileMove, Place, Record};
use crate::{Core, CoreError, Entry, Key, Pending};

/// A file's path below the save path, component by component.
pub(crate) type Layout = Vec<Vec<String>>;

/// How long a rename waits for a move of the same torrent's files that is under way.
const WAIT_FOR_MOVE: Duration = Duration::from_secs(5);

/// The longest name a torrent can be given, in characters.
const MAX_TORRENT_NAME: usize = 1000;

fn refuse<T>(why: Text) -> Result<T, CoreError> {
    Err(CoreError::InvalidRequest(why))
}

/// Why `name` can't be the name of a file or folder, on any system.
pub(crate) fn name_problem(name: &str) -> Option<Text> {
    const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    if name.trim().is_empty() {
        return Some(text!("a name can't be empty"));
    }
    if name == "." || name == ".." {
        return Some(text!(
            "`{name}` isn't a valid name: it leads to another folder",
            name
        ));
    }
    if let Some(c) = name.chars().find(|c| FORBIDDEN.contains(c)) {
        return Some(text!(
            "`{name}` can't be used: Windows doesn't allow `{character}` in a name",
            name,
            character = c
        ));
    }
    if name.chars().any(char::is_control) {
        return Some(text!("a name can't have control characters"));
    }
    if name.ends_with([' ', '.']) {
        return Some(text!(
            "`{name}` can't be used: Windows doesn't allow a name to end in a space or a dot",
            name
        ));
    }
    if name.len() > sanitize::MAX_COMPONENT_BYTES {
        return Some(text!(
            "the name is too long: {name} bytes, and the limit is {most}",
            name = name.len(),
            most = sanitize::MAX_COMPONENT_BYTES
        ));
    }
    if name.contains(".apitorrent-") {
        return Some(text!(
            "`{name}` can't be used: apitorrent keeps `.apitorrent-` for its temporary files",
            name
        ));
    }
    if sanitize::component(name.as_bytes()) != name {
        return Some(text!("`{name}` can't be used: Windows reserves it", name));
    }
    None
}

/// What a rename does to one file of the layout.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    file: usize,
    /// Its new path, without the ending of an unfinished file.
    to: Vec<String>,
}

fn split(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

/// The file or folder at `from` renamed to `to` (paths as shown, `/`-separated): which files
/// change, and whether it was a folder. `layout` has every file's path, with `None` for pad
/// files. Refused when a name is bad or taken within the torrent.
fn plan(
    layout: &[Option<Vec<String>>],
    from: &str,
    to: &str,
) -> Result<(Vec<Change>, bool), CoreError> {
    let (old, new) = (split(from), split(to));
    if from.is_empty() {
        return refuse(text!("say which file or folder to rename"));
    }
    if old == new {
        return Ok((Vec::new(), false));
    }
    let changes: Vec<Change> = layout
        .iter()
        .enumerate()
        .filter_map(|(file, path)| {
            let rest = path.as_ref()?.strip_prefix(old.as_slice())?;
            Some(Change {
                file,
                to: new.iter().chain(rest).cloned().collect(),
            })
        })
        .collect();
    if changes.is_empty() {
        return refuse(text!("the torrent has no file or folder `{from}`", from));
    }
    let folder = !changes
        .iter()
        .any(|c| layout[c.file].as_deref() == Some(old.as_slice()));
    if folder && new.starts_with(&old) {
        return refuse(text!("a folder can't be moved inside itself"));
    }
    // Names it has already are fine, wherever they came from.
    for (i, name) in new.iter().enumerate() {
        let known = i + 1 < new.len()
            && layout
                .iter()
                .flatten()
                .any(|p| p.len() > i + 1 && p[..=i] == new[..=i]);
        let kept = old.get(i) == Some(name);
        if !known
            && !kept
            && let Some(why) = name_problem(name)
        {
            return refuse(why);
        }
    }
    let changed: HashSet<usize> = changes.iter().map(|c| c.file).collect();
    let fold = |p: &[String]| -> Vec<String> { p.iter().map(|c| c.to_lowercase()).collect() };
    let mut files: HashSet<Vec<String>> = HashSet::new();
    let mut folders: HashSet<Vec<String>> = HashSet::new();
    let others = layout
        .iter()
        .enumerate()
        .filter(|(i, _)| !changed.contains(i))
        .filter_map(|(_, p)| p.as_ref());
    for p in others {
        let p = fold(p);
        for i in 1..p.len() {
            folders.insert(p[..i].to_vec());
        }
        files.insert(p);
    }
    let taken = || {
        refuse(text!(
            "this torrent already has a file or folder at `{to}`",
            to
        ))
    };
    if folder && folders.contains(&fold(&new)) {
        return taken();
    }
    for c in &changes {
        let p = fold(&c.to);
        if files.contains(&p)
            || folders.contains(&p)
            || (1..p.len()).any(|i| files.contains(&p[..i]))
        {
            return taken();
        }
    }
    Ok((changes, folder))
}

/// Where a file that was moved out of the save path goes when its path in the layout changes
/// from `old` to `new`: the same destination, with the new path below it.
fn moved_place(at: &Path, old: &[String], new: &[String]) -> Option<PathBuf> {
    let below: PathBuf = old.iter().collect();
    if at.ends_with(&below) {
        let root = at.ancestors().nth(old.len())?;
        return Some(new.iter().fold(root.to_path_buf(), |p, c| p.join(c)));
    }
    // It went there under another path. Only its own name follows.
    let (name, new_name) = (old.last()?, new.last()?);
    (name != new_name && at.file_name()? == name.as_str()).then(|| at.with_file_name(new_name))
}

/// Everything a rename does, decided before anything is touched.
struct Planned {
    moves: Vec<FileMove>,
    /// The folder itself, before and after, when only the case of its name changes.
    recase: Option<(PathBuf, PathBuf)>,
    /// The layout as it was, for an entry that followed its naming until now.
    names: Layout,
}

/// The files' paths as they are shown.
pub(crate) struct ShownPaths {
    pub now: Vec<String>,
    /// As the torrent has them, when that can differ.
    own: Option<Vec<String>>,
}

impl ShownPaths {
    /// A file's path in the torrent itself, when it is shown with another.
    pub fn original(&self, file: usize) -> Option<String> {
        let own = self.own.as_ref()?.get(file)?;
        (Some(own) != self.now.get(file)).then(|| own.clone())
    }
}

impl Pending {
    /// The name it is shown under.
    pub(crate) fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.files
            .name
            .as_deref()
            .unwrap_or_else(|| self.own_name(id))
    }

    /// The name its magnet link gives it.
    pub(crate) fn own_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.magnet.display_name.as_deref().unwrap_or(id)
    }
}

impl Core {
    /// Every file's path below the save path, as laid out now.
    pub(crate) fn layout_of(e: &Entry) -> Layout {
        e.file_paths.clone().unwrap_or_else(|| Self::own_layout(e))
    }

    /// Every file's path below the save path as the torrent and the naming give it.
    pub(crate) fn own_layout(e: &Entry) -> Layout {
        Self::named_layout(&e.torrent, e.naming)
    }

    /// Every file's path below the save path as shown: without the ending that marks it as
    /// unfinished.
    pub(crate) fn shown_paths(e: &Entry) -> ShownPaths {
        let ending = e.files.unfinished_ending.as_deref();
        let join = |p: Vec<Vec<String>>| p.iter().map(|p| p.join("/")).collect::<Vec<_>>();
        match &e.file_paths {
            None => ShownPaths {
                now: join(Self::own_layout(e)),
                own: None,
            },
            Some(names) => ShownPaths {
                now: names
                    .iter()
                    .map(|p| shown_path(p, ending).join("/"))
                    .collect(),
                own: Some(join(Self::own_layout(e))),
            },
        }
    }

    /// The name a torrent is shown under, in whichever space has it under another name
    /// than its own.
    pub(crate) fn name_of(&self, id: &str, torrent: &Torrent) -> String {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let spaces = self.inner.swarms.lock().expect("swarms lock poisoned");
        spaces
            .get(id)
            .and_then(|s| torrents.get(&Key::new(s.primary, id.to_owned())))
            .map_or(&*torrent.info.name, Entry::name)
            .to_owned()
    }

    /// Show a torrent under another name; `None` goes back to its own. Nothing on disk
    /// changes, and neither does what peers and trackers are told.
    pub async fn rename_torrent(&self, key: &Key, name: Option<&str>) -> Result<(), CoreError> {
        let name = name.map(str::trim).filter(|n| !n.is_empty());
        if let Some(n) = name {
            if n.chars().any(char::is_control) {
                return refuse(text!("a name can't have control characters"));
            }
            if n.chars().count() > MAX_TORRENT_NAME {
                return refuse(text!(
                    "the name is too long: the limit is {most} characters",
                    most = MAX_TORRENT_NAME
                ));
            }
        }
        let json = {
            let mut pending = self.inner.pending.write().expect("pending lock poisoned");
            pending.get_mut(key).map(|p| {
                let own = p.magnet.display_name.as_deref();
                p.files.name = name.filter(|n| Some(*n) != own).map(str::to_owned);
                p.files.to_json()
            })
        };
        if let Some(json) = json {
            let k = key.clone();
            self.db(move |db| db.set_file_options(&k, json.as_deref()))
                .await?;
        } else {
            {
                let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
                let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
                e.files.name = name
                    .filter(|n| *n != e.torrent.info.name)
                    .map(str::to_owned);
            }
            self.save_file_options(key).await?;
        }
        self.refresh();
        Ok(())
    }

    /// Rename a file or a folder of a torrent, on disk and in its layout: `from` and `to`
    /// are whole paths below the save path, `/`-separated, so a file can also go to another
    /// folder. Only the torrent's own files are touched: others in a renamed folder stay
    /// where they are. All of it happens or none of it.
    pub async fn rename_path(&self, key: &Key, from: &str, to: &str) -> Result<(), CoreError> {
        if self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key)
        {
            return refuse(text!(
                "its files can be renamed once its metadata has arrived"
            ));
        }
        let lock = self.files_lock(&key.id);
        let Ok(_turn) = tokio::time::timeout(WAIT_FOR_MOVE, lock.lock()).await else {
            return Err(CoreError::Busy(text!(
                "its files are being moved; try again when that is done"
            )));
        };
        let primary = self.is_primary(key);
        let Some(planned) = self.plan_rename(key, from, to)? else {
            return Ok(());
        };
        let handle = self.handle(key)?;
        let mut moves = planned.moves;
        if primary {
            for f in &mut moves {
                let file = f.file as usize;
                let (Some(held), Some(name)) = (handle.held_path(file), &f.name) else {
                    continue;
                };
                // The held area mirrors the layout below a folder of its own.
                if let Some(root) = held.ancestors().nth(planned.names[file].len()) {
                    let new = name.iter().fold(root.to_path_buf(), |p, c| p.join(c));
                    f.held = Some((held, new));
                }
            }
        }
        self.check_free(key, &moves).await?;

        {
            // From here on its layout is its own.
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            e.file_paths.get_or_insert_with(|| planned.names.clone());
        }
        self.save_layout(key).await?;
        let _open = self.inner.recording.read().await;
        let record = Record {
            files: moves.clone(),
            ..Record::default()
        };
        self.begin_move(key, record).await?;
        let mut failed = None;
        let mut done = 0;
        for f in &moves {
            match Self::rename_one(primary.then_some(&handle), f, false).await {
                Ok(()) => done += 1,
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        // Back to how it was, as far as that works.
        let mut stuck = Vec::new();
        if failed.is_some() {
            for f in moves[..done].iter().rev() {
                if let Err(e) = Self::rename_one(primary.then_some(&handle), f, true).await {
                    tracing::error!(torrent = %key, at = %f.to.display(), error = %e, "could not give a file its old name back after a failed rename");
                    stuck.push(f);
                }
            }
        }
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            if failed.is_none() {
                for f in &moves {
                    f.apply(&mut e.files, &mut e.file_paths, None);
                    e.move_errors.remove(&(f.file as usize));
                }
            }
            for f in stuck {
                e.files.set_stray(f.file as usize, Some(&f.to));
            }
        }
        match self.end_move(key, None).await {
            Ok(()) | Err(CoreError::NotFound) => {}
            // The record stays, and the next start settles it.
            Err(e) => {
                tracing::warn!(torrent = %key, error = %e, "could not save the new names of its files");
            }
        }
        if let Some(e) = failed {
            self.refresh();
            return refuse(text!("couldn't rename it, so nothing changed"; e));
        }
        tracing::info!(torrent = %key, from, to, files = moves.len(), "renamed");
        let _ = tokio::task::spawn_blocking(move || {
            for f in moves.iter().filter(|f| f.from != f.to) {
                crate::relocate::prune_renamed(&f.from, &f.to);
            }
            if let Some((from, to)) = &planned.recase
                && moves::same_entry(from, to)
            {
                // The files are there under either spelling, so this one is for looks, and
                // Windows refuses while one of them is open.
                let _ = std::fs::rename(from, to);
            }
        })
        .await;
        self.refresh();
        Ok(())
    }

    /// Store an entry's layout as it is now.
    async fn save_layout(&self, key: &Key) -> Result<(), CoreError> {
        let json = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            e.file_paths
                .as_ref()
                .map(|p| serde_json::to_string(p).expect("paths serialize"))
        };
        let k = key.clone();
        self.db(move |db| db.set_file_paths(&k, json.as_deref()))
            .await
    }

    /// The lock on where one torrent's files are. Taken after `move_lock` by whoever needs
    /// both. It is there so that a rename needn't wait for another torrent's long move.
    pub(crate) fn files_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.inner.files_locks.lock().expect("files locks poisoned");
        // Those nobody holds any more.
        locks.retain(|_, l| Arc::strong_count(l) > 1);
        locks.entry(id.to_owned()).or_default().clone()
    }

    /// Work out what a rename does, and refuse what it mustn't do. `None` when there is
    /// nothing to do.
    fn plan_rename(&self, key: &Key, from: &str, to: &str) -> Result<Option<Planned>, CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let e = torrents.get(key).ok_or(CoreError::NotFound)?;
        if e.moving {
            return Err(CoreError::Busy(text!(
                "its files are being moved; try again when that is done"
            )));
        }
        if let Some(origin) = &e.waiting_in {
            return refuse(text!(
                "{client} still has it; its files can be renamed once it runs here",
                client = origin.client
            ));
        }
        let names = Self::layout_of(e);
        let ending = e.files.unfinished_ending.as_deref();
        let shown: Vec<Option<Vec<String>>> = names
            .iter()
            .zip(&e.torrent.info.files)
            .map(|(p, f)| (!f.is_pad()).then(|| shown_path(p, ending)))
            .collect();
        let (changes, folder) = plan(&shown, from, to)?;
        if changes.is_empty() {
            return Ok(None);
        }
        let last = to.rsplit('/').next().unwrap_or(to);
        if let Some(ending) = ending
            && finished_name(last, ending).is_some()
        {
            return refuse(text!(
                "`{last}` can't be used: `{ending}` marks the files that aren't finished yet",
                last,
                ending
            ));
        }
        let at = |p: &[String]| p.iter().fold(e.save_path.clone(), |a, c| a.join(c));
        let mut moves = Vec::with_capacity(changes.len());
        for c in changes {
            if e.files.stray_at(c.file).is_some() {
                return Err(CoreError::Busy(text!(
                    "its files are being moved; try again when that is done"
                )));
            }
            let old = &names[c.file];
            // An unfinished file keeps its ending.
            let mut new = c.to.clone();
            if let (Some(ending), Some(name)) = (ending, new.last_mut())
                && old
                    .last()
                    .is_some_and(|n| finished_name(n, ending).is_some())
            {
                name.push_str(ending);
                if name.len() > sanitize::MAX_COMPONENT_BYTES {
                    return refuse(text!(
                        "the name is too long for a file that isn't finished yet"
                    ));
                }
            }
            let unfinished = e.files.unfinished_at(c.file).map(PathBuf::from);
            let (from, to, place) = match e.files.moved_to(c.file) {
                // It is renamed in the folder for unfinished files, and goes to its new
                // place from there.
                None if unfinished.is_some() => {
                    // Nothing may be where it goes later, either.
                    if moves::taken(&at(&c.to)) {
                        return refuse(text!(
                            "there is already a file or folder at `{to}`",
                            to = c.to.join("/")
                        ));
                    }
                    let from = unfinished.expect("just looked");
                    let to = moved_place(&from, old, &new).unwrap_or_else(|| from.clone());
                    (from, to, Place::Unfinished)
                }
                None => (at(old), at(&new), Place::Home),
                Some(moved) => {
                    let from = PathBuf::from(moved);
                    let own = shown[c.file].as_deref().unwrap_or(old);
                    let to = moved_place(&from, own, &c.to).unwrap_or_else(|| from.clone());
                    (from, to, Place::Moved)
                }
            };
            moves.push(FileMove {
                file: u32::try_from(c.file).expect("fits"),
                from,
                to,
                place,
                name: Some(new),
                mark: None,
                held: None,
            });
        }
        Self::refuse_others(&torrents, key, &moves)?;
        let recase = (folder && from != to && from.to_lowercase() == to.to_lowercase())
            .then(|| (at(&split(from)), at(&split(to))));
        if folder && recase.is_none() && moves::taken(&at(&split(to))) {
            return refuse(text!("there is already a file or folder at `{to}`", to));
        }
        Ok(Some(Planned {
            moves,
            recase,
            names,
        }))
    }

    /// Refuse a place another torrent's file is, or will be: it may not be on disk yet.
    fn refuse_others(
        torrents: &HashMap<Key, Entry>,
        key: &Key,
        moves: &[FileMove],
    ) -> Result<(), CoreError> {
        let fold = |p: &Path| p.to_string_lossy().to_lowercase();
        let wanted: HashMap<String, &Path> = moves
            .iter()
            .filter(|f| f.from != f.to)
            .map(|f| (fold(&f.to), f.to.as_path()))
            .collect();
        // Most torrents are in other folders altogether.
        let folders: HashSet<String> = wanted
            .values()
            .filter_map(|p| p.parent())
            .map(fold)
            .collect();
        for (k, e) in torrents.iter().filter(|(k, _)| *k != key) {
            let places = Self::entry_places(e, &e.save_path);
            for p in places.into_iter().chain(Self::entry_paths(e)) {
                if p.parent().is_some_and(|d| folders.contains(&fold(d)))
                    && let Some(at) = wanted.get(&fold(&p))
                {
                    tracing::debug!(torrent = %key, other = %k, at = %at.display(), "a rename onto another torrent's file");
                    return refuse(text!(
                        "another torrent has a file at `{path}`",
                        path = at.display()
                    ));
                }
            }
        }
        Ok(())
    }

    /// Refuse when anything is at one of the new places already, before anything moves.
    async fn check_free(&self, key: &Key, moves: &[FileMove]) -> Result<(), CoreError> {
        let places: Vec<(PathBuf, PathBuf)> = moves
            .iter()
            .flat_map(|f| [Some((f.from.clone(), f.to.clone())), f.held.clone()])
            .flatten()
            .filter(|(from, to)| from != to)
            .collect();
        let taken = tokio::task::spawn_blocking(move || {
            places
                .into_iter()
                .find(|(from, to)| moves::taken(to) && !moves::same_entry(from, to))
                .map(|(_, to)| to)
        })
        .await
        .expect("path check panicked");
        match taken {
            Some(p) => {
                tracing::debug!(torrent = %key, at = %p.display(), "a rename onto something that exists");
                refuse(text!("{path} already exists", path = p.display()))
            }
            None => Ok(()),
        }
    }

    /// Rename one file, or (`back`) undo that. `handle` is the swarm that uses it; without,
    /// nothing has it open.
    async fn rename_one(
        handle: Option<&apitorrent_engine::TorrentHandle>,
        f: &FileMove,
        back: bool,
    ) -> std::io::Result<()> {
        let (from, to) = if back {
            (f.to.clone(), f.from.clone())
        } else {
            (f.from.clone(), f.to.clone())
        };
        if let Some(handle) = handle {
            let held = f.held.clone().map(|(a, b)| if back { a } else { b });
            let held = held.unwrap_or_else(|| to.clone());
            return handle.rename_file(f.file as usize, to, held).await;
        }
        tokio::task::spawn_blocking(move || {
            if from == to || !moves::taken(&from) {
                return Ok(()); // Not placed yet: only its name changes.
            }
            moves::move_new(&from, &to, &|| false).map(drop)
        })
        .await
        .map_err(std::io::Error::other)?
    }
}

/// A file's path as it is shown: without the ending that marks it as unfinished.
pub(crate) fn shown_path(path: &[String], ending: Option<&str>) -> Vec<String> {
    let mut path = path.to_vec();
    if let (Some(ending), Some(last)) = (ending, path.last_mut())
        && let Some(own) = finished_name(last, ending).map(str::len)
    {
        last.truncate(own);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(paths: &[&str]) -> Vec<Option<Vec<String>>> {
        paths.iter().map(|p| Some(split(p))).collect()
    }

    fn renamed(paths: &[&str], from: &str, to: &str) -> Result<Vec<(usize, String)>, String> {
        plan(&layout(paths), from, to)
            .map(|(c, _)| c.into_iter().map(|c| (c.file, c.to.join("/"))).collect())
            .map_err(|e| e.to_string())
    }

    const SHOW: [&str; 4] = ["Show/a.mkv", "Show/b.mkv", "Show/extras/c.jpg", "Show2/d"];

    #[test]
    fn files_and_folders_are_renamed_by_path() {
        assert_eq!(
            renamed(&SHOW, "Show/a.mkv", "Show/one.mkv"),
            Ok(vec![(0, "Show/one.mkv".into())])
        );
        assert_eq!(
            renamed(&SHOW, "Show/a.mkv", "Show/extras/new/a.mkv"),
            Ok(vec![(0, "Show/extras/new/a.mkv".into())]),
            "into another folder"
        );
        assert_eq!(
            renamed(&SHOW, "Show", "Film"),
            Ok(vec![
                (0, "Film/a.mkv".into()),
                (1, "Film/b.mkv".into()),
                (2, "Film/extras/c.jpg".into())
            ]),
            "`Show2` only starts the same"
        );
        assert_eq!(
            renamed(&SHOW, "Show", "show").unwrap().len(),
            3,
            "only the case changes"
        );
        assert_eq!(renamed(&SHOW, "Show", "Show"), Ok(vec![]));
    }

    #[test]
    fn taken_and_impossible_places_are_refused() {
        for (from, to) in [
            ("Show/a.mkv", "Show/b.mkv"),
            ("Show/a.mkv", "show/B.MKV"),
            ("Show/a.mkv", "Show/extras"),
            ("Show/a.mkv", "Show/b.mkv/a.mkv"),
            ("Show", "Show2"),
            ("Show/extras", "Show/a.mkv"),
        ] {
            let err = renamed(&SHOW, from, to).unwrap_err();
            assert!(
                err.contains("already has a file or folder"),
                "{from} {to}: {err}"
            );
        }
        assert!(renamed(&SHOW, "Show", "Show/deeper").is_err());
        assert!(renamed(&SHOW, "Sho", "x").is_err());
        assert!(renamed(&SHOW, "", "x").is_err());
    }

    #[test]
    fn names_must_work_everywhere() {
        for bad in [
            "",
            " ",
            ".",
            "..",
            "a:b",
            "a\\b",
            "a?",
            "nul",
            "COM1.txt",
            "end.",
            "end ",
            "a\nb",
            "x.apitorrent-moving",
        ] {
            assert!(name_problem(bad).is_some(), "{bad:?}");
            let to = format!("Show/{bad}");
            assert!(renamed(&SHOW, "Show/a.mkv", &to).is_err(), "{to:?}");
        }
        assert!(name_problem(&"é".repeat(128)).is_some(), "256 bytes");
        assert!(name_problem(&"é".repeat(127)).is_none());
        for good in [
            "a",
            "…",
            " a",
            ".hidden",
            "Ep 1 [1080p].mkv",
            "日本語",
            "console",
        ] {
            assert_eq!(name_problem(good), None, "{good:?}");
        }
        for out in ["../a", "/etc/a", "Show/../../a", "Show//a", "Show/a/"] {
            assert!(renamed(&SHOW, "Show/a.mkv", out).is_err(), "{out}");
        }
    }

    #[test]
    fn names_it_already_has_may_stay() {
        let odd = ["a:b/x", "a:b/y"];
        assert_eq!(
            renamed(&odd, "a:b/x", "a:b/z"),
            Ok(vec![(0, "a:b/z".into())])
        );
        assert!(renamed(&odd, "a:b/x", "c:d/x").is_err());
    }

    #[test]
    fn a_moved_file_follows_where_it_is() {
        let at = |s: &str| Path::new("out").join(s);
        let new = split("Film/one.mkv");
        assert_eq!(
            moved_place(&at("Show/a.mkv"), &split("Show/a.mkv"), &new),
            Some(at("Film/one.mkv"))
        );
        assert_eq!(
            moved_place(&at("a.mkv"), &split("Show/a.mkv"), &new),
            Some(at("one.mkv"))
        );
        assert_eq!(
            moved_place(&at("other"), &split("Show/a.mkv"), &new),
            None,
            "someone chose that name"
        );
    }
}
