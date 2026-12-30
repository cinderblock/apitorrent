//! What lets people in without a password or passkey, in a backup of the server: sessions, API
//! tokens, paired devices, invitations and other links. And the sign-in log.
//!
//! - Of each secret there is only a hash here, so there is only a hash in a backup. Whoever had
//!   the secret can use it again; nobody else can.
//! - Restoring adds. What has expired, was used, or was revoked stays out, and so does what
//!   belongs to someone who isn't here.
//! - A backup may come from anywhere, so every value is checked. The caller makes sure that a
//!   server admin who signed in recently asks for it.

use apitorrent_text::text;
use std::collections::HashMap;

use apitorrent_types::backup::{RestoreKind, RestoreMore};
use apitorrent_types::spaces::SpaceId;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Map, Value};

use crate::{Auth, AuthError, ClientMeta, EVENT_RETENTION, Result, ms};

/// The longest text in a row. Real ones are far shorter.
const MAX_TEXT: usize = 10_000;

/// What becomes of a column. A row with a value that doesn't fit stays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Text,
    MaybeText,
    Int,
    /// The SHA-256 of a secret, or of a key.
    Hash,
    MaybeHash,
    /// When something was. Never later than now.
    Past,
    MaybePast,
    /// When a session was last used: not too long ago.
    Seen,
    /// When a session's user last proved who they are: they do so again before they change
    /// anything that matters.
    Proven,
    /// When it expires.
    Until,
    MaybeUntil,
    /// The same for a session, which lasts only so long.
    SessionUntil,
    /// It was used, or revoked, if this is set.
    Unset,
    /// Not 0: it was never complete.
    No,
    User,
    MaybeUser,
    /// Who made it, if they are here.
    By,
    Space,
    MaybeSpace,
}

struct Table {
    name: &'static str,
    kind: RestoreKind,
    cols: &'static [(&'static str, Col)],
}

/// A new table goes here, in [`crate::backup`], or in the test's list of those left out.
const TABLES: &[Table] = &[
    Table {
        name: "sessions",
        kind: RestoreKind::Sessions,
        cols: &[
            ("id_hash", Col::Hash),
            ("public_id", Col::Text),
            ("user_id", Col::User),
            ("method", Col::Text),
            ("pending_second_factor", Col::No),
            ("created_at", Col::Past),
            ("last_seen_at", Col::Seen),
            ("authenticated_at", Col::Proven),
            ("expires_at", Col::SessionUntil),
            ("user_agent", Col::MaybeText),
            ("ip", Col::MaybeText),
        ],
    },
    Table {
        name: "api_tokens",
        kind: RestoreKind::ApiTokens,
        cols: &[
            ("id", Col::Text),
            ("user_id", Col::User),
            ("name", Col::Text),
            ("scope", Col::Text),
            ("token_hash", Col::Hash),
            ("prefix", Col::Text),
            ("created_at", Col::Past),
            ("expires_at", Col::MaybeUntil),
            ("last_used_at", Col::MaybePast),
            ("space_id", Col::Space),
            ("purpose", Col::Text),
        ],
    },
    Table {
        name: "devices",
        kind: RestoreKind::Devices,
        cols: &[
            ("id", Col::Text),
            ("user_id", Col::User),
            ("name", Col::Text),
            ("platform", Col::Text),
            ("scope", Col::Text),
            ("space_id", Col::MaybeSpace),
            ("credential_hash", Col::Hash),
            ("server_key", Col::MaybeHash),
            ("created_at", Col::Past),
            ("last_used_at", Col::MaybePast),
            ("last_ip", Col::MaybeText),
            ("account", Col::Int),
        ],
    },
    Table {
        name: "enrollments",
        kind: RestoreKind::Invitations,
        cols: &[
            ("id", Col::Text),
            ("kind", Col::Text),
            ("secret_hash", Col::Hash),
            ("created_by", Col::By),
            ("created_at", Col::Past),
            ("expires_at", Col::Until),
            ("role", Col::MaybeText),
            ("user_id", Col::MaybeUser),
            ("note", Col::MaybeText),
            ("used_at", Col::Unset),
            ("revoked_at", Col::Unset),
        ],
    },
    Table {
        name: "registration_tokens",
        kind: RestoreKind::Invitations,
        cols: &[
            ("digest", Col::Hash),
            ("user_id", Col::User),
            ("created_at", Col::Past),
            ("expires_at", Col::Until),
        ],
    },
    Table {
        name: "file_links",
        kind: RestoreKind::FileLinks,
        cols: &[
            ("id", Col::Text),
            ("user_id", Col::User),
            ("space_id", Col::Space),
            ("secret_hash", Col::Hash),
            ("torrent", Col::Text),
            ("file", Col::Int),
            ("name", Col::Text),
            ("created_at", Col::Past),
            ("expires_at", Col::Until),
            ("inside", Col::MaybeText),
            ("folder", Col::MaybeText),
        ],
    },
];

/// The spaces an invitation is for, in its row.
const INVITED_TO: &str = "spaces";

/// The ids here of the users and spaces that a backup names.
#[derive(Debug, Clone, Copy)]
pub struct Ids<'a> {
    pub users: &'a HashMap<String, String>,
    pub spaces: &'a HashMap<SpaceId, SpaceId>,
}

struct Rules<'a> {
    now: i64,
    idle: i64,
    lifetime: i64,
    ids: Ids<'a>,
}

impl Rules<'_> {
    /// `None`: the row stays out.
    fn value(&self, col: Col, v: &Value) -> Option<Sql> {
        let text = || Some(v.as_str().filter(|s| s.len() <= MAX_TEXT)?.to_owned());
        let user = || self.ids.users.get(v.as_str()?).cloned();
        let space = || self.ids.spaces.get(&v.as_i64()?).copied();
        let past = || Some(v.as_i64()?.min(self.now));
        let until = || v.as_i64().filter(|at| *at > self.now);
        let hash = || {
            let bytes = hex::decode(v.as_str()?).ok()?;
            (bytes.len() == 32).then_some(Sql::Blob(bytes))
        };
        match col {
            Col::MaybeText
            | Col::MaybeHash
            | Col::MaybePast
            | Col::MaybeUntil
            | Col::MaybeUser
            | Col::MaybeSpace
            | Col::Unset
                if v.is_null() =>
            {
                Some(Sql::Null)
            }
            Col::Text | Col::MaybeText => text().map(Sql::Text),
            Col::Int => v.as_i64().map(Sql::Integer),
            Col::Hash | Col::MaybeHash => hash(),
            Col::Past | Col::MaybePast => past().map(Sql::Integer),
            Col::Seen => past()
                .filter(|at| *at > self.now - self.idle)
                .map(Sql::Integer),
            Col::Proven => Some(Sql::Integer(0)),
            Col::Until | Col::MaybeUntil => until().map(Sql::Integer),
            Col::SessionUntil => {
                until().map(|at| Sql::Integer(at.min(self.now.saturating_add(self.lifetime))))
            }
            Col::Unset => None,
            Col::No => (v.as_i64()? == 0).then_some(Sql::Integer(0)),
            Col::User | Col::MaybeUser => user().map(Sql::Text),
            Col::By => Some(user().map_or(Sql::Null, Sql::Text)),
            Col::Space | Col::MaybeSpace => space().map(Sql::Integer),
        }
    }
}

/// Rows as JSON objects, with bytes in hex.
fn dump(conn: &Connection, table: &str, cols: &[&str]) -> rusqlite::Result<Vec<Value>> {
    let sql = format!("SELECT {} FROM {table} ORDER BY rowid", cols.join(", "));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        let mut out = Map::new();
        for (i, col) in cols.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => n.into(),
                ValueRef::Real(n) => n.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
                ValueRef::Blob(b) => hex::encode(b).into(),
            };
            out.insert((*col).to_owned(), v);
        }
        Ok(Value::Object(out))
    })?;
    rows.collect()
}

fn list<'a>(v: &'a Value, name: &str) -> &'a [Value] {
    v[name].as_array().map_or(&[], Vec::as_slice)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Add the rows of one table. Says how many were added.
fn add(tx: &Connection, t: &Table, rows: &[Value], rules: &Rules<'_>) -> rusqlite::Result<u32> {
    let names: Vec<&str> = t.cols.iter().map(|(c, _)| *c).collect();
    let marks: Vec<String> = (1..=names.len()).map(|i| format!("?{i}")).collect();
    // One that is here stays as it is, and one the table refuses stays out.
    let mut insert = tx.prepare(&format!(
        "INSERT OR IGNORE INTO {} ({}) VALUES ({})",
        t.name,
        names.join(", "),
        marks.join(", ")
    ))?;
    let mut added = 0;
    for row in rows {
        let values: Option<Vec<Sql>> = t
            .cols
            .iter()
            .map(|(c, k)| rules.value(*k, &row[*c]))
            .collect();
        let Some(values) = values else { continue };
        if insert.execute(params_from_iter(values))? == 0 {
            continue;
        }
        added += 1;
        for to in list(row, INVITED_TO) {
            let space = to[0].as_i64().and_then(|s| rules.ids.spaces.get(&s));
            if let (Some(space), Some(role)) = (space, to[1].as_str()) {
                tx.execute(
                    "INSERT OR IGNORE INTO enrollment_spaces (enrollment_id, space_id, role)
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![row["id"].as_str(), space, role],
                )?;
            }
        }
    }
    Ok(added)
}

impl Auth {
    /// Everything that lets someone in, for a backup.
    pub fn access_to_save(&self) -> Result<Value> {
        let conn = self.db();
        let mut out = Map::new();
        for t in TABLES {
            let cols: Vec<&str> = t.cols.iter().map(|(c, _)| *c).collect();
            out.insert(t.name.to_owned(), dump(&conn, t.name, &cols)?.into());
        }
        let cols = ["enrollment_id", "space_id", "role"];
        for to in dump(&conn, "enrollment_spaces", &cols)? {
            let of = out["enrollments"]
                .as_array_mut()
                .and_then(|all| all.iter_mut().find(|e| e["id"] == to["enrollment_id"]));
            if let Some(of) = of.and_then(Value::as_object_mut)
                && let Some(spaces) = of
                    .entry(INVITED_TO)
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
            {
                spaces.push(serde_json::json!([to["space_id"], to["role"]]));
            }
        }
        Ok(out.into())
    }

    /// Add what a backup's `access` has. `dry`: only say what would be added; then `ids` may
    /// name users and spaces that aren't here yet. `to_add` of what it returns is what was added.
    pub fn add_saved_access(
        &self,
        access: &Value,
        ids: Ids<'_>,
        dry: bool,
    ) -> Result<Vec<RestoreMore>> {
        let rules = Rules {
            now: self.now(),
            idle: ms(self.inner.session_idle),
            lifetime: ms(self.inner.session_lifetime),
            ids,
        };
        let mut conn = self.db();
        let tx = conn.transaction()?;
        if dry {
            tx.pragma_update(None, "defer_foreign_keys", "ON")?;
        }
        let mut out: Vec<RestoreMore> = Vec::new();
        for t in TABLES {
            let rows = list(access, t.name);
            let added = add(&tx, t, rows, &rules)?;
            match out.iter_mut().find(|c| c.kind == t.kind) {
                Some(c) => {
                    c.total += count(rows.len());
                    c.to_add += added;
                }
                None => out.push(RestoreMore::new(t.kind, count(rows.len()), added)),
            }
        }
        if dry {
            tx.rollback()?;
            return Ok(out);
        }
        tx.commit()?;
        let added: u32 = out.iter().map(|c| c.to_add).sum();
        if added > 0 {
            let detail = format!("{added} from a backup");
            self.log_with(
                &conn,
                "access_restored",
                None,
                &ClientMeta::default(),
                &detail,
            );
        }
        Ok(out)
    }

    /// The sign-in log, for a backup.
    pub fn log_to_save(&self) -> Result<Value> {
        let cols = ["at", "kind", "user_id", "ip", "detail"];
        Ok(dump(&self.db(), "auth_events", &cols)?.into())
    }

    /// Add what a backup's sign-in log has and the one here lacks. `dry` as in
    /// [`Self::add_saved_access`].
    pub fn add_saved_log(&self, log: &Value, ids: Ids<'_>, dry: bool) -> Result<RestoreMore> {
        let rows = log
            .as_array()
            .ok_or_else(|| AuthError::InvalidRequest(text!("the sign-in log can't be read")))?;
        let now = self.now();
        let mut conn = self.db();
        let tx = conn.transaction()?;
        let mut added = 0;
        {
            let mut insert = tx.prepare(
                "INSERT INTO auth_events (at, kind, user_id, ip, detail)
                 SELECT ?1, ?2, ?3, ?4, ?5 WHERE NOT EXISTS (
                     SELECT 1 FROM auth_events WHERE at = ?1 AND kind = ?2 AND user_id IS ?3
                         AND ip IS ?4 AND detail IS ?5)",
            )?;
            for row in rows {
                let text = |k: &str| row[k].as_str().filter(|s| s.len() <= MAX_TEXT);
                let (Some(at), Some(kind)) = (row["at"].as_i64(), text("kind")) else {
                    continue;
                };
                // The next start would delete it.
                if at > now || at < now - ms(EVENT_RETENTION) {
                    continue;
                }
                let user = text("user_id").map(|u| ids.users.get(u).map_or(u, String::as_str));
                let values = rusqlite::params![at, kind, user, text("ip"), text("detail")];
                added += insert.execute(values)?;
            }
        }
        let added = count(added);
        if dry {
            tx.rollback()?;
        } else {
            tx.commit()?;
            if added > 0 {
                let detail = format!("{added} entries from a backup");
                self.log_with(&conn, "log_restored", None, &ClientMeta::default(), &detail);
            }
        }
        let kind = RestoreKind::SignInLog;
        Ok(RestoreMore::new(kind, count(rows.len()), added))
    }

    /// The ids here of a backup's users: the same user, or the one with their name.
    pub fn ids_of_saved_users(
        &self,
        users: impl IntoIterator<Item = (String, String)>,
    ) -> Result<HashMap<String, String>> {
        let conn = self.db();
        let mut out = HashMap::new();
        for (id, name) in users {
            let here = match crate::store::user_by_id(&conn, &id)? {
                Some(u) => Some(u),
                None => crate::store::user_by_name(&conn, &name)?,
            };
            if let Some(here) = here {
                out.insert(id, here.id);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything in `auth.db` is in a backup.
    #[test]
    fn someone_decided_about_every_table_and_column() {
        // In `backup`, as parts of a user.
        const USERS: [&str; 3] = ["passkeys", "space_members", "users"];
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("auth.db")).unwrap();
        let names = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(sql).unwrap();
            let mut all: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            all.sort();
            all
        };
        let mut there = names("SELECT name FROM sqlite_master WHERE type = 'table'");
        there.retain(|t| !t.starts_with("sqlite_"));
        let mut decided: Vec<&str> = TABLES.iter().map(|t| t.name).collect();
        decided.extend(USERS);
        // What went out by a token says nothing about who may have what.
        decided.extend(["auth_events", "enrollment_spaces", "token_usage"]);
        decided.sort_unstable();
        assert_eq!(there, decided);
        for t in TABLES {
            let there = names(&format!("SELECT name FROM pragma_table_info('{}')", t.name));
            let mut decided: Vec<&str> = t.cols.iter().map(|(c, _)| *c).collect();
            decided.sort_unstable();
            assert_eq!(there, decided, "{}", t.name);
        }
    }
}
