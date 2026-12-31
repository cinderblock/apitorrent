//! Restoring a backup into the running server.
//!
//! - First it is read into a folder of its own ([`Staged`]), and [`Core::preview_restore`]
//!   says what would happen. Nothing changes before [`Core::restore_backup`].
//! - Restoring adds. No torrent and no space is removed, and a torrent that is here already
//!   stays as it is. Settings are only replaced if that was asked for.
//! - No file is touched. A torrent starts by itself only if the files the backup had are
//!   there and unchanged (`plan`); otherwise it is paused, so nothing is downloaded over them.
//! - Rules come back switched off, plugins wait for approval, and users and sessions come back
//!   only if that was asked for: a backup may come from anywhere, and nothing may start
//!   something, or let someone in, unseen.
//! - What isn't a torrent, a setting, a rule, a user, or a plugin is in `more`.
//! - An encrypted one waits for its passphrase ([`Locked`]), unless the saved one opens it.

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use age::secrecy::SecretString;
use apitorrent_plugin_api::{PluginData, PluginError, PluginService};
use apitorrent_types::Settings;
use apitorrent_types::automation::RuleSpec;
use apitorrent_types::backup::{
    FolderMapping, OpenedBackup, PreviewRestoreRequest, RestoreFolder, RestoreMore, RestorePlugin,
    RestorePreview, RestoreRequest, RestoreRule, RestoreSkip, RestoreSpace, RestoreStatus,
    RestoreUser, Restored, UnlockBackupRequest,
};
use apitorrent_types::i2p::{I2pSettings, RouterWay};
use apitorrent_types::network::ProxyWay;
use apitorrent_types::spaces::{
    CreateSpaceRequest, DEFAULT_SPACE, Space, SpaceId, SpaceSettings, UpdateSpaceRequest,
};
use tempfile::{NamedTempFile, TempDir};
use zip::ZipArchive;

use super::more::{Cx, Tally};
use super::parts::{IdsHere, Parts, SavedRule};
use super::plan::{Planned, Target, here, here_string, move_completed_here};
use super::{DATABASE, FORMAT, MANIFEST, Manifest, blocking, crypt, secrets, why};
use crate::adapters::Link;
use crate::db::{Database, ImportedRow, NewImport, backup::SCHEMA};
use crate::{Core, CoreError, Key, SETTINGS_KEY, held_dir_for, spaces, unfinished};

/// How many torrents are added at a time.
const BATCH: usize = 50;
/// The most torrents named in a list of those left out.
const MAX_SKIPPED: usize = 200;
/// Folders shown are joined into their parents until there are this many.
const MAX_FOLDERS: usize = 12;
const MAX_MANIFEST: u64 = 64 * 1024;
/// A database is at most this many times as big as its backup. Real ones are far from it.
const MAX_RATIO: u64 = 200;
const MIN_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) type Map = Vec<(String, String)>;

/// A backup that was read, and can be restored.
pub(crate) struct Staged {
    token: String,
    pub(super) manifest: Manifest,
    /// Closed before its folder goes.
    pub(super) db: Mutex<Database>,
    spaces: Vec<Space>,
    settings: Option<Settings>,
    pub(super) parts: Parts,
    /// When it was last looked at.
    used: Mutex<Instant>,
    _dir: TempDir,
}

/// An encrypted backup that waits for its passphrase.
pub(crate) struct Locked {
    token: String,
    file: Arc<File>,
    used: Mutex<Instant>,
}

impl std::fmt::Debug for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Locked").finish_non_exhaustive()
    }
}

fn new_token() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// `Err` says what is wrong with a backup.
fn bad(why: impl apitorrent_text::ToValue) -> CoreError {
    CoreError::InvalidRequest(text!("can't use this backup: {why}", why))
}

fn not_open() -> CoreError {
    CoreError::InvalidRequest(text!("this backup isn't open any more. Choose it again"))
}

impl std::fmt::Debug for Staged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Staged")
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}

impl Staged {
    /// Read a backup into a new folder in `work`. `Err` says what is wrong with it.
    fn read(file: File, work: &Path) -> Result<Self, CoreError> {
        let not_one = |_| bad("it isn't an apitorrent backup");
        let size = file.metadata()?.len();
        let mut zip = ZipArchive::new(BufReader::new(file)).map_err(not_one)?;
        let mut json = Vec::new();
        zip.by_name(MANIFEST)
            .map_err(not_one)?
            .take(MAX_MANIFEST)
            .read_to_end(&mut json)?;
        let newer = |version: &str| {
            let by = if version.is_empty() {
                "a newer version of apitorrent".to_owned()
            } else {
                format!("apitorrent {version}")
            };
            bad(format_args!(
                "it was made by {by}, and this server runs {}. Update this server first",
                env!("CARGO_PKG_VERSION")
            ))
        };
        // The parts that every format has.
        let about: serde_json::Value =
            serde_json::from_slice(&json).map_err(|_| bad("the backup info is damaged"))?;
        if about["format"]
            .as_u64()
            .is_some_and(|f| f > u64::from(FORMAT))
        {
            return Err(newer(about["version"].as_str().unwrap_or("")));
        }
        let manifest: Manifest =
            serde_json::from_value(about).map_err(|_| bad("the backup info is damaged"))?;
        if manifest.schema > SCHEMA {
            return Err(newer(&manifest.version));
        }
        if manifest.database_bytes > size.saturating_mul(MAX_RATIO).max(MIN_LIMIT) {
            return Err(bad(
                "it looks damaged: its database is larger than the file allows",
            ));
        }
        let dir = tempfile::tempdir_in(work)?;
        let path = dir.path().join(DATABASE);
        let entry = zip.by_name(DATABASE).map_err(not_one)?;
        let mut entry = entry.take(manifest.database_bytes + 1);
        let copied = io::copy(&mut entry, &mut File::create(&path)?)
            .map_err(|e| bad(format_args!("it is damaged: {e}")))?;
        if copied != manifest.database_bytes {
            return Err(bad("its database is incomplete"));
        }
        drop(entry);
        let parts = Parts::read(&mut zip).map_err(bad)?;
        let db = Database::open_backup(&path).map_err(bad)?;
        let settings = db
            .meta(SETTINGS_KEY)?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| bad(format_args!("its settings can't be read: {e}")))?;
        Ok(Self {
            token: new_token(),
            manifest,
            spaces: db.spaces()?,
            db: Mutex::new(db),
            settings,
            parts,
            used: Mutex::new(Instant::now()),
            _dir: dir,
        })
    }

    /// Plan one of its torrents. `None` if it has none with this key.
    fn plan(
        &self,
        key: &Key,
        target: &Target,
        map: &Map,
    ) -> rusqlite::Result<Option<Result<Planned, Text>>> {
        let (row, extras) = {
            let db = self.db.lock().expect("backup lock poisoned");
            let Some(row) = db.torrent(key)? else {
                return Ok(None);
            };
            (row, db.torrent_extras(key)?)
        };
        let mut planned = target.plan(row, extras, map, self.manifest.created_at);
        if !self.manifest.secrets
            && let Ok(p) = &mut planned
        {
            let row = &p.row;
            // Its own list of trackers goes before the one in the `.torrent`.
            let where_from = [
                row.trackers.as_deref().unwrap_or_default().as_bytes(),
                row.magnet.as_deref().unwrap_or_default().as_bytes(),
                if row.trackers.is_none() {
                    &row.torrent
                } else {
                    &[]
                },
            ];
            p.without_passkey = where_from.into_iter().any(secrets::left_out);
            p.row.paused |= p.without_passkey;
        }
        Ok(Some(planned))
    }

    /// Its settings for this server, which has `now`. `ids` has the ids of its spaces here.
    pub(super) fn settings_here(
        &self,
        map: &Map,
        now: &Settings,
        ids: &HashMap<SpaceId, SpaceId>,
    ) -> Option<Settings> {
        let mut s = self.settings.clone()?;
        move_completed_here(&mut s.move_completed, map);
        for g in &mut s.groups {
            if let Some(m) = &mut g.move_completed {
                move_completed_here(m, map);
            }
            if let Some(u) = &mut g.unpack {
                u.to = here_string(&u.to, map);
            }
        }
        s.unpack.to = here_string(&s.unpack.to, map);
        s.unfinished.folder = here_string(&s.unfinished.folder, map);
        s.backup.folder = here_string(&s.backup.folder, map);
        s.watch_folders.retain_mut(|w| {
            w.path = here_string(&w.path, map);
            if let Some(p) = &mut w.options.save_path {
                *p = here_string(p, map);
            }
            if let Some(m) = &mut w.options.move_completed {
                move_completed_here(m, map);
            }
            if let Some(u) = &mut w.options.unpack {
                u.to = here_string(&u.to, map);
            }
            ids.get(&w.space).inspect(|id| w.space = **id).is_some()
        });
        s.media
            .shared
            .retain_mut(|m| ids.get(&m.space).inspect(|id| m.space = **id).is_some());
        s.media.folders.retain_mut(|f| {
            f.path = here_string(&f.path, map);
            ids.get(&f.space).inspect(|id| f.space = **id).is_some()
        });
        // The network interfaces are this machine's. Settings without a password would keep
        // the one that is here; an empty one removes it.
        s.networks.clone_from(&now.networks);
        s.media.tvs.clone_from(&now.media.tvs);
        // So are the ports that its router lets in.
        s.media.udp.clone_from(&now.media.udp);
        if matches!(s.proxy.way, Some(ProxyWay::Own { .. })) {
            s.proxy.way.clone_from(&now.proxy.way);
        }
        if let Some(i2p) = &mut s.i2p
            && let Some(RouterWay::Own {
                interface: Some(_), ..
            }) = i2p.way
        {
            i2p.way = now.i2p.as_ref().and_then(|i| i.way.clone());
        }
        // Never in a backup.
        s.backup.passphrase.clone_from(&now.backup.passphrase);
        if !self.manifest.secrets {
            keep_secrets(&mut s, now);
        }
        say_passwords(&mut s);
        Some(s)
    }
}

/// Take from this server what was left out of a backup's settings.
fn keep_secrets(s: &mut Settings, now: &Settings) {
    // A password goes only where it went before.
    let same = |a: (&str, u16, &str), b: (&str, u16, &str)| a == b;
    if same(
        (&s.proxy.host, s.proxy.port, &s.proxy.username),
        (&now.proxy.host, now.proxy.port, &now.proxy.username),
    ) {
        s.proxy.password.clone_from(&now.proxy.password);
    }
    if let Some(own) = s.i2p.as_mut().and_then(I2pSettings::own_proxy_mut)
        && let Some(here) = now.i2p.as_ref().and_then(I2pSettings::own_proxy)
        && same(
            (&own.host, own.port, &own.username),
            (&here.host, here.port, &here.username),
        )
    {
        own.password.clone_from(&here.password);
    }
    s.unpack_passwords.clone_from(&now.unpack_passwords);
    s.media.covers.token.clone_from(&now.media.covers.token);
    let mut without = secrets::Stripper::default();
    if s.blocklist.source == without.settings(now).blocklist.source {
        s.blocklist.source.clone_from(&now.blocklist.source);
    }
    let placeholder = |tiers: &[Vec<String>]| {
        tiers
            .iter()
            .flatten()
            .any(|u| secrets::left_out(u.as_bytes()))
    };
    if placeholder(&s.new_torrent_trackers) {
        s.new_torrent_trackers.clone_from(&now.new_torrent_trackers);
    }
}

/// Say that a password that isn't there is none, rather than one that isn't told.
fn say_passwords(s: &mut Settings) {
    s.proxy.password.get_or_insert_default();
    s.proxy.password_set = false;
    if let Some(own) = s.i2p.as_mut().and_then(I2pSettings::own_proxy_mut) {
        own.password.get_or_insert_default();
        own.password_set = false;
    }
    s.unpack_passwords.get_or_insert_default();
    s.media.covers.token.get_or_insert_default();
    s.media.covers.token_set = false;
}

fn space_settings_here(s: &SpaceSettings, map: &Map) -> SpaceSettings {
    let mut s = s.clone();
    for r in &mut s.storage_roots {
        *r = here_string(r, map);
    }
    if let Some(d) = &mut s.download_dir {
        *d = here_string(d, map);
    }
    if let Some(m) = &mut s.move_completed {
        move_completed_here(m, map);
    }
    for r in &mut s.folder_rules {
        // Below the space's download folder, unless it is a full path.
        let mapped = here(&r.folder, map);
        if mapped.is_absolute() {
            r.folder = mapped.to_string_lossy().into_owned();
        }
    }
    s
}

/// The names of the settings that differ.
fn differing(a: &Settings, b: &Settings) -> Vec<String> {
    let of = |s: &Settings| {
        let mut s = s.clone();
        say_passwords(&mut s);
        // Backups from before there was a choice don't say.
        s.proxy.way.get_or_insert_default();
        if let Some(i2p) = &mut s.i2p {
            i2p.way.get_or_insert_default();
        }
        serde_json::to_value(s).expect("settings serialize")
    };
    let (a, b) = (of(a), of(b));
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return Vec::new();
    };
    a.iter()
        .filter(|(k, v)| b.get(*k) != Some(v))
        .map(|(k, _)| k.clone())
        .collect()
}

fn mappings(folders: Vec<FolderMapping>) -> Result<Map, CoreError> {
    folders
        .into_iter()
        .map(|m| (m.from.trim().to_owned(), m.to.trim().to_owned()))
        .filter(|(from, to)| !from.is_empty() && !to.is_empty() && from != to)
        .map(|(from, to)| {
            let path = Path::new(&to);
            if !path.is_absolute() {
                Err(CoreError::InvalidRequest(text!(
                    "{to} isn't a full path on this server",
                    to
                )))
            } else if !spaces::plain(path) {
                Err(CoreError::InvalidRequest(text!(
                    "{to} can't be used because it contains \"..\"",
                    to
                )))
            } else {
                Ok((from, to))
            }
        })
        .collect()
}

/// A backup's space, and where it goes.
struct Going {
    space: Space,
    /// The one here with its slug.
    live: Option<Space>,
    /// `Err` says why the space can't be created.
    target: Result<Target, Text>,
}

fn skip(list: &mut Vec<RestoreSkip>, total: &mut u32, name: String, reason: Text) {
    *total += 1;
    if list.len() < MAX_SKIPPED {
        list.push(RestoreSkip { name, reason });
    }
}

impl Core {
    /// A new file for a backup to be written to, for [`Self::read_backup`].
    pub async fn backup_upload(&self) -> Result<NamedTempFile, CoreError> {
        let work = self.backup_work();
        blocking(move || {
            std::fs::create_dir_all(&work)?;
            Ok(NamedTempFile::new_in(work)?)
        })
        .await
    }

    /// Open a backup, and say what restoring it would do. An encrypted one that the saved
    /// passphrase doesn't open waits for [`Self::unlock_backup`].
    pub async fn read_backup(&self, file: File) -> Result<OpenedBackup, CoreError> {
        if self.restoring() {
            return Err(CoreError::Busy(text!("a backup is being restored")));
        }
        // The one opened before makes room first.
        self.set_staged(None);
        self.set_locked(None);
        let (file, encrypted) = blocking(move || {
            let encrypted = crypt::is_encrypted(&file)?;
            Ok::<_, CoreError>((file, encrypted))
        })
        .await?;
        if !encrypted {
            return self.stage(file).await;
        }
        let file = Arc::new(file);
        let saved = self.settings().backup.passphrase;
        if let Some(saved) = saved.filter(|p| !p.is_empty())
            && let Some(plain) = self.decrypt(file.clone(), saved).await?
        {
            return self.stage(plain).await;
        }
        let token = new_token();
        self.set_locked(Some(Arc::new(Locked {
            token: token.clone(),
            file,
            used: Mutex::new(Instant::now()),
        })));
        Ok(OpenedBackup {
            token,
            preview: None,
        })
    }

    /// Decrypt a backup that was opened, and say what restoring it would do.
    pub async fn unlock_backup(&self, req: UnlockBackupRequest) -> Result<OpenedBackup, CoreError> {
        let locked = self
            .backups_state()
            .locked
            .lock()
            .expect("backup lock poisoned")
            .clone()
            .filter(|l| l.token == req.token)
            .ok_or_else(not_open)?;
        *locked.used.lock().expect("backup lock poisoned") = Instant::now();
        let plain = self
            .decrypt(locked.file.clone(), req.passphrase)
            .await?
            .ok_or_else(|| {
                CoreError::InvalidRequest(text!("that isn't the passphrase for this backup"))
            })?;
        self.set_locked(None);
        self.stage(plain).await
    }

    /// `None`: not with this passphrase.
    async fn decrypt(
        &self,
        file: Arc<File>,
        passphrase: String,
    ) -> Result<Option<File>, CoreError> {
        let Ok(_trying) = self.backups_state().trying.try_lock() else {
            return Err(CoreError::Busy(text!("a backup is already being opened")));
        };
        let work = self.backup_work();
        blocking(move || {
            std::fs::create_dir_all(&work)?;
            let mut plain = tempfile::tempfile_in(&work)?;
            (&*file).rewind()?;
            match crypt::decrypt(&*file, &mut plain, &SecretString::from(passphrase)) {
                Ok(()) => {
                    plain.rewind()?;
                    Ok(Some(plain))
                }
                Err(crypt::Locked::WrongPassphrase) => Ok(None),
                Err(crypt::Locked::Broken(why)) => {
                    Err(bad(format_args!("it can't be decrypted: {why}")))
                }
            }
        })
        .await
    }

    async fn stage(&self, file: File) -> Result<OpenedBackup, CoreError> {
        let work = self.backup_work();
        let staged = blocking(move || {
            std::fs::create_dir_all(&work)?;
            Staged::read(file, &work)
        })
        .await?;
        let req = PreviewRestoreRequest {
            token: staged.token.clone(),
            folders: Vec::new(),
            settings: false,
        };
        self.set_staged(Some(Arc::new(staged)));
        let preview = self.preview_restore(req).await?;
        Ok(OpenedBackup {
            token: preview.token.clone(),
            preview: Some(preview),
        })
    }

    fn set_locked(&self, locked: Option<Arc<Locked>>) {
        *self
            .backups_state()
            .locked
            .lock()
            .expect("backup lock poisoned") = locked;
    }

    fn set_staged(&self, staged: Option<Arc<Staged>>) {
        *self
            .backups_state()
            .staged
            .lock()
            .expect("backup lock poisoned") = staged;
    }

    /// Delete the backup that was opened, or only if nobody looked at it for `unused`.
    pub(crate) fn forget_staged(&self, unused: Option<Duration>) {
        fn forget<T>(
            opened: &Mutex<Option<Arc<T>>>,
            used: fn(&T) -> &Mutex<Instant>,
            unused: Option<Duration>,
        ) {
            let mut opened = opened.lock().expect("backup lock poisoned");
            let recent = opened.as_ref().is_some_and(|o| {
                let used = used(o).lock().expect("backup lock poisoned").elapsed();
                unused.is_some_and(|max| used < max)
            });
            if !recent {
                *opened = None;
            }
        }
        let state = self.backups_state();
        forget(&state.staged, |s| &s.used, unused);
        forget(&state.locked, |l| &l.used, unused);
    }

    fn staged(&self, token: &str) -> Result<Arc<Staged>, CoreError> {
        let staged = self.staged_as(token)?;
        *staged.used.lock().expect("backup lock poisoned") = Instant::now();
        Ok(staged)
    }

    fn staged_as(&self, token: &str) -> Result<Arc<Staged>, CoreError> {
        self.backups_state()
            .staged
            .lock()
            .expect("backup lock poisoned")
            .clone()
            .filter(|s| s.token == token)
            .ok_or_else(not_open)
    }

    fn restoring(&self) -> bool {
        let now = self
            .backups_state()
            .now
            .lock()
            .expect("backup lock poisoned");
        now.restore.as_ref().is_some_and(|r| r.running)
    }

    /// Where each space of a backup goes.
    fn going(&self, staged: &Staged, map: &Map, settings: bool) -> Vec<Going> {
        let mut unfinished: Vec<PathBuf> = unfinished::folder(&self.settings().unfinished)
            .into_iter()
            .collect();
        if settings && let Some(s) = &staged.settings {
            unfinished
                .extend(unfinished::folder(&s.unfinished).map(|f| here(&f.to_string_lossy(), map)));
        }
        staged
            .spaces
            .iter()
            .map(|s| {
                let mut space = s.clone();
                space.settings = space_settings_here(&s.settings, map);
                let live = self.space_by_slug(&s.slug);
                // Which network interfaces it uses is decided here. One that has yet to be
                // created brings its own: while they aren't there, it sends nothing.
                if let Some(l) = &live {
                    space.settings.networks.clone_from(&l.settings.networks);
                }
                let own = match &live {
                    Some(l) if !settings => &l.settings,
                    _ => &space.settings,
                };
                let target = Target {
                    space: live.as_ref().map_or(-s.id, |l| l.id),
                    slug: s.slug.clone(),
                    roots: own.storage_roots.clone(),
                    unfinished: unfinished.clone(),
                };
                let target = match spaces::validate(own) {
                    Ok(()) => Ok(target),
                    Err(e) => Err(text!(
                        "space {space} can't be restored: {why}",
                        space = s.slug,
                        why = e.text()
                    )),
                };
                Going {
                    space,
                    live,
                    target,
                }
            })
            .collect()
    }

    /// The torrents that are here.
    fn keys_here(&self) -> HashSet<Key> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        torrents.keys().chain(pending.keys()).cloned().collect()
    }

    /// What restoring a backup that was read would do.
    pub async fn preview_restore(
        &self,
        req: PreviewRestoreRequest,
    ) -> Result<RestorePreview, CoreError> {
        let staged = self.staged(&req.token)?;
        let map = mappings(req.folders)?;
        let going = self.going(&staged, &map, req.settings);
        let rules = self
            .preview_rules(&staged, &map, &going, req.settings)
            .await?;
        let users = self.backup_sources().and_then(|s| s.users);
        let plugins = self.backup_plugins()?;
        let (live, keys) = (self.settings(), self.keys_here());
        let more = Box::pin(self.preview_more(&staged, &map, &going, req.settings)).await?;
        blocking(move || {
            let mut out = preview(&staged, &map, &going, &live, &keys)?;
            out.more = more;
            out.rules = rules;
            if let Some(users) = users
                && !staged.parts.users.is_empty()
            {
                out.users = users
                    .preview(&staged.parts.users)
                    .map_err(io::Error::other)?;
            }
            out.plugins = staged
                .parts
                .plugins
                .iter()
                .map(|p| RestorePlugin {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    version: p.version.clone(),
                    installed: plugins.as_ref().is_some_and(|here| here.get(&p.id).is_ok()),
                    settings: has_settings(&p.settings)
                        || p.spaces.iter().any(|(_, s)| has_settings(s)),
                    code: p.bundle.is_some(),
                    data: !p.data.is_empty(),
                })
                .collect();
            Ok(out)
        })
        .await
    }

    /// What would become of everything else.
    async fn preview_more(
        &self,
        staged: &Arc<Staged>,
        map: &Map,
        going: &[Going],
        settings: bool,
    ) -> Result<Vec<RestoreMore>, CoreError> {
        let targets: HashMap<SpaceId, Target> = going
            .iter()
            .filter_map(|g| Some((g.space.id, g.target.clone().ok()?)))
            .collect();
        let s = staged.clone();
        let saved =
            blocking(move || s.db.lock().expect("backup lock poisoned").torrent_names()).await?;
        let mut torrents = self.keys_here();
        torrents.extend(saved.into_iter().filter_map(|(key, _)| {
            let target = targets.get(&key.space)?;
            Some(Key::new(target.space, key.id))
        }));
        let users = self.backup_sources().and_then(|s| s.users);
        let mut ids = self.users_here(staged).await?;
        for user in &staged.parts.users {
            if let Some(id) = user["id"].as_str() {
                ids.entry(id.to_owned()).or_insert_with(|| id.to_owned());
            }
        }
        let cx = Cx {
            staged: staged.clone(),
            map: map.clone(),
            ids: IdsHere {
                users: ids,
                spaces: targets.iter().map(|(id, t)| (*id, t.space)).collect(),
            },
            targets,
            torrents,
            settings,
            dry: true,
        };
        let mut all = vec![self.more_downloads(&cx, &HashMap::new(), false).await?];
        all.extend(self.more_services(&cx).await?);
        all.push(self.more_identities(&cx).await?);
        all.extend(self.more_extras(&cx).await?);
        all.push(self.more_watched_files(&cx).await?);
        if let Some(users) = users {
            all.extend(self.more_access(&cx, users.clone()).await?);
            all.extend(self.more_sign_in_log(&cx, users).await?);
        }
        all.push(self.more_trash(&cx).await?);
        let there = all.iter().filter(|t| t.total > 0);
        Ok(there.map(Tally::shown).collect())
    }

    /// The ids here of the backup's users who are here.
    async fn users_here(&self, staged: &Arc<Staged>) -> Result<HashMap<String, String>, CoreError> {
        let Some(users) = self.backup_sources().and_then(|s| s.users) else {
            // Whoever uses a server without sign-in.
            return Ok(HashMap::from([("local".to_owned(), "local".to_owned())]));
        };
        let staged = staged.clone();
        let ids = blocking(move || users.ids(&staged.parts.users)).await;
        ids.map_err(|e| CoreError::Io(io::Error::other(text!("the users"; e))))
    }

    /// What would become of its rules. `settings`: spaces get theirs from the backup first, so
    /// what they allow isn't known yet.
    async fn preview_rules(
        &self,
        staged: &Staged,
        map: &Map,
        going: &[Going],
        settings: bool,
    ) -> Result<Vec<RestoreRule>, CoreError> {
        let here = self.rule_ids().await?;
        let mut out = Vec::with_capacity(staged.parts.rules.len());
        for rule in &staged.parts.rules {
            let place = going.iter().find(|g| g.space.id == rule.space);
            let is_here = here.contains(&rule.id);
            let problem = match rule_here(rule, map) {
                _ if is_here => None,
                Err(why) => Some(why),
                Ok(mut spec) => match place {
                    None => Some(text!("its space isn't in the backup")),
                    Some(Going {
                        target: Err(why), ..
                    }) => Some(why.clone()),
                    Some(Going {
                        live: Some(space), ..
                    }) if !settings => self
                        .check_saved_rule(space.id, &mut spec)
                        .await
                        .err()
                        .map(|e| why(&e)),
                    Some(_) => None,
                },
            };
            out.push(RestoreRule {
                name: rule.name(),
                space: place.map(|g| g.space.slug.clone()).unwrap_or_default(),
                here: is_here,
                problem,
            });
        }
        Ok(out)
    }

    /// Restore a backup that was read, in the background; [`Self::backups`] says how far it is.
    pub fn restore_backup(&self, req: RestoreRequest) -> Result<(), CoreError> {
        let staged = self.staged(&req.token)?;
        if !(req.settings || req.plugin_settings || req.sign_in_log || needs_spaces(&req)) {
            return Err(CoreError::InvalidRequest(text!("nothing to restore")));
        }
        if (req.users || req.access || req.sign_in_log)
            && self.backup_sources().is_none_or(|s| s.users.is_none())
        {
            return Err(CoreError::InvalidRequest(text!(
                "nobody signs in to this server, so it has no users"
            )));
        }
        if (req.plugins || req.plugin_settings) && self.backup_plugins()?.is_none() {
            return Err(CoreError::InvalidRequest(text!(
                "plugins are turned off on this server"
            )));
        }
        let map = mappings(req.folders.clone())?;
        {
            let mut now = self
                .backups_state()
                .now
                .lock()
                .expect("backup lock poisoned");
            if now.restore.as_ref().is_some_and(|r| r.running) {
                return Err(CoreError::Busy(text!("a backup is already being restored")));
            }
            now.restore = Some(RestoreStatus {
                running: true,
                ..RestoreStatus::default()
            });
        }
        let core = self.clone();
        tokio::spawn(async move {
            let run = {
                let core = core.clone();
                tokio::spawn(async move { Box::pin(core.run_restore(&staged, &map, &req)).await })
            };
            let error = match run.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e.text()),
                Err(_) => Some(text!("something went wrong; the server's log says more")),
            };
            match &error {
                None => {
                    tracing::info!("backup restored");
                    core.set_staged(None);
                }
                Some(e) => tracing::error!(error = %e, "restoring a backup stopped"),
            }
            core.restore_status(|r| {
                r.running = false;
                r.error = error;
            });
        });
        Ok(())
    }

    fn restore_status(&self, f: impl FnOnce(&mut RestoreStatus)) {
        let mut now = self
            .backups_state()
            .now
            .lock()
            .expect("backup lock poisoned");
        f(now.restore.get_or_insert_default());
    }

    async fn run_restore(
        &self,
        staged: &Arc<Staged>,
        map: &Map,
        req: &RestoreRequest,
    ) -> Result<(), CoreError> {
        // Spaces first: the rest names them.
        let mut created = false;
        for g in self.going(staged, map, req.settings) {
            let Space {
                slug,
                name,
                description,
                settings,
                ..
            } = g.space;
            match g.live {
                Some(l) if req.settings => {
                    let req = UpdateSpaceRequest {
                        name,
                        description,
                        settings,
                    };
                    self.update_space(l.id, req).await?;
                }
                None if needs_spaces(req) && g.target.is_ok() => {
                    let req = CreateSpaceRequest {
                        slug,
                        name,
                        description,
                        settings,
                    };
                    self.create_space(req).await?;
                    created = true;
                }
                _ => {}
            }
        }
        let plugins = self.backup_plugins()?;
        if created && let Some(plugins) = &plugins {
            // Space-aware plugins get an instance in it.
            plugins.spaces_changed().await;
        }
        let ids: HashMap<SpaceId, SpaceId> = self
            .going(staged, map, req.settings)
            .into_iter()
            .filter_map(|g| Some((g.space.id, g.live?.id)))
            .collect();
        let mut cx = Cx {
            staged: staged.clone(),
            map: map.clone(),
            ids: IdsHere {
                users: HashMap::new(),
                spaces: ids.clone(),
            },
            targets: HashMap::new(),
            torrents: HashSet::new(),
            settings: req.settings,
            dry: false,
        };
        // The settings may turn on what uses these.
        if req.settings || req.extras {
            let files = self.more_watched_files(&cx).await?;
            self.restored(files);
        }
        if req.services {
            let identities = self.more_identities(&cx).await?;
            self.restored(identities);
        }
        if req.settings {
            if let Some(s) = staged.settings_here(map, &self.settings(), &ids) {
                self.set_settings(s).await?;
            }
            self.more_speeds(&cx).await?;
            self.restore_status(|r| r.settings_restored = true);
        }
        // The queue goes on after what is here, in the backup's order.
        let first: HashMap<SpaceId, u32> = ids
            .values()
            .map(|space| (*space, self.next_queue_position(*space)))
            .collect();
        if req.torrents {
            self.restore_torrents(staged, map, &first, req.paused)
                .await?;
        }
        if req.rules {
            self.restore_rules(staged, map, &ids).await?;
        }
        if req.users
            && let Some(users) = self.backup_sources().and_then(|s| s.users)
        {
            let (staged, ids, core) = (staged.clone(), ids.clone(), self.clone());
            blocking(move || {
                for user in &staged.parts.users {
                    match users.add(user, &ids) {
                        Ok(added) => core.restore_status(|r| r.users_added += u32::from(added)),
                        Err(why) => {
                            let name = user["name"].as_str().unwrap_or("?").to_owned();
                            core.restore_problem(name, why);
                        }
                    }
                }
            })
            .await;
        }
        // After users and torrents, which it is about.
        cx.ids.users = self.users_here(staged).await?;
        cx.torrents = self.keys_here();
        cx.targets = self
            .going(staged, map, false)
            .into_iter()
            .filter(|g| g.live.is_some())
            .filter_map(|g| Some((g.space.id, g.target.ok()?)))
            .collect();
        Box::pin(self.restore_more(&cx, req, &first)).await?;
        if let Some(plugins) = plugins.filter(|_| req.plugins || req.plugin_settings) {
            self.restore_plugins(&cx, req, &*plugins).await;
        }
        Ok(())
    }

    async fn restore_more(
        &self,
        cx: &Cx,
        req: &RestoreRequest,
        first: &HashMap<SpaceId, u32>,
    ) -> Result<(), CoreError> {
        if req.downloads {
            let t = self.more_downloads(cx, first, req.paused).await?;
            self.restored(t);
        }
        if req.services {
            for t in self.more_services(cx).await? {
                self.restored(t);
            }
        }
        if req.extras {
            for t in self.more_extras(cx).await? {
                self.restored(t);
            }
        }
        if let Some(users) = self.backup_sources().and_then(|s| s.users) {
            if req.access {
                for t in self.more_access(cx, users.clone()).await? {
                    self.restored(t);
                }
            }
            if req.sign_in_log {
                for t in self.more_sign_in_log(cx, users).await? {
                    self.restored(t);
                }
            }
        }
        if req.trash {
            let t = self.more_trash(cx).await?;
            self.restored(t);
        }
        Ok(())
    }

    /// Say how many things of a kind were restored.
    fn restored(&self, t: Tally) {
        for p in t.problems {
            self.restore_problem(p.name, p.reason);
        }
        if t.total > 0 {
            let (kind, added) = (t.kind, t.added);
            self.restore_status(|r| r.more.push(Restored { kind, added }));
        }
    }

    /// Install the plugins that aren't here, and give plugins back their settings and data, as
    /// far as that was asked for. A new one waits for approval.
    async fn restore_plugins(&self, cx: &Cx, req: &RestoreRequest, plugins: &dyn PluginService) {
        for p in &cx.staged.parts.plugins {
            let problem = |e: PluginError| self.restore_problem(p.name.clone(), Text::from(e));
            let mut new = false;
            if plugins.get(&p.id).is_err() {
                let Some(bundle) = p.bundle.clone().filter(|_| req.plugins) else {
                    continue;
                };
                if bundle.manifest.id != p.id {
                    problem(PluginError::InvalidRequest(text!(
                        "its code in the backup is another plugin's"
                    )));
                    continue;
                }
                if let Err(e) = plugins.install(bundle).await {
                    problem(e);
                    continue;
                }
                new = true;
                self.restore_status(|r| r.plugins_installed += 1);
            }
            let (mut restored, mut failed) = (false, false);
            if new || req.plugin_settings {
                let own = std::iter::once((DEFAULT_SPACE, &p.settings));
                let others = p
                    .spaces
                    .iter()
                    .filter_map(|(space, s)| Some((*cx.ids.spaces.get(space)?, s)));
                for (space, settings) in own.chain(others) {
                    if !has_settings(settings) {
                        continue;
                    }
                    let set = plugins.set_settings(p.id.clone(), space, settings.clone());
                    match set.await {
                        Ok(_) => restored = true,
                        Err(e) => {
                            failed = true;
                            problem(e);
                        }
                    }
                }
            }
            for data in p.data.iter().filter(|_| req.plugins) {
                let space = match data.space {
                    DEFAULT_SPACE => DEFAULT_SPACE,
                    other => match cx.ids.spaces.get(&other) {
                        Some(here) => *here,
                        None => continue,
                    },
                };
                let data = PluginData {
                    space,
                    ..data.clone()
                };
                match plugins.restore_data(p.id.clone(), data).await {
                    Ok(given) => restored |= given,
                    Err(e) => {
                        failed = true;
                        problem(e);
                    }
                }
            }
            self.restore_status(|r| r.plugins_restored += u32::from(restored && !failed));
        }
    }

    fn restore_problem(&self, name: String, reason: Text) {
        self.restore_status(|r| {
            if r.problems.len() < MAX_SKIPPED {
                r.problems.push(RestoreSkip { name, reason });
            }
        });
    }

    async fn restore_rules(
        &self,
        staged: &Staged,
        map: &Map,
        ids: &HashMap<SpaceId, SpaceId>,
    ) -> Result<(), CoreError> {
        let mut here = self.rule_ids().await?;
        let torrents = self.keys_here();
        for rule in &staged.parts.rules {
            if !here.insert(rule.id.clone()) {
                continue;
            }
            let added = match (rule_here(rule, map), ids.get(&rule.space)) {
                (Ok(spec), Some(space)) => {
                    let there = |t: &str| torrents.contains(&Key::new(*space, t));
                    let past = (rule.items(there), rule.cleanups(there));
                    self.add_saved_rule(*space, rule.id.clone(), spec, rule.created_at, past)
                        .await
                        .map_err(|e| why(&e))
                }
                (Err(why), _) => Err(why),
                (_, None) => Err(text!("its space isn't here")),
            };
            match added {
                Ok(()) => self.restore_status(|r| r.rules_added += 1),
                Err(why) => self.restore_problem(rule.name(), why),
            }
        }
        Ok(())
    }

    async fn restore_torrents(
        &self,
        staged: &Arc<Staged>,
        map: &Map,
        first: &HashMap<SpaceId, u32>,
        paused: bool,
    ) -> Result<(), CoreError> {
        let targets: HashMap<SpaceId, Result<Target, Text>> = self
            .going(staged, map, false)
            .into_iter()
            .map(|g| (g.space.id, g.target))
            .collect();
        let here = self.keys_here();
        let s = staged.clone();
        let names =
            blocking(move || s.db.lock().expect("backup lock poisoned").torrent_names()).await?;
        let mut todo = Vec::new();
        for (key, name) in names {
            match targets.get(&key.space) {
                Some(Ok(t)) if here.contains(&Key::new(t.space, key.id.as_str())) => {}
                Some(Ok(t)) => todo.push((key, name, t.clone())),
                Some(Err(why)) => {
                    let why = why.clone();
                    self.restore_status(|r| skip(&mut r.skipped, &mut r.skipped_total, name, why));
                }
                None => {}
            }
        }
        self.restore_status(|r| r.total = u32::try_from(todo.len()).unwrap_or(u32::MAX));
        let mut held_dirs = HashMap::new();
        let mut held = Vec::new();
        let map = Arc::new(map.clone());
        let mut todo = todo.into_iter().peekable();
        while todo.peek().is_some() {
            if self.stopping() {
                return Err(CoreError::Busy(text!("the server is stopping")));
            }
            let batch: Vec<_> = todo.by_ref().take(BATCH).collect();
            let (s, map, data) = (
                staged.clone(),
                map.clone(),
                self.inner.config.data_dir.clone(),
            );
            let mut dirs = std::mem::take(&mut held_dirs);
            let planned;
            (planned, held_dirs) = blocking(move || {
                let mut out = Vec::with_capacity(batch.len());
                for (key, name, target) in batch {
                    let mut p = match s.plan(&key, &target, &map) {
                        Ok(Some(p)) => p,
                        Ok(None) => continue,
                        Err(e) => Err(Text::raw(e)),
                    };
                    if let Ok(p) = &mut p {
                        p.hold_in(&data, &mut dirs);
                        p.row.paused |= paused;
                    }
                    out.push((name, p));
                }
                (out, dirs)
            })
            .await;
            self.add_planned(planned, first, &mut held).await?;
        }
        self.apply_queue().await;
        self.refresh();
        if !held.is_empty() {
            let core = self.clone();
            tokio::spawn(async move { core.recheck_restored(held).await });
        }
        Ok(())
    }

    /// Add torrents as planned. Those that another client may run go to `held`: they are
    /// started once it was asked, as after a restart.
    async fn add_planned(
        &self,
        planned: Vec<(String, Result<Planned, Text>)>,
        first: &HashMap<SpaceId, u32>,
        held: &mut Vec<ImportedRow>,
    ) -> Result<(), CoreError> {
        let left_out = |name: String, why: Text| {
            self.restore_status(|r| {
                skip(&mut r.skipped, &mut r.skipped_total, name, why);
                r.done += 1;
            });
        };
        let mut ready = Vec::new();
        for (name, p) in planned {
            match p {
                Ok(mut p) => {
                    let after = first.get(&p.row.space).copied().unwrap_or(0);
                    p.row.queue_position = p.row.queue_position.saturating_add(after);
                    ready.push((name, p));
                }
                Err(why) => left_out(name, why),
            }
        }
        let rows: Vec<_> = ready
            .iter()
            .map(|(_, p)| {
                let new = NewImport {
                    row: p.row.clone(),
                    seed: p.extras.seed,
                    files: p.files.clone(),
                    imported: p.extras.imported.clone(),
                    certificate: p.extras.certificate.clone(),
                };
                let more = (
                    p.extras.forced,
                    p.extras.superseded.clone(),
                    p.extras.unpacks.clone(),
                );
                (new, more)
            })
            .collect();
        let written = self
            .db(move |db| {
                let (new, more): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
                let written = db.insert_imported(&new)?;
                for ((n, (forced, superseded, unpacks)), w) in new.iter().zip(more).zip(&written) {
                    if w.is_err() {
                        continue;
                    }
                    let key = Key::new(n.row.space, n.row.id.as_str());
                    if forced {
                        db.set_forced(&key, true)?;
                    }
                    if let Some((by, update)) = superseded {
                        db.set_superseded(&key, &by, update)?;
                    }
                    db.save_unpacks(&key, &unpacks)?;
                }
                Ok(written)
            })
            .await?;
        for ((name, p), written) in ready.into_iter().zip(written) {
            if let Err(e) = written {
                left_out(name, Text::raw(e));
                continue;
            }
            let (without_files, without_passkey) = (p.without_files, p.without_passkey);
            let key = Key::new(p.row.space, p.row.id.clone());
            match self.start_planned(p, held).await {
                Ok(()) => self.restore_status(|r| {
                    r.added += 1;
                    r.without_files += u32::from(without_files);
                    r.without_passkeys += u32::from(without_passkey);
                    r.done += 1;
                }),
                Err(e) => {
                    self.db(move |db| db.remove_torrent(&key)).await?;
                    left_out(name, Text::of(&e));
                }
            }
        }
        self.refresh();
        Ok(())
    }

    async fn start_planned(
        &self,
        p: Planned,
        held: &mut Vec<ImportedRow>,
    ) -> Result<(), CoreError> {
        let Planned {
            mut row,
            torrent,
            files,
            extras,
            check_missing,
            have,
            ..
        } = p;
        let key = Key::new(row.space, row.id.clone());
        if let Some(i) = &extras.imported
            && !row.paused
            && i.taken_over_at.is_some()
            && i.released_at.is_none()
        {
            row.paused = true;
            held.push(i.clone());
        }
        self.inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .insert(key.clone(), extras.seed);
        let Some(torrent) = torrent else {
            let imported_at = extras.imported.map(|i| i.imported_at);
            self.restore_pending(row, imported_at, files, extras.forced);
            return Ok(());
        };
        let mut spawn = self.spawn_of(row, torrent, files);
        spawn.have = have;
        spawn.check_missing = check_missing;
        self.spawn_entry(spawn).await?;
        self.know_unpacks(&key, &extras.unpacks);
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        if let Some(e) = torrents.get_mut(&key) {
            e.forced = extras.forced;
            if let Some(i) = &extras.imported {
                e.set_imported(i);
            }
            if let Some((by, update)) = extras.superseded {
                e.superseded = if update {
                    Link::Update(by)
                } else {
                    Link::Pack(by)
                };
            }
        }
        Ok(())
    }
}

impl Planned {
    /// Decide where its held files go. Those it had count only if that is where they are.
    fn hold_in(&mut self, data_dir: &Path, dirs: &mut HashMap<PathBuf, PathBuf>) {
        let save = PathBuf::from(&self.row.save_path);
        let dir = dirs.entry(save.clone()).or_insert_with(|| {
            // Finding out makes the folder; one that isn't there may be a drive that isn't.
            if save.is_dir() {
                held_dir_for(data_dir, &save)
            } else {
                save.join(".apitorrent-held")
            }
        });
        let own = dir.join(&self.row.id);
        let had = self.row.held_path.take();
        let there = had.is_some_and(|h| Path::new(&h) == own) && own.is_dir();
        if !there && let Some(p) = &mut self.row.placements {
            // 1 is held, and 2 the part store.
            for p in p.iter_mut().filter(|p| **p == 1) {
                *p = 2;
            }
        }
        self.row.held_path = Some(own.to_string_lossy().into_owned());
    }
}

/// A backup's rule for this server. `Err` says why it can't be one.
fn rule_here(rule: &SavedRule, map: &Map) -> Result<RuleSpec, Text> {
    if !rule.valid_id() {
        return Err(text!("apitorrent didn't write it"));
    }
    let mut spec: RuleSpec = serde_json::from_value(rule.spec.clone())
        .map_err(|e| text!("this version can't read it"; e))?;
    if let Some(p) = &mut spec.save_path {
        *p = here_string(p, map);
    }
    Ok(spec)
}

/// Whether what is asked for goes in spaces, so that those that aren't here are made.
fn needs_spaces(req: &RestoreRequest) -> bool {
    req.torrents
        || req.rules
        || req.users
        || req.plugins
        || req.downloads
        || req.services
        || req.extras
        || req.access
        || req.trash
}

fn has_settings(v: &serde_json::Value) -> bool {
    v.as_object().is_some_and(|o| !o.is_empty())
}

/// The network interfaces a space's torrents are kept to; none if they may use any.
fn interfaces<'a>(space: &'a SpaceSettings, server: Option<&'a Settings>) -> Vec<&'a str> {
    space
        .networks
        .as_ref()
        .and_then(|n| n.own.as_ref())
        .or_else(|| server?.networks.as_ref())
        .into_iter()
        .flat_map(|n| &n.interfaces)
        .map(|c| c.interface.as_str())
        .collect()
}

/// The network interfaces that the backup keeps torrents to, where those that would be added
/// may use any here.
fn unbound(
    staged: &Staged,
    going: &[Going],
    live: &Settings,
    to_add: &HashMap<SpaceId, u32>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in going.iter().filter(|g| to_add.contains_key(&g.space.id)) {
        let here = g.live.as_ref().map_or(&g.space.settings, |l| &l.settings);
        if !interfaces(here, Some(live)).is_empty() {
            continue;
        }
        let Some(then) = staged.spaces.iter().find(|s| s.id == g.space.id) else {
            continue;
        };
        for i in interfaces(&then.settings, staged.settings.as_ref()) {
            if !out.iter().any(|o| o == i) {
                out.push(i.to_owned());
            }
        }
    }
    out
}

fn preview(
    staged: &Staged,
    map: &Map,
    going: &[Going],
    live: &Settings,
    present: &HashSet<Key>,
) -> rusqlite::Result<RestorePreview> {
    let mut out = RestorePreview {
        token: staged.token.clone(),
        created_at: staged.manifest.created_at,
        version: staged.manifest.version.clone(),
        torrents: 0,
        to_add: 0,
        here: 0,
        skipped: Vec::new(),
        skipped_total: 0,
        without_files: 0,
        spaces: Vec::new(),
        folders: Vec::new(),
        settings: Vec::new(),
        networks: Vec::new(),
        without_secrets: !staged.manifest.secrets,
        without_passkeys: 0,
        rules: Vec::new(),
        users: Vec::<RestoreUser>::new(),
        plugins: Vec::new(),
        more: Vec::new(),
    };
    let ids: HashMap<SpaceId, SpaceId> = going
        .iter()
        .map(|g| (g.space.id, g.live.as_ref().map_or(-g.space.id, |l| l.id)))
        .collect();
    if let Some(s) = staged.settings_here(map, live, &ids) {
        out.settings = differing(&s, live);
    }
    let by_id: HashMap<SpaceId, &Going> = going.iter().map(|g| (g.space.id, g)).collect();
    let mut to_add: HashMap<SpaceId, u32> = HashMap::new();
    let mut folders: BTreeMap<String, u32> = BTreeMap::new();
    let names = staged
        .db
        .lock()
        .expect("backup lock poisoned")
        .torrent_names()?;
    for (key, name) in names {
        let Some(g) = by_id.get(&key.space) else {
            continue;
        };
        out.torrents += 1;
        let planned = match &g.target {
            Err(why) => Err(why.clone()),
            Ok(t) if present.contains(&Key::new(t.space, key.id.as_str())) => {
                out.here += 1;
                continue;
            }
            Ok(t) => match staged.plan(&key, t, map)? {
                Some(p) => p,
                None => continue,
            },
        };
        let folder = staged
            .db
            .lock()
            .expect("backup lock poisoned")
            .save_path(&key)?;
        *folders.entry(folder).or_default() += 1;
        match planned {
            Ok(p) => {
                out.to_add += 1;
                out.without_files += u32::from(p.without_files);
                out.without_passkeys += u32::from(p.without_passkey);
                *to_add.entry(key.space).or_default() += 1;
            }
            Err(why) => skip(&mut out.skipped, &mut out.skipped_total, name, why),
        }
    }
    out.networks = unbound(staged, going, live, &to_add);
    out.spaces = going
        .iter()
        .map(|g| RestoreSpace {
            slug: g.space.slug.clone(),
            name: g.space.name.clone(),
            exists: g.live.is_some(),
            differs: g.live.as_ref().is_some_and(|l| {
                (&l.name, &l.description, &l.settings)
                    != (&g.space.name, &g.space.description, &g.space.settings)
            }),
            to_add: to_add.get(&g.space.id).copied().unwrap_or(0),
        })
        .collect();
    out.folders = group(folders)
        .into_iter()
        .map(|(from, torrents)| {
            let to = here(&from, map);
            RestoreFolder {
                exists: to.is_absolute() && to.is_dir(),
                to: to.to_string_lossy().into_owned(),
                from,
                torrents,
            }
        })
        .collect();
    Ok(out)
}

/// Join folders into the ones they are in, until there are few enough to look at. They may be
/// another system's, so they are taken as text.
fn group(folders: BTreeMap<String, u32>) -> Vec<(String, u32)> {
    fn parent(p: &str) -> Option<&str> {
        let p = p.trim_end_matches(['/', '\\']);
        let up = &p[..p.rfind(['/', '\\'])?];
        // Not a whole drive, and not the root.
        (!up.is_empty() && !up.ends_with(':') && up != "\\").then_some(up)
    }
    fn depth(p: &str) -> usize {
        p.matches(['/', '\\']).count()
    }
    fn joined(folders: impl IntoIterator<Item = (String, u32)>) -> BTreeMap<String, u32> {
        let mut all: BTreeMap<String, u32> = BTreeMap::new();
        for (f, n) in folders {
            *all.entry(f).or_default() += n;
        }
        let keys: HashSet<String> = all.keys().cloned().collect();
        let mut out: BTreeMap<String, u32> = BTreeMap::new();
        for (f, n) in all {
            // The outermost of them that it is in.
            let mut top = f.as_str();
            let mut up = parent(&f);
            while let Some(p) = up {
                if keys.contains(p) {
                    top = p;
                }
                up = parent(p);
            }
            *out.entry(top.to_owned()).or_default() += n;
        }
        out
    }
    let mut now = joined(folders);
    while now.len() > MAX_FOLDERS {
        let Some(deepest) = now
            .keys()
            .filter(|f| parent(f).is_some())
            .map(|f| depth(f))
            .max()
        else {
            break;
        };
        now = joined(now.into_iter().map(|(f, n)| {
            let up = parent(&f).filter(|_| depth(&f) == deepest);
            (up.map_or_else(|| f.clone(), str::to_owned), n)
        }));
    }
    now.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_joined_until_there_are_few() {
        let of = |list: &[(&str, u32)]| -> BTreeMap<String, u32> {
            list.iter().map(|(p, n)| ((*p).to_owned(), *n)).collect()
        };
        assert_eq!(
            group(of(&[("/srv/tv", 2), ("/srv/tv/show", 1), ("/srv/tvs", 1)])),
            [("/srv/tv".to_owned(), 3), ("/srv/tvs".to_owned(), 1)]
        );
        let many = (0..40).map(|i| (format!("D:\\media\\films\\{i}"), 1));
        assert_eq!(
            group(many.chain([("E:\\x".to_owned(), 5)]).collect()),
            [("D:\\media\\films".to_owned(), 40), ("E:\\x".to_owned(), 5)]
        );
        // Drives and the root are never joined into nothing.
        let tops = (0..40).map(|i| (format!("/disk{i}"), 1));
        assert_eq!(group(tops.collect()).len(), 40);
    }

    #[test]
    fn mappings_need_full_paths() {
        let one = |from: &str, to: &str| {
            mappings(vec![FolderMapping {
                from: from.into(),
                to: to.into(),
            }])
        };
        let abs = if cfg!(windows) { "C:\\new" } else { "/new" };
        assert_eq!(
            one("/old", abs).unwrap(),
            [("/old".to_owned(), abs.to_owned())]
        );
        assert!(one("/old", " ").unwrap().is_empty());
        let why = |to: &str| one("/old", to).unwrap_err().to_string();
        assert!(why("new").contains("isn't a full path"));
        assert!(why(&format!("{abs}/../x")).contains("contains \"..\""));
    }

    #[test]
    fn a_file_that_is_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let read = |bytes: &[u8]| {
            let path = dir.path().join("x");
            std::fs::write(&path, bytes).unwrap();
            let e = Staged::read(File::open(path).unwrap(), dir.path()).unwrap_err();
            e.to_string()
        };
        assert!(read(b"").contains("isn't an apitorrent backup"));
        assert!(read(b"PK\x03\x04 nonsense").contains("isn't an apitorrent backup"));
        let zip = |manifest: &str, database: &[u8]| {
            use std::io::Write as _;
            let mut z = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            let o = zip::write::SimpleFileOptions::default();
            z.start_file(MANIFEST, o).unwrap();
            z.write_all(manifest.as_bytes()).unwrap();
            z.start_file(DATABASE, o).unwrap();
            z.write_all(database).unwrap();
            z.finish().unwrap().into_inner()
        };
        let about = |format: u32, schema: usize, bytes: u64| {
            serde_json::to_string(&Manifest {
                format,
                version: "9.9.9".into(),
                schema,
                created_at: 0,
                torrents: 0,
                database_bytes: bytes,
                secrets: true,
            })
            .unwrap()
        };
        assert!(read(&zip("{}", b"")).contains("the backup info is damaged"));
        assert!(
            read(&zip(&about(FORMAT + 1, 1, 0), b""))
                .contains("it was made by apitorrent 9.9.9, and this server runs")
        );
        assert!(
            read(&zip(&about(FORMAT, SCHEMA + 1, 0), b"")).contains("Update this server first")
        );
        assert!(read(&zip(&about(FORMAT, 1, 5), b"four")).contains("is incomplete"));
        // More than it says: a file that unpacks to far more than anyone expects.
        assert!(read(&zip(&about(FORMAT, 1, 5), &[0; 5000])).contains("is incomplete"));
        assert!(
            read(&zip(&about(FORMAT, 1, u64::MAX), b"")).contains("larger than the file allows")
        );
        assert!(read(&zip(&about(FORMAT, 1, 9), b"no sqlite")).contains("can't be read"));
        // Nothing stays behind.
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }
}
