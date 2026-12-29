//! The films and shows of all shares of a space, sorted: films by name, and shows by season.
//!
//! It is one more way to the same files. The shares' own folders have everything, this has what
//! is worth watching: no samples, and of a Blu-ray's streams only the long ones. A file that is
//! there several times is here once, and other versions of it are told apart.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use apitorrent_dlna::criteria::plain;
use apitorrent_types::spaces::SpaceId;

use super::names::{Name, parse, readable};
use super::{Builder, File, Node, Place, What, media_name, natural_title};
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
    /// What it is sorted by: extras come last, and "Alps" comes before "Alps 2", whatever year
    /// is behind it.
    sort: (bool, String, Option<u16>),
    version: String,
    year: Option<u16>,
    about: Option<Subject>,
    what: Is,
}

enum Is {
    Film(Video),
    /// Several films of one torrent, whose hash this is.
    Folder(String, Vec<Item>),
}

/// The folders of a library, those there is something to put in: films, films by year, shows,
/// and what is new.
pub(super) type Library = [Option<usize>; FOLDERS];
pub(super) const FOLDERS: usize = 4;

/// So many of the newest films and seasons are listed as new.
const NEWEST: usize = 50;
/// Episodes that came within this many milliseconds of a season's newest came with it.
const TOGETHER: i64 = 24 * 60 * 60 * 1000;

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
        // What there is, newest first: when it came, where it is, and what it is called.
        let mut new = Vec::new();
        if !films.is_empty() {
            let at = self.shelf(space, None, format!("{id}.m"), format!("Movies{of}"));
            let films = self.items(at, &id, None, films);
            new.extend(
                films
                    .iter()
                    .map(|&(_, at)| (self.added(at), at, self.title(at))),
            );
            library[0] = Some(at);
            if films.iter().any(|(year, _)| year.is_some()) {
                let title = format!("Movies by Year{of}");
                library[1] = Some(self.by_year(space, &format!("{id}.y"), title, &films));
            }
        }
        if !episodes.is_empty() {
            let at = self.shelf(space, None, format!("{id}.s"), format!("Shows{of}"));
            for season in self.shows(at, &id, episodes) {
                new.extend(self.newest_of(season));
            }
            library[2] = Some(at);
        }
        if !new.is_empty() {
            new.sort_by_key(|(added, at, _)| (std::cmp::Reverse(*added), *at));
            new.truncate(NEWEST);
            let new = new.into_iter().map(|(_, at, title)| (at, title)).collect();
            let title = format!("Recently Added{of}");
            library[3] = Some(self.view(space, None, format!("{id}.r"), title, new));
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
            What::Folder { .. } | What::View { .. } => None,
        }
    }

    fn title(&self, at: usize) -> String {
        self.index.nodes[at].title.clone()
    }

    fn inside(&self, at: usize) -> &[usize] {
        match &self.index.nodes[at].what {
            What::Folder { children } => children,
            What::View { .. } | What::File(_) => &[],
        }
    }

    /// When something came, or the last of what is in it.
    fn added(&self, at: usize) -> i64 {
        if let What::File(f) = &self.index.nodes[at].what {
            return f.added_at;
        }
        let inside = self.inside(at).iter().map(|&at| self.added(at));
        inside.max().unwrap_or_default()
    }

    /// What is new of a season: all of it if it came together, else its last episode.
    fn newest_of(&self, season: usize) -> Option<(i64, usize, String)> {
        let all = self.inside(season).iter().map(|&at| (self.added(at), at));
        // The last of those that came at once.
        let (last, episode) = all.clone().max()?;
        if all.filter(|(added, _)| last - added <= TOGETHER).count() > 1 {
            let show = self.index.nodes[season].parent.map(|at| self.title(at));
            let title = format!("{} {}", show.unwrap_or_default(), self.title(season));
            return Some((last, season, title));
        }
        let full = self.index.nodes[episode].full.clone();
        Some((last, episode, full.unwrap_or_else(|| self.title(episode))))
    }

    /// The films once more, the newest year first.
    fn by_year(
        &mut self,
        space: SpaceId,
        id: &str,
        title: String,
        films: &[(Option<u16>, usize)],
    ) -> usize {
        let mut years: BTreeMap<Option<u16>, Vec<(usize, String)>> = BTreeMap::new();
        for &(year, at) in films {
            years.entry(year).or_default().push((at, self.title(at)));
        }
        let top = self.shelf(space, None, id.to_owned(), title);
        let years = years.into_iter().rev().map(|(year, films)| {
            let (id, title) = match year {
                Some(y) => (format!("{id}.{y}"), y.to_string()),
                None => (format!("{id}.0"), "No Year".to_owned()),
            };
            self.view(space, Some(top), id, title, films)
        });
        let years = years.collect();
        self.put(top, years);
        top
    }

    fn view(
        &mut self,
        space: SpaceId,
        parent: Option<usize>,
        id: String,
        title: String,
        children: Vec<(usize, String)>,
    ) -> usize {
        let at = self.shelf(space, parent, id, title);
        self.index.nodes[at].what = What::View { children };
        at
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
            let sample = |name: &String| {
                let name = plain(name);
                name.split(' ').any(|w| matches!(w, "sample" | "samples"))
            };
            let sample = || sample(&v.stem) || v.folders.iter().any(sample);
            let disc = || v.folders.iter().any(|f| f.eq_ignore_ascii_case("BDMV"));
            !((small(10) && sample()) || (small(2) && disc()))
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
            sort: (false, n.title.clone(), n.year),
            version: n.version.clone(),
            year: n.year,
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
                sort: (false, torrent.title.clone(), torrent.year),
                version: torrent.version.clone(),
                year: torrent.year,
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

    /// Leave out what is there already: a file of the same name, version, and size.
    fn once(&mut self, items: Vec<Item>) -> Vec<Item> {
        let mut seen = HashSet::new();
        let mut left = Vec::with_capacity(items.len());
        for i in items {
            let file = match &i.what {
                Is::Film(v) => self.film(v).map(|f| (f.size, f.ending.clone(), v.node)),
                Is::Folder(..) => None,
            };
            if let Some((size, ending, node)) = file
                && !seen.insert((plain(&i.title), plain(&i.version), size, ending))
            {
                // Its share still has it. A search finds the other.
                self.index.nodes[node].about = i.about;
                self.index.twins.insert(node);
                continue;
            }
            left.push(i);
        }
        left
    }

    /// Fill a folder, by title, and return what is in it, with the year of each. `show`: whose
    /// episodes they are.
    fn items(
        &mut self,
        folder: usize,
        id: &str,
        show: Option<&str>,
        items: Vec<Item>,
    ) -> Vec<(Option<u16>, usize)> {
        let items = self.once(items);
        let mut same: HashMap<String, usize> = HashMap::new();
        for i in &items {
            *same.entry(plain(&i.title)).or_default() += 1;
        }
        let mut items: Vec<_> = items
            .into_iter()
            .map(|mut i| {
                // Two versions of one film are told apart.
                if same[&plain(&i.title)] > 1 && !i.version.is_empty() {
                    i.title = format!("{} [{}]", i.title, i.version);
                }
                let (last, name, year) = &i.sort;
                let by = (*last, natural_title(name), *year, natural_title(&i.title));
                (by, i)
            })
            .collect();
        items.sort_by(|(a, x), (b, y)| (a, &x.title).cmp(&(b, &y.title)));
        let space = self.index.nodes[folder].space;
        let mut children = Vec::with_capacity(items.len());
        for (_, item) in items {
            let year = item.year;
            match item.what {
                Is::Folder(torrent, inside) => {
                    let own = format!("{id}.{torrent}");
                    let at = self.shelf(space, Some(folder), own, item.title);
                    self.index.nodes[at].about = item.about;
                    self.items(at, id, None, inside);
                    children.push((year, at));
                }
                Is::Film(v) => {
                    let full = show.map(|s| format!("{s} {}", item.title));
                    self.index.nodes[v.node].about = item.about;
                    let at = self.again(folder, id, item.title, full, &v);
                    children.extend(at.map(|at| (year, at)));
                }
            }
        }
        self.put(folder, children.iter().map(|(_, at)| *at).collect());
        children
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

    /// Fill the folder of all shows, and return their seasons.
    fn shows(&mut self, top: usize, id: &str, episodes: Vec<Episode>) -> Vec<usize> {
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
        let mut every = Vec::new();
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
            every.extend(&children);
            self.put(show, children);
        }
        all.sort();
        self.put(top, all.into_iter().map(|(_, at)| at).collect());
        every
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
    let title = readable(&v.stem);
    Item {
        sort: (false, title.clone(), None),
        title,
        version: String::new(),
        year: None,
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
        // `E02` looks like the others of its season.
        let of = season.filter(|_| e.starts_with('E'));
        let of = of.map_or(String::new(), |s| format!("S{s:02}"));
        Some(format!("{of}{e} {}", n.rest).trim_end().to_owned())
    };
    let own = says(file).or_else(|| says(torrent).filter(|_| alone));
    let number = |n: &Name| episode_number(n.show.as_ref()?.episode.as_ref()?);
    let number = number(file).or_else(|| number(torrent).filter(|_| alone));
    let extra = own.is_none();
    // Of an extra, the show and the season are known by where it is.
    let own = own.or_else(|| file.show.as_ref().map(|_| file.rest.clone()));
    if let Some(title) = own.filter(|t| !t.is_empty()) {
        item.title = title;
    }
    item.sort = (extra, item.title.clone(), None);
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
