//! Which film or show a picture is wanted for, and what TMDB said about it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use apitorrent_dlna::criteria::plain;
use serde::{Deserialize, Serialize};

const DAY: i64 = 24 * 3600 * 1000;
/// How long an answer is good, in ms.
const GOOD_FOR: i64 = 90 * DAY;
/// What TMDB didn't have is asked for again after this long: a new film, or last night's episode.
const MISSING_FOR: i64 = 3 * DAY;
/// Nothing from TMDB may be kept for more than six months.
const KEPT_FOR: i64 = 150 * DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::media) enum Kind {
    Film,
    Show,
}

/// A film or a show, as its files' names have it.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::media) struct Work {
    pub kind: Kind,
    pub title: String,
    pub year: Option<u16>,
    /// The same for every spelling of the title.
    pub key: String,
}

impl Work {
    /// `None` when the title has nothing to look for.
    pub fn new(kind: Kind, title: &str, year: Option<u16>) -> Option<Arc<Self>> {
        let name = plain(title);
        let what = match kind {
            Kind::Film => "film",
            Kind::Show => "show",
        };
        (!name.is_empty()).then(|| {
            Arc::new(Self {
                kind,
                title: title.to_owned(),
                year,
                key: format!("{what} {} {name}", year.unwrap_or_default()),
            })
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::media) enum Part {
    Whole,
    Season(u32),
    Episode(u32, u32),
}

impl Part {
    fn season(self) -> Option<u32> {
        match self {
            Self::Whole => None,
            Self::Season(s) | Self::Episode(s, _) => Some(s),
        }
    }
}

/// What a folder or a file is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::media) struct Subject {
    pub work: Arc<Work>,
    pub part: Part,
}

impl Subject {
    pub fn new(work: &Arc<Work>, part: Part) -> Self {
        Self {
            work: work.clone(),
            part,
        }
    }

    /// What a folder with both of these in it is of.
    pub fn with(&self, other: &Self) -> Option<Self> {
        if self.work.key != other.work.key {
            return None;
        }
        let part = match (self.part.season(), other.part.season()) {
            _ if self.part == other.part => self.part,
            (Some(a), Some(b)) if a == b => Part::Season(a),
            _ => Part::Whole,
        };
        Some(Self::new(&self.work, part))
    }
}

/// A film or a show to look for, and which of its episodes there are.
#[derive(Debug, Clone)]
pub(in crate::media) struct Wanted {
    pub work: Arc<Work>,
    pub seasons: BTreeMap<u32, BTreeSet<u32>>,
}

/// All that these are of, each film and show once.
pub(in crate::media) fn wanted<'a>(all: impl Iterator<Item = &'a Subject>) -> Vec<Wanted> {
    let mut found: BTreeMap<&str, Wanted> = BTreeMap::new();
    for s in all {
        let w = found.entry(&s.work.key).or_insert_with(|| Wanted {
            work: s.work.clone(),
            seasons: BTreeMap::new(),
        });
        if let Some(season) = s.part.season() {
            let episodes = w.seasons.entry(season).or_default();
            if let Part::Episode(_, e) = s.part {
                episodes.insert(e);
            }
        }
    }
    found.into_values().collect()
}

/// What TMDB has of a title. Pictures are named as there, without the slash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Known {
    /// When it was asked, in ms since the Unix epoch.
    pub at: i64,
    /// `None`: it has no such title.
    pub id: Option<u64>,
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seasons: BTreeMap<u32, Season>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Season {
    pub poster: Option<String>,
    /// When it was asked for the episodes; `None` before.
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stills: BTreeMap<u32, String>,
}

impl Known {
    /// Whether to ask for the title.
    pub fn is_due(&self, wanted: &Wanted, now: i64) -> bool {
        let lacks = self.id.is_none()
            || self.poster.is_none()
            || wanted.seasons.keys().any(|s| !self.seasons.contains_key(s));
        now - self.at > if lacks { MISSING_FOR } else { GOOD_FOR }
    }

    /// The seasons whose episodes to ask for.
    pub fn due_seasons(&self, wanted: &Wanted, now: i64) -> Vec<u32> {
        let due = |(n, episodes): (&u32, &BTreeSet<u32>)| {
            let season = self.seasons.get(n)?;
            let lacks = episodes.iter().any(|e| !season.stills.contains_key(e));
            let good_for = if lacks { MISSING_FOR } else { GOOD_FOR };
            let old = season.at.is_none_or(|at| now - at > good_for);
            (old && !episodes.is_empty()).then_some(*n)
        };
        wanted.seasons.iter().filter_map(due).collect()
    }
}

/// A picture on TMDB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::media) struct Remote {
    pub name: String,
    /// A frame of an episode, and not a poster.
    pub still: bool,
}

/// What is known of all titles.
#[derive(Debug, Default)]
pub(in crate::media) struct Titles {
    /// Pictures from TMDB are shown.
    pub(super) on: bool,
    pub(super) known: HashMap<String, Known>,
}

impl Titles {
    /// With these numbers on TMDB, for tests.
    #[cfg(test)]
    pub fn numbered(all: &[(&str, u64)]) -> Self {
        let known = |&(key, id): &(&str, u64)| {
            let id = Some(id);
            (
                key.to_owned(),
                Known {
                    id,
                    ..Known::default()
                },
            )
        };
        Self {
            on: true,
            known: all.iter().map(known).collect(),
        }
    }

    fn known(&self, s: &Subject) -> Option<&Known> {
        self.known.get(&s.work.key).filter(|_| self.on)
    }

    /// Its number on TMDB, which is the same for all its names.
    pub fn id(&self, work: &Work) -> Option<u64> {
        self.known.get(&work.key).filter(|_| self.on)?.id
    }

    /// The still of an episode.
    pub fn still(&self, s: &Subject) -> Option<Remote> {
        let Part::Episode(season, episode) = s.part else {
            return None;
        };
        let name = self.known(s)?.seasons.get(&season)?.stills.get(&episode)?;
        Some(Remote {
            name: name.clone(),
            still: true,
        })
    }

    /// The poster of a season, or else that of the film or show.
    pub fn poster(&self, s: &Subject) -> Option<Remote> {
        let known = self.known(s)?;
        let season = s.part.season().and_then(|n| known.seasons.get(&n));
        let name = season.and_then(|s| s.poster.as_ref());
        Some(Remote {
            name: name.or(known.poster.as_ref())?.clone(),
            still: false,
        })
    }

    pub(super) fn forget_old(&mut self, now: i64) {
        self.known.retain(|_, k| now - k.at < KEPT_FOR);
        for k in self.known.values_mut() {
            for s in k.seasons.values_mut() {
                if s.at.is_some_and(|at| now - at >= KEPT_FOR) {
                    s.at = None;
                    s.stills.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show() -> Arc<Work> {
        Work::new(Kind::Show, "The Alps", Some(2020)).unwrap()
    }

    #[test]
    fn a_folder_is_of_what_is_in_it() {
        let show = show();
        let with = |a, b| {
            let both = Subject::new(&show, a).with(&Subject::new(&show, b));
            both.unwrap().part
        };
        assert_eq!(
            with(Part::Episode(1, 2), Part::Episode(1, 3)),
            Part::Season(1)
        );
        assert_eq!(with(Part::Season(1), Part::Episode(1, 3)), Part::Season(1));
        assert_eq!(with(Part::Season(1), Part::Season(2)), Part::Whole);
        assert_eq!(with(Part::Whole, Part::Season(2)), Part::Whole);
        let same = Part::Episode(1, 2);
        assert_eq!(with(same, same), same);
        let film = Work::new(Kind::Film, "The Alps", Some(2020)).unwrap();
        let film = Subject::new(&film, Part::Whole);
        assert_eq!(film.with(&Subject::new(&show, Part::Whole)), None);
        assert_eq!(Work::new(Kind::Film, "...", None), None);
    }

    #[test]
    fn the_nearest_picture() {
        let show = show();
        let mut t = Titles {
            on: true,
            ..Titles::default()
        };
        let season = Season {
            poster: Some("season.jpg".into()),
            at: Some(0),
            stills: [(2, "still.jpg".to_owned())].into(),
        };
        let known = Known {
            at: 0,
            id: Some(7),
            poster: Some("show.jpg".into()),
            seasons: [(1, season)].into(),
        };
        t.known.insert(show.key.clone(), known);
        let of = |t: &Titles, part| {
            let s = Subject::new(&show, part);
            t.still(&s).or_else(|| t.poster(&s)).map(|r| r.name)
        };
        for (part, name) in [
            (Part::Whole, "show.jpg"),
            (Part::Season(1), "season.jpg"),
            (Part::Season(2), "show.jpg"),
            (Part::Episode(1, 2), "still.jpg"),
            (Part::Episode(1, 3), "season.jpg"),
        ] {
            assert_eq!(of(&t, part).as_deref(), Some(name));
        }
        t.on = false;
        assert_eq!(of(&t, Part::Whole), None);
    }

    #[test]
    fn a_number_for_all_names() {
        let mut t = Titles::default();
        let known = Known {
            id: Some(7),
            ..Known::default()
        };
        t.known.insert(show().key.clone(), known);
        assert_eq!(t.id(&show()), None, "turned off");
        t.on = true;
        assert_eq!(t.id(&show()), Some(7));
    }

    #[test]
    fn when_to_ask_again() {
        let subjects = [1, 2].map(|e| Subject::new(&show(), Part::Episode(1, e)));
        let all = wanted(subjects.iter());
        let [w] = &all[..] else { panic!("{all:?}") };
        let mut known = Known {
            at: 0,
            id: Some(7),
            poster: Some("a.jpg".into()),
            seasons: BTreeMap::new(),
        };
        // The season isn't there yet.
        assert!(!known.is_due(w, DAY) && known.is_due(w, 4 * DAY));
        assert!(known.due_seasons(w, DAY).is_empty());
        known.seasons.insert(1, Season::default());
        assert!(!known.is_due(w, 4 * DAY) && known.is_due(w, 91 * DAY));
        assert_eq!(known.due_seasons(w, DAY), [1]);
        let s = known.seasons.get_mut(&1).unwrap();
        s.at = Some(0);
        s.stills = [(1, "a.jpg".to_owned())].into();
        assert!(known.due_seasons(w, DAY).is_empty());
        assert_eq!(known.due_seasons(w, 4 * DAY), [1]);
        let s = known.seasons.get_mut(&1).unwrap();
        s.stills.insert(2, "b.jpg".into());
        assert!(known.due_seasons(w, 4 * DAY).is_empty());

        let mut t = Titles::default();
        t.known.insert("x".into(), known);
        t.forget_old(149 * DAY);
        assert_eq!(t.known.len(), 1);
        t.forget_old(150 * DAY);
        assert!(t.known.is_empty());
    }
}
