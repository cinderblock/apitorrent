//! Searching for torrents, through `search` plugins.
//!
//! A search asks every source of the space at once, each on its own, so that a slow or broken
//! one holds up nothing: whoever looks gets what has come so far, and waits for the next
//! change. The same torrent from several sources is shown once.
//!
//! Links to torrents often hold a key, so they stay here. A result is added by its id
//! ([`AddSource::Search`]), and the server fetches it: from the source with the plugin's own
//! network grants, and from anywhere else as it does any URL.
//!
//! Some sources find posts on Usenet. [`Core::inspect_link`] gives the NZB file of one, which is
//! added as any other.

use apitorrent_text::text;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use apitorrent_metainfo::{InfoHashes, Magnet, Sha1Hash, Sha256Hash};
use apitorrent_plugin_api::{SearchFetch, SearchHit, TorrentSearch};
use apitorrent_types::AddSource;
use apitorrent_types::downloads::LinkPreview;
use apitorrent_types::search::{
    MAX_QUERY, SearchKind, SearchPick, SearchProgress, SearchResult, SearchSource, SearchSources,
    SearchState, SearchStatus,
};
use apitorrent_types::spaces::SpaceId;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::automation::MAX_METAINFO;
use crate::from_url::torrent_file;
use crate::usenet::MAX_NZB;
use crate::{Core, CoreError, Key, TorrentId};

/// How long a search is kept after its last use.
const KEEP: Duration = Duration::from_hours(1);
/// Searches kept at a time, over everyone. The one used longest ago goes first.
const MAX_SEARCHES: usize = 50;
/// How long whoever looks waits for the next change.
const WAIT: Duration = Duration::from_secs(20);
/// For fetching one result, over all the places it can be had from. The web UI's request waits
/// for it, and reverse proxies commonly give up after a minute.
const FETCH: Duration = Duration::from_secs(55);

#[derive(Default)]
pub(crate) struct Searches {
    plugins: RwLock<Option<Arc<dyn TorrentSearch>>>,
    kept: Mutex<HashMap<String, Arc<Search>>>,
}

/// One search. Dropping it stops what is still asked.
struct Search {
    space: SpaceId,
    query: String,
    used: Mutex<Instant>,
    found: Arc<Mutex<Found>>,
    /// Goes up with every change of `found`.
    version: watch::Receiver<u32>,
    _asking: JoinSet<()>,
}

/// What a search found so far.
#[derive(Default)]
struct Found {
    sources: Vec<SearchProgress>,
    hits: Vec<SearchedHit>,
    /// By their first hit, so in the order they came. `None` for one merged into another.
    torrents: Vec<Option<Same>>,
    /// Which of `torrents` has a hash, a page, or a name.
    by_key: HashMap<String, usize>,
}

pub(crate) struct SearchedHit {
    /// The plugin it came from.
    pub plugin: String,
    pub indexer: String,
    hashes: Option<InfoHashes>,
    pub hit: SearchHit,
}

/// Hits that are the same torrent.
#[derive(Default)]
struct Same {
    hits: Vec<usize>,
    v1: Option<Sha1Hash>,
    v2: Option<Sha256Hash>,
}

impl Same {
    fn agrees(&self, v1: Option<Sha1Hash>, v2: Option<Sha256Hash>) -> bool {
        self.v1.is_none_or(|h| v1.is_none_or(|o| o == h))
            && self.v2.is_none_or(|h| v2.is_none_or(|o| o == h))
    }
}

impl SearchedHit {
    pub(crate) fn new(source: &SearchSource, mut hit: SearchHit) -> Self {
        if hit.nzb.is_some() {
            // It is one or the other.
            (hit.torrent, hit.magnet, hit.info_hash) = (None, None, None);
        }
        let given = hit.info_hash.as_deref().map(str::trim).and_then(|h| {
            let kind = if h.len() == 64 { "btmh:1220" } else { "btih:" };
            Magnet::parse(&format!("magnet:?xt=urn:{kind}{h}")).ok()
        });
        let magnet = hit.magnet.as_deref().and_then(|m| Magnet::parse(m).ok());
        let indexer = hit.indexer.as_deref().filter(|i| !i.is_empty());
        Self {
            plugin: source.plugin.clone(),
            indexer: indexer.unwrap_or(&source.name).to_owned(),
            hashes: given.or(magnet).map(|m| m.info_hashes),
            hit,
        }
    }

    /// The torrent ids it may have here.
    pub(crate) fn ids(&self) -> impl Iterator<Item = String> + use<> {
        let hashes = self.hashes.as_ref();
        let v1 = hashes.and_then(InfoHashes::get_v1).map(|h| h.to_hex());
        let v2 = hashes.and_then(InfoHashes::get_v2).map(|h| h.to_hex());
        let id = hashes.map(InfoHashes::id_string);
        v1.into_iter().chain(v2).chain(id)
    }

    fn kind(&self) -> SearchKind {
        if self.hit.nzb.is_some() {
            SearchKind::Usenet
        } else {
            SearchKind::Torrent
        }
    }

    /// Two hits that share one of these are the same torrent, unless their hashes differ. The
    /// same name and size at two indexers isn't enough: those are often two torrents, with
    /// other peers, and it matters which one is added.
    fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        if let Some(h) = &self.hashes {
            keys.extend(h.get_v1().map(|h| format!("hash {h}")));
            keys.extend(h.get_v2().map(|h| format!("hash {h}")));
        }
        // An indexer may have both a torrent and a post of the same thing.
        let kind = self.kind();
        let page = self.hit.details.as_ref();
        keys.extend(page.map(|d| format!("{kind:?} page {d}")));
        if let Some(size) = whole(self.hit.size) {
            let words: Vec<String> = self
                .hit
                .title
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase)
                .collect();
            let (at, name) = (self.indexer.to_lowercase(), words.join(" "));
            keys.push(format!("{kind:?} name {size} {at}: {name}"));
        }
        keys
    }

    fn seeders(&self) -> Option<u64> {
        whole(self.hit.seeders)
    }
}

/// A count a plugin gave, if it is one.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked, and out of range is the largest there is"
)]
pub(crate) fn whole(n: Option<f64>) -> Option<u64> {
    n.filter(|n| n.is_finite() && *n >= 0.0).map(|n| n as u64)
}

fn count(n: Option<f64>) -> Option<u32> {
    whole(n).map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

impl Found {
    fn add(&mut self, hit: SearchedHit) {
        let keys = hit.keys();
        let (v1, v2) = hit
            .hashes
            .as_ref()
            .map_or((None, None), |h| (h.get_v1(), h.get_v2()));
        let mut same = Same {
            hits: vec![self.hits.len()],
            v1,
            v2,
        };
        self.hits.push(hit);
        let mut into: Vec<usize> = keys
            .iter()
            .filter_map(|k| self.by_key.get(k))
            .copied()
            .collect();
        into.sort_unstable();
        into.dedup();
        let mut merged = Vec::new();
        for i in into {
            if let Some(other) = self.torrents[i].take_if(|o| o.agrees(same.v1, same.v2)) {
                same.v1 = same.v1.or(other.v1);
                same.v2 = same.v2.or(other.v2);
                same.hits.extend(other.hits);
                merged.push(i);
            }
        }
        same.hits.sort_unstable();
        // It stays where the first of them was, so the list doesn't jump.
        let at = merged.first().copied().unwrap_or(self.torrents.len());
        if at == self.torrents.len() {
            self.torrents.push(Some(same));
        } else {
            self.torrents[at] = Some(same);
        }
        if merged.len() > 1 {
            for i in self.by_key.values_mut() {
                if merged.contains(i) {
                    *i = at;
                }
            }
        }
        for k in keys {
            self.by_key.entry(k).or_insert(at);
        }
    }

    /// The hits that are the same torrent as `result`, which may have been merged since it was
    /// shown. The ones with the most seeders come first.
    fn hits_of(&self, result: &str) -> Vec<&SearchedHit> {
        let Ok(id) = result.parse::<usize>() else {
            return Vec::new();
        };
        let mut hits: Vec<&SearchedHit> = self
            .torrents
            .iter()
            .flatten()
            .find(|s| s.hits.contains(&id))
            .into_iter()
            .flat_map(|s| s.hits.iter().map(|&h| &self.hits[h]))
            .collect();
        hits.sort_by_key(|h| std::cmp::Reverse(h.seeders()));
        hits
    }

    fn results(&self, have: &dyn Fn(&Same) -> Option<TorrentId>) -> Vec<SearchResult> {
        let results = self.torrents.iter().flatten().map(|same| {
            let hits = || same.hits.iter().map(|&h| &self.hits[h]);
            let first = &self.hits[same.hits[0]];
            // One place's numbers, rather than a sum that counts peers twice.
            let busiest = hits().rev().max_by_key(|h| h.seeders()).unwrap_or(first);
            let mut indexers: Vec<String> = Vec::new();
            for h in hits() {
                if !indexers.contains(&h.indexer) {
                    indexers.push(h.indexer.clone());
                }
            }
            SearchResult {
                id: same.hits[0].to_string(),
                kind: first.kind(),
                title: first.hit.title.clone(),
                size: hits().find_map(|h| whole(h.hit.size)),
                seeders: count(busiest.hit.seeders),
                leechers: count(busiest.hit.leechers),
                published: hits()
                    .filter_map(|h| whole(h.hit.published))
                    .min()
                    .and_then(|t| i64::try_from(t).ok()),
                indexers,
                details: hits().find_map(|h| h.hit.details.clone()),
                torrent: have(same),
            }
        });
        results.collect()
    }
}

fn over() -> CoreError {
    CoreError::InvalidRequest(text!("this search isn't kept any more: search again"))
}

impl Core {
    /// Search through these plugins (the plugin host's).
    pub fn set_torrent_search(&self, plugins: Arc<dyn TorrentSearch>) {
        *self
            .inner
            .searches
            .plugins
            .write()
            .expect("search lock poisoned") = Some(plugins);
    }

    pub(crate) fn torrent_search(&self) -> Option<Arc<dyn TorrentSearch>> {
        self.inner
            .searches
            .plugins
            .read()
            .expect("search lock poisoned")
            .clone()
    }

    /// What a search in this space asks.
    pub async fn search_sources(&self, space: SpaceId) -> SearchSources {
        match self.torrent_search() {
            Some(plugins) => plugins.sources(space).await,
            None => SearchSources::default(),
        }
    }

    /// Start a search. What it finds comes with [`Self::search_state`].
    pub async fn start_search(
        &self,
        space: SpaceId,
        query: &str,
    ) -> Result<SearchState, CoreError> {
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        if query.is_empty() {
            return Err(CoreError::InvalidRequest(text!(
                "enter something to search for"
            )));
        }
        if query.chars().count() > MAX_QUERY {
            return Err(CoreError::InvalidRequest(text!(
                "a search is at most {most} characters long",
                most = MAX_QUERY
            )));
        }
        let plugins = self
            .torrent_search()
            .ok_or_else(|| CoreError::InvalidRequest(text!("this server has no plugins")))?;
        let SearchSources { sources, problems } = plugins.sources(space).await;
        if sources.is_empty() && problems.is_empty() {
            return Err(CoreError::InvalidRequest(text!(
                "there is nothing to search yet: set up a search plugin first"
            )));
        }
        let failed = problems.into_iter().map(|p| SearchProgress {
            source: SearchSource {
                id: String::new(),
                name: p.plugin.clone(),
                plugin: p.plugin,
            },
            status: SearchStatus::Failed,
            error: Some(p.error),
            found: 0,
        });
        let asked = sources.iter().map(|s| SearchProgress {
            source: s.clone(),
            status: SearchStatus::Searching,
            error: None,
            found: 0,
        });
        let found = Arc::new(Mutex::new(Found {
            sources: asked.chain(failed).collect(),
            ..Found::default()
        }));
        let (changed, version) = watch::channel(1);
        let changed = Arc::new(changed);
        let mut asking = JoinSet::new();
        for (i, source) in sources.into_iter().enumerate() {
            let answer = plugins.search(space, source.clone(), query.clone());
            let (found, changed) = (found.clone(), changed.clone());
            asking.spawn(async move {
                let answer = answer.await;
                {
                    let mut f = found.lock().expect("search lock poisoned");
                    match answer {
                        Ok(hits) => {
                            f.sources[i].status = SearchStatus::Done;
                            f.sources[i].found = u32::try_from(hits.len()).unwrap_or(u32::MAX);
                            for h in hits {
                                f.add(SearchedHit::new(&source, h));
                            }
                        }
                        Err(e) => {
                            f.sources[i].status = SearchStatus::Failed;
                            f.sources[i].error = Some(e.message);
                        }
                    }
                }
                changed.send_modify(|v| *v += 1);
            });
        }
        let id = hex::encode(rand::random::<[u8; 16]>());
        let search = Arc::new(Search {
            space,
            query,
            used: Mutex::new(Instant::now()),
            found,
            version,
            _asking: asking,
        });
        let state = self.state_of(&id, &search);
        self.inner.searches.keep(id, search);
        Ok(state)
    }

    /// What a search of this space found so far. With `since`, once that has changed, or after
    /// a while.
    pub async fn search_state(
        &self,
        space: SpaceId,
        id: &str,
        since: Option<u32>,
    ) -> Result<SearchState, CoreError> {
        let search = self
            .inner
            .searches
            .get(id)
            .filter(|s| s.space == space)
            .ok_or(CoreError::NotFound)?;
        if let Some(since) = since {
            let mut version = search.version.clone();
            // An error is a search that is done, and changes no more.
            let _ = tokio::time::timeout(WAIT, version.wait_for(|v| *v > since)).await;
        }
        Ok(self.state_of(id, &search))
    }

    /// Stop a search, and forget what it found.
    pub fn end_search(&self, space: SpaceId, id: &str) -> Result<(), CoreError> {
        let mut kept = self.inner.searches.lock();
        if kept.get(id).is_none_or(|s| s.space != space) {
            return Err(CoreError::NotFound);
        }
        kept.remove(id);
        Ok(())
    }

    fn state_of(&self, id: &str, search: &Search) -> SearchState {
        // Before reading, so that a change in between is only seen twice.
        let version = *search.version.borrow();
        let found = search.found.lock().expect("search lock poisoned");
        let have = self.those_here(search.space, &found);
        SearchState {
            id: id.to_owned(),
            query: search.query.clone(),
            version,
            done: found
                .sources
                .iter()
                .all(|s| s.status != SearchStatus::Searching),
            sources: found.sources.clone(),
            results: found.results(&|same| {
                let v1 = same.v1.and_then(|h| have.get(&h.to_hex()));
                v1.or_else(|| have.get(&same.v2?.to_hex())).cloned()
            }),
        }
    }

    /// Of the torrents found, those the space has, by any of their info-hashes.
    fn those_here(&self, space: SpaceId, found: &Found) -> HashMap<String, TorrentId> {
        let mut wanted: HashMap<String, TorrentId> = HashMap::new();
        for same in found.torrents.iter().flatten() {
            let hashes = [same.v1.map(|h| h.to_hex()), same.v2.map(|h| h.to_hex())];
            wanted.extend(hashes.into_iter().flatten().map(|h| (h, String::new())));
        }
        if wanted.is_empty() {
            return wanted;
        }
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        for (key, e) in torrents.iter().filter(|(k, _)| k.space == space) {
            let hashes = e.torrent.info.info_hashes();
            let hashes = [
                hashes.get_v1().map(|h| h.to_hex()),
                hashes.get_v2().map(|h| h.to_hex()),
            ];
            for h in hashes.into_iter().flatten() {
                if let Some(id) = wanted.get_mut(&h) {
                    id.clone_from(&key.id);
                }
            }
        }
        drop(torrents);
        for (hash, id) in &mut wanted {
            // A magnet link without its metadata yet.
            if id.is_empty() && self.taken(&Key::new(space, hash.clone())) {
                id.clone_from(hash);
            }
        }
        wanted.retain(|_, id| !id.is_empty());
        wanted
    }

    /// The torrent a search result stands for, in a space the caller may add to.
    pub(crate) async fn search_result(
        &self,
        search: &str,
        result: &str,
        spaces: &[SpaceId],
    ) -> Result<AddSource, CoreError> {
        let kept = self
            .inner
            .searches
            .get(search)
            .filter(|s| spaces.contains(&s.space))
            .ok_or_else(over)?;
        let (links, magnet) = {
            let found = kept.found.lock().expect("search lock poisoned");
            let hits = found.hits_of(result);
            let first = hits.first().ok_or_else(over)?;
            if first.kind() == SearchKind::Usenet {
                return Err(CoreError::InvalidRequest(text!(
                    "this result is a Usenet post, not a torrent"
                )));
            }
            let links: Vec<(String, String)> = hits
                .iter()
                .filter_map(|h| Some((h.plugin.clone(), h.hit.torrent.clone()?)))
                .collect();
            let magnet = hits
                .iter()
                .find_map(|h| h.hit.magnet.clone().filter(|m| Magnet::parse(m).is_ok()));
            // The hash alone is all some sources know. If one named a file that can't be had,
            // that is said, rather than adding a torrent that may never find a peer.
            let magnet = magnet.or_else(|| {
                let named = hits.iter().find(|h| h.hashes.is_some());
                let h = named.filter(|_| links.is_empty())?;
                let mut m = Magnet::new(h.hashes?);
                m.display_name = Some(h.hit.title.clone());
                Some(m.to_uri())
            });
            (links, magnet)
        };
        let plugins = self.torrent_search().ok_or_else(over)?;
        let plugins = &*plugins;
        let fetched = first_that_works(links, |plugin, url| {
            self.follow_result(plugins, kept.space, plugin, url)
        });
        match (fetched.await, magnet) {
            (Err(_), Some(uri)) => Ok(AddSource::Magnet { uri }),
            (source, _) => source,
        }
    }

    /// What a result of one of the space's searches leads to: a torrent, or a post with its NZB
    /// file.
    pub(crate) async fn inspect_result(
        &self,
        space: SpaceId,
        pick: &SearchPick,
    ) -> Result<LinkPreview, CoreError> {
        let post = {
            let kept = self.inner.searches.get(&pick.search);
            let kept = kept.filter(|s| s.space == space).ok_or_else(over)?;
            let found = kept.found.lock().expect("search lock poisoned");
            let hits = found.hits_of(&pick.result);
            let first = hits.first().ok_or_else(over)?;
            let links = hits.iter();
            let links = links.filter_map(|h| Some((h.plugin.clone(), h.hit.nzb.clone()?)));
            (first.kind() == SearchKind::Usenet)
                .then(|| (first.hit.title.clone(), links.collect::<Vec<_>>()))
        };
        let Some((title, links)) = post else {
            let source = self
                .search_result(&pick.search, &pick.result, &[space])
                .await?;
            return Ok(LinkPreview::Torrent { source });
        };
        let plugins = self.torrent_search().ok_or_else(over)?;
        let plugins = &*plugins;
        let title = &title;
        first_that_works(links, |plugin, url| async move {
            let fetched = plugins.fetch(space, plugin, url, MAX_NZB).await;
            match fetched.map_err(|e| CoreError::Fetch(e.message))? {
                SearchFetch::Body(bytes) => self.preview_nzb(bytes, title).await,
                SearchFetch::Magnet(_) => Err(CoreError::Fetch(text!("it leads to a torrent"))),
                SearchFetch::Elsewhere(url) => {
                    let bytes = self.nzb_at(space, &url).await?;
                    self.preview_nzb(bytes, title).await
                }
            }
        })
        .await
    }

    /// The torrent that a result's link leads to.
    pub(crate) async fn follow_result(
        &self,
        plugins: &dyn TorrentSearch,
        space: SpaceId,
        plugin: String,
        url: String,
    ) -> Result<AddSource, CoreError> {
        match plugins
            .fetch(space, plugin, url, MAX_METAINFO)
            .await
            .map_err(|e| CoreError::Fetch(e.message))?
        {
            SearchFetch::Body(bytes) => torrent_file(&bytes),
            SearchFetch::Magnet(uri) => Ok(AddSource::Magnet { uri }),
            SearchFetch::Elsewhere(url) => self.fetch_source(&url, Some(space)).await,
        }
    }
}

/// Try each link of a result, by its plugin, until one works. Otherwise the first one's error
/// says why.
async fn first_that_works<T, F: Future<Output = Result<T, CoreError>>>(
    links: Vec<(String, String)>,
    fetch: impl Fn(String, String) -> F,
) -> Result<T, CoreError> {
    let mut error = None;
    let deadline = tokio::time::Instant::now() + FETCH;
    for (plugin, url) in links {
        match tokio::time::timeout_at(deadline, fetch(plugin, url)).await {
            Ok(Ok(found)) => return Ok(found),
            Ok(Err(e)) => {
                error.get_or_insert(e);
            }
            Err(_) => {
                error.get_or_insert(CoreError::Fetch(text!(
                    "it took longer than {seconds} seconds",
                    seconds = FETCH.as_secs()
                )));
                break;
            }
        }
    }
    Err(error.unwrap_or_else(over))
}

impl Searches {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Search>>> {
        let mut kept = self.kept.lock().expect("search lock poisoned");
        kept.retain(|_, s| s.last_used().elapsed() < KEEP);
        kept
    }

    fn get(&self, id: &str) -> Option<Arc<Search>> {
        let found = self.lock().get(id).cloned()?;
        *found.used.lock().expect("search lock poisoned") = Instant::now();
        Some(found)
    }

    fn keep(&self, id: String, search: Arc<Search>) {
        let mut kept = self.lock();
        while kept.len() >= MAX_SEARCHES {
            let oldest = kept.iter().min_by_key(|(_, s)| s.last_used());
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            kept.remove(&oldest);
        }
        kept.insert(id, search);
    }
}

impl Search {
    fn last_used(&self) -> Instant {
        *self.used.lock().expect("search lock poisoned")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn hit(source: &str, title: &str, size: f64) -> SearchedHit {
        let source = SearchSource {
            plugin: "p".into(),
            id: source.into(),
            name: source.into(),
        };
        SearchedHit::new(
            &source,
            SearchHit {
                title: title.into(),
                size: Some(size),
                ..SearchHit::default()
            },
        )
    }

    fn with(mut h: SearchedHit, change: impl FnOnce(&mut SearchHit)) -> SearchedHit {
        change(&mut h.hit);
        let source = SearchSource {
            plugin: h.plugin,
            id: String::new(),
            name: h.indexer,
        };
        SearchedHit::new(&source, h.hit)
    }

    fn shown(hits: Vec<SearchedHit>) -> Vec<(String, usize)> {
        let mut f = Found::default();
        for h in hits {
            f.add(h);
        }
        f.results(&|_| None)
            .into_iter()
            .map(|r| {
                let of = f.hits_of(&r.id).len();
                (r.id, of)
            })
            .collect()
    }

    fn ids(list: &[(&str, usize)]) -> Vec<(String, usize)> {
        list.iter().map(|(i, n)| ((*i).to_owned(), *n)).collect()
    }

    #[test]
    fn the_same_torrent_is_shown_once() {
        let hash = |h: SearchedHit, v: &str| with(h, |x| x.info_hash = Some(v.to_uppercase()));
        let page = |h: SearchedHit, v: &str| with(h, |x| x.details = Some(v.into()));
        // By hash, wherever it was found and whatever it is called there.
        assert_eq!(
            shown(vec![
                hash(hit("one", "X", 1.0), A),
                hash(hit("two", "Y", 2.0), A)
            ]),
            ids(&[("0", 2)])
        );
        // From a magnet link, too.
        let magnet = with(hit("two", "Y", 2.0), |x| {
            x.magnet = Some(format!("magnet:?xt=urn:btih:{A}&dn=Y"));
        });
        assert_eq!(
            shown(vec![hash(hit("one", "X", 1.0), A), magnet]),
            ids(&[("0", 2)])
        );
        // The same name and size at one indexer, asked through two services.
        assert_eq!(
            shown(vec![
                hit("One", "Some.Name", 5.0),
                hit("one", "some name", 5.0)
            ]),
            ids(&[("0", 2)])
        );
        // But not at two indexers, nor with another size, nor with other hashes.
        assert_eq!(
            shown(vec![
                hit("one", "X", 1.0),
                hit("two", "X", 1.0),
                hit("one", "X", 2.0)
            ]),
            ids(&[("0", 1), ("1", 1), ("2", 1)])
        );
        assert_eq!(
            shown(vec![
                hash(hit("one", "X", 1.0), A),
                hash(hit("one", "X", 1.0), B)
            ]),
            ids(&[("0", 1), ("1", 1)])
        );
        // One that is the same as two others brings them together, at the first one's place.
        assert_eq!(
            shown(vec![
                hit("zero", "Other", 9.0),
                hash(hit("one", "X", 1.0), A),
                page(hit("two", "Y", 2.0), "https://two.example/1"),
                hash(page(hit("two", "Y", 2.0), "https://two.example/1"), A),
            ]),
            ids(&[("0", 1), ("1", 3)])
        );
    }

    #[test]
    fn a_post_isnt_a_torrent_of_the_same_name() {
        let page = |h: &mut SearchHit| h.details = Some("https://x.example/1".into());
        let post = |h: &mut SearchHit| {
            page(h);
            h.nzb = Some("https://x.example/1.nzb".into());
            // Which it can't be too.
            h.info_hash = Some(A.into());
        };
        let torrent = || with(hit("one", "Same", 5.0), page);
        let usenet = || with(hit("one", "Same", 5.0), post);
        assert_eq!(
            shown(vec![torrent(), usenet(), torrent(), usenet()]),
            ids(&[("0", 2), ("1", 2)])
        );
        assert_eq!(usenet().kind(), SearchKind::Usenet);
        assert_eq!(usenet().ids().count(), 0);
    }

    #[test]
    fn a_merged_result_keeps_its_ids_and_the_best_numbers() {
        let mut f = Found::default();
        let seeds = |h: SearchedHit, n: f64| {
            with(h, |x| {
                x.info_hash = Some(A.into());
                x.seeders = Some(n);
                x.leechers = Some(n + 1.0);
                x.published = Some(n * 1000.0);
            })
        };
        f.add(seeds(hit("one", "X", 1.0), 3.0));
        f.add(hit("three", "Z", 1.0));
        f.add(seeds(hit("two", "Y", 2.0), 8.0));
        let r = f.results(&|_| Some("t".into())).remove(0);
        assert_eq!((r.title.as_str(), r.size), ("X", Some(1)));
        assert_eq!((r.seeders, r.leechers), (Some(8), Some(9)));
        assert_eq!(r.published, Some(3000));
        assert_eq!(r.indexers, ["one", "two"]);
        assert_eq!(r.torrent.as_deref(), Some("t"));
        // An id shown before the merge still leads to it, the busiest place first.
        let order: Vec<&str> = f.hits_of("2").iter().map(|h| h.indexer.as_str()).collect();
        assert_eq!(order, ["two", "one"]);
        assert!(f.hits_of("7").is_empty() && f.hits_of("x").is_empty());
    }

    #[test]
    fn odd_numbers_are_no_numbers() {
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(whole(Some(bad)), None);
        }
        assert_eq!(count(Some(1e30)), Some(u32::MAX));
        assert_eq!(whole(Some(5.7)), Some(5));
    }
}
