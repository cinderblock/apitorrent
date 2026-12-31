//! Moving torrents here from a client on another machine, one at a time.
//!
//! Each torrent keeps running there until its files are copied and checked here. Then it
//! stops there and starts here (see [`one`]). A move is kept in the database, so it goes on
//! after a restart, once apitorrent can sign in there again: by itself with a key made for
//! that, or when the user gives the password again. Passwords are only ever kept in memory.

mod connect;
mod copy;
mod one;

#[cfg(test)]
mod tests;

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_import::ClientState;
use apitorrent_types::moves::{Move, MoveRequest, MoveState, MoveTorrent, ResumeMoveRequest};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{ClientKind, ClientLogin, ImportOrigin, JobKind, JobOutcome};

use self::connect::Connection;
use self::one::{Failure, Mover, staging};
use crate::clients::{self, Host};
use crate::db::moves::{MoveChoices, MoveRow, MoveTorrentRow, Step};
use crate::jobs::Progress;
use crate::{Core, CoreError, client_import, now_ms};

/// How long to wait before connecting again: longer each time, up to the last of these.
const WAITS: [u64; 6] = [2, 5, 15, 30, 60, 300];
/// How often the connection may break in a row while nothing gets copied, before that counts
/// against the torrent.
const LOSSES: u32 = 5;

/// What is only known while it runs.
#[derive(Debug, Default)]
pub(crate) struct Moving {
    /// The machines it is signed in to, by id.
    connections: Mutex<HashMap<String, Arc<Connection>>>,
    /// The jobs of the moves that run, by the move's id.
    jobs: Mutex<HashMap<i64, u64>>,
}

impl Moving {
    fn job(&self, id: i64) -> Option<u64> {
        let jobs = self.jobs.lock().expect("moves lock poisoned");
        jobs.get(&id).copied()
    }
}

/// How a run of a move ended.
enum End {
    Done,
    Cancelled,
    /// It can't go on, and why.
    Broken(Text),
}

impl Core {
    /// `space`'s moves, oldest first.
    pub async fn moves(&self, space: SpaceId) -> Result<Vec<Move>, CoreError> {
        let rows = self
            .db(move |db| {
                let rows = db.moves()?.into_iter().filter(|r| r.space == space);
                rows.map(|r| Ok((db.move_torrents(r.id)?, r))).collect()
            })
            .await?;
        let rows: Vec<(Vec<MoveTorrentRow>, MoveRow)> = rows;
        Ok(rows
            .into_iter()
            .map(|(torrents, row)| self.shown(row, torrents))
            .collect())
    }

    /// One of `space`'s moves.
    pub async fn get_move(&self, space: SpaceId, id: i64) -> Result<Move, CoreError> {
        let (row, torrents) = self.move_row(space, id).await?;
        Ok(self.shown(row, torrents))
    }

    async fn move_row(
        &self,
        space: SpaceId,
        id: i64,
    ) -> Result<(MoveRow, Vec<MoveTorrentRow>), CoreError> {
        let row = self
            .db(move |db| Ok((db.move_one(id)?, db.move_torrents(id)?)))
            .await?;
        match row {
            (Some(row), torrents) if row.space == space => Ok((row, torrents)),
            _ => Err(CoreError::NotFound),
        }
    }

    fn shown(&self, row: MoveRow, torrents: Vec<MoveTorrentRow>) -> Move {
        let torrents = torrents.into_iter().map(|t| MoveTorrent {
            state: match t.step {
                _ if t.reason.is_some() => MoveState::Failed,
                Step::Failed => MoveState::Failed,
                Step::Here => MoveState::Here,
                Step::Waiting if t.stopped_at.is_none() => MoveState::Waiting,
                Step::Waiting | Step::Placing => MoveState::Switching,
            },
            id: t.id,
            name: t.name,
            size: t.size,
            ran: t.ran,
            stopped_there: t.stopped_at.is_some(),
            reason: t.reason,
        });
        Move {
            id: row.id,
            space: row.space,
            machine: row.machine,
            fingerprint: row.fingerprint,
            client: row.client,
            config_dir: row.config_dir,
            destination: row.choices.destination,
            started_at: row.started_at,
            job: self.inner.moving.job(row.id),
            torrents: torrents.collect(),
        }
    }

    /// Start moving torrents into `space`, and return at once. Refused while another move
    /// into the space runs.
    pub async fn start_move(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: MoveRequest,
    ) -> Result<Move, CoreError> {
        let target = self.space(space)?;
        if self.inner.jobs.runs(JobKind::Move, space) {
            return Err(busy());
        }
        let connection = self.connection(space, &req.connection)?;
        let destination = PathBuf::from(req.destination.trim());
        if !destination.is_absolute() {
            return Err(CoreError::InvalidRequest(text!(
                "the folder for the files must be a full path"
            )));
        }
        let roots = &target.settings.storage_roots;
        if client_import::root_of(roots, &destination).is_none() {
            return Err(CoreError::InvalidRequest(text!(
                "{folder} is outside space {space}'s storage roots",
                folder = destination.display(),
                space = target.slug
            )));
        }
        let host = self.host_of(&connection).await?;
        let origin = ImportOrigin::here(client, req.config_dir.clone());
        let mut state = clients::load_from(&host, &origin, None)
            .await
            .map_err(CoreError::InvalidRequest)?;
        let choices = MoveChoices {
            destination: destination.to_string_lossy().into_owned(),
            base: common_base(&state),
            options: req.options,
        };
        if choices.options.settings.move_completed {
            return Err(CoreError::InvalidRequest(text!(
                "the other machine's folder for completed files can't be imported: set one in \
                 the space's settings"
            )));
        }
        self.take_client_settings(space, &state, choices.options.settings, &[])
            .await?;
        let filter = req.filter;
        let (map, dir) = (
            [(choices.base.clone(), choices.destination.clone())],
            destination.clone(),
        );
        let summaries = tokio::task::spawn_blocking(move || {
            client_import::select(&mut state, &filter, &map, &dir);
            client_import::summarize(&state, &map, &dir)
        })
        .await
        .expect("reading a client's torrents panicked");
        if summaries.is_empty() {
            return Err(CoreError::InvalidRequest(text!("no torrents to move")));
        }
        let torrents: Vec<MoveTorrentRow> = (0..)
            .zip(summaries)
            .map(|(position, s)| MoveTorrentRow {
                position,
                source_id: s.client_id,
                id: s.id,
                name: s.name,
                size: s.size,
                step: if s.error.is_some() {
                    Step::Failed
                } else {
                    Step::Waiting
                },
                ran: None,
                stopped_at: None,
                reason: s.error,
            })
            .collect();
        let row = MoveRow {
            id: 0,
            space,
            machine: connection.target.clone(),
            fingerprint: connection.fingerprint.clone(),
            client,
            config_dir: req.config_dir,
            choices,
            started_at: now_ms(),
            paused: false,
        };
        let id = self.db(move |db| db.insert_move(&row, &torrents)).await?;
        let job = self.carry_out(space, id, connection, req.login).await?;
        let mut started = self.get_move(space, id).await?;
        // It may have ended already: its job says how.
        started.job = Some(job);
        Ok(started)
    }

    /// Go on with a move that has stopped, and return at once.
    pub async fn resume_move(
        &self,
        space: SpaceId,
        id: i64,
        req: ResumeMoveRequest,
    ) -> Result<Move, CoreError> {
        let (row, _) = self.move_row(space, id).await?;
        let connection = self.connection(space, &req.connection)?;
        if connection.target != row.machine {
            return Err(CoreError::InvalidRequest(text!(
                "these torrents are on {machine}, not on {target}",
                machine = row.machine.to_string(),
                target = connection.target.to_string()
            )));
        }
        if self.inner.jobs.runs(JobKind::Move, space) {
            return Err(busy());
        }
        // The user may have confirmed a new key for the same machine.
        let (fingerprint, retry) = (connection.fingerprint.clone(), req.retry);
        self.db(move |db| {
            if retry {
                db.retry_move(id)?;
            }
            db.go_on_with_move(id, &fingerprint)
        })
        .await?;
        let job = self.carry_out(space, id, connection, req.login).await?;
        let mut started = self.get_move(space, id).await?;
        // It may have ended already: its job says how.
        started.job = Some(job);
        Ok(started)
    }

    /// Clear a move away that doesn't run. What it moved stays; what it had only copied so
    /// far is deleted here, and stays there.
    pub async fn forget_move(&self, space: SpaceId, id: i64) -> Result<(), CoreError> {
        let (row, torrents) = self.move_row(space, id).await?;
        if self.inner.moving.job(id).is_some() {
            return Err(CoreError::Busy(text!("the move is still running")));
        }
        let folders: Vec<PathBuf> = torrents
            .iter()
            .filter(|t| matches!(t.step, Step::Waiting | Step::Failed) && !t.id.is_empty())
            .map(|t| staging(&row.choices.destination, &t.id))
            .collect();
        tokio::task::spawn_blocking(move || {
            for folder in folders.iter().filter(|f| f.exists()) {
                if let Err(e) = std::fs::remove_dir_all(folder) {
                    tracing::warn!(dir = %folder.display(), error = %e, "couldn't remove it");
                }
                if let Some(all) = folder.parent() {
                    let _ = std::fs::remove_dir(all); // Only when it is empty.
                }
            }
        })
        .await
        .expect("removing a move's copies panicked");
        self.db(move |db| db.remove_move(id)).await?;
        self.drop_key(space, &row.machine).await
    }

    /// After a start: go on with the moves that ran when apitorrent stopped, where it has a
    /// key to sign in with.
    pub(crate) async fn go_on_with_moves(&self) {
        let rows = match self.db(|db| db.moves()).await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = %e, "couldn't read the moves from other machines");
                return;
            }
        };
        let mut by_space: HashMap<SpaceId, Vec<MoveRow>> = HashMap::new();
        for row in rows.into_iter().filter(|r| !r.paused) {
            by_space.entry(row.space).or_default().push(row);
        }
        for rows in by_space.into_values() {
            let core = self.clone();
            tokio::spawn(async move {
                for row in rows {
                    core.go_on_with(row).await;
                }
            });
        }
    }

    /// Go on with one move once no other runs in its space, and wait until it ends.
    async fn go_on_with(&self, row: MoveRow) {
        let (id, space) = (row.id, row.space);
        let left = self.db(move |db| db.move_torrents(id)).await;
        if !left.is_ok_and(|t| t.iter().any(is_left)) {
            return;
        }
        let Some(connection) = self.with_key(space, &row.machine, &row.fingerprint).await else {
            return;
        };
        if !self.until_idle(space).await {
            return;
        }
        if let Err(e) = self.carry_out(space, id, connection, None).await {
            tracing::warn!(id, error = %e, "couldn't go on with a move from another machine");
        }
        self.until_idle(space).await;
    }

    /// Wait until no move into the space runs. `false`: apitorrent is stopping.
    async fn until_idle(&self, space: SpaceId) -> bool {
        while self.inner.jobs.runs(JobKind::Move, space) {
            if self.inner.stopping.load(Ordering::Relaxed) {
                return false;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        !self.inner.stopping.load(Ordering::Relaxed)
    }

    /// Have the moves that run stop where they are, to go on after the next start.
    pub(crate) fn stop_moves(&self) {
        let jobs = self.inner.moving.jobs.lock().expect("moves lock poisoned");
        for &job in jobs.values() {
            self.inner.jobs.cancel(job);
        }
    }

    /// Carry a move out in the background. Returns its job's id.
    async fn carry_out(
        &self,
        space: SpaceId,
        id: i64,
        connection: Arc<Connection>,
        login: Option<ClientLogin>,
    ) -> Result<u64, CoreError> {
        let (row, torrents) = self.move_row(space, id).await?;
        let progress = self
            .inner
            .jobs
            .start(JobKind::Move, Some(row.client), space)
            .ok_or_else(busy)?;
        let job = progress.id();
        let stop = self.inner.jobs.cancellable(job);
        let moving = &self.inner.moving.jobs;
        let mut jobs = moving.lock().expect("moves lock poisoned");
        jobs.insert(id, job);
        drop(jobs);
        let core = self.clone();
        tokio::spawn(async move {
            let ended = Ended { core: &core, id };
            let run = Run {
                core: &core,
                row: &row,
                connection: &connection,
                login: login.as_ref(),
                progress: &progress,
                stop,
                copied: Arc::default(),
            };
            let end = run.all(torrents).await;
            let outcome = match end {
                End::Done => JobOutcome::Move,
                End::Cancelled => {
                    if !core.inner.stopping.load(Ordering::Relaxed)
                        && let Err(e) = core.db(move |db| db.pause_move(id)).await
                    {
                        tracing::warn!(id, error = %e, "couldn't store that a move was stopped");
                    }
                    JobOutcome::Cancelled
                }
                End::Broken(message) => JobOutcome::Failed { message },
            };
            if matches!(outcome, JobOutcome::Move)
                && let Err(e) = core.drop_key(space, &row.machine).await
            {
                tracing::warn!(id, error = %e, "couldn't remove the key made for a move");
            }
            drop(ended);
            progress.finish(outcome);
        });
        Ok(job)
    }
}

/// Takes the move's job away when it ends, however it does.
struct Ended<'a> {
    core: &'a Core,
    id: i64,
}

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        let mut jobs = self
            .core
            .inner
            .moving
            .jobs
            .lock()
            .expect("moves lock poisoned");
        jobs.remove(&self.id);
    }
}

fn busy() -> CoreError {
    CoreError::Busy(text!("torrents are already moving into this space"))
}

/// Whether there is something to do for it, without trying again what failed.
fn is_left(t: &MoveTorrentRow) -> bool {
    matches!(t.step, Step::Waiting | Step::Placing) && t.reason.is_none()
}

struct Run<'a> {
    core: &'a Core,
    row: &'a MoveRow,
    connection: &'a Connection,
    login: Option<&'a ClientLogin>,
    progress: &'a Progress,
    stop: Arc<AtomicBool>,
    /// Bytes copied since the connection last broke.
    copied: Arc<AtomicU64>,
}

impl Run<'_> {
    async fn all(&self, torrents: Vec<MoveTorrentRow>) -> End {
        let mut losses = 0;
        for mut t in torrents.into_iter().filter(is_left) {
            loop {
                let end = match self.mover().await {
                    Ok(mover) => mover.one(&mut t).await,
                    Err(end) => return end,
                };
                let why = match end {
                    Ok(()) => {
                        tracing::info!(torrent = %t.name, from = %self.row.machine, "moved here");
                        break;
                    }
                    Err(Failure::Stopped) => return End::Cancelled,
                    Err(Failure::Lost(why)) => {
                        tracing::warn!(machine = %self.row.machine, error = %why, "lost the connection");
                        self.connection.lost();
                        if self.copied.swap(0, Ordering::Relaxed) > 0 {
                            losses = 0;
                        }
                        losses += 1;
                        if losses < LOSSES {
                            continue;
                        }
                        losses = 0;
                        text!("the connection broke every time: {why}", why)
                    }
                    Err(Failure::Torrent(why)) => why,
                };
                tracing::warn!(torrent = %t.name, reason = %why, "couldn't move it here");
                if t.step == Step::Waiting {
                    t.step = Step::Failed;
                }
                t.reason = Some(why);
                let (id, row) = (self.row.id, t.clone());
                if let Err(e) = self.core.db(move |db| db.set_move_torrent(id, &row)).await {
                    return End::Broken(e.text());
                }
                break;
            }
        }
        End::Done
    }

    /// Over the connection there is, or a new one: that takes as long as it takes.
    async fn mover(&self) -> Result<Mover<'_>, End> {
        let mut waits = WAITS.iter();
        let mut wait = 0;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(End::Cancelled);
            }
            let why = match self.connection.machine().await {
                Ok(machine) => {
                    let data = &self.core.inner.config.data_dir;
                    match Host::other(machine.clone(), data).await {
                        Ok(host) => {
                            return Ok(Mover {
                                core: self.core,
                                row: self.row,
                                machine,
                                host,
                                login: self.login,
                                progress: self.progress,
                                stop: self.stop.clone(),
                                copied: self.copied.clone(),
                            });
                        }
                        Err(why) => {
                            self.connection.lost();
                            why
                        }
                    }
                }
                Err(e) if e.can_change() => e.text(),
                // Trying a refused login again gets addresses banned.
                Err(e) => {
                    return Err(End::Broken(
                        text!("couldn't sign in to {machine} again", machine = self.row.machine.to_string(); e),
                    ));
                }
            };
            wait = *waits.next().unwrap_or(&wait);
            tracing::info!(machine = %self.row.machine, error = %why, wait, "couldn't connect; trying again");
            let phase = text!(
                "Waiting for {machine}: {why}",
                machine = self.row.machine.to_string(),
                why
            );
            self.progress.phase(phase, 0);
            for _ in 0..wait * 2 {
                if self.stop.load(Ordering::Relaxed) {
                    return Err(End::Cancelled);
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

/// The folder there that holds all the torrents: the client's download folder when it does,
/// else the deepest one that does.
fn common_base(state: &ClientState) -> String {
    let default = state.settings.download_location.as_deref();
    let paths: Vec<&Path> = state
        .torrents
        .iter()
        .filter_map(|t| t.save_path.as_deref().or(default))
        .map(Path::new)
        .collect();
    if let Some(default) = default
        && paths.iter().all(|p| p.starts_with(default))
    {
        return default.to_owned();
    }
    let mut paths = paths.into_iter();
    let first = paths.next().unwrap_or_else(|| Path::new("/"));
    let common = paths.fold(first, |common, p| {
        common
            .ancestors()
            .find(|a| p.starts_with(a))
            .unwrap_or_else(|| Path::new("/"))
    });
    common.to_string_lossy().into_owned()
}
