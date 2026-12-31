//! Making a torrent from a file or folder on this machine: a background job (see `jobs`)
//! that reads every file once, and keeps the `.torrent` with the job. The torrent can then be
//! added to the space it was made in, seeding the files where they are: every piece was just
//! hashed, so nothing is read again, and nothing is copied or renamed.
//!
//! Links inside a folder aren't followed, because one could lead to a file nobody meant to
//! share; the result says how many there were. Anything else that can't be read fails the
//! job, rather than making a torrent with files missing.

use apitorrent_text::{Text, text};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_metainfo::{FileSource, Magnet, Torrent, TorrentBuilder, Version};
use apitorrent_types::create::{CreateTorrentRequest, CreatedTorrent, TorrentFormat};
use apitorrent_types::files::MoveCompleted;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{Job, JobKind, JobOutcome, TorrentId, TorrentLimits, UnwantedPolicy};

use crate::db::{Completed, TorrentRow};
use crate::files::FileOptions;
use crate::jobs::Progress;
use crate::pack::PackFolder;
use crate::{Core, CoreError, Key, Spawn, fingerprint, now_ms};

const MIN_PIECE: u64 = 16 * 1024;
const MAX_PIECE: u64 = 128 * 1024 * 1024;

/// Torrents with more pieces or files than this are refused by common clients, or take a lot
/// of memory everywhere.
const MAX_PIECES: u64 = 1 << 21;
const MAX_FILES: usize = 1 << 20;

const MAX_WEB_SEEDS: usize = 200;
const MAX_TEXT: usize = 64 * 1024;

/// How many of the paths that were left out the result names.
const NAMED_LEFT_OUT: usize = 20;

/// A torrent a job made, and what seeding it in place takes.
pub(crate) struct Made {
    bytes: Vec<u8>,
    torrent: Arc<Torrent>,
    save_path: PathBuf,
    /// Where each file is below the save path, when the torrent's own layout differs.
    file_paths: Option<Vec<Vec<String>>>,
    sources: Vec<Source>,
    /// Which of its files other torrents have as well, as hard links.
    linked: Vec<usize>,
    label: Option<String>,
    /// The torrents a pack has every file of.
    replaces: Vec<TorrentId>,
}

/// One file to share, as it was before it was read.
struct Source {
    /// Its path below the chosen folder; empty when it is what was chosen.
    inside: Vec<String>,
    path: PathBuf,
    size: u64,
    mtime_ns: i64,
}

impl Source {
    fn unchanged(&self) -> bool {
        fingerprint::stamp(&self.path).is_ok_and(|s| s == (self.size, self.mtime_ns))
    }
}

/// What was found at the chosen path.
#[derive(Default)]
struct Found {
    sources: Vec<Source>,
    left_out: u32,
    left_out_paths: Vec<String>,
}

/// Why no torrent was made.
pub(crate) enum Stop {
    Cancelled,
    Failed(Text),
}

impl From<Text> for Stop {
    fn from(message: Text) -> Self {
        Self::Failed(message)
    }
}

/// When a job should give up: it was cancelled, or the server is stopping.
#[derive(Clone)]
pub(crate) struct Until {
    cancelled: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
}

impl Until {
    pub(crate) fn now(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || self.stopping.load(Ordering::Relaxed)
    }
}

/// A request that was checked.
pub(crate) struct Plan {
    path: PathBuf,
    name: String,
    save_path: PathBuf,
    version: Version,
    piece_length: Option<u64>,
    trackers: Vec<Vec<String>>,
    web_seeds: Vec<String>,
    private: bool,
    source: Option<String>,
    comment: Option<String>,
}

pub(crate) fn invalid(message: Text) -> CoreError {
    CoreError::InvalidRequest(message)
}

impl Plan {
    pub(crate) fn new(req: &CreateTorrentRequest) -> Result<Self, CoreError> {
        let path = PathBuf::from(&req.path);
        if !path.is_absolute() {
            return Err(invalid(text!(
                "give the full path of the file or folder to share"
            )));
        }
        if !crate::spaces::plain(&path) {
            return Err(invalid(text!("the path must not contain \"..\"")));
        }
        let (Some(name), Some(save_path)) =
            (path.file_name().and_then(|n| n.to_str()), path.parent())
        else {
            return Err(invalid(text!(
                "choose a file or folder to share, not a whole disk"
            )));
        };
        let piece_length = req.piece_length.map(u64::from);
        if piece_length
            .is_some_and(|p| !p.is_power_of_two() || !(MIN_PIECE..=MAX_PIECE).contains(&p))
        {
            return Err(invalid(text!(
                "the piece size must be a power of two from 16 KiB to 128 MiB"
            )));
        }
        Ok(Self {
            name: name.to_owned(),
            save_path: save_path.to_owned(),
            version: match req.format {
                TorrentFormat::V1 => Version::V1,
                TorrentFormat::V2 => Version::V2,
                TorrentFormat::Hybrid => Version::Hybrid,
            },
            piece_length,
            trackers: crate::clean_tiers(req.trackers.clone())?,
            web_seeds: clean_web_seeds(&req.web_seeds)?,
            private: req.private,
            source: clean_text(req.source.as_deref(), text!("the source is too long"))?,
            comment: clean_text(req.comment.as_deref(), text!("the comment is too long"))?,
            path,
        })
    }
}

fn clean_text(text: Option<&str>, too_long: Text) -> Result<Option<String>, CoreError> {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    if text.is_some_and(|t| t.len() > MAX_TEXT) {
        return Err(invalid(too_long));
    }
    Ok(text.map(str::to_owned))
}

fn clean_web_seeds(given: &[String]) -> Result<Vec<String>, CoreError> {
    let mut out: Vec<String> = Vec::new();
    for url in given.iter().map(|u| u.trim()).filter(|u| !u.is_empty()) {
        let ok = url.len() <= 2048
            && url::Url::parse(url)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
        if !ok {
            return Err(invalid(text!("\"{url}\" is not an http or https URL", url)));
        }
        if !out.iter().any(|o| o == url) {
            out.push(url.to_owned());
        }
    }
    if out.len() > MAX_WEB_SEEDS {
        return Err(invalid(text!(
            "at most {most} web seeds",
            most = MAX_WEB_SEEDS
        )));
    }
    Ok(out)
}

/// apitorrent's own temporary files and folders, wherever it puts them.
pub(crate) fn own_file(name: &str) -> bool {
    name == ".apitorrent" || name.contains(".apitorrent-")
}

/// Every file to share, in path order.
fn find(root: &Path, until: &Until) -> Result<Found, Stop> {
    let cannot_read =
        |p: &Path, e: &io::Error| Stop::Failed(text!("can't read {path}", path = p.display(); e));
    let source = |inside: Vec<String>, path: PathBuf| {
        let (size, mtime_ns) = fingerprint::stamp(&path).map_err(|e| cannot_read(&path, &e))?;
        Ok::<_, Stop>(Source {
            inside,
            path,
            size,
            mtime_ns,
        })
    };
    let mut found = Found::default();
    let kind = std::fs::metadata(root).map_err(|e| cannot_read(root, &e))?;
    if kind.is_file() {
        found.sources.push(source(Vec::new(), root.to_owned())?);
        return Ok(found);
    }
    if !kind.is_dir() {
        return Err(Stop::Failed(text!(
            "{root} is neither a file nor a folder",
            root = root.display()
        )));
    }
    let mut stack = vec![(Vec::new(), root.to_owned())];
    while let Some((inside, dir)) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| cannot_read(&dir, &e))? {
            if until.now() {
                return Err(Stop::Cancelled);
            }
            let entry = entry.map_err(|e| cannot_read(&dir, &e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| cannot_read(&path, &e))?;
            let Ok(name) = entry.file_name().into_string() else {
                return Err(Stop::Failed(text!(
                    "the name of {file} has characters a torrent can't store: rename it first",
                    file = path.display()
                )));
            };
            if own_file(&name) {
                continue;
            }
            let mut inside = inside.clone();
            inside.push(name);
            if kind.is_dir() {
                stack.push((inside, path));
            } else if kind.is_file() {
                if found.sources.len() == MAX_FILES {
                    return Err(Stop::Failed(text!(
                        "the folder has more than {most} files",
                        most = MAX_FILES
                    )));
                }
                found.sources.push(source(inside, path)?);
            } else {
                found.left_out = found.left_out.saturating_add(1);
                if found.left_out_paths.len() < NAMED_LEFT_OUT {
                    found.left_out_paths.push(inside.join("/"));
                }
            }
        }
    }
    found.sources.sort_by(|a, b| a.inside.cmp(&b.inside));
    found.left_out_paths.sort();
    Ok(found)
}

/// The torrent's name, and the folder it is saved in. v2 has no way to write a folder with
/// nothing but one file in it: that is a torrent of the file, so it becomes one.
fn layout(plan: &Plan, found: &mut Found) -> (String, PathBuf) {
    if plan.version != Version::V1
        && let [only] = found.sources.as_mut_slice()
        && only.inside.len() == 1
    {
        let name = only.inside.remove(0);
        return (name, plan.path.clone());
    }
    (plan.name.clone(), plan.save_path.clone())
}

/// How many pieces the files make. Where the torrent has v2, each file starts a new one.
fn piece_count(sources: &[Source], version: Version, piece_length: u64) -> u64 {
    if version == Version::V1 {
        let total: u64 = sources.iter().map(|s| s.size).sum();
        total.div_ceil(piece_length)
    } else {
        sources.iter().map(|s| s.size.div_ceil(piece_length)).sum()
    }
}

/// A file that is opened when the builder gets to it, reports what was read, and fails when
/// the job should stop.
struct Reading {
    path: PathBuf,
    /// For progress and errors.
    shown: String,
    file: Option<File>,
    progress: Arc<Progress>,
    until: Until,
}

impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.until.now() {
            return Err(io::Error::other(text!("stopped")));
        }
        let named =
            |e: &io::Error| io::Error::new(e.kind(), format!("can't read {}: {e}", self.shown));
        let file = match &mut self.file {
            Some(f) => f,
            none => {
                self.progress.working_on(&self.shown);
                none.insert(File::open(&self.path).map_err(|e| named(&e))?)
            }
        };
        let n = loop {
            match file.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(named(&e)),
                Ok(n) => break n,
            }
        };
        if n == 0 {
            // The builder never reads past the size the file had.
            return Err(io::Error::other(changed(&self.shown)));
        }
        self.progress.bytes(n as u64);
        Ok(n)
    }
}

fn changed(file: &str) -> Text {
    text!("{file} changed while it was being read", file)
}

/// Read everything and make the `.torrent`.
fn make(
    plan: &Plan,
    progress: &Arc<Progress>,
    until: &Until,
) -> Result<(Made, CreatedTorrent), Stop> {
    progress.phase(text!("Scanning files"), 0);
    let mut found = find(&plan.path, until)?;
    let (name, save_path) = layout(plan, &mut found);
    let size: u64 = found.sources.iter().map(|s| s.size).sum();
    if size == 0 {
        return Err(Stop::Failed(text!(
            "there is nothing to share: every file is empty, or there are none"
        )));
    }
    let piece_length = plan.piece_length.unwrap_or_else(|| {
        let mut len = TorrentBuilder::auto_piece_length(size);
        while len < MAX_PIECE && piece_count(&found.sources, plan.version, len) > MAX_PIECES {
            len *= 2;
        }
        len
    });
    let pieces = piece_count(&found.sources, plan.version, piece_length);
    if pieces > MAX_PIECES {
        return Err(Stop::Failed(text!(
            "that would make {pieces} pieces, and the limit is {most}: choose a larger \
             piece size, or fewer files",
            pieces,
            most = MAX_PIECES
        )));
    }

    progress.bytes_phase(text!("Hashing"), size);
    let mut builder = TorrentBuilder::new(&name, plan.version)
        .piece_length(piece_length)
        .private(plan.private)
        .creation_date(now_ms() / 1000);
    for tier in &plan.trackers {
        builder = builder.tracker_tier(tier.clone());
    }
    for url in &plan.web_seeds {
        builder = builder.web_seed(url);
    }
    if let Some(source) = &plan.source {
        builder = builder.source(source);
    }
    if let Some(comment) = &plan.comment {
        builder = builder.comment(comment);
    }
    for s in &found.sources {
        let shown = if s.inside.is_empty() {
            name.clone()
        } else {
            s.inside.join("/")
        };
        builder = builder.file(FileSource {
            path: s.inside.clone(),
            length: s.size,
            reader: Box::new(Reading {
                path: s.path.clone(),
                shown,
                file: None,
                progress: Arc::clone(progress),
                until: until.clone(),
            }),
            executable: false,
        });
    }
    let bytes = builder.build().map_err(|e| {
        if until.now() {
            return Stop::Cancelled;
        }
        // An I/O error's own message already says which file.
        Stop::Failed(match e {
            apitorrent_metainfo::CreateError::Io(e) => Text::from(e),
            e => e.text(),
        })
    })?;
    if let Some(s) = found.sources.iter().find(|s| !s.unchanged()) {
        return Err(Stop::Failed(changed(&s.path.display().to_string())));
    }
    let torrent = Torrent::from_bytes(&bytes).map_err(|e| {
        Stop::Failed(text!(
            "the torrent it made isn't valid: {why}",
            why = e.text()
        ))
    })?;

    let magnet = Magnet {
        display_name: Some(name.clone()),
        trackers: plan.trackers.concat(),
        web_seeds: plan.web_seeds.clone(),
        ..Magnet::new(torrent.info_hashes())
    };
    let count = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let created = CreatedTorrent {
        id: torrent.info_hashes().id_string(),
        name: name.clone(),
        save_path: save_path.to_string_lossy().into_owned(),
        magnet: magnet.to_uri(),
        size,
        files: count(found.sources.len() as u64),
        piece_length: count(piece_length),
        pieces: count(torrent.info.piece_count()),
        left_out: found.left_out,
        left_out_paths: found.left_out_paths,
        seeding: false,
        seed_problem: None,
    };
    let made = Made {
        bytes,
        file_paths: names_on_disk(&torrent, &name, &found.sources),
        torrent: Arc::new(torrent),
        save_path,
        sources: found.sources,
        linked: Vec::new(),
        label: None,
        replaces: Vec::new(),
    };
    Ok((made, created))
}

/// Finish a pack's folder with what has to be copied, then make its torrent. When that
/// fails, the folder goes again.
fn make_pack(
    plan: &Plan,
    mut folder: PackFolder,
    progress: &Arc<Progress>,
    until: &Until,
) -> Result<(Made, CreatedTorrent), Stop> {
    folder.copy_rest(progress, until)?;
    let (mut made, created) = make(plan, progress, until)?;
    made.linked = made
        .torrent
        .info
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_pad())
        .zip(&made.sources)
        .filter(|(_, s)| folder.is_linked(&s.path))
        .map(|((i, _), _)| i)
        .collect();
    (made.label, made.replaces) = folder.keep();
    Ok((made, created))
}

/// Every file's path below the save path as it is on disk, when that isn't the layout the
/// torrent gets here anyway: a name that isn't portable, or two that differ only in case.
/// The torrent's files are the sources in the same order, with padding between them.
fn names_on_disk(torrent: &Torrent, name: &str, sources: &[Source]) -> Option<Vec<Vec<String>>> {
    let mut sources = sources.iter();
    let own: Vec<_> = torrent.info.files.iter().map(|f| f.path.clone()).collect();
    let on_disk: Vec<Vec<String>> = torrent
        .info
        .files
        .iter()
        .map(|f| {
            if f.is_pad() {
                return f.path.clone();
            }
            let s = sources.next().expect("a source for every file");
            std::iter::once(name.to_owned())
                .chain(s.inside.iter().cloned())
                .collect()
        })
        .collect();
    (on_disk != own).then_some(on_disk)
}

impl Core {
    /// Start making a torrent in the background, and return the job at once. Refused while
    /// another is being made in the space: they would only slow each other down.
    ///
    /// The caller must be allowed to read any file on this machine.
    pub async fn start_create(
        &self,
        space: SpaceId,
        req: CreateTorrentRequest,
    ) -> Result<Job, CoreError> {
        self.space(space)?;
        let plan = Plan::new(&req)?;
        // Said now, not after hours of hashing.
        if req.seed {
            self.check_save_path(space, &plan.save_path)?;
        }
        let path = plan.path.clone();
        tokio::task::spawn_blocking(move || std::fs::metadata(path))
            .await
            .expect("looking at the path panicked")
            .map_err(|e| invalid(text!("can't read {plan}", plan = plan.path.display(); e)))?;

        let progress = self
            .inner
            .jobs
            .start(JobKind::Create, None, space)
            .ok_or_else(|| {
                CoreError::Busy(text!(
                    "another torrent is already being created in this space"
                ))
            })?;
        Ok(self.run_create(space, progress, plan, None, req.seed))
    }

    /// Make the torrent on its own task, for the job that `progress` reports to.
    pub(crate) fn run_create(
        &self,
        space: SpaceId,
        progress: Progress,
        plan: Plan,
        folder: Option<PackFolder>,
        seed: bool,
    ) -> Job {
        let id = progress.id();
        let until = Until {
            cancelled: self.inner.jobs.cancellable(id),
            stopping: Arc::clone(&self.inner.stopping),
        };
        let job = self.inner.jobs.get(id).expect("just started");
        let core = self.clone();
        tokio::spawn(async move {
            let progress = Arc::new(progress);
            let shared = Arc::clone(&progress);
            let result = tokio::task::spawn_blocking(move || match folder {
                Some(folder) => make_pack(&plan, folder, &shared, &until),
                None => make(&plan, &shared, &until),
            })
            .await;
            let outcome = match result {
                Ok(Ok((made, mut torrent))) => {
                    let made = Arc::new(made);
                    core.inner.jobs.keep_made(id, Arc::clone(&made));
                    if seed {
                        match core.seed_in_place(space, &made).await {
                            Ok(()) => torrent.seeding = true,
                            Err(e) => torrent.seed_problem = Some(Text::of(&e)),
                        }
                    }
                    JobOutcome::Create { torrent }
                }
                Ok(Err(Stop::Cancelled)) => JobOutcome::Cancelled,
                Ok(Err(Stop::Failed(message))) => JobOutcome::Failed { message },
                Err(e) => {
                    tracing::error!(error = %e, "creating a torrent panicked");
                    JobOutcome::Failed {
                        message: text!("the job stopped unexpectedly"),
                    }
                }
            };
            // The work is over, so nothing else holds it.
            if let Some(progress) = Arc::into_inner(progress) {
                progress.finish(outcome);
            }
        });
        job
    }

    /// What a finished job made.
    fn made(&self, space: SpaceId, job: u64) -> Result<Arc<Made>, CoreError> {
        // It may be adding the torrent itself just now.
        if self.job(space, job)?.outcome.is_none() {
            return Err(CoreError::Busy(text!("the torrent isn't ready yet")));
        }
        self.inner.jobs.made(job).ok_or(CoreError::NotFound)
    }

    /// The torrent a job made: its name, and the `.torrent` file.
    pub fn created_torrent(
        &self,
        space: SpaceId,
        job: u64,
    ) -> Result<(String, Vec<u8>), CoreError> {
        let made = self.made(space, job)?;
        Ok((made.torrent.info.name.clone(), made.bytes.clone()))
    }

    /// Add the torrent a job made to its space, seeding the files where they are. Answers
    /// with the job, which now says so.
    pub async fn seed_created(&self, space: SpaceId, job: u64) -> Result<Job, CoreError> {
        let made = self.made(space, job)?;
        self.seed_in_place(space, &made).await?;
        self.inner.jobs.update(job, |j| {
            if let Some(JobOutcome::Create { torrent }) = &mut j.outcome {
                torrent.seeding = true;
                torrent.seed_problem = None;
            }
        });
        self.job(space, job)
    }

    async fn seed_in_place(&self, space: SpaceId, made: &Arc<Made>) -> Result<(), CoreError> {
        let torrent = made.torrent.clone();
        let hashes = torrent.info.info_hashes();
        let key = Key::new(space, hashes.id_string());
        if self.taken(&key) {
            return Err(CoreError::Duplicate);
        }
        self.check_save_path(space, &made.save_path)?;
        let (unchanged, held_path) = {
            let (made, data) = (Arc::clone(made), self.inner.config.data_dir.clone());
            let id = key.id.clone();
            tokio::task::spawn_blocking(move || {
                // The hashes are of these files as they were.
                let unchanged = made.sources.iter().all(Source::unchanged);
                (unchanged, crate::held_path_for(&data, &made.save_path, &id))
            })
            .await
            .expect("looking at the files panicked")
        };
        if !unchanged {
            return Err(invalid(text!(
                "the files changed after the torrent was made: create it again"
            )));
        }
        let pieces = u32::try_from(torrent.info.piece_count())
            .map_err(|_| CoreError::InvalidTorrent(text!("too many pieces")))?;
        let have = Bitfield::full(pieces);
        let priorities = vec![4; torrent.info.files.len()];
        let now = now_ms();
        let network = self.network_for_new(None, crate::tracker_urls(&torrent));
        let trackers = self.trackers_for_new(&torrent, network);
        let mut options = FileOptions {
            // These files are where someone chose: no group's or instance's setting moves
            // them.
            move_completed: Some(MoveCompleted::default()),
            ..FileOptions::default()
        };
        options.leave_complete(&torrent, &priorities, Some(&have));
        let row = TorrentRow {
            space,
            id: key.id.clone(),
            info_hash_v1: hashes.get_v1().map(|h| h.to_hex()),
            info_hash_v2: hashes.get_v2().map(|h| h.to_hex()),
            name: torrent.info.name.clone(),
            torrent: made.bytes.clone(),
            save_path: made.save_path.to_string_lossy().into_owned(),
            label: made.label.clone(),
            tags: Vec::new(),
            added_at: now,
            completed: Completed::At(now),
            paused: false,
            have: Some(have.as_bytes().to_vec()),
            file_priorities: Some(priorities.clone()),
            downloaded_total: 0,
            uploaded_total: 0,
            placements: None,
            held_path: Some(held_path.to_string_lossy().into_owned()),
            unwanted_policy: crate::policy_to_byte(UnwantedPolicy::default()),
            queue_position: self.next_queue_position(space),
            download_rate: 0,
            upload_rate: 0,
            max_connections: None,
            upload_slots: None,
            magnet: None,
            naming: 0,
            linked: (!made.linked.is_empty()).then(|| crate::pack_indices(&made.linked)),
            file_paths: made
                .file_paths
                .as_ref()
                .map(|p| serde_json::to_string(p).expect("paths serialize")),
            trackers: trackers
                .as_ref()
                .map(|t| serde_json::to_string(t).expect("tiers serialize")),
            network,
        };
        let queue_position = row.queue_position;
        self.db(move |db| db.insert_torrent(&row)).await?;
        let json = serde_json::to_string(&options).expect("file options serialize");
        let k = key.clone();
        self.db(move |db| db.set_file_options(&k, Some(&json)))
            .await?;
        let spawned = self
            .spawn_entry(Spawn {
                key: key.clone(),
                peers: Vec::new(),
                trackers: trackers.unwrap_or_else(|| torrent.trackers.clone()),
                network,
                torrent,
                save_path: made.save_path.clone(),
                held_path,
                have: Some(have),
                check_missing: false,
                placements: None,
                paused: false,
                file_priorities: priorities,
                unwanted: UnwantedPolicy::default(),
                label: made.label.clone(),
                tags: Vec::new(),
                added_at: now,
                completed: Completed::At(now),
                totals: (0, 0),
                queue_position,
                limits: TorrentLimits::default(),
                queued: self.queue_limited(),
                naming: 0,
                linked: made.linked.clone(),
                file_paths: made.file_paths.clone(),
                files: options,
                tracker_session: None,
            })
            .await;
        if let Err(e) = spawned {
            self.db(move |db| db.remove_torrent(&key)).await?;
            return Err(e);
        }
        tracing::info!(torrent = %key, "seeding a torrent made here, in place");
        for id in &made.replaces {
            self.superseded_by_pack(&Key::new(space, id.clone()), &key.id)
                .await;
        }
        if made.label.is_some() {
            self.regroup().await;
        }
        if self.queue_limited() {
            self.apply_queue().await;
        }
        self.refresh_one(&key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until() -> Until {
        Until {
            cancelled: Arc::default(),
            stopping: Arc::default(),
        }
    }

    fn request(path: &Path) -> CreateTorrentRequest {
        CreateTorrentRequest {
            path: path.to_string_lossy().into_owned(),
            format: TorrentFormat::Hybrid,
            piece_length: None,
            trackers: Vec::new(),
            web_seeds: Vec::new(),
            private: false,
            source: None,
            comment: None,
            seed: false,
        }
    }

    fn made(req: &CreateTorrentRequest) -> Result<(Made, CreatedTorrent), Text> {
        let plan = Plan::new(req).map_err(|e| e.text())?;
        make(&plan, &Arc::new(Progress::none()), &until()).map_err(|e| match e {
            Stop::Cancelled => Text::raw("cancelled"),
            Stop::Failed(m) => m,
        })
    }

    fn failed(req: &CreateTorrentRequest) -> String {
        made(req)
            .map(|(_, t)| t)
            .expect_err("it must fail")
            .to_string()
    }

    #[test]
    fn a_folder_in_every_format() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pack");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("nothing here")).unwrap();
        std::fs::write(root.join("z.bin"), vec![1; 50_000]).unwrap();
        std::fs::write(root.join("sub").join("a.bin"), vec![2; 40_000]).unwrap();
        std::fs::write(root.join("sub").join("empty"), b"").unwrap();
        std::fs::write(root.join("a.mkv.apitorrent-copy"), b"not ours to share").unwrap();
        for (format, version) in [
            (TorrentFormat::V1, Version::V1),
            (TorrentFormat::V2, Version::V2),
            (TorrentFormat::Hybrid, Version::Hybrid),
        ] {
            let req = CreateTorrentRequest {
                format,
                trackers: vec![
                    vec![
                        "udp://a.example:1".into(),
                        "https://b.example/announce".into(),
                    ],
                    vec![" ".into()],
                    vec!["udp://c.example:1".into()],
                ],
                web_seeds: vec!["https://files.example/".into()],
                private: true,
                source: Some(" HERE ".into()),
                comment: Some("Hello".into()),
                ..request(&root)
            };
            let (made, created) = made(&req).unwrap();
            let t = Torrent::from_bytes(&made.bytes).unwrap();
            assert_eq!(t.info.version(), version);
            let names: Vec<_> = t
                .info
                .files
                .iter()
                .filter(|f| !f.is_pad())
                .map(apitorrent_metainfo::FileEntry::display_path)
                .collect();
            assert_eq!(names, ["pack/sub/a.bin", "pack/sub/empty", "pack/z.bin"]);
            assert!(t.info.private);
            assert_eq!(t.info.source.as_deref(), Some("HERE"));
            assert_eq!(t.comment.as_deref(), Some("Hello"));
            assert_eq!(t.trackers.len(), 2);
            assert_eq!(t.trackers[0].len(), 2);
            assert_eq!(t.web_seeds, ["https://files.example/"]);
            assert_eq!((created.size, created.files), (90_000, 3));
            assert_eq!(created.piece_length, 16 * 1024);
            assert_eq!(u64::from(created.pieces), t.info.piece_count());
            assert_eq!(created.left_out, 0);
            let magnet = Magnet::parse(&created.magnet).unwrap();
            assert_eq!(magnet.info_hashes, t.info_hashes());
            assert_eq!(magnet.trackers.len(), 3);
            assert!(made.file_paths.is_none(), "the names are portable");
        }
    }

    #[test]
    fn one_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image.iso");
        std::fs::write(&file, vec![7; 40_000]).unwrap();
        let req = CreateTorrentRequest {
            piece_length: Some(32 * 1024),
            ..request(&file)
        };
        let (made, created) = made(&req).unwrap();
        assert!(made.torrent.info.is_single_file());
        assert_eq!((created.name.as_str(), created.pieces), ("image.iso", 2));
        assert_eq!(created.save_path, dir.path().to_string_lossy());
    }

    #[test]
    fn a_folder_with_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pack");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.bin"), vec![7; 40_000]).unwrap();
        for format in [TorrentFormat::V1, TorrentFormat::V2, TorrentFormat::Hybrid] {
            let req = CreateTorrentRequest {
                format,
                ..request(&root)
            };
            let (made, created) = made(&req).unwrap();
            let file = made.torrent.info.files.iter().find(|f| !f.is_pad());
            // Either way, it seeds from where the file is.
            let on_disk = file
                .unwrap()
                .path
                .iter()
                .fold(made.save_path.clone(), |p, part| p.join(part));
            assert_eq!(on_disk, root.join("a.bin"));
            let name = if format == TorrentFormat::V1 {
                "pack"
            } else {
                "a.bin"
            };
            assert_eq!(created.name, name);
        }
    }

    #[test]
    fn what_cannot_be_shared_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(failed(&request(&empty)).contains("nothing to share"));
        assert!(failed(&request(&dir.path().join("missing"))).contains("can't read"));
        assert!(failed(&request(Path::new("relative"))).contains("full path"));
        let top = dir.path().ancestors().last().unwrap();
        assert!(failed(&request(top)).contains("whole disk"));
        assert!(failed(&request(&empty.join("..").join("x"))).contains(".."));
        let file = dir.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        for piece_length in [1000, 8 * 1024, 256 * 1024 * 1024] {
            let req = CreateTorrentRequest {
                piece_length: Some(piece_length),
                ..request(&file)
            };
            assert!(failed(&req).contains("piece size"));
        }
        let req = CreateTorrentRequest {
            web_seeds: vec!["ftp://files.example/".into()],
            ..request(&file)
        };
        assert!(failed(&req).contains("http"));
    }

    #[test]
    fn stops_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, vec![0; 100_000]).unwrap();
        let plan = Plan::new(&request(&file)).unwrap();
        let until = until();
        until.cancelled.store(true, Ordering::Relaxed);
        let r = make(&plan, &Arc::new(Progress::none()), &until);
        assert!(matches!(r, Err(Stop::Cancelled)));
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_are_left_out_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret");
        std::fs::write(&secret, b"not shared").unwrap();
        let root = dir.path().join("pack");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a"), b"shared").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("loop")).unwrap();
        let (_, created) = made(&request(&root)).unwrap();
        assert_eq!((created.files, created.size), (1, 6));
        assert_eq!(created.left_out, 2);
        assert_eq!(created.left_out_paths, ["link", "loop"]);
    }

    #[cfg(unix)]
    #[test]
    fn names_that_are_not_portable_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("What: a name?");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a:b"), vec![1; 20_000]).unwrap();
        std::fs::write(root.join("c"), vec![2; 20_000]).unwrap();
        let (made, created) = made(&request(&root)).unwrap();
        assert_eq!(created.name, "What: a name?");
        let paths = made.file_paths.unwrap();
        for s in &made.sources {
            let mut p = vec!["What: a name?".to_owned()];
            p.extend(s.inside.clone());
            assert!(paths.contains(&p), "{paths:?}");
        }
    }

    #[test]
    fn large_torrents_get_larger_pieces() {
        let s = |size| Source {
            inside: Vec::new(),
            path: PathBuf::new(),
            size,
            mtime_ns: 0,
        };
        // v2 starts a piece for every file; v1 runs them together.
        let many = [s(10_000), s(10_000), s(0)];
        assert_eq!(piece_count(&many, Version::V1, 16 * 1024), 2);
        assert_eq!(piece_count(&many, Version::V2, 16 * 1024), 2);
        assert_eq!(piece_count(&many, Version::V1, 32 * 1024), 1);
        assert_eq!(piece_count(&many, Version::Hybrid, 32 * 1024), 2);
    }
}
