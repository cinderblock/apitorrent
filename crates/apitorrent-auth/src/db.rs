//! `auth.db`: SQLite in WAL mode with embedded, forward-only migrations.
//!
//! Kept apart from the instance database so credentials can be backed up, restored or wiped
//! on their own, and so the two schemas evolve independently.

use std::path::Path;

use rusqlite::Connection;

/// Each entry upgrades the schema by one version. Never edit a released migration; add a
/// new one. Times are milliseconds since the Unix epoch.
const MIGRATIONS: &[&str] = &[
    // 1: users, passkeys, sessions, API tokens, audit events.
    "CREATE TABLE users (
         id TEXT PRIMARY KEY,                 -- UUID; also the WebAuthn user handle
         name TEXT NOT NULL UNIQUE,           -- normalised login name
         display_name TEXT NOT NULL,
         role TEXT NOT NULL CHECK (role IN ('admin', 'user', 'viewer')),
         password_hash TEXT,                  -- argon2id PHC string
         created_at INTEGER NOT NULL
     );
     CREATE TABLE passkeys (
         id TEXT PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         credential_id BLOB NOT NULL UNIQUE,
         rp_id TEXT NOT NULL,
         name TEXT NOT NULL,
         passkey TEXT NOT NULL,               -- webauthn-rs Passkey, JSON
         created_at INTEGER NOT NULL,
         last_used_at INTEGER
     );
     CREATE INDEX passkeys_user ON passkeys(user_id);
     CREATE TABLE sessions (
         id_hash BLOB PRIMARY KEY,            -- SHA-256 of the cookie value
         public_id TEXT NOT NULL UNIQUE,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         method TEXT NOT NULL,
         pending_second_factor INTEGER NOT NULL DEFAULT 0,
         created_at INTEGER NOT NULL,
         last_seen_at INTEGER NOT NULL,
         authenticated_at INTEGER NOT NULL,
         expires_at INTEGER NOT NULL,
         user_agent TEXT,
         ip TEXT
     );
     CREATE INDEX sessions_user ON sessions(user_id);
     CREATE TABLE api_tokens (
         id TEXT PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         name TEXT NOT NULL,
         scope TEXT NOT NULL CHECK (scope IN ('read', 'full')),
         token_hash BLOB NOT NULL UNIQUE,     -- SHA-256 of the token
         prefix TEXT NOT NULL,
         created_at INTEGER NOT NULL,
         expires_at INTEGER,
         last_used_at INTEGER
     );
     CREATE INDEX api_tokens_user ON api_tokens(user_id);
     CREATE TABLE auth_events (
         id INTEGER PRIMARY KEY,
         at INTEGER NOT NULL,
         kind TEXT NOT NULL,
         user_id TEXT,
         ip TEXT,
         detail TEXT
     );",
    // 2: spaces. Each user holds a role per space (`space_id` is the instance database's
    // space id; 1 is `default`), and every API token is bound to one space. Everyone keeps
    // their role in `default`, where everything was before, and so do their tokens.
    "CREATE TABLE space_members (
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         space_id INTEGER NOT NULL,
         role TEXT NOT NULL CHECK (role IN ('admin', 'user', 'viewer')),
         PRIMARY KEY (user_id, space_id)
     );
     INSERT INTO space_members (user_id, space_id, role) SELECT id, 1, role FROM users;
     ALTER TABLE api_tokens ADD COLUMN space_id INTEGER NOT NULL DEFAULT 1;
     ALTER TABLE users ADD COLUMN last_space_id INTEGER;",
    // 3: invitations and recovery links (one-time enrollment links, stored as the SHA-256
    // of their secret), the spaces an invitation grants, and disabled users.
    "ALTER TABLE users ADD COLUMN disabled_at INTEGER;
     CREATE TABLE enrollments (
         id TEXT PRIMARY KEY,
         kind TEXT NOT NULL CHECK (kind IN ('invite', 'recovery')),
         secret_hash BLOB NOT NULL UNIQUE,
         created_by TEXT REFERENCES users(id) ON DELETE SET NULL,
         created_at INTEGER NOT NULL,
         expires_at INTEGER NOT NULL,
         role TEXT CHECK (role IN ('admin', 'user', 'viewer')),  -- an invitation's instance role
         user_id TEXT REFERENCES users(id) ON DELETE CASCADE,    -- recovery: whose; invite: created
         note TEXT,
         used_at INTEGER,
         revoked_at INTEGER
     );
     CREATE INDEX enrollments_user ON enrollments(user_id);
     CREATE TABLE enrollment_spaces (
         enrollment_id TEXT NOT NULL REFERENCES enrollments(id) ON DELETE CASCADE,
         space_id INTEGER NOT NULL,
         role TEXT NOT NULL CHECK (role IN ('admin', 'user', 'viewer')),
         PRIMARY KEY (enrollment_id, space_id)
     );",
    // 4: paired devices (the desktop thin client). Like API tokens, but approved from a
    // browser session, named after the device, and optionally bound to the server's TLS key.
    "CREATE TABLE devices (
         id TEXT PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         name TEXT NOT NULL,
         platform TEXT NOT NULL,
         scope TEXT NOT NULL CHECK (scope IN ('read', 'full')),
         space_id INTEGER NOT NULL,
         credential_hash BLOB NOT NULL UNIQUE,  -- SHA-256 of the credential
         server_key BLOB,                       -- SPKI SHA-256 it is bound to, if any
         created_at INTEGER NOT NULL,
         last_used_at INTEGER,
         last_ip TEXT
     );
     CREATE INDEX devices_user ON devices(user_id);",
    // 5: a device may work in all of its user's spaces (space_id NULL), as the desktop app
    // registered with a token from the server's console does; and those one-use
    // registration tokens (`apitorrentd register-device`), by SHA-256.
    "CREATE TABLE devices_new (
         id TEXT PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         name TEXT NOT NULL,
         platform TEXT NOT NULL,
         scope TEXT NOT NULL CHECK (scope IN ('read', 'full')),
         space_id INTEGER,                      -- NULL: every space the user is in
         credential_hash BLOB NOT NULL UNIQUE,
         server_key BLOB,
         created_at INTEGER NOT NULL,
         last_used_at INTEGER,
         last_ip TEXT
     );
     INSERT INTO devices_new SELECT id, user_id, name, platform, scope, space_id,
         credential_hash, server_key, created_at, last_used_at, last_ip FROM devices;
     DROP TABLE devices;
     ALTER TABLE devices_new RENAME TO devices;
     CREATE INDEX devices_user ON devices(user_id);
     CREATE TABLE registration_tokens (
         digest BLOB PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         created_at INTEGER NOT NULL,
         expires_at INTEGER NOT NULL
     );",
    // 6: devices may manage their user's account (`account`: browser sign-in links, API
    // tokens); and a third kind of enrollment link, `browser`, which signs an existing
    // user in on a browser after they create a passkey there. SQLite can't change a
    // CHECK, so `enrollments` is rebuilt, with `enrollment_spaces` beside it: dropping
    // `enrollments` with foreign keys on would cascade-delete pending invitations' spaces.
    "ALTER TABLE devices ADD COLUMN account INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE enrollments_new (
         id TEXT PRIMARY KEY,
         kind TEXT NOT NULL CHECK (kind IN ('invite', 'recovery', 'browser')),
         secret_hash BLOB NOT NULL UNIQUE,
         created_by TEXT REFERENCES users(id) ON DELETE SET NULL,
         created_at INTEGER NOT NULL,
         expires_at INTEGER NOT NULL,
         role TEXT CHECK (role IN ('admin', 'user', 'viewer')),
         user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
         note TEXT,
         used_at INTEGER,
         revoked_at INTEGER
     );
     INSERT INTO enrollments_new SELECT id, kind, secret_hash, created_by, created_at,
         expires_at, role, user_id, note, used_at, revoked_at FROM enrollments;
     CREATE TABLE enrollment_spaces_new (
         enrollment_id TEXT NOT NULL REFERENCES enrollments_new(id) ON DELETE CASCADE,
         space_id INTEGER NOT NULL,
         role TEXT NOT NULL CHECK (role IN ('admin', 'user', 'viewer')),
         PRIMARY KEY (enrollment_id, space_id)
     );
     INSERT INTO enrollment_spaces_new SELECT enrollment_id, space_id, role
         FROM enrollment_spaces;
     DROP TABLE enrollment_spaces;
     DROP TABLE enrollments;
     ALTER TABLE enrollments_new RENAME TO enrollments;
     ALTER TABLE enrollment_spaces_new RENAME TO enrollment_spaces;
     CREATE INDEX enrollments_user ON enrollments(user_id);",
    // 7: links to one file of a torrent (`file` is its number there), by SHA-256 of their
    // secret.
    "CREATE TABLE file_links (
         id TEXT PRIMARY KEY,
         user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         space_id INTEGER NOT NULL,
         secret_hash BLOB NOT NULL UNIQUE,
         torrent TEXT NOT NULL,
         file INTEGER NOT NULL,
         name TEXT NOT NULL,                  -- the file's, when the link was made
         created_at INTEGER NOT NULL,
         expires_at INTEGER NOT NULL
     );
     CREATE INDEX file_links_user ON file_links(user_id);",
    // 8: links to a file in an archive (`inside`, its path there; `file` is the archive's first
    // part), and to a folder of a torrent (`folder`; `file` means nothing then).
    "ALTER TABLE file_links ADD COLUMN inside TEXT;
     ALTER TABLE file_links ADD COLUMN folder TEXT;",
    // 9: API tokens that work in one part of the server only (`TokenPurpose`). No CHECK: a
    // purpose added later needs no new table, and one that isn't known authenticates nobody.
    "ALTER TABLE api_tokens ADD COLUMN purpose TEXT NOT NULL DEFAULT 'api';",
    // 10: how much shared media went out by a token in each hour (`usage`).
    "CREATE TABLE token_usage (
         token_id TEXT NOT NULL REFERENCES api_tokens(id) ON DELETE CASCADE,
         hour INTEGER NOT NULL,               -- hours since the Unix epoch
         bytes INTEGER NOT NULL,
         PRIMARY KEY (token_id, hour)
     ) WITHOUT ROWID;",
];

pub(crate) fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    let conn = init(conn)?;
    restrict_permissions(path);
    Ok(conn)
}

fn init(mut conn: Connection) -> rusqlite::Result<Connection> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // Deleted rows (revoked tokens, ended sessions) are overwritten, not left in free pages.
    conn.pragma_update(None, "secure_delete", "ON")?;
    // `apitorrentd register-device` writes here while the daemon runs.
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let current = schema_version(conn)?;
    if current > MIGRATIONS.len() {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "auth database schema {current} is newer than this build supports ({})",
            MIGRATIONS.len()
        )));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i64::try_from(i + 1).expect("fits"))?;
        tx.commit()?;
        tracing::info!(version = i + 1, "auth database migrated");
    }
    Ok(())
}

pub(crate) fn schema_version(conn: &Connection) -> rusqlite::Result<usize> {
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(usize::try_from(v).unwrap_or(0))
}

/// Owner-only on Unix. On Windows the file inherits the data directory's ACL, which is
/// per-user under `%APPDATA%`.
#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut files = vec![path.to_path_buf()];
    if let Some(name) = name {
        files.push(path.with_file_name(format!("{name}-wal")));
        files.push(path.with_file_name(format!("{name}-shm")));
    }
    for p in files {
        if p.exists() {
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.db");
        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len());
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len());
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    /// Migration 6 rebuilds `enrollments`: a pending invitation keeps its spaces.
    #[test]
    fn rebuilding_enrollments_keeps_invitation_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.db");
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().enumerate().take(5) {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", i64::try_from(i + 1).unwrap())
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute_batch(
            "INSERT INTO enrollments (id, kind, secret_hash, created_at, expires_at, role)
             VALUES ('inv', 'invite', x'01', 1, 2, 'user');
             INSERT INTO enrollment_spaces (enrollment_id, space_id, role)
             VALUES ('inv', 7, 'admin');",
        )
        .unwrap();
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len());
        let spaces: i64 = conn
            .query_row("SELECT count(*) FROM enrollment_spaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(spaces, 1);
        conn.execute(
            "INSERT INTO enrollments (id, kind, secret_hash, created_at, expires_at)
             VALUES ('b', 'browser', x'02', 1, 2)",
            [],
        )
        .unwrap();
        // The cascade still points at the rebuilt table.
        conn.execute("DELETE FROM enrollments WHERE id = 'inv'", [])
            .unwrap();
        let spaces: i64 = conn
            .query_row("SELECT count(*) FROM enrollment_spaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(spaces, 0);
    }

    #[test]
    fn refuses_a_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.db");
        let conn = open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);
        assert!(open(&path).is_err());
    }
}
