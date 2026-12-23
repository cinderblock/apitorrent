//! Backups: one file that brings a server's torrents, spaces, and settings back.
//!
//! - A backup is a zip with a [`Manifest`] and a copy of the database, taken while the server
//!   runs, that holds only what is listed in `db::backup`. Users, passwords, API tokens, keys,
//!   automation rules, and plugins are in other files, and never in it. It does hold secrets:
//!   tracker passkeys are part of `.torrent` files, the proxy's password is a setting, and the
//!   certificates of SSL torrents come with their private keys. So its file is readable by the server's user only, and by server admins over the API.
//! - Only files with a name this module gives ([`Name`]) are listed, sent, or deleted.
//! - [`restore`] reads one back.

use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apitorrent_types::backup::{
    BackupFile, BackupSettings, Backups, MAX_EVERY_DAYS, MAX_KEEP, RestoreStatus,
};
use serde::{Deserialize, Serialize};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::{Core, CoreError, SETTINGS_KEY, db, now_ms};

mod plan;
pub mod restore;

/// How often it looks whether an automatic backup is due.
const LOOK_EVERY: Duration = Duration::from_mins(10);
/// How long it waits after an automatic one failed.
const RETRY_AFTER: Duration = Duration::from_hours(1);
/// How long a backup stays open for restoring after it was read or looked at.
const READ_FOR: Duration = Duration::from_hours(2);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The version of the file's layout. The database in it has its own.
const FORMAT: u32 = 1;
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
}

#[derive(Debug, Default)]
pub(crate) struct BackupState {
    /// Held while one is being made.
    making: tokio::sync::Mutex<()>,
    now: Mutex<Now>,
    /// The backup that was read last, for restoring.
    staged: Mutex<Option<Arc<restore::Staged>>>,
    /// Looks at the schedule again.
    wake: tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct Now {
    making: bool,
    error: Option<String>,
    restore: Option<RestoreStatus>,
}

/// Reject settings that can't be used.
pub(crate) fn validate(s: &BackupSettings) -> Result<(), String> {
    if s.every_days > MAX_EVERY_DAYS {
        return Err(format!(
            "automatic backups can be at most {MAX_EVERY_DAYS} days apart; 0 turns them off"
        ));
    }
    if s.keep == 0 || s.keep > MAX_KEEP {
        return Err(format!("keep between 1 and {MAX_KEEP} automatic backups"));
    }
    let folder = s.folder.trim();
    let path = Path::new(folder);
    let usable = path.is_absolute() && crate::spaces::plain(path) && !crate::trash::inside(path);
    if !folder.is_empty() && !usable {
        return Err(format!(
            "the backup folder must be a full path without `..`, and not in the trash: {folder:?}"
        ));
    }
    Ok(())
}

/// A backup's file name: who made it, and when, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Name {
    automatic: bool,
    /// In whole seconds.
    created_at: i64,
}

const BY_HAND: &str = "apitorrent-backup-";
const AUTOMATIC: &str = "apitorrent-auto-backup-";
const WHEN: &str = "%Y%m%dT%H%M%S";

impl Name {
    fn new(automatic: bool, created_at: i64) -> Self {
        Self {
            automatic,
            created_at: created_at.div_euclid(1000) * 1000,
        }
    }

    /// `None` for any name but one of ours, exactly.
    fn parse(name: &str) -> Option<Self> {
        let rest = name.strip_suffix("Z.zip")?;
        let (automatic, when) = match rest.strip_prefix(AUTOMATIC) {
            Some(when) => (true, when),
            None => (false, rest.strip_prefix(BY_HAND)?),
        };
        let at = jiff::civil::DateTime::strptime(WHEN, when)
            .ok()?
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .ok()?;
        let found = Self::new(automatic, at.timestamp().as_millisecond());
        (found.to_string() == name).then_some(found)
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = jiff::Timestamp::from_millisecond(self.created_at).unwrap_or_default();
        let who = if self.automatic { AUTOMATIC } else { BY_HAND };
        write!(f, "{who}{}Z.zip", at.strftime(WHEN))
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
                Some(format!("{} can't be read: {e}", folder.display())),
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
    pub fn start_backup(&self) {
        let core = self.clone();
        tokio::spawn(async move { core.make_backup(false).await });
    }

    /// Make a backup now. One at a time.
    pub async fn make_backup(&self, automatic: bool) -> Result<BackupFile, CoreError> {
        let state = self.backups_state();
        let Ok(_making) = state.making.try_lock() else {
            return Err(CoreError::Busy("a backup is already being made".into()));
        };
        let set = |making, error| {
            let mut now = state.now.lock().expect("backup lock poisoned");
            (now.making, now.error) = (making, error);
        };
        set(true, None);
        let made = Box::pin(self.write_backup(automatic)).await;
        match &made {
            Ok(f) => tracing::info!(name = f.name, bytes = f.bytes, "backup made"),
            Err(e) => tracing::error!(error = %e, "couldn't make a backup"),
        }
        set(
            false,
            made.as_ref()
                .err()
                .map(|e| format!("The last backup failed: {e}")),
        );
        made
    }

    async fn write_backup(&self, automatic: bool) -> Result<BackupFile, CoreError> {
        // What torrents have right now, rather than at the last save.
        self.save_resume(None).await?;
        let (live, work, folder) = (
            self.inner.config.data_dir.join(DATABASE),
            self.backup_work(),
            self.backup_folder(),
        );
        let settings = serde_json::to_string(&self.settings()).expect("settings serialize");
        blocking(move || write(&live, &work, &folder, &settings, automatic)).await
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
            if failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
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
        let last = files.iter().map(|f| f.created_at).max();
        if last.is_some_and(|at| at.saturating_add(i64::from(s.every_days) * DAY_MS) > now) {
            return Ok(false);
        }
        self.make_backup(true).await?;
        blocking(move || prune(&folder, s.keep as usize)).await?;
        Ok(true)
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
        let Some((name, parsed)) = e
            .file_name()
            .into_string()
            .ok()
            .and_then(|n| Name::parse(&n).map(|p| (n, p)))
        else {
            continue;
        };
        let Ok(m) = regular(&e.path()) else { continue };
        out.push(BackupFile {
            name,
            created_at: parsed.created_at,
            bytes: m.len(),
            automatic: parsed.automatic,
        });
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

/// Write a backup of the database at `live` to `folder`, with `settings` in case it has none.
/// It gets its name once it is whole.
fn write(
    live: &Path,
    work: &Path,
    folder: &Path,
    settings: &str,
    automatic: bool,
) -> Result<BackupFile, CoreError> {
    std::fs::create_dir_all(work)?;
    std::fs::create_dir_all(folder)?;
    let dir = tempfile::tempdir_in(work)?;
    let copied = dir.path().join(DATABASE);
    // Before the copy: what a torrent wrote after this may not be in it.
    let created_at = now_ms();
    let torrents = db::backup::copy(live, &copied, SETTINGS_KEY, settings)?;
    let manifest = Manifest {
        format: FORMAT,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        schema: db::backup::SCHEMA,
        created_at,
        torrents,
        database_bytes: std::fs::metadata(&copied)?.len(),
    };
    // Readable by the server's user only, as `tempfile` makes them.
    let mut out = tempfile::Builder::new()
        .prefix(".apitorrent-backup-")
        .suffix(".tmp")
        .tempfile_in(folder)?;
    let mut zip = ZipWriter::new(out.as_file_mut());
    let options = SimpleFileOptions::default()
        .unix_permissions(0o600)
        .large_file(true);
    zip.start_file(MANIFEST, options).map_err(io::Error::from)?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest).expect("a manifest serializes"))?;
    zip.start_file(DATABASE, options).map_err(io::Error::from)?;
    io::copy(&mut File::open(&copied)?, &mut zip)?;
    zip.finish().map_err(io::Error::from)?;
    out.as_file().sync_all()?;
    let bytes = out.as_file().metadata()?.len();
    let mut name = Name::new(automatic, created_at);
    // Two in one second: the later one is called a second later.
    while regular(&folder.join(name.to_string())).is_ok() {
        name.created_at += 1000;
    }
    out.persist_noclobber(folder.join(name.to_string()))
        .map_err(|e| e.error)?;
    Ok(BackupFile {
        name: name.to_string(),
        created_at: name.created_at,
        bytes,
        automatic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let n = Name::new(false, 1_797_754_530_123);
        assert_eq!(n.to_string(), "apitorrent-backup-20261220T081530Z.zip");
        assert_eq!(Name::parse(&n.to_string()), Some(n));
        let auto = Name::new(true, 1_797_754_530_123);
        assert_eq!(Name::parse(&auto.to_string()), Some(auto));
        for other in [
            "",
            "Z.zip",
            "apitorrent-backup-.zip",
            "apitorrent-backup-20261220T081530Z.zip.tmp",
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
        let day = |automatic, d: i64| Name::new(automatic, d * DAY_MS);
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
        let link = dir.path().join(Name::new(true, DAY_MS).to_string());
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
        assert!(regular(&link).is_err());
    }
}
