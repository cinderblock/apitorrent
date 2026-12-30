//! What goes out by API tokens for playing media, to the computers that have them: now, and over
//! time.
//!
//! It is counted in memory while it goes out, and written down by the hour: each minute, and when
//! the server stops. A crash loses the last minute.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use apitorrent_types::media::MediaRemote;
use rusqlite::{Connection, params};

use crate::store::purpose_str;
use crate::{Auth, Principal, Result, TokenPurpose};

/// Milliseconds.
const SAVE_EVERY: i64 = 60_000;
/// Milliseconds.
const HOUR: i64 = 60 * 60 * 1000;
/// Hours.
const DAY: i64 = 24;
/// The speed is that of this many seconds, up to the last whole one.
const SPEED_OVER: i64 = 5;

#[derive(Default)]
pub(crate) struct Usage {
    tokens: Mutex<HashMap<String, Token>>,
    /// When it was last written down. Held while it is and while it is read, so that nothing
    /// counts twice or not at all.
    saved: Mutex<i64>,
}

#[derive(Default)]
struct Token {
    /// What is on its way, and where to.
    open: HashMap<u64, Option<IpAddr>>,
    next: u64,
    /// Where it was last used from.
    last: Option<IpAddr>,
    /// Bytes in each of the last seconds.
    lately: VecDeque<(i64, u64)>,
    unsaved: u64,
}

impl Token {
    fn sent(&mut self, second: i64, bytes: u64) {
        self.unsaved += bytes;
        match self.lately.back_mut() {
            Some((s, b)) if *s == second => *b += bytes,
            _ => self.lately.push_back((second, bytes)),
        }
        // Also what is from later, after the clock was set back.
        self.lately
            .retain(|(s, _)| (second - SPEED_OVER..=second).contains(s));
    }

    fn speed(&self, second: i64) -> u64 {
        let lately = self.lately.iter();
        let counts = lately.filter(|(s, _)| (second - SPEED_OVER..second).contains(s));
        counts.map(|(_, b)| b).sum::<u64>() / SPEED_OVER.unsigned_abs()
    }

    fn addresses(&self) -> Vec<String> {
        let mut all: BTreeSet<IpAddr> = self.open.values().copied().flatten().collect();
        if self.open.is_empty() {
            all.extend(self.last);
        }
        all.iter().map(ToString::to_string).collect()
    }
}

/// Held while a file goes out by a token.
pub struct Transfer {
    auth: Auth,
    token: String,
    id: u64,
}

impl std::fmt::Debug for Transfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transfer")
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

impl Transfer {
    /// More of it went out.
    pub fn sent(&self, bytes: u64) {
        let now = self.auth.now();
        if let Some(t) = self.auth.usage().get_mut(&self.token) {
            t.sent(now / 1000, bytes);
        }
        // Whoever holds it is writing it down, or soon will.
        if let Ok(mut saved) = self.auth.inner.usage.saved.try_lock()
            && !(0..SAVE_EVERY).contains(&(now - *saved))
            && let Err(e) = self.auth.write_usage(&mut saved)
        {
            tracing::warn!(error = %e, "couldn't write down how much shared media was sent");
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if let Some(t) = self.auth.usage().get_mut(&self.token) {
            t.open.remove(&self.id);
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Auth {
    fn usage(&self) -> MutexGuard<'_, HashMap<String, Token>> {
        lock(&self.inner.usage.tokens)
    }

    /// A token for playing media was used from here.
    pub fn asked(&self, token: &str, from: Option<IpAddr>) {
        self.usage().entry(token.to_owned()).or_default().last = from;
    }

    /// A file starts to go out by a token for playing media.
    pub fn transfer(&self, token: &str, to: Option<IpAddr>) -> Transfer {
        let mut all = self.usage();
        let t = all.entry(token.to_owned()).or_default();
        let id = t.next;
        t.next += 1;
        t.open.insert(id, to);
        Transfer {
            auth: self.clone(),
            token: token.to_owned(),
            id,
        }
    }

    /// Write down what went out since the last time.
    pub fn save_usage(&self) -> Result<()> {
        self.write_usage(&mut lock(&self.inner.usage.saved))
    }

    fn write_usage(&self, saved: &mut i64) -> Result<()> {
        // Also when it fails: the next try is in a minute.
        *saved = self.now();
        let sent: Vec<(String, u64)> = self
            .usage()
            .iter_mut()
            .filter(|(_, t)| t.unsaved > 0)
            .map(|(id, t)| (id.clone(), std::mem::take(&mut t.unsaved)))
            .collect();
        if sent.is_empty() {
            return Ok(());
        }
        let written = write(&mut self.db(), *saved / HOUR, &sent);
        if written.is_err() {
            let mut all = self.usage();
            for (id, bytes) in sent {
                all.entry(id).or_default().unsaved += bytes;
            }
        }
        Ok(written?)
    }

    /// Who has a token for playing media that works, and what goes out by it. `asks` is told
    /// which tokens are their own. The caller checks that they may know about the others.
    pub fn media_remotes(&self, asks: &Principal) -> Result<Vec<MediaRemote>> {
        let _saved = lock(&self.inner.usage.saved);
        let now = self.now();
        let mut found = read(&self.db(), now, &asks.user.id)?;
        let mut all = self.usage();
        for r in &mut found {
            let Some(t) = all.get(&r.token) else {
                continue;
            };
            r.transfers = u32::try_from(t.open.len()).unwrap_or(u32::MAX);
            r.speed = t.speed(now / 1000);
            r.addresses = t.addresses();
            for sum in [&mut r.last_day, &mut r.last_month, &mut r.total] {
                *sum += t.unsaved;
            }
        }
        // Those of tokens that are gone.
        all.retain(|id, t| !t.open.is_empty() || found.iter().any(|r| r.token == *id));
        Ok(found)
    }
}

fn write(c: &mut Connection, hour: i64, sent: &[(String, u64)]) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    for (token, bytes) in sent {
        // Not for one that was revoked meanwhile.
        tx.execute(
            "INSERT INTO token_usage (token_id, hour, bytes)
             SELECT id, ?2, ?3 FROM api_tokens WHERE id = ?1
             ON CONFLICT (token_id, hour) DO UPDATE SET bytes = bytes + excluded.bytes",
            params![token, hour, i64::try_from(*bytes).unwrap_or(i64::MAX)],
        )?;
    }
    tx.commit()
}

fn read(c: &Connection, now: i64, asks: &str) -> rusqlite::Result<Vec<MediaRemote>> {
    let mut stmt = c.prepare(
        "SELECT t.id, t.name, u.display_name, t.user_id = ?2, t.space_id, t.created_at,
             t.last_used_at,
             COALESCE(SUM(s.bytes) FILTER (WHERE s.hour > ?3), 0),
             COALESCE(SUM(s.bytes) FILTER (WHERE s.hour > ?4), 0),
             COALESCE(SUM(s.bytes), 0)
         FROM api_tokens t
         JOIN users u ON u.id = t.user_id AND u.disabled_at IS NULL
         LEFT JOIN token_usage s ON s.token_id = t.id
         WHERE t.purpose = ?5 AND (t.expires_at IS NULL OR t.expires_at > ?1)
         GROUP BY t.id
         ORDER BY t.created_at, t.id",
    )?;
    let hour = now / HOUR;
    let media = purpose_str(TokenPurpose::Media);
    let bytes = |r: &rusqlite::Row<'_>, i| r.get::<_, i64>(i).map(i64::unsigned_abs);
    stmt.query_map(
        params![now, asks, hour - DAY, hour - 30 * DAY, media],
        |r| {
            Ok(MediaRemote {
                token: r.get(0)?,
                name: r.get(1)?,
                user: r.get(2)?,
                yours: r.get(3)?,
                space: r.get(4)?,
                created_at: r.get(5)?,
                last_used_at: r.get(6)?,
                transfers: 0,
                speed: 0,
                addresses: Vec::new(),
                last_day: bytes(r, 7)?,
                last_month: bytes(r, 8)?,
                total: bytes(r, 9)?,
            })
        },
    )?
    .collect()
}
