//! Downloads that aren't torrents, and the credentials saved for servers.

use apitorrent_text::Text;
use std::io::{Read as _, Write as _};

use apitorrent_fetch::{Login, Origin, Saved};
use apitorrent_types::downloads::{DownloadKind, DownloadProblem};
use apitorrent_types::spaces::SpaceId;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Database;
use crate::usenet::NewsServerRow;

/// A download, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DownloadRow {
    pub id: String,
    pub space: SpaceId,
    pub kind: DownloadKind,
    /// The link, without a user name and password. Empty for a Usenet post.
    pub url: String,
    pub name: String,
    /// The folder it goes to.
    pub save_path: String,
    /// The unfinished file; the finished one once `completed_at` is set. A folder for a
    /// Usenet post.
    pub file: String,
    /// The names of the files in the folder of a finished Usenet post.
    pub files: Vec<String>,
    pub label: Option<String>,
    pub tags: Vec<String>,
    pub added_at: i64,
    pub completed_at: Option<i64>,
    pub paused: bool,
    pub forced: bool,
    pub queue_position: u32,
    pub rate_limit: u64,
    /// A web page is what is wanted.
    pub web_page: bool,
    pub checksum: Option<String>,
    /// Credentials for this download only.
    pub login: Option<Login>,
    /// Of the archives in a Usenet post.
    pub password: Option<String>,
    pub saved: Saved,
    /// Why it stopped.
    pub problem: Option<(DownloadProblem, Text)>,
}

const COLUMNS: &str = "id, space_id, url, name, save_path, file, label, tags, added_at, \
                       completed_at, paused, forced, queue_position, rate_limit, web_page, \
                       checksum, login, saved, problem, kind, files, password";

fn from_json<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&r.get::<_, String>(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

/// For a column that may be NULL.
fn maybe_json<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> rusqlite::Result<Option<T>> {
    match r.get_ref(column)? {
        rusqlite::types::ValueRef::Null => Ok(None),
        _ => from_json(r, column).map(Some),
    }
}

fn to_json<T: Serialize>(v: &T) -> String {
    apitorrent_text::storing(|| serde_json::to_string(v)).expect("plain data serializes")
}

fn row(r: &Row<'_>) -> rusqlite::Result<DownloadRow> {
    Ok(DownloadRow {
        id: r.get(0)?,
        space: r.get(1)?,
        url: r.get(2)?,
        name: r.get(3)?,
        save_path: r.get(4)?,
        file: r.get(5)?,
        label: r.get(6)?,
        tags: from_json(r, 7)?,
        added_at: r.get(8)?,
        completed_at: r.get(9)?,
        paused: r.get(10)?,
        forced: r.get(11)?,
        queue_position: r.get(12)?,
        rate_limit: u64::try_from(r.get::<_, i64>(13)?).unwrap_or_default(),
        web_page: r.get(14)?,
        checksum: r.get(15)?,
        login: maybe_json(r, 16)?,
        saved: from_json(r, 17)?,
        problem: maybe_json(r, 18)?,
        kind: from_json(r, 19)?,
        files: maybe_json(r, 20)?.unwrap_or_default(),
        password: r.get(21)?,
    })
}

impl Database {
    pub(crate) fn downloads(&self) -> rusqlite::Result<Vec<DownloadRow>> {
        self.conn
            .prepare(&format!("SELECT {COLUMNS} FROM downloads"))?
            .query_map([], row)?
            .collect()
    }

    /// Add a download, or write down all of it again.
    pub(crate) fn put_download(&self, d: &DownloadRow) -> rusqlite::Result<()> {
        self.conn.execute(
            &format!(
                "INSERT OR REPLACE INTO downloads ({COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16, ?17, ?18, ?19, ?20, ?21, ?22)"
            ),
            params![
                d.id,
                d.space,
                d.url,
                d.name,
                d.save_path,
                d.file,
                d.label,
                to_json(&d.tags),
                d.added_at,
                d.completed_at,
                d.paused,
                d.forced,
                d.queue_position,
                i64::try_from(d.rate_limit).unwrap_or(i64::MAX),
                d.web_page,
                d.checksum,
                d.login.as_ref().map(to_json),
                to_json(&d.saved),
                d.problem.as_ref().map(to_json),
                to_json(&d.kind),
                (!d.files.is_empty()).then(|| to_json(&d.files)),
                d.password,
            ],
        )?;
        Ok(())
    }

    /// How far a download is.
    pub(crate) fn save_download(&self, id: &str, saved: &Saved) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE downloads SET saved = ?2 WHERE id = ?1",
            params![id, to_json(saved)],
        )?;
        Ok(())
    }

    /// Keep the NZB file of a download.
    pub(crate) fn put_download_post(&self, id: &str, nzb: &[u8]) -> rusqlite::Result<()> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        let packed = gzip.write_all(nzb).and_then(|()| gzip.finish());
        let packed = packed.map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        self.conn.execute(
            "INSERT OR REPLACE INTO download_posts (download_id, nzb) VALUES (?1, ?2)",
            params![id, packed],
        )?;
        Ok(())
    }

    pub(crate) fn download_post(&self, id: &str) -> rusqlite::Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT nzb FROM download_posts WHERE download_id = ?1",
                [id],
                |r| {
                    let mut nzb = Vec::new();
                    GzDecoder::new(r.get_ref(0)?.as_blob()?)
                        .read_to_end(&mut nzb)
                        .map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(0, Type::Blob, Box::new(e))
                        })?;
                    Ok(nzb)
                },
            )
            .optional()
    }

    pub(crate) fn remove_download_post(&self, id: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM download_posts WHERE download_id = ?1", [id])?;
        Ok(())
    }

    /// Those asked first come first.
    pub(crate) fn news_servers(&self) -> rusqlite::Result<Vec<NewsServerRow>> {
        let mut rows: Vec<NewsServerRow> = self
            .conn
            .prepare("SELECT config FROM news_servers ORDER BY id")?
            .query_map([], |r| from_json(r, 0))?
            .collect::<rusqlite::Result<_>>()?;
        rows.sort_by(|a, b| (a.priority, &a.host).cmp(&(b.priority, &b.host)));
        Ok(rows)
    }

    pub(crate) fn put_news_server(&self, row: &NewsServerRow) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO news_servers (id, config) VALUES (?1, ?2)",
            params![row.id, to_json(row)],
        )?;
        Ok(())
    }

    pub(crate) fn remove_news_server(&self, id: &str) -> rusqlite::Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM news_servers WHERE id = ?1", [id])?
            == 1)
    }

    /// Forget a download, and its NZB file.
    pub(crate) fn remove_download(&self, id: &str) -> rusqlite::Result<bool> {
        self.remove_download_post(id)?;
        Ok(self
            .conn
            .execute("DELETE FROM downloads WHERE id = ?1", [id])?
            == 1)
    }

    /// The servers a space has credentials for, with them, and when they were saved.
    pub(crate) fn logins(&self, space: SpaceId) -> rusqlite::Result<Vec<(Origin, Login, i64)>> {
        self.conn
            .prepare(
                "SELECT server, login, saved_at FROM server_logins WHERE space_id = ?1
                 ORDER BY server",
            )?
            .query_map([space], |r| {
                let server: String = r.get(0)?;
                let origin = Origin::parse(&server).ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, "not a server".into())
                })?;
                Ok((origin, from_json(r, 1)?, r.get(2)?))
            })?
            .collect()
    }

    pub(crate) fn put_login(
        &self,
        space: SpaceId,
        server: &Origin,
        login: &Login,
        now: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO server_logins (space_id, server, login, saved_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![space, server.as_str(), to_json(login), now],
        )?;
        Ok(())
    }

    pub(crate) fn remove_login(&self, space: SpaceId, server: &Origin) -> rusqlite::Result<bool> {
        Ok(self
            .conn
            .query_row(
                "DELETE FROM server_logins WHERE space_id = ?1 AND server = ?2 RETURNING 1",
                params![space, server.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_row() -> DownloadRow {
        DownloadRow {
            id: "d1".into(),
            space: 1,
            kind: DownloadKind::Link,
            files: Vec::new(),
            url: "https://files.example/a.iso?key=k".into(),
            name: "a.iso".into(),
            save_path: "/srv".into(),
            file: "/srv/a.iso.part".into(),
            label: Some("isos".into()),
            tags: vec!["x".into(), "y".into()],
            added_at: 5,
            completed_at: None,
            paused: false,
            forced: true,
            queue_position: 3,
            rate_limit: 1000,
            web_page: false,
            checksum: None,
            login: Some(Login::Bearer { token: "t".into() }),
            password: Some("p".into()),
            saved: Saved::default(),
            problem: None,
        }
    }

    #[test]
    fn downloads_are_kept() {
        let db = Database::open_in_memory().unwrap();
        let mut d = a_row();
        db.put_download(&d).unwrap();
        assert_eq!(db.downloads().unwrap(), [d.clone()]);
        d.saved = Saved {
            written: 10,
            total: Some(20),
            etag: Some("\"e\"".into()),
            last_modified: None,
        };
        db.save_download(&d.id, &d.saved).unwrap();
        assert_eq!(db.downloads().unwrap(), [d.clone()]);
        d.problem = Some((DownloadProblem::NeedsLogin, Text::raw("HTTP 401")));
        d.completed_at = Some(9);
        d.login = None;
        d.kind = DownloadKind::Usenet;
        d.files = vec!["a".into(), "b".into()];
        db.put_download(&d).unwrap();
        assert_eq!(db.downloads().unwrap(), [d]);
        db.put_download_post("d1", b"<nzb>").unwrap();
        assert_eq!(db.download_post("d1").unwrap().unwrap(), b"<nzb>");
        assert!(db.remove_download("d1").unwrap());
        assert_eq!(db.download_post("d1").unwrap(), None);
        assert!(!db.remove_download("d1").unwrap());
    }

    #[test]
    fn logins_are_by_space_and_server() {
        let db = Database::open_in_memory().unwrap();
        let server = Origin::parse("https://files.example").unwrap();
        let login = |token: &str| Login::Bearer {
            token: token.into(),
        };
        db.put_login(1, &server, &login("old"), 1).unwrap();
        db.put_login(1, &server, &login("new"), 2).unwrap();
        assert_eq!(db.logins(1).unwrap(), [(server.clone(), login("new"), 2)]);
        assert!(db.logins(2).unwrap().is_empty());
        assert!(!db.remove_login(2, &server).unwrap());
        assert!(db.remove_login(1, &server).unwrap());
        assert!(db.logins(1).unwrap().is_empty());
    }
}
