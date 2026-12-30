//! Films in Matroska (MKV) as MP4 too, for players that only know that ([`apitorrent_remux`]).

use std::collections::VecDeque;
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
