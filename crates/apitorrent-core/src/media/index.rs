//! The shared media as folders and files, built from the torrents that are shared.
//!
//! What gets an id here is what others can see. An id is made with a secret of this server, so
//! it says nothing about its torrent, and stays the same as long as the file is shared.
//!
//! Films are there twice: in the folder of their share, and sorted in the [`library`].

mod copies;
mod library;
mod names;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use apitorrent_dlna::criteria::{Candidate, plain};
use apitorrent_dlna::{Criteria, Kind, media_type};
use apitorrent_types::media::{MediaCover, MediaEntry, MediaKind, MediaPage, MediaSubtitle};
use apitorrent_types::spaces::SpaceId;
use aws_lc_rs::hmac;

use super::covers::titles::{Subject, Titles, Wanted, wanted};
use super::covers::{Local, MAX_PICTURE, Picture};
use apitorrent_media::ROOT;

use crate::Key;
use apitorrent_media::natural::{Chunk, natural};
use library::Video;
pub(super) use names::parse;
use names::readable;

/// In the ids of folders between a share and what is in it.
const BETWEEN: &str = ".b";
/// What a folder's cover is called, the likeliest first.
const COVERS: &[&str] = &["poster", "cover", "folder", "front"];
/// The most subtitle files one film is given: a player shows them all in a menu.
const MOST_SUBTITLES: usize = 8;

/// A share, as its folder is shown.
#[derive(Debug, Clone)]
pub(super) struct ShareIn {
    pub space: SpaceId,
    pub what: Shared,
    pub title: String,
    /// What its space is called.
    pub space_name: String,
}

/// What a share shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shared {
    /// A space's torrents: all, or those with a label.
    Torrents(Option<String>),
    /// A folder on disk, by its path.
    Folder(String),
}

/// Where a shared file is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place {
    /// In a torrent, by its number there.
    Torrent(Key, usize),
    Disk(PathBuf),
}

/// A torrent in a share, with the files of it that can be had. Or files on disk that belong
/// together as a torrent's do.
#[derive(Debug, Clone)]
pub(super) struct TorrentIn {
    /// Its share's place in the list.
    pub share: usize,
    /// The folders it is in, below the share's.
    pub within: Vec<String>,
    /// What tells it from the others in its space.
    pub id: String,
    pub name: String,
    pub added_at: i64,
    pub files: Vec<FileIn>,
}

#[derive(Debug, Clone)]
pub(super) struct FileIn {
    pub place: Place,
    /// What tells it from the torrent's others. On disk it names the path, so the id has only a
    /// hash of it.
    pub number: String,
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
    /// What it is called where its folders don't show: an episode with its show.
    full: Option<String>,
    /// Another name it is found by.
    alias: Option<String>,
    /// What to look for a cover of.
    about: Option<Subject>,
    /// The cover next to it.
    picture: Option<Arc<Local>>,
    /// The space of its share.
    space: SpaceId,
    what: What,
}

#[derive(Debug)]
enum What {
    Folder {
        children: Vec<usize>,
    },
    /// Another way to what is in the library, with what each is called here.
    View {
        children: Vec<(usize, String)>,
    },
    File(File),
}

#[derive(Debug, Clone)]
struct File {
    place: Place,
    /// Its torrent, and what tells it from the others there.
    torrent: String,
    number: String,
    kind: Kind,
    ending: String,
    /// What it is called where it is, without its folders.
    name: String,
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
    /// The folders at the top: the library's, then the shares'.
    top: Vec<usize>,
    /// The shares' films that the library has too.
    twins: HashSet<usize>,
    /// What is known of the films and shows.
    titles: Arc<RwLock<Titles>>,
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
    place: Place,
    number: String,
    folders: Vec<String>,
    name: String,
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
    /// `titles` says too which films are the same under another name.
    pub(super) fn build(
        secret: &[u8],
        shares: Vec<ShareIn>,
        torrents: Vec<TorrentIn>,
        titles: Arc<RwLock<Titles>>,
    ) -> Self {
        let mut b = Builder {
            secret: hmac::Key::new(hmac::HMAC_SHA256, secret),
            index: Self {
                titles,
                ..Self::default()
            },
            videos: Vec::new(),
        };
        let mut children = vec![Vec::new(); shares.len()];
        let spaces: BTreeMap<SpaceId, String> = shares
            .iter()
            .map(|s| (s.space, s.space_name.clone()))
            .collect();
        let mut folders = Vec::with_capacity(shares.len());
        for s in shares {
            let id = match &s.what {
                Shared::Torrents(None) => format!("share {}", s.space),
                Shared::Torrents(Some(label)) => format!("share {}/{label}", s.space),
                Shared::Folder(path) => format!("folder {} {path}", s.space),
            };
            let id = b.hash(&id, 4);
            let at = b.add(Node {
                id,
                parent: None,
                title: s.title,
                full: None,
                alias: None,
                about: None,
                picture: None,
                space: s.space,
                what: What::Folder {
                    children: Vec::new(),
                },
            });
            folders.push(at);
        }
        // The folders between a share and what is in it, with their contents.
        let mut between: BTreeMap<(usize, Vec<String>), (usize, Vec<usize>)> = BTreeMap::new();
        for t in torrents {
            let share = t.share;
            let mut at = folders[share];
            for n in 1..=t.within.len() {
                let path = (share, t.within[..n].to_vec());
                if let Some((there, _)) = between.get(&path) {
                    at = *there;
                    continue;
                }
                let new = b.between(folders[share], at, &t.within[..n]);
                match between.get_mut(&(share, t.within[..n - 1].to_vec())) {
                    Some((_, siblings)) => siblings.push(new),
                    None => children[share].push(new),
                }
                between.insert(path, (new, Vec::new()));
                at = new;
            }
            let within = (share, t.within.clone());
            let node = b.torrent(at, t);
            match between.get_mut(&within) {
                Some((_, siblings)) => siblings.extend(node),
                None => children[share].extend(node),
            }
        }
        for (at, children) in between.into_values() {
            b.fill_share(at, children);
        }
        for (share, children) in children.into_iter().enumerate() {
            b.fill_share(folders[share], children);
        }
        b.pictures(&folders);
        let mut videos: BTreeMap<SpaceId, Vec<Video>> = BTreeMap::new();
        for v in std::mem::take(&mut b.videos) {
            let space = b.index.nodes[v.node].space;
            videos.entry(space).or_default().push(v);
        }
        let mut library = Vec::new();
        for (space, videos) in videos {
            let of = if spaces.len() > 1 {
                format!(" ({})", spaces[&space])
            } else {
                String::new()
            };
            library.push(b.library(space, &of, videos));
        }
        // All films, then all shows, and so on.
        let all = (0..library::FOLDERS).flat_map(|n| library.iter().filter_map(move |l| l[n]));
        b.index.top = all.chain(folders).collect();
        b.index
    }

    /// Changes whenever something is there that wasn't, or is gone, or is called otherwise.
    pub(super) fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        for n in &self.nodes {
            (&n.id, &n.title, &n.full).hash(&mut h);
            if let What::File(f) = &n.what {
                (&f.name, f.subtitles.len()).hash(&mut h);
            }
        }
        h.finish()
    }

    /// The films and shows to look for covers of.
    pub(super) fn wanted(&self) -> Vec<Wanted> {
        wanted(self.nodes.iter().filter_map(|n| n.about.as_ref()))
    }

    /// The nearest picture: an episode's own still, then what is next to the file, and then the
    /// poster of its season or show.
    fn picture(&self, n: &Node) -> Option<Picture> {
        let titles = self.titles.read().unwrap_or_else(PoisonError::into_inner);
        let about = n.about.as_ref();
        let still = about.and_then(|s| titles.still(s)).map(Picture::Tmdb);
        still
            .or_else(|| n.picture.clone().map(Picture::Local))
            .or_else(|| titles.poster(about?).map(Picture::Tmdb))
    }

    pub(super) fn picture_of(&self, view: View, id: &str) -> Option<Picture> {
        self.picture(self.node(view, id)?)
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

    /// Where a file is.
    pub(super) fn file(&self, view: View, id: &str) -> Option<Place> {
        match &self.node(view, id)?.what {
            What::File(f) => Some(f.place.clone()),
            What::Folder { .. } | What::View { .. } => None,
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
        if let Some(What::View { children }) = self.node(view, id).map(|n| &n.what) {
            let entry = |(at, title): &(usize, String)| MediaEntry {
                parent: Some(id.to_owned()),
                title: title.clone(),
                ..self.entry(&self.nodes[*at])
            };
            return Some(MediaPage {
                total: count(children.len()),
                entries: children.iter().skip(from).take(most).map(entry).collect(),
            });
        }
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
            let top = self.top.iter().copied();
            return Some(top.filter(|&at| view.shows(&self.nodes[at])).collect());
        }
        match &self.node(view, id)?.what {
            What::Folder { children } => Some(children.clone()),
            What::View { children } => Some(children.iter().map(|(at, _)| *at).collect()),
            What::File(_) => None,
        }
    }

    /// What fits, anywhere in a folder; `None` when there is no such folder. From the top, a film
    /// that the library has too is found once.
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
            if id == ROOT && self.twins.contains(&at) {
                continue;
            }
            let n = &self.nodes[at];
            let class = match &n.what {
                What::Folder { children } => {
                    left.extend(children.iter().rev());
                    apitorrent_dlna::didl::FOLDER
                }
                // What is there is found where it belongs.
                What::View { .. } if id == ROOT => continue,
                What::View { children } => {
                    left.extend(children.iter().rev().map(|(at, _)| at));
                    apitorrent_dlna::didl::FOLDER
                }
                What::File(f) => f.kind.class(),
            };
            let fits = criteria.matches(Candidate {
                id: &n.id,
                parent: n.parent.map_or(ROOT, |at| &self.nodes[at].id),
                title: &n.title,
                others: [n.full.as_deref(), n.alias.as_deref()],
                class,
            });
            if fits {
                if found.total as usize >= from && found.entries.len() < most {
                    let mut e = self.entry(n);
                    if let Some(full) = &n.full {
                        e.title.clone_from(full);
                    }
                    found.entries.push(e);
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
            name: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
            cover: self.picture(n).map(|p| match p {
                Picture::Local(p) => MediaCover {
                    name: p.name.clone(),
                    small: false,
                },
                Picture::Tmdb(p) => MediaCover {
                    name: p.name,
                    small: true,
                },
            }),
        };
        match &n.what {
            What::Folder { children } => e.entries = Some(count(children.len())),
            What::View { children } => e.entries = Some(count(children.len())),
            What::File(f) => {
                e.kind = match f.kind {
                    Kind::Video => MediaKind::Video,
                    Kind::Audio => MediaKind::Audio,
                    Kind::Image => MediaKind::Image,
                    Kind::Subtitle => MediaKind::Subtitle,
                };
                e.ending = Some(f.ending.clone());
                e.name = Some(f.name.clone());
                e.size = Some(f.size);
                e.added_at = Some(f.added_at);
                let subtitle = |&at: &usize| match &self.nodes[at].what {
                    What::File(s) => Some(MediaSubtitle {
                        id: self.nodes[at].id.clone(),
                        ending: s.ending.clone(),
                        name: Some(s.name.clone()),
                    }),
                    What::Folder { .. } | What::View { .. } => None,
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

/// How a title is sorted, whether it has spaces, dots, or dashes in it.
fn natural_title(title: &str) -> Vec<Chunk> {
    natural(&plain(title))
}

struct Builder {
    secret: hmac::Key,
    index: Index,
    /// The films in the shares.
    videos: Vec<Video>,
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

    /// The same for a share. Whether a torrent is a folder or a file says nothing there, so all
    /// are sorted together: a season next to a single episode.
    fn fill_share(&mut self, at: usize, mut children: Vec<usize>) {
        children.sort_by_cached_key(|&at| natural_title(&self.index.nodes[at].title));
        if let What::Folder { children: c } = &mut self.index.nodes[at].what {
            *c = children;
        }
    }

    /// Find the pictures that are next to films and songs. `shares`: the shares' own folders. They
    /// hold what doesn't belong together, so a picture there is of nothing.
    fn pictures(&mut self, shares: &[usize]) {
        for at in 0..self.index.nodes.len() {
            let What::Folder { children } = &self.index.nodes[at].what else {
                continue;
            };
            if shares.contains(&at) {
                continue;
            }
            let images: Vec<(String, usize)> = children
                .iter()
                .filter_map(|&c| {
                    let n = &self.index.nodes[c];
                    let What::File(f) = &n.what else { return None };
                    let shown = matches!(&*f.ending, "jpg" | "jpeg" | "png");
                    (shown && f.size <= MAX_PICTURE).then(|| (n.title.to_lowercase(), c))
                })
                .collect();
            let named = |name: &str| images.iter().find(|(n, _)| n == name).map(|(_, at)| *at);
            let own = COVERS.iter().find_map(|name| named(name));
            // A disc of an album has that of the album.
            let own = own.map(|c| self.local(c)).or_else(|| {
                let n = &self.index.nodes[at];
                let above = n.parent.filter(|_| !n.id.contains(BETWEEN))?;
                let of = &self.index.nodes[above];
                of.picture.clone().filter(|_| !of.id.contains(BETWEEN))
            });
            for c in children.clone() {
                let n = &self.index.nodes[c];
                if !matches!(&n.what, What::File(f) if matches!(f.kind, Kind::Video | Kind::Audio))
                {
                    continue;
                }
                let title = n.title.to_lowercase();
                let its = ["-poster", "-thumb"]
                    .iter()
                    .find_map(|end| named(&format!("{title}{end}")));
                self.index.nodes[c].picture = its.map(|p| self.local(p)).or_else(|| own.clone());
            }
            self.index.nodes[at].picture = own;
        }
    }

    fn local(&self, image: usize) -> Arc<Local> {
        let What::File(f) = &self.index.nodes[image].what else {
            unreachable!("a picture is a file");
        };
        let of = format!("cover {} {} {} {}", f.torrent, f.number, f.size, f.added_at);
        let ending = if f.ending == "png" { "png" } else { "jpg" };
        Arc::new(Local {
            place: f.place.clone(),
            name: format!("{}.{ending}", self.hash(&of, 12)),
        })
    }

    /// Add a folder that is between a share and what is in it.
    fn between(&mut self, share: usize, parent: usize, path: &[String]) -> usize {
        let of = &self.index.nodes[share];
        let hash = self.hash(&format!("between {}", path.join("/")), 8);
        let node = Node {
            id: format!("{}{BETWEEN}{hash}", of.id),
            parent: Some(parent),
            title: path.last().map_or_else(String::new, |n| readable(n)),
            full: None,
            alias: None,
            about: None,
            picture: None,
            space: of.space,
            what: What::Folder {
                children: Vec::new(),
            },
        };
        self.add(node)
    }

    /// Add a torrent to a share, or to a folder in it: as a file when it has one, else as a folder. `None` when there
    /// is nothing to play in it.
    fn torrent(&mut self, share: usize, t: TorrentIn) -> Option<usize> {
        let mut media: Vec<Media> = Vec::new();
        for mut f in t.files {
            let Some(name) = f.path.pop() else {
                continue;
            };
            if let Some((stem, ending, kind)) = media_name(&name) {
                let number = match &f.place {
                    Place::Torrent(..) => f.number,
                    Place::Disk(_) => self.hash(&format!("file {}", f.number), 8),
                };
                media.push(Media {
                    place: f.place,
                    number,
                    folders: f.path,
                    stem: stem.to_owned(),
                    name: name.clone(),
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
        let hash = self.hash(&format!("torrent {}", t.id), 16);
        let mut one = One {
            id: format!("{}.{hash}", of.id),
            name: t.name.clone(),
            space: of.space,
            torrent: t.id,
            added_at: t.added_at,
            only_film: media.iter().filter(|m| m.kind == Kind::Video).count() == 1,
            subtitles: subtitles.into_iter().map(|m| (m, None)).collect(),
        };
        if let [m] = &media[..] {
            let title = media_name(&t.name).map_or(&*t.name, |(stem, ..)| stem);
            return Some(self.file(&mut one, share, m, readable(title)));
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
        Some(self.folder(&mut one, share, (id, readable(&t.name)), "", &tree))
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
            full: None,
            alias: None,
            about: None,
            picture: None,
            space: one.space,
            what: What::Folder {
                children: Vec::new(),
            },
        });
        let mut children = Vec::new();
        for (name, inner) in &tree.folders {
            let path = format!("{path}/{name}");
            let id = format!("{}.d{}", one.id, self.hash(&format!("folder {path}"), 8));
            children.push(self.folder(one, at, (id, readable(name)), &path, inner));
        }
        for m in &tree.files {
            children.push(self.file(one, at, m, readable(&m.stem)));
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
        let node = self.add(one.node(parent, m, title, subtitles));
        if m.kind == Kind::Video {
            self.videos.push(Video {
                node,
                torrent: one.name.clone(),
                folders: m.folders.clone(),
                stem: m.stem.clone(),
            });
        }
        node
    }
}

/// The torrent that is being added.
struct One {
    id: String,
    name: String,
    space: SpaceId,
    torrent: String,
    added_at: i64,
    only_film: bool,
    /// With the node each has, once a film uses it.
    subtitles: Vec<(Media, Option<usize>)>,
}

impl One {
    fn node(&self, parent: usize, m: &Media, title: String, subtitles: Vec<usize>) -> Node {
        Node {
            id: format!("{}.f{}", self.id, m.number),
            parent: Some(parent),
            title,
            full: None,
            alias: None,
            about: None,
            picture: None,
            space: self.space,
            what: What::File(File {
                place: m.place.clone(),
                torrent: self.torrent.clone(),
                number: m.number.clone(),
                kind: m.kind,
                ending: m.ending.clone(),
                name: m.name.clone(),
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
    use crate::media::covers::titles::Part;

    fn build(secret: &[u8], shares: Vec<ShareIn>, torrents: Vec<TorrentIn>) -> Index {
        Index::build(secret, shares, torrents, Arc::default())
    }

    fn torrent(share: usize, id: &str, name: &str, files: &[&str]) -> TorrentIn {
        TorrentIn {
            share,
            within: Vec::new(),
            id: id.to_owned(),
            name: name.to_owned(),
            added_at: 5,
            files: files
                .iter()
                .enumerate()
                .map(|(index, p)| FileIn {
                    place: Place::Torrent(Key::new(1, id), index),
                    number: index.to_string(),
                    path: p.split('/').map(str::to_owned).collect(),
                    length: 100,
                })
                .collect(),
        }
    }

    /// With files of this many GB each.
    fn large(gb: u64, mut t: TorrentIn) -> TorrentIn {
        for f in &mut t.files {
            f.length = gb * 1_000_000_000;
        }
        t
    }

    fn share(space: SpaceId, label: Option<&str>) -> ShareIn {
        ShareIn {
            space,
            what: Shared::Torrents(label.map(str::to_owned)),
            title: label.unwrap_or("Space").to_owned(),
            space_name: format!("Space {space}"),
        }
    }

    /// The number of a file in its torrent.
    fn number(i: &Index, id: &str) -> usize {
        match i.file(View::All, id).unwrap() {
            Place::Torrent(_, n) => n,
            Place::Disk(p) => panic!("{p:?} is in no torrent"),
        }
    }

    fn titles(p: &MediaPage) -> Vec<&str> {
        p.entries.iter().map(|e| e.title.as_str()).collect()
    }

    /// The same with simple spaces.
    fn copies(p: &MediaPage) -> Vec<String> {
        let titles = titles(p).into_iter();
        titles.map(|t| t.replace('\u{a0}', " ")).collect()
    }

    fn all(i: &Index, id: &str) -> MediaPage {
        i.children(View::All, id, 0, 100).unwrap()
    }

    /// What is in the folder that these titles lead to.
    fn at(i: &Index, path: &[&str]) -> MediaPage {
        path.iter().fold(all(i, ROOT), |p, title| {
            let folder = p.entries.iter().find(|e| e.title == *title);
            all(i, &folder.unwrap_or_else(|| panic!("{title}: {p:?}")).id)
        })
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
        let i = build(
            b"secret",
            vec![share(1, Some("films")), share(2, None)],
            vec![
                torrent(0, "aa", "Alps.2020.mkv", &["Alps.2020.mkv"]),
                torrent(0, "bb", "Album", &album),
                torrent(0, "cc", "Program", &["Program/setup.exe"]),
            ],
        );
        let top = all(&i, ROOT);
        let sorted = ["Movies", "Movies by Year", "Recently Added"];
        let sorted = sorted.map(|name| format!("{name} (Space 1)"));
        assert_eq!(titles(&top)[..3], sorted);
        assert_eq!(titles(&top)[3..], ["films", "Space"]);
        assert_eq!(top.entries[4].entries, Some(0));
        let films = all(&i, &top.entries[3].id);
        assert_eq!(titles(&films), ["Album", "Alps 2020"]);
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
        let file = i.file(View::All, &films.entries[1].id).unwrap();
        assert_eq!(file, Place::Torrent(Key::new(1, "aa"), 0));
    }

    #[test]
    fn a_space_sees_its_own() {
        let i = build(
            b"secret",
            vec![share(1, None), share(2, None)],
            vec![
                torrent(0, "aa", "A.mkv", &["A.mkv"]),
                torrent(1, "aa", "B.mkv", &["B.mkv"]),
            ],
        );
        let top = i.children(View::Space(2), ROOT, 0, 9).unwrap();
        assert_eq!(
            titles(&top),
            ["Movies (Space 2)", "Recently Added (Space 2)", "Space"]
        );
        for e in &top.entries {
            assert!(i.children(View::Space(1), &e.id, 0, 9).is_none());
        }
        let inside = i.children(View::Space(2), &top.entries[2].id, 0, 9);
        let file = &inside.unwrap().entries[0].id;
        assert!(i.file(View::Space(2), file).is_some());
        assert!(i.file(View::Space(1), file).is_none());
        assert!(i.get(View::Space(1), file).is_none());
        let found = i
            .search(View::Space(1), ROOT, &Criteria::any(), 0, 9)
            .unwrap();
        assert_eq!(titles(&found), ["Movies (Space 1)", "A", "Space"]);
    }

    #[test]
    fn ids_say_nothing_and_stay() {
        let build = |secret: &[u8]| {
            let t = vec![torrent(0, "c0ffee", "A.mkv", &["A.mkv"])];
            let i = build(secret, vec![share(1, Some("films"))], t);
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
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "aa", "Show", &show),
                torrent(0, "bb", "Film", &["Film/film.mkv", "Film/Subs/English.srt"]),
            ],
        );
        let top = at(&i, &["Space"]);
        assert_eq!(titles(&top), ["Film", "Show"]);
        assert_eq!(top.entries[0].subtitles.len(), 1);
        assert_eq!(at(&i, &["Movies"]).entries[0].subtitles.len(), 1);
        let show = all(&i, &top.entries[1].id);
        assert_eq!(titles(&show), ["E1", "E10"]);
        let of = |n: usize| {
            let file = |s: &MediaSubtitle| number(&i, &s.id);
            show.entries[n]
                .subtitles
                .iter()
                .map(file)
                .collect::<Vec<_>>()
        };
        assert_eq!((of(0), of(1)), (vec![2, 4], vec![3]));
        let names = |e: &MediaEntry| {
            let all = e.subtitles.iter().map(|s| s.name.clone().unwrap());
            (e.name.clone().unwrap(), all.collect::<Vec<_>>())
        };
        assert_eq!(
            names(&show.entries[0]),
            (
                "E1.mkv".to_owned(),
                vec!["E1.en.srt".to_owned(), "2_German.srt".to_owned()]
            )
        );
        // The library's own entry of a film has them too.
        let film = &at(&i, &["Movies"]).entries[0];
        assert_eq!(
            names(film),
            ("film.mkv".to_owned(), vec!["English.srt".to_owned()])
        );
        assert_eq!(top.entries[1].name, None, "a folder");
    }

    #[test]
    fn search() {
        let i = build(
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
    fn library() {
        let season = [
            "A/The.Alps.S01E10.Down.1080p.WEB-DL.mkv",
            "A/The.Alps.S01E02.Up.1080p.WEB-DL.mkv",
            "A/Bloopers.mkv",
        ];
        let sea = [
            "Sea/Sea.One.2001.mkv",
            "Sea/Sea.Two.2003.mkv",
            "Sea/x.mkv",
            "Sea/y.mkv",
        ];
        let cliff = ["Cliff/Season 3/E5.mkv", "Cliff/Season 3/E10.mkv"];
        let films: [(&str, &str, &[&str]); 12] = [
            ("a", "The.Alps.S01.1080p", &season),
            ("b", "The Alps (2022) S02E01 (2160p WEB-DL)", &["x.mkv"]),
            ("c", "the.alps.S01E02.Up.2160p.WEB-DL", &["x.mkv"]),
            ("d", "Lake.2020.1080p.WEB-DL", &["lk.mkv"]),
            ("e", "Lake 2020 2160p BluRay", &["lk.mkv"]),
            ("f", "Sea", &sea),
            ("g", "Alps.S00E01.mkv", &["Alps.S00E01.mkv"]),
            ("h", "River.2005.S01E01", &["r.mkv"]),
            ("i", "River.1963.S01E01", &["r.mkv"]),
            ("j", "Song", &["song.mp3"]),
            ("k", "Cliff", &cliff),
            ("l", "Cliff.E02.Up.1080p", &["Cliff.E02.Up.1080p.mkv"]),
        ];
        let torrents = |share| {
            let all = films.iter().zip(1..);
            all.map(move |((id, n, f), gb)| large(gb, torrent(share, id, n, f)))
        };
        // One torrent in two shares is in the library once.
        let i = build(
            b"secret",
            vec![share(1, None), share(1, Some("films"))],
            torrents(0).chain(torrents(1)).collect(),
        );
        assert_eq!(
            titles(&all(&i, ROOT)),
            [
                "Movies",
                "Movies by Year",
                "Shows",
                "Recently Added",
                "Space",
                "films"
            ]
        );
        assert_eq!(
            titles(&at(&i, &["Movies"])),
            [
                "Lake (2020)",
                "Sea (extras)",
                "Sea One (2001)",
                "Sea Two (2003)",
            ]
        );
        assert_eq!(
            copies(&at(&i, &["Movies", "Lake (2020)"])),
            ["4K · Blu-ray · 5 GB", "1080p · WEB · 4 GB"]
        );
        assert_eq!(titles(&at(&i, &["Movies", "Sea (extras)"])), ["x", "y"]);
        assert_eq!(
            titles(&at(&i, &["Shows"])),
            ["Alps", "Cliff", "River (1963)", "River (2005)", "The Alps"]
        );
        // One season is no choice.
        assert_eq!(titles(&at(&i, &["Shows", "Alps"])), ["S00E01"]);
        assert_eq!(
            titles(&at(&i, &["Shows", "The Alps"])),
            ["Season 1", "Season 2"]
        );
        let cliff = |season| at(&i, &["Shows", "Cliff", season]);
        assert_eq!(titles(&cliff("Season 1")), ["S01E02 Up"]);
        assert_eq!(titles(&cliff("Season 3")), ["S03E05", "S03E10"]);
        let season = at(&i, &["Shows", "The Alps", "Season 1"]);
        assert_eq!(titles(&season), ["S01E02 Up", "S01E10 Down", "Bloopers"]);
        assert_eq!(
            copies(&all(&i, &season.entries[0].id)),
            ["4K · WEB · 3 GB", "1080p · WEB · 1 GB"]
        );
        let file = i.file(View::All, &season.entries[1].id).unwrap();
        assert_eq!(file, Place::Torrent(Key::new(1, "a"), 0));
        // The share still has all of it, with a season next to its episodes.
        let flat = titles(&at(&i, &["Space"])).join("|");
        let together = "The Alps S01 1080p|the alps S01E02 Up 2160p WEB-DL";
        assert!(flat.contains(together), "{flat}");
        assert_eq!(i.ids.len(), i.nodes.len());

        let find = |text: &str| {
            let c =
                format!(r#"upnp:class derivedfrom "object.item" and dc:title contains "{text}""#);
            let c = Criteria::parse(&c).unwrap();
            i.search(View::All, ROOT, &c, 0, 99).unwrap()
        };
        // Once, and it says of what it is an episode.
        for text in ["the alps s01e10", "The.Alps.S01E10", "s01e10 down 1080p"] {
            assert_eq!(titles(&find(text)), ["The Alps S01E10 Down"], "{text}");
        }
        assert_eq!(titles(&find("sea one")), ["Sea One (2001)"]);
        assert_eq!(find("song").total, 2);
    }

    #[test]
    fn the_same_file_is_listed_once() {
        let mut other = torrent(0, "d", "Lake.2020.1080p.WEB-DL", &["l.mkv"]);
        other.files[0].length += 1;
        let episode = ["The.Alps.S01E02.1080p.mkv"];
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "a", "Lake.2020.1080p.WEB-DL", &["lake.mkv"]),
                torrent(0, "b", "Lake 2020 1080p WEB-DL", &["lk.mkv"]),
                large(5, torrent(0, "c", "Lake.2020.2160p.WEB-DL", &["lake.mkv"])),
                torrent(0, "e", "The.Alps.S01.1080p", &episode),
                torrent(0, "f", "The.Alps.S01E02.1080p", &episode),
            ],
        );
        assert_eq!(titles(&at(&i, &["Movies"])), ["Lake (2020)"]);
        assert_eq!(
            copies(&at(&i, &["Movies", "Lake (2020)"])),
            ["4K · WEB · 5 GB", "1080p · WEB · 100 B"]
        );
        let season = at(&i, &["Shows", "The Alps"]);
        assert_eq!(titles(&season), ["S01E02"]);
        assert_eq!(at(&i, &["Space"]).total, 5, "the share has all");
        let c = r#"dc:title contains "1080p" and upnp:class derivedfrom "object.item""#;
        let found = i.search(View::All, ROOT, &Criteria::parse(c).unwrap(), 0, 9);
        assert_eq!(found.unwrap().total, 2);

        // Of another size it is another one.
        let two = vec![
            torrent(0, "a", "Lake.2020.1080p.WEB-DL", &["lake.mkv"]),
            other,
        ];
        let i = build(b"secret", vec![share(1, None)], two);
        assert_eq!(at(&i, &["Movies", "Lake (2020)"]).total, 2);
    }

    #[test]
    fn copies_of_a_film_are_together() {
        let parts = ["L/cd1.mkv", "L/cd2.mkv"];
        let disc = ["BDMV/STREAM/00488.m2ts", "BDMV/STREAM/00480.m2ts"];
        let both = ["B/Bay.1982.Final.Cut.1080p.mkv", "B/Bay.1982.1080p.mkv"];
        let torrents = || {
            vec![
                large(
                    4,
                    torrent(0, "a", "Lake.2020.1080p.WEB-DL.H.264-A", &["a.mkv"]),
                ),
                large(
                    9,
                    torrent(0, "b", "Lake.2020.1080p.BluRay.x264-B", &["b.mkv"]),
                ),
                large(
                    8,
                    torrent(
                        0,
                        "c",
                        "Lake.2020.Extended.Cut.2160p.UHD.BluRay.DV",
                        &["c.mkv"],
                    ),
                ),
                large(1, torrent(0, "d", "Lake 2020 DVDRip", &parts)),
                large(
                    3,
                    torrent(0, "e", "Lake.Part.One.2021.2160p.WEB-DL", &["e.mkv"]),
                ),
                // The same words, but not the same file.
                large(
                    4,
                    torrent(0, "f", "Lake.2020.1080p.WEB-DL.H.265-F", &["f.mkv"]),
                ),
                torrent(0, "g", "Lake.2020.1080p.WEB-DL.H.265-G", &["g.mkv"]),
                // Made again, and others.
                large(5, torrent(0, "h", "Lake.1999.1080p", &["h.mkv"])),
                large(6, torrent(0, "i", "Sea.2020.BluRay.1080p", &disc)),
                large(7, torrent(0, "j", "Bay", &both)),
                large(2, torrent(0, "k", "Holiday", &["Holiday.mkv"])),
                // Not an edition, and nobody knows a film of that name.
                large(
                    1,
                    torrent(0, "m", "Peak.2005.The.Lost.Valley.1080p", &["m.mkv"]),
                ),
                large(
                    2,
                    torrent(0, "n", "Peak.2005.The.Way.Down.1080p", &["n.mkv"]),
                ),
                large(3, torrent(0, "l", "holiday", &["holiday.mkv"])),
            ]
        };
        let mut torrents = torrents();
        torrents[5].files[0].length += 1;
        torrents[6].files[0].length = 4_000_000_001;
        torrents[9].files[1].length += 1;
        let known = Titles::numbered(&[
            ("film 2020 lake", 1),
            ("film 2021 lake part one", 1),
            // TMDB can't mean this one.
            ("film 1999 lake", 1),
        ]);
        let known = Arc::new(RwLock::new(known));
        let i = Index::build(b"secret", vec![share(1, None)], torrents, known);
        assert_eq!(
            titles(&at(&i, &["Movies"])),
            [
                "Bay (1982)",
                "Holiday",
                "holiday",
                "Lake (1999)",
                "Lake (2020)",
                "Peak (2005) The Lost Valley",
                "Peak (2005) The Way Down",
                "Sea (2020)",
            ]
        );
        let lake = at(&i, &["Movies", "Lake (2020)"]);
        assert_eq!(
            copies(&lake),
            [
                "Extended Cut · 4K · Dolby Vision · Blu-ray · 8 GB",
                "4K · WEB · 3 GB",
                "1080p · Blu-ray · 9 GB",
                "1080p · WEB · 4 GB · H.265-F",
                "1080p · WEB · 4 GB · H.264-A",
                "DVD · 2 videos · 2 GB",
            ]
        );
        assert_eq!(titles(&all(&i, &lake.entries[5].id)), ["cd1", "cd2"]);
        assert_eq!(
            copies(&at(&i, &["Movies", "Bay (1982)"])),
            ["1080p · 7 GB", "Final Cut · 1080p · 7 GB"]
        );
        // The streams of a disc.
        assert_eq!(
            copies(&at(&i, &["Movies", "Sea (2020)"])),
            ["Video 1 · 6 GB", "Video 2 · 6 GB"]
        );
        assert_eq!(i.ids.len(), i.nodes.len());

        // Each copy is found by the film's name and by its own.
        let find = |text: &str| {
            let c = format!(
                r#"upnp:class derivedfrom "object.item.videoItem" and dc:title contains "{text}""#
            );
            let c = Criteria::parse(&c).unwrap();
            copies(&i.search(View::All, ROOT, &c, 0, 99).unwrap())
        };
        assert_eq!(
            find("lake 2020 extended"),
            ["Lake (2020) Extended Cut · 4K · Dolby Vision · Blu-ray · 8 GB"]
        );
        assert_eq!(find("lake (2020)").len(), 5);
        // What is new is the film, wherever its last copy came from.
        let recent = at(&i, &["Recently Added"]);
        assert!(titles(&recent).contains(&"Lake (2020)"));
        let year = at(&i, &["Movies by Year", "2020"]);
        assert_eq!(titles(&year), ["Lake (2020)", "Sea (2020)"]);
    }

    #[test]
    fn copies_of_an_episode_are_together() {
        let twice = ["B/Alps.S01E05.Snow.mkv", "B/Alps.S01E05.Rain.mkv"];
        let i = Index::build(
            b"secret",
            vec![share(1, None)],
            vec![
                large(
                    1,
                    torrent(0, "a", "Alps.S01E01.Up.Part.2.1080p.WEB-DL", &["x.mkv"]),
                ),
                large(
                    2,
                    torrent(0, "b", "Alps S01E01 Up, Part II 720p HDTV", &["x.mkv"]),
                ),
                large(3, torrent(0, "c", "Alps.S01E01.2160p", &["x.mkv"])),
                // Numbered otherwise.
                large(1, torrent(0, "d", "Alps.S01E02.Down.1080p", &["x.mkv"])),
                large(2, torrent(0, "e", "Alps.S01E02.Sideways.1080p", &["x.mkv"])),
                large(1, torrent(0, "f", "Alps.S00E01.1080p", &["x.mkv"])),
                large(
                    2,
                    torrent(0, "g", "Alps.S00E01.The.Making.1080p", &["x.mkv"]),
                ),
                torrent(0, "h", "Alps.S01.Extras", &twice),
                // A show with another name on TMDB.
                large(
                    4,
                    torrent(0, "i", "High.Alps.S01E02.Down.2160p", &["x.mkv"]),
                ),
                large(4, torrent(0, "j", "High.Alps.S02E01.2160p", &["x.mkv"])),
            ],
            Arc::new(RwLock::new(Titles::numbered(&[
                ("show 0 alps", 1),
                ("show 0 high alps", 1),
            ]))),
        );
        assert_eq!(titles(&at(&i, &["Shows"])), ["Alps"]);
        assert_eq!(
            titles(&at(&i, &["Shows", "Alps"])),
            ["Season 1", "Season 2", "Specials"]
        );
        assert_eq!(
            titles(&at(&i, &["Shows", "Alps", "Season 1"])),
            [
                "S01E01 Up Part 2",
                "S01E02 Down",
                "S01E02 Sideways",
                "S01E05 Rain",
                "S01E05 Snow",
            ]
        );
        assert_eq!(
            copies(&at(&i, &["Shows", "Alps", "Season 1", "S01E01 Up Part 2"])),
            ["4K · 3 GB", "1080p · WEB · 1 GB", "720p · TV · 2 GB"]
        );
        assert_eq!(
            copies(&at(&i, &["Shows", "Alps", "Season 1", "S01E02 Down"])),
            ["4K · 4 GB", "1080p · 1 GB"]
        );
        assert_eq!(
            titles(&at(&i, &["Shows", "Alps", "Specials"])),
            ["S00E01", "S00E01 The Making"]
        );
        assert_eq!(i.ids.len(), i.nodes.len());
        let c = r#"upnp:class derivedfrom "object.item" and dc:title contains "alps s01e01""#;
        let found = i.search(View::All, ROOT, &Criteria::parse(c).unwrap(), 0, 9);
        let found = copies(&found.unwrap());
        assert_eq!(found[0], "Alps S01E01 Up Part 2 4K · 3 GB");
        assert_eq!(found.len(), 3);
        // Covers are looked for under both names, so both stay known.
        assert_eq!(i.wanted().len(), 2);
    }

    #[test]
    fn releases_that_count_one_apart() {
        let one = [
            "A/Alps.S01E01-E02.Up.mkv",
            "A/Alps.S01E03.The.Lake.mkv",
            "A/Alps.S01E04.Down.Part.1.mkv",
            "A/Alps.S01E05.Down.Part.2.mkv",
        ];
        let other = [
            "B/Alps s01e01 Up x264-B.mkv",
            "B/Alps s01e02 Lake x264-B.mkv",
            "B/Alps s01e03 Down, Part I x264-B.mkv",
            "B/Alps s01e04 Down, Part II x264-B.mkv",
        ];
        // A title that every episode has says nothing.
        let talk = |id, name| large(3, torrent(0, id, name, &["x.mkv"]));
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                large(1, torrent(0, "a", "Alps.S01.DVD", &one)),
                large(2, torrent(0, "b", "Alps S01", &other)),
                talk("c", "Talk.S01E01.Live.1080p"),
                talk("d", "Talk.S01E02.Live.1080p"),
            ],
        );
        assert_eq!(
            titles(&at(&i, &["Shows", "Alps"])),
            [
                "S01E01 Up",
                "S01E02 Lake",
                "S01E03 Down, Part I",
                "S01E04 Down, Part II",
            ]
        );
        assert_eq!(
            copies(&at(&i, &["Shows", "Alps", "S01E02 Lake"])),
            ["x264-B · 2 GB", "DVD · 1 GB"]
        );
        let talk = at(&i, &["Shows", "Talk"]);
        assert_eq!(titles(&talk), ["S01E01 Live", "S01E02 Live"]);
    }

    #[test]
    fn extras_and_sequels_have_their_place() {
        let extra = "Alps s07extra01 - The End NTSC DVD x264-GRP.mkv";
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "a", "Lake.2.2016.1080p", &["a.mkv"]),
                torrent(0, "b", "Lake.2001.1080p", &["b.mkv"]),
                torrent(
                    0,
                    "c",
                    "ALPS Season 1-2-3-4-5-6-7 Complete x264-GRP",
                    &[
                        "Alps s07e01 Up x264-GRP.mkv",
                        extra,
                        "Alps s01e01 x264-GRP.mkv",
                    ],
                ),
                torrent(
                    0,
                    "d",
                    "The War 1080p Remux",
                    &["The War E1 1080p Remux.mkv", "The War E2  1080p Remux.mkv"],
                ),
                torrent(
                    0,
                    "e",
                    "Green.2022.2160p.BluRay",
                    &["E01. Trees.mkv", "E02. Water.mkv"],
                ),
                large(
                    1,
                    torrent(0, "f", "Green.S01.1080p", &["Green.S01E01.Trees.1080p.mkv"]),
                ),
            ],
        );
        assert_eq!(
            titles(&at(&i, &["Movies"])),
            ["Lake (2001)", "Lake 2 (2016)"]
        );
        assert_eq!(titles(&at(&i, &["Shows"])), ["ALPS", "Green", "The War"]);
        let of = |path: &[&str]| titles(&at(&i, &[&["Shows"], path].concat())).join("|");
        assert_eq!(of(&["ALPS", "Season 1"]), "S01E01");
        assert_eq!(of(&["ALPS", "Season 7"]), "S07E01 Up|The End");
        assert_eq!(of(&["The War"]), "S01E01|S01E02");
        assert_eq!(of(&["Green"]), "S01E01 Trees|S01E02 Water");
    }

    #[test]
    fn what_is_new_and_what_is_of_a_year() {
        let new = |id, name, files: &[&str], day: i64| TorrentIn {
            added_at: day * 86_400_000,
            ..torrent(0, id, name, files)
        };
        let both = ["Alps.S01E01.mkv", "Alps.S01E02.mkv"];
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                new("a", "Lake.2020.1080p", &["l.mkv"], 1),
                new("b", "Sea.2021.1080p", &["s.mkv"], 9),
                new("c", "Bay.2020.1080p", &["b.mkv"], 3),
                new("d", "Holiday", &["Holiday.mkv"], 2),
                new("e", "Alps.S01", &both, 5),
                new("f", "Cliff.S02E01", &["c.mkv"], 4),
                new("g", "Cliff.S02E02.Up", &["c.mkv"], 8),
            ],
        );
        let recent = at(&i, &["Recently Added"]);
        assert_eq!(
            titles(&recent),
            [
                "Sea (2021)",
                "Cliff S02E02 Up",
                "Alps Season 1",
                "Bay (2020)",
                "Holiday",
                "Lake (2020)",
            ]
        );
        // They are what the library has, not others like it.
        let films = at(&i, &["Movies"]);
        assert_eq!(recent.entries[0].id, films.entries[3].id);
        let top = i.children(View::All, ROOT, 0, 9).unwrap();
        assert_eq!(recent.entries[0].parent, Some(top.entries[3].id.clone()));
        assert_eq!(all(&i, &recent.entries[2].id).total, 2);
        let shows = at(&i, &["Shows"]);
        assert_eq!(recent.entries[2].id, shows.entries[0].id, "its only season");
        let years = at(&i, &["Movies by Year"]);
        assert_eq!(titles(&years), ["2021", "2020", "No Year"]);
        assert_eq!(years.entries[1].entries, Some(2));
        let year = |y| titles_of(&at(&i, &["Movies by Year", y]));
        assert_eq!(year("2020"), ["Bay (2020)", "Lake (2020)"]);
        assert_eq!(year("No Year"), ["Holiday"]);
        let part = i.children(View::All, &top.entries[3].id, 4, 1).unwrap();
        assert_eq!((titles(&part), part.total), (vec!["Holiday"], 6));
        // A search finds them where they belong, and there too when it is asked there.
        let c =
            Criteria::parse(r#"dc:title contains "lake" and upnp:class derivedfrom "object.item""#);
        let c = c.unwrap();
        for (id, n) in [
            (ROOT, 1),
            (&*top.entries[1].id, 1),
            (&*top.entries[3].id, 1),
        ] {
            assert_eq!(i.search(View::All, id, &c, 0, 9).unwrap().total, n);
        }
    }

    fn titles_of(page: &MediaPage) -> Vec<String> {
        page.entries.iter().map(|e| e.title.clone()).collect()
    }

    #[test]
    fn what_is_not_worth_watching_is_only_in_the_share() {
        let film = [
            "A/alps.mkv",
            "A/Sample/alps-sample.mkv",
            "A/!sample/alps.mkv",
        ];
        let mut film = torrent(0, "a", "Alps.2020.1080p", &film);
        (film.files[1].length, film.files[2].length) = (1, 1);
        let disc = ["BDMV/STREAM/1.m2ts", "BDMV/STREAM/2.m2ts"];
        let mut disc = torrent(0, "b", "Sea 2020 BluRay", &disc);
        disc.files[0].length = 1;
        let i = build(b"secret", vec![share(1, None)], vec![film, disc]);
        let films = at(&i, &["Movies"]);
        assert_eq!(titles(&films), ["Alps (2020)", "Sea (2020)"]);
        assert_eq!(number(&i, &films.entries[1].id), 1);
        let c = r#"dc:title contains "sample" and upnp:class derivedfrom "object.item""#;
        let c = Criteria::parse(c).unwrap();
        assert_eq!(i.search(View::All, ROOT, &c, 0, 9).unwrap().total, 1);
    }

    #[test]
    fn what_everything_is_of() {
        let show = ["S/The.Alps.S01E01.1080p.mkv", "S/The.Alps.S01E02.1080p.mkv"];
        let both = ["B/Lake.2020.1080p.mkv", "B/Sea.2021.1080p.mkv"];
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "a", "The Alps S01 1080p", &show),
                torrent(
                    0,
                    "f",
                    "The Alps S02E01 1080p",
                    &["The.Alps.S02E01.1080p.mkv"],
                ),
                torrent(0, "b", "Two films", &both),
                large(
                    5,
                    torrent(0, "c", "Lake.2020.2160p", &["Lake.2020.2160p.mkv"]),
                ),
                torrent(0, "d", "Holiday", &["Holiday.mkv"]),
                torrent(0, "e", "News 2026-01-31", &["News.2026-01-31.mkv"]),
            ],
        );
        let of = |path: &[&str], title: &str| {
            let all = at(&i, path);
            let e = all.entries.iter().find(|e| e.title == title);
            let e = e.unwrap_or_else(|| panic!("{title}: {all:?}"));
            let about = i.node(View::All, &e.id).unwrap().about.as_ref()?;
            Some((about.work.key.clone(), about.part))
        };
        let is = |key: &str, part| Some((key.to_owned(), part));
        let alps = "show 0 the alps";
        let lake = is("film 2020 lake", Part::Whole);
        assert_eq!(of(&["Shows"], "The Alps"), is(alps, Part::Whole));
        assert_eq!(
            of(&["Shows", "The Alps"], "Season 1"),
            is(alps, Part::Season(1))
        );
        assert_eq!(
            of(&["Shows", "The Alps", "Season 1"], "S01E02"),
            is(alps, Part::Episode(1, 2))
        );
        // A day is no episode's number.
        assert_eq!(
            of(&["Shows", "News"], "2026-01-31"),
            is("show 0 news", Part::Season(2026))
        );
        assert_eq!(of(&["Movies"], "Lake (2020)"), lake);
        assert_eq!(of(&["Movies", "Lake (2020)"], "4K · 5\u{a0}GB"), lake);
        assert_eq!(of(&["Movies"], "Holiday"), None);
        // The share's folders and files too, but not one with two films.
        assert_eq!(of(&["Space"], "Lake 2020 2160p"), lake);
        assert_eq!(
            of(&["Space"], "The Alps S01 1080p"),
            is(alps, Part::Season(1))
        );
        assert_eq!(of(&["Space"], "Two films"), None);
        assert_eq!(of(&["Space", "Two films"], "Lake 2020 1080p"), lake);
        assert_eq!(of(&[], "Space"), None);
        let wanted = i.wanted();
        assert_eq!(wanted.len(), 4);
        let show = wanted.iter().find(|w| w.work.key == alps).unwrap();
        assert_eq!(show.seasons, [(1, [1, 2].into()), (2, [1].into())].into());
    }

    #[test]
    fn pictures_next_to_files() {
        let album = [
            "Album/cover.png",
            "Album/back.jpg",
            "Album/CD1/1.mp3",
            "Album/CD2/1.mp3",
            "Album/CD2/Folder.jpg",
        ];
        let films = ["F/Lake.mkv", "F/Lake-poster.jpg", "F/Sea.mkv"];
        let mut large = torrent(0, "c", "Large", &["L/x.mp3", "L/cover.jpg"]);
        large.files[1].length = MAX_PICTURE + 1;
        let i = build(
            b"secret",
            vec![share(1, None)],
            vec![
                torrent(0, "a", "Album", &album),
                torrent(0, "b", "Films", &films),
                large,
                // Alone in the share, it is of nothing there.
                torrent(0, "d", "cover.jpg", &["cover.jpg"]),
                torrent(0, "e", "Alone.mkv", &["Alone.mkv"]),
            ],
        );
        // The number of the file that is shown.
        let of = |path: &[&str], title: &str| {
            let all = at(&i, path);
            let e = all.entries.iter().find(|e| e.title == title).unwrap();
            let Picture::Local(p) = i.picture_of(View::All, &e.id)? else {
                panic!("nothing is known of the titles");
            };
            let shown = e.cover.as_ref().unwrap();
            assert_eq!((&shown.name, shown.small), (&p.name, false));
            match &p.place {
                Place::Torrent(_, n) => Some(*n),
                Place::Disk(_) => None,
            }
        };
        for (path, title, is) in [
            (&["Space"][..], "Album", Some(0)),
            (&["Space", "Album"], "CD1", Some(0)),
            (&["Space", "Album", "CD1"], "1", Some(0)),
            (&["Space", "Album", "CD2"], "1", Some(4)),
            (&["Space", "Films"], "Lake", Some(1)),
            (&["Space", "Films"], "Sea", None),
            (&["Movies", "Films"], "Lake", Some(1)),
            (&["Space"], "Films", None),
            (&["Space"], "Large", None),
            (&["Space"], "Alone", None),
            (&[], "Space", None),
        ] {
            assert_eq!(of(path, title), is, "{path:?} {title}");
        }
    }

    #[test]
    fn a_change_shows() {
        let of = |name| {
            let t = vec![torrent(0, "aa", name, &["x.mkv"])];
            build(b"s", vec![share(1, None)], t).fingerprint()
        };
        assert_eq!(of("A"), of("A"));
        assert_ne!(of("A"), of("B"));
    }
}
