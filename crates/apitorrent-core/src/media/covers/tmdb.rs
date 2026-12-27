//! Asking The Movie Database (TMDB), and telling which of its answers is the title in a file's
//! name. No picture is better than a wrong one.

use apitorrent_text::{Text, text};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::Duration;

use apitorrent_dlna::criteria::plain;
use apitorrent_tracker::reqwest::header::{ACCEPT, AUTHORIZATION, HeaderValue, RETRY_AFTER};
use apitorrent_tracker::reqwest::{Method, Request, Response, StatusCode};
use apitorrent_tracker::{Client, Http};
use bytes::Bytes;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::Url;

use super::titles::{Kind, Known, Remote, Season, Wanted, Work};

const API: &str = "https://api.themoviedb.org/3";
const IMAGES: &str = "https://image.tmdb.org/t/p";
/// The answers are far smaller. Pictures too.
const MAX_ANSWER: usize = 8 << 20;
/// How often it is asked once more when it says that this was too much.
const TRIES: usize = 6;
const LONGEST_WAIT: Duration = Duration::from_mins(1);

/// Where to ask. Tests have their own.
#[derive(Debug, Clone)]
pub(super) struct At {
    pub api: String,
    pub images: String,
}

impl Default for At {
    fn default() -> Self {
        Self {
            api: API.to_owned(),
            images: IMAGES.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// The token isn't accepted.
    Refused,
    /// It may work later.
    Later(Text),
}

#[derive(Debug, Clone)]
pub(super) struct Tmdb {
    pub http: Http,
    pub at: At,
    pub token: String,
}

/// One title a search found.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Hit {
    id: u64,
    #[serde(alias = "name")]
    title: String,
    #[serde(alias = "original_name")]
    original_title: String,
    /// `2026-12-25`, or nothing.
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    poster_path: Option<String>,
    popularity: f64,
    /// How many people rated it.
    vote_count: u32,
    /// It came out somewhere in the year that was asked for, and not only on its first date.
    #[serde(skip)]
    in_year: bool,
    origin_country: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Hits {
    results: Vec<Hit>,
}

#[derive(Debug, Deserialize)]
struct ShowSeasons {
    #[serde(default)]
    seasons: Vec<ShowSeason>,
}

#[derive(Debug, Deserialize)]
struct ShowSeason {
    season_number: u32,
    poster_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Episodes {
    #[serde(default)]
    episodes: Vec<Episode>,
}

#[derive(Debug, Deserialize)]
struct Episode {
    episode_number: u32,
    still_path: Option<String>,
}

/// A picture's name, from its path: `/a1B2.jpg`. It becomes part of addresses here.
fn picture(path: Option<String>) -> Option<String> {
    let path = path?;
    let name = path.strip_prefix('/')?;
    let stem = name.strip_suffix(".jpg")?;
    let fits = (1..=100).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_alphanumeric());
    fits.then(|| name.to_owned())
}

/// So many people rated a title that is known.
const KNOWN: u32 = 50;

/// How well a title found is the one in a name. The first is the best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// The same name and year.
    Same,
    /// The same name, a year apart: a film's may be that of a festival, or of another country.
    YearApart,
    /// The same name, of a film that also came out in that year. It may be the one that was made
    /// again then: `Mulan`.
    CameOut,
    /// The same name and year, but few know it.
    Unknown,
    /// The same name, a year apart, and few know it.
    UnknownYearApart,
    /// The only show of that name. The year may be that of its season.
    OnlyShow,
    /// A known one, with a longer or a shorter name.
    Longer,
    /// The only known one that TMDB finds for these words. It knows titles in other languages.
    OnlyKnown,
}

/// A title to search for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Query {
    title: String,
    year: Option<u16>,
    /// Where a show has to be from: `Ghosts US`.
    country: Option<&'static str>,
    /// Nothing but this very name will do.
    exact: bool,
}

/// What an edition is called behind its title.
const EDITIONS: [&str; 14] = [
    "cut",
    "directors",
    "director's",
    "edition",
    "extended",
    "final",
    "hybrid",
    "proper",
    "remastered",
    "repack",
    "restored",
    "theatrical",
    "uncut",
    "unrated",
];

/// What a title may be called there: all of it, each side of an "aka", without what the edition
/// is called, and a show without the country behind its name.
fn queries(work: &Work) -> Vec<Query> {
    let words: Vec<&str> = work.title.split_whitespace().collect();
    let whole = |title: String| Query {
        title,
        year: work.year,
        country: None,
        exact: false,
    };
    let mut all = vec![whole(work.title.clone())];
    if let Some(at) = words.iter().position(|w| w.eq_ignore_ascii_case("aka")) {
        for side in [&words[..at], &words[at + 1..]] {
            if !side.is_empty() {
                all.push(whole(side.join(" ")));
            }
        }
    }
    let edition = |w: &&&str| EDITIONS.contains(&w.to_lowercase().as_str());
    let behind = words.iter().rev().take_while(edition).count();
    if (1..words.len()).contains(&behind) {
        all.push(whole(words[..words.len() - behind].join(" ")));
    }
    // It finds `Alps & Sea` for films with an "and", but not for shows.
    if work.kind == Kind::Show && work.title.contains(" and ") {
        all.push(whole(work.title.replace(" and ", " & ")));
    }
    if work.kind == Kind::Show
        && let [before @ .., last] = &words[..]
        && !before.is_empty()
    {
        let country = match last.trim_matches(['(', ')', '[', ']']) {
            "US" => Some("US"),
            "UK" | "GB" => Some("GB"),
            "AU" => Some("AU"),
            "NZ" => Some("NZ"),
            "CA" => Some("CA"),
            "DK" => Some("DK"),
            _ => None,
        };
        if country.is_some() {
            // One from elsewhere isn't it: `Ghosts` for `Ghosts US`.
            for q in &mut all {
                q.exact = true;
            }
            all.push(Query {
                country,
                ..whole(before.join(" "))
            });
        }
    }
    // `Alps 2099`: the year is part of the name.
    if let Some(year) = work.year {
        all.push(Query {
            year: None,
            exact: true,
            ..whole(format!("{} {year}", work.title))
        });
    }
    all
}

/// Two spellings of one title: `WALL·E` and `Wall-E`, `Spider-Man` and `Spiderman`.
fn same(a: &str, b: &str) -> bool {
    let letters = |s: &str| plain(s).replace(' ', "");
    let a = letters(a);
    !a.is_empty() && a == letters(b)
}

/// One is the start or the end of the other: `Birdman` and `Birdman or (The Unexpected Virtue…)`,
/// `The Witches` and `Roald Dahl's The Witches`. A single word is only looked for at the start.
fn longer(a: &str, b: &str) -> bool {
    let (a, b) = (plain(a), plain(b));
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let start = long
        .strip_prefix(&short)
        .is_some_and(|r| r.starts_with(' '));
    let end = long.strip_suffix(&short).is_some_and(|r| r.ends_with(' '));
    short.len() >= 4 && (start || (end && short.contains(' ')))
}

/// Which of the titles found is meant.
fn best<'a>(work: &Work, query: &Query, hits: &'a [Hit]) -> Option<(Match, &'a Hit)> {
    let film = work.kind == Kind::Film;
    let named = |h: &Hit, is: fn(&str, &str) -> bool| {
        is(&query.title, &h.title) || is(&query.title, &h.original_title)
    };
    let is_known = |h: &Hit| h.vote_count >= KNOWN;
    let only_show = !film && hits.iter().filter(|h| named(h, same)).count() == 1;
    // How many years apart they are.
    let apart = |h: &Hit| {
        let released = h.release_date.as_deref().and_then(|d| d.get(..4));
        let released: Option<u16> = released.and_then(|y| y.parse().ok());
        match query.year {
            None => 0,
            Some(y) => released.map_or(u16::MAX, |r| r.abs_diff(y)),
        }
    };
    let came_out = |h: &Hit| apart(h) == 0 || (film && h.in_year);
    let of_year: Vec<&Hit> = hits.iter().filter(|h| came_out(h)).collect();
    let several_words = plain(&query.title).contains(' ');
    let only_known =
        several_words && of_year.len() <= 3 && of_year.iter().filter(|h| is_known(h)).count() == 1;
    let rank = |h: &Hit| {
        let (apart, known) = (apart(h), is_known(h));
        if named(h, same) {
            return match apart {
                0 if known || query.year.is_none() => Some(Match::Same),
                1 if known => Some(Match::YearApart),
                _ if known && came_out(h) => Some(Match::CameOut),
                0 => Some(Match::Unknown),
                1 => Some(Match::UnknownYearApart),
                _ => only_show.then_some(Match::OnlyShow),
            };
        }
        if query.exact || !known || !came_out(h) {
            return None;
        }
        if (several_words || query.year.is_some()) && named(h, longer) {
            return Some(Match::Longer);
        }
        only_known.then_some(Match::OnlyKnown)
    };
    let from_there = |h: &&Hit| {
        query
            .country
            .is_none_or(|c| h.origin_country.iter().any(|o| o == c))
    };
    let ranked = hits.iter().filter(from_there);
    let mut ranked: Vec<_> = ranked.filter_map(|h| Some((rank(h)?, h))).collect();
    ranked.sort_by(|(a, x), (b, y)| {
        let popular = y.popularity.partial_cmp(&x.popularity);
        a.cmp(b).then(popular.unwrap_or(Ordering::Equal))
    });
    ranked.first().copied()
}

fn lost(e: &(dyn std::error::Error + 'static)) -> Failed {
    Failed::Later(text!("couldn't reach TMDB ({why})", why = Text::of(e)))
}

async fn body(mut response: Response) -> Result<Bytes, Failed> {
    let mut all = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| lost(&e))? {
        if all.len() + chunk.len() > MAX_ANSWER {
            return Err(Failed::Later(text!("TMDB's answer is too large")));
        }
        all.extend_from_slice(&chunk);
    }
    Ok(all.into())
}

impl Tmdb {
    /// What is at `url`; `None` when there is no such thing.
    async fn fetch(&self, url: &Url, authorized: bool) -> Result<Option<Bytes>, Failed> {
        let ask = |client: Client| async move {
            let mut request = Request::new(Method::GET, url.clone());
            let headers = request.headers_mut();
            if authorized {
                let value = HeaderValue::try_from(format!("Bearer {}", self.token));
                let mut value = value.map_err(|_| Failed::Refused)?;
                value.set_sensitive(true);
                headers.insert(AUTHORIZATION, value);
                headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
            }
            let response = client.send(request).await.map_err(|e| lost(&e))?;
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                let after = response.headers().get(RETRY_AFTER);
                let after = after.and_then(|v| v.to_str().ok()?.parse().ok());
                return Ok(Err(Duration::from_secs(after.unwrap_or(5))));
            }
            if status.is_success() {
                return body(response).await.map(|b| Ok(Some(b)));
            }
            match status {
                StatusCode::NOT_FOUND => Ok(Ok(None)),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN if authorized => {
                    Err(Failed::Refused)
                }
                _ => Err(Failed::Later(text!(
                    "TMDB returned error {status}",
                    status = status.as_u16()
                ))),
            }
        };
        for _ in 0..TRIES {
            match self.http.run(ask).await.map_err(|e| lost(&e))?? {
                Ok(found) => return Ok(found),
                Err(wait) => {
                    tokio::time::sleep(wait.clamp(Duration::from_secs(1), LONGEST_WAIT)).await;
                }
            }
        }
        Err(Failed::Later(text!(
            "TMDB returned error {status}",
            status = 429
        )))
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, Failed> {
        let url = Url::parse_with_params(&format!("{}{path}", self.at.api), query);
        let url = url.map_err(|e| lost(&e))?;
        let Some(body) = self.fetch(&url, true).await? else {
            return Ok(None);
        };
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| Failed::Later(text!("couldn't read TMDB's answer")))
    }

    async fn search(&self, work: &Work) -> Result<Option<Hit>, Failed> {
        let path = match work.kind {
            Kind::Film => "/search/movie",
            Kind::Show => "/search/tv",
        };
        let mut found: Option<(Match, Hit)> = None;
        for query in queries(work) {
            let mut hits: Vec<Hit> = Vec::new();
            // First those of the year: a common title has very many.
            let year = query.year.map(|y| y.to_string());
            for year in year.as_deref().map(Some).into_iter().chain([None]) {
                let mut asked = vec![("query", query.title.as_str())];
                asked.extend(year.map(|y| ("year", y)));
                let more: Option<Hits> = self.get(path, &asked).await?;
                for mut hit in more.map_or_else(Vec::new, |h| h.results) {
                    if hits.iter().all(|h| h.id != hit.id) {
                        hit.in_year = year.is_some();
                        hits.push(hit);
                    }
                }
                let Some((how, hit)) = best(work, &query, &hits) else {
                    continue;
                };
                if how == Match::Same {
                    return Ok(Some(hit.clone()));
                }
                if found.as_ref().is_none_or(|(before, _)| how < *before) {
                    found = Some((how, hit.clone()));
                }
            }
            // Other names are for when this one isn't there.
            if found.as_ref().is_some_and(|(how, _)| *how < Match::Longer) {
                break;
            }
        }
        Ok(found.map(|(_, hit)| hit))
    }

    /// Ask for what is due of a title. `None` when nothing is.
    pub async fn look_up(
        &self,
        wanted: &Wanted,
        known: Option<Known>,
        now: i64,
    ) -> Result<Option<Known>, Failed> {
        let mut known = match known {
            Some(k) if !k.is_due(wanted, now) => {
                if k.due_seasons(wanted, now).is_empty() {
                    return Ok(None);
                }
                k
            }
            before => self.title(&wanted.work, before, now).await?,
        };
        let Some(id) = known.id else {
            return Ok(Some(known));
        };
        for n in known.due_seasons(wanted, now) {
            let path = format!("/tv/{id}/season/{n}");
            let found: Option<Episodes> = self.get(&path, &[]).await?;
            let episodes = found.map_or_else(Vec::new, |f| f.episodes);
            let stills = episodes
                .into_iter()
                .filter_map(|e| Some((e.episode_number, picture(e.still_path)?)));
            if let Some(season) = known.seasons.get_mut(&n) {
                season.stills = stills.collect();
                season.at = Some(now);
            }
        }
        Ok(Some(known))
    }

    /// The title itself, and which seasons a show has. What is known of their episodes stays.
    async fn title(&self, work: &Work, before: Option<Known>, now: i64) -> Result<Known, Failed> {
        let Some(hit) = self.search(work).await? else {
            return Ok(Known {
                at: now,
                ..Known::default()
            });
        };
        let mut seasons = BTreeMap::new();
        if work.kind == Kind::Show {
            let found: Option<ShowSeasons> = self.get(&format!("/tv/{}", hit.id), &[]).await?;
            let mut before = before.filter(|b| b.id == Some(hit.id)).unwrap_or_default();
            for s in found.map_or_else(Vec::new, |f| f.seasons) {
                let mut season: Season =
                    before.seasons.remove(&s.season_number).unwrap_or_default();
                season.poster = picture(s.poster_path);
                seasons.insert(s.season_number, season);
            }
        }
        Ok(Known {
            at: now,
            id: Some(hit.id),
            poster: picture(hit.poster_path),
            seasons,
        })
    }

    /// A picture, in one of the two sizes that players are told of.
    pub async fn picture(&self, p: &Remote, small: bool) -> Result<Option<Bytes>, Failed> {
        let size = match (p.still, small) {
            (_, true) => "w92",
            (false, false) => "w500",
            (true, false) => "w300",
        };
        let url = Url::parse(&format!("{}/{size}/{}", self.at.images, p.name));
        // It is public, and on another server than the one the token is for.
        self.fetch(&url.map_err(|e| lost(&e))?, false).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(kind: Kind, title: &str, year: Option<u16>) -> std::sync::Arc<Work> {
        Work::new(kind, title, year).unwrap()
    }

    fn hit(id: u64, title: &str, released: &str, popularity: f64) -> Hit {
        Hit {
            id,
            title: title.into(),
            release_date: Some(released.into()),
            popularity,
            vote_count: 100,
            origin_country: vec!["US".into()],
            ..Hit::default()
        }
    }

    /// The id of the one that is meant, if each query found all of these.
    fn meant(w: &Work, hits: &[Hit]) -> Option<u64> {
        let all = queries(w).into_iter();
        let all = all.filter_map(|q| best(w, &q, hits).map(|(how, h)| (how, h.id)));
        all.min_by_key(|(how, _)| *how).map(|(_, id)| id)
    }

    #[test]
    fn films() {
        let hits = [
            hit(1, "The Alps", "2020-03-01", 5.0),
            hit(2, "The Alps", "1998-03-01", 90.0),
            hit(3, "The Alps", "2019-12-30", 80.0),
            hit(4, "The Alps Making-Of", "2020-03-01", 99.0),
            hit(5, "Älps·E", "2011-01-01", 1.0),
            hit(
                6,
                "Peak or (The Unexpected Virtue of Snow)",
                "2014-01-01",
                1.0,
            ),
            hit(7, "Snow", "2030-01-01", 1.0),
            hit(8, "Undated", "", 1.0),
        ];
        for (title, year, is) in [
            ("The Alps", Some(2020), Some(1)),
            ("The Alps", Some(1998), Some(2)),
            ("The Alps", Some(1999), Some(2)),
            // Without a year, the one most people mean.
            ("The Alps", None, Some(2)),
            ("The Alps", Some(1950), None),
            ("Alps-E", Some(2011), Some(5)),
            ("Peak", Some(2014), Some(6)),
            ("Peak", Some(2015), None),
            ("Peak", None, None),
            ("Neve AKA Snow", Some(2030), Some(7)),
            ("Undated", Some(2020), None),
            ("Holiday", Some(2020), None),
        ] {
            let w = work(Kind::Film, title, year);
            assert_eq!(meant(&w, &hits), is, "{title} {year:?}");
        }
    }

    #[test]
    fn known_ones() {
        let few = |mut h: Hit| {
            h.vote_count = 3;
            h
        };
        let film = |title, year| work(Kind::Film, title, year);
        // Few know the one of the very year.
        let hits = [
            few(hit(1, "Echo", "2020-03-01", 9.0)),
            hit(2, "Echo", "2021-01-08", 1.0),
        ];
        assert_eq!(meant(&film("Echo", Some(2020)), &hits), Some(2));
        assert_eq!(meant(&film("Echo", Some(2020)), &hits[..1]), Some(1));
        // At a festival first, and in the cinemas years later.
        let mut hits = [hit(1, "Echo", "2023-01-08", 1.0)];
        assert_eq!(meant(&film("Echo", Some(2020)), &hits), None);
        hits[0].in_year = true;
        assert_eq!(meant(&film("Echo", Some(2020)), &hits), Some(1));
        // Made again in the year that the first one was shown again.
        let mut hits = [
            hit(1, "Echo", "1998-01-08", 9.0),
            hit(2, "Echo", "2020-01-08", 1.0),
        ];
        hits[0].in_year = true;
        assert_eq!(meant(&film("Echo", Some(2020)), &hits), Some(2));
        // A longer name, but not of one that few know, or for a single word at its end.
        let hits = [
            few(hit(1, "The Echo of Snow", "2020-01-01", 9.0)),
            hit(2, "Jo Doe's The Echo", "2020-01-01", 1.0),
            hit(3, "Another", "2020-01-01", 1.0),
        ];
        assert_eq!(meant(&film("The Echo", Some(2020)), &hits), Some(2));
        assert_eq!(meant(&film("Echo", Some(2020)), &hits), None);
        // Found by its title in another language.
        let hits = [hit(1, "Snow Princess", "1997-01-01", 9.0)];
        assert_eq!(meant(&film("Yuki Hime", Some(1997)), &hits), Some(1));
        assert_eq!(meant(&film("Yuki Hime", Some(1990)), &hits), None);
        assert_eq!(meant(&film("Yuki", Some(1997)), &hits), None);
    }

    #[test]
    fn what_is_asked() {
        let asked = |w: &Work| -> Vec<String> {
            let all = queries(w).into_iter();
            all.map(|q| format!("{} | {}", q.title, q.year.unwrap_or(0)))
                .collect()
        };
        let film = work(Kind::Film, "The Alps Hybrid REPACK", Some(2020));
        assert_eq!(
            asked(&film),
            [
                "The Alps Hybrid REPACK | 2020",
                "The Alps | 2020",
                "The Alps Hybrid REPACK 2020 | 0"
            ]
        );
        assert_eq!(asked(&work(Kind::Film, "Uncut", None)), ["Uncut | 0"]);
        let show = work(Kind::Show, "Alps and Sea", None);
        assert_eq!(asked(&show), ["Alps and Sea | 0", "Alps & Sea | 0"]);
        // The year is part of its name.
        let hits = [hit(1, "Alps 2099", "2026-01-01", 9.0)];
        let show = work(Kind::Show, "Alps", Some(2099));
        assert_eq!(meant(&show, &hits), Some(1));
    }

    #[test]
    fn shows() {
        let mut hits = vec![
            hit(1, "Ghosts", "2021-10-07", 50.0),
            hit(2, "Ghosts", "2019-04-15", 60.0),
            hit(3, "The Alps", "2015-01-01", 5.0),
        ];
        hits[1].origin_country = vec!["GB".into()];
        for (title, year, is) in [
            ("Ghosts US", None, Some(1)),
            ("Ghosts (UK)", None, Some(2)),
            ("Ghosts", Some(2021), Some(1)),
            ("Ghosts", Some(2024), None),
            // Its fourth season.
            ("The Alps", Some(2019), Some(3)),
            ("The Alps US", None, Some(3)),
            ("The Alps AU", None, None),
        ] {
            let w = work(Kind::Show, title, year);
            assert_eq!(meant(&w, &hits), is, "{title} {year:?}");
        }
    }

    #[test]
    fn answers() {
        let film = r#"{"results": [{"id": 5, "title": "A", "original_title": "B",
            "release_date": "2020-01-02", "poster_path": null, "popularity": 1.5, "x": 1}]}"#;
        let film: Hits = serde_json::from_str(film).unwrap();
        assert_eq!(film.results[0].original_title, "B");
        let show = r#"{"results": [{"id": 5, "name": "A", "original_name": "B",
            "first_air_date": "2020-01-02", "poster_path": "/a.jpg", "origin_country": ["US"]}]}"#;
        let show: Hits = serde_json::from_str(show).unwrap();
        assert_eq!(show.results[0].title, "A");
        assert_eq!(show.results[0].release_date.as_deref(), Some("2020-01-02"));
        for (path, name) in [
            ("/a1B2.jpg", Some("a1B2.jpg")),
            ("/../x.jpg", None),
            ("/a.svg", None),
            ("a.jpg", None),
            ("/.jpg", None),
        ] {
            assert_eq!(picture(Some(path.into())).as_deref(), name, "{path}");
        }
    }
}
