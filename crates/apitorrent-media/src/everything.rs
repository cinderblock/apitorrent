//! What TVs see: a server's own media, and that of the others it shows.

use std::future::ready;
use std::path::Path;
use std::sync::Arc;

use apitorrent_dlna::Criteria;
use apitorrent_types::media::{MediaEntry, MediaPage};
use tokio::sync::Semaphore;

use crate::cache::{Cache, Cached};
use crate::covers::{self, Cover};
use crate::servers::{Distant, Passing, Server, elsewhere};
use crate::{MOST_ENTRIES, MediaError, ROOT};

/// The media a server shares itself.
pub trait Own: Sync {
    /// A folder or a file.
    fn entry(&self, id: &str) -> impl Future<Output = Result<MediaEntry, MediaError>> + Send;

    /// Part of what is in a folder, from entry `from` on.
    fn children(
        &self,
        folder: &str,
        from: usize,
        most: usize,
    ) -> impl Future<Output = Result<MediaPage, MediaError>> + Send;

    /// Part of what fits `criteria` anywhere in a folder (see [`Criteria`]).
    fn search(
        &self,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> impl Future<Output = Result<MediaPage, MediaError>> + Send;
}

/// A server that has no media itself, and only shows that of others.
#[derive(Debug, Clone, Copy)]
pub struct Nothing;

impl Nothing {
    fn page(folder: &str) -> Result<MediaPage, MediaError> {
        if folder == ROOT {
            Ok(MediaPage::default())
        } else {
            Err(MediaError::NotFound)
        }
    }
}

impl Own for Nothing {
    fn entry(&self, _: &str) -> impl Future<Output = Result<MediaEntry, MediaError>> + Send {
        ready(Err(MediaError::NotFound))
    }

    fn children(
        &self,
        folder: &str,
        _: usize,
        _: usize,
    ) -> impl Future<Output = Result<MediaPage, MediaError>> + Send {
        ready(Self::page(folder))
    }

    fn search(
        &self,
        folder: &str,
        criteria: &str,
        _: usize,
        _: usize,
    ) -> impl Future<Output = Result<MediaPage, MediaError>> + Send {
        ready(match Criteria::parse(criteria) {
            Some(_) => Self::page(folder),
            None => Err(MediaError::BadSearch),
        })
    }
}

/// All that TVs see at one server.
#[derive(Debug)]
pub struct Everything<'a, O> {
    pub own: &'a O,
    /// The others that it shows.
    pub servers: Vec<Arc<Server>>,
    /// The copies of what plays from them, if they are kept.
    pub cache: Option<Arc<Cache>>,
}

impl<O: Own> Everything<'_, O> {
    fn server(&self, id: &str) -> Result<&Arc<Server>, MediaError> {
        let mut all = self.servers.iter();
        all.find(|s| s.id() == id).ok_or(MediaError::NotFound)
    }

    /// The server whose folders are at the top in place of one named after it: there is nothing
    /// else to see here.
    async fn only_server(&self) -> Result<Option<&Arc<Server>>, MediaError> {
        let [only] = self.servers.as_slice() else {
            return Ok(None);
        };
        let own = self.own.children(ROOT, 0, MOST_ENTRIES).await?;
        let empty = own.entries.iter().all(|e| e.entries == Some(0));
        Ok(empty.then_some(only))
    }

    /// A folder or a file, here or on another server.
    pub async fn entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let mut entry = self.listed_entry(id).await?;
        if let Some(only) = self.only_server().await? {
            only.at_the_top(&mut entry);
        }
        Ok(entry)
    }

    async fn listed_entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let Some((server, there)) = elsewhere(id) else {
            return self.own.entry(id).await;
        };
        let server = self.server(server)?;
        let Some(there) = there else {
            return Ok(server.folder());
        };
        let cache = self.cache.as_ref().filter(|_| !server.refuses());
        if let Some(kept) = cache.and_then(|c| c.entry(id)) {
            return Ok(kept);
        }
        let asked = server.entry(there).await;
        match cache.filter(|_| server.is_away(&asked)) {
            Some(c) => c.folder(server, id).map_or(asked, Ok),
            None => asked,
        }
    }

    /// Part of a folder, from entry `from` on.
    pub async fn children(
        &self,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        if let Some((server, there)) = elsewhere(folder) {
            let server = self.server(server)?;
            return self.children_of(server, there, folder, from, most).await;
        }
        if folder != ROOT {
            return self.own.children(folder, from, most).await;
        }
        if let Some(only) = self.only_server().await? {
            // At least one is asked for, also when only their number is wanted.
            let page = self
                .children_of(only, None, &only.top(), from, most.max(1))
                .await;
            // Otherwise its folder below says at least which server doesn't answer.
            if let Ok(mut page) = page {
                page.entries.truncate(most);
                page.entries.iter_mut().for_each(|e| only.at_the_top(e));
                return Ok(page);
            }
        }
        let mut top = self.own.children(ROOT, 0, MOST_ENTRIES).await?;
        top.entries.extend(self.servers.iter().map(|s| s.folder()));
        Ok(MediaPage {
            total: u32::try_from(top.entries.len()).unwrap_or(u32::MAX),
            entries: top.entries.into_iter().skip(from).take(most).collect(),
        })
    }

    /// Part of a server's folder: `there` by its id there, or its own. Of a server that can't be
    /// reached, that is what is kept of it here.
    async fn children_of(
        &self,
        server: &Server,
        there: Option<&str>,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let page = server.page(there, None, from, most).await;
        let cache = self.cache.as_ref().filter(|_| server.is_away(&page));
        let kept = cache.map_or_else(Vec::new, |c| c.children(server, folder));
        if kept.is_empty() {
            return page;
        }
        Ok(MediaPage {
            total: u32::try_from(kept.len()).unwrap_or(u32::MAX),
            entries: kept.into_iter().skip(from).take(most).collect(),
        })
    }

    /// Part of what fits a player's search. At the top that is this server's own media, and then
    /// what each of the others finds. One that can't be asked is left out.
    pub async fn search(
        &self,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let Some((server, id)) = elsewhere(folder) else {
            let page = self.own.search(folder, criteria, from, most).await?;
            return Ok(if folder == ROOT {
                self.search_servers(page, criteria, from, most.min(MOST_ENTRIES))
                    .await
            } else {
                page
            });
        };
        Criteria::parse(criteria).ok_or(MediaError::BadSearch)?;
        let server = self.server(server)?;
        server.page(id, Some(criteria), from, most).await
    }

    /// Add what the other servers find to a page of what this one does.
    async fn search_servers(
        &self,
        mut page: MediaPage,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> MediaPage {
        // All at once: several that are off take no longer than one.
        let asked = self.servers.iter().map(|s| async move {
            let first = s.page(None, Some(criteria), 0, 1).await;
            first.map_or(0, |p| p.total as usize)
        });
        let totals = futures_util::future::join_all(asked).await;
        let mut before = page.total as usize;
        for (server, total) in self.servers.iter().zip(totals) {
            let skip = from.saturating_sub(before);
            let left = most.saturating_sub(page.entries.len());
            if skip < total && left > 0 {
                let Ok(p) = server.page(None, Some(criteria), skip, left).await else {
                    continue;
                };
                page.entries.extend(p.entries);
            }
            before += total;
        }
        page.total = u32::try_from(before).unwrap_or(u32::MAX);
        page
    }

    /// A file on another server, or the part of it that `range` asks for.
    pub async fn pass(
        &self,
        id: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Passing, MediaError> {
        let Some((server, Some(id))) = elsewhere(id) else {
            return Err(MediaError::NotFound);
        };
        let from = self.server(server)?.clone();
        Passing::open(from, id, range, if_range).await
    }

    /// A film or a song on another server, to play it from the copy that is made of it here.
    /// Also its subtitles and its cover, once they are here. `None`: it isn't kept.
    pub async fn cached(&self, entry: &MediaEntry) -> Option<Cached> {
        let cache = self.cache.as_ref()?;
        let (server, there) = elsewhere(&entry.id)?;
        cache.play(entry, self.server(server).ok()?, there?).await
    }

    /// A file on another server, to read parts of it without a copy.
    pub fn distant(&self, entry: &MediaEntry) -> Result<Distant, MediaError> {
        let Some((server, Some(there))) = elsewhere(&entry.id) else {
            return Err(MediaError::NotFound);
        };
        let size = entry.size.ok_or(MediaError::NotFound)?;
        Ok(Distant::new(self.server(server)?.clone(), there, size))
    }

    /// The cover of something on another server (see [`covers::passed_on`]).
    pub async fn cover(
        &self,
        id: &str,
        name: &str,
        small: bool,
        dir: &Path,
        going: &Semaphore,
    ) -> Result<Cover, MediaError> {
        let Some((server, Some(there))) = elsewhere(id) else {
            return Err(MediaError::NotFound);
        };
        covers::passed_on(self.server(server)?, there, name, small, dir, going).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_server_without_media_shows_the_other_ones() {
        let one = |id: &str| {
            let stored = crate::servers::Stored {
                id: id.into(),
                name: format!("Seedbox {id}"),
                // Nothing listens there.
                url: "http://127.0.0.1:1/".into(),
                token: "secret".into(),
                key: None,
                other_urls: Vec::new(),
            };
            Arc::new(Server::new(stored).unwrap())
        };
        let mut all = Everything {
            own: &Nothing,
            servers: Vec::new(),
            cache: None,
        };
        let titles = |p: MediaPage| p.entries.into_iter().map(|e| e.title).collect::<Vec<_>>();
        let top = all.children(ROOT, 0, 10).await.unwrap();
        assert_eq!((top.total, titles(top)), (0, vec![]));
        assert_eq!(all.entry("1").await, Err(MediaError::NotFound));
        assert_eq!(
            all.search(ROOT, "nonsense", 0, 10).await,
            Err(MediaError::BadSearch)
        );
        assert_eq!(all.search(ROOT, "*", 0, 10).await.unwrap().total, 0);

        // The folder of one that is off says which it is.
        all.servers = vec![one("a")];
        assert_eq!(
            titles(all.children(ROOT, 0, 10).await.unwrap()),
            ["Seedbox a"]
        );
        all.servers.push(one("b"));
        let top = all.children(ROOT, 1, 10).await.unwrap();
        assert_eq!((top.total, titles(top)), (2, vec!["Seedbox b".to_owned()]));
    }
}
