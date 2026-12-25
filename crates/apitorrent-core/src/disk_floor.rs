//! The free-space floor: while a disk has less free than [`Settings::min_free_space`], the
//! torrents downloading to it ask for no more data. They stay connected and keep uploading,
//! and go on by themselves once there is room.
//!
//! It counts for torrents started by force too: that means "don't wait in the queue", not
//! "fill the disk".
//!
//! A torrent that reserves its space ([`Settings::reserve_space`]) needs all of it above the
//! floor before it starts, and is left alone from then on. The engine sees to both.
//!
//! [`Settings::min_free_space`]: apitorrent_types::Settings::min_free_space
//! [`Settings::reserve_space`]: apitorrent_types::Settings::reserve_space

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use apitorrent_engine::{SpaceState, TorrentHandle};

use crate::files::FileOptions;
use crate::{Core, Key, storage};

/// How often the disks are asked.
const EVERY: Duration = Duration::from_secs(2);

/// How much more than the floor there must be before downloads go on, so that they don't
/// stop and start all the time: a twentieth of it, within these.
const ROOM: (u64, u64) = (64 << 20, 1 << 30);

/// What is known about the folders that torrents download to.
#[derive(Default)]
pub(crate) struct Floor {
    folders: Mutex<HashMap<PathBuf, Folder>>,
    /// One change at a time goes to the torrents, so that the last one wins.
    applying: tokio::sync::Mutex<()>,
    /// Asks for a look at the disks now.
    pub(crate) wake: tokio::sync::Notify,
    /// Moves that had to wait for room, to try again.
    moves: Mutex<HashSet<(Key, usize)>>,
}

#[derive(Default)]
struct Folder {
    /// The floor its disk is below, or 0.
    below: u64,
    /// Being asked. A network drive can take for ever, so nothing waits for it, and the
    /// last answer counts until then.
    asking: bool,
}

/// Whether a disk with `available` bytes is too full, when it `was` before or not.
fn is_low(was: bool, available: u64, floor: u64) -> bool {
    if floor == 0 {
        return false;
    }
    let enough = if was {
        floor.saturating_add((floor / 20).clamp(ROOM.0, ROOM.1))
    } else {
        floor
    };
    available < enough
}

/// Whether `length` bytes can be written at `to` without leaving less than `floor` free.
/// Reads the disk.
pub(crate) fn room_for_copy(to: &Path, length: u64, floor: u64) -> bool {
    let Some(parent) = to.parent() else {
        return true;
    };
    // When it can't be told, the copy itself will say what is wrong.
    floor == 0
        || storage::available(parent).map_or(true, |free| free.saturating_sub(length) >= floor)
}

/// Whether the files can go to their new places, all in or below `dir`, without leaving
/// less than `floor` free there. What stays on its disk takes no room. Reads the disks.
fn room_to_move(pairs: &[(PathBuf, PathBuf)], dir: &Path, floor: u64) -> bool {
    if floor == 0 {
        return true;
    }
    let length = pairs
        .iter()
        .filter(|(from, _)| !storage::same_volume(from, dir))
        .filter_map(|(from, _)| std::fs::metadata(from).ok())
        .map(|m| m.len())
        .sum();
    length == 0 || storage::available(dir).map_or(true, |free| free.saturating_sub(length) >= floor)
}

impl FileOptions {
    /// The folder its torrent downloads to for now. One for all torrents in the unfinished
    /// folder, so its disk is asked once.
    pub(crate) fn downloads_to<'a>(&'a self, save_path: &'a Path) -> &'a Path {
        match &self.unfinished_dir {
            Some(dir) if !self.unfinished.is_empty() => {
                Path::new(dir).parent().unwrap_or(Path::new(dir))
            }
            _ => save_path,
        }
    }
}

impl Core {
    /// Look after the floor until shutdown.
    pub(crate) async fn floor_loop(self) {
        loop {
            self.look_at_disks().await;
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = self.inner.floor.wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
            if self.stopping() {
                return;
            }
        }
    }

    /// Whether torrents downloading to `dir` wait for room, as far as is known.
    pub(crate) fn waits_for_room(&self, dir: &Path) -> bool {
        self.inner
            .floor
            .folders
            .lock()
            .expect("folders lock poisoned")
            .get(dir)
            .is_some_and(|f| f.below > 0)
    }

    /// Whether a new torrent reserves its files' space. One that joins the swarm another
    /// space runs doesn't: the files are there.
    pub(crate) fn reserves(&self, key: &Key) -> bool {
        self.settings().reserve_space && !self.swarm_exists(&key.id)
    }

    /// Ask the disks that unfinished torrents download to, each on its own.
    async fn look_at_disks(&self) {
        if self.settings().min_free_space == 0 {
            let known = {
                let mut folders = self
                    .inner
                    .floor
                    .folders
                    .lock()
                    .expect("folders lock poisoned");
                let known = !folders.is_empty();
                folders.retain(|_, f| f.asking);
                for f in folders.values_mut() {
                    f.below = 0;
                }
                known
            };
            if known {
                self.apply_floor().await;
            }
            return;
        }
        let used: HashSet<PathBuf> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents
                .iter()
                .filter(|(_, e)| !e.handle.stats().finished)
                .map(|(_, e)| e.files.downloads_to(&e.save_path).to_path_buf())
                .chain(self.download_folders())
                .collect()
        };
        let ask: Vec<PathBuf> = {
            let mut folders = self
                .inner
                .floor
                .folders
                .lock()
                .expect("folders lock poisoned");
            folders.retain(|dir, f| f.asking || used.contains(dir));
            used.into_iter()
                .filter(|dir| {
                    let f = folders.entry(dir.clone()).or_default();
                    !std::mem::replace(&mut f.asking, true)
                })
                .collect()
        };
        for dir in ask {
            let core = self.clone();
            tokio::spawn(async move {
                let at = dir.clone();
                let available = tokio::task::spawn_blocking(move || storage::available(&at))
                    .await
                    .unwrap_or_else(|e| Err(Text::raw(e)));
                let floor = core.settings().min_free_space;
                if let Some(f) = core
                    .inner
                    .floor
                    .folders
                    .lock()
                    .expect("folders lock poisoned")
                    .get_mut(&dir)
                {
                    f.asking = false;
                    match available {
                        Ok(available) => {
                            // What was decided for another floor doesn't count.
                            let was = floor > 0 && f.below == floor;
                            let low = is_low(was, available, floor);
                            if low != (f.below > 0) {
                                tracing::info!(folder = %dir.display(), available, floor, low, "free space passed the floor");
                            }
                            f.below = if low { floor } else { 0 };
                        }
                        // Its torrents get an error of their own when they can't write.
                        Err(e) => {
                            tracing::debug!(folder = %dir.display(), error = %e, "could not read the free space");
                        }
                    }
                }
                core.apply_floor().await;
            });
        }
        // One that finished or moved since waits no more, whatever its disk says.
        self.apply_floor().await;
    }

    /// Tell the torrents what their disks allow.
    async fn apply_floor(&self) {
        let _turn = self.inner.floor.applying.lock().await;
        let on = self.settings().min_free_space > 0;
        let changes: Vec<(TorrentHandle, bool)> = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            // The disk of the entry whose files the swarm writes counts for all of them. Each
            // with whether it has to be told: one that reserves its space doesn't start before
            // there is room for all of it, and needs no more once it has that.
            let low: HashMap<String, bool> = if on {
                swarms
                    .iter()
                    .filter_map(|(id, s)| {
                        let e = torrents.get(&Key::new(s.primary, id.clone()))?;
                        let stats = e.handle.stats();
                        if stats.finished {
                            return None;
                        }
                        let hold = if e.files.reserve && stats.space != SpaceState::Unsupported {
                            (stats.space == SpaceState::NoRoom).then_some(false)
                        } else {
                            self.waits_for_room(e.files.downloads_to(&e.save_path))
                                .then_some(true)
                        };
                        Some((id.clone(), hold?))
                    })
                    .collect()
            } else {
                HashMap::new()
            };
            let mut same = true;
            let mut changes = Vec::new();
            for (key, e) in torrents.iter_mut() {
                let hold = low.get(&key.id).copied();
                same &= e.low_space == hold.is_some();
                e.low_space = hold.is_some();
                let hold = hold == Some(true);
                if std::mem::replace(&mut e.held_for_space, hold) != hold {
                    changes.push((e.handle.clone(), hold));
                }
            }
            if same && changes.is_empty() {
                return;
            }
            changes
        };
        for (handle, low) in changes {
            handle.hold_downloads(low).await;
        }
        self.apply_queue().await;
        self.refresh();
    }

    /// Why files can't move to their new places in or below `dir` now: the disk there would
    /// be left with less free than the floor.
    pub(crate) async fn no_room_for(
        &self,
        pairs: Vec<(PathBuf, PathBuf)>,
        dir: &Path,
    ) -> Option<Text> {
        let floor = self.settings().min_free_space;
        if floor == 0 {
            return None;
        }
        let dir = dir.to_path_buf();
        let fits = tokio::task::spawn_blocking(move || room_to_move(&pairs, &dir, floor))
            .await
            .unwrap_or(true);
        (!fits).then(|| text!("the disk it goes to would have too little free space left"))
    }

    /// The same for one file, which is tried again later.
    pub(crate) async fn no_room_to_move(
        &self,
        key: &Key,
        file: usize,
        from: &Path,
        to: &Path,
    ) -> Option<Text> {
        let why = self
            .no_room_for(vec![(from.to_path_buf(), to.to_path_buf())], to.parent()?)
            .await?;
        self.inner
            .floor
            .moves
            .lock()
            .expect("moves lock poisoned")
            .insert((key.clone(), file));
        Some(why)
    }

    /// Forget which moves failed for want of room, so the mover tries them again.
    pub(crate) fn retry_moves_for_room(&self) {
        let waiting =
            std::mem::take(&mut *self.inner.floor.moves.lock().expect("moves lock poisoned"));
        if waiting.is_empty() {
            return;
        }
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        for (key, file) in waiting {
            if let Some(e) = torrents.get_mut(&key) {
                e.move_errors.remove(&file);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn it_takes_some_room_to_go_on() {
        assert!(!is_low(false, 0, 0), "no floor");
        assert!(!is_low(true, 0, 0), "no floor any more");
        assert!(!is_low(false, 10 * GIB, 10 * GIB));
        assert!(is_low(false, 10 * GIB - 1, 10 * GIB));
        assert!(is_low(true, 10 * GIB + GIB / 4, 10 * GIB));
        assert!(!is_low(true, 10 * GIB + GIB / 2, 10 * GIB));
        // At least 64 MiB, at most 1 GiB.
        assert!(is_low(true, (64 << 20) - 1, 1));
        assert!(!is_low(true, (64 << 20) + 1, 1));
        assert!(!is_low(true, 1001 * GIB, 1000 * GIB));
        assert!(is_low(true, u64::MAX - 1, u64::MAX));
    }

    #[test]
    fn a_move_on_one_disk_takes_no_room() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a");
        std::fs::write(&from, b"a").unwrap();
        let new = dir.path().join("new");
        let pairs = [(from, new.join("a"))];
        assert!(room_to_move(&pairs, &new, u64::MAX));
        assert!(!room_for_copy(&new.join("a"), 1, u64::MAX));
        assert!(room_for_copy(&new.join("a"), 1, 1));
        assert!(room_for_copy(&new.join("a"), 1, 0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_to_another_disk_needs_the_room() {
        let here = tempfile::tempdir().unwrap();
        let Ok(there) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        if storage::same_volume(here.path(), there.path()) {
            return;
        }
        let from = here.path().join("a");
        std::fs::write(&from, b"a").unwrap();
        let pairs = [(from, there.path().join("a"))];
        assert!(!room_to_move(&pairs, there.path(), u64::MAX));
        assert!(room_to_move(&pairs, there.path(), 1));
        assert!(room_to_move(&pairs, there.path(), 0));
    }
}
