//! Whether a proxy can be reached, by what happened to the connections that were made to it.
//! Nothing is sent to find out.

use apitorrent_text::{Text, text};
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Given up on after this long, a connection counts as failed. Before, whoever wanted it may
/// have had another reason.
const PATIENCE: Duration = Duration::from_secs(5);

/// How the last connection to a proxy went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Reached {
    /// Nothing has gone through it yet.
    #[default]
    Unknown,
    Yes,
    /// Why not.
    No(Text),
}

/// Remembers how the last connection to a proxy went. Clones share what they know.
#[derive(Clone, Default)]
pub struct Health(Arc<Mutex<Reached>>);

/// It says nothing about which proxy it is, so it doesn't tell two apart.
impl PartialEq for Health {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Health {}

impl fmt::Debug for Health {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl Health {
    pub fn get(&self) -> Reached {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, reached: Reached) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = reached;
    }

    pub(crate) fn failed(&self, why: Text) {
        self.set(Reached::No(why));
    }

    pub(crate) fn attempt(&self) -> Attempt<'_> {
        Attempt {
            health: self,
            began: Some(Instant::now()),
        }
    }
}

/// A connection being made. Dropped before it is done, it was given up on.
pub(crate) struct Attempt<'a> {
    health: &'a Health,
    /// `None` once it is done.
    began: Option<Instant>,
}

impl Attempt<'_> {
    pub(crate) fn done(mut self, failure: Option<&io::Error>) {
        self.began = None;
        self.health.set(match failure {
            None => Reached::Yes,
            Some(e) => Reached::No(Text::from(e)),
        });
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.began.is_some_and(|b| b.elapsed() >= PATIENCE) {
            self.health.failed(text!("it doesn't answer"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_how_the_last_one_went() {
        let health = Health::default();
        let same = health.clone();
        assert_eq!(health.get(), Reached::Unknown);
        health.attempt().done(None);
        assert_eq!(same.get(), Reached::Yes);
        drop(health.attempt());
        assert_eq!(same.get(), Reached::Yes, "given up on at once");
        let long_ago = Instant::now().checked_sub(PATIENCE).unwrap();
        drop(Attempt {
            health: &health,
            began: Some(long_ago),
        });
        assert_eq!(same.get(), Reached::No(text!("it doesn't answer")));
    }
}
