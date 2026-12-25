//! The connections to the news servers, which all downloads share: a provider counts them per
//! account, whatever they are for.

use apitorrent_text::{Text, text};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, SemaphorePermit};

use crate::nntp::{Connection, NewsError, Route, Server};

/// The most servers, as articles keep track of who was asked in 64 bits.
pub const MAX_SERVERS: usize = 64;
/// The most connections to one server. Providers allow up to about 100.
pub const MAX_CONNECTIONS: usize = 500;
/// The first wait after a server failed. Doubles each time, up to [`LONGEST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_mins(5);
/// Connections lost in a row, with nothing received in between, before a server gets a rest.
const LOSSES: u32 = 3;
/// How long to make do with the connections there are when a server allows no more.
const CROWDED: Duration = Duration::from_secs(30);
/// How long a connection is kept that nobody uses.
const IDLE: Duration = Duration::from_secs(20);

/// A server, and how it is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub server: Server,
    /// The most connections at once.
    pub connections: usize,
    /// Servers with a lower number are asked first. The others only get asked for what those
    /// don't have.
    pub level: u32,
}

/// How to get to the servers, for one download.
#[derive(Debug, Clone)]
pub struct Way {
    /// Downloads that use the same network have the same tag, and share connections. One
    /// that has to use a certain interface never gets a connection made over another.
    pub tag: Arc<str>,
    pub route: Route,
}

#[derive(Debug)]
pub struct Pool {
    lines: Vec<Line>,
    first_wait: Duration,
}

/// One server's connections.
#[derive(Debug)]
struct Line {
    account: Account,
    /// One for each connection in use.
    slots: Semaphore,
    /// Not in use, oldest first. With those in use never more than the account allows.
    idle: Mutex<Vec<Idle>>,
    health: Mutex<Health>,
}

#[derive(Debug)]
struct Idle {
    tag: Arc<str>,
    connection: Connection,
    since: Instant,
}

#[derive(Debug, Default)]
struct Health {
    /// Failures in a row.
    failures: u32,
    /// Don't open more connections until then; those there are work.
    crowded: Option<Instant>,
    down: Option<Down>,
}

#[derive(Debug, Clone)]
struct Down {
    /// `None`: until someone changes something.
    until: Option<Instant>,
    why: NewsError,
}

/// A connection to use. Dropping it closes it.
#[derive(Debug)]
pub(crate) struct Lease<'a> {
    pub connection: Connection,
    line: &'a Line,
    tag: Arc<str>,
    _slot: SemaphorePermit<'a>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pool {
    /// Servers past the first [`MAX_SERVERS`] aren't used.
    pub fn new(accounts: Vec<Account>) -> Self {
        let lines = accounts.into_iter().take(MAX_SERVERS).map(|mut account| {
            account.connections = account.connections.clamp(1, MAX_CONNECTIONS);
            Line {
                slots: Semaphore::new(account.connections),
                idle: Mutex::default(),
                health: Mutex::default(),
                account,
            }
        });
        Self {
            lines: lines.collect(),
            first_wait: FIRST_WAIT,
        }
    }

    /// Wait less after a failure, for tests.
    #[cfg(test)]
    pub(crate) fn hasty(mut self) -> Self {
        self.first_wait = Duration::from_millis(20);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(crate) fn account(&self, server: usize) -> &Account {
        &self.lines[server].account
    }

    /// The servers that can be asked now, a bit for each.
    pub(crate) fn up(&self) -> u64 {
        let now = Instant::now();
        self.bits(|h| match &h.down {
            None => true,
            Some(down) => down.until.is_some_and(|t| t <= now),
        })
    }

    /// The servers that won't work until someone changes something, a bit for each.
    pub(crate) fn off(&self) -> u64 {
        self.bits(|h| h.down.as_ref().is_some_and(|d| d.until.is_none()))
    }

    fn bits(&self, is: impl Fn(&Health) -> bool) -> u64 {
        let lines = self.lines.iter().enumerate();
        lines.fold(0, |all, (n, line)| {
            all | (u64::from(is(&lock(&line.health))) << n)
        })
    }

    /// What is wrong with the first of `servers` that has a problem, worded for the user.
    pub(crate) fn why(&self, servers: u64) -> Option<Text> {
        let lines = self.lines.iter().enumerate();
        lines
            .filter(|(n, _)| servers >> n & 1 == 1)
            .find_map(|(_, line)| {
                let why = lock(&line.health).down.as_ref()?.why.clone();
                Some(text!(
                    "{server}: {why}",
                    server = line.account.server.host,
                    why
                ))
            })
    }

    /// Why a server isn't used now, worded for the user.
    pub fn problem(&self, server: usize) -> Option<Text> {
        let line = self.lines.get(server)?;
        let health = lock(&line.health);
        health.down.as_ref().map(|d| d.why.text())
    }

    /// Ask every server again, those that refused included: someone wants to try.
    pub fn forgive(&self) {
        for line in &self.lines {
            *lock(&line.health) = Health::default();
        }
    }

    /// Close connections that nobody has used for a while.
    pub fn close_idle(&self) {
        for line in &self.lines {
            lock(&line.idle).retain(|i| i.since.elapsed() < IDLE);
        }
    }

    /// A connection to a server, once one is free. `None` when it can't be had now; then the
    /// server is down, or crowded.
    pub(crate) async fn lease(&self, server: usize, way: &Way) -> Option<Lease<'_>> {
        let line = &self.lines[server];
        // First come, first served, so that every download gets its turns.
        let slot = line.slots.acquire().await.ok()?;
        let (kept, surplus) = line.take_idle(&way.tag);
        for idle in surplus {
            idle.quit().await;
        }
        let connection = if let Some(connection) = kept {
            connection
        } else {
            if line.is_crowded() {
                return None;
            }
            match Connection::open(&line.account.server, &way.route).await {
                Ok(connection) => connection,
                Err(e) => {
                    // Someone else has a connection that works.
                    let others = line.account.connections - line.slots.available_permits() > 1
                        || !lock(&line.idle).is_empty();
                    line.failed(e, true, others, self.first_wait);
                    return None;
                }
            }
        };
        Some(Lease {
            connection,
            line,
            tag: way.tag.clone(),
            _slot: slot,
        })
    }

    /// A connection was of no use any more.
    pub(crate) fn lost(&self, server: usize, why: NewsError) {
        self.lines[server].failed(why, false, true, self.first_wait);
    }
}

impl Line {
    /// An idle connection for `tag`, and those that have to go to make room for a new one.
    fn take_idle(&self, tag: &str) -> (Option<Connection>, Vec<Connection>) {
        let mut idle = lock(&self.idle);
        // The one used last is the most likely to be still there.
        let fresh = |i: &Idle| *i.tag == *tag && i.since.elapsed() < IDLE;
        if let Some(at) = idle.iter().rposition(fresh) {
            return (Some(idle.remove(at).connection), Vec::new());
        }
        let surplus = idle.len().saturating_sub(self.slots.available_permits());
        let surplus = idle.drain(..surplus).map(|i| i.connection).collect();
        (None, surplus)
    }

    fn is_crowded(&self) -> bool {
        let crowded = lock(&self.health).crowded;
        crowded.is_some_and(|t| t > Instant::now())
    }

    fn failed(&self, why: NewsError, opening: bool, others: bool, first_wait: Duration) {
        let mut health = lock(&self.health);
        let now = Instant::now();
        if others && matches!(why, NewsError::Busy(_)) {
            health.crowded = Some(now + CROWDED);
            return;
        }
        health.failures += 1;
        let until = match why {
            NewsError::Login(_) => None,
            _ if opening || health.failures >= LOSSES => {
                let doubled = first_wait * 2u32.saturating_pow(health.failures.min(16) - 1);
                Some(now + doubled.min(LONGEST_WAIT))
            }
            _ => return,
        };
        tracing::info!(server = %self.account.server.host, %why, "a news server failed");
        health.down = Some(Down { until, why });
    }
}

impl Lease<'_> {
    /// The server answered.
    pub fn worked(&self) {
        let mut health = lock(&self.line.health);
        health.failures = 0;
        health.down = None;
    }

    /// Let another have it. Nothing may be left to read on it.
    pub fn give_back(self) {
        lock(&self.line.idle).push(Idle {
            tag: self.tag,
            connection: self.connection,
            since: Instant::now(),
        });
    }
}
