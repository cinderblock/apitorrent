//! The films and shows of all shares of a space, sorted: films by name, and shows by season.
//!
//! It is one more way to the same files. The shares' own folders have everything, this has what
//! is worth watching: no samples, and of a Blu-ray's streams only the long ones.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use apitorrent_dlna::criteria::plain;
use apitorrent_types::spaces::SpaceId;

use super::names::{Name, parse, readable};
use super::{Builder, File, Node, Place, What, media_name, natural_title};
use crate::automation::version::Chunk;
use crate::media::covers::titles::{Kind as Of, Part, Subject, Work};

/// A film in a share's folder.
pub(super) struct Video {
    /// It there.
    pub node: usize,
    pub torrent: String,
    pub folders: Vec<String>,
    pub stem: String,
}

struct Episode {
    show: String,
    year: Option<u16>,
    season: Option<u32>,
    number: Option<u32>,
    item: Item,
}

/// Something to be listed.
struct Item {
    title: String,
    version: String,
    about: Option<Subject>,
    what: Is,
}

enum Is {
    Film(Video),
    /// Several films of one torrent, whose hash this is.
    Folder(String, Vec<Item>),
}

/// The two folders of a library, if there is something to put in them.
#[derive(Default)]
pub(super) struct Library {
    pub films: Option<usize>,
    pub shows: Option<usize>,
}

impl Builder {
    /// Make the library of a space from its shares' films. `of` goes behind its folders' names.
    pub(super) fn library(&mut self, space: SpaceId, of: &str, videos: Vec<Video>) -> Library {
        let mut torrents: BTreeMap<String, Vec<Video>> = BTreeMap::new();
        // Two shares can have the same torrent, and a shared folder can be in another.
        let mut same: HashMap<Place, Vec<usize>> = HashMap::new();
        for v in videos {
            let Some(f) = self.film(&v) else {
                continue;
            };
            let torrent = f.torrent.clone();
            let nodes = same.entry(f.place.clone()).or_default();
            nodes.push(v.node);
            if nodes.len() == 1 {
                torrents.entry(torrent).or_default().push(v);
            }
        }
        let (mut films, mut episodes) = (Vec::new(), Vec::new());
        for (torrent, videos) in torrents {
            self.sort_out(&torrent, videos, &mut films, &mut episodes);
        }
        let id = self.hash(&format!("library {space}"), 4);
        let mut library = Library::default();
        if !films.is_empty() {
            let at = self.shelf(space, None, format!("{id}.m"), format!("Movies{of}"));
            self.items(at, &id, None, films);
            library.films = Some(at);
        }
        if !episodes.is_empty() {
            let at = self.shelf(space, None, format!("{id}.s"), format!("Shows{of}"));
            self.shows(at, &id, episodes);
            library.shows = Some(at);
        }
        // What a folder is of, going by all films in it; `None`: of several things.
        let mut folders: HashMap<usize, Option<Subject>> = HashMap::new();
        for nodes in same.into_values() {
            if !self.index.twins.contains(&nodes[0]) {
                continue;
            }
            let about = self.index.nodes[nodes[0]].about.clone();
            for &at in &nodes {
                self.index.nodes[at].about.clone_from(&about);
                let mut above = self.index.nodes[at].parent;
                while let Some(folder) = above {
                    above = self.index.nodes[folder].parent;
                    // Not the share itself.
                    if above.is_some() {
                        let of = folders.entry(folder).or_insert_with(|| about.clone());
                        *of = of.as_ref().zip(about.as_ref()).and_then(|(a, b)| a.with(b));
                    }
                }
            }
            self.index.twins.extend(nodes);
        }
        for (folder, about) in folders {
            self.index.nodes[folder].about = about;
        }
        library
    }

    fn film(&self, v: &Video) -> Option<&File> {
        match &self.index.nodes[v.node].what {
            What::File(f) => Some(f),
            What::Folder { .. } => None,
        }
    }

    /// Tell a torrent's films and episodes apart.
    fn sort_out(
        &self,
        id: &str,
        mut videos: Vec<Video>,
        films: &mut Vec<Item>,
        episodes: &mut Vec<Episode>,
    ) {
        let size = |v: &Video| self.film(v).map_or(0, |f| f.size);
        let largest = videos.iter().map(size).max().unwrap_or(0);
        videos.retain(|v| {
            let small = |part: u64| size(v) < largest / part;
            let within = |name: &str| v.folders.iter().any(|f| f.eq_ignore_ascii_case(name));
            let sample = || within("sample") || plain(&v.stem).split(' ').any(|w| w == "sample");
            !((small(10) && sample()) || (small(2) && within("BDMV")))
        });
        let Some(first) = videos.first() else {
            return;
        };
        let name = media_name(&first.torrent).map_or(&*first.torrent, |(stem, ..)| stem);
        let torrent = parse(name);
        let alone = videos.len() == 1;
        let mut left = Vec::new();
        for v in videos {
            let file = parse(&v.stem);
            let mut folders = v.folders.iter().rev().map(|f| parse(f));
            let folder = folders.find(|f| f.show.is_some());
            if file.show.is_some() || folder.is_some() || torrent.show.is_some() {
                episodes.push(episode(v, &torrent, folder.as_ref(), &file, alone));
            } else {
                left.push((v, file));
            }
        }
        let film = |v, n: &Name| Item {
            title: film_title(n),
            version: n.version.clone(),
            about: film_of(n),
            what: Is::Film(v),
        };
        if left.len() == 1 {
            // The torrent's name tends to say more than its only film's.
            let says = torrent.year.is_some() || !torrent.version.is_empty();
            films.extend(left.into_iter().map(|(v, file)| {
                let name = if says { &torrent } else { &file };
                film(v, name)
            }));
            return;
        }
        // A film of several that says what it is.
        let (own, left): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|(_, file)| file.year.is_some());
        let extras = if own.is_empty() { "" } else { " (extras)" };
        films.extend(own.into_iter().map(|(v, file)| film(v, &file)));
        if left.len() > 1 {
            let id = self.hash(&format!("torrent {id}"), 16);
            let about = film_of(&torrent);
            let inside = left.into_iter().map(|(v, _)| Item {
                about: about.clone(),
                ..by_name(v)
            });
            let inside = inside.collect();
            films.push(Item {
                title: format!("{}{extras}", film_title(&torrent)),
                version: torrent.version.clone(),
                about,
                what: Is::Folder(id, inside),
            });
        } else {
            films.extend(left.into_iter().map(|(v, file)| film(v, &file)));
        }
    }

    fn shelf(&mut self, space: SpaceId, parent: Option<usize>, id: String, title: String) -> usize {
        self.add(Node {
            id,
            parent,
            title,
            full: None,
            alias: None,
            about: None,
            picture: None,
            space,
            what: What::Folder {
                children: Vec::new(),
            },
        })
    }

    fn put(&mut self, folder: usize, all: Vec<usize>) {
        if let What::Folder { children } = &mut self.index.nodes[folder].what {
            *children = all;
        }
    }

    /// Fill a folder, by title. `show`: whose episodes they are.
    fn items(&mut self, folder: usize, id: &str, show: Option<&str>, items: Vec<Item>) {
        let mut same: HashMap<String, usize> = HashMap::new();
        for i in &items {
            *same.entry(plain(&i.title)).or_default() += 1;
        }
        let mut items: Vec<(Vec<Chunk>, Item)> = items
            .into_iter()
            .map(|mut i| {
                // Two versions of one film are told apart.
                if same[&plain(&i.title)] > 1 && !i.version.is_empty() {
                    i.title = format!("{} [{}]", i.title, i.version);
                }
                (natural_title(&i.title), i)
            })
            .collect();
        items.sort_by(|(a, x), (b, y)| (a, &x.title).cmp(&(b, &y.title)));
        let space = self.index.nodes[folder].space;
        let mut children = Vec::with_capacity(items.len());
        for (_, item) in items {
            match item.what {
                Is::Folder(torrent, inside) => {
                    let own = format!("{id}.{torrent}");
                    let at = self.shelf(space, Some(folder), own, item.title);
                    self.index.nodes[at].about = item.about;
                    self.items(at, id, None, inside);
                    children.push(at);
                }
                Is::Film(v) => {
                    let full = show.map(|s| format!("{s} {}", item.title));
                    self.index.nodes[v.node].about = item.about;
                    children.extend(self.again(folder, id, item.title, full, &v));
                }
            }
        }
        self.put(folder, children);
    }

    /// A share's film once more, in the library.
    fn again(
        &mut self,
        folder: usize,
        id: &str,
        title: String,
        full: Option<String>,
        v: &Video,
    ) -> Option<usize> {
        let space = self.index.nodes[folder].space;
        let film = self.film(v)?.clone();
        self.index.twins.insert(v.node);
        let twin = &self.index.nodes[v.node];
        let (about, picture) = (twin.about.clone(), twin.picture.clone());
        let torrent = self.hash(&format!("torrent {}", film.torrent), 16);
        Some(self.add(Node {
            id: format!("{id}.{torrent}.f{}", film.number),
            parent: Some(folder),
            title,
            full,
            alias: Some(readable(&v.stem)),
            about,
            picture,
            space,
            what: What::File(film),
        }))
    }

    fn shows(&mut self, top: usize, id: &str, episodes: Vec<Episode>) {
        let mut years: HashMap<String, BTreeSet<u16>> = HashMap::new();
        for e in &episodes {
            years.entry(plain(&e.show)).or_default().extend(e.year);
        }
        // Shows of one name are told apart by their years.
        let mut shows: BTreeMap<(String, Option<u16>), Vec<Episode>> = BTreeMap::new();
        for e in episodes {
            let name = plain(&e.show);
            let year = e.year.filter(|_| years[&name].len() > 1);
            shows.entry((name, year)).or_default().push(e);
        }
        let space = self.index.nodes[top].space;
        let mut all = Vec::new();
        for ((name, year), episodes) in shows {
            let title = usual(episodes.iter().map(|e| &*e.show));
            // The one year that its names have, if they do.
            let mut only = years[&name].iter().copied();
            let only = only.next().filter(|_| only.next().is_none());
            let work = Work::new(Of::Show, title, year.or(only));
            let of = |part| work.as_ref().map(|w| Subject::new(w, part));
            let title = year.map_or_else(|| title.to_owned(), |y| format!("{title} ({y})"));
            let what = format!("show {name} {}", year.unwrap_or_default());
            let show_id = format!("{id}.s{}", self.hash(&what, 8));
            let show = self.shelf(space, Some(top), show_id.clone(), title.clone());
            self.index.nodes[show].about = of(Part::Whole);
            all.push((natural_title(&title), show));
            // The specials come after the seasons, and what is of no season last.
            let mut seasons: BTreeMap<(u8, u32), Vec<Item>> = BTreeMap::new();
            for mut e in episodes {
                e.item.about = of(match (e.season, e.number) {
                    (Some(s), Some(n)) => Part::Episode(s, n),
                    (Some(s), None) => Part::Season(s),
                    (None, _) => Part::Whole,
                });
                let place = match e.season {
                    Some(0) => (1, 0),
                    Some(n) => (0, n),
                    None => (2, 0),
                };
                seasons.entry(place).or_default().push(e.item);
            }
            let mut children = Vec::new();
            for ((kind, n), items) in seasons {
                let name = match kind {
                    0 => format!("Season {n}"),
                    1 => "Specials".to_owned(),
                    _ => "Other".to_owned(),
                };
                let season = format!("{show_id}.{kind}.{n}");
                let at = self.shelf(space, Some(show), season, name);
                self.index.nodes[at].about = of(match kind {
                    2 => Part::Whole,
                    _ => Part::Season(n),
                });
                self.items(at, id, Some(&title), items);
                children.push(at);
            }
            self.put(show, children);
        }
        all.sort();
        self.put(top, all.into_iter().map(|(_, at)| at).collect());
    }
}

/// The spelling most have.
fn usual<'a>(all: impl Iterator<Item = &'a str>) -> &'a str {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for s in all {
        *count.entry(s).or_default() += 1;
    }
    let most = count.into_iter().rev().max_by_key(|&(_, n)| n);
    most.map_or("", |(s, _)| s)
}

fn film_title(n: &Name) -> String {
    let mut title = n.title.clone();
    if let Some(y) = n.year {
        title = format!("{title} ({y})");
    }
    if !n.rest.is_empty() {
        title = format!("{title} {}", n.rest);
    }
    title
}

/// The film to look for a cover of. A name with neither a year nor a version may be anything, such
/// as a holiday, and is no one else's business.
fn film_of(n: &Name) -> Option<Subject> {
    if n.year.is_none() && n.version.is_empty() {
        return None;
    }
    let work = Work::new(Of::Film, &n.title, n.year)?;
    Some(Subject::new(&work, Part::Whole))
}

/// The number in `S01E02`, `S01E02-E03`, and `E02`.
fn episode_number(name: &str) -> Option<u32> {
    let (_, digits) = name.split_once('E')?;
    let digits = digits.split('-').next()?;
    digits.parse().ok()
}

fn by_name(v: Video) -> Item {
    Item {
        title: readable(&v.stem),
        version: String::new(),
        about: None,
        what: Is::Film(v),
    }
}

/// The torrent's name knows the show best, and the file's which episode it is, unless it is the
/// only one (`alone`) and says nothing.
fn episode(v: Video, torrent: &Name, folder: Option<&Name>, file: &Name, alone: bool) -> Episode {
    let named = |n: &&Name| n.show.is_some() && !n.title.is_empty();
    let mut shows = [Some(torrent), Some(file), folder].into_iter().flatten();
    let show = shows.find(named).unwrap_or(torrent);
    let mut seasons = [Some(file), folder, Some(torrent)].into_iter().flatten();
    let season = seasons.find_map(|n| n.show.as_ref()?.season);
    // `E02` and no word of a season: there is only one.
    let numbered = |n: &Name| n.show.as_ref().is_some_and(|m| m.episode.is_some());
    let season = season.or_else(|| numbered(file).then_some(1));
    let mut item = by_name(v);
    let says = |n: &Name| {
        let e = n.show.as_ref()?.episode.as_ref()?;
        Some(format!("{e} {}", n.rest).trim_end().to_owned())
    };
    let own = says(file).or_else(|| says(torrent).filter(|_| alone));
    let number = |n: &Name| episode_number(n.show.as_ref()?.episode.as_ref()?);
    let number = number(file).or_else(|| number(torrent).filter(|_| alone));
    if let Some(title) = own {
        item.title = title;
    }
    let version = if file.version.is_empty() {
        torrent
    } else {
        file
    };
    item.version.clone_from(&version.version);
    Episode {
        show: show.title.clone(),
        year: show.year,
        season,
        number,
        item,
    }
}
