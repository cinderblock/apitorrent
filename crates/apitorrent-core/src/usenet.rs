//! Usenet: the news servers, and downloading what an NZB file lists (see [`apitorrent_usenet`]).
//!
//! A post is a download as a file from a link is, in the same queue and under the same limits
//! (see [`crate::downloads`]). While it is unfinished, its `file` is a folder; when it is done,
//! its files get a folder in the save path.
//!
//! The servers are the instance's: providers count connections by account, so all downloads
//! share one [`Pool`]. Passwords are never given back, and go to their own server only.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use apitorrent_fetch::{Ended, Stopped, Work};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId};
use apitorrent_types::usenet::{NewsServer, NewsServerTest, SaveNewsServer, TestNewsServer};
use apitorrent_usenet::finish::{self, Finished};
use apitorrent_usenet::nntp::{Connection, Login, Route, Server};
use apitorrent_usenet::nzb::Nzb;
use apitorrent_usenet::pool::{Account, Pool, Way};
use apitorrent_usenet::post::{Get, Steps, Unpacking};
use serde::{Deserialize, Serialize};
use url::Host;

use apitorrent_types::backup::RestoreKind;

use crate::backup::{Tally, why};
use crate::db::downloads::DownloadRow;
use crate::{Core, CoreError, engine_space};

/// The largest NZB file. It takes some 90 bytes for an article of 750 KB, so this is one for
/// about 300 GB. In base64 it still fits in a request.
pub(crate) const MAX_NZB: usize = 40 << 20;
const MAX_SERVERS: usize = 20;
/// Providers allow up to about 100.
const MAX_CONNECTIONS: u32 = 200;
/// What fits in a command.
const MAX_CREDENTIAL: usize = 255;

/// A news server, as it is kept.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewsServerRow {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    pub password: String,
    pub connections: u32,
    pub priority: u32,
    pub enabled: bool,
}

/// Secrets stay out of logs.
impl std::fmt::Debug for NewsServerRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewsServerRow")
            .field("id", &self.id)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// The servers in use, and the connections to them.
#[derive(Debug)]
pub(crate) struct News(RwLock<InUse>);

#[derive(Debug, Clone)]
struct InUse {
    /// In the pool's order.
    ids: Vec<String>,
    pool: Arc<Pool>,
}

impl InUse {
    fn new(rows: &[NewsServerRow]) -> Self {
        let used = || rows.iter().filter(|r| r.enabled);
        Self {
            ids: used().map(|r| r.id.clone()).collect(),
            pool: Arc::new(Pool::new(used().map(account).collect())),
        }
    }
}

impl Default for News {
    fn default() -> Self {
        Self(RwLock::new(InUse::new(&[])))
    }
}

impl News {
    fn get(&self) -> InUse {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, rows: &[NewsServerRow]) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = InUse::new(rows);
    }
}

fn account(row: &NewsServerRow) -> Account {
    Account {
        server: Server {
            host: row.host.clone(),
            port: row.port,
            tls: row.tls,
            login: (!row.username.is_empty()).then(|| Login {
                user: row.username.clone(),
                password: row.password.clone(),
            }),
        },
        connections: row.connections as usize,
        level: row.priority,
    }
}

/// Check a server's settings, and give it the password it had if there is no new one.
fn checked(
    id: String,
    new: SaveNewsServer,
    old: Option<&NewsServerRow>,
) -> Result<NewsServerRow, CoreError> {
    let invalid = |why: Text| Err(CoreError::InvalidRequest(why));
    let host = new.host.trim().trim_end_matches('.');
    // Brackets are how a URL has an IPv6 address; people paste both.
    let bare = host.trim_matches(['[', ']']);
    let host = if bare.parse::<std::net::Ipv6Addr>().is_ok() {
        bare.to_owned()
    } else {
        match Host::parse(host) {
            Ok(host) => host.to_string(),
            Err(_) => {
                return invalid(text!(
                    "that isn't a server's name: it looks like news.example.com"
                ));
            }
        }
    };
    if new.port == 0 {
        return invalid(text!("a port is between 1 and 65535"));
    }
    if !(1..=MAX_CONNECTIONS).contains(&new.connections) {
        return Err(CoreError::InvalidRequest(text!(
            "a server can have between 1 and {most} connections",
            most = MAX_CONNECTIONS
        )));
    }
    let kept = old.filter(|o| !o.password.is_empty());
    let password = match (new.password, kept) {
        (Some(password), _) => password,
        (None, None) => String::new(),
        (None, Some(old)) => {
            let same = old.host == host && old.port == new.port && (new.tls || !old.tls);
            if !same {
                return invalid(text!(
                    "enter the password again: the saved password can't be reused after changing \
                     the address, port, or encryption"
                ));
            }
            old.password.clone()
        }
    };
    let username = new.username.trim().to_owned();
    for text in [&username, &password] {
        if text.len() > MAX_CREDENTIAL || text.chars().any(char::is_control) {
            return invalid(text!(
                "the username and password must each be at most 255 bytes, without control \
                 characters"
            ));
        }
    }
    Ok(NewsServerRow {
        id,
        host,
        port: new.port,
        tls: new.tls,
        username,
        password,
        connections: new.connections,
        priority: new.priority,
        enabled: new.enabled,
    })
}

/// Read an NZB file. Large ones take a while.
pub(crate) async fn read_nzb(raw: Vec<u8>) -> Result<(Vec<u8>, Nzb), CoreError> {
    if raw.len() > MAX_NZB {
        return Err(CoreError::InvalidRequest(text!(
            "the NZB file is over the limit of {size} MB",
            size = MAX_NZB >> 20
        )));
    }
    tokio::task::spawn_blocking(move || {
        let nzb = Nzb::parse(&raw).map_err(|e| CoreError::InvalidRequest(Text::from(e)))?;
        Ok((raw, nzb))
    })
    .await
    .unwrap_or_else(|e| Err(CoreError::InvalidRequest(Text::raw(e))))
}

/// What to call a post: what the NZB file says, else the file's own name.
pub(crate) fn title(nzb: &Nzb, file: Option<&str>) -> String {
    let file = file.map(|f| {
        let at = f.len().saturating_sub(4);
        match f.get(at..) {
            Some(end) if end.eq_ignore_ascii_case(".nzb") => &f[..at],
            _ => f,
        }
    });
    let first = || {
        nzb.files
            .iter()
            .find_map(apitorrent_usenet::nzb::NzbFile::name)
    };
    let name = file
        .filter(|f| !f.trim().is_empty())
        .or(nzb.title.as_deref())
        .map(str::to_owned)
        .or_else(first)
        .unwrap_or_else(|| "Usenet post".into());
    apitorrent_usenet::nzb::safe_name(&name)
}

/// The files that are fetched, and about how large they are together.
pub(crate) fn wanted(nzb: &Nzb) -> (usize, u64) {
    let wanted = nzb.files.iter().filter(|f| !f.is_recovery_volume());
    wanted.fold((0, 0), |(n, sum), f| (n + 1, sum.saturating_add(f.bytes())))
}

impl Core {
    pub(crate) async fn restore_news_servers(&self) -> Result<(), CoreError> {
        let rows = self.db(|db| db.news_servers()).await?;
        self.inner.news.set(&rows);
        Ok(())
    }

    /// Whether there is a server to download from.
    pub(crate) fn has_news_servers(&self) -> bool {
        !self.inner.news.get().pool.is_empty()
    }

    pub async fn news_servers(&self) -> Result<Vec<NewsServer>, CoreError> {
        let rows = self.db(|db| db.news_servers()).await?;
        let used = self.inner.news.get();
        let shown = rows.into_iter().map(|r| {
            let at = used.ids.iter().position(|id| *id == r.id);
            NewsServer {
                problem: at.and_then(|n| used.pool.problem(n)),
                password_set: !r.password.is_empty(),
                id: r.id,
                host: r.host,
                port: r.port,
                tls: r.tls,
                username: r.username,
                connections: r.connections,
                priority: r.priority,
                enabled: r.enabled,
            }
        });
        Ok(shown.collect())
    }

    /// Add a news server. Answers its id.
    pub async fn add_news_server(&self, new: SaveNewsServer) -> Result<String, CoreError> {
        if self.db(|db| db.news_servers()).await?.len() >= MAX_SERVERS {
            return Err(CoreError::InvalidRequest(text!(
                "there can be at most {most} Usenet servers",
                most = MAX_SERVERS
            )));
        }
        let id = hex::encode(rand::random::<[u8; 8]>());
        let row = checked(id.clone(), new, None)?;
        self.db(move |db| db.put_news_server(&row)).await?;
        self.news_servers_changed().await?;
        Ok(id)
    }

    /// Add the servers from a backup that aren't here. `secrets`: it has their passwords.
    /// `dry`: only count them.
    pub(crate) async fn add_saved_news_servers(
        &self,
        saved: Vec<NewsServerRow>,
        secrets: bool,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::UsenetServers);
        let mut here = self.db(|db| db.news_servers()).await?;
        for s in saved {
            out.total += 1;
            let same = |h: &NewsServerRow| {
                h.id == s.id || (&h.host, h.port, &h.username) == (&s.host, s.port, &s.username)
            };
            if here.iter().any(same) {
                continue;
            }
            let host = s.host.clone();
            if s.id.len() != 16 || !s.id.bytes().all(|b| b.is_ascii_hexdigit()) {
                out.problem(host, text!("apitorrent didn't write it"));
                continue;
            }
            if here.len() >= MAX_SERVERS {
                out.problem(
                    host,
                    text!(
                        "there can be at most {most} Usenet servers",
                        most = MAX_SERVERS
                    ),
                );
                continue;
            }
            let without_password = !secrets && !s.username.is_empty();
            let new = SaveNewsServer {
                host: s.host,
                port: s.port,
                tls: s.tls,
                username: s.username,
                password: Some(s.password),
                connections: s.connections,
                priority: s.priority,
                enabled: s.enabled && !without_password,
            };
            let row = match checked(s.id, new, None) {
                Ok(row) => row,
                Err(e) => {
                    out.problem(host, why(&e));
                    continue;
                }
            };
            here.push(row.clone());
            out.added += 1;
            if dry {
                continue;
            }
            self.db(move |db| db.put_news_server(&row)).await?;
            if without_password {
                let why = text!(
                    "it is off, because its password isn't in the backup. Enter the \
                           password, and turn it on"
                );
                out.problem(host, why);
            }
        }
        if !dry && out.added > 0 {
            self.news_servers_changed().await?;
        }
        Ok(out)
    }

    pub async fn change_news_server(&self, id: &str, new: SaveNewsServer) -> Result<(), CoreError> {
        let old = self.news_server(id).await?;
        let row = checked(id.to_owned(), new, Some(&old))?;
        self.db(move |db| db.put_news_server(&row)).await?;
        self.news_servers_changed().await
    }

    pub async fn remove_news_server(&self, id: &str) -> Result<(), CoreError> {
        let id = id.to_owned();
        if !self.db(move |db| db.remove_news_server(&id)).await? {
            return Err(CoreError::NotFound);
        }
        self.news_servers_changed().await
    }

    async fn news_server(&self, id: &str) -> Result<NewsServerRow, CoreError> {
        let rows = self.db(|db| db.news_servers()).await?;
        rows.into_iter()
            .find(|r| r.id == id)
            .ok_or(CoreError::NotFound)
    }

    /// Connect to a server as downloads would, and sign in.
    pub async fn test_news_server(&self, req: TestNewsServer) -> Result<NewsServerTest, CoreError> {
        let old = match &req.id {
            Some(id) => Some(self.news_server(id).await?),
            None => None,
        };
        let row = checked(String::new(), req.server, old.as_ref())?;
        let way = self.news_way(DEFAULT_SPACE)?;
        let problem = match Connection::open(&account(&row).server, &way.route).await {
            Ok(connection) => {
                connection.quit().await;
                None
            }
            Err(e) => Some(e.text()),
        };
        Ok(NewsServerTest { problem })
    }

    async fn news_servers_changed(&self) -> Result<(), CoreError> {
        self.restore_news_servers().await?;
        self.news_downloads_start_over().await
    }

    /// Close connections to news servers that nobody uses.
    pub(crate) fn rest_news_servers(&self) {
        self.inner.news.get().pool.close_idle();
    }

    /// How a space's downloads get to the servers: as its torrents get to their trackers.
    fn news_way(&self, space: SpaceId) -> Result<Way, CoreError> {
        let net = self.inner.session.net_of(Some(&engine_space(space)));
        let proxy = self.tracker_proxy();
        let tls = apitorrent_tracker::strict_tls(net.is_bound() || proxy.is_some())
            .map_err(|e| CoreError::Fetch(Text::from(e)))?;
        let through = proxy
            .as_ref()
            .map(|p| format!("{:?} {}:{} {:?}", p.kind, p.host, p.port, p.way));
        Ok(Way {
            tag: format!("{space} {through:?}").into(),
            route: Route {
                net,
                proxy,
                tls: Arc::new(tls),
            },
        })
    }

    async fn post_of(&self, row: &DownloadRow) -> Result<Nzb, CoreError> {
        let id = row.id.clone();
        let raw = self.db(move |db| db.download_post(&id)).await?;
        let raw = raw.ok_or_else(|| CoreError::InvalidRequest(text!("its NZB file is gone")))?;
        Ok(read_nzb(raw).await?.1)
    }

    /// Get the files of a post into `work`'s folder, check them, and unpack them.
    pub(crate) async fn fetch_post(
        &self,
        row: &DownloadRow,
        work: &Work,
        steps: Arc<Steps>,
    ) -> Result<Ended, Stopped> {
        let refused = |e: CoreError| Stopped::Refused(Text::of(&e));
        let nzb = self.post_of(row).await.map_err(refused)?;
        let way = self.news_way(row.space).map_err(refused)?;
        let settings = self.settings();
        let unpacking = settings.usenet.unpack.then(|| {
            let mut passwords: Vec<String> = row.password.iter().cloned().collect();
            passwords.extend(settings.unpack_passwords.unwrap_or_default());
            let (dir, floor) = (work.part.clone(), settings.min_free_space);
            Unpacking {
                passwords,
                room: Arc::new(move |more| crate::unpack::room_for(&dir, more, floor)),
            }
        });
        let get = Get {
            pool: self.inner.news.get().pool,
            way,
            nzb: Arc::new(nzb),
            unpacking,
            steps,
        };
        get.run(work).await
    }

    /// Give a complete post its folder.
    pub(crate) async fn place_post(&self, row: &DownloadRow) -> Result<Finished, Stopped> {
        let nzb = self.post_of(row).await;
        let nzb = nzb.map_err(|e| Stopped::Refused(Text::of(&e)))?;
        let (part, dir, name) = (row.file.clone(), row.save_path.clone(), row.name.clone());
        let keep = self.settings().usenet.keep_archives;
        tokio::task::spawn_blocking(move || {
            finish::finish(Path::new(&part), &nzb, Path::new(&dir), &name, keep)
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)))
        .map_err(|e| Stopped::Disk(Text::from(e)))
    }

    /// Delete the folder of an unfinished post, or what is left of it.
    pub(crate) async fn clear_post(&self, part: PathBuf) -> Result<(), CoreError> {
        tokio::task::spawn_blocking(move || finish::clear(&part))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(host: &str, password: Option<&str>) -> SaveNewsServer {
        SaveNewsServer {
            host: host.into(),
            username: "joe".into(),
            password: password.map(str::to_owned),
            ..SaveNewsServer::default()
        }
    }

    #[test]
    fn a_password_stays_with_its_server() {
        let old = checked("1".into(), save("news.example.com", Some("s3cret")), None).unwrap();
        assert!(!format!("{old:?}").contains("s3cret"));
        assert!(!format!("{:?}", save("a", Some("s3cret"))).contains("s3cret"));
        let change = |new| checked("1".into(), new, Some(&old));
        let mut more = save("News.Example.com.", None);
        more.connections = 30;
        assert_eq!(change(more).unwrap().password, "s3cret");
        assert!(change(save("evil.example.com", None)).is_err());
        let mut plain = save("news.example.com", None);
        plain.tls = false;
        assert!(change(plain.clone()).is_err());
        plain.password = Some("new".into());
        assert_eq!(change(plain).unwrap().password, "new");
        let mut port = save("news.example.com", None);
        port.port = 119;
        assert!(change(port).is_err());
    }

    #[test]
    fn odd_settings_are_refused() {
        let ok = |new| checked(String::new(), new, None).is_ok();
        assert!(ok(save("192.0.2.1", None)));
        assert!(ok(save("[2001:db8::1]", None)));
        assert!(ok(save("2001:db8::1", None)));
        assert!(!ok(save("", None)));
        assert!(!ok(save("https://news.example.com", None)));
        assert!(!ok(save("news example", None)));
        assert!(!ok(save("news.example.com", Some("a\r\nQUIT"))));
        for connections in [0, 201] {
            let mut new = save("news.example.com", None);
            new.connections = connections;
            assert!(!ok(new));
        }
    }
}
