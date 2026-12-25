//! Links to a file or a folder of a torrent, for programs that can't sign in (video players).
//!
//! A link's secret opens that one file, or what is in that folder, and nothing else, until it expires or is revoked, and as
//! long as whoever made it is enabled and may use the space. As with every secret here, only
//! its SHA-256 is stored.

use apitorrent_text::text;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension as _, Row, params};

use apitorrent_types::links::{DEFAULT_HOURS, FileLink, MAX_HOURS, MAX_LINKS};
use apitorrent_types::spaces::SpaceId;

use crate::{Auth, AuthError, ClientMeta, Credential, Principal, Result, ms, secret};

/// What to link to.
#[derive(Debug, Clone)]
pub struct Linked<'a> {
    pub space: SpaceId,
    /// The torrent's id.
    pub torrent: &'a str,
    pub to: LinkTo<'a>,
    /// Its name, to tell the link apart from others.
    pub name: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub enum LinkTo<'a> {
    /// A file, by its number in the torrent.
    File(u32),
    /// A file in an archive, by the number of the archive's first part, and its path in there.
    Inside(u32, &'a str),
    /// A folder, by its path in the torrent.
    Folder(&'a str),
}

const COLUMNS: &str = "l.id, l.space_id, l.torrent, l.file, l.name, l.created_at, l.expires_at,
    l.inside, l.folder";

/// The link works: it hasn't expired, and its maker may use the space. `?1` is the time.
const WORKS: &str = "l.expires_at > ?1 AND EXISTS (
    SELECT 1 FROM users u WHERE u.id = l.user_id AND u.disabled_at IS NULL
    AND (u.role = 'admin' OR EXISTS (
        SELECT 1 FROM space_members m WHERE m.user_id = u.id AND m.space_id = l.space_id)))";

fn row(r: &Row<'_>) -> rusqlite::Result<FileLink> {
    let folder: Option<String> = r.get(8)?;
    let file = match folder {
        Some(_) => None,
        None => Some(r.get(3)?),
    };
    Ok(FileLink {
        id: r.get(0)?,
        space: r.get(1)?,
        torrent: r.get(2)?,
        file,
        inside: r.get(7)?,
        folder,
        name: r.get(4)?,
        created_at: r.get(5)?,
        expires_at: r.get(6)?,
    })
}

fn of_user(c: &Connection, now: i64, user: &str) -> rusqlite::Result<Vec<FileLink>> {
    let mut stmt = c.prepare(&format!(
        "SELECT {COLUMNS} FROM file_links l WHERE l.user_id = ?2 AND {WORKS}
         ORDER BY l.created_at DESC, l.id"
    ))?;
    stmt.query_map(params![now, user], row)?.collect()
}

impl Auth {
    /// Make a link, and return its secret with it. The caller must be able to read what it is
    /// to (the server checks that before asking).
    pub fn create_link(
        &self,
        p: &Principal,
        to: &Linked<'_>,
        hours: Option<u32>,
        meta: &ClientMeta,
    ) -> Result<(String, FileLink)> {
        if matches!(p.credential, Credential::Local) {
            return Err(AuthError::Unavailable(text!(
                "links need an account on the server"
            )));
        }
        if p.read_only_credential() {
            return Err(AuthError::Forbidden(text!("this credential may only read")));
        }
        let hours = hours.unwrap_or(DEFAULT_HOURS);
        if !(1..=MAX_HOURS).contains(&hours) {
            return Err(AuthError::InvalidRequest(text!(
                "a link works for 1 to {most} hours",
                most = MAX_HOURS
            )));
        }
        let now = self.now();
        let secret = secret::token256();
        let (file, inside, folder) = match to.to {
            LinkTo::File(file) => (Some(file), None, None),
            LinkTo::Inside(file, path) => (Some(file), Some(path.to_owned()), None),
            LinkTo::Folder(path) => (None, None, Some(path.to_owned())),
        };
        let link = FileLink {
            id: secret::public_id(),
            space: to.space,
            torrent: to.torrent.to_owned(),
            file,
            inside,
            folder,
            name: to.name.to_owned(),
            created_at: now,
            expires_at: now + ms(Duration::from_secs(u64::from(hours) * 3600)),
        };
        let conn = self.db();
        conn.execute("DELETE FROM file_links WHERE expires_at <= ?1", [now])?;
        if of_user(&conn, now, &p.user.id)?.len() >= MAX_LINKS {
            return Err(AuthError::Conflict(text!(
                "you have {most} links already; revoke some first",
                most = MAX_LINKS
            )));
        }
        conn.execute(
            "INSERT INTO file_links (id, user_id, space_id, secret_hash, torrent, file, name,
                 created_at, expires_at, inside, folder)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                link.id,
                p.user.id,
                link.space,
                secret::sha256(secret.as_bytes()).as_slice(),
                link.torrent,
                link.file.unwrap_or(0),
                link.name,
                link.created_at,
                link.expires_at,
                link.inside,
                link.folder
            ],
        )?;
        let what = match to.to {
            LinkTo::File(file) => format!("file {file}"),
            LinkTo::Inside(file, _) => format!("a file in archive {file}"),
            LinkTo::Folder(_) => "a folder".to_owned(),
        };
        let about = format!("{}: {what} of {}", link.id, link.torrent);
        self.log_with(&conn, "link_created", Some(&p.user.id), meta, &about);
        Ok((secret, link))
    }

    /// The caller's links that still work, newest first.
    pub fn links(&self, p: &Principal) -> Result<Vec<FileLink>> {
        let mut links = of_user(&self.db(), self.now(), &p.user.id)?;
        // A token sees no other space than its own.
        if let Some(space) = p.token_space() {
            links.retain(|l| l.space == space);
        }
        Ok(links)
    }

    /// Revoke one of the caller's links. A download on its way out through it ends too.
    pub fn revoke_link(&self, p: &Principal, id: &str, meta: &ClientMeta) -> Result<()> {
        if !self.links(p)?.iter().any(|l| l.id == id) {
            return Err(AuthError::NotFound);
        }
        let conn = self.db();
        conn.execute("DELETE FROM file_links WHERE id = ?1", [id])?;
        self.log_with(&conn, "link_revoked", Some(&p.user.id), meta, id);
        drop(conn);
        self.bump_revocations();
        Ok(())
    }

    /// The link a secret belongs to, if it still works.
    pub fn open_link(&self, secret: &str) -> Result<Option<FileLink>> {
        if secret.len() != 43 {
            return Ok(None);
        }
        let hash = secret::sha256(secret.as_bytes());
        let conn = self.db();
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM file_links l WHERE l.secret_hash = ?2 AND {WORKS}"),
                params![self.now(), hash.as_slice()],
                row,
            )
            .optional()?)
    }

    /// Whether a link opened earlier still works.
    pub fn link_works(&self, id: &str) -> Result<bool> {
        let conn = self.db();
        Ok(conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM file_links l WHERE l.id = ?2 AND {WORKS})"),
            params![self.now(), id],
            |r| r.get(0),
        )?)
    }
}
