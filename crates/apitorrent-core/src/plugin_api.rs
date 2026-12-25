//! The core's side of the plugin API: [`AppApi`] over a running [`Core`].
//!
//! The plugin host checks every call against the plugin's grants before it gets here.
//! What this adds is the core's own view of plugin requests: save paths are relative to the
//! download directory (plugins get no say over the rest of the filesystem), a duplicate add
//! is a normal outcome rather than an error, and torrent changes become events (see
//! `events`).
//!
//! Each view works on one space: [`CorePluginApi::new`] on `default`, and
//! [`AppApi::for_space`] on another, for a space-aware plugin's instance there. A plugin that
//! isn't space-aware is global: it works on `default`, and its candidates are offered to
//! every space's rules.

use apitorrent_text::text;
use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use apitorrent_plugin_api::{
    AddOutcome, AppApi, AppError, AppEvent, AppInfo, AppSpeeds, AppStats, BoxFuture,
    DownloadControl, ExportedTorrent, PieceStanding, TorrentControl,
};
use apitorrent_types::blocklist::PluginBlocklist;
use apitorrent_types::downloads::{
    AddDownloadRequest, AddDownloadResponse, DownloadSummary, EditDownloadRequest,
};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId};
use apitorrent_types::ssl::{CertificateFiles, SslStatus, StoredCertificate};
use apitorrent_types::{
    AddPeersReport, AddTorrentRequest, TorrentDetail, TorrentId, TorrentLimits, TorrentSummary,
};

use crate::{Core, CoreError, Key, events};

impl From<CoreError> for AppError {
    fn from(e: CoreError) -> Self {
        let message = match &e {
            // Internal details go to the daemon's log, not to plugins.
            CoreError::Database(_) | CoreError::Io(_) => {
                tracing::error!(error = %e, "a plugin's request failed");
                text!("internal error")
            }
            _ => e.text(),
        };
        AppError::new(e.code(), message)
    }
}

/// [`AppApi`] for plugins, backed by the core.
#[derive(Debug, Clone)]
pub struct CorePluginApi {
    core: Core,
    space: SpaceId,
    /// A space-aware plugin's instance: its candidates are its space's only.
    scoped: bool,
    events: broadcast::Sender<AppEvent>,
}

impl CorePluginApi {
    /// The global view (the `default` space). Starts translating the core's state changes
    /// into plugin events: call inside the daemon's tokio runtime; the translator runs until
    /// the core shuts down.
    pub fn new(core: Core) -> Arc<Self> {
        Self::with_space(core, DEFAULT_SPACE, false)
    }

    fn with_space(core: Core, space: SpaceId, scoped: bool) -> Arc<Self> {
        let events = events::stream(&core, Some(space));
        Arc::new(Self {
            core,
            space,
            scoped,
            events,
        })
    }

    fn key(&self, id: TorrentId) -> Key {
        Key::new(self.space, id)
    }
}

/// A plugin's save path, joined under the download directory. Absolute paths, `..`, drive
/// prefixes and the like are refused.
fn plugin_save_path(download_dir: &Path, requested: &str) -> Result<String, AppError> {
    let rel = Path::new(requested);
    let plain = !requested.is_empty()
        && !requested.contains(':')
        && rel.components().all(|c| matches!(c, Component::Normal(_)));
    if !plain {
        return Err(AppError::new(
            "invalid_request",
            text!(
                "savePath `{requested}` must be relative to the download directory",
                requested
            ),
        ));
    }
    Ok(download_dir.join(rel).to_string_lossy().into_owned())
}

impl AppApi for CorePluginApi {
    fn info(&self) -> AppInfo {
        let settings = self.core.settings();
        AppInfo {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            download_dir: self
                .core
                .download_dir(self.space)
                .to_string_lossy()
                .into_owned(),
            seed_limits: settings.seed_limits,
            queue: settings.queue,
            peer_port: self.core.peer_port(),
            speeds: AppSpeeds {
                download_rate: settings.download_rate,
                upload_rate: settings.upload_rate,
                alt: self.core.alt_speeds_status(),
            },
            unfinished: settings.unfinished,
            reserve_space: settings.reserve_space,
            skip_files: settings.skip_files,
            top_folder: settings.top_folder,
        }
    }

    fn torrents(&self) -> Vec<TorrentSummary> {
        self.core.list(Some(self.space))
    }

    fn torrent(&self, id: TorrentId) -> BoxFuture<Result<TorrentDetail, AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move { Ok(core.detail(&key).await?) })
    }

    fn add_torrent(&self, mut req: AddTorrentRequest) -> BoxFuture<Result<AddOutcome, AppError>> {
        let (core, space) = (self.core.clone(), self.space);
        Box::pin(async move {
            if let Some(p) = &req.save_path {
                req.save_path = Some(plugin_save_path(&core.download_dir(space), p)?);
            }
            match core.add(space, req).await {
                Ok(id) => Ok(AddOutcome {
                    id: Some(id),
                    duplicate: false,
                }),
                Err(CoreError::Duplicate) => Ok(AddOutcome {
                    id: None,
                    duplicate: true,
                }),
                Err(e) => Err(e.into()),
            }
        })
    }

    fn control(&self, id: TorrentId, action: TorrentControl) -> BoxFuture<Result<(), AppError>> {
        let (core, id) = (self.core.clone(), self.key(id));
        Box::pin(async move {
            match action {
                TorrentControl::Pause => core.pause(&id).await?,
                TorrentControl::Resume => core.resume(&id).await?,
                TorrentControl::SetLabel(label) => core.set_label(&id, label).await?,
                TorrentControl::EditTags(edit) => core.edit_tags(&id, &edit).await?,
                TorrentControl::SetSeedLimits(limits) => core.set_seed_limits(&id, limits).await?,
                TorrentControl::SetRateLimits { download, upload } => {
                    let current = core.detail(&id).await?.limits;
                    core.set_torrent_limits(
                        &id,
                        TorrentLimits {
                            download_rate: download,
                            upload_rate: upload,
                            ..current
                        },
                    )
                    .await?;
                }
                TorrentControl::Queue(to) => core.queue_move(&id, to).await?,
                TorrentControl::Recheck => core.recheck(&id).await?,
                TorrentControl::Announce => {
                    core.announce_now(&id).await?;
                }
                TorrentControl::ForceStart(on) => core.force_start(&id, on).await?,
                TorrentControl::SetName(name) => core.rename_torrent(&id, name.as_deref()).await?,
                TorrentControl::Move { save_path } => {
                    let dir = core.download_dir(id.space);
                    let to = if save_path.is_empty() {
                        dir.to_string_lossy().into_owned()
                    } else {
                        plugin_save_path(&dir, &save_path)?
                    };
                    core.move_storage(&id, &to).await?;
                }
                TorrentControl::Rename { from, to } => core.rename_path(&id, &from, &to).await?,
                TorrentControl::SetFilePriorities(files) => {
                    core.set_file_priorities(&id, &files).await?;
                }
                TorrentControl::SetSequential(on) => core.set_all_sequential(&id, on).await?,
                TorrentControl::SetFirstLast(on) => core.set_first_last(&id, on).await?,
                TorrentControl::SetSuperSeed(on) => core.set_super_seed(&id, on).await?,
                TorrentControl::SetTrackers(tiers) => core.set_trackers(&id, tiers).await?,
            }
            Ok(())
        })
    }

    fn remove(&self, id: TorrentId, delete_files: bool) -> BoxFuture<Result<(), AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move { Ok(core.remove(&key, delete_files).await?) })
    }

    fn downloads(&self) -> Vec<DownloadSummary> {
        self.core.downloads(Some(self.space))
    }

    fn add_download(&self, mut req: AddDownloadRequest) -> BoxFuture<Result<String, AppError>> {
        let (core, space) = (self.core.clone(), self.space);
        Box::pin(async move {
            if let Some(p) = &req.save_path {
                req.save_path = Some(plugin_save_path(&core.download_dir(space), p)?);
            }
            match core.add_download(space, req).await? {
                AddDownloadResponse::Download { id } | AddDownloadResponse::Torrent { id } => {
                    Ok(id)
                }
            }
        })
    }

    fn control_download(
        &self,
        id: String,
        action: DownloadControl,
    ) -> BoxFuture<Result<(), AppError>> {
        let (core, space) = (self.core.clone(), self.space);
        Box::pin(async move {
            let edit = |edit| core.edit_download(space, &id, edit);
            match action {
                DownloadControl::Pause => core.pause_download(space, &id).await?,
                DownloadControl::Resume { force } => {
                    core.resume_download(space, &id, force).await?;
                }
                DownloadControl::SetLabel(label) => {
                    edit(EditDownloadRequest {
                        label: Some(label.unwrap_or_default()),
                        ..EditDownloadRequest::default()
                    })
                    .await?;
                }
                DownloadControl::EditTags(tags) => {
                    edit(EditDownloadRequest {
                        tags: Some(tags),
                        ..EditDownloadRequest::default()
                    })
                    .await?;
                }
                DownloadControl::SetRateLimit(rate) => {
                    edit(EditDownloadRequest {
                        rate_limit: Some(rate),
                        ..EditDownloadRequest::default()
                    })
                    .await?;
                }
                DownloadControl::SetPassword(password) => {
                    core.set_download_password(space, &id, password).await?;
                }
                DownloadControl::Queue(to) => {
                    // The queue has torrents in it, too, which this may not move.
                    if !core.downloads(Some(space)).iter().any(|d| d.id == id) {
                        return Err(CoreError::NotFound.into());
                    }
                    core.queue_move(&Key::new(space, id), to).await?;
                }
            }
            Ok(())
        })
    }

    fn remove_download(&self, id: String, delete_files: bool) -> BoxFuture<Result<(), AppError>> {
        let (core, space) = (self.core.clone(), self.space);
        Box::pin(async move {
            let files = if delete_files {
                core.default_removal()
            } else {
                crate::trash::RemovedFiles::Keep
            };
            Ok(core.remove_download(space, &id, files).await?)
        })
    }

    fn set_alt_speeds(&self, on: bool) -> BoxFuture<Result<(), AppError>> {
        let core = self.core.clone();
        Box::pin(async move {
            core.set_alt_speeds(on).await?;
            Ok(())
        })
    }

    fn set_speed_limits(
        &self,
        download: Option<u64>,
        upload: Option<u64>,
    ) -> BoxFuture<Result<(), AppError>> {
        let core = self.core.clone();
        Box::pin(async move {
            let mut settings = core.settings();
            let (down, up) = if core.alt_speeds_status().on {
                let alt = &mut settings.alt_speeds;
                (&mut alt.download_rate, &mut alt.upload_rate)
            } else {
                (&mut settings.download_rate, &mut settings.upload_rate)
            };
            *down = download.unwrap_or(*down);
            *up = upload.unwrap_or(*up);
            Ok(core.set_settings(settings).await?)
        })
    }

    fn ban_peer(&self, ip: &str) -> Result<(), AppError> {
        Ok(self.core.ban(ip)?)
    }

    fn add_peers(
        &self,
        id: TorrentId,
        peers: Vec<String>,
    ) -> BoxFuture<Result<AddPeersReport, AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move { Ok(core.add_peers(&key, &peers, Duration::ZERO).await?) })
    }

    fn certificate(&self, id: TorrentId) -> BoxFuture<Result<StoredCertificate, AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move { Ok(core.certificate(&key).await?) })
    }

    fn set_certificate(
        &self,
        id: TorrentId,
        files: Option<CertificateFiles>,
    ) -> BoxFuture<Result<SslStatus, AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move { Ok(core.set_certificate(&key, files).await?) })
    }

    fn stats(&self) -> BoxFuture<Result<AppStats, AppError>> {
        let (core, space) = (self.core.clone(), self.space);
        Box::pin(async move {
            let (session_downloaded, session_uploaded) = core.session_transferred(space);
            let totals = core.transfer_totals(Some(space));
            let session = core.session_stats(space);
            let dir = core.download_dir(space);
            let free = tokio::task::spawn_blocking(move || crate::storage::available(&dir))
                .await
                .expect("reading the free space panicked");
            Ok(AppStats {
                session_downloaded,
                session_uploaded,
                total_downloaded: totals.downloaded,
                total_uploaded: totals.uploaded,
                connections: session
                    .connection_stats
                    .and_then(|c| c.space)
                    .unwrap_or(session.connections),
                dht_nodes: session.dht_nodes,
                free_space: free.ok(),
            })
        })
    }

    fn pieces(&self, id: TorrentId) -> BoxFuture<Result<Option<Vec<PieceStanding>>, AppError>> {
        use apitorrent_engine::PieceMap;
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move {
            let map = core.pieces(&key).await?;
            Ok(map.map(|m| {
                m.pieces
                    .into_iter()
                    .map(|p| match p & PieceMap::STATE {
                        PieceMap::DOWNLOADING => PieceStanding::Downloading,
                        PieceMap::HERE => PieceStanding::Here,
                        PieceMap::SKIPPED => PieceStanding::Skipped,
                        _ => PieceStanding::Missing,
                    })
                    .collect()
            }))
        })
    }

    fn export_torrent(&self, id: TorrentId) -> BoxFuture<Result<ExportedTorrent, AppError>> {
        let (core, key) = (self.core.clone(), self.key(id));
        Box::pin(async move {
            let (name, data) = core.export_torrent(&key).await?;
            Ok(ExportedTorrent { name, data })
        })
    }

    fn space(&self) -> SpaceId {
        self.space
    }

    fn spaces(&self) -> Vec<SpaceId> {
        self.core.spaces().into_iter().map(|s| s.id).collect()
    }

    fn for_space(&self, space: SpaceId) -> Option<Arc<dyn AppApi>> {
        Some(Self::with_space(self.core.clone(), space, true))
    }

    fn events(&self) -> broadcast::Receiver<AppEvent> {
        self.events.subscribe()
    }

    fn submit_candidates(
        &self,
        source: &str,
        candidates: Vec<apitorrent_types::automation::ReleaseCandidate>,
    ) -> BoxFuture<Result<apitorrent_types::automation::SubmitCandidatesOutcome, AppError>> {
        let core = self.core.clone();
        let source = format!("plugin:{source}");
        let space = self.scoped.then_some(self.space);
        Box::pin(async move { Ok(core.submit_candidates(space, &source, candidates).await?) })
    }

    fn set_blocklist(
        &self,
        plugin: &str,
        list: Vec<u8>,
    ) -> BoxFuture<Result<PluginBlocklist, AppError>> {
        let (core, plugin) = (self.core.clone(), plugin.to_owned());
        Box::pin(async move { Ok(core.set_plugin_blocklist(&plugin, list).await?) })
    }

    fn clear_blocklist(&self, plugin: &str) -> BoxFuture<Result<(), AppError>> {
        let (core, plugin) = (self.core.clone(), plugin.to_owned());
        Box::pin(async move {
            core.clear_plugin_blocklist(&plugin).await;
            Ok(())
        })
    }

    fn keep_blocklists(&self, plugins: &[String]) {
        self.core.keep_plugin_blocklists(plugins);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_save_paths_stay_under_the_download_directory() {
        let dl = Path::new("downloads");
        assert_eq!(
            plugin_save_path(dl, "tv/shows").unwrap(),
            Path::new("downloads").join("tv/shows").to_string_lossy()
        );
        for bad in ["", "/etc", "../up", "a/../../b", "C:\\x", "C:x"] {
            assert!(plugin_save_path(dl, bad).is_err(), "{bad}");
        }
    }
}
