//! Moving one torrent: copy it while it keeps running there, stop it there, copy what it got
//! meanwhile, and start it here if it ran there.
//!
//! Each step can be cut short, and is then done again from what the database and the disk say.

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::moves::move_new;
use apitorrent_engine::storage::Placement;
use apitorrent_engine::verify::PieceHashes;
use apitorrent_import::ClientTorrent;
use apitorrent_import::machine::{Kind, Machine, MachineError, Stat};
use apitorrent_metainfo::Torrent;
use apitorrent_metainfo::sanitize::Naming;
use apitorrent_types::{AddSource, AddTorrentRequest, ClientLogin, ImportOrigin};
use futures_util::stream::{self, StreamExt as _, TryStreamExt as _};

use super::copy::{CopyError, Ours, Theirs, fetch, fetch_all, fetch_parts};
use crate::catch_up::{ImportChoices, paths_in};
use crate::client_import::{self, PlannedMagnet, PlannedTorrent, Target};
use crate::clients::{self, Host};
use crate::db::There;
use crate::db::moves::{MoveRow, MoveTorrentRow, Step};
use crate::jobs::Progress;
use crate::{Core, CoreError, Key, import, now_ms, placement_to_byte, storage};

/// Files looked for there at once.
const LOOKS: usize = 32;

/// Why a torrent isn't here.
#[derive(Debug)]
pub(super) enum Failure {
    /// Someone asked for that.
    Stopped,
    /// The connection broke: go on with a new one.
    Lost(Text),
    /// Something about this torrent, for the user. The others can go on.
    Torrent(Text),
}

impl From<CopyError> for Failure {
    fn from(e: CopyError) -> Self {
        match e {
            CopyError::Stopped => Self::Stopped,
            CopyError::Lost(e) => Self::Lost(Text::from(e)),
            e @ CopyError::Here(_) => Self::Torrent(Text::from(e)),
        }
    }
}

impl From<CoreError> for Failure {
    fn from(e: CoreError) -> Self {
        Self::Torrent(Text::of(&e))
    }
}

/// Where a torrent's files stay until it starts here, in the folder they go to.
pub(super) fn staging(destination: &str, id: &str) -> PathBuf {
    Path::new(destination).join(".apitorrent-moving").join(id)
}

/// Moves torrents of one move over one connection.
pub(super) struct Mover<'a> {
    pub core: &'a Core,
    pub row: &'a MoveRow,
    pub machine: Arc<dyn Machine>,
    pub host: Host,
    pub login: Option<&'a ClientLogin>,
    pub progress: &'a Progress,
    pub stop: Arc<AtomicBool>,
    /// Bytes copied since the connection last broke.
    pub copied: Arc<AtomicU64>,
}

/// What its client says about a torrent now.
enum Seen {
    Torrent(Box<Copying>),
    Magnet(Box<PlannedMagnet>),
}

/// A torrent there, and what of it goes where here.
struct Copying {
    theirs: ClientTorrent,
    planned: PlannedTorrent,
    /// Its save path there.
    save: String,
    layout: Layout,
    placements: Vec<Placement>,
    /// Each file's name here, in the save path.
    names: Vec<Vec<String>>,
    /// The pieces it says it has and that have a place here; all that have one where it
    /// doesn't say.
    pieces: Bitfield,
}

/// A file there.
type Found = Option<(String, Stat)>;

impl Mover<'_> {
    /// Move the torrent, from wherever it had got to.
    pub(super) async fn one(&self, t: &mut MoveTorrentRow) -> Result<(), Failure> {
        let seen = match self.read(t).await? {
            Seen::Torrent(seen) => seen,
            Seen::Magnet(m) => return self.magnet(t, *m).await,
        };
        t.id.clone_from(&seen.planned.row.id);
        t.name.clone_from(&seen.planned.name);
        t.size = seen.planned.torrent.info.content_length();
        if self.is_here_already(t).await? {
            return self.save(t, Step::Here).await;
        }
        let folder = staging(&self.row.choices.destination, &t.id);
        let have = if t.step == Step::Placing {
            // Part of it may have its names already. All of it is checked once it is here.
            None
        } else {
            Some(self.copy(t, &seen, &folder).await?)
        };
        // As it is now that it has stopped there.
        let (seen, have) = match have {
            None => (seen, None),
            Some((mut have, in_place)) => {
                self.stop_there(t, &seen).await?;
                let now = match self.read(t).await? {
                    Seen::Torrent(now) => now,
                    Seen::Magnet(_) => return Err(self.gone()),
                };
                let before = (have, seen.placements.clone());
                have = self.copy_rest(&now, &folder, before, in_place).await?;
                self.save(t, Step::Placing).await?;
                (now, Some(have))
            }
        };
        // Stopping apitorrent waits for this.
        let _recording = self.core.inner.recording.read().await;
        self.stopping()?;
        self.progress.phase(text!("Starting it here"), 0);
        self.place(&seen, &folder).await?;
        self.start(t, *seen, have).await?;
        self.save(t, Step::Here).await
    }

    fn stopping(&self) -> Result<(), Failure> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        Ok(())
    }

    async fn save(&self, t: &mut MoveTorrentRow, step: Step) -> Result<(), Failure> {
        t.step = step;
        self.store(t).await
    }

    async fn store(&self, t: &MoveTorrentRow) -> Result<(), Failure> {
        let (id, t) = (self.row.id, t.clone());
        self.core
            .db(move |db| db.set_move_torrent(id, &t))
            .await
            .map_err(Failure::from)
    }

    /// Why something about the client didn't work, for the user.
    fn failed(&self, why: Text) -> Failure {
        if self.machine.connected() {
            Failure::Torrent(why)
        } else {
            Failure::Lost(why)
        }
    }

    fn gone(&self) -> Failure {
        Failure::Torrent(text!(
            "{client} on {name} doesn't have it any more",
            client = self.row.client,
            name = self.machine.name()
        ))
    }

    fn origin(&self) -> ImportOrigin {
        ImportOrigin {
            machine: Some(self.row.machine.to_string()),
            ..ImportOrigin::here(self.row.client, self.row.config_dir.clone())
        }
    }

    /// Read what the client says about it now.
    async fn read(&self, t: &MoveTorrentRow) -> Result<Seen, Failure> {
        let only = HashSet::from([t.source_id.clone()]);
        let mut state = clients::load_from(&self.host, &self.origin(), Some(only))
            .await
            .map_err(|e| self.failed(e))?;
        let Some(theirs) = state.torrents.first().cloned() else {
            return Err(self.gone());
        };
        let space = self.core.space(self.row.space)?;
        let first_position = self.core.next_queue_position(self.row.space);
        let choices = self.row.choices.clone();
        let i2p = crate::i2p::config(&self.core.settings()).is_some();
        let save = theirs
            .save_path
            .clone()
            .or_else(|| state.settings.download_location.clone())
            .ok_or_else(|| {
                Failure::Torrent(text!(
                    "{client} doesn't say where its files are",
                    client = self.row.client
                ))
            })?;
        tokio::task::spawn_blocking(move || {
            let destination = PathBuf::from(&choices.destination);
            let mut map = vec![(choices.base.clone(), choices.destination.clone())];
            if !Path::new(&import::remap(&save, &map)).starts_with(&destination) {
                // It isn't with the others (any more).
                map.push((save.clone(), choices.destination.clone()));
            }
            state.torrents.truncate(1);
            let mut plan = client_import::plan(
                &state,
                &Target {
                    space: space.id,
                    slug: &space.slug,
                    roots: &space.settings.storage_roots,
                    download_dir: &destination,
                    present: &HashSet::new(),
                    map: &map,
                    paused: false,
                    limits_per_torrent: false,
                    options: &choices.options,
                    first_position,
                    i2p,
                },
            );
            if let Some(m) = plan.magnets.pop() {
                return Ok(Seen::Magnet(Box::new(m)));
            }
            let Some(mut planned) = plan.torrents.pop() else {
                let why = plan.skipped.pop().map(|s| s.reason);
                return Err(Failure::Torrent(
                    why.unwrap_or_else(|| text!("it can't be read there")),
                ));
            };
            if let Some(to) = &planned.files.move_completed
                && !Path::new(&to.to).starts_with(&destination)
            {
                // A folder of the other machine's.
                planned.files.move_completed = None;
            }
            Ok(Seen::Torrent(Box::new(Copying::new(theirs, planned, save))))
        })
        .await
        .expect("import planner panicked")
    }

    /// Whether an earlier run got as far as adding it here.
    ///
    /// Fails when it is here for another reason.
    async fn is_here_already(&self, t: &MoveTorrentRow) -> Result<bool, Failure> {
        let elsewhere = {
            let torrents = self
                .core
                .inner
                .torrents
                .read()
                .expect("torrents lock poisoned");
            let pending = self
                .core
                .inner
                .pending
                .read()
                .expect("pending lock poisoned");
            let mut spaces = torrents.keys().chain(pending.keys());
            spaces.find(|k| k.id == t.id).map(|k| k.space)
        };
        let Some(space) = elsewhere else {
            return Ok(false);
        };
        if space != self.row.space {
            let slug = self.core.space(space)?.slug;
            return Err(Failure::Torrent(text!(
                "it is already in space {slug}",
                slug
            )));
        }
        let key = Key::new(space, t.id.clone());
        let imported = self.core.db(move |db| db.imported_one(&key)).await?;
        if imported.is_some_and(|r| r.origin == self.origin()) && t.stopped_at.is_some() {
            return Ok(true);
        }
        Err(Failure::Torrent(text!("it is already in this space")))
    }

    /// Copy what the client has of it, while it may still run there. Returns the pieces that
    /// are here, and whether they already were where they belong.
    async fn copy(
        &self,
        t: &MoveTorrentRow,
        first: &Copying,
        folder: &Path,
    ) -> Result<(Bitfield, bool), Failure> {
        if let Some(there) = first.unverifiable() {
            return Err(Failure::Torrent(text!(
                "its .torrent file lacks the hashes to check {count} of its pieces with",
                count = there
            )));
        }
        let save = PathBuf::from(&first.planned.row.save_path);
        let targets = first.targets();
        let (taken, of) = {
            let targets = targets.clone();
            blocking(move || {
                let taken = targets.iter().filter(|p| p.exists()).count();
                (taken, targets.len())
            })
            .await
        };
        if taken > 0 {
            if taken < of {
                return Err(Failure::Torrent(text!(
                    "{taken} of its {total} files are in {save} already. Move them away, or put the \
                     others there too",
                    taken,
                    total = of,
                    save = save.display()
                )));
            }
            self.progress
                .phase(text!("Checking the files that are here"), 0);
            let have = self.check(&first.in_place(folder), &first.pieces).await?;
            let wrong = first.pieces.count_ones() - have.count_ones();
            if wrong > 0 && first.says_what_it_has() {
                return Err(Failure::Torrent(text!(
                    "files with its names are in {save} already, and {wrong} of its pieces aren't \
                     right there. Move them away to have it copied",
                    save = save.display(),
                    wrong
                )));
            }
            return Ok((have, true));
        }

        let mut again: Option<Box<Copying>> = None;
        for attempt in 0.. {
            let seen = again.as_deref().unwrap_or(first);
            let ours = seen.staged(folder);
            let have = self.check(&ours, &seen.pieces).await?;
            self.room_for(seen, &have, &save).await?;
            let (theirs, found) = self.theirs(seen, folder).await?;
            let left: u64 = seen
                .pieces
                .iter_ones()
                .filter(|&p| !have.get(p))
                .map(|p| u64::from(seen.layout.piece_size(p)))
                .sum();
            self.progress.bytes_phase(text!("Copying"), left);
            self.progress.working_on(&t.name);
            let have = Mutex::new(have);
            let copied = |n| {
                self.progress.bytes(n);
                self.copied.fetch_add(n, Ordering::Relaxed);
            };
            let failed =
                fetch_all(&ours, &theirs, &seen.pieces, &have, &self.stop, &copied).await?;
            if failed.is_empty() || !seen.says_what_it_has() {
                return Ok((have.into_inner().expect("pieces lock poisoned"), false));
            }
            if attempt > 0 {
                return Err(self.damaged(seen, &found, failed.len()));
            }
            // Meanwhile it may have finished a file or moved it.
            again = Some(match self.read(t).await? {
                Seen::Torrent(now) => now,
                Seen::Magnet(_) => return Err(self.gone()),
            });
        }
        unreachable!("the second attempt returns")
    }

    /// Why some pieces the client says it has couldn't be copied.
    fn damaged(&self, seen: &Copying, found: &[Found], pieces: usize) -> Failure {
        let machine = self.machine.name();
        let wanted = seen.wanted_files();
        let missing = wanted.iter().filter(|&&i| found[i].is_none()).count();
        Failure::Torrent(if missing > 0 && missing == wanted.len() {
            text!(
                "its files aren't in {save} on {machine}",
                save = seen.save,
                machine
            )
        } else if missing > 0 {
            text!(
                "{missing} of its {wanted} files aren't in {save} on {machine}",
                missing,
                wanted = wanted.len(),
                save = seen.save,
                machine
            )
        } else {
            text!(
                "{pieces} of its pieces are damaged on {machine}, or this account may not read \
                 them. Check it in {client} there, then try again",
                pieces,
                machine,
                client = self.row.client
            )
        })
    }

    async fn check(&self, ours: &Arc<Ours>, pieces: &Bitfield) -> Result<Bitfield, Failure> {
        let (ours, pieces, stop) = (ours.clone(), pieces.clone(), self.stop.clone());
        Ok(blocking(move || ours.check(&pieces, &stop)).await?)
    }

    /// Whether what is still to be copied fits.
    async fn room_for(&self, seen: &Copying, have: &Bitfield, save: &Path) -> Result<(), Failure> {
        let needed: u64 = seen
            .pieces
            .iter_ones()
            .filter(|&p| !have.get(p))
            .map(|p| u64::from(seen.layout.piece_size(p)))
            .sum();
        let dir = save.to_path_buf();
        let free = blocking(move || storage::available(&dir)).await;
        let free = free.map_err(Failure::Torrent)?;
        if needed > free {
            return Err(Failure::Torrent(text!(
                "it needs {needed} more, and {save} has {free} free",
                needed = size(needed),
                save = save.display(),
                free = size(free)
            )));
        }
        Ok(())
    }

    /// Where its data is there.
    async fn theirs(&self, seen: &Copying, folder: &Path) -> Result<(Theirs, Vec<Found>), Failure> {
        let found = seen.look_for_files(&*self.machine).await.map_err(|e| {
            let lost = matches!(e, MachineError::Lost(_));
            let e = e.text();
            if lost {
                Failure::Lost(e)
            } else {
                Failure::Torrent(e)
            }
        })?;
        let parts = if seen.placements.contains(&Placement::Parts) {
            let torrent = &seen.planned.torrent;
            let to = folder.join("there");
            fetch_parts(&*self.machine, torrent, &seen.save, &seen.names, &to).await?
        } else {
            Vec::new()
        };
        let theirs = Theirs {
            machine: self.machine.clone(),
            files: found
                .iter()
                .map(|f| f.as_ref().map(|(path, _)| path.clone()))
                .collect(),
            parts,
        };
        Ok((theirs, found))
    }

    /// Stop it there, and write down first whether it ran.
    async fn stop_there(&self, t: &mut MoveTorrentRow, seen: &Copying) -> Result<(), Failure> {
        let running = !seen.theirs.paused && !seen.theirs.leftover;
        self.stop_in_client(t, running, seen.theirs.leftover).await
    }

    async fn stop_in_client(
        &self,
        t: &mut MoveTorrentRow,
        running: bool,
        leftover: bool,
    ) -> Result<(), Failure> {
        self.stopping()?;
        if t.stopped_at.is_some() {
            return Ok(());
        }
        self.progress.phase(
            text!("Stopping it in {client}", client = self.row.client),
            0,
        );
        if leftover {
            // The client doesn't list it.
            t.ran = Some(false);
        } else {
            let (origin, ids) = (self.origin(), [t.source_id.clone()]);
            let look = || clients::look(&self.host, &origin, &ids, self.login);
            let seen = look().await.map_err(|e| self.failed(e))?;
            // Without an answer from the client itself, its files say.
            let runs = seen.get(&t.source_id).copied().unwrap_or(running);
            if runs
                && clients::until_closed(&self.host, &origin, &ids)
                    .await
                    .contains(&t.source_id)
            {
                return Err(Failure::Torrent(text!(
                    "{client} is still fetching this magnet link's metadata, and can't stop that. \
                     Close it, or wait until it has the metadata",
                    client = self.row.client
                )));
            }
            let asked_before = t.ran == Some(true);
            t.ran = Some(asked_before || runs);
            self.store(t).await?;
            if let Err(e) = clients::pause(&self.host, &origin, &ids, self.login).await {
                let e = self.failed(e);
                if matches!(e, Failure::Torrent(_))
                    && let Ok(now) = look().await
                    && now.get(&t.source_id) == Some(&true)
                {
                    // Nothing changed there. If the user stops it, it stays stopped here.
                    t.ran = None;
                    self.store(t).await?;
                }
                return Err(e);
            }
        }
        t.stopped_at = Some(now_ms());
        self.store(t).await
    }

    /// Now that it has stopped there, copy the pieces it got since.
    async fn copy_rest(
        &self,
        now: &Copying,
        folder: &Path,
        (mut before, placements): (Bitfield, Vec<Placement>),
        in_place: bool,
    ) -> Result<Bitfield, Failure> {
        let ours = if in_place {
            now.in_place(folder)
        } else {
            now.staged(folder)
        };
        if now.placements != placements {
            // Other files are skipped there now: some bytes belong elsewhere.
            before = self.check(&ours, &before).await?;
        }
        if now.pieces.iter_ones().all(|p| before.get(p)) && before.is_full() {
            return self.finish(ours, before).await;
        }
        let (theirs, found) = self.theirs(now, folder).await?;
        let have = Mutex::new(before);
        self.progress
            .phase(text!("Copying what it got meanwhile"), 0);
        let quiet = |_| {};
        let failed = fetch_all(&ours, &theirs, &now.pieces, &have, &self.stop, &quiet).await?;
        if !failed.is_empty() {
            tracing::warn!(torrent = %now.planned.name, pieces = failed.len(), "the last pieces it got there aren't right; they count as missing");
        }
        let unsaved = now.maybe_unsaved(&found);
        fetch(&ours, &theirs, &unsaved, &have, 1, &self.stop, &quiet).await?;
        let have = have.into_inner().expect("pieces lock poisoned");
        self.finish(ours, have).await
    }

    async fn finish(&self, ours: Arc<Ours>, have: Bitfield) -> Result<Bitfield, Failure> {
        blocking(move || {
            ours.finish()?;
            ours.close();
            Ok::<_, io::Error>(have)
        })
        .await
        .map_err(|e| Failure::from(CopyError::Here(e)))
    }

    /// Give its files their names, and its part store its place. What an earlier run did
    /// already stays.
    async fn place(&self, seen: &Copying, folder: &Path) -> Result<(), Failure> {
        let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (i, to) in seen.paths().into_iter().enumerate() {
            if seen.placements[i] == Placement::Save && !seen.layout.files()[i].pad {
                moves.push((folder.join(i.to_string()), to));
            }
        }
        let parts = self.core.parts_path(&seen.planned.row.id);
        moves.push((folder.join("parts"), parts));
        let folder = folder.to_path_buf();
        let placed = blocking(move || {
            for (from, to) in moves {
                if from.exists() {
                    move_new(&from, &to, &|| false)
                        .map_err(|e| text!("couldn't put {to} in place", to = to.display(); e))?;
                }
            }
            clear(&folder);
            Ok::<_, Text>(())
        });
        placed.await.map_err(Failure::Torrent)
    }

    /// Add it here: started if it ran there.
    async fn start(
        &self,
        t: &MoveTorrentRow,
        seen: Copying,
        have: Option<Bitfield>,
    ) -> Result<(), Failure> {
        let Copying {
            mut planned,
            placements,
            names,
            layout,
            ..
        } = seen;
        // Pieces only in the part store of a skipped file count too.
        let have = have.filter(|h| h.len() == layout.piece_count());
        planned.row.have = have.as_ref().map(|h| h.as_bytes().to_vec());
        planned.have = have;
        planned.row.paused = t.ran != Some(true);
        planned.there = There::running(t.ran == Some(true));
        planned.row.file_paths = Some(serde_json::to_string(&names).expect("paths serialize"));
        planned.file_paths = Some(names);
        planned.row.placements = Some(placements.iter().map(|&p| placement_to_byte(p)).collect());
        let mut imported = client_import::imported_row(
            &planned.row,
            &planned.client_id,
            &self.origin(),
            t.stopped_at,
            planned.leftover,
            planned.there,
            &self.choices(),
        );
        imported.taken_over_at = t.stopped_at;
        // Its files are apitorrent's own copy: the other client has nothing to say about it.
        imported.released_at = Some(now_ms());
        self.core
            .add_moved(planned, imported, placements)
            .await
            .map_err(Failure::from)
    }

    fn choices(&self) -> ImportChoices {
        let c = &self.row.choices;
        ImportChoices {
            path_map: vec![(c.base.clone(), c.destination.clone())],
            options: c.options.clone(),
            skipped: Vec::new(),
        }
    }

    /// A magnet link without its metadata has no files: it only stops there and starts here.
    async fn magnet(&self, t: &mut MoveTorrentRow, m: PlannedMagnet) -> Result<(), Failure> {
        t.id.clone_from(&m.row.id);
        t.name.clone_from(&m.name);
        if self.is_here_already(t).await? {
            return self.save(t, Step::Here).await;
        }
        self.stop_in_client(t, m.there == There::Running, false)
            .await?;
        let ran = t.ran == Some(true);
        let added = AddTorrentRequest {
            save_path: Some(m.row.save_path.clone()),
            paused: !ran,
            label: m.row.label.clone(),
            tags: m.row.tags.clone(),
            ..AddTorrentRequest::new(AddSource::Magnet { uri: m.uri.clone() })
        };
        let id = self.core.add(self.row.space, added).await?;
        let row = crate::db::TorrentRow {
            id,
            paused: !ran,
            ..m.row
        };
        let mut imported = client_import::imported_row(
            &row,
            &m.client_id,
            &self.origin(),
            t.stopped_at,
            false,
            There::running(ran),
            &self.choices(),
        );
        imported.taken_over_at = t.stopped_at;
        imported.released_at = Some(now_ms());
        self.core.record_imported(imported, row.added_at).await;
        self.save(t, Step::Here).await
    }
}

/// Remove what is left of a torrent's folder once its files have their names, and the folder
/// for all of them when it was the last.
fn clear(folder: &Path) {
    let there = folder.join("there");
    if there.exists()
        && let Err(e) = std::fs::remove_dir_all(&there)
    {
        tracing::warn!(dir = %there.display(), error = %e, "couldn't remove it");
    }
    // Only when they are empty.
    let _ = std::fs::remove_dir(folder);
    if let Some(all) = folder.parent() {
        let _ = std::fs::remove_dir(all);
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("a step of a move panicked")
}

/// `1.5 GB`.
#[allow(clippy::cast_precision_loss, reason = "rounded for reading")]
pub(super) fn size(bytes: u64) -> String {
    let units = ["kB", "MB", "GB", "TB", "PB"];
    let mut n = bytes as f64 / 1000.0;
    let mut unit = 0;
    while n >= 1000.0 && unit + 1 < units.len() {
        n /= 1000.0;
        unit += 1;
    }
    format!("{n:.1} {}", units[unit])
}

impl Copying {
    fn new(theirs: ClientTorrent, planned: PlannedTorrent, save: String) -> Self {
        let info = &planned.torrent.info;
        let layout = Layout::from_info(info);
        let count = layout.piece_count();
        let says = planned.have.clone();
        let has = |p: u32| says.as_ref().is_none_or(|h| h.get(p));
        let priorities = planned.row.file_priorities.clone().unwrap_or_default();
        let whole = |i: usize| layout.file_pieces(i).all(has);
        // A skipped file is kept as one only when all of it is there. Otherwise it is only
        // what the pieces it shares with others need of it.
        let placements: Vec<Placement> = (0..layout.files().len())
            .map(|i| {
                let skipped = priorities.get(i) == Some(&0);
                if skipped && !(says.is_some() && whole(i)) {
                    Placement::Parts
                } else {
                    Placement::Save
                }
            })
            .collect();
        let mut pieces = Bitfield::new(count);
        for p in (0..count).filter(|&p| has(p)) {
            let size = layout.piece_size(p) as usize;
            let mut segments = layout.segments(layout.piece_offset(p), size).into_iter();
            if segments.any(|s| !s.pad && placements[s.file] == Placement::Save) {
                pieces.set(p);
            }
        }
        let mut names: Vec<Vec<String>> = planned
            .file_paths
            .clone()
            .unwrap_or_else(|| info.files.iter().map(|f| f.path.clone()).collect());
        if let Some(ending) = &planned.files.unfinished_ending {
            for (i, name) in names.iter_mut().enumerate() {
                if says.is_some()
                    && whole(i)
                    && let Some(last) = name.last_mut()
                    && let Some(finished) = crate::files::finished_name(last, ending)
                {
                    *last = finished.to_owned();
                }
            }
        }
        Self {
            theirs,
            planned,
            save,
            layout,
            placements,
            names,
            pieces,
        }
    }

    /// Whether the client says which pieces it has.
    fn says_what_it_has(&self) -> bool {
        self.planned.have.is_some()
    }

    fn staged(&self, folder: &Path) -> Arc<Ours> {
        let torrent = &self.planned.torrent;
        Arc::new(Ours::in_folder(torrent, folder, self.placements.clone()))
    }

    /// With its files where they belong already.
    fn in_place(&self, folder: &Path) -> Arc<Ours> {
        Arc::new(Ours::at(
            &self.planned.torrent,
            Path::new(&self.planned.row.save_path),
            &self.names,
            folder,
            self.placements.clone(),
        ))
    }

    /// Every file's path here.
    fn paths(&self) -> Vec<PathBuf> {
        paths_in(Path::new(&self.planned.row.save_path), &self.names)
    }

    /// The files that are kept as such and have bytes.
    fn wanted_files(&self) -> Vec<usize> {
        let files = self.layout.files().iter().enumerate();
        files
            .filter(|(i, f)| self.placements[*i] == Placement::Save && !f.pad && f.length > 0)
            .map(|(i, _)| i)
            .collect()
    }

    /// Their paths here.
    fn targets(&self) -> Vec<PathBuf> {
        let paths = self.paths();
        let wanted = self.wanted_files().into_iter();
        wanted.map(|i| paths[i].clone()).collect()
    }

    /// How many pieces can't be checked, if any.
    fn unverifiable(&self) -> Option<usize> {
        let hashes = PieceHashes::new(&self.planned.torrent);
        let n = self.pieces.iter_ones().filter(|&p| !hashes.can_verify(p));
        Some(n.count()).filter(|&n| n > 0)
    }

    /// The missing pieces of files that were written after the client saved which it has.
    fn maybe_unsaved(&self, found: &[Found]) -> Bitfield {
        let mut out = Bitfield::new(self.layout.piece_count());
        for i in self.wanted_files() {
            let written = found[i].as_ref().and_then(|(_, stat)| stat.modified);
            let saved = self.theirs.saved_at;
            if matches!((written, saved), (Some(w), Some(s)) if w <= s) {
                continue;
            }
            for p in self.layout.file_pieces(i).filter(|&p| !self.pieces.get(p)) {
                out.set(p);
            }
        }
        out
    }

    /// Where each file is there. Clients name files a little differently, and the name a
    /// client saved can be older than the one the file got once finished.
    async fn look_for_files(&self, machine: &dyn Machine) -> Result<Vec<Found>, MachineError> {
        let torrent: &Torrent = &self.planned.torrent;
        let saved = self.planned.file_paths.as_ref();
        let native = |case_insensitive| {
            let naming = Naming::Native { case_insensitive };
            torrent.info.paths(naming).unwrap_or_default()
        };
        let layouts = [
            saved.cloned().unwrap_or_default(),
            self.names.clone(),
            native(false),
            native(true),
        ];
        let folders = std::iter::once(&self.save).chain(&self.theirs.move_completed);
        let folders: Vec<&str> = folders.map(|f| f.trim_end_matches('/')).collect();
        let candidates = (0..self.layout.files().len()).map(|i| {
            let mut out: Vec<String> = Vec::new();
            let file = &self.layout.files()[i];
            if file.pad || file.length == 0 {
                return out;
            }
            for folder in &folders {
                for name in layouts.iter().filter_map(|l| l.get(i)) {
                    let path = format!("{folder}/{}", name.join("/"));
                    if !out.contains(&path) {
                        out.push(path);
                    }
                }
            }
            out
        });
        stream::iter(candidates)
            .map(|paths| async move {
                for path in paths {
                    match machine.stat(&path).await {
                        Ok(Some(stat)) if stat.kind == Kind::File => {
                            return Ok(Some((path, stat)));
                        }
                        Ok(_) | Err(MachineError::NotThere(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(None)
            })
            .buffered(LOOKS)
            .try_collect()
            .await
    }
}
