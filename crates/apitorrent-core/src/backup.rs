//! Backups: one file that brings a server's torrents, spaces, and settings back.
//!
//! - A backup is a zip with a [`Manifest`] and a copy of the database, taken while the server
//!   runs. Beside it are automation rules, channels, users with everything that lets them in, and
//!   plugins ([`parts`]). It has all there is, so that a new server can take the place of a lost
//!   one, but for: files; TLS keys and the SSH keys for moves, which are the machine's; what is
//!   under way (moves and imports); and what is found out again (scans, blocklists, releases
//!   seen). The lists of what is in the trash and of sign-ins are in it if that is asked for.
//!   `db::backup` says so for each table.
//! - So it holds secrets: tracker passkeys are part of `.torrent` files, the proxy's password
//!   is a setting, users have password hashes, and the certificates of SSL torrents come with
//!   their private keys. So its file is readable by the server's user only, and by server admins
//!   over the API. It can be encrypted ([`crypt`]), or made without them ([`secrets`]).
//! - Only files with a name this module gives ([`Name`]) are listed, sent, or deleted.
//! - [`restore`] reads one back.

use apitorrent_text::{Text, text};
use std::fs::File;
use std::io::{self, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use age::secrecy::SecretString;
use apitorrent_types::backup::{
    BackupFile, BackupSettings, Backups, MAX_EVERY_DAYS, MAX_KEEP, MakeBackupRequest, RestoreStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::{Core, CoreError, SETTINGS_KEY, db, now_ms};

mod crypt;
mod more;
mod parts;
mod plan;
pub mod restore;
pub(crate) mod secrets;

pub(crate) use more::Tally;
pub use parts::{BackupSources, BackupUsers, IdsHere};
use parts::{Parts, SavedRule};
use secrets::Stripper;

/// How often it looks whether an automatic backup is due.
const LOOK_EVERY: Duration = Duration::from_mins(10);
/// How long it waits after an automatic one failed.
const RETRY_AFTER: Duration = Duration::from_hours(1);
/// How long a backup stays open for restoring after it was read or looked at.
const READ_FOR: Duration = Duration::from_hours(2);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The version of the file's layout. The database in it has its own.
/// 2 has more than the database, and may lack secrets.
const FORMAT: u32 = 2;
const MANIFEST: &str = "manifest.json";
const DATABASE: &str = "apitorrent.db";
/// Where backups are put together and read, in the data directory. Emptied at every start.
const WORK: &str = "backup-work";

/// What a backup says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: u32,
    /// The apitorrent that made it.
    version: String,
    schema: usize,
    /// Unix milliseconds.
    created_at: i64,
    torrents: u32,
    database_bytes: u64,
    /// Passwords and passkeys are in it.
    #[serde(default = "yes")]
    secrets: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Default)]
pub(crate) struct BackupState {
    /// Held while one is being made.
    making: tokio::sync::Mutex<()>,
    now: Mutex<Now>,
    /// The backup that was read last, for restoring.
    staged: Mutex<Option<Arc<restore::Staged>>>,
    /// The one that was opened last, while it waits for its passphrase.
    locked: Mutex<Option<Arc<restore::Locked>>>,
    /// Held while a passphrase is tried: that takes a lot of memory.
    trying: tokio::sync::Mutex<()>,
    /// Unset until the server runs. No automatic backup is made before, as it would lack users.
    sources: std::sync::RwLock<Option<BackupSources>>,
    /// Looks at the schedule again.
    wake: tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct Now {
    making: bool,
    error: Option<Text>,
    restore: Option<RestoreStatus>,
}

/// Reject settings that can't be used.
pub(crate) fn validate(s: &BackupSettings) -> Result<(), Text> {
    if s.every_days > MAX_EVERY_DAYS {
        return Err(text!(
            "automatic backups can be at most {most} days apart; 0 turns them off",
            most = MAX_EVERY_DAYS
        ));
    }
    if s.keep == 0 || s.keep > MAX_KEEP {
        return Err(text!(
            "keep between 1 and {most} automatic backups",
            most = MAX_KEEP
        ));
    }
    let folder = s.folder.trim();
    let path = Path::new(folder);
    let usable = path.is_absolute() && crate::spaces::plain(path) && !crate::trash::inside(path);
    if !folder.is_empty() && !usable {
        return Err(text!(
            "the backup folder must be a full path without `..`, and not in the trash: \"{folder}\"",
            folder
        ));
    }
    s.passphrase.as_deref().map_or(Ok(()), crypt::check)
}

/// How a backup is made.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools, reason = "independent choices")]
struct Choice {
    automatic: bool,
    /// Encrypt it with this.
    passphrase: Option<SecretString>,
    without_secrets: bool,
    /// With the list of what is in the trash.
    trash: bool,
    /// Never without secrets.
    sign_in_log: bool,
}

/// A backup's file name: who made it, what kind it is, and when, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Name {
    automatic: bool,
    without_secrets: bool,
    encrypted: bool,
    /// In whole seconds.
    created_at: i64,
}

const BY_HAND: &str = "apitorrent-backup-";
const WITHOUT_SECRETS: &str = "apitorrent-backup-without-secrets-";
const AUTOMATIC: &str = "apitorrent-auto-backup-";
const WHEN: &str = "%Y%m%dT%H%M%S";

impl Name {
    fn new(automatic: bool, without_secrets: bool, encrypted: bool, created_at: i64) -> Self {
        Self {
            automatic,
            without_secrets,
            encrypted,
            created_at: created_at.div_euclid(1000) * 1000,
        }
    }

    /// `None` for any name but one of ours, exactly.
    fn parse(name: &str) -> Option<Self> {
        let plain = name.strip_suffix(".age");
        let rest = plain.unwrap_or(name).strip_suffix("Z.zip")?;
        let (automatic, without_secrets, when) = if let Some(when) = rest.strip_prefix(AUTOMATIC) {
            (true, false, when)
        } else if let Some(when) = rest.strip_prefix(WITHOUT_SECRETS) {
            (false, true, when)
        } else {
            (false, false, rest.strip_prefix(BY_HAND)?)
        };
        let at = jiff::civil::DateTime::strptime(WHEN, when)
            .ok()?
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .ok()?;
        let at = at.timestamp().as_millisecond();
        let found = Self::new(automatic, without_secrets, plain.is_some(), at);
        (found.to_string() == name).then_some(found)
    }

    fn file(self, bytes: u64) -> BackupFile {
        BackupFile {
            name: self.to_string(),
            created_at: self.created_at,
            bytes,
            automatic: self.automatic,
            encrypted: self.encrypted,
            without_secrets: self.without_secrets,
        }
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = jiff::Timestamp::from_millisecond(self.created_at).unwrap_or_default();
        let what = match (self.automatic, self.without_secrets) {
            (true, _) => AUTOMATIC,
            (false, true) => WITHOUT_SECRETS,
            (false, false) => BY_HAND,
        };
        let ending = if self.encrypted { ".age" } else { "" };
        write!(f, "{what}{}Z.zip{ending}", at.strftime(WHEN))
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("work on a backup panicked")
}

impl Core {
    fn backups_state(&self) -> &BackupState {
        &self.inner.backup
    }

    /// Say where backups get users and plugins. Automatic ones wait for this.
    pub fn set_backup_sources(&self, sources: BackupSources) {
        *self
            .backups_state()
            .sources
            .write()
            .expect("backup lock poisoned") = Some(sources);
        self.backup_settings_changed();
    }

    fn backup_sources(&self) -> Option<BackupSources> {
        self.backups_state()
            .sources
            .read()
            .expect("backup lock poisoned")
            .clone()
    }

    /// The plugins, when they are on.
    fn backup_plugins(
        &self,
    ) -> Result<Option<Arc<dyn apitorrent_plugin_api::PluginService>>, CoreError> {
        self.backup_sources()
            .and_then(|s| s.plugins)
            .map(|p| {
                p.upgrade()
                    .ok_or_else(|| CoreError::Busy(text!("the server is stopping")))
            })
            .transpose()
    }

    /// The folder backups are in.
    pub(crate) fn backup_folder(&self) -> PathBuf {
        let own = self.settings().backup.folder;
        match own.trim() {
            "" => self.inner.config.data_dir.join("backups"),
            own => PathBuf::from(own),
        }
    }

    fn backup_work(&self) -> PathBuf {
        self.inner.config.data_dir.join(WORK)
    }

    /// Delete what a stop left half done. Runs once, before anything else here.
    pub(crate) async fn settle_backups(&self) {
        let work = self.backup_work();
        blocking(move || {
            // A folder of ours, in the data directory. A link there isn't.
            if std::fs::symlink_metadata(&work).is_ok_and(|m| m.is_dir())
                && let Err(e) = std::fs::remove_dir_all(&work)
            {
                tracing::warn!(error = %e, "couldn't delete an unfinished backup");
            }
        })
        .await;
    }

    /// The backups in the folder, and what is under way.
    pub async fn backups(&self) -> Backups {
        let folder = self.backup_folder();
        let own = self.settings().backup.folder.trim().is_empty();
        let f = folder.clone();
        let found = blocking(move || list(&f)).await;
        let now = self
            .backups_state()
            .now
            .lock()
            .expect("backup lock poisoned");
        let (files, unread) = match found {
            Ok(files) => (files, None),
            // The folder comes with the first one.
            Err(e) if e.kind() == io::ErrorKind::NotFound && own => (Vec::new(), None),
            Err(e) => (
                Vec::new(),
                Some(text!("{folder} can't be read", folder = folder.display(); e)),
            ),
        };
        Backups {
            folder: folder.display().to_string(),
            files,
            making: now.making,
            error: now.error.clone().or(unread),
            restore: now.restore.clone(),
        }
    }

    /// Make a backup in the background.
    pub fn start_backup(&self, req: MakeBackupRequest) -> Result<(), CoreError> {
        self.backup_choice(false, &req)?;
        let core = self.clone();
        tokio::spawn(async move { core.make_backup(false, req).await });
        Ok(())
    }

    fn backup_choice(&self, automatic: bool, req: &MakeBackupRequest) -> Result<Choice, CoreError> {
        let given = |p: &Option<String>| p.clone().filter(|p| !p.is_empty());
        let (own, saved) = (given(&req.passphrase), self.settings().backup);
        let encrypt = req.encrypt.unwrap_or(saved.encrypt || own.is_some());
        let passphrase = if encrypt {
            let p = own.or_else(|| given(&saved.passphrase)).ok_or_else(|| {
                CoreError::InvalidRequest(text!(
                    "encrypted backups need a passphrase, and none is saved"
                ))
            })?;
            crypt::check(&p).map_err(CoreError::InvalidRequest)?;
            Some(SecretString::from(p))
        } else {
            None
        };
        Ok(Choice {
            automatic,
            passphrase,
            without_secrets: req.without_secrets,
            trash: req.include_trash.unwrap_or(saved.include_trash),
            sign_in_log: !req.without_secrets
                && req.include_sign_in_log.unwrap_or(saved.include_sign_in_log),
        })
    }

    /// Make a backup now. One at a time.
    pub async fn make_backup(
        &self,
        automatic: bool,
        req: MakeBackupRequest,
    ) -> Result<BackupFile, CoreError> {
        let state = self.backups_state();
        let Ok(_making) = state.making.try_lock() else {
            return Err(CoreError::Busy(text!("a backup is already being made")));
        };
        let set = |making, error| {
            let mut now = state.now.lock().expect("backup lock poisoned");
            (now.making, now.error) = (making, error);
        };
        set(true, None);
        let made = match self.backup_choice(automatic, &req) {
            Ok(choice) => Box::pin(self.write_backup(choice)).await,
            Err(e) => Err(e),
        };
        match &made {
            Ok(f) => tracing::info!(name = f.name, bytes = f.bytes, "backup made"),
            Err(e) => tracing::error!(error = %e, "couldn't make a backup"),
        }
        set(
            false,
            made.as_ref()
                .err()
                .map(|e| text!("The last backup failed: {why}", why = why(e))),
        );
        made
    }

    async fn write_backup(&self, choice: Choice) -> Result<BackupFile, CoreError> {
        // What torrents have right now, rather than at the last save.
        self.save_resume(None).await?;
        self.save_seeding().await?;
        let mut without = choice.without_secrets.then(Stripper::default);
        let parts = self
            .backup_parts(without.as_mut(), choice.sign_in_log)
            .await?;
        let (live, work, folder) = (
            self.inner.config.data_dir.join(DATABASE),
            self.backup_work(),
            self.backup_folder(),
        );
        let mut settings = self.settings();
        // Not in the file it opens, and not in one that anyone can open.
        settings.backup.passphrase = None;
        if let Some(without) = &mut without {
            settings = without.settings(&settings);
        }
        let settings = serde_json::to_string(&settings).expect("settings serialize");
        blocking(move || write(&live, &work, &folder, &settings, &parts, without, &choice)).await
    }

    /// What a backup has beside the database.
    async fn backup_parts(
        &self,
        mut without: Option<&mut Stripper>,
        sign_in_log: bool,
    ) -> Result<Parts, CoreError> {
        let rules = self
            .rules_to_save()
            .await?
            .into_iter()
            .map(|rule| SavedRule::new(rule, without.as_deref_mut()))
            .collect();
        let mut channels = self.channels_to_save().await?;
        let (users, access, log) = match self.backup_sources().and_then(|s| s.users) {
            Some(users) if without.is_none() => blocking(move || {
                let log = if sign_in_log {
                    users.export_log()?
                } else {
                    Value::Null
                };
                Ok::<_, Text>((users.export()?, users.export_access()?, log))
            })
            .await
            .map_err(|e| CoreError::Io(io::Error::other(text!("the users: {why}", why = e))))?,
            _ => (Vec::new(), Value::Null, Value::Null),
        };
        let mut plugins = match self.backup_plugins()? {
            Some(plugins) => blocking(move || plugins.backup())
                .await
                .map_err(|e| CoreError::Io(io::Error::other(text!("the plugins"; e))))?,
            None => Vec::new(),
        };
        if let Some(without) = without {
            channels.strip(without);
            // Only a plugin knows what in them is secret.
            for p in &mut plugins {
                p.settings = Value::Null;
                p.spaces.clear();
                p.data.clear();
            }
        }
        Ok(Parts {
            rules,
            users,
            plugins,
            channels,
            access,
            sign_in_log: log,
        })
    }

    /// Open a backup in the folder, for sending it.
    pub async fn open_backup(&self, name: &str) -> Result<File, CoreError> {
        let path = self.backup_path(name)?;
        blocking(move || match regular(&path) {
            Ok(_) => Ok(File::open(&path)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(CoreError::NotFound),
            Err(e) => Err(e.into()),
        })
        .await
    }

    pub async fn delete_backup(&self, name: &str) -> Result<(), CoreError> {
        let path = self.backup_path(name)?;
        blocking(move || match regular(&path) {
            Ok(_) => Ok(std::fs::remove_file(&path)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(CoreError::NotFound),
            Err(e) => Err(e.into()),
        })
        .await
    }

    fn backup_path(&self, name: &str) -> Result<PathBuf, CoreError> {
        let name = Name::parse(name).ok_or(CoreError::NotFound)?;
        Ok(self.backup_folder().join(name.to_string()))
    }

    pub(crate) fn backup_settings_changed(&self) {
        self.backups_state().wake.notify_one();
    }

    /// Make automatic backups when they are due.
    pub(crate) async fn backup_loop(self) {
        let mut tick = tokio::time::interval(LOOK_EVERY);
        let mut failed: Option<Instant> = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = self.backups_state().wake.notified() => failed = None,
                () = self.inner.stop.notified() => return,
            }
            if self.stopping() {
                return;
            }
            self.forget_staged(Some(READ_FOR));
            let ready = self.backup_sources().is_some();
            if !ready || failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
                continue;
            }
            failed = match self.back_up_when_due(now_ms()).await {
                Ok(_) => None,
                // Someone is making one right now.
                Err(CoreError::Busy(_)) => None,
                Err(_) => Some(Instant::now()),
            };
        }
    }

    /// Make an automatic backup if one is due at `now`, then delete the oldest automatic ones
    /// over the number to keep. Says whether it made one.
    #[doc(hidden)]
    pub async fn back_up_when_due(&self, now: i64) -> Result<bool, CoreError> {
        let s = self.settings().backup;
        if s.every_days == 0 {
            return Ok(false);
        }
        let folder = self.backup_folder();
        let f = folder.clone();
        let files = match blocking(move || list(&f)).await {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        // One without passkeys doesn't bring everything back.
        let last = files
            .iter()
            .filter(|f| !f.without_secrets)
            .map(|f| f.created_at)
            .max();
        if last.is_some_and(|at| at.saturating_add(i64::from(s.every_days) * DAY_MS) > now) {
            return Ok(false);
        }
        self.make_backup(true, MakeBackupRequest::default()).await?;
        blocking(move || prune(&folder, s.keep as usize)).await?;
        Ok(true)
    }
}

/// An error for people, without what kind it is.
pub(crate) fn why(e: &CoreError) -> Text {
    match e {
        CoreError::InvalidRequest(why) => why.clone(),
        other => other.text(),
    }
}

/// `path`'s metadata, if it is a file and no link.
fn regular(path: &Path) -> io::Result<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(path)?;
    if m.is_file() {
        Ok(m)
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// The backups in `folder`, newest first.
fn list(folder: &Path) -> io::Result<Vec<BackupFile>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(folder)? {
        let e = e?;
        let name = e.file_name().into_string().ok();
        let Some(name) = name.and_then(|n| Name::parse(&n)) else {
            continue;
        };
        let Ok(m) = regular(&e.path()) else { continue };
        out.push(name.file(m.len()));
    }
    out.sort_by(|a, b| (b.created_at, &b.name).cmp(&(a.created_at, &a.name)));
    Ok(out)
}

/// Delete the oldest automatic backups in `folder` over the `keep` newest.
fn prune(folder: &Path, keep: usize) -> io::Result<()> {
    for f in list(folder)?
        .into_iter()
        .filter(|f| f.automatic)
        .skip(keep.max(1))
    {
        std::fs::remove_file(folder.join(&f.name))?;
        tracing::info!(name = f.name, "deleted an old automatic backup");
    }
    Ok(())
}

/// Write a backup of the database at `live` to `folder`, with `settings`, `parts`, and without
/// secrets if told so. It gets its name once it is whole.
fn write(
    live: &Path,
    work: &Path,
    folder: &Path,
    settings: &str,
    parts: &Parts,
    without: Option<Stripper>,
    choice: &Choice,
) -> Result<BackupFile, CoreError> {
    std::fs::create_dir_all(work)?;
    std::fs::create_dir_all(folder)?;
    let dir = tempfile::tempdir_in(work)?;
    let copied = dir.path().join(DATABASE);
    // Before the copy: what a torrent wrote after this may not be in it.
    let created_at = now_ms();
    let secrets = without.is_none();
    let torrents = db::backup::copy(live, &copied, SETTINGS_KEY, settings, choice.trash, without)?;
    let manifest = Manifest {
        format: FORMAT,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        schema: db::backup::SCHEMA,
        created_at,
        torrents,
        database_bytes: std::fs::metadata(&copied)?.len(),
        secrets,
    };
    // Readable by the server's user only, as `tempfile` makes them.
    let mut out = tempfile::Builder::new()
        .prefix(".apitorrent-backup-")
        .suffix(".tmp")
        .tempfile_in(folder)?;
    // What is to be encrypted never gets to that folder as it is.
    let mut plain = match &choice.passphrase {
        Some(_) => Some(tempfile::tempfile_in(dir.path())?),
        None => None,
    };
    let mut zip = ZipWriter::new(plain.as_mut().unwrap_or(out.as_file_mut()));
    let options = SimpleFileOptions::default()
        .unix_permissions(0o600)
        .large_file(true);
    zip.start_file(MANIFEST, options).map_err(io::Error::from)?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest).expect("a manifest serializes"))?;
    zip.start_file(DATABASE, options).map_err(io::Error::from)?;
    io::copy(&mut File::open(&copied)?, &mut zip)?;
    for (name, json) in parts.files()? {
        zip.start_file(name, options).map_err(io::Error::from)?;
        zip.write_all(&json)?;
    }
    zip.finish().map_err(io::Error::from)?;
    if let (Some(plain), Some(passphrase)) = (&mut plain, &choice.passphrase) {
        plain.rewind()?;
        crypt::encrypt(plain, out.as_file_mut(), passphrase)?;
    }
    out.as_file().sync_all()?;
    let bytes = out.as_file().metadata()?.len();
    let mut name = Name::new(
        choice.automatic,
        choice.without_secrets,
        choice.passphrase.is_some(),
        created_at,
    );
    // Two in one second: the later one is called a second later.
    while regular(&folder.join(name.to_string())).is_ok() {
        name.created_at += 1000;
    }
    out.persist_noclobber(folder.join(name.to_string()))
        .map_err(|e| e.error)?;
    Ok(name.file(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        const AT: i64 = 1_797_754_530_123;
        for (automatic, without, encrypted, name) in [
            (false, false, false, "backup-20261220T081530Z.zip"),
            (false, false, true, "backup-20261220T081530Z.zip.age"),
            (
                false,
                true,
                false,
                "backup-without-secrets-20261220T081530Z.zip",
            ),
            (true, false, false, "auto-backup-20261220T081530Z.zip"),
            (true, false, true, "auto-backup-20261220T081530Z.zip.age"),
        ] {
            let n = Name::new(automatic, without, encrypted, AT);
            assert_eq!(n.to_string(), format!("apitorrent-{name}"));
            assert_eq!(Name::parse(&n.to_string()), Some(n));
        }
        for other in [
            "",
            "Z.zip",
            "apitorrent-backup-.zip",
            "apitorrent-backup-20261220T081530Z.zip.tmp",
            "apitorrent-backup-20261220T081530Z.age",
            "apitorrent-backup-20261220T081530Z.zip.age.age",
            "apitorrent-auto-backup-without-secrets-20261220T081530Z.zip",
            "apitorrent-backup-20261320T081530Z.zip",
            "apitorrent-backup-2026122T081530Z.zip",
            "../apitorrent-backup-20261220T081530Z.zip",
            "apitorrent-backup-../../x20261220T081530Z.zip",
            "Apitorrent-backup-20261220T081530Z.zip",
        ] {
            assert_eq!(Name::parse(other), None, "{other}");
        }
    }

    #[test]
    fn only_old_automatic_backups_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = |n: Name| dir.path().join(n.to_string());
        // Encrypted or not, they are of one kind.
        let day = |automatic, d: i64| Name::new(automatic, false, d % 2 == 0, d * DAY_MS);
        for d in 1..=4 {
            std::fs::write(path(day(true, d)), b"x").unwrap();
        }
        std::fs::write(path(day(false, 1)), b"by hand").unwrap();
        std::fs::write(dir.path().join("apitorrent-auto-backup-old.zip"), b"x").unwrap();
        std::fs::write(dir.path().join("photo.jpg"), b"x").unwrap();
        std::fs::create_dir(path(day(true, 0))).unwrap();

        prune(dir.path(), 2).unwrap();
        let left: Vec<String> = list(dir.path())
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        let want = [day(true, 4), day(true, 3), day(false, 1)].map(|n| n.to_string());
        assert_eq!(left, want);
        assert!(path(day(true, 0)).is_dir());
        assert!(dir.path().join("apitorrent-auto-backup-old.zip").exists());
        assert!(dir.path().join("photo.jpg").exists());
        // Never the last one, whatever the settings say.
        prune(dir.path(), 0).unwrap();
        assert!(path(day(true, 4)).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("precious");
        std::fs::write(&target, b"x").unwrap();
        let link = dir
            .path()
            .join(Name::new(true, false, false, DAY_MS).to_string());
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
        assert!(regular(&link).is_err());
    }
}
