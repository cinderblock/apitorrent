//! Whether someone is watching or downloading a file from this server, so that an update can
//! restart it when nobody is.
//!
//! Whatever sends a file to a person holds a [`Use`] while it does. `BitTorrent` peers don't
//! count: a server that seeds always has some, and they come back by themselves.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use crate::Core;

/// How long nothing was sent when it is quiet. A paused TV may drop its connection, so the end
/// of one says little.
pub const QUIET: Duration = Duration::from_mins(10);
/// How long a restart waits for that. Afterwards, any moment when nothing is sent will do.
pub const LONGEST_WAIT: Duration = Duration::from_hours(24);
/// How often a waiting restart looks, besides whenever something ends.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// Who was told that a restart is fine makes it within this time.
const RESTARTS_WITHIN: Duration = Duration::from_mins(2);

/// What is being sent to people now. Cheap to clone; clones are the same one.
#[derive(Debug, Clone)]
pub struct InUse(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    now: Mutex<Now>,
    ended: Notify,
}

#[derive(Debug)]
struct Now {
    next: u64,
    /// When each last sent something.
    open: HashMap<u64, Instant>,
    /// When the last one ended, or the server started: what was before that, it can't know.
    ended: Instant,
    /// When a program that wants to restart the server was last told that it may.
    allowed: Option<Instant>,
}

/// Held while a file goes out.
#[derive(Debug)]
pub struct Use {
    all: InUse,
    id: u64,
}

/// Why a restart should wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotYet {
    /// Something is being sent.
    InUse,
    /// Nothing is, but only since a moment ago. This is what is left of [`QUIET`].
    JustEnded(Duration),
}

impl Default for InUse {
    fn default() -> Self {
        Self(Arc::new(Inner {
            now: Mutex::new(Now {
                next: 0,
                open: HashMap::new(),
                ended: Instant::now(),
                allowed: None,
            }),
            ended: Notify::new(),
        }))
    }
}

impl InUse {
    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.0.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something starts to go out.
    pub fn start(&self) -> Use {
        let mut now = self.lock();
        let id = now.next;
        now.next += 1;
        now.open.insert(id, Instant::now());
        drop(now);
        Use {
            all: self.clone(),
            id,
        }
    }

    /// Whether anything is being sent, or could go on: a paused film whose player holds on to
    /// its connection counts too.
    pub fn is_open(&self) -> bool {
        !self.lock().open.is_empty()
    }

    /// Whether a restart that has waited for `waited` may happen now.
    pub fn may_restart(&self, waited: Duration) -> Result<(), NotYet> {
        let now = self.lock();
        if waited >= LONGEST_WAIT {
            // A forgotten tab may hold on to its connection for good.
            let sends = now.open.values().any(|sent| sent.elapsed() < QUIET);
            return if sends { Err(NotYet::InUse) } else { Ok(()) };
        }
        if !now.open.is_empty() {
            return Err(NotYet::InUse);
        }
        match QUIET.checked_sub(now.ended.elapsed()) {
            None | Some(Duration::ZERO) => Ok(()),
            Some(left) => Err(NotYet::JustEnded(left)),
        }
    }

    /// Someone who asked for a restart was told to go ahead.
    pub fn restart_allowed(&self) {
        self.lock().allowed = Some(Instant::now());
    }

    /// Whether a stop now is part of a restart that was just allowed.
    pub fn restarts_now(&self) -> bool {
        let allowed = self.lock().allowed;
        allowed.is_some_and(|at| at.elapsed() < RESTARTS_WITHIN)
    }

    /// Wait until a restart that has been due since `since` may happen.
    pub async fn quiet(&self, since: Instant) {
        loop {
            // Listen before looking, so that nothing ends unnoticed in between.
            let mut ended = std::pin::pin!(self.0.ended.notified());
            ended.as_mut().enable();
            if self.may_restart(since.elapsed()).is_ok() {
                return;
            }
            tokio::select! {
                () = ended => {}
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
        }
    }
}

impl Use {
    /// More of it went out.
    pub fn sent(&self) {
        self.all.lock().open.insert(self.id, Instant::now());
    }
}

impl Drop for Use {
    fn drop(&mut self) {
        let mut now = self.all.lock();
        now.open.remove(&self.id);
        now.ended = Instant::now();
        drop(now);
        self.all.0.ended.notify_waiters();
    }
}

/// The key that programs on this machine show to ask whether a restart is fine. Only who may
/// read the data directory has it. Behind a reverse proxy on the same machine, every request
/// comes from there, so an address says nothing.
#[derive(Debug, Default)]
pub(crate) struct LocalKey(OnceLock<String>);

/// Where the key is kept.
pub fn local_key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("local-key")
}

impl Core {
    /// What is being sent to people.
    pub fn sending(&self) -> &InUse {
        &self.inner.in_use
    }

    /// Write a new key for programs on this machine (see [`local_key_file`]).
    pub fn make_local_key(&self) -> io::Result<()> {
        let key = hex::encode(rand::random::<[u8; 32]>());
        let path = local_key_file(&self.inner.config.data_dir);
        crate::automation::channel::write_private(&path, key.as_bytes())?;
        self.inner.local_key.0.get_or_init(|| key);
        Ok(())
    }

    pub fn is_local_key(&self, given: &str) -> bool {
        self.inner.local_key.0.get().is_some_and(|key| {
            aws_lc_rs::constant_time::verify_slices_are_equal(key.as_bytes(), given.as_bytes())
                .is_ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_mins(1);

    /// How long a restart due since `since` waits from now on, if it happens within `time`.
    async fn within(u: &InUse, since: Instant, time: Duration) -> Option<Duration> {
        let from = Instant::now();
        let quiet = tokio::time::timeout(time, u.quiet(since)).await;
        quiet.ok().map(|()| from.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_quiet_ten_minutes_after_the_start() {
        let u = InUse::default();
        assert_eq!(u.may_restart(Duration::ZERO), Err(NotYet::JustEnded(QUIET)));
        tokio::time::advance(QUIET).await;
        assert_eq!(u.may_restart(Duration::ZERO), Ok(()));
        // And then there is nothing to wait for.
        let at_once = within(&u, Instant::now(), MINUTE).await;
        assert_eq!(at_once, Some(Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_holds_the_restart_and_quiet_lets_it_go() {
        let u = InUse::default();
        tokio::time::advance(QUIET).await;
        let film = u.start();
        let since = Instant::now();
        assert_eq!(within(&u, since, 120 * MINUTE).await, None);
        assert_eq!(u.may_restart(since.elapsed()), Err(NotYet::InUse));
        drop(film);
        assert!(!u.is_open());
        let took = within(&u, since, 60 * MINUTE).await.unwrap();
        assert!(took >= QUIET && took <= QUIET + LOOK_EVERY, "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_is_a_restart_soon_after_it_was_allowed() {
        let u = InUse::default();
        assert!(!u.restarts_now());
        u.restart_allowed();
        tokio::time::advance(MINUTE).await;
        assert!(u.restarts_now());
        tokio::time::advance(MINUTE).await;
        assert!(!u.restarts_now());
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_stream_starts_the_clock_again() {
        let u = InUse::default();
        let since = Instant::now();
        drop(u.start());
        assert_eq!(within(&u, since, 9 * MINUTE).await, None);
        // A player often has several connections, and another may outlast this one.
        let (one, other) = (u.start(), u.start());
        drop(one);
        assert_eq!(within(&u, since, 30 * MINUTE).await, None);
        drop(other);
        assert_eq!(within(&u, since, 9 * MINUTE).await, None);
        assert!(within(&u, since, 2 * MINUTE).await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_day_the_next_free_moment_will_do() {
        let u = InUse::default();
        let since = Instant::now();
        let film = u.start();
        while since.elapsed() < LONGEST_WAIT + 60 * MINUTE {
            film.sent();
            assert_eq!(within(&u, since, MINUTE).await, None);
        }
        let waiting = {
            let u = u.clone();
            tokio::spawn(async move { u.quiet(since).await })
        };
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        let ended = Instant::now();
        drop(film);
        waiting.await.unwrap();
        assert_eq!(ended.elapsed(), Duration::ZERO, "at once");
    }

    #[tokio::test(start_paused = true)]
    async fn a_forgotten_tab_does_not_hold_it_for_good() {
        let u = InUse::default();
        let since = Instant::now();
        let tab = u.start();
        assert_eq!(
            within(&u, since, LONGEST_WAIT.saturating_sub(MINUTE)).await,
            None
        );
        // Someone goes on watching just then.
        tab.sent();
        assert_eq!(within(&u, since, QUIET.saturating_sub(MINUTE)).await, None);
        assert!(within(&u, since, 2 * MINUTE).await.is_some());
        assert!(u.is_open());
    }
}
