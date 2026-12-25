//! `search` plugins, as the core sees them.
//!
//! ```ts
//! api.roles.provide("search", {
//!   sources() { return [{ id: "a", name: "My indexer" }]; },
//!   async search({ query, source }) { … return [{ title, size, seeders, torrent }]; },
//! });
//! ```
//!
//! What a plugin answers goes to people who may not see its settings, so secrets are taken
//! out of everything they see: errors, titles, and links to pages.

use apitorrent_text::{Text, text};
use std::time::Duration;

use apitorrent_plugin_api::{
    AppError, BoxFuture, PluginError, PluginLogLevel, PluginRole, SearchFetch, SearchHit,
    SearchQuery, TorrentSearch,
};
use apitorrent_types::search::{SearchProblem, SearchSource, SearchSources};
use apitorrent_types::spaces::SpaceId;
use serde::Deserialize;
use url::Url;

use crate::fetch::{FetchError, Followed, origin};
use crate::{PluginHost, Run};

/// For `sources()`, which only reads the settings.
const SOURCES_TIMEOUT: Duration = Duration::from_secs(10);
/// For one source's answer. Those that ask many indexers take their time.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(90);
/// More hits than this from one source aren't read.
const MAX_HITS: usize = 1000;
const MAX_SOURCES: usize = 100;
const MAX_TITLE: usize = 500;

#[derive(Debug, Deserialize)]
struct Named {
    id: String,
    name: String,
}

/// [`TorrentSearch`] over the host's running `search` plugins.
#[derive(Debug, Clone)]
pub struct PluginSearch {
    host: PluginHost,
}

impl PluginSearch {
    pub fn new(host: PluginHost) -> Self {
        Self { host }
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
        method: &str,
        args: serde_json::Value,
        timeout: Duration,
    ) -> Result<T, Text> {
        let answer = self
            .host
            .call_role_within(key, PluginRole::Search, method, args, timeout)
            .await
            .map_err(|e| match e {
                PluginError::Timeout => {
                    text!(
                        "it took longer than {seconds} seconds",
                        seconds = timeout.as_secs()
                    )
                }
                e => {
                    let logs = self.host.slot_logs(key);
                    e.text().map_words(&|s| logs.scrub(s))
                }
            })?;
        serde_json::from_value(answer).map_err(|e| {
            self.host.slot_logs(key).host(
                PluginLogLevel::Warn,
                &format!("search {method}() must return a list: {e}"),
            );
            text!("the plugin's answer can't be read")
        })
    }

    async fn sources_of(&self, plugin: &str, key: &str) -> Result<Vec<SearchSource>, Text> {
        let named: Vec<Named> = self
            .call(key, "sources", serde_json::json!([]), SOURCES_TIMEOUT)
            .await?;
        Ok(named
            .into_iter()
            .take(MAX_SOURCES)
            .map(|n| SearchSource {
                plugin: plugin.to_owned(),
                id: n.id,
                name: n.name,
            })
            .collect())
    }

    /// The running instance `key`, if it may answer searches.
    fn searcher(&self, key: &str) -> Result<Run, AppError> {
        let run = self
            .host
            .running(key)
            .map_err(|e| AppError::new("not_running", e.text()))?;
        if run
            .manifest
            .capabilities
            .roles
            .contains(&PluginRole::Search)
        {
            Ok(run)
        } else {
            Err(AppError::new(
                "not_capable",
                text!("the plugin doesn't search"),
            ))
        }
    }

    /// A hit without anything a person shouldn't see, or `None` when it can't be used.
    fn checked(&self, key: &str, value: serde_json::Value) -> Option<SearchHit> {
        let mut hit: SearchHit = serde_json::from_value(value).ok()?;
        let logs = self.host.slot_logs(key);
        let title = logs.scrub(hit.title.trim());
        if title.is_empty()
            || hit.torrent.is_none()
                && hit.magnet.is_none()
                && hit.info_hash.is_none()
                && hit.nzb.is_none()
        {
            return None;
        }
        hit.title = title.chars().take(MAX_TITLE).collect();
        hit.indexer = hit.indexer.map(|i| logs.scrub(i.trim()));
        hit.details = hit.details.filter(|d| {
            logs.scrub(d) == *d
                && Url::parse(d).is_ok_and(|u| {
                    matches!(u.scheme(), "http" | "https")
                        && u.username().is_empty()
                        && u.password().is_none()
                })
        });
        Some(hit)
    }
}

impl TorrentSearch for PluginSearch {
    fn sources(&self, space: SpaceId) -> BoxFuture<SearchSources> {
        let this = self.clone();
        Box::pin(async move {
            let mut out = SearchSources::default();
            for (plugin, _) in this.host.providers(PluginRole::Search) {
                let key = this.host.key_for(&plugin, space);
                match this.sources_of(&plugin, &key).await {
                    Ok(found) => out.sources.extend(found),
                    Err(error) => out.problems.push(SearchProblem { plugin, error }),
                }
            }
            out
        })
    }

    fn search(
        &self,
        space: SpaceId,
        source: SearchSource,
        query: String,
    ) -> BoxFuture<Result<Vec<SearchHit>, AppError>> {
        let this = self.clone();
        Box::pin(async move {
            let key = this.host.key_for(&source.plugin, space);
            let args = serde_json::json!([SearchQuery {
                query,
                source: source.id,
            }]);
            let hits: Vec<serde_json::Value> = this
                .call(&key, "search", args, SEARCH_TIMEOUT)
                .await
                .map_err(|e| AppError::new("search_failed", e))?;
            Ok(hits
                .into_iter()
                .take(MAX_HITS)
                .filter_map(|h| this.checked(&key, h))
                .collect())
        })
    }

    fn fetch(
        &self,
        space: SpaceId,
        plugin: String,
        url: String,
        max_bytes: usize,
    ) -> BoxFuture<Result<SearchFetch, AppError>> {
        let this = self.clone();
        Box::pin(async move {
            let failed = |m: Text| AppError::new("fetch_failed", m);
            let key = this.host.key_for(&plugin, space);
            let run = this.searcher(&key)?;
            let net = run.reach.read().expect("grants lock poisoned").net.clone();
            let url = Url::parse(url.trim()).map_err(|e| failed(text!("invalid URL"; e)))?;
            let logs = this.host.slot_logs(&key);
            let from = origin(&url);
            let found = this.host.inner.fetcher.follow(&net, url).await;
            match found.map_err(|e| match e {
                FetchError::NotCapable(m) | FetchError::Failed(m) => {
                    failed(m.map_words(&|s| logs.scrub(s)))
                }
            })? {
                Followed::Elsewhere(url) if url.scheme() == "magnet" => {
                    Ok(SearchFetch::Magnet(url.into()))
                }
                Followed::Elsewhere(url) => Ok(SearchFetch::Elsewhere(url.into())),
                Followed::Answer(meta, _) if !(200..300).contains(&meta.status) => {
                    Err(failed(text!(
                        "{from} answered {status} {status_text}",
                        from,
                        status = meta.status,
                        status_text = meta.status_text
                    )))
                }
                Followed::Answer(_, body) if body.len() > max_bytes => Err(failed(text!(
                    "the file is over {max_bytes} bytes",
                    max_bytes
                ))),
                Followed::Answer(_, body) => {
                    logs.host(
                        PluginLogLevel::Info,
                        &format!(
                            "downloaded a search result from {from} ({} bytes)",
                            body.len()
                        ),
                    );
                    Ok(SearchFetch::Body(body))
                }
            }
        })
    }
}
