//! The other apitorrent servers whose shared media TVs see here ([`apitorrent_media::servers`]):
//! adding them, changing them, and keeping them in the database.

use apitorrent_text::{Text, text};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use apitorrent_media::servers::{Addresses, Server, Stored, presented_key, why_not};
use apitorrent_media::{Everything, Own};
use apitorrent_types::backup::RestoreKind;
use apitorrent_types::media::{
    AddMediaServerRequest, ChangeMediaServerRequest, MediaEntry, MediaPage, MediaServer,
};
use tokio::sync::OnceCell;

use super::{Cover, MediaError, View};
use crate::backup::Tally;
use crate::{Core, CoreError};

/// Where the servers are kept, tokens included, as other secrets of this database are.
pub(crate) const SERVERS_KEY: &str = "media_servers";

const MAX_SERVERS: usize = 16;
/// Besides its own.
const MAX_OTHER_URLS: usize = 4;
const MAX_NAME: usize = 64;

#[derive(Default)]
pub(super) struct Servers {
    all: OnceCell<Mutex<Vec<Arc<Server>>>>,
}

impl std::fmt::Debug for Servers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Servers").finish_non_exhaustive()
    }
}

fn invalid(message: Text) -> CoreError {
    CoreError::InvalidRequest(message)
}

impl Core {
    async fn media_servers(&self) -> Result<&Mutex<Vec<Arc<Server>>>, CoreError> {
        let servers = self.inner.media.servers.all.get_or_try_init(|| async {
            let stored = self.db(|db| db.meta(SERVERS_KEY)).await?;
            let stored: Vec<Stored> = match stored {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| invalid(text!("the other servers can't be read"; e)))?,
                None => Vec::new(),
            };
            let mut all = Vec::new();
            for s in stored {
                let server = Server::new(s).map_err(|e| invalid(Text::from(e)))?;
                all.push(Arc::new(server));
            }
            Ok::<_, CoreError>(Mutex::new(all))
        });
        servers.await
    }

    pub(super) async fn media_server_list(&self) -> Result<Vec<Arc<Server>>, CoreError> {
        let servers = self.media_servers().await?.lock();
        Ok(servers.unwrap_or_else(PoisonError::into_inner).clone())
    }

    /// The other servers whose shared media is shown here.
    pub async fn other_media_servers(&self) -> Result<Vec<MediaServer>, CoreError> {
        let all = self.media_server_list().await?;
        Ok(all.iter().map(|s| s.shown()).collect())
    }

    /// Show another server's shared media, once it has let this one see it.
    pub async fn add_media_server(
        &self,
        req: AddMediaServerRequest,
    ) -> Result<MediaServer, CoreError> {
        let name = req.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control)
        {
            return Err(invalid(text!(
                "a server's name must be 1 to {most} printable characters",
                most = MAX_NAME
            )));
        }
        let token = req.token.trim();
        if token.is_empty() || token.len() > 500 {
            return Err(invalid(text!("that isn't an API token")));
        }
        let url = apitorrent_client::remote::parse_base_url(&req.url)
            .map_err(|e| invalid(Text::from(e)))?
            .to_string();
        let code = req.pairing_code.as_deref().map(str::trim);
        let key = match code.filter(|c| !c.is_empty()) {
            Some(code) => Some(presented_key(&url, code).await.map_err(invalid)?),
            None => None,
        };
        let server = Server::new(Stored {
            id: format!("{:08x}", rand::random::<u32>()),
            name: name.to_owned(),
            url,
            token: token.to_owned(),
            key: key.map(|k| k.to_hex()),
            other_urls: Vec::new(),
        })
        .map_err(|e| invalid(Text::from(e)))?;
        let asked = server.page(None, None, 0, 1).await;
        asked.map_err(|e| invalid(why_not(e)))?;
        let server = Arc::new(server);
        let adding = server.clone();
        self.change_media_servers(move |all| {
            if all.len() >= MAX_SERVERS {
                return Err(invalid(text!("at most {most} servers", most = MAX_SERVERS)));
            }
            all.push(adding);
            Ok(())
        })
        .await?;
        Ok(server.shown())
    }

    /// Change the other addresses of a server. New ones have to let this one see its media.
    pub async fn change_media_server(
        &self,
        id: &str,
        req: ChangeMediaServerRequest,
    ) -> Result<MediaServer, CoreError> {
        let all = self.media_server_list().await?;
        let found = all.into_iter().find(|s| s.id() == id);
        let server = found.ok_or(CoreError::NotFound)?;
        let known = server.addresses();
        let mut other_urls = Vec::new();
        for url in &req.other_urls {
            let url = apitorrent_client::remote::parse_base_url(url)
                .map_err(|e| invalid(Text::from(e)))?
                .to_string();
            if url == server.stored().url || other_urls.contains(&url) {
                return Err(invalid(text!("{url} is in the list twice", url)));
            }
            other_urls.push(url);
        }
        if other_urls.len() > MAX_OTHER_URLS {
            return Err(invalid(text!(
                "a server can have up to {most} extra addresses",
                most = MAX_OTHER_URLS
            )));
        }
        for url in other_urls.iter().filter(|u| !known.urls().contains(u)) {
            // As a server of its own, so that only this address is asked.
            let only = Server::new(Stored {
                url: url.clone(),
                ..server.stored().clone()
            })
            .map_err(|e| invalid(Text::from(e)))?;
            if let Err(e) = only.page(None, None, 0, 1).await {
                let why = why_not(e);
                return Err(invalid(text!("can't use {url}: {why}", url, why)));
            }
        }
        let new = Addresses::new(&Stored {
            other_urls,
            ..server.stored().clone()
        });
        let new = new.map_err(|e| invalid(Text::from(e)))?;
        let changing = server.clone();
        self.change_media_servers(move |all| {
            if !all.iter().any(|s| Arc::ptr_eq(s, &changing)) {
                return Err(CoreError::NotFound);
            }
            changing.change_addresses(new);
            Ok(())
        })
        .await?;
        Ok(server.shown())
    }

    /// Add the servers from a backup that aren't here. `stored` is what it has under
    /// [`SERVERS_KEY`]. `dry`: only count them.
    pub(crate) async fn add_saved_media_servers(
        &self,
        stored: &str,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::MediaServers);
        let saved: Vec<Stored> = serde_json::from_str(stored)
            .map_err(|e| invalid(text!("the backup's media servers can't be read"; e)))?;
        let mut here = self.media_server_list().await?;
        let mut new = Vec::new();
        for s in saved {
            out.total += 1;
            let same = |h: &Arc<Server>| {
                h.id() == s.id || (&h.stored().url, &h.stored().token) == (&s.url, &s.token)
            };
            if here.iter().any(same) {
                continue;
            }
            let name = s.name.clone();
            let id_ok = s.id.len() == 8 && s.id.bytes().all(|b| b.is_ascii_hexdigit());
            let name_ok = (1..=MAX_NAME).contains(&name.chars().count())
                && !name.chars().any(char::is_control);
            let url_ok = apitorrent_client::remote::parse_base_url(&s.url).is_ok();
            if !(id_ok && name_ok && url_ok) {
                out.problem(name, text!("apitorrent didn't write it"));
                continue;
            }
            if here.len() >= MAX_SERVERS {
                out.problem(name, text!("at most {most} servers", most = MAX_SERVERS));
                continue;
            }
            match Server::new(s) {
                Ok(server) => {
                    let server = Arc::new(server);
                    here.push(server.clone());
                    new.push(server);
                    out.added += 1;
                }
                Err(e) => out.problem(name, Text::from(e)),
            }
        }
        if !dry && !new.is_empty() {
            self.change_media_servers(move |all| {
                all.extend(new);
                Ok(())
            })
            .await?;
        }
        Ok(out)
    }

    /// Show a server's media no longer, and forget its token.
    pub async fn remove_media_server(&self, id: &str) -> Result<(), CoreError> {
        let removed = id;
        let id = id.to_owned();
        self.change_media_servers(move |all| {
            let at = all.iter().position(|s| s.id() == id);
            let removed = all.remove(at.ok_or(CoreError::NotFound)?);
            removed.remove();
            Ok(())
        })
        .await?;
        if let Some(cache) = self.media_cache() {
            cache.forget_server(removed).await;
        }
        Ok(())
    }

    /// This server's own media is there even when the others can't be read.
    async fn servers_or_none(&self) -> Vec<Arc<Server>> {
        self.media_server_list().await.unwrap_or_else(|e| {
            tracing::error!(error = %e, "couldn't read the other media servers");
            Vec::new()
        })
    }

    async fn change_media_servers(
        &self,
        change: impl FnOnce(&mut Vec<Arc<Server>>) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let servers = self.media_servers().await?;
        let _one = self.inner.media.changing.lock().await;
        let mut new = self.media_server_list().await?;
        change(&mut new)?;
        let stored: Vec<Stored> = new.iter().map(|s| s.to_store()).collect();
        let json = serde_json::to_string(&stored).expect("servers serialize");
        self.db(move |db| db.set_meta(SERVERS_KEY, &json)).await?;
        *servers.lock().unwrap_or_else(PoisonError::into_inner) = new;
        self.inner.media.version.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// What TVs see: the media this server shares, and that of the others.
    pub async fn everything(&self) -> Everything<'_, Self> {
        Everything {
            own: self,
            servers: self.servers_or_none().await,
            cache: self.media_cache(),
        }
    }

    /// The cover of an entry as TVs see it, here or on another server. `name` is what the entry
    /// calls it.
    pub async fn tv_cover(&self, id: &str, name: &str, small: bool) -> Result<Cover, MediaError> {
        if !apitorrent_media::servers::is_elsewhere(id) {
            return self.media_cover(View::All, id, small).await;
        }
        let (dir, going) = self.passed_covers();
        let all = self.everything().await;
        all.cover(id, name, small, &dir, going).await
    }
}

impl Own for Core {
    async fn entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        self.media_entry(View::All, id).await
    }

    async fn children(
        &self,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        self.media_children(View::All, folder, from, most).await
    }

    async fn search(
        &self,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        self.media_search(View::All, folder, criteria, from, most)
            .await
    }
}
