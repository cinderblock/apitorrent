//! The films and shows of all shares of a space, sorted: films by name, and shows by season.
//!
//! It is one more way to the same files. The shares' own folders have everything, this has what
//! is worth watching: no samples, and of a Blu-ray's streams only the long ones. A file that is
//! there several times is here once. A film or an episode with several copies is a folder of them,
//! the best first ([`copies`](super::copies)).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, PoisonError};

use apitorrent_dlna::criteria::plain;
use apitorrent_types::spaces::SpaceId;

use super::copies::{alike, bytes, is_edition, label, others, quality, same_title};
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
    /// `S01E02`, and what it is called; `None` for an extra.
    named: Option<(String, String)>,
    item: Item,
}

/// All of a show there is.
struct Show {
    /// Its name and year, as those of others are compared with it.
    name: String,
    year: Option<u16>,
    work: Option<Arc<Work>>,
    /// How many episodes are named after `work`.
    most: usize,
    episodes: Vec<Episode>,
}

/// What copies of one film or episode have in common.
struct Same {
    key: String,
    /// What it is called without its edition.
    title: String,
}

/// Something to be listed.
struct Item {
    title: String,
    /// What it is sorted by: extras come last, and "Alps" comes before "Alps 2", whatever year
    /// is behind it.
    sort: (bool, String, Option<u16>),
    version: String,
    /// `Final Cut`.
    edition: String,
    year: Option<u16>,
    about: Option<Subject>,
    /// `None`: nothing else is a copy of it.
    same: Option<Same>,
    what: Is,
}

enum Is {
    Film(Video),
    /// Several films of one torrent, whose hash this is.
    Folder(String, Vec<Item>),
    /// The copies of one film or episode, in this order.
    Copies(Vec<Item>),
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
            self.same_films(&mut films);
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
            for (season, title) in self.shows(at, &id, episodes) {
                new.extend(self.newest_of(season, title));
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

    /// Which of these are the same film or show under another name, by what TMDB has of them: the
    /// key of each such one, and the key to use instead.
    fn same_works<'a>(
        &self,
        works: impl Iterator<Item = &'a Arc<Work>>,
    ) -> HashMap<String, String> {
        let titles = self.index.titles.read();
        let titles = titles.unwrap_or_else(PoisonError::into_inner);
        let found = works.filter_map(|w| Some((&*w.key, (w.year, titles.id(w)?))));
        let found: BTreeMap<&str, _> = found.collect();
        let mut first: HashMap<u64, Vec<(Option<u16>, &str)>> = HashMap::new();
        let mut same = HashMap::new();
        for (key, (year, id)) in found {
            let there = first.entry(id).or_default();
            // Names that are more than a year apart mean two films, whatever was found for them.
            let near = |y: Option<u16>| y.zip(year).is_none_or(|(a, b)| a.abs_diff(b) <= 1);
            match there.iter().find(|(y, _)| near(*y)) {
                Some((_, other)) => {
                    same.insert(key.to_owned(), (*other).to_owned());
                }
                None => there.push((year, key)),
            }
        }
        same
    }

    fn same_films(&self, films: &mut [Item]) {
        let works = films.iter().filter(|i| i.same.is_some());
        let same = self.same_works(works.filter_map(|i| Some(&i.about.as_ref()?.work)));
        let titles = self.index.titles.read();
        let titles = titles.unwrap_or_else(PoisonError::into_inner);
        for i in films {
            // `Alps 2005 The Lost Valley` may be a film of its own, unless TMDB has an `Alps`.
            let known = i.about.as_ref().and_then(|s| titles.id(&s.work));
            if known.is_none() && !i.edition.is_empty() && !is_edition(&i.edition) {
                i.same = None;
            }
            let Some(s) = &mut i.same else { continue };
            if let Some(key) = same.get(&s.key) {
                s.key.clone_from(key);
            }
        }
    }

    /// Say which episodes of a season are copies of one. Those of one torrent aren't if they have
    /// different titles, and neither are specials: every release numbers those in its own way.
    fn same_episodes(&self, season: Option<u32>, mut episodes: Vec<Episode>) -> Vec<Item> {
        /// Copies of one episode.
        struct One {
            code: String,
            title: String,
            /// The torrents they are in, and their numbers there.
            from: Vec<(Option<String>, Option<u32>)>,
        }
        let torrent = |i: &Item| match &i.what {
            Is::Film(v) => self.film(v).map(|f| f.torrent.clone()),
            Is::Folder(..) | Is::Copies(_) => None,
        };
        // Those with a title first: they say what one without is.
        episodes.sort_by_key(|e| e.named.as_ref().is_some_and(|(_, title)| title.is_empty()));
        let mut titles: HashMap<(Option<String>, Option<u32>), String> = HashMap::new();
        for e in &episodes {
            if let Some((_, title)) = e.named.as_ref().filter(|(_, title)| !title.is_empty()) {
                titles.insert((torrent(&e.item), e.number), title.clone());
            }
        }
        let another = |torrent: &Option<String>, n: Option<u32>, title: &str| {
            let there = titles.get(&(torrent.clone(), n));
            there.is_some_and(|t| !alike(t, title))
        };
        let mut all: Vec<One> = Vec::new();
        let mut items = Vec::with_capacity(episodes.len());
        for mut e in episodes {
            let Some((code, title)) = e.named else {
                items.push(e.item);
                continue;
            };
            let from = (torrent(&e.item), e.number);
            let elsewhere = |o: &One| o.from.iter().all(|(t, _)| *t != from.0);
            let several = all.iter().filter(|o| o.code == code).count() > 1;
            let same = |o: &One| {
                if o.code != code {
                    return false;
                }
                if plain(&o.title) == plain(&title) {
                    return true;
                }
                if title.is_empty() {
                    return !several && season != Some(0);
                }
                elsewhere(o) && alike(&o.title, &title)
            };
            // Two releases can count one apart, as when a pilot is one episode or two. Then one of
            // them has another episode at the other's number.
            let shifted = |o: &One| {
                let near = |(t, n): &(Option<String>, Option<u32>)| {
                    match n.zip(from.1).map(|(a, b)| a.abs_diff(b)) {
                        // `S01E01` and `S01E01-E02`.
                        Some(0) => true,
                        Some(1) => another(t, from.1, &title) || another(&from.0, *n, &title),
                        _ => false,
                    }
                };
                same_title(&o.title, &title) && elsewhere(o) && o.from.iter().any(near)
            };
            let at = all.iter().position(same).or_else(|| {
                let at = all.iter().position(shifted);
                at.filter(|_| season != Some(0))
            });
            let at = at.unwrap_or_else(|| {
                all.push(One {
                    code,
                    title,
                    from: Vec::new(),
                });
                all.len() - 1
            });
            all[at].from.push(from);
            e.item.same = Some(Same {
                key: at.to_string(),
                title: e.item.title.clone(),
            });
            items.push(e.item);
        }
        items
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

    /// What is new of a season: all of it, as `title`, if it came together, else its last episode.
    fn newest_of(&self, season: usize, title: String) -> Option<(i64, usize, String)> {
        let all = self.inside(season).iter().map(|&at| (self.added(at), at));
        // The last of those that came at once.
        let (last, episode) = all.clone().max()?;
        if all.filter(|(added, _)| last - added <= TOGETHER).count() > 1 {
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
        let item = |n: &Name, what| {
            let about = film_of(n);
            let same = about.as_ref().map(|s| Same {
                key: s.work.key.clone(),
                title: with_year(n),
            });
            Item {
                title: film_title(n),
                sort: (false, n.title.clone(), n.year),
                version: n.version.clone(),
                edition: n.rest.clone(),
                year: n.year,
                about,
                same,
                what,
            }
        };
        let film = |v, n: &Name| item(n, Is::Film(v));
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
            let mut left: Vec<Video> = left.into_iter().map(|(v, _)| v).collect();
            // The streams of a disc have numbers for names.
            let numbered = |v: &Video| {
                let disc = v.folders.iter().any(|f| f.eq_ignore_ascii_case("BDMV"));
                disc && v.stem.bytes().all(|b| b.is_ascii_digit())
            };
            let numbered = left.iter().all(numbered);
            if numbered {
                left.sort_by(|a, b| a.stem.cmp(&b.stem));
            }
            let inside = left.into_iter().zip(1..).map(|(v, n)| {
                let of = numbered.then(|| format!("Video {n} · {}", bytes(size(&v))));
                let mut i = by_name(v);
                if let Some(title) = of {
                    (i.sort.1, i.title) = (title.clone(), title);
                }
                i.about.clone_from(&about);
                i
            });
            let mut all = item(&torrent, Is::Folder(id, inside.collect()));
            if !extras.is_empty() {
                // They are no copy of the film.
                all.same = None;
                all.title.push_str(extras);
            }
            films.push(all);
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

    /// Leave a file out that is there already. Its share still has it, and a search finds the other.
    fn leave_out(&mut self, node: usize, about: Option<Subject>) {
        self.index.nodes[node].about = about;
        self.index.twins.insert(node);
    }

    /// Put the copies of each film or episode together.
    fn together(&mut self, items: Vec<Item>) -> Vec<Item> {
        let mut same: BTreeMap<String, Vec<Item>> = BTreeMap::new();
        let mut all = Vec::with_capacity(items.len());
        for i in items {
            match &i.same {
                Some(s) => same.entry(s.key.clone()).or_default().push(i),
                None => all.push(i),
            }
        }
        for mut copies in same.into_values() {
            // Of one file that is there twice, the name that says more stays.
            copies.sort_by_key(|i| i.version.is_empty());
            let mut seen = HashSet::new();
            let mut left = Vec::with_capacity(copies.len());
            for i in copies {
                let file = match &i.what {
                    Is::Film(v) => self.film(v).map(|f| (f.size, f.ending.clone(), v.node)),
                    Is::Folder(..) | Is::Copies(_) => None,
                };
                match file.map(|(size, ending, node)| (seen.insert((size, ending)), node)) {
                    Some((false, node)) => self.leave_out(node, i.about),
                    _ => left.push(i),
                }
            }
            if left.len() > 1 {
                all.push(self.copies(left));
            } else {
                all.extend(left);
            }
        }
        all
    }

    /// One entry for all copies of a film or an episode, the best first.
    fn copies(&self, copies: Vec<Item>) -> Item {
        let mut copies: Vec<_> = copies
            .into_iter()
            .map(|mut i| {
                let quality = quality(&i.version);
                let size = |v: &Video| self.film(v).map_or(0, |f| f.size);
                let (videos, size, name) = match &i.what {
                    Is::Film(v) => (1, size(v), readable(&v.stem)),
                    Is::Folder(_, inside) | Is::Copies(inside) => {
                        let sizes = inside.iter().map(|i| match &i.what {
                            Is::Film(v) => size(v),
                            Is::Folder(..) | Is::Copies(_) => 0,
                        });
                        (inside.len(), sizes.sum(), i.title.clone())
                    }
                };
                let label = label(&i.edition, &quality, videos, size);
                let label = label.unwrap_or_else(|| {
                    let more = others(&i.version);
                    let name = if more.is_empty() { &name } else { &more };
                    format!("{name} · {}", bytes(size))
                });
                let of = std::mem::replace(&mut i.title, label);
                let of = i.same.take().map_or(of, |s| s.title);
                ((Reverse(quality.lines), Reverse(size)), of, i)
            })
            .collect();
        copies.sort_by(|(a, _, x), (b, _, y)| (a, &x.title).cmp(&(b, &y.title)));
        // `S01E02` says less than `S01E02 Up`.
        let names: Vec<&str> = copies.iter().map(|(_, of, _)| &**of).collect();
        let less = |n: &&str| names.iter().any(|m| m.len() > n.len() && m.starts_with(n));
        let title = usual(names.iter().copied().filter(|n| !less(n))).to_owned();
        let named = copies.iter().find(|(_, of, _)| *of == title);
        let named = named.map_or(&copies[0].2, |(.., i)| i);
        let (sort, year, about) = (named.sort.clone(), named.year, named.about.clone());
        let mut same: HashMap<String, usize> = HashMap::new();
        for (.., i) in &copies {
            *same.entry(i.title.clone()).or_default() += 1;
        }
        let names: BTreeSet<String> = copies.iter().map(|(_, of, _)| of.clone()).collect();
        let names = names.into_iter().filter(|of| *of != title);
        let edition = names.collect::<Vec<_>>().join(", ");
        let copies = copies.into_iter().map(|(.., mut i)| {
            let more = others(&i.version);
            if same[&i.title] > 1 && !more.is_empty() {
                i.title = format!("{} · {more}", i.title);
            }
            i
        });
        Item {
            title,
            sort,
            version: String::new(),
            edition,
            year,
            about,
            same: None,
            what: Is::Copies(copies.collect()),
        }
    }

    /// Leave out what is there already: a file of the same name, version, and size.
    fn once(&mut self, items: Vec<Item>) -> Vec<Item> {
        let mut seen = HashSet::new();
        let mut left = Vec::with_capacity(items.len());
        for i in items {
            let file = match &i.what {
                Is::Film(v) => self.film(v).map(|f| (f.size, f.ending.clone(), v.node)),
                Is::Folder(..) | Is::Copies(_) => None,
            };
            if let Some((size, ending, node)) = file
                && !seen.insert((plain(&i.title), plain(&i.version), size, ending))
            {
                self.leave_out(node, i.about);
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
        let items = self.together(items);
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
        let mut children = Vec::with_capacity(items.len());
        for (_, item) in items {
            let year = item.year;
            children.extend(self.item(folder, id, show, item).map(|at| (year, at)));
        }
        self.put(folder, children.iter().map(|(_, at)| *at).collect());
        children
    }

    fn item(&mut self, folder: usize, id: &str, show: Option<&str>, item: Item) -> Option<usize> {
        let space = self.index.nodes[folder].space;
        let full = show.map(|s| format!("{s} {}", item.title));
        match item.what {
            Is::Folder(torrent, inside) => {
                let own = format!("{id}.{torrent}");
                let at = self.shelf(space, Some(folder), own, item.title);
                self.index.nodes[at].full = full;
                self.index.nodes[at].about = item.about;
                self.items(at, id, None, inside);
                Some(at)
            }
            Is::Copies(copies) => {
                let of = &self.index.nodes[folder].id;
                let own = self.hash(&format!("copies {of} {}", plain(&item.title)), 8);
                let of = full.clone().unwrap_or_else(|| item.title.clone());
                let at = self.shelf(space, Some(folder), format!("{id}.c{own}"), item.title);
                let copies = copies.into_iter();
                let copies = copies.filter_map(|i| self.item(at, id, Some(&of), i));
                let copies: Vec<usize> = copies.collect();
                let mut pictures = copies.iter().map(|&c| &self.index.nodes[c].picture);
                let picture = pictures.find_map(Clone::clone);
                let node = &mut self.index.nodes[at];
                (node.full, node.about, node.picture) = (full, item.about, picture);
                node.alias = Some(item.edition).filter(|e| !e.is_empty());
                self.put(at, copies);
                Some(at)
            }
            Is::Film(v) => {
                self.index.nodes[v.node].about = item.about;
                self.again(folder, id, item.title, full, &v)
            }
        }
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

    /// Put the episodes of a show together that has several names.
    fn one_of_each(&self, shows: Vec<Show>) -> Vec<Show> {
        let same = self.same_works(shows.iter().filter_map(|s| s.work.as_ref()));
        let mut there: HashMap<String, usize> = HashMap::new();
        let mut all: Vec<Show> = Vec::with_capacity(shows.len());
        for show in shows {
            let key = show.work.as_ref().map(|w| &w.key);
            let key = key.map(|k| same.get(k).unwrap_or(k).clone());
            let Some(&at) = key.as_ref().and_then(|k| there.get(k)) else {
                there.extend(key.map(|k| (k, all.len())));
                all.push(show);
                continue;
            };
            let first = &mut all[at];
            if show.most > first.most {
                let Show {
                    name,
                    year,
                    work,
                    most,
                    ..
                } = show;
                (first.name, first.year) = (name, year);
                (first.work, first.most) = (work, most);
            }
            first.episodes.extend(show.episodes);
        }
        all
    }

    /// Fill the folder of all shows, and return where the episodes of each season are, with what
    /// it is called.
    fn shows(&mut self, top: usize, id: &str, episodes: Vec<Episode>) -> Vec<(usize, String)> {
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
        let shows = shows.into_iter().map(|((name, year), mut episodes)| {
            let title = usual(episodes.iter().map(|e| &*e.show));
            // The one year that its names have, if they do.
            let mut only = years[&name].iter().copied();
            let only = only.next().filter(|_| only.next().is_none());
            let work = Work::new(Of::Show, title, year.or(only));
            for e in &mut episodes {
                let part = match (e.season, e.number) {
                    (Some(s), Some(n)) => Part::Episode(s, n),
                    (Some(s), None) => Part::Season(s),
                    (None, _) => Part::Whole,
                };
                e.item.about = work.as_ref().map(|w| Subject::new(w, part));
            }
            Show {
                name,
                year,
                work,
                most: episodes.len(),
                episodes,
            }
        });
        let space = self.index.nodes[top].space;
        let mut all = Vec::new();
        let mut every = Vec::new();
        for show in self.one_of_each(shows.collect()) {
            let Show { name, year, .. } = show;
            let title = usual(show.episodes.iter().map(|e| &*e.show));
            let title = year.map_or_else(|| title.to_owned(), |y| format!("{title} ({y})"));
            let of = |part| show.work.as_ref().map(|w| Subject::new(w, part));
            let episodes = show.episodes;
            let what = format!("show {name} {}", year.unwrap_or_default());
            let show_id = format!("{id}.s{}", self.hash(&what, 8));
            let show = self.shelf(space, Some(top), show_id.clone(), title.clone());
            self.index.nodes[show].about = of(Part::Whole);
            all.push((natural_title(&title), show));
            // The specials come after the seasons, and what is of no season last.
            let mut seasons: BTreeMap<(u8, u32), Vec<Episode>> = BTreeMap::new();
            for e in episodes {
                let place = match e.season {
                    Some(0) => (1, 0),
                    Some(n) => (0, n),
                    None => (2, 0),
                };
                seasons.entry(place).or_default().push(e);
            }
            // The only season needs no folder: its episodes are right in the show's.
            let only = seasons.len() == 1;
            let mut children = Vec::new();
            for ((kind, n), episodes) in seasons {
                let name = match kind {
                    0 => format!("Season {n}"),
                    1 => "Specials".to_owned(),
                    _ => "Other".to_owned(),
                };
                let full = format!("{title} {name}");
                let at = if only {
                    show
                } else {
                    let season = format!("{show_id}.{kind}.{n}");
                    let at = self.shelf(space, Some(show), season, name);
                    self.index.nodes[at].about = of(match kind {
                        2 => Part::Whole,
                        _ => Part::Season(n),
                    });
                    children.push(at);
                    at
                };
                let items = self.same_episodes((kind < 2).then_some(n), episodes);
                self.items(at, id, Some(&title), items);
                every.push((at, full));
            }
            if !only {
                self.put(show, children);
            }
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
    // Of two as common, rather not the one in capitals.
    let small = |s: &str| s.chars().any(char::is_lowercase);
    let most = count.into_iter().rev().max_by_key(|&(s, n)| (n, small(s)));
    most.map_or("", |(s, _)| s)
}

fn with_year(n: &Name) -> String {
    match n.year {
        Some(y) => format!("{} ({y})", n.title),
        None => n.title.clone(),
    }
}

fn film_title(n: &Name) -> String {
    let mut title = with_year(n);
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
        edition: String::new(),
        year: None,
        about: None,
        same: None,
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
        Some((format!("{of}{e}"), n.rest.clone()))
    };
    let named = says(file).or_else(|| says(torrent).filter(|_| alone));
    let number = |n: &Name| episode_number(n.show.as_ref()?.episode.as_ref()?);
    let number = number(file).or_else(|| number(torrent).filter(|_| alone));
    let extra = named.is_none();
    let own = named.as_ref();
    let own = own.map(|(code, title)| format!("{code} {title}").trim_end().to_owned());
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
        named,
        item,
    }
}
