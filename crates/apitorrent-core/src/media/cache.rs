//! Copies of what TVs play from other servers ([`apitorrent_media::cache`]), as the settings say.

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apitorrent_media::cache::{Cache, EVERY, Limits, clear};
use apitorrent_types::media::{MediaCacheSettings, MediaCacheStatus, MediaSettings};

use crate::{Core, CoreError};

const GIB: u64 = 1 << 30;
/// A film of an hour takes about this much.
const LEAST: u64 = GIB;
const MOST: u64 = 1 << 50;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("work on the copies of films panicked")
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether these settings can be used.
pub(super) fn validate(s: &MediaCacheSettings) -> Result<(), Text> {
    if s.enabled && s.max_size != 0 && !(LEAST..=MOST).contains(&s.max_size) {
        return Err(text!(
            "the size limit for copies from other servers must be at least 1 GiB, or 0 for no limit"
        ));
    }
    let folder = s.folder.trim();
    let path = Path::new(folder);
    let usable = path.is_absolute() && crate::spaces::plain(path) && !crate::trash::inside(path);
    if !folder.is_empty() && !usable {
        return Err(text!(
            "the folder for copies of films must be a full path without `..`, and not in the trash: \"{folder}\"",
            folder
        ));
    }
    Ok(())
}

impl Core {
    pub(super) fn media_cache(&self) -> Option<Arc<Cache>> {
        locked(&self.inner.media.cache.now).clone()
    }

    pub(super) fn media_cache_status(&self) -> MediaCacheStatus {
        let status = self.media_cache().map(|c| c.status());
        status.unwrap_or_else(|| MediaCacheStatus {
            problem: locked(&self.inner.media.cache.problem).clone(),
            ..MediaCacheStatus::default()
        })
    }

    /// Refuse a folder where something would take the copies for downloads.
    pub(crate) fn check_media_cache(&self, s: &mut MediaSettings) -> Result<(), CoreError> {
        let new = &mut s.cache;
        new.folder = new.folder.trim().to_owned();
        if !new.enabled || new.folder.is_empty() || *new == self.settings().media.cache {
            return Ok(());
        }
        let path = Path::new(&new.folder);
        let own = &self.inner.config.data_dir;
        let mut taken = self.folders_in_use();
        taken.retain(|t| t != own && path.starts_with(t));
        if let Some(t) = taken.first() {
            return Err(CoreError::InvalidRequest(text!(
                "the copies of films can't be in {folder}, where torrents download to",
                folder = t.display()
            )));
        }
        Ok(())
    }

    /// Keep films as the settings say, until the server stops.
    pub(crate) async fn media_cache_loop(self) {
        let mut tick = tokio::time::interval(EVERY);
        let mut before = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = self.inner.media.cache.changed.notified() => {}
                () = self.inner.stop.notified() => return,
            }
            let settings = self.settings().media.cache;
            // Nothing to do, and not worth waking a disk for.
            if !settings.enabled && before.as_ref() == Some(&settings) {
                continue;
            }
            self.apply_media_cache(&settings).await;
            if let Some(cache) = self.media_cache() {
                cache.sweep().await;
            }
            before = Some(settings);
        }
    }

    async fn apply_media_cache(&self, s: &MediaCacheSettings) {
        let state = &self.inner.media.cache;
        let _one = state.applying.lock().await;
        if self.stopping() {
            return;
        }
        // One that never kept anything has nothing to clear, and needs no identity yet: a backup
        // may still bring its own.
        let own = if s.enabled {
            self.media_identity().await.map(Some)
        } else {
            self.stored_media_identity().await
        };
        let root = match own {
            Ok(None) => return,
            // Two servers may share a folder, and mustn't delete each other's copies.
            Ok(Some(own)) => {
                let folder = if s.folder.is_empty() {
                    self.inner.config.data_dir.clone()
                } else {
                    PathBuf::from(&s.folder)
                };
                folder.join(format!("media-cache-{}", &own.device[..8]))
            }
            Err(e) => {
                *locked(&state.problem) = Some(Text::of(&e));
                return;
            }
        };
        let limits = Limits::of(s, self.settings().min_free_space);
        let now = self.media_cache();
        if let Some(cache) = now {
            if s.enabled && cache.root() == root {
                cache.limit(limits);
                return;
            }
            *locked(&state.now) = None;
            cache.close(true).await;
        }
        *locked(&state.problem) = None;
        if !s.enabled {
            // The server may have stopped before it had deleted them.
            return blocking(move || clear(&root)).await;
        }
        let opened = match self.media_server_list().await {
            Ok(servers) => {
                let shown = root.display().to_string();
                let opened = blocking(move || Cache::open(root, limits, &servers)).await;
                opened.map_err(|e| text!("{folder}: {why}", folder = shown, why = e))
            }
            Err(e) => Err(e.text()),
        };
        match opened {
            Ok(cache) => *locked(&state.now) = Some(cache),
            Err(problem) => {
                tracing::warn!(%problem, "films from other servers can't be kept");
                *locked(&state.problem) = Some(problem);
            }
        }
    }

    /// The server stops.
    pub(crate) async fn close_media_cache(&self) {
        let state = &self.inner.media.cache;
        let _one = state.applying.lock().await;
        let cache = locked(&state.now).take();
        if let Some(cache) = cache {
            cache.close(false).await;
        }
    }
}

/// The copies, as far as there are any.
#[derive(Debug, Default)]
pub(super) struct CacheState {
    now: Mutex<Option<Arc<Cache>>>,
    /// Why there are none though there should be.
    problem: Mutex<Option<Text>>,
    pub changed: tokio::sync::Notify,
    /// Held while the settings are applied.
    applying: tokio::sync::Mutex<()>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn settings() {
        let ok = |s: MediaCacheSettings| validate(&s).is_ok();
        assert!(ok(MediaCacheSettings::default()));
        for folder in ["films", "../films"] {
            let folder = folder.to_owned();
            assert!(!ok(MediaCacheSettings {
                folder,
                ..MediaCacheSettings::default()
            }));
        }
        let sized = |enabled, max_size| MediaCacheSettings {
            enabled,
            max_size,
            ..MediaCacheSettings::default()
        };
        assert!(ok(sized(false, MIB)) && !ok(sized(true, MIB)) && ok(sized(true, 0)));
    }
}
