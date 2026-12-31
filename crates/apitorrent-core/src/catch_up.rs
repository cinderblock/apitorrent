//! Picking up what another client did with a torrent between its import and its take-over.
//!
//! An import can leave a torrent with the client it came from for as long as the user likes,
//! and that client may download more of it, finish it, rename its files or move them. Once it
//! has stopped the torrent for good (see [`crate::clients`]), and before anything here
//! touches the files, its saved state is read again and compared with what the import
//! recorded:
//!
//! - The files are where most of them are found: where the client says now, where it moves
//!   completed ones, or where they were at the import.
//! - The pieces are those the client saved. It saves them every few minutes at best, so when
//!   it may have more of an unfinished torrent than it saved, the missing pieces are checked
//!   on disk. Pieces it did save aren't, and a complete torrent isn't checked at all.
//! - A magnet link whose metadata it got since becomes that torrent.
//!
//! A torrent nothing happened to costs a comparison.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::storage::Placement;
use apitorrent_import::files::Files;
use apitorrent_import::{ClientSettings, ClientState, ClientTorrent, Which};
use apitorrent_metainfo::Torrent;
use apitorrent_types::spaces::Space;
use apitorrent_types::{ImportOptions, ImportOrigin, TorrentLimits};
use serde::{Deserialize, Serialize};

use crate::client_import::{self, PlannedTorrent, Target};
use crate::db::{CaughtUp, Completed, ImportedRow};
use crate::files::FileOptions;
use crate::{Core, CoreError, Key, Spawn, SwarmResume, clients, import};

/// How far behind its files a client's saved state can be: the clients save every few
/// minutes (rTorrent every 20), and one file can hold state of different ages.
const SAVED_LATE: Duration = Duration::from_hours(1);

/// What an import was told, kept to read its torrents again the same way.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportChoices {
    pub path_map: Vec<(String, String)>,
    pub options: ImportOptions,
    /// The files of this torrent that were skipped.
    pub skipped: Vec<u32>,
}

/// What a client saved about some of its torrents, by its ids.
pub(crate) struct Saved {
    settings: ClientSettings,
    torrents: HashMap<String, ClientTorrent>,
}

impl Saved {
    /// What `origin`'s files say about `ids`. `None` when they can't be read: its folder may
    /// be gone.
    pub(crate) async fn read(origin: ImportOrigin, ids: Vec<String>) -> Option<Self> {
        tokio::task::spawn_blocking(move || {
            let ids: HashSet<String> = ids.into_iter().collect();
            match clients::load_some(&origin, Which::These(&ids)) {
                Ok(state) => Some(Self {
                    settings: state.settings,
                    torrents: state
                        .torrents
                        .into_iter()
                        .map(|t| (t.id.to_ascii_lowercase(), t))
                        .collect(),
                }),
                Err(e) => {
                    tracing::warn!(client = %origin.client, dir = %origin.config_dir, error = %e, "couldn't read what it saved; going by what it had at the import");
                    None
                }
            }
        })
        .await
        .expect("client reader panicked")
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ClientTorrent> {
        self.torrents.get(id)
    }
}

/// Whether any of `files` was written to since a client saved which pieces it had, or
/// shortly before. Without knowing when it did, they may have been.
pub(crate) fn written_since(saved_at: Option<SystemTime>, files: &[PathBuf]) -> bool {
    let Some(saved_at) = saved_at else {
        return true;
    };
    let since = saved_at
        .checked_sub(SAVED_LATE)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    files
        .iter()
        .any(|f| Files::here().written_at(f).is_some_and(|at| at > since))
}

/// Where a torrent's files are: a folder, and each file's path in it.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    save_path: PathBuf,
    names: Vec<Vec<String>>,
}

impl Place {
    fn paths(&self) -> Vec<PathBuf> {
        paths_in(&self.save_path, &self.names)
    }

    /// With the names files have on disk, when some have lost the `ending` of an unfinished
    /// one, and how many of the files are there.
    fn on_disk(mut self, torrent: &Torrent, ending: Option<&str>) -> (usize, Self) {
        let mut there = 0;
        let files = torrent.info.files.iter();
        for (f, name) in files.zip(&mut self.names) {
            if f.is_pad() || f.length == 0 {
                continue;
            }
            let at = |name: &[String]| name.iter().fold(self.save_path.clone(), |p, c| p.join(c));
            if at(name).exists() {
                there += 1;
                continue;
            }
            let mut own = name.clone();
            if let Some(last) = own.last_mut()
                && let Some(ending) = ending
                && let Some(finished) = crate::files::finished_name(last, ending)
            {
                *last = finished.to_owned();
                if at(&own).exists() {
                    there += 1;
                    *name = own;
                }
            }
        }
        (there, self)
    }
}

/// Where files named `names` are in `save_path`.
pub(crate) fn paths_in(save_path: &Path, names: &[Vec<String>]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|n| n.iter().fold(save_path.to_path_buf(), |p, c| p.join(c)))
        .collect()
}

/// What apitorrent has recorded about a torrent.
struct Here {
    torrent: Arc<Torrent>,
    place: Place,
    /// `None` while they are being checked.
    have: Option<Bitfield>,
    ending: Option<String>,
    /// Completed files were moved here: apitorrent had it before, and knows best where its
    /// files are.
    moved_files: bool,
}

/// What its client has about it now, planned as the import planned it.
struct There {
    planned: PlannedTorrent,
    place: Place,
    /// Where the client moves it when it completes, with the names it has there.
    completed: Option<Place>,
    saved_at: Option<SystemTime>,
}

impl There {
    fn read(
        origin: &ImportOrigin,
        settings: ClientSettings,
        theirs: ClientTorrent,
        choices: &ImportChoices,
        key: &Key,
        download_dir: &Path,
    ) -> Option<Self> {
        let (move_completed, saved_at) = (theirs.move_completed.clone(), theirs.saved_at);
        let renamed = theirs.renamed.clone();
        let state = ClientState {
            torrents: vec![theirs],
            settings,
            ..ClientState::new(origin.client)
        };
        let target = Target {
            space: key.space,
            slug: "",
            // Places outside the space's roots are left out later, where that can be told.
            roots: &[],
            download_dir,
            present: &HashSet::new(),
            map: &choices.path_map,
            paused: true,
            limits_per_torrent: false,
            options: &choices.options,
            first_position: 0,
            // The torrent is here already, on networks of its own.
            i2p: false,
        };
        let planned = client_import::plan(&state, &target).torrents.pop()?;
        let files = &planned.torrent.info.files;
        let own = || files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        let place = Place {
            save_path: PathBuf::from(&planned.row.save_path),
            names: planned.file_paths.clone().unwrap_or_else(own),
        };
        let completed = move_completed
            .as_deref()
            .map(|to| PathBuf::from(import::remap(to, &choices.path_map)))
            .filter(|to| to.is_absolute())
            .map(|to| Place {
                names: import::file_layout(&planned.torrent, &to, &renamed).unwrap_or_else(own),
                save_path: to,
            });
        Some(Self {
            planned,
            place,
            completed,
            saved_at,
        })
    }
}

/// A torrent as it is now, from both accounts of it.
#[derive(Debug)]
struct Now {
    place: Place,
    /// `None` to check all of it.
    have: Option<Bitfield>,
    check_missing: bool,
    /// Why starting it would lose what there is of it.
    missing: Option<Text>,
}

/// `ran` says whether the client was running it until just now.
fn compare(here: &Here, there: Option<&There>, ran: bool, slug: &str, roots: &[String]) -> Now {
    let torrent = &here.torrent;
    let mut places = Vec::new();
    let mut outside = None;
    if let Some(t) = there.filter(|_| !here.moved_files) {
        let ending = t.planned.files.unfinished_ending.as_deref();
        for place in std::iter::once(&t.place).chain(&t.completed) {
            let found = place.clone().on_disk(torrent, ending);
            if client_import::root_of(roots, &place.save_path).is_some() {
                places.push(found);
            } else if found.0 > 0 {
                outside.get_or_insert(place.save_path.clone());
            }
        }
    }
    places.push(here.place.clone().on_disk(torrent, here.ending.as_deref()));
    // The most files; the first of those that have as many.
    let most = places.iter().map(|(n, _)| *n).max().unwrap_or(0);
    let place = places
        .into_iter()
        .find_map(|(n, p)| (n == most).then_some(p))
        .expect("there is always where it was");

    let saved = there.and_then(|t| t.planned.have.clone());
    let (have, unsure) = match (saved, &here.have) {
        (Some(saved), ours) => {
            // Pieces only known here may have gone bad there since.
            let more_here = ours
                .as_ref()
                .is_some_and(|o| o.iter_ones().any(|p| !saved.get(p)));
            (Some(saved), more_here)
        }
        (None, ours) => (ours.clone(), true),
    };
    let saved_at = there.and_then(|t| t.saved_at);
    let check_missing = have.as_ref().is_some_and(|h| !h.is_full())
        && (ran || unsure || written_since(saved_at, &place.paths()));
    let lost = most == 0 && !here.moved_files && have.as_ref().is_some_and(|h| !h.none_set());
    let missing = lost.then(|| {
        if let Some(at) = outside {
            text!(
                "it is in {folder} now, outside space {space}'s storage roots",
                folder = at.display(),
                space = slug
            )
        } else {
            text!(
                "none of its files are in {folder}",
                folder = place.save_path.display()
            )
        }
    });
    Now {
        place,
        have,
        check_missing,
        missing,
    }
}

/// [`compare`], off the async runtime: it looks for files.
async fn compared(
    here: Here,
    there: Option<There>,
    ran: bool,
    space: &Space,
) -> (Here, Option<There>, Now) {
    let (slug, roots) = (space.slug.clone(), space.settings.storage_roots.clone());
    tokio::task::spawn_blocking(move || {
        let now = compare(&here, there.as_ref(), ran, &slug, &roots);
        (here, there, now)
    })
    .await
    .expect("looking for a torrent's files panicked")
}

/// What to start a torrent's swarm again with.
struct Restart {
    place: Place,
    have: Option<Bitfield>,
    check_missing: bool,
    priorities: Vec<u8>,
    files: FileOptions,
}

impl Core {
    /// Take one torrent over, once the client it came from has stopped it: pick up what that
    /// client did with it since the import, then mark it as apitorrent's. `saved` is what the
    /// client's files say now, and `ran` whether it ran the torrent until just now.
    ///
    /// Returns why it was left waiting, when there is a reason to: only with
    /// `unless_missing`, when none of its files can be found.
    pub(crate) async fn finish_take_over(
        &self,
        key: &Key,
        saved: Option<&Saved>,
        ran: bool,
        at: i64,
        unless_missing: bool,
    ) -> Result<Option<Text>, CoreError> {
        let _turn = self.inner.catching_up.lock().await;
        let k = key.clone();
        let row = self
            .db(move |db| db.imported_one(&k))
            .await?
            .ok_or(CoreError::NotFound)?;
        if row.taken_over_at.is_some() {
            return Ok(None); // Meanwhile, by another request.
        }
        let missing = self.catch_up(&row, saved, ran).await?;
        if unless_missing && missing.is_some() {
            return Ok(missing);
        }
        self.mark_taken_over(key, at).await?;
        Ok(None)
    }

    /// The client a torrent was taken over from ran it again, and has stopped it: look for
    /// pieces it may have downloaded.
    pub(crate) async fn check_missing(&self, key: &Key) -> Result<(), CoreError> {
        let _turn = self.inner.catching_up.lock().await;
        let (here, priorities, files) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = torrents.get(key) else {
                return Ok(()); // A magnet link.
            };
            (
                e.handle.clone(),
                e.file_priorities.clone(),
                (Self::place_of(e), e.files.clone()),
            )
        };
        // While it is checking, all of it is read anyway.
        let Some(have) = here.have().await.filter(|h| !h.is_full()) else {
            return Ok(());
        };
        if !self.is_primary(key) {
            return Ok(());
        }
        let restart = Restart {
            place: files.0,
            have: Some(have),
            check_missing: true,
            priorities,
            files: files.1,
        };
        self.restart_swarm(key, restart, Extra::default()).await
    }

    /// Returns why starting it would lose what there is of it, if it would.
    async fn catch_up(
        &self,
        row: &ImportedRow,
        saved: Option<&Saved>,
        ran: bool,
    ) -> Result<Option<Text>, CoreError> {
        let key = &row.key;
        let theirs = saved.and_then(|s| Some((s, s.get(row.source_id())?)));
        let choices = row.choices();
        let space = self.space(key.space)?;
        let there = match theirs {
            // A magnet link still: nothing was downloaded.
            Some((_, t)) if t.torrent.is_empty() => None,
            Some((s, t)) => {
                let (origin, settings, t) = (row.origin.clone(), s.settings.clone(), t.clone());
                let (choices, key) = (choices.clone(), key.clone());
                let download_dir = self.download_dir(key.space);
                tokio::task::spawn_blocking(move || {
                    There::read(&origin, settings, t, &choices, &key, &download_dir)
                })
                .await
                .expect("import planner panicked")
            }
            None => None,
        };
        let is_magnet = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key);
        if is_magnet {
            return match there {
                Some(t) => self.metadata_from(row, t, ran, &space).await,
                None => Ok(None),
            };
        }

        let (handle, mut here, priorities, files) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            let here = Here {
                torrent: e.torrent.clone(),
                place: Self::place_of(e),
                have: None,
                ending: e.files.unfinished_ending.clone(),
                moved_files: !e.files.moved.is_empty(),
            };
            (
                e.handle.clone(),
                here,
                e.file_priorities.clone(),
                e.files.clone(),
            )
        };
        here.have = handle.have().await;
        let (here, there, now) = compared(here, there, ran, &space).await;
        let extra = there.as_ref().map(Extra::from).unwrap_or_default();

        // Files that were skipped at the import, and chosen there since.
        let mut wanted = priorities.clone();
        if let Some(theirs) = there
            .as_ref()
            .and_then(|t| t.planned.row.file_priorities.as_ref())
        {
            for &i in &choices.skipped {
                let i = i as usize;
                if let (Some(w), Some(&t)) = (wanted.get_mut(i), theirs.get(i))
                    && *w == 0
                {
                    *w = t;
                }
            }
        }
        let gained = now.have.as_ref().is_some_and(|have| {
            here.have
                .as_ref()
                .is_none_or(|ours| have.iter_ones().any(|p| !ours.get(p)))
        });
        let unchanged = now.place == here.place
            && wanted == priorities
            && !now.check_missing
            && !gained
            && !(ran && here.have.is_none());
        if unchanged {
            self.note_there(key, extra).await?;
            return Ok(now.missing);
        }
        tracing::info!(
            torrent = %key,
            client = %row.origin.client,
            at = %now.place.save_path.display(),
            checking = now.check_missing || now.have.is_none(),
            "picking up what the other client did with it since the import"
        );
        let ending = there
            .and_then(|t| t.planned.files.unfinished_ending)
            .or(files.unfinished_ending.clone())
            .filter(|ending| {
                let mut last = now.place.names.iter().filter_map(|n| n.last());
                last.any(|n| n.ends_with(ending.as_str()))
            });
        let mut files = FileOptions {
            unfinished_ending: ending,
            ..files
        };
        if gained && now.have.is_some() {
            // Completed there: no setting here moves it.
            files.leave_complete(&here.torrent, &wanted, now.have.as_ref());
        }
        let restart = Restart {
            place: now.place,
            have: now.have,
            check_missing: now.check_missing,
            priorities: wanted,
            files,
        };
        self.restart_swarm(key, restart, extra).await?;
        Ok(now.missing)
    }

    fn place_of(e: &crate::Entry) -> Place {
        let own = || {
            let files = &e.torrent.info.files;
            files.iter().map(|f| f.path.clone()).collect()
        };
        Place {
            save_path: e.save_path.clone(),
            names: e.file_paths.clone().unwrap_or_else(|| {
                e.torrent
                    .info
                    .paths(crate::naming_from_byte(e.naming))
                    .unwrap_or_else(|_| own())
            }),
        }
    }

    /// What the other client counted, where nothing else about the torrent changed.
    async fn note_there(&self, key: &Key, extra: Extra) -> Result<(), CoreError> {
        let changed = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            let before = (e.downloaded_base, e.uploaded_base, e.completed);
            extra.apply(e);
            let after = (e.downloaded_base, e.uploaded_base, e.completed);
            (before != after).then_some(after)
        };
        self.seeded_there(key, extra.seed_ms);
        if let Some((down, up, completed)) = changed {
            let k = key.clone();
            self.db(move |db| db.set_counted(&k, down, up, completed))
                .await?;
            self.refresh_one(key);
        }
        Ok(())
    }

    /// Seeding time is saved with the resume state.
    fn seeded_there(&self, key: &Key, seed_ms: u64) {
        let mut seeding = self.inner.seeding.lock().expect("seeding lock poisoned");
        let s = seeding.entry(key.clone()).or_default();
        s.seed_ms = s.seed_ms.max(seed_ms);
    }

    /// Record where a torrent's files are and what is known of them, and start its swarm
    /// again with that. An entry that isn't its swarm's primary only has its files' places
    /// recorded.
    async fn restart_swarm(&self, key: &Key, r: Restart, extra: Extra) -> Result<(), CoreError> {
        let primary = self.is_primary(key);
        let (handle, row, others) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            let mut others: Vec<(Key, i64)> = torrents
                .iter()
                .filter(|(k, _)| k.id == key.id && *k != key)
                .map(|(k, x)| (k.clone(), x.added_at))
                .collect();
            others.sort_by_key(|(k, at)| (*at, k.space));
            let (down, up) = extra.totals(e.downloaded_base, e.uploaded_base);
            let row = CaughtUp {
                key: key.clone(),
                save_path: r.place.save_path.to_string_lossy().into_owned(),
                held_path: None,
                file_paths: Some(serde_json::to_string(&r.place.names).expect("paths serialize")),
                file_options: (r.files != FileOptions::default())
                    .then(|| serde_json::to_string(&r.files).expect("file options serialize")),
                file_priorities: r.priorities.clone(),
                // Stopped before the check is done, it is all checked at the next start:
                // this would say there is nothing more.
                have: r
                    .have
                    .as_ref()
                    .filter(|_| !r.check_missing)
                    .map(|h| h.as_bytes().to_vec()),
                downloaded_total: down,
                uploaded_total: up,
                completed: extra.completed(e.completed),
            };
            (e.handle.clone(), row, others)
        };
        let held = self.held_path_at(key, &r.place.save_path).await?;
        let row = CaughtUp {
            held_path: Some(held.to_string_lossy().into_owned()),
            ..row
        };
        self.db(move |db| db.catch_up(&row)).await?;

        let resume = if primary {
            let h = handle.clone();
            let mut placements = tokio::task::spawn_blocking(move || h.placements())
                .await
                .expect("placements task panicked");
            // A file chosen since is where the other client put it.
            for (p, &wanted) in placements.iter_mut().zip(&r.priorities) {
                if wanted > 0 && *p == Placement::Parts {
                    *p = Placement::Save;
                }
            }
            Some(SwarmResume {
                held_path: held,
                have: r.have,
                check_missing: r.check_missing,
                placements,
                linked: handle.linked(),
            })
        } else {
            None
        };
        // Nothing else moves its files or removes it meanwhile.
        let moving = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            std::mem::replace(&mut e.moving, true)
        };
        if primary {
            handle.shutdown().await;
        }
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            extra.apply(e);
            e.save_path = r.place.save_path;
            e.file_paths = Some(r.place.names);
            e.files = r.files;
            e.file_priorities = r.priorities;
            e.placed.iter_mut().for_each(|p| *p = false);
        }
        self.seeded_there(key, extra.seed_ms);
        self.restart_after_move(key, primary, &others, resume);
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.moving = moving;
        }
        if !primary {
            self.sync_priorities(&key.id).await;
        }
        self.sync_file_handling(&key.id).await;
        self.refresh_one(key);
        Ok(())
    }

    /// Where a torrent saved under `save_path` keeps held files: where it has them already,
    /// if it does.
    async fn held_path_at(&self, key: &Key, save_path: &Path) -> Result<PathBuf, CoreError> {
        let k = key.clone();
        let recorded = self.db(move |db| db.held_path(&k)).await?;
        let (data, save, id) = (
            self.inner.config.data_dir.clone(),
            save_path.to_path_buf(),
            key.id.clone(),
        );
        Ok(tokio::task::spawn_blocking(move || {
            recorded
                .map(PathBuf::from)
                .filter(|held| held.exists())
                .unwrap_or_else(|| crate::held_path_for(&data, &save, &id))
        })
        .await
        .expect("held path probe panicked"))
    }

    /// The other client got a magnet link's metadata since the import: the torrent takes the
    /// link's place, with what was set on it here.
    async fn metadata_from(
        &self,
        row: &ImportedRow,
        there: There,
        ran: bool,
        space: &Space,
    ) -> Result<Option<Text>, CoreError> {
        let key = &row.key;
        let here = Here {
            torrent: there.planned.torrent.clone(),
            // The link's folder says nothing about where the client put the files.
            place: there.place.clone(),
            have: None,
            ending: there.planned.files.unfinished_ending.clone(),
            moved_files: false,
        };
        let roots = &space.settings.storage_roots;
        let (_, there, now) = compared(here, Some(there), ran, space).await;
        let there = there.expect("given");
        if client_import::root_of(roots, &now.place.save_path).is_none() {
            // Left as a link: it downloads where it was going to.
            return Ok(Some(text!(
                "it is in {folder} now, outside space {space}'s storage roots",
                folder = now.place.save_path.display(),
                space = space.slug
            )));
        }
        let extra = Extra::from(&there);
        let PlannedTorrent {
            torrent,
            row: planned,
            limits,
            seed,
            mut files,
            ..
        } = there.planned;
        if files
            .move_completed
            .as_ref()
            .is_some_and(|m| client_import::root_of(roots, Path::new(&m.to)).is_none())
        {
            files.move_completed = None;
        }
        let held_path = self.held_path_at(key, &now.place.save_path).await?;
        let Some(link) = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
            .map(|p| crate::PendingSnapshot {
                imported: true,
                network: p.network,
                held_path: held_path.clone(),
                paused: p.paused,
                forced: p.forced,
                unwanted: p.unwanted,
                label: p.label.clone(),
                tags: p.tags.clone(),
                added_at: p.added_at,
                queue_position: p.queue_position,
                limits: if p.limits == TorrentLimits::default() {
                    limits
                } else {
                    p.limits
                },
                files: if p.files == FileOptions::default() {
                    files
                } else {
                    p.files.clone()
                },
            })
        else {
            return Ok(None); // Removed meanwhile.
        };
        tracing::info!(torrent = %key, client = %row.origin.client, "the other client got its metadata since the import");
        let priorities = planned.file_priorities.unwrap_or_default();
        let (down, up) = extra.totals(0, 0);
        let caught_up = CaughtUp {
            key: key.clone(),
            save_path: now.place.save_path.to_string_lossy().into_owned(),
            held_path: Some(held_path.to_string_lossy().into_owned()),
            file_paths: Some(serde_json::to_string(&now.place.names).expect("paths serialize")),
            file_options: (link.files != FileOptions::default())
                .then(|| serde_json::to_string(&link.files).expect("file options serialize")),
            file_priorities: priorities.clone(),
            have: now
                .have
                .as_ref()
                .filter(|_| !now.check_missing)
                .map(|h| h.as_bytes().to_vec()),
            downloaded_total: down,
            uploaded_total: up,
            completed: extra.completed(Completed::NotYet),
        };
        let completed = caught_up.completed;
        let l = link.limits;
        self.db(move |db| {
            db.set_metadata(
                &caught_up.key,
                &planned.torrent,
                &planned.name,
                planned.info_hash_v1.as_deref(),
                planned.info_hash_v2.as_deref(),
                &caught_up.file_priorities,
            )?;
            db.set_limits(
                &caught_up.key,
                l.download_rate,
                l.upload_rate,
                l.max_connections,
                l.upload_slots,
            )?;
            db.catch_up(&caught_up)
        })
        .await?;
        self.inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .entry(key.clone())
            .or_insert(seed);
        self.spawn_entry(Spawn {
            key: key.clone(),
            peers: Vec::new(),
            tracker_session: None,
            trackers: torrent.trackers.clone(),
            network: link.network,
            torrent,
            save_path: now.place.save_path,
            held_path: link.held_path,
            have: now.have,
            check_missing: now.check_missing,
            placements: None,
            paused: link.paused,
            file_priorities: priorities,
            unwanted: link.unwanted,
            label: link.label,
            tags: link.tags,
            added_at: link.added_at,
            completed,
            totals: (down, up),
            queue_position: link.queue_position,
            limits: link.limits,
            queued: !link.paused && self.queue_limited(),
            naming: 0,
            linked: Vec::new(),
            file_paths: Some(now.place.names),
            files: link.files,
        })
        .await?;
        self.inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .remove(key);
        self.mark_forced(key, link.forced);
        self.show_imported(row);
        Ok(now.missing)
    }
}

/// What the other client counted: the larger of its numbers and those here stand.
#[derive(Debug, Clone, Copy, Default)]
struct Extra {
    downloaded: u64,
    uploaded: u64,
    seed_ms: u64,
    completed: Option<i64>,
}

impl From<&There> for Extra {
    fn from(t: &There) -> Self {
        let p = &t.planned;
        Self {
            downloaded: p.row.downloaded_total,
            uploaded: p.row.uploaded_total,
            seed_ms: p.seed.seed_ms,
            completed: p.row.completed.at(),
        }
    }
}

impl Extra {
    fn totals(self, downloaded: u64, uploaded: u64) -> (u64, u64) {
        (downloaded.max(self.downloaded), uploaded.max(self.uploaded))
    }

    fn completed(self, here: Completed) -> Completed {
        match (here, self.completed) {
            (Completed::At(_), _) | (_, None) => here,
            (_, Some(at)) => Completed::At(at),
        }
    }

    fn apply(self, e: &mut crate::Entry) {
        (e.downloaded_base, e.uploaded_base) = self.totals(e.downloaded_base, e.uploaded_base);
        e.completed = self.completed(e.completed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_written_around_the_last_save_count_as_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.bin");
        std::fs::write(&file, "a").unwrap();
        let written = Files::here().written_at(&file).unwrap();
        let files = [file, dir.path().join("not there")];
        assert!(written_since(None, &files), "nobody knows");
        assert!(written_since(
            Some(written - Duration::from_secs(60)),
            &files
        ));
        // The state of this torrent may be older than the file it was saved in.
        assert!(written_since(
            Some(written + Duration::from_secs(60)),
            &files
        ));
        assert!(!written_since(Some(written + 2 * SAVED_LATE), &files));
    }
}
