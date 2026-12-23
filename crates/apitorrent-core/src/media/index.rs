//! The shared media as folders and files, built from the torrents that are shared.
//!
//! What gets an id here is what others can see. An id is made with a secret of this server, so
//! it says nothing about its torrent, and stays the same as long as the file is shared.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use apitorrent_dlna::criteria::Candidate;
use apitorrent_dlna::{Criteria, Kind, media_type};
use apitorrent_types::media::{MediaEntry, MediaKind, MediaPage, MediaSubtitle};
use apitorrent_types::spaces::SpaceId;
use aws_lc_rs::hmac;

use crate::Key;
use crate::automation::version::natural;

/// The id of the top folder.
pub const ROOT: &str = "0";
/// The most subtitle files one film is given: a player shows them all in a menu.
const MOST_SUBTITLES: usize = 8;

/// A share, as its folder is shown.
#[derive(Debug, Clone)]
pub(super) struct ShareIn {
    pub space: SpaceId,
    pub label: Option<String>,
    pub title: String,
}

/// A torrent in a share, with the files of it that can be had.
#[derive(Debug, Clone)]
pub(super) struct TorrentIn {
    /// Its share's place in the list.
    pub share: usize,
    pub key: Key,
    pub name: String,
    pub added_at: i64,
    pub files: Vec<FileIn>,
}

#[derive(Debug, Clone)]
pub(super) struct FileIn {
    pub index: usize,
    /// Its folders and its name, as shown.
    pub path: Vec<String>,
    pub length: u64,
}

#[derive(Debug)]
struct Node {
    id: String,
    /// `None`: in the top folder.
    parent: Option<usize>,
    title: String,
    /// The space of its share.
    space: SpaceId,
    what: What,
}

#[derive(Debug)]
enum What {
    Folder { children: Vec<usize> },
    File(File),
}

#[derive(Debug)]
struct File {
    key: Key,
    index: usize,
    kind: Kind,
    ending: String,
    size: u64,
    added_at: i64,
    subtitles: Vec<usize>,
}

/// Who looks: TVs see every share, another server those of the space its token is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    All,
    Space(SpaceId),
}

impl View {
    fn shows(self, n: &Node) -> bool {
        match self {
            Self::All => true,
            Self::Space(s) => n.space == s,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Index {
    nodes: Vec<Node>,
    ids: HashMap<String, usize>,
    shares: Vec<usize>,
}

/// A media file's name without its ending, and the ending in lower case; `None` for a file that
/// isn't media.
pub(super) fn media_name(name: &str) -> Option<(&str, String, Kind)> {
    let (stem, ending) = name.rsplit_once('.')?;
    let kind = media_type(ending)?.kind;
    (!stem.is_empty()).then(|| (stem, ending.to_ascii_lowercase(), kind))
}

/// A media file on its way into the index.
struct Media {
    index: usize,
    folders: Vec<String>,
    stem: String,
    ending: String,
    kind: Kind,
    length: u64,
}

/// A torrent's folder while it is filled.
#[derive(Default)]
struct Tree<'a> {
    folders: BTreeMap<&'a str, Tree<'a>>,
    files: Vec<&'a Media>,
}

impl Index {
    pub(super) fn build(secret: &[u8], shares: Vec<ShareIn>, torrents: Vec<TorrentIn>) -> Self {
        let mut b = Builder {
            secret: hmac::Key::new(hmac::HMAC_SHA256, secret),
            index: Self::default(),
        };
        let mut children = vec![Vec::new(); shares.len()];
        for s in shares {
            let label = s
                .label
                .as_deref()
                .map_or(String::new(), |l| format!("/{l}"));
            let id = b.hash(&format!("share {}{label}", s.space), 4);
            let at = b.add(Node {
                id,
                parent: None,
                title: s.title,
                space: s.space,
                what: What::Folder {
                    children: Vec::new(),
                },
            });
            b.index.shares.push(at);
        }
        for t in torrents {
            let share = t.share;
            children[share].extend(b.torrent(b.index.shares[share], t));
        }
        for (share, children) in children.into_iter().enumerate() {
            b.fill(b.index.shares[share], children);
        }
        b.index
    }

    /// Changes whenever something is there that wasn't, or is gone, or is called otherwise.
    pub(super) fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        for n in &self.nodes {
            (&n.id, &n.title).hash(&mut h);
            if let What::File(f) = &n.what {
                f.subtitles.len().hash(&mut h);
            }
        }
        h.finish()
    }

    fn node(&self, view: View, id: &str) -> Option<&Node> {
        self.ids
            .get(id)
            .map(|&at| &self.nodes[at])
            .filter(|n| view.shows(n))
    }

    pub(super) fn get(&self, view: View, id: &str) -> Option<MediaEntry> {
        self.node(view, id).map(|n| self.entry(n))
    }

    /// The torrent and the number of a file.
    pub(super) fn file(&self, view: View, id: &str) -> Option<(Key, usize)> {
        match &self.node(view, id)?.what {
            What::File(f) => Some((f.key.clone(), f.index)),
            What::Folder { .. } => None,
        }
    }

    /// What is in a folder; `None` when there is no such folder.
    pub(super) fn children(
        &self,
        view: View,
        id: &str,
        from: usize,
        most: usize,
    ) -> Option<MediaPage> {
        let children = self.children_of(view, id)?;
        Some(MediaPage {
            total: count(children.len()),
            entries: children
                .into_iter()
                .skip(from)
                .take(most)
                .map(|at| self.entry(&self.nodes[at]))
                .collect(),
        })
    }

    fn children_of(&self, view: View, id: &str) -> Option<Vec<usize>> {
        if id == ROOT {
            let shares = self.shares.iter().copied();
            return Some(shares.filter(|&at| view.shows(&self.nodes[at])).collect());
        }
        match &self.node(view, id)?.what {
            What::Folder { children } => Some(children.clone()),
            What::File(_) => None,
        }
    }

    /// What fits, anywhere in a folder; `None` when there is no such folder.
    pub(super) fn search(
        &self,
        view: View,
        id: &str,
        criteria: &Criteria,
        from: usize,
        most: usize,
    ) -> Option<MediaPage> {
        let mut found = MediaPage::default();
        let mut left = self.children_of(view, id)?;
        left.reverse();
        while let Some(at) = left.pop() {
            let n = &self.nodes[at];
            let class = match &n.what {
                What::Folder { children } => {
                    left.extend(children.iter().rev());
                    apitorrent_dlna::didl::FOLDER
                }
                What::File(f) => f.kind.class(),
            };
            let fits = criteria.matches(Candidate {
                id: &n.id,
                parent: n.parent.map_or(ROOT, |at| &self.nodes[at].id),
                title: &n.title,
                class,
            });
            if fits {
                if found.total as usize >= from && found.entries.len() < most {
                    found.entries.push(self.entry(n));
                }
                found.total += 1;
            }
        }
        Some(found)
    }

    fn entry(&self, n: &Node) -> MediaEntry {
        let mut e = MediaEntry {
            id: n.id.clone(),
            parent: n.parent.map(|at| self.nodes[at].id.clone()),
            title: n.title.clone(),
            kind: MediaKind::Folder,
            entries: None,
            ending: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
        };
        match &n.what {
            What::Folder { children } => e.entries = Some(count(children.len())),
            What::File(f) => {
                e.kind = match f.kind {
                    Kind::Video => MediaKind::Video,
                    Kind::Audio => MediaKind::Audio,
                    Kind::Image => MediaKind::Image,
                    Kind::Subtitle => MediaKind::Subtitle,
                };
                e.ending = Some(f.ending.clone());
                e.size = Some(f.size);
                e.added_at = Some(f.added_at);
                let subtitle = |&at: &usize| match &self.nodes[at].what {
                    What::File(s) => Some(MediaSubtitle {
                        id: self.nodes[at].id.clone(),
                        ending: s.ending.clone(),
                    }),
                    What::Folder { .. } => None,
                };
                e.subtitles = f.subtitles.iter().filter_map(subtitle).collect();
            }
        }
        e
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

struct Builder {
    secret: hmac::Key,
    index: Index,
}

impl Builder {
    fn hash(&self, of: &str, bytes: usize) -> String {
        hex::encode(&hmac::sign(&self.secret, of.as_bytes()).as_ref()[..bytes])
    }

    fn add(&mut self, node: Node) -> usize {
        let at = self.index.nodes.len();
        self.index.ids.insert(node.id.clone(), at);
        self.index.nodes.push(node);
        at
    }

    /// Give a folder its contents: folders first, then files, each by title.
    fn fill(&mut self, at: usize, mut children: Vec<usize>) {
        children.sort_by_cached_key(|&at| {
            let n = &self.index.nodes[at];
            (matches!(n.what, What::File(_)), natural(&n.title))
        });
        if let What::Folder { children: c } = &mut self.index.nodes[at].what {
            *c = children;
        }
    }

    /// Add a torrent to a share: as a file when it has one, else as a folder. `None` when there
    /// is nothing to play in it.
    fn torrent(&mut self, share: usize, t: TorrentIn) -> Option<usize> {
        let mut media: Vec<Media> = Vec::new();
        for mut f in t.files {
            let Some(name) = f.path.pop() else {
                continue;
            };
            if let Some((stem, ending, kind)) = media_name(&name) {
                media.push(Media {
                    index: f.index,
                    folders: f.path,
                    stem: stem.to_owned(),
                    ending,
                    kind,
                    length: f.length,
                });
            }
        }
        let (subtitles, media): (Vec<_>, Vec<_>) =
            media.into_iter().partition(|m| m.kind == Kind::Subtitle);
        let first = media.first()?;
        // Folders that everything is in say nothing.
        let mut common = first.folders.len();
        for m in &media {
            let both = m.folders.iter().zip(&first.folders);
            common = common.min(both.take_while(|(a, b)| a == b).count());
        }
        let of = &self.index.nodes[share];
        let hash = self.hash(&format!("torrent {}", t.key.id), 16);
        let mut one = One {
            id: format!("{}.{hash}", of.id),
            space: of.space,
            key: t.key,
            added_at: t.added_at,
            only_film: media.iter().filter(|m| m.kind == Kind::Video).count() == 1,
            subtitles: subtitles.into_iter().map(|m| (m, None)).collect(),
        };
        if let [m] = &media[..] {
            let title = media_name(&t.name).map_or(&*t.name, |(stem, ..)| stem);
            return Some(self.file(&mut one, share, m, title.to_owned()));
        }
        let mut tree = Tree::default();
        for m in &media {
            let mut folder = &mut tree;
            for f in &m.folders[common..] {
                folder = folder.folders.entry(f).or_default();
            }
            folder.files.push(m);
        }
        let id = one.id.clone();
        Some(self.folder(&mut one, share, (id, t.name), "", &tree))
    }

    fn folder(
        &mut self,
        one: &mut One,
        parent: usize,
        (id, title): (String, String),
        path: &str,
        tree: &Tree<'_>,
    ) -> usize {
        let at = self.add(Node {
            id,
            parent: Some(parent),
            title,
            space: one.space,
            what: What::Folder {
                children: Vec::new(),
            },
        });
        let mut children = Vec::new();
        for (name, inner) in &tree.folders {
            let path = format!("{path}/{name}");
            let id = format!("{}.d{}", one.id, self.hash(&format!("folder {path}"), 8));
            children.push(self.folder(one, at, (id, (*name).to_owned()), &path, inner));
        }
        for m in &tree.files {
            children.push(self.file(one, at, m, m.stem.clone()));
        }
        self.fill(at, children);
        at
    }

    fn file(&mut self, one: &mut One, parent: usize, m: &Media, title: String) -> usize {
        let mut subtitles = Vec::new();
        if m.kind == Kind::Video {
            for i in 0..one.subtitles.len() {
                if subtitles.len() == MOST_SUBTITLES {
                    break;
                }
                let (s, added) = &one.subtitles[i];
                if !one.only_film && !belongs(s, m) {
                    continue;
                }
                let at = if let Some(at) = *added {
                    at
                } else {
                    let node = one.node(parent, s, s.stem.clone(), Vec::new());
                    let at = self.add(node);
                    one.subtitles[i].1 = Some(at);
                    at
                };
                subtitles.push(at);
            }
        }
        self.add(one.node(parent, m, title, subtitles))
    }
}

/// The torrent that is being added.
struct One {
    id: String,
    space: SpaceId,
    key: Key,
    added_at: i64,
    only_film: bool,
    /// With the node each has, once a film uses it.
    subtitles: Vec<(Media, Option<usize>)>,
}

impl One {
    fn node(&self, parent: usize, m: &Media, title: String, subtitles: Vec<usize>) -> Node {
        Node {
            id: format!("{}.f{}", self.id, m.index),
            parent: Some(parent),
            title,
            space: self.space,
            what: What::File(File {
                key: self.key.clone(),
                index: m.index,
                kind: m.kind,
                ending: m.ending.clone(),
                size: m.length,
                added_at: self.added_at,
                subtitles,
            }),
        }
    }
}

/// Whether subtitles are a film's: they are next to it or further in, and named after it, such
/// as `Film.en.srt` and `Subs/Film/2_English.srt` for `Film.mkv`.
fn belongs(s: &Media, film: &Media) -> bool {
    let Some(below) = s.folders.strip_prefix(&film.folders[..]) else {
        return false;
    };
    let named = s.stem.strip_prefix(film.stem.as_str());
    named.is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)) || below.contains(&film.stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn torrent(share: usize, id: &str, name: &str, files: &[&str]) -> TorrentIn {
        TorrentIn {
            share,
            key: Key::new(1, id),
            name: name.to_owned(),
            added_at: 5,
            files: files
                .iter()
                .enumerate()
                .map(|(index, p)| FileIn {
                    index,
                    path: p.split('/').map(str::to_owned).collect(),
                    length: 100,
                })
                .collect(),
        }
    }

    fn share(space: SpaceId, label: Option<&str>) -> ShareIn {
        ShareIn {
            space,
            label: label.map(str::to_owned),
            title: label.unwrap_or("Space").to_owned(),
        }
    }

    fn titles(p: &MediaPage) -> Vec<&str> {
        p.entries.iter().map(|e| e.title.as_str()).collect()
    }

    fn all(i: &Index, id: &str) -> MediaPage {
        i.children(View::All, id, 0, 100).unwrap()
    }

    #[test]
    fn folders_and_files() {
        let album = [
            "Album/CD2/1.mp3",
            "Album/CD1/10.mp3",
            "Album/CD1/9.mp3",
            "Album/cover.jpg",
            "Album/info.nfo",
        ];
        let i = Index::build(
            b"secret",
            vec![share(1, Some("films")), share(2, None)],
            vec![
                torrent(0, "aa", "Alps.2020.mkv", &["Alps.2020.mkv"]),
                torrent(0, "bb", "Album", &album),
                torrent(0, "cc", "Program", &["Program/setup.exe"]),
            ],
        );
        let top = all(&i, ROOT);
        assert_eq!(titles(&top), ["films", "Space"]);
        assert_eq!(top.entries[1].entries, Some(0));
        let films = all(&i, &top.entries[0].id);
        assert_eq!(titles(&films), ["Album", "Alps.2020"]);
        assert_eq!(films.entries[1].kind, MediaKind::Video);
        let album = all(&i, &films.entries[0].id);
        assert_eq!(titles(&album), ["CD1", "CD2", "cover"]);
        assert_eq!(titles(&all(&i, &album.entries[0].id)), ["9", "10"]);
        // Part of a folder.
        let page = i.children(View::All, &films.entries[0].id, 1, 1).unwrap();
        assert_eq!((titles(&page), page.total), (vec!["CD2"], 3));
        // A file is no folder, and a folder no file.
        assert!(i.children(View::All, &films.entries[1].id, 0, 9).is_none());
        assert!(i.file(View::All, &films.entries[0].id).is_none());
        let (key, index) = i.file(View::All, &films.entries[1].id).unwrap();
        assert_eq!((key, index), (Key::new(1, "aa"), 0));
    }

    #[test]
    fn a_space_sees_its_own() {
        let i = Index::build(
            b"secret",
            vec![share(1, None), share(2, None)],
            vec![
                torrent(0, "aa", "A.mkv", &["A.mkv"]),
                torrent(1, "aa", "B.mkv", &["B.mkv"]),
            ],
        );
        let top = i.children(View::Space(2), ROOT, 0, 9).unwrap();
        assert_eq!(top.total, 1);
        let inside = i.children(View::Space(2), &top.entries[0].id, 0, 9);
        let file = &inside.unwrap().entries[0].id;
        assert!(i.file(View::Space(2), file).is_some());
        assert!(i.file(View::Space(1), file).is_none());
        assert!(i.get(View::Space(1), file).is_none());
        let found = i
            .search(View::Space(1), ROOT, &Criteria::any(), 0, 9)
            .unwrap();
        assert_eq!(titles(&found), ["Space", "A"]);
    }

    #[test]
    fn ids_say_nothing_and_stay() {
        let build = |secret: &[u8]| {
            let t = vec![torrent(0, "c0ffee", "A.mkv", &["A.mkv"])];
            let i = Index::build(secret, vec![share(1, Some("films"))], t);
            i.nodes[1].id.clone()
        };
        assert_eq!(build(b"one"), build(b"one"));
        assert_ne!(build(b"one"), build(b"two"));
        assert!(!build(b"one").contains("c0ffee"));
    }

    #[test]
    fn subtitles() {
        let show = [
            "Show/E1.mkv",
            "Show/E10.mkv",
            "Show/E1.en.srt",
            "Show/E10.srt",
            "Show/Subs/E1/2_German.srt",
        ];
        let i = Index::build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "aa", "Show", &show),
                torrent(0, "bb", "Film", &["Film/film.mkv", "Film/Subs/English.srt"]),
            ],
        );
        let top = all(&i, &all(&i, ROOT).entries[0].id);
        assert_eq!(titles(&top), ["Show", "Film"]);
        assert_eq!(top.entries[1].subtitles.len(), 1);
        let show = all(&i, &top.entries[0].id);
        assert_eq!(titles(&show), ["E1", "E10"]);
        let of = |n: usize| {
            let file = |s: &MediaSubtitle| i.file(View::All, &s.id).unwrap().1;
            show.entries[n]
                .subtitles
                .iter()
                .map(file)
                .collect::<Vec<_>>()
        };
        assert_eq!((of(0), of(1)), (vec![2, 4], vec![3]));
    }

    #[test]
    fn search() {
        let i = Index::build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "aa", "Alps", &["Alps/1.jpg", "Alps/2.jpg"]),
                torrent(0, "bb", "Alps.mkv", &["Alps.mkv"]),
            ],
        );
        let find = |criteria: &str, from| {
            let c = Criteria::parse(criteria).unwrap();
            i.search(View::All, ROOT, &c, from, 1).unwrap()
        };
        let photos = r#"upnp:class derivedfrom "object.item.imageItem""#;
        assert_eq!(titles(&find(photos, 1)), ["2"]);
        assert_eq!(find(photos, 0).total, 2);
        let named = r#"dc:title contains "alps" and upnp:class derivedfrom "object.item""#;
        assert_eq!(find(named, 0).entries[0].kind, MediaKind::Video);
    }

    #[test]
    fn a_change_shows() {
        let of = |name| {
            let t = vec![torrent(0, "aa", name, &["x.mkv"])];
            Index::build(b"s", vec![share(1, None)], t).fingerprint()
        };
        assert_eq!(of("A"), of("A"));
        assert_ne!(of("A"), of("B"));
    }
}
