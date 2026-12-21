//! What is in the folder: the spaces, their torrents, and the finished files of those.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use apitorrent_core::content::{ContentError, Open};
use apitorrent_core::inside::Which;
use apitorrent_core::tree::{Node, Tree, TreeFile};
use apitorrent_core::{Core, Key};
use apitorrent_types::TorrentState;
use apitorrent_types::spaces::SpaceId;

/// How long what was found out about a torrent, or a space, is good for. A media server asks
/// for every file one by one.
pub(crate) const FRESH: Duration = Duration::from_secs(5);

/// The longest name Linux takes, in bytes.
const LONGEST: usize = 255;

/// Something in the folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place {
    /// The folder itself.
    Top,
    Space(SpaceId),
    /// A torrent, and a path in it: the empty one for its folder.
    Torrent(Key, String),
}

/// What is at a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    /// Unix time in milliseconds.
    pub modified: i64,
    /// `None` for a folder.
    pub file: Option<TreeFile>,
}

/// A torrent in its space's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Named {
    key: Key,
    modified: i64,
}

/// A torrent's files. If they are all in one folder, that one isn't shown: the torrent is a
/// folder already.
#[derive(Debug)]
struct Shown {
    tree: Tree,
    modified: i64,
}

impl Shown {
    /// A path in the torrent's folder as one in its tree.
    fn path(&self, path: &str) -> String {
        match (self.tree.only_folder(), path) {
            (None, path) => path.to_owned(),
            (Some(own), "") => own.to_owned(),
            (Some(own), path) => format!("{own}/{path}"),
        }
    }
}

/// What was found out, and when.
struct Kept<K, V>(Mutex<HashMap<K, Slot<V>>>);

type Slot<V> = Arc<tokio::sync::Mutex<Option<(Instant, Arc<V>)>>>;

impl<K: Hash + Eq + Clone, V> Kept<K, V> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    /// What is known about `key`, or what `find` finds out. Whoever asks meanwhile waits for it.
    async fn get<E>(&self, key: &K, find: impl Future<Output = Result<V, E>>) -> Result<Arc<V>, E> {
        let slot = {
            let mut all = self.0.lock().expect("poisoned");
            if !all.contains_key(key) {
                // One that is being found out is locked, and stays.
                all.retain(|_, slot| {
                    let fresh = |(at, _): &(Instant, _)| at.elapsed() < FRESH;
                    slot.try_lock()
                        .map_or(true, |v| v.as_ref().is_some_and(fresh))
                });
            }
            all.entry(key.clone()).or_default().clone()
        };
        let mut slot = slot.lock().await;
        if let Some((at, known)) = &*slot
            && at.elapsed() < FRESH
        {
            return Ok(known.clone());
        }
        let found = Arc::new(find.await?);
        *slot = Some((Instant::now(), found.clone()));
        Ok(found)
    }
}

/// The folder's contents.
pub struct View {
    core: Core,
    since: i64,
    spaces: Kept<SpaceId, BTreeMap<String, Named>>,
    torrents: Kept<Key, Shown>,
}

impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("View").finish_non_exhaustive()
    }
}

impl View {
    pub fn new(core: Core) -> Self {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_millis());
        Self {
            core,
            since: i64::try_from(now).unwrap_or(i64::MAX),
            spaces: Kept::new(),
            torrents: Kept::new(),
        }
    }

    /// What is called `name` in the folder at `place`.
    pub async fn find(&self, place: &Place, name: &str) -> Result<Entry, ContentError> {
        match place {
            Place::Top => {
                let mut spaces = self.core.spaces().into_iter();
                let space = spaces.find(|s| s.slug == name);
                self.space(space.ok_or(ContentError::NotFound)?.id).await
            }
            Place::Space(id) => {
                let torrents = self.torrents_of(*id).await?;
                let t = torrents.get(name).ok_or(ContentError::NotFound)?;
                let place = Place::Torrent(t.key.clone(), String::new());
                Ok(folder(place, t.modified))
            }
            Place::Torrent(key, path) => self.at(key, &join(path, name)).await,
        }
    }

    /// What is at `place`, if it is still there.
    pub async fn entry(&self, place: &Place) -> Result<Entry, ContentError> {
        match place {
            Place::Top => Ok(folder(Place::Top, self.since)),
            Place::Space(id) => self.space(*id).await,
            Place::Torrent(key, path) => self.at(key, path).await,
        }
    }

    /// What is in the folder at `place`, by name.
    pub async fn list(&self, place: &Place) -> Result<Vec<(String, Entry)>, ContentError> {
        let mut out = Vec::new();
        match place {
            Place::Top => {
                for space in self.core.spaces() {
                    out.push((space.slug, self.space(space.id).await?));
                }
            }
            Place::Space(id) => {
                for (name, t) in self.torrents_of(*id).await?.iter() {
                    let place = Place::Torrent(t.key.clone(), String::new());
                    out.push((name.clone(), folder(place, t.modified)));
                }
            }
            Place::Torrent(key, path) => {
                let shown = self.torrent(key).await?;
                let there = match shown.tree.at(&shown.path(path)) {
                    Some(Node::Folder(there)) => there,
                    // Nothing of it is here yet.
                    None if path.is_empty() => return Ok(out),
                    _ => return Err(ContentError::NotFound),
                };
                let place = |name: &str| Place::Torrent(key.clone(), join(path, name));
                for name in there.folders {
                    let entry = folder(place(&name), shown.modified);
                    out.push((name, entry));
                }
                for (name, f) in there.files {
                    let entry = file(place(&name), f, shown.modified);
                    out.push((name, entry));
                }
                out.retain(|(name, _)| name.len() <= LONGEST);
            }
        }
        Ok(out)
    }

    /// Open the file at `place`.
    pub async fn open(&self, place: &Place) -> Result<Open, ContentError> {
        let Place::Torrent(key, _) = place else {
            return Err(ContentError::NotFound);
        };
        let file = self.entry(place).await?.file;
        let file = file.ok_or(ContentError::NotFound)?;
        let inside = file.inside.map(Which::Number);
        self.core.open(key, file.file, inside).await
    }

    async fn space(&self, id: SpaceId) -> Result<Entry, ContentError> {
        let torrents = self.torrents_of(id).await?;
        let latest = torrents.values().map(|t| t.modified).max();
        Ok(folder(Place::Space(id), latest.unwrap_or(self.since)))
    }

    async fn torrents_of(&self, id: SpaceId) -> Result<Arc<BTreeMap<String, Named>>, ContentError> {
        let find = async {
            self.core.space(id).map_err(|_| ContentError::NotFound)?;
            let mut torrents = self.core.list(Some(id));
            // One that isn't checked yet says so when it is opened. It must not look removed.
            torrents.retain(|t| {
                t.pieces_total > 0 && (t.pieces_have > 0 || t.state == TorrentState::Checking)
            });
            torrents.sort_by(|a, b| (a.added_at, &a.id).cmp(&(b.added_at, &b.id)));
            let names = names(torrents.iter().map(|t| (t.name.as_str(), t.id.as_str())));
            let named = torrents.iter().map(|t| Named {
                key: Key::new(id, t.id.clone()),
                modified: t.completed_at.unwrap_or(t.added_at),
            });
            Ok(names.into_iter().zip(named).collect())
        };
        self.spaces.get(&id, find).await
    }

    async fn torrent(&self, key: &Key) -> Result<Arc<Shown>, ContentError> {
        let find = async {
            let t = self.core.store().get(key).ok_or(ContentError::NotFound)?;
            Ok(Shown {
                tree: self.core.tree(key).await?,
                modified: t.completed_at.unwrap_or(t.added_at),
            })
        };
        self.torrents.get(key, find).await
    }

    async fn at(&self, key: &Key, path: &str) -> Result<Entry, ContentError> {
        let shown = self.torrent(key).await?;
        let place = Place::Torrent(key.clone(), path.to_owned());
        match shown.tree.at(&shown.path(path)) {
            Some(Node::File(f)) => Ok(file(place, f, shown.modified)),
            Some(Node::Folder(f)) if !(f.folders.is_empty() && f.files.is_empty()) => {
                Ok(folder(place, shown.modified))
            }
            // The torrent's own is there with nothing in it too.
            _ if path.is_empty() => Ok(folder(place, shown.modified)),
            _ => Err(ContentError::NotFound),
        }
    }
}

fn folder(place: Place, modified: i64) -> Entry {
    Entry {
        place,
        modified,
        file: None,
    }
}

fn file(place: Place, file: TreeFile, modified: i64) -> Entry {
    Entry {
        place,
        modified: file.modified.unwrap_or(modified),
        file: Some(file),
    }
}

fn join(path: &str, name: &str) -> String {
    match path {
        "" => name.to_owned(),
        path => format!("{path}/{name}"),
    }
}

/// What the torrents, given by name and id, are called as folders: by their names, as far as
/// those can be file names. Of several with the same name, the first has it and the others get
/// the start of their id behind it, so that no name changes when another torrent comes.
fn names<'a>(torrents: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for (name, id) in torrents {
        let as_file = |c: char| if c == '/' || c.is_control() { '_' } else { c };
        let name: String = name.chars().map(as_file).collect();
        let name = match name.as_str() {
            "" | "." | ".." => id,
            name => name,
        };
        let mut unique = cut(name, "");
        // Someone may have named a torrent like that. The whole id is no one else's.
        for length in [8, id.len()] {
            if taken.contains(&unique) {
                let start = id.get(..length).unwrap_or(id);
                unique = cut(name, &format!(" [{start}]"));
            }
        }
        taken.insert(unique.clone());
        out.push(unique);
    }
    out
}

/// `name` with `end` behind it, short enough for a file name.
fn cut(name: &str, end: &str) -> String {
    let name = &name[..name.floor_char_boundary(LONGEST - end.len())];
    format!("{name}{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_torrent_has_a_name_of_its_own() {
        let ids = ["aaaaaaaaaa", "bbbbbbbbbb", "cccccccccc", "dddddddddd"];
        let named = |given: [&str; 4]| names(given.into_iter().zip(ids));
        assert_eq!(
            named(["Show", "Show", "Film", "Show"]),
            ["Show", "Show [bbbbbbbb]", "Film", "Show [dddddddd]"]
        );
        assert_eq!(
            named(["..", "", "a/b", "a\nb"]),
            ["aaaaaaaaaa", "bbbbbbbbbb", "a_b", "a_b [dddddddd]"]
        );
        // Named like the name another one would get.
        assert_eq!(
            named(["Show [cccccccc]", "Show", "Show", "x"]),
            ["Show [cccccccc]", "Show", "Show [cccccccccc]", "x"]
        );
        let long = "é".repeat(200);
        for name in named([&long; 4]) {
            assert!(name.len() <= LONGEST && name.starts_with('é'), "{name}");
        }
    }

    #[tokio::test]
    async fn what_is_known_is_found_out_once() {
        let kept: Kept<u8, u8> = Kept::new();
        let ok = |v| async move { Ok::<u8, ()>(v) };
        assert_eq!(*kept.get(&1, ok(5)).await.unwrap(), 5);
        assert_eq!(*kept.get(&1, ok(6)).await.unwrap(), 5);
        assert_eq!(*kept.get(&2, ok(7)).await.unwrap(), 7);
        // What failed is tried again.
        assert_eq!(kept.get(&3, async { Err(()) }).await, Err(()));
        assert_eq!(*kept.get(&3, ok(8)).await.unwrap(), 8);
    }
}
