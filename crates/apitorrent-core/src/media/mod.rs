//! Sharing films, music, and pictures with the TVs on a network, and with other apitorrent
//! servers.
//!
//! The settings say which torrents and [`folders`] are shared: nothing, until someone picks some.
//! [`Index`] turns those into folders and files under ids that say nothing about the torrents. TVs see
//! all of it (the server crate has their protocol); a token for playing media sees what its
//! space shares.

mod cache;
mod covers;
mod folders;
mod index;
pub(crate) mod servers;

use apitorrent_text::{Text, text};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_dlna::Criteria;
use apitorrent_types::media::{
    MediaEntry, MediaFolder, MediaPage, MediaSettings, MediaShare, MediaStatus, MediaUdpOffer,
    MediaUdpStatus, TvStatus,
};
use apitorrent_types::spaces::SpaceId;
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OnceCell};

pub use cache::Cached;
pub use covers::Cover;
pub use folders::OpenMedia;
use index::{FileIn, Index, ShareIn, Shared, TorrentIn, media_name};
pub use index::{Place, ROOT, View};
pub use servers::Passing;

use crate::content::{is_here, split, wanted};
use crate::{Core, CoreError, Key};

/// Where this server's id for TVs, and the secret behind the ids of what it shares, are.
pub(crate) const IDENTITY_KEY: &str = "media_identity";
/// How long what was found stays good, at least.
const FRESH: Duration = Duration::from_secs(5);
/// The same, when no torrent changed since.
const FRESH_UNCHANGED: Duration = Duration::from_mins(1);
/// Looking for the shared media takes at most one part in this of the time.
const SHARE_OF_TIME: u32 = 20;
/// Forget what was found when nobody asks for this long.
const KEEP: Duration = Duration::from_mins(10);
/// How many torrents are read before others get a turn at the lock.
const AT_ONCE: usize = 256;
/// The most entries in one answer.
pub const MOST_ENTRIES: usize = 1000;

const MAX_SHARES: usize = 100;
const MAX_FOLDERS: usize = 100;
/// How many network interfaces the media server for TVs is for at most.
const MAX_INTERFACES: usize = 16;
const MAX_NAME: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum MediaError {
    NotFound,
    BadSearch,
    /// It is on another server, which can't be asked now.
    Unreachable(Text),
}

impl MediaError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotFound => text!("no such folder or file in the shared media"),
            Self::BadSearch => text!("the search isn't one a player would send"),
            Self::Unreachable(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(MediaError);

impl MediaError {
    /// What the API calls it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::BadSearch => "bad_search",
            Self::Unreachable(_) => "server_unreachable",
        }
    }
}

/// Whether these settings can be used.
pub fn validate(s: &MediaSettings) -> Result<(), Text> {
    if s.shared.len() > MAX_SHARES {
        return Err(text!(
            "at most {most} spaces and labels can be shared",
            most = MAX_SHARES
        ));
    }
    if s.folders.len() > MAX_FOLDERS {
        return Err(text!(
            "at most {most} folders can be shared",
            most = MAX_FOLDERS
        ));
    }
    if s.tvs.name.chars().count() > MAX_NAME || s.tvs.name.chars().any(char::is_control) {
        return Err(text!(
            "the name TVs see can have at most {most} characters, all of them printable",
            most = MAX_NAME
        ));
    }
    if s.tvs.port == 0 {
        return Err(text!("the media server for TVs needs a port"));
    }
    if s.udp.port == 0 {
        return Err(text!("sending over UDP needs a port"));
    }
    let interfaces = s.tvs.interfaces().len();
    if s.tvs.enabled && interfaces == 0 {
        return Err(text!("the media server for TVs needs a network interface"));
    }
    if interfaces > MAX_INTERFACES {
        return Err(text!(
            "the media server for TVs can use at most {most} networks",
            most = MAX_INTERFACES
        ));
    }
    covers::validate(&s.covers)?;
    cache::validate(&s.cache)
}

/// What stays the same about this server for the TVs that know it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Identity {
    /// Its UUID.
    pub device: String,
    secret: String,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// Whether this is a stored [`Identity`] that can be read.
pub(crate) fn is_identity(stored: &str) -> bool {
    serde_json::from_str::<Identity>(stored).is_ok()
}

impl Identity {
    fn new() -> Self {
        // A random UUID (version 4).
        let n = rand::random::<u128>() & !(0xf << 76) & !(0x3 << 62) | (4 << 76) | (0x2 << 62);
        let h = format!("{n:032x}");
        Self {
            device: format!(
                "{}-{}-{}-{}-{}",
                &h[..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..]
            ),
            secret: hex::encode(rand::random::<[u8; 32]>()),
        }
    }
}

#[derive(Debug)]
pub(crate) struct MediaState {
    identity: OnceCell<Identity>,
    built: tokio::sync::Mutex<Option<Built>>,
    /// Counts the changes of what is shared (`SystemUpdateID`). It starts at the time, so it
    /// goes on after a restart.
    version: AtomicU32,
    /// The settings changed.
    changed: Notify,
    /// Counts the changes of the settings.
    settings: AtomicU64,
    tvs: Mutex<TvStatus>,
    udp: Mutex<Udp>,
    /// The settings changed, for whoever sends over UDP.
    udp_changed: Notify,
    servers: servers::Servers,
    folders: folders::Folders,
    cache: cache::CacheState,
    covers: covers::CoverState,
    /// Held while a server is added or removed.
    changing: tokio::sync::Mutex<()>,
}

/// How sending over UDP is doing.
#[derive(Debug, Clone, Default)]
struct Udp {
    offer: Option<MediaUdpOffer>,
    problem: Option<Text>,
}

/// What was shared when someone last looked.
#[derive(Debug)]
struct Built {
    index: Arc<Index>,
    fingerprint: u64,
    shares: Vec<MediaShare>,
    folders: Vec<MediaFolder>,
    /// The torrents map's write count before, and the count of changes in the folders.
    writes: (u64, u64),
    at: Instant,
    took: Duration,
    used: Instant,
}

impl Default for MediaState {
    fn default() -> Self {
        let now = u32::try_from(crate::now_ms() / 1000 % i64::from(u32::MAX)).unwrap_or(1);
        Self {
            identity: OnceCell::new(),
            built: tokio::sync::Mutex::default(),
            version: AtomicU32::new(now),
            changed: Notify::new(),
            settings: AtomicU64::new(0),
            tvs: Mutex::default(),
            udp: Mutex::default(),
            udp_changed: Notify::new(),
            servers: servers::Servers::default(),
            folders: folders::Folders::default(),
            cache: cache::CacheState::default(),
            covers: covers::CoverState::default(),
            changing: tokio::sync::Mutex::default(),
        }
    }
}

impl Core {
    /// Wait until settings are saved, or the media server for TVs has another reason to look
    /// at them again.
    pub async fn media_changed(&self) {
        self.inner.media.changed.notified().await;
    }

    /// Goes up with every change of the settings: what was shared before may no longer be.
    pub fn media_settings_version(&self) -> u64 {
        self.inner.media.settings.load(Ordering::SeqCst)
    }

    pub(crate) fn media_settings_changed(&self) {
        self.inner.media.settings.fetch_add(1, Ordering::SeqCst);
        self.inner.media.changed.notify_one();
        self.inner.media.udp_changed.notify_one();
        self.inner.media.cache.changed.notify_one();
        self.covers_settings_changed();
    }

    /// Players that keep what they were told have to ask again.
    fn media_looks_different(&self) {
        self.inner.media.version.fetch_add(1, Ordering::Relaxed);
    }

    /// The media server for TVs says how it is doing.
    pub fn set_tv_status(&self, status: TvStatus) {
        let mut now = self
            .inner
            .media
            .tvs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *now = status;
    }

    /// Wait until settings are saved, to look at those for sending over UDP again.
    pub async fn media_udp_changed(&self) {
        self.inner.media.udp_changed.notified().await;
    }

    /// Whoever sends over UDP says how that is doing.
    pub fn set_media_udp(&self, now: Result<Option<MediaUdpOffer>, Text>) {
        let now = match now {
            Ok(offer) => Udp {
                offer,
                problem: None,
            },
            Err(problem) => Udp {
                offer: None,
                problem: Some(problem),
            },
        };
        *self.udp() = now;
    }

    fn udp(&self) -> std::sync::MutexGuard<'_, Udp> {
        let udp = self.inner.media.udp.lock();
        udp.unwrap_or_else(PoisonError::into_inner)
    }

    /// Where files can be had over UDP, if they can.
    pub fn media_udp_offer(&self) -> Option<MediaUdpOffer> {
        self.udp().offer.clone()
    }

    pub async fn media_status(&self) -> Result<MediaStatus, CoreError> {
        let servers = self.other_media_servers().await?;
        let cache = self.media_cache_status();
        let folders = self.folder_status();
        let covers = self.covers_status();
        let udp = self.udp().clone();
        let tvs = self.inner.media.tvs.lock();
        Ok(MediaStatus {
            tvs: tvs.unwrap_or_else(PoisonError::into_inner).clone(),
            servers,
            cache,
            folders,
            covers,
            udp: MediaUdpStatus {
                port: udp.offer.map(|o| o.port),
                problem: udp.problem,
            },
        })
    }

    /// Its identity, if it ever needed one.
    async fn stored_media_identity(&self) -> Result<Option<Identity>, CoreError> {
        let stored = self.db(|db| db.meta(IDENTITY_KEY)).await?;
        Ok(stored.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub async fn media_identity(&self) -> Result<Identity, CoreError> {
        let made = self.inner.media.identity.get_or_try_init(|| async {
            self.db(|db| {
                let stored = db.meta(IDENTITY_KEY)?;
                if let Some(i) = stored.and_then(|s| serde_json::from_str(&s).ok()) {
                    return Ok(i);
                }
                let new = Identity::new();
                let json = serde_json::to_string(&new).expect("an identity serializes");
                db.set_meta(IDENTITY_KEY, &json)?;
                Ok(new)
            })
            .await
        });
        made.await.cloned()
    }

    /// Goes up when something is shared that wasn't, or no longer is. It counts what was seen:
    /// nobody looks unless someone asks.
    pub async fn media_version(&self) -> u32 {
        // It looks first.
        let _ = self.shared_media().await;
        self.inner.media.version.load(Ordering::Relaxed)
    }

    /// A folder or a file.
    pub async fn media_entry(&self, view: View, id: &str) -> Result<MediaEntry, MediaError> {
        let index = self.shared_media().await?;
        index.get(view, id).ok_or(MediaError::NotFound)
    }

    /// Part of what is in a folder, from entry `from` on.
    pub async fn media_children(
        &self,
        view: View,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let index = self.shared_media().await?;
        index
            .children(view, folder, from, most.min(MOST_ENTRIES))
            .ok_or(MediaError::NotFound)
    }

    /// Part of what fits `criteria` anywhere in a folder (see [`Criteria`]).
    pub async fn media_search(
        &self,
        view: View,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let criteria = Criteria::parse(criteria).ok_or(MediaError::BadSearch)?;
        let index = self.shared_media().await?;
        let folder = folder.to_owned();
        // It may go through very many.
        tokio::task::spawn_blocking(move || {
            index.search(view, &folder, &criteria, from, most.min(MOST_ENTRIES))
        })
        .await
        .expect("searching the shared media panicked")
        .ok_or(MediaError::NotFound)
    }

    /// Where a shared file is.
    pub async fn media_file(&self, view: View, id: &str) -> Result<Place, MediaError> {
        let index = self.shared_media().await?;
        index.file(view, id).ok_or(MediaError::NotFound)
    }

    /// What is shared now, or was a few seconds ago.
    async fn shared_media(&self) -> Result<Arc<Index>, MediaError> {
        let state = &self.inner.media;
        let settings = self.settings().media;
        let (shares, folders) = (settings.shared, settings.folders);
        let mut built = state.built.lock().await;
        self.look_at_folders(&folders);
        let writes = || (self.inner.torrents.writes(), state.folders.changes());
        if let Some(b) = built.as_mut() {
            let fresh = if b.writes == writes() {
                FRESH_UNCHANGED
            } else {
                FRESH
            };
            let same = b.shares == shares && b.folders == folders;
            if same && b.at.elapsed() < fresh.max(b.took * SHARE_OF_TIME) {
                b.used = Instant::now();
                return Ok(b.index.clone());
            }
        }
        let files = self.folder_files(&folders).await;
        let writes = writes();
        let started = Instant::now();
        let found = self.find_media(&shares, &folders, files).await;
        let mut index = found.map_err(|e| {
            tracing::error!(error = %e, "couldn't list the shared media");
            MediaError::NotFound
        })?;
        let fingerprint = index.fingerprint();
        let before = built.as_ref().map(|b| b.fingerprint);
        if before != Some(fingerprint) {
            state.version.fetch_add(1, Ordering::Relaxed);
            // There may be titles nobody looked up yet.
            state.covers.wake.notify_one();
        }
        if before.is_none() {
            self.forget_media_later();
        }
        index.titles = state.covers.titles.clone();
        let index = Arc::new(index);
        *built = Some(Built {
            index: index.clone(),
            fingerprint,
            shares,
            folders,
            writes,
            at: Instant::now(),
            took: started.elapsed(),
            used: Instant::now(),
        });
        Ok(index)
    }

    fn forget_media_later(&self) {
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEEP).await;
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                let mut built = inner.media.built.lock().await;
                if built.as_ref().is_none_or(|b| b.used.elapsed() >= KEEP) {
                    *built = None;
                    inner.media.folders.forget();
                    return;
                }
            }
        });
    }

    /// Look through the shared torrents, and what was found in the shared folders.
    async fn find_media(
        &self,
        shares: &[MediaShare],
        folders: &[MediaFolder],
        files: Vec<Arc<Vec<folders::OnDisk>>>,
    ) -> Result<Index, CoreError> {
        let identity = self.media_identity().await?;
        let titles = self.share_titles(shares, folders);
        let first = shares.len();
        let core = self.clone();
        let shares = shares.to_vec();
        let (mut torrents, stopped) = tokio::task::spawn_blocking(move || core.shared(&shares))
            .await
            .expect("looking for shared media panicked");
        // A stopped torrent gives only what it has.
        let checked = futures_util::stream::iter(stopped)
            .map(|(mut t, torrent, handle)| async move {
                let have = handle.have().await?;
                let layout = apitorrent_engine::layout::Layout::from_info(&torrent.info);
                t.files.retain(|f| match f.place {
                    Place::Torrent(_, index) => is_here(&layout, &have, index),
                    Place::Disk(_) => true,
                });
                Some(t)
            })
            .buffer_unordered(16)
            .filter_map(std::future::ready)
            .collect::<Vec<_>>()
            .await;
        torrents.extend(checked);
        let core = self.clone();
        let index = tokio::task::spawn_blocking(move || {
            if files.iter().any(|f| !f.is_empty()) {
                let theirs = core.torrent_paths();
                for (at, files) in files.iter().enumerate() {
                    let free = files.iter().filter(|f| !theirs.contains(&f.path));
                    torrents.extend(folders::releases(first + at, free));
                }
            }
            Index::build(identity.secret.as_bytes(), titles, torrents)
        });
        Ok(index.await.expect("sorting the shared media panicked"))
    }

    /// What the folders of the shares are called: the label, or the space for all of it. Two
    /// spaces' labels with one name get their space's name too, and a folder with a name that is
    /// taken that of the folder it is in.
    fn share_titles(&self, shares: &[MediaShare], folders: &[MediaFolder]) -> Vec<ShareIn> {
        let same = |label: &String| {
            let with = shares.iter().filter(|s| s.label.as_ref() == Some(label));
            with.count() > 1
        };
        let space_name = |id: SpaceId| {
            let space = self.space(id);
            space.map_or_else(|_| id.to_string(), |s| s.name)
        };
        let mut all: Vec<ShareIn> = shares
            .iter()
            .map(|s| {
                let space = || space_name(s.space);
                ShareIn {
                    space: s.space,
                    what: Shared::Torrents(s.label.clone()),
                    space_name: space(),
                    title: match &s.label {
                        Some(l) if same(l) => format!("{l} ({})", space()),
                        Some(l) => l.clone(),
                        None => space(),
                    },
                }
            })
            .collect();
        let name = |path: Option<&Path>| {
            let name = path.and_then(Path::file_name);
            name.map(|n| n.to_string_lossy().into_owned())
        };
        for f in folders {
            let path = Path::new(&f.path);
            let mut title = name(Some(path)).unwrap_or_else(|| f.path.clone());
            if all.iter().any(|s| s.title == title)
                && let Some(parent) = name(path.parent())
            {
                title = format!("{title} ({parent})");
            }
            all.push(ShareIn {
                space: f.space,
                what: Shared::Folder(f.path.clone()),
                space_name: space_name(f.space),
                title,
            });
        }
        all
    }

    /// The media files of the shared torrents. Of the stopped ones that lack something, all
    /// files are listed apart, to be checked.
    #[allow(clippy::type_complexity, reason = "used once, just above")]
    fn shared(
        &self,
        shares: &[MediaShare],
    ) -> (
        Vec<TorrentIn>,
        Vec<(
            TorrentIn,
            Arc<apitorrent_metainfo::Torrent>,
            apitorrent_engine::TorrentHandle,
        )>,
    ) {
        let torrents = || self.inner.torrents.read().expect("torrents lock poisoned");
        let mut picked: Vec<(usize, Key)> = Vec::new();
        for (key, e) in torrents().iter() {
            for (at, s) in shares.iter().enumerate() {
                if s.space == key.space && (s.label.is_none() || s.label == e.label) {
                    picked.push((at, key.clone()));
                }
            }
        }
        // The same order every time.
        picked.sort_unstable();
        let (mut whole, mut stopped) = (Vec::new(), Vec::new());
        for some in picked.chunks(AT_ONCE) {
            let torrents = torrents();
            for (share, key) in some {
                let Some(e) = torrents.get(key) else {
                    continue;
                };
                let files: Vec<FileIn> = Self::shown_paths(e)
                    .now
                    .iter()
                    .zip(&e.torrent.info.files)
                    .enumerate()
                    .filter(|(index, (_, f))| !f.is_pad() && wanted(&e.file_priorities, *index))
                    .filter(|(_, (path, _))| {
                        let name = path.rsplit_once('/').map_or(path.as_str(), |(_, n)| n);
                        media_name(name).is_some()
                    })
                    .map(|(index, (path, f))| FileIn {
                        place: Place::Torrent(key.clone(), index),
                        number: index.to_string(),
                        path: split(path),
                        length: f.length,
                    })
                    .collect();
                if files.is_empty() {
                    continue;
                }
                let found = TorrentIn {
                    share: *share,
                    within: Vec::new(),
                    id: key.id.clone(),
                    name: e.name().to_owned(),
                    added_at: e.added_at,
                    files,
                };
                let runs = !e.paused && !e.queued;
                let stats = e.stats_seen.lock().expect("stats lock poisoned");
                if runs || stats.borrow().finished {
                    whole.push(found);
                } else {
                    stopped.push((found, e.torrent.clone(), e.handle.clone()));
                }
            }
        }
        (whole, stopped)
    }

    /// Refuse to share what isn't there.
    pub(crate) fn check_shares(&self, s: &mut MediaSettings) -> Result<(), CoreError> {
        let mut seen: Vec<MediaShare> = Vec::new();
        for share in std::mem::take(&mut s.shared) {
            if self.space(share.space).is_err() {
                return Err(CoreError::InvalidRequest(text!(
                    "a space whose media is shared doesn't exist"
                )));
            }
            if !seen.contains(&share) {
                seen.push(share);
            }
        }
        s.shared = seen;
        let mut seen: Vec<MediaFolder> = Vec::new();
        for folder in std::mem::take(&mut s.folders) {
            let folder = MediaFolder {
                path: folder.path.trim().to_owned(),
                space: folder.space,
            };
            if self.space(folder.space).is_err() {
                return Err(CoreError::InvalidRequest(text!(
                    "a space whose media is shared doesn't exist"
                )));
            }
            let path = Path::new(&folder.path);
            let up = path.components().any(|c| c == Component::ParentDir);
            if !path.is_absolute() || up {
                return Err(CoreError::InvalidRequest(text!(
                    "a shared folder must be a full path on the server: \"{path}\"",
                    path = folder.path
                )));
            }
            if !seen.contains(&folder) {
                seen.push(folder);
            }
        }
        s.folders = seen;
        Ok(())
    }

    /// A deleted space's id may go to a new one, which didn't choose to share anything.
    pub(crate) async fn stop_sharing(&self, space: SpaceId) -> Result<(), CoreError> {
        let mut s = self.settings();
        let before = s.media.clone();
        s.media.shared.retain(|m| m.space != space);
        s.media.folders.retain(|m| m.space != space);
        if s.media == before {
            return Ok(());
        }
        self.set_settings(s).await
    }
}

#[cfg(test)]
mod tests {
    use apitorrent_types::media::TvSettings;

    use super::*;

    #[test]
    fn settings() {
        let ok = |tvs: TvSettings| {
            validate(&MediaSettings {
                tvs,
                ..MediaSettings::default()
            })
            .is_ok()
        };
        let on = TvSettings {
            enabled: true,
            interface: "eth0".into(),
            ..TvSettings::default()
        };
        assert!(ok(TvSettings::default()) && ok(on.clone()));
        assert!(ok(TvSettings {
            interface: String::new(),
            more_interfaces: vec!["eth1".into()],
            ..on.clone()
        }));
        for bad in [
            TvSettings {
                interface: " ".into(),
                ..on.clone()
            },
            TvSettings {
                more_interfaces: (0..MAX_INTERFACES).map(|i| format!("vlan{i}")).collect(),
                ..on.clone()
            },
            TvSettings {
                port: 0,
                ..on.clone()
            },
            TvSettings {
                name: "a\nb".into(),
                ..on.clone()
            },
            TvSettings {
                name: "x".repeat(65),
                ..on
            },
        ] {
            assert!(!ok(bad.clone()), "{bad:?}");
        }
    }

    #[test]
    fn a_uuid() {
        let i = Identity::new();
        assert_eq!(i.device.len(), 36);
        assert_eq!(i.device.as_bytes()[14], b'4');
        assert!(b"89ab".contains(&i.device.as_bytes()[19]));
        assert!(!format!("{i:?}").contains(&i.secret));
    }
}
