//! Going on importing: a client that was imported from may get more torrents, from a tracker's
//! page or another program that still sends them there. A followed client's files are read
//! every minute, and what is new comes in as an import brings it.
//!
//! - **What is new** is what isn't dealt with yet: every torrent that was imported, or that the
//!   user left out, is remembered. So one removed here doesn't come back. The remembered ones
//!   aren't even read, which keeps a look at thousands of torrents cheap.
//! - **Seen twice.** A client saves a torrent in several files, and another program may still be
//!   labelling it. It comes in at the second look that finds it.
//! - **Leftovers wait.** A `.torrent` file the client doesn't list yet may be one it has just
//!   been given: it saves its list only every few minutes.
//! - **One owner at a time.** They come in paused, and wait to be taken over like any other
//!   import. If the user chose that, they are taken over at once, and tried again while that
//!   fails. Nothing else that waits in the space is touched.
//! - **Nothing goes the other way**, and later changes to a torrent there aren't followed.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use apitorrent_import::{ClientState, Which};
use apitorrent_text::{Text, text};
use apitorrent_types::following::{FollowRequest, FollowedClient};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{
    ImportFilter, ImportOrigin, ImportRequest, ImportSkip, JobKind, PathMapping, TakeOverRequest,
};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::catch_up::ImportChoices;
use crate::client_import::Summary;
use crate::db::following::{FollowRow, Settled};
use crate::jobs::Progress;
use crate::{Core, CoreError, client_import, clients, now_ms};

/// How often each client is looked at, and how long after a failure a torrent is tried again.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub look: Duration,
    pub retry: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            look: Duration::from_mins(1),
            retry: Duration::from_mins(5),
        }
    }
}

#[derive(Default)]
pub(crate) struct Following {
    pace: Mutex<Pace>,
    wake: Notify,
    looks: Mutex<HashMap<i64, Look>>,
}

/// What the last looks at a client found.
#[derive(Debug, Default)]
struct Look {
    checked: Option<i64>,
    problem: Option<Text>,
    warnings: Vec<Text>,
    /// The new torrents of the last look, by the client's ids.
    noticed: HashSet<String>,
    /// Those that couldn't be imported, by the client's ids.
    failed: HashMap<String, (Instant, ImportSkip)>,
    /// The last take-over, and what it couldn't do.
    took_over: Option<(Instant, Vec<ImportSkip>)>,
}

impl Following {
    fn looks(&self) -> MutexGuard<'_, HashMap<i64, Look>> {
        self.looks.lock().expect("following lock poisoned")
    }

    fn pace(&self) -> Pace {
        *self.pace.lock().expect("following pace lock poisoned")
    }
}

impl Core {
    /// Look at another pace. For tests.
    pub fn set_follow_pace(&self, pace: Pace) {
        *self
            .inner
            .following
            .pace
            .lock()
            .expect("following pace lock poisoned") = pace;
        self.inner.following.wake.notify_one();
    }

    /// Import into `space` what a client gets from now on.
    pub async fn follow(
        &self,
        space: SpaceId,
        req: FollowRequest,
    ) -> Result<FollowedClient, CoreError> {
        self.space(space)?;
        let origin = ImportOrigin::here(req.client, req.config_dir);
        // Says so now if that isn't the client's folder. Reads none of its torrents.
        let from = origin.clone();
        tokio::task::spawn_blocking(move || {
            clients::load_some(&from, Which::These(&HashSet::new())).map(drop)
        })
        .await
        .expect("client reader panicked")
        .map_err(CoreError::InvalidRequest)?;
        let choices = ImportChoices {
            path_map: req.path_map.into_iter().map(|m| (m.from, m.to)).collect(),
            options: req.options,
            skipped: Vec::new(),
        };
        let (take_over, leave_out) = (req.take_over, req.leave_out);
        let row = self
            .db(move |db| {
                let id = db.follow(space, &origin, &choices, take_over, &leave_out, now_ms())?;
                db.followed_one(id)
            })
            .await?
            .ok_or(CoreError::NotFound)?;
        self.inner.following.wake.notify_one();
        Ok(self.followed_view(row))
    }

    /// The clients whose new torrents go into `space`.
    pub async fn followed(&self, space: SpaceId) -> Result<Vec<FollowedClient>, CoreError> {
        let rows = self.db(|db| db.followed()).await?;
        Ok(rows
            .into_iter()
            .filter(|r| r.space == space)
            .map(|r| self.followed_view(r))
            .collect())
    }

    fn followed_view(&self, row: FollowRow) -> FollowedClient {
        let looks = self.inner.following.looks();
        let look = looks.get(&row.id);
        let mut waiting: Vec<ImportSkip> = look
            .iter()
            .flat_map(|l| {
                let failed = l.failed.values().map(|(_, skip)| skip);
                failed.chain(l.took_over.iter().flat_map(|(_, left)| left))
            })
            .cloned()
            .collect();
        waiting.sort_by(|a, b| a.name.cmp(&b.name));
        FollowedClient {
            id: row.id,
            client: row.origin.client,
            config_dir: row.origin.config_dir,
            take_over: row.take_over,
            since: row.since,
            imported: row.imported,
            last_import: row.last_import,
            last_checked: look.and_then(|l| l.checked),
            problem: look.and_then(|l| l.problem.clone()),
            waiting,
            warnings: look.map(|l| l.warnings.clone()).unwrap_or_default(),
        }
    }

    /// Whether torrents that come in from now on are taken over at once.
    pub async fn set_follow_take_over(
        &self,
        space: SpaceId,
        id: i64,
        take_over: bool,
    ) -> Result<(), CoreError> {
        if !self
            .db(move |db| db.set_follow_take_over(space, id, take_over))
            .await?
        {
            return Err(CoreError::NotFound);
        }
        if !take_over && let Some(look) = self.inner.following.looks().get_mut(&id) {
            look.took_over = None;
        }
        Ok(())
    }

    /// Import nothing more from it. What came in stays.
    pub async fn unfollow(&self, space: SpaceId, id: i64) -> Result<(), CoreError> {
        if !self.db(move |db| db.unfollow(space, id)).await? {
            return Err(CoreError::NotFound);
        }
        self.inner.following.looks().remove(&id);
        Ok(())
    }

    /// Look at every followed client, until shutdown. Each look has a task of its own: one at a
    /// folder on a drive that hangs doesn't hold up the others.
    pub(crate) async fn follow_loop(self) {
        let mut running: HashMap<i64, JoinHandle<()>> = HashMap::new();
        while !self.stopping() {
            running.retain(|_, task| !task.is_finished());
            match self.db(|db| db.followed()).await {
                Ok(rows) => {
                    self.inner
                        .following
                        .looks()
                        .retain(|id, _| rows.iter().any(|r| r.id == *id));
                    for row in rows {
                        running.entry(row.id).or_insert_with(|| {
                            let core = self.clone();
                            tokio::spawn(async move { core.look_at(row).await })
                        });
                    }
                }
                Err(e) => tracing::warn!(error = %e, "couldn't list the clients to import from"),
            }
            tokio::select! {
                () = tokio::time::sleep(self.inner.following.pace().look) => {}
                () = self.inner.following.wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
        }
    }

    async fn look_at(&self, row: FollowRow) {
        // An import or a take-over somebody started goes first.
        let jobs = &self.inner.jobs;
        if jobs.runs(JobKind::Import, row.space) || jobs.runs(JobKind::TakeOver, row.space) {
            return;
        }
        let brought = self.bring_in(&row).await;
        // Those that came in earlier don't wait for the client's files to be readable again.
        let taken = self.take_over_followed(&row).await;
        let problem = brought.and(taken).err().map(|e| Text::of(&e));
        let mut looks = self.inner.following.looks();
        let look = looks.entry(row.id).or_default();
        if let Some(why) = &problem
            && look.problem.as_ref() != Some(why)
        {
            tracing::warn!(client = %row.origin.client, dir = %row.origin.config_dir, error = %why, "can't import its new torrents; trying again");
        }
        look.problem = problem;
        look.checked = Some(now_ms());
    }

    /// Import the client's torrents that were new at the last look too.
    async fn bring_in(&self, row: &FollowRow) -> Result<(), CoreError> {
        let id = row.id;
        let known = self.db(move |db| db.followed_torrents(id)).await?;
        let (origin, map) = (row.origin.clone(), row.choices.path_map.clone());
        let download_dir = self.download_dir(row.space);
        let (found, known) = tokio::task::spawn_blocking(move || {
            let state: Result<ClientState, Text> =
                clients::load_some(&origin, Which::Except(&known));
            let found = state.map(|s| {
                (
                    client_import::summarize(&s, &map, &download_dir),
                    s.warnings,
                )
            });
            (found, known)
        })
        .await
        .expect("client reader panicked");
        let (found, warnings) = found.map_err(CoreError::InvalidRequest)?;

        // Here already, or left out under our id for it.
        let here = self.present(row.space);
        let (dealt_with, new): (Vec<Summary>, Vec<Summary>) = found
            .into_iter()
            .filter(|s| !s.leftover)
            .partition(|s| known.contains(&s.id) || here.contains(&s.id));
        let mut done: Vec<Settled> = dealt_with
            .into_iter()
            .map(|s| Settled {
                ids: vec![s.client_id, s.id],
                imported: false,
                to_take_over: None,
            })
            .collect();

        let retry = self.inner.following.pace().retry;
        let due: Vec<Summary> = {
            let mut looks = self.inner.following.looks();
            let look = looks.entry(id).or_default();
            let now: HashSet<String> = new.iter().map(|s| s.client_id.clone()).collect();
            look.failed.retain(|id, _| now.contains(id));
            look.warnings = warnings;
            let before = std::mem::replace(&mut look.noticed, now);
            new.into_iter()
                .filter(|s| before.contains(&s.client_id))
                .filter(|s| {
                    let failed = look.failed.get(&s.client_id);
                    failed.is_none_or(|(at, _)| at.elapsed() >= retry)
                })
                .collect()
        };
        let mut result = Ok(());
        if !due.is_empty() {
            match self.import_new(row, &due).await {
                Ok(imported) => done.extend(imported),
                Err(e) => result = Err(e),
            }
        }
        if !done.is_empty() {
            self.db(move |db| db.settle_followed(id, &done, now_ms()))
                .await?;
        }
        result
    }

    /// Import `due`, paused, and note why any of them couldn't be.
    async fn import_new(
        &self,
        row: &FollowRow,
        due: &[Summary],
    ) -> Result<Vec<Settled>, CoreError> {
        let path_map = row.choices.path_map.iter().map(|(from, to)| PathMapping {
            from: from.clone(),
            to: to.clone(),
        });
        let req = ImportRequest {
            config_dir: row.origin.config_dir.clone(),
            path_map: path_map.collect(),
            paused: true,
            filter: ImportFilter {
                ids: due.iter().map(|s| s.client_id.clone()).collect(),
                ..ImportFilter::default()
            },
            options: row.choices.options.clone(),
            login: None,
            take_over: false,
        };
        let report = self
            .import_torrents(row.space, row.origin.client, req, &Progress::none())
            .await?;
        for why in &report.warnings {
            tracing::warn!(client = %row.origin.client, %why, "importing its new torrents");
        }
        let here = self.present(row.space);
        let mut looks = self.inner.following.looks();
        let look = looks.entry(row.id).or_default();
        let mut done = Vec::new();
        for s in due {
            let why = report.skipped.iter().find(|k| k.name == s.name);
            let is_here = here.contains(&s.id);
            // It may have come in and been removed again since. It isn't to come back.
            if is_here || (why.is_none() && report.imported.contains(&s.name)) {
                look.failed.remove(&s.client_id);
                done.push(Settled {
                    ids: vec![s.client_id.clone(), s.id.clone()],
                    imported: true,
                    to_take_over: is_here.then(|| s.id.clone()),
                });
                continue;
            }
            let skip = ImportSkip {
                name: s.name.clone(),
                reason: why.map_or_else(|| text!("it couldn't be imported"), |k| k.reason.clone()),
            };
            look.failed
                .insert(s.client_id.clone(), (Instant::now(), skip));
        }
        Ok(done)
    }

    /// Take over those that came in, if the user chose that.
    async fn take_over_followed(&self, row: &FollowRow) -> Result<(), CoreError> {
        let id = row.id;
        let ids = self.db(move |db| db.followed_take_overs(id)).await?;
        let retry = self.inner.following.pace().retry;
        {
            let mut looks = self.inner.following.looks();
            let look = looks.entry(id).or_default();
            // No ids would mean every torrent still waiting in the space.
            if ids.is_empty() {
                look.took_over = None;
                return Ok(());
            }
            if let Some((at, left)) = &look.took_over
                && !left.is_empty()
                && at.elapsed() < retry
            {
                return Ok(());
            }
        }
        let req = TakeOverRequest {
            ids,
            logins: Vec::new(),
        };
        let report = self.take_over(row.space, &req).await?;
        if let Some(look) = self.inner.following.looks().get_mut(&id) {
            look.took_over = Some((Instant::now(), report.skipped));
        }
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }
}
