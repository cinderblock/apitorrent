//! The trash: removed files go to a folder on the drive they are on, where they can be put
//! back from until someone empties it or their time is up.
//!
//! - Moving there is a rename. If that isn't possible, nothing is removed, and the reason is
//!   given: there is no falling back to a copy or to deleting for good.
//! - Files that go together are one item: a folder per drive (see [`disk`]), and a row in the
//!   database saying what was where. Emptying deletes the files the row lists, nothing else.
//! - The row is on disk before anything moves, and the torrent goes in the same transaction
//!   that says the files are all there. A server that stopped in between puts them back at its
//!   next start, before any torrent runs ([`Core::settle_trash`]).
//! - Where a person's desktop session owns the files, they go to the system's own trash instead
//!   ([`SystemTrash`]).

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::TorrentHandle;
use apitorrent_engine::fileid::{self, FileIdentity};
use apitorrent_engine::moves;
use apitorrent_engine::storage::Placement;
use apitorrent_metainfo::FileEntry;
use apitorrent_types::backup::RestoreKind;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::trash::{TrashItem, TrashReason, TrashReport, TrashStatus};

use crate::backup::Tally;
use crate::db::TrashRow;
use crate::{Core, CoreError, Entry, Key, now_ms, relocate};

mod disk;
pub use disk::{FOLDER, Trashed, inside};

/// How often items whose time is up are deleted.
const EXPIRE_EVERY: Duration = Duration::from_hours(1);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// The most problems a report lists.
const MAX_PROBLEMS: usize = 20;

/// The system's own trash (the Recycle Bin on Windows). For the desktop app, whose user sees
/// it and empties it; a server has nobody who would.
pub trait SystemTrash: Send + Sync + std::fmt::Debug {
    /// Move files and folders there. Must fail rather than delete anything for good, and
    /// should find out what can't go before it moves the first one. On another thread than the
    /// async runtime's.
    fn trash(&self, paths: &[PathBuf]) -> Result<(), Text>;
}

/// What becomes of a removed torrent's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovedFiles {
    Keep,
    /// To the trash, or the torrent stays too.
    Trash,
    /// Deleted for good.
    Delete,
}

/// Files that go to the trash together.
#[derive(Debug)]
pub(crate) struct ToTrash {
    pub name: String,
    pub reason: TrashReason,
    pub space: Option<SpaceId>,
    /// The folder they are in, for people.
    pub source: PathBuf,
    pub files: Vec<PathBuf>,
}

/// The state of [`Core`]'s trash.
#[derive(Debug, Default)]
pub(crate) struct TrashState {
    system: std::sync::OnceLock<Arc<dyn SystemTrash>>,
    /// Held while items are deleted or put back, so none is handled twice at once.
    items: tokio::sync::Mutex<()>,
}

fn failed(why: impl apitorrent_text::ToValue) -> CoreError {
    CoreError::Trash(text!(
        "the files couldn't go to the trash, so neither they nor the torrent were removed: {why}",
        why
    ))
}

/// A new item's folder name: when, for people who look at the folder, and something random.
fn item_name() -> String {
    let now = jiff::Timestamp::now().strftime("%Y-%m-%d %H%M%S");
    format!("{now} {:08x}", rand::random::<u32>())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("work on the trash panicked")
}

impl Core {
    /// Use the system's own trash from now on. The desktop app says so, once, at its start.
    pub fn use_system_trash(&self, trash: Arc<dyn SystemTrash>) {
        if self.inner.trash.system.set(trash).is_err() {
            tracing::error!("the system's trash is already set");
        }
    }

    /// Whether files go to the system's own trash.
    pub fn has_system_trash(&self) -> bool {
        self.inner.trash.system.get().is_some()
    }

    /// What removing files means when whoever asks doesn't say (see
    /// [`apitorrent_types::trash::TrashSettings::by_default`]).
    pub fn default_removal(&self) -> RemovedFiles {
        if self.settings().trash.by_default {
            RemovedFiles::Trash
        } else {
            RemovedFiles::Delete
        }
    }

    /// What is in the trash.
    pub async fn trash_status(&self) -> Result<TrashStatus, CoreError> {
        let keep = i64::from(self.settings().trash.keep_days) * DAY_MS;
        let rows = self.db(|db| db.trash(true)).await?;
        Ok(TrashStatus {
            system: self.has_system_trash(),
            items: rows
                .into_iter()
                .map(|r| TrashItem {
                    id: r.id,
                    name: r.name,
                    reason: r.reason,
                    space: r.space,
                    from: r.source,
                    folders: r.folders.iter().map(|f| f.display().to_string()).collect(),
                    files: r.files,
                    bytes: r.bytes,
                    frees: r.frees,
                    trashed_at: r.trashed_at,
                    expires_at: (keep > 0).then(|| r.trashed_at.saturating_add(keep)),
                })
                .collect(),
        })
    }

    /// List items from a backup again, as far as their files are still in the trash and aren't
    /// listed. Their spaces and folders are those here already. `dry`: only count them.
    pub(crate) async fn add_saved_trash(
        &self,
        saved: Vec<(TrashRow, Vec<Trashed>)>,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::Trash);
        let _items = self.inner.trash.items.lock().await;
        let mut listed = self
            .db(|db| {
                let mut listed = HashSet::new();
                for row in db.trash(true)?.into_iter().chain(db.trash(false)?) {
                    let files = db.trash_files(row.id)?.map(|(_, files)| files);
                    listed.extend(files.into_iter().flatten().map(|f| f.at));
                }
                Ok(listed)
            })
            .await?;
        let tops = self.trash_tops();
        // The last one that went there is the first in the list.
        for (mut row, files) in saved.into_iter().rev() {
            out.total += 1;
            if files.iter().any(|f| listed.contains(&f.at)) {
                continue;
            }
            let t = tops.clone();
            let (folders, files) = blocking(move || {
                let mut folders: Vec<PathBuf> = Vec::new();
                let mut there = files;
                there.retain_mut(|f| {
                    let Some(folder) = disk::folder_of(f, &t) else {
                        return false;
                    };
                    if !folders.contains(&folder) {
                        folders.push(folder);
                    }
                    f.frees = f.frees.min(f.bytes);
                    true
                });
                (folders, there)
            })
            .await;
            if files.is_empty() {
                out.problem(row.name, text!("its files aren't in the trash any more"));
                continue;
            }
            out.added += 1;
            listed.extend(files.iter().map(|f| f.at.clone()));
            if dry {
                continue;
            }
            row.folders = folders;
            row.trashed_at = row.trashed_at.min(now_ms());
            self.db(move |db| {
                let id = db.begin_trash(&row, &files)?;
                db.finish_trash(id, None)
            })
            .await?;
        }
        Ok(out)
    }

    /// Delete items for good. Ones that aren't there (any more) are skipped.
    pub async fn empty_trash(&self, ids: &[i64]) -> Result<TrashReport, CoreError> {
        let _items = self.inner.trash.items.lock().await;
        let mut report = TrashReport::default();
        for &id in ids {
            self.take_out(id, &mut report, disk::delete).await?;
        }
        tracing::info!(
            files = report.files,
            bytes = report.bytes,
            "deleted from the trash"
        );
        Ok(report)
    }

    /// Put an item's files back where they were. Nothing is replaced: a file whose place is
    /// taken stays in the trash. Their torrent doesn't come back with them.
    pub async fn put_back(&self, id: i64) -> Result<TrashReport, CoreError> {
        let _items = self.inner.trash.items.lock().await;
        let mut report = TrashReport::default();
        let found = self
            .take_out(id, &mut report, |files, _| disk::move_back(files))
            .await?;
        if !found {
            return Err(CoreError::NotFound);
        }
        tracing::info!(id, files = report.files, "put back from the trash");
        Ok(report)
    }

    /// Do `what` with an item's files; it returns those that stay in the trash. `false` when
    /// there is no such item. The caller holds the items lock.
    async fn take_out(
        &self,
        id: i64,
        report: &mut TrashReport,
        what: impl FnOnce(&[Trashed], &[PathBuf]) -> Vec<(Trashed, Text)> + Send + 'static,
    ) -> Result<bool, CoreError> {
        let Some((folders, files)) = self.db(move |db| db.trash_files(id)).await? else {
            return Ok(false);
        };
        let (stay, gone) = blocking(move || {
            let there: Vec<Trashed> = files.into_iter().filter(|f| moves::taken(&f.at)).collect();
            let stay = what(&there, &folders);
            disk::remove_folders(&folders);
            let still: HashSet<&PathBuf> = stay.iter().map(|(f, _)| &f.at).collect();
            let gone = there
                .iter()
                .filter(|f| !still.contains(&f.at))
                .fold((0, 0u64), |(n, b), f| (n + 1, b.saturating_add(f.bytes)));
            (stay, gone)
        })
        .await;
        report.files += gone.0;
        report.bytes = report.bytes.saturating_add(gone.1);
        let mut left = Vec::with_capacity(stay.len());
        for (f, why) in stay {
            if report.problems.len() < MAX_PROBLEMS {
                report.problems.push(why);
            }
            left.push(f);
        }
        self.db(move |db| db.keep_in_trash(id, &left)).await?;
        Ok(true)
    }

    /// Put back what was on its way to the trash when the server stopped: the torrents those
    /// files are of are still here, and are about to start.
    pub(crate) async fn settle_trash(&self) -> Result<(), CoreError> {
        for row in self.db(|db| db.trash(false)).await? {
            let id = row.id;
            let Some((folders, files)) = self.db(move |db| db.trash_files(id)).await? else {
                continue;
            };
            let left = blocking(move || {
                let stuck = disk::move_back(&files);
                for (_, why) in &stuck {
                    tracing::warn!("a file stays in the trash: {why}");
                }
                disk::remove_folders(&folders);
                // One that is in neither place may be on a drive that isn't here yet.
                files
                    .into_iter()
                    .filter(|f| moves::taken(&f.at) || !moves::taken(&f.from))
                    .collect::<Vec<_>>()
            })
            .await;
            tracing::info!(
                name = row.name,
                left = left.len(),
                "put back files that were on their way to the trash"
            );
            self.db(move |db| db.keep_in_trash(id, &left)).await?;
        }
        let tops = self.trash_tops();
        blocking(move || tops.iter().for_each(|top| disk::tidy(top))).await;
        Ok(())
    }

    /// Delete items whose time is up, now and then.
    pub(crate) async fn trash_loop(self) {
        let mut tick = tokio::time::interval(EXPIRE_EVERY);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = self.inner.stop.notified() => return,
            }
            if self.stopping() {
                return;
            }
            if let Err(e) = self.expire_trash(now_ms()).await {
                tracing::warn!(error = %e, "could not delete old items from the trash");
            }
        }
    }

    /// Delete the items whose time is up at `now`. An item with a folder that isn't there
    /// stays: its drive may be back tomorrow, and then nothing would know of those files.
    pub(crate) async fn expire_trash(&self, now: i64) -> Result<(), CoreError> {
        let keep = i64::from(self.settings().trash.keep_days) * DAY_MS;
        if keep == 0 {
            return Ok(());
        }
        let mut old = self.db(|db| db.trash(true)).await?;
        old.retain(|r| r.trashed_at.saturating_add(keep) <= now);
        let ids: Vec<i64> = blocking(move || {
            old.iter()
                .filter(|r| r.folders.iter().all(|f| f.is_dir()))
                .map(|r| r.id)
                .collect()
        })
        .await;
        if ids.is_empty() {
            return Ok(());
        }
        let report = self.empty_trash(&ids).await?;
        for p in &report.problems {
            tracing::warn!("a file stays in the trash: {p}");
        }
        Ok(())
    }

    /// The folders a trash may be at the top of: every place the settings have files in.
    fn trash_tops(&self) -> Vec<PathBuf> {
        let s = self.settings();
        let groups = s.groups.iter().filter_map(|g| g.move_completed.as_ref());
        let spaces = self.space_moves();
        let mut tops: Vec<PathBuf> = std::iter::once(&s.move_completed)
            .chain(groups)
            .chain(spaces.values())
            .flat_map(|m| std::iter::once(&m.to).chain(m.rules.iter().map(|r| &r.to)))
            .chain(std::iter::once(&s.unpack.to))
            .chain(s.groups.iter().filter_map(|g| Some(&g.unpack.as_ref()?.to)))
            .map(|p| PathBuf::from(p.trim()))
            .chain(crate::unfinished::folder(&s.unfinished))
            .collect();
        tops.extend(self.storage_folders());
        tops.retain(|t| t.is_absolute());
        tops
    }

    /// The folders torrents are saved in: the server's download folder, and every space's.
    pub(crate) fn storage_folders(&self) -> Vec<PathBuf> {
        let spaces: Vec<_> = self
            .inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .values()
            .cloned()
            .collect();
        let mut out = vec![self.inner.config.download_dir.clone()];
        for s in spaces {
            out.extend(s.settings.storage_roots.iter().map(PathBuf::from));
            out.push(self.download_dir(s.id));
        }
        out.sort();
        out.dedup();
        out
    }

    /// Move files to the trash, all of them or none. With `torrent`, that torrent is forgotten
    /// in the database at the same moment. The caller has made sure nothing uses the files.
    pub(crate) async fn move_to_trash(
        &self,
        what: ToTrash,
        torrent: Option<&Key>,
    ) -> Result<(), CoreError> {
        // The files end up where a record says, or where they were, before the server stops.
        let _open = self.inner.recording.read().await;
        if self.stopping() {
            return Err(CoreError::Busy(text!("the server is stopping")));
        }
        let mut tops = self.trash_tops();
        tops.push(what.source.clone());
        if let Some(system) = self.inner.trash.system.get().cloned() {
            return blocking(move || {
                let paths = disk::whole(&what.files, &tops);
                if paths.is_empty() {
                    return Ok(());
                }
                system.trash(&paths).map_err(|e| {
                    let gone = paths.iter().filter(|p| !moves::taken(p)).count();
                    if gone == 0 {
                        failed(e)
                    } else {
                        CoreError::Trash(text!("{gone} of {count} went to the trash, and then it stopped", gone, count = paths.len(); e))
                    }
                })
            })
            .await;
        }
        let files = what.files;
        let planned = blocking(move || disk::plan(&files, &tops, &item_name()))
            .await
            .map_err(failed)?;
        if planned.files.is_empty() {
            return Ok(());
        }
        let row = TrashRow {
            id: 0,
            space: what.space,
            name: what.name,
            reason: what.reason,
            source: what.source.display().to_string(),
            folders: planned.folders.clone(),
            files: 0,
            bytes: 0,
            frees: 0,
            trashed_at: now_ms(),
        };
        let (files, folders) = (Arc::new(planned.files), planned.folders);
        let f = files.clone();
        let id = match self.db(move |db| db.begin_trash(&row, &f)).await {
            Ok(id) => id,
            Err(e) => {
                blocking(move || disk::remove_folders(&folders)).await;
                return Err(failed(e.text()));
            }
        };
        let f = files.clone();
        let mut moved = blocking(move || disk::move_in(&f)).await;
        if moved.is_ok() {
            let torrent = torrent.cloned();
            let finished = self
                .db(move |db| db.finish_trash(id, torrent.as_ref()))
                .await;
            if let Err(e) = finished {
                let f = files.clone();
                let stuck = blocking(move || disk::move_back(&f)).await;
                moved = Err(disk::Failed {
                    error: Text::of(&e),
                    stuck: stuck.into_iter().map(|(f, _)| f).collect(),
                });
            }
        }
        let Err(f) = moved else { return Ok(()) };
        blocking(move || disk::remove_folders(&folders)).await;
        let stuck = f.stuck.len();
        // If this can't be stored either, the next start settles it.
        if let Err(e) = self.db(move |db| db.keep_in_trash(id, &f.stuck)).await {
            tracing::error!(error = %e, "could not record what is in the trash");
        }
        Err(if stuck == 0 {
            failed(f.error)
        } else {
            CoreError::Trash(text!(
                "the files couldn't go to the trash: {error}. {stuck} of them are there and couldn't \
                 go back",
                error = f.error,
                stuck
            ))
        })
    }

    /// How much room a torrent's own files take that nothing else holds: what emptying the trash
    /// frees once they are in it.
    pub(crate) async fn would_free(&self, key: &Key) -> Result<u64, CoreError> {
        let files = self.own_files(key).await?;
        Ok(blocking(move || disk::frees(&files)).await)
    }

    /// Move a torrent's files to the trash and forget it in the database; the caller removes
    /// the rest. When that isn't possible it goes on as before. `moving` stays set on success,
    /// so nothing touches its files any more.
    pub(crate) async fn trash_torrent(&self, key: &Key) -> Result<(), CoreError> {
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            Self::check_removable(e, true)?;
            e.moving = true;
        }
        let result = self.trash_files_of(key).await;
        if result.is_err() {
            if let Some(e) = self
                .inner
                .torrents
                .write()
                .expect("torrents lock poisoned")
                .get_mut(key)
            {
                e.moving = false;
            }
            // Completed files due to move were left alone meanwhile.
            self.files_settings_changed(Some(key.clone()));
            self.refresh();
        }
        result
    }

    async fn trash_files_of(&self, key: &Key) -> Result<(), CoreError> {
        // Most of what can go wrong shows before the torrent has to stop.
        if !self.has_system_trash() {
            let files = self.own_files(key).await?;
            let mut tops = self.trash_tops();
            tops.push(self.trash_name(key)?.1);
            blocking(move || {
                disk::plan(&files, &tops, &item_name()).map(|p| disk::remove_folders(&p.folders))
            })
            .await
            .map_err(failed)?;
        }
        let handle = self.engine_handle(key)?;
        let primary = self.is_primary(key);
        if primary {
            handle.stop_moves();
        }
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let (name, source) = self.trash_name(key)?;
        let others = self.other_entries(key);
        let resume = if primary {
            let held = self.held_area(key, &source).await?;
            Self::stop_swarm(&handle, held).await
        } else {
            None
        };
        let unpacked = self.unpacked_files(key).await;
        // Asked for again: one may have been on its way to another folder.
        let files = match self.own_files(key).await {
            Ok(files) => files,
            Err(e) => {
                self.restart_after_move(key, primary, &others, resume);
                return Err(e);
            }
        };
        let left = files.clone();
        let what = ToTrash {
            name,
            reason: TrashReason::TorrentRemoved,
            space: Some(key.space),
            source: source.clone(),
            files,
        };
        if let Err(e) = self.move_to_trash(what, Some(key)).await {
            tracing::warn!(torrent = %key, error = %e, "not removed");
            self.restart_after_move(key, primary, &others, resume);
            return Err(e);
        }
        blocking(move || {
            crate::unpack::prune(&unpacked);
            relocate::prune_empty_dirs(&left, &source);
        })
        .await;
        Ok(())
    }

    /// A torrent's engine handle, also while its files are on their way to the trash.
    fn engine_handle(&self, key: &Key) -> Result<TorrentHandle, CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let e = torrents.get(key).ok_or(CoreError::NotFound)?;
        Ok(e.handle.clone())
    }

    /// What a torrent is called in the trash, and the folder it was in.
    fn trash_name(&self, key: &Key) -> Result<(String, PathBuf), CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let e = torrents.get(key).ok_or(CoreError::NotFound)?;
        Ok((e.name().to_owned(), e.save_path.clone()))
    }

    /// Whether a torrent can be removed now, with its files or without.
    pub(crate) fn check_removable(e: &Entry, with_files: bool) -> Result<(), CoreError> {
        if e.moving {
            return Err(CoreError::InvalidRequest(text!(
                "its files are being moved; remove it when that is done"
            )));
        }
        if with_files && let Some(origin) = &e.waiting_in {
            return Err(CoreError::OtherOwner(text!(
                "{client} still has it, and uses its files. Remove it and keep the files, or take it \
                 over first",
                client = origin.client
            )));
        }
        Ok(())
    }

    /// A torrent's files on disk that are its own: in its save path (or where they were
    /// moved), and used by no other torrent.
    async fn own_files(&self, key: &Key) -> Result<Vec<PathBuf>, CoreError> {
        let handle = self.engine_handle(key)?;
        let placements = if self.is_primary(key) {
            blocking(move || handle.placements()).await
        } else {
            Vec::new()
        };
        let (mut files, pads): (Vec<PathBuf>, Vec<bool>) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            let files = &e.torrent.info.files;
            (
                Self::entry_paths(e),
                files.iter().map(FileEntry::is_pad).collect(),
            )
        };
        let theirs = self.used_elsewhere(key, &files).await;
        let mut i = 0;
        files.retain(|_| {
            let own = !pads.get(i).copied().unwrap_or(false)
                && placements.get(i).is_none_or(|p| *p == Placement::Save)
                && !theirs.contains(&i);
            i += 1;
            own
        });
        let unpacked = self.unpacked_files(key).await;
        files.extend(unpacked.into_iter().flat_map(|u| u.files));
        Ok(files)
    }

    /// Which of `mine`, the files of `key`, another torrent or download uses, in any space.
    /// `key` can be a download's, too. Two torrents
    /// can share a folder: the same release from two trackers, or a release and its update.
    pub(crate) async fn used_elsewhere(&self, key: &Key, mine: &[PathBuf]) -> HashSet<usize> {
        // By name first, whatever the case: the disk is asked only about those that agree.
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, p) in mine.iter().enumerate() {
            by_name.entry(file_name(p)).or_default().push(i);
        }
        let theirs: Vec<(PathBuf, Vec<usize>)> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents
                .iter()
                .filter(|(k, _)| *k != key)
                .flat_map(|(_, e)| Self::entry_paths(e))
                .chain(self.download_files(Some(&key.id)))
                .filter_map(|p| {
                    let same = by_name.get(&file_name(&p))?.clone();
                    Some((p, same))
                })
                .collect()
        };
        if theirs.is_empty() {
            return HashSet::new();
        }
        let mine = mine.to_vec();
        blocking(move || {
            let mut dirs = Dirs::default();
            let mut used = HashSet::new();
            for (p, same) in &theirs {
                for &i in same {
                    if !used.contains(&i) && dirs.one_entry(p, &mine[i]) {
                        used.insert(i);
                    }
                }
            }
            used
        })
        .await
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

/// Which folder a path names, asked once each.
#[derive(Debug, Default)]
struct Dirs(HashMap<PathBuf, Option<FileIdentity>>);

impl Dirs {
    /// Whether two paths, whose names agree but for the case, are one entry in one folder:
    /// also when they get there through different links. Two hard links of one file are two.
    fn one_entry(&mut self, a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        let (Some(x), Some(y)) = (self.folder(a), self.folder(b)) else {
            return false;
        };
        x.same_file(&y) && (a.file_name() == b.file_name() || moves::same_entry(a, b))
    }

    fn folder(&mut self, of: &Path) -> Option<FileIdentity> {
        let dir = of.parent()?;
        if let Some(known) = self.0.get(dir) {
            return *known;
        }
        let id = fileid::identity(dir).ok();
        self.0.insert(dir.to_path_buf(), id);
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_by_two_paths() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("f"), b"f").unwrap();
        std::fs::hard_link(a.join("f"), b.join("f")).unwrap();
        let mut dirs = Dirs::default();
        assert!(dirs.one_entry(&a.join("f"), &a.join("f")));
        // A hard link is a name of its own.
        assert!(!dirs.one_entry(&a.join("f"), &b.join("f")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&a, t.path().join("link")).unwrap();
            assert!(dirs.one_entry(&a.join("f"), &t.path().join("link/f")));
        }
        let ignores_case = a.join("F").exists();
        assert_eq!(dirs.one_entry(&a.join("f"), &a.join("F")), ignores_case);
    }

    #[test]
    fn item_names_are_file_names() {
        let n = item_name();
        assert_eq!(n.len(), "2026-12-20 153012 a1b2c3d4".len(), "{n}");
        assert!(!n.contains([':', '/', '\\']));
    }
}
