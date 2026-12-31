//! Films in Matroska (MKV) as MP4 too, for players that only know that ([`apitorrent_remux`]).

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use apitorrent_http::Contents;
use apitorrent_remux::{Error, Plan, Reader, Source, Unfit, VERSION};
use apitorrent_types::media::MediaEntry;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use tokio::sync::OnceCell;

/// Of this many films it is remembered how their MP4 is laid out. That takes some hundred kilobytes
/// for one.
const MOST: usize = 32;

/// Whether TVs are offered MKV films as MP4 too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mp4 {
    #[default]
    Off,
    /// As the second choice.
    Also,
    /// As the first choice, for players that look at no other.
    First,
}

impl Mp4 {
    /// As the setting calls it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Also => "also",
            Self::First => "first",
        }
    }
}

/// How MKV films are offered as MP4: to most players, and to those that need something else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offers {
    pub usual: Mp4,
    /// The first that a player is counts.
    pub players: Vec<Player>,
}

/// Some players, and what they are offered. One that is told apart by both its address and its name
/// has to have both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub address: Option<IpAddr>,
    /// A part of what it calls itself (`User-Agent`), in upper or lower case.
    pub name: Option<String>,
    pub mp4: Mp4,
}

impl Player {
    fn is(&self, address: IpAddr, name: &str) -> bool {
        let named = |n: &String| name.to_lowercase().contains(&n.to_lowercase());
        self.address.is_none_or(|a| a == address) && self.name.as_ref().is_none_or(named)
    }
}

impl Offers {
    /// To nobody.
    pub(crate) const NONE: Self = Self {
        usual: Mp4::Off,
        players: Vec::new(),
    };

    /// What a player is offered that has a setting of its own.
    pub(crate) fn own(&self, address: IpAddr, name: &str) -> Option<Mp4> {
        let its = self.players.iter().find(|p| p.is(address, name));
        its.map(|p| p.mp4)
    }

    /// Whether any player is offered them. Who asks for a film may be another than the one that saw
    /// the list: a phone can tell a TV what to play.
    pub(crate) fn to_anyone(&self) -> bool {
        let mut all = self.players.iter().map(|p| p.mp4).chain([self.usual]);
        all.any(|m| m != Mp4::Off)
    }
}

/// Whether a file is one that can be offered as MP4, as far as its name says.
pub(crate) fn is_for(entry: &MediaEntry) -> bool {
    let ending = entry.ending.as_deref();
    ending.is_some_and(|e| e.eq_ignore_ascii_case("mkv"))
}

/// A film that the MP4 is made from.
struct Film<C>(C);

impl<C: Contents> Source for Film<C> {
    type Error = C::Error;

    fn length(&self) -> u64 {
        self.0.length()
    }

    fn read(
        &mut self,
        from: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, C::Error>> + Send {
        self.0.read(from, len)
    }
}

/// The MP4 of a film.
pub(crate) struct Converted<C>(Reader<Film<C>>);

impl<C: Contents> Contents for Converted<C> {
    type Error = Error<C::Error>;

    fn length(&self) -> u64 {
        self.0.length()
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, Self::Error> {
        self.0.read(from, len).await
    }

    fn refusal(e: &Self::Error) -> Response {
        match e {
            Error::Source(e) => C::refusal(e),
            Error::Unfit(why) => {
                tracing::info!(%why, "can't offer a film as MP4");
                StatusCode::NOT_FOUND.into_response()
            }
        }
    }
}

type Looked = Arc<OnceCell<Result<Arc<Plan>, Unfit>>>;

/// A film: its id, and its size.
type Which = (String, u64);

/// How the MP4s of films are laid out, the ones asked for last at the end.
#[derive(Clone, Default)]
pub(crate) struct Plans(Arc<Mutex<VecDeque<(Which, Looked)>>>);

impl Plans {
    fn of(&self, which: Which) -> Looked {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let i = all.iter().position(|(w, _)| *w == which);
        let looked = i.and_then(|i| all.remove(i)).map(|(_, l)| l);
        let looked = looked.unwrap_or_default();
        all.push_back((which, looked.clone()));
        if all.len() > MOST {
            all.pop_front();
        }
        looked
    }

    /// How long a film's MP4 is, or that it can't be one. `None`: nobody has looked yet.
    pub fn known(&self, id: &str, size: u64) -> Option<Result<u64, Unfit>> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (_, looked) = all.iter().find(|((i, s), _)| i == id && *s == size)?;
        Some(looked.get()?.as_ref().map(|p| p.length()).map_err(|e| *e))
    }

    /// The MP4 of a film, and its `ETag`.
    pub async fn convert<C: Contents>(
        &self,
        id: &str,
        film: C,
    ) -> Result<(Converted<C>, String), Error<C::Error>> {
        let mut film = Film(film);
        let size = film.length();
        let looked = self.of((id.to_owned(), size));
        // What keeps the film from being read now says nothing about it.
        let plan = looked.get_or_try_init(async || match Plan::new(&mut film).await {
            Ok(plan) => Ok(Ok(Arc::new(plan))),
            Err(Error::Unfit(why)) => Ok(Err(why)),
            Err(e) => Err(e),
        });
        let plan = plan.await?.clone()?;
        let tag = format!("\"{id}-{size}-mp4-{VERSION}\"");
        Ok((Converted(Reader::new(plan, film)), tag))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_with_a_setting_of_their_own() {
        let player = |address: Option<&str>, name: Option<&str>, mp4| Player {
            address: address.map(|a| a.parse().unwrap()),
            name: name.map(str::to_owned),
            mp4,
        };
        let offers = Offers {
            usual: Mp4::Off,
            players: vec![
                player(Some("192.0.2.1"), Some("box"), Mp4::Also),
                player(None, Some("BOX/2"), Mp4::First),
                player(Some("192.0.2.1"), None, Mp4::Off),
            ],
        };
        let own = |address: &str, name| offers.own(address.parse().unwrap(), name);
        assert_eq!(own("192.0.2.1", "Some Box/2.1"), Some(Mp4::Also));
        assert_eq!(own("192.0.2.2", "Some Box/2.1"), Some(Mp4::First));
        assert_eq!(own("192.0.2.1", ""), Some(Mp4::Off));
        assert_eq!(own("192.0.2.2", "Some Box/1"), None);
        assert!(offers.to_anyone() && !Offers::NONE.to_anyone());
    }

    #[test]
    fn only_the_last_films_are_remembered() {
        let plans = Plans::default();
        let is_kept = |n: usize| {
            let all = plans.0.lock().unwrap();
            all.iter().any(|((_, size), _)| *size == n as u64)
        };
        let look = |n: usize| {
            let _ = plans.of(("a".into(), n as u64)).set(Err(Unfit::NoIndex));
        };
        (0..MOST).for_each(look);
        assert_eq!(plans.known("a", 0), Some(Err(Unfit::NoIndex)));
        assert_eq!(plans.known("b", 0), None);
        look(0);
        look(MOST);
        assert!(is_kept(0) && !is_kept(1) && is_kept(2) && is_kept(MOST));
    }
}
