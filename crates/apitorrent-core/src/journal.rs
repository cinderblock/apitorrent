//! The journal of file moves: what is about to move, written down before it does, so that a
//! stop halfway (a crash, a power cut, a restart) loses nothing.
//!
//! Before any file of a torrent moves, a [`Record`] goes to the database and is flushed. When
//! the files are where they belong, what changed about the torrent is stored and the record
//! removed, in one transaction. At the next start, before the torrents run, each record left
//! behind is settled: files that arrived are recorded where they are, and the others become
//! strays. A stray is used where it is, and the mover brings it to its place while the
//! torrent runs (see `files`).

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apitorrent_engine::TorrentHandle;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::moves::{self, Mark, Settled};
use apitorrent_engine::storage::Placement;
use apitorrent_metainfo::Torrent;
use serde::{Deserialize, Serialize};

use crate::db::TorrentRow;
use crate::files::FileOptions;
use crate::{Core, CoreError, Key, relocate};

/// What a file's new place is to the torrent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Place {
    /// Its place in the save path.
    Home,
    /// Where its move-when-complete setting sends it.
    Moved,
    /// Its place in the folder for unfinished files.
    Unfinished,
}

/// One file's move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileMove {
    pub file: u32,
    pub from: PathBuf,
    pub to: PathBuf,
    pub place: Place,
    /// Its path in the torrent's layout once it is there, when that changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Vec<String>>,
    /// What it looked like; `None` when there was no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
    /// Its old and new place in the held area, when it is renamed there too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<(PathBuf, PathBuf)>,
}

/// A torrent's files about to move, and what its own record says once they have.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Record {
    pub files: Vec<FileMove>,
    /// Its new save path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_path: Option<PathBuf>,
    /// Its held area's old and new folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<(PathBuf, PathBuf)>,
}

impl Record {
    /// Note what each file looks like. Reads the disk.
    pub fn mark(&mut self) {
        for f in &mut self.files {
            f.mark = Mark::of(&f.from);
        }
    }
}

impl FileMove {
    /// Record in the torrent's options and layout that the file is at its new place, or
    /// (`at`) that it still has to get there from where it is.
    pub fn apply(
        &self,
        options: &mut FileOptions,
        names: &mut Option<Vec<Vec<String>>>,
        at: Option<&Path>,
    ) {
        let file = self.file as usize;
        if let Some(name) = &self.name
            && let Some(slot) = names.as_mut().and_then(|n| n.get_mut(file))
        {
            slot.clone_from(name);
        }
        match self.place {
            Place::Home => {
                options.moved.retain(|(f, _)| *f != self.file);
                options.set_unfinished(file, None);
            }
            Place::Moved => {
                options.set_moved(file, self.to.to_string_lossy().into_owned());
                options.set_unfinished(file, None);
            }
            Place::Unfinished => options.set_unfinished(file, Some(&self.to)),
        }
        options.set_stray(file, at);
    }

    /// After a move that was cut short: find out how far it got, with the file in the held
    /// area under its new name. Reads and tidies up the disk.
    fn settle(&self) -> Settled {
        let settled = moves::settle(&self.from, &self.to, self.mark.as_ref());
        if let Some((from, to)) = &self.held
            && from != to
            && moves::taken(from)
            && !moves::taken(to)
            && let Err(e) = moves::move_new(from, to, &|| false)
        {
            tracing::warn!(from = %from.display(), to = %to.display(), error = %e, "could not finish renaming a held file");
        }
        // With a new name in the save path, both places are in there.
        if settled == Settled::Arrived && self.place == Place::Home && self.name.is_some() {
            relocate::prune_renamed(&self.from, &self.to);
        }
        settled
    }
}

/// A file move to run now (see [`Core::move_each`]).
#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub file: usize,
    pub from: PathBuf,
    pub to: PathBuf,
    pub place: Place,
    pub name: Option<Vec<String>>,
}

/// One flush of the journal covers up to this many files, and this many bytes: renames are
/// quick, while a copy to another volume takes long enough to be recorded by itself.
const BATCH_FILES: usize = 256;
const BATCH_BYTES: u64 = 1 << 30;

impl Core {
    /// Write down what is about to move. Nothing may move when this fails. The caller holds
    /// `recording` until the record is closed; nothing new is begun once the server stops.
    pub(crate) async fn begin_move(&self, key: &Key, record: Record) -> Result<(), CoreError> {
        if self.stopping() {
            return Err(CoreError::Busy(text!("the server is stopping")));
        }
        let record = tokio::task::spawn_blocking(move || {
            let mut record = record;
            record.mark();
            record
        })
        .await
        .expect("reading the files panicked");
        let json = serde_json::to_string(&record)
            .map_err(|e| CoreError::InvalidRequest(text!("a path can't be stored"; e)))?;
        let k = key.clone();
        self.db(move |db| db.begin_file_move(&k, &json)).await
    }

    /// Store where an entry's files are now (with its held area, when that moved too), and
    /// close its journal record.
    pub(crate) async fn end_move(&self, key: &Key, held: Option<String>) -> Result<(), CoreError> {
        let (save, names, options) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (
                e.save_path.to_string_lossy().into_owned(),
                e.file_paths
                    .as_ref()
                    .map(|p| serde_json::to_string(p).expect("paths serialize")),
                e.files.to_json(),
            )
        };
        let k = key.clone();
        self.db(move |db| {
            db.end_file_move(
                &k,
                &save,
                held.as_deref(),
                names.as_deref(),
                options.as_deref(),
            )
        })
        .await
    }

    /// Move files of a running torrent, one after the other, each on its own: one that can't
    /// move stays where it is, with the reason shown. Returns whether anything changed. The
    /// caller holds `move_lock`.
    pub(crate) async fn move_each(
        &self,
        key: &Key,
        handle: &TorrentHandle,
        torrent: &Torrent,
        jobs: Vec<Job>,
        what: &str,
    ) -> bool {
        let mut changed = false;
        let mut jobs = jobs.into_iter().peekable();
        while jobs.peek().is_some() {
            let mut batch = Vec::new();
            let mut bytes = 0u64;
            while batch.len() < BATCH_FILES
                && let Some(job) = jobs.next_if(|j| {
                    let len = torrent.info.files.get(j.file).map_or(0, |f| f.length);
                    bytes = bytes.saturating_add(len);
                    batch.is_empty() || bytes <= BATCH_BYTES
                })
            {
                batch.push(job);
            }
            let record = Record {
                files: batch.iter().map(Job::record).collect(),
                ..Record::default()
            };
            let _open = self.inner.recording.read().await;
            if let Err(e) = self.begin_move(key, record).await {
                if self.stopping() {
                    return changed;
                }
                tracing::warn!(torrent = %key, error = %e, "could not write down which files are about to move, so they stay");
                return changed;
            }
            let left: Vec<PathBuf> = batch.iter().map(|j| j.from.clone()).collect();
            // Asked for now: the torrent may be removed while its files move.
            let dir = {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                torrents
                    .get(key)
                    .and_then(|e| e.files.unfinished_dir.clone())
            };
            for job in batch {
                changed |= self.move_one(key, handle, &job, what).await;
            }
            self.forget_ending(key);
            if let Some(dir) = dir {
                self.prune_unfinished(key, dir.into(), left).await;
            }
            match self.end_move(key, None).await {
                Ok(()) | Err(CoreError::NotFound) => {}
                // The record stays, and the next start settles it.
                Err(e) => {
                    tracing::warn!(torrent = %key, error = %e, "could not save where files moved");
                }
            }
            if self.stopping() {
                break;
            }
        }
        if changed {
            self.refresh();
        }
        changed
    }

    /// Remove what moved files left empty in the torrent's own folder for unfinished files
    /// (`dir`), and forget that folder once none of its files belongs in it.
    async fn prune_unfinished(&self, key: &Key, dir: PathBuf, left: Vec<PathBuf>) {
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
            && e.files.unfinished.is_empty()
            && e.files.strays.is_empty()
        {
            e.files.unfinished_dir = None;
        }
        let _ = tokio::task::spawn_blocking(move || crate::unfinished::prune(&dir, &left)).await;
    }

    async fn move_one(&self, key: &Key, handle: &TorrentHandle, job: &Job, what: &str) -> bool {
        let moving = (key.id.clone(), job.file);
        if !self
            .inner
            .moving_files
            .lock()
            .expect("moving files lock poisoned")
            .insert(moving.clone())
        {
            return false;
        }
        let result = match self
            .no_room_to_move(key, job.file, &job.from, &job.to)
            .await
        {
            Some(why) => Err(std::io::Error::other(why)),
            None => handle.relocate_file(job.file, job.to.clone()).await,
        };
        self.inner
            .moving_files
            .lock()
            .expect("moving files lock poisoned")
            .remove(&moving);
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        let Some(e) = torrents.get_mut(key) else {
            return false;
        };
        match result {
            Ok(()) => {
                tracing::info!(torrent = %key, file = %job.to.display(), "{what}");
                job.record().apply(&mut e.files, &mut e.file_paths, None);
                e.move_errors.remove(&job.file);
            }
            // The server or the torrent is stopping. It isn't a fault of the move.
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => return false,
            Err(err) => {
                tracing::warn!(torrent = %key, from = %job.from.display(), to = %job.to.display(), error = %err, "could not move a file");
                e.move_errors.insert(job.file, Text::from(err));
            }
        }
        true
    }

    /// Which of a torrent's files are complete and in the save path (or where they were
    /// moved), as far as it knows; `None` while it is being checked.
    pub(crate) async fn files_in_place(
        &self,
        handle: &TorrentHandle,
        torrent: &Torrent,
    ) -> Option<FilesInPlace> {
        let have = handle.have().await?;
        let h = handle.clone();
        let placements = tokio::task::spawn_blocking(move || h.placements())
            .await
            .unwrap_or_default();
        let layout = Layout::from_info(&torrent.info);
        Some(FilesInPlace {
            complete: (0..torrent.info.files.len())
                .map(|i| layout.file_pieces(i).all(|p| have.get(p)))
                .collect(),
            saved: placements.iter().map(|p| *p == Placement::Save).collect(),
        })
    }

    /// Settle the moves the last run left unfinished, before any torrent starts: bring
    /// `rows` and `options` up to date with where the files are.
    pub(crate) async fn settle_moves(
        &self,
        rows: &mut [TorrentRow],
        options: &mut HashMap<Key, FileOptions>,
    ) -> Result<(), CoreError> {
        let records = self.db(|db| db.file_moves()).await?;
        for (key, json) in records {
            let Some(row) = rows
                .iter_mut()
                .find(|r| r.space == key.space && r.id == key.id)
            else {
                continue;
            };
            let record: Record = match serde_json::from_str(&json) {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(torrent = %key, error = %e, "the record of its unfinished file move doesn't parse");
                    continue;
                }
            };
            let (record, settled, held) = tokio::task::spawn_blocking(move || {
                let settled: Vec<Settled> = record.files.iter().map(FileMove::settle).collect();
                let held = record
                    .held
                    .as_ref()
                    .map(|(from, to)| relocate::settle_folder(from, to));
                (record, settled, held)
            })
            .await
            .expect("settling a file move panicked");
            let own = options.entry(key.clone()).or_default();
            if let Some(dir) = own.unfinished_dir.clone().map(PathBuf::from) {
                let left: Vec<PathBuf> = record.files.iter().map(|f| f.from.clone()).collect();
                let _ = tokio::task::spawn_blocking(move || crate::unfinished::prune(&dir, &left))
                    .await;
            }
            let mut names: Option<Vec<Vec<String>>> = row
                .file_paths
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok());
            let mut left = 0usize;
            for (f, s) in record.files.iter().zip(&settled) {
                let stayed = *s == Settled::Stayed;
                left += usize::from(stayed);
                f.apply(own, &mut names, stayed.then_some(f.from.as_path()));
            }
            if own.unfinished.is_empty() && own.strays.is_empty() {
                own.unfinished_dir = None;
            }
            if let Some(save) = &record.save_path {
                row.save_path = save.to_string_lossy().into_owned();
            }
            if let (Some((from, to)), Some(settled)) = (&record.held, held) {
                let at = if settled == Settled::Arrived {
                    to
                } else {
                    from
                };
                row.held_path = Some(at.to_string_lossy().into_owned());
            }
            if record.files.iter().any(|f| f.name.is_some()) {
                row.file_paths = names
                    .as_ref()
                    .map(|p| serde_json::to_string(p).expect("paths serialize"));
            }
            tracing::info!(torrent = %key, files = record.files.len(), left, "settled a file move the last run didn't finish");
            let (save, held, names, stored) = (
                row.save_path.clone(),
                row.held_path.clone(),
                row.file_paths.clone(),
                own.to_json(),
            );
            self.db(move |db| {
                db.end_file_move(
                    &key,
                    &save,
                    held.as_deref(),
                    names.as_deref(),
                    stored.as_deref(),
                )
            })
            .await?;
        }
        Ok(())
    }
}

impl Job {
    fn record(&self) -> FileMove {
        FileMove {
            file: u32::try_from(self.file).expect("fits"),
            from: self.from.clone(),
            to: self.to.clone(),
            place: self.place,
            name: self.name.clone(),
            mark: None,
            held: None,
        }
    }
}

/// See [`Core::files_in_place`].
pub(crate) struct FilesInPlace {
    complete: Vec<bool>,
    saved: Vec<bool>,
}

impl FilesInPlace {
    pub fn complete(&self, file: usize) -> bool {
        self.complete.get(file).copied().unwrap_or(false)
    }

    /// Not held, and not only in the part store.
    pub fn saved(&self, file: usize) -> bool {
        self.saved.get(file).copied().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_waits_for_an_open_record_and_begins_no_more() {
        let root = tempfile::tempdir().unwrap();
        let core = Core::start(crate::CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: root.path().join("downloads"),
            session: apitorrent_engine::SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..Default::default()
            },
        })
        .await
        .unwrap();
        let closed = Arc::new(AtomicBool::new(false));
        let (tx, opened) = tokio::sync::oneshot::channel();
        let (c, done) = (core.clone(), closed.clone());
        tokio::spawn(async move {
            let _open = c.inner.recording.read().await;
            tx.send(()).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            done.store(true, Ordering::SeqCst);
        });
        opened.await.unwrap();
        core.shutdown().await.unwrap();
        assert!(closed.load(Ordering::SeqCst));
        let key = Key::new(apitorrent_types::spaces::DEFAULT_SPACE, "a".repeat(40));
        assert!(core.begin_move(&key, Record::default()).await.is_err());
    }
}
