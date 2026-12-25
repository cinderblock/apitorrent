//! Background jobs: work too long for a request to wait on (an import, a take-over, the
//! hashing for a new torrent).
//! A job runs on its own task; requests read its progress and, once it ends, its outcome.
//! Jobs live in memory only: a restart forgets them (the work they finished stays done).

use apitorrent_text::{Text, text};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{ClientKind, Job, JobKind, JobOutcome, JobProgress};

use crate::create::Made;

/// Finished jobs kept for reading back, oldest dropped first.
const KEEP_FINISHED: usize = 32;

#[derive(Default)]
pub(crate) struct Jobs {
    inner: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    jobs: BTreeMap<u64, Job>,
    /// What tells a running job to stop, for those that can.
    cancels: BTreeMap<u64, Arc<AtomicBool>>,
    /// The torrents that finished jobs made, for as long as the job is kept.
    made: BTreeMap<u64, Arc<Made>>,
}

impl State {
    fn runs(&self, kind: JobKind, space: SpaceId) -> bool {
        self.jobs
            .values()
            .any(|j| j.kind == kind && j.space == space && j.outcome.is_none())
    }
}

impl Jobs {
    /// A new running job of `kind` in `space`, unless one of that kind already runs there.
    pub(crate) fn start(
        self: &Arc<Self>,
        kind: JobKind,
        client: Option<ClientKind>,
        space: SpaceId,
    ) -> Option<Progress> {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        if s.runs(kind, space) {
            return None;
        }
        s.next += 1;
        let id = s.next;
        s.jobs.insert(
            id,
            Job {
                id,
                kind,
                client,
                space,
                started_at: now_ms(),
                finished_at: None,
                progress: JobProgress::default(),
                outcome: None,
            },
        );
        Some(Progress {
            jobs: Some(Arc::clone(self)),
            id,
        })
    }

    /// Whether a job of `kind` runs in `space`.
    pub(crate) fn runs(&self, kind: JobKind, space: SpaceId) -> bool {
        self.inner
            .lock()
            .expect("jobs lock poisoned")
            .runs(kind, space)
    }

    pub(crate) fn get(&self, id: u64) -> Option<Job> {
        self.inner
            .lock()
            .expect("jobs lock poisoned")
            .jobs
            .get(&id)
            .cloned()
    }

    /// The space's jobs, oldest first.
    pub(crate) fn in_space(&self, space: SpaceId) -> Vec<Job> {
        self.inner
            .lock()
            .expect("jobs lock poisoned")
            .jobs
            .values()
            .filter(|j| j.space == space)
            .cloned()
            .collect()
    }

    /// Let a running job be cancelled: the flag it has to look at.
    pub(crate) fn cancellable(&self, id: u64) -> Arc<AtomicBool> {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        Arc::clone(s.cancels.entry(id).or_default())
    }

    /// Tell a running job to stop. `false`: it can't be told, or has ended.
    pub(crate) fn cancel(&self, id: u64) -> bool {
        let s = self.inner.lock().expect("jobs lock poisoned");
        s.cancels
            .get(&id)
            .inspect(|flag| flag.store(true, Ordering::Relaxed))
            .is_some()
    }

    /// Drop a finished job, and what it made. `false`: it still runs.
    pub(crate) fn forget(&self, id: u64) -> bool {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        if s.jobs.get(&id).is_some_and(|j| j.outcome.is_none()) {
            return false;
        }
        s.jobs.remove(&id);
        s.made.remove(&id);
        true
    }

    /// Keep what a job made for as long as the job is kept.
    pub(crate) fn keep_made(&self, id: u64, made: Arc<Made>) {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        if s.jobs.contains_key(&id) {
            s.made.insert(id, made);
        }
    }

    pub(crate) fn made(&self, id: u64) -> Option<Arc<Made>> {
        let s = self.inner.lock().expect("jobs lock poisoned");
        s.made.get(&id).cloned()
    }

    pub(crate) fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        if let Some(j) = s.jobs.get_mut(&id) {
            f(j);
        }
    }

    fn finish(&self, id: u64, outcome: JobOutcome) {
        let mut s = self.inner.lock().expect("jobs lock poisoned");
        if let Some(j) = s.jobs.get_mut(&id) {
            j.finished_at = Some(now_ms());
            j.progress.current = None;
            j.outcome = Some(outcome);
        }
        s.cancels.remove(&id);
        let finished: Vec<u64> = s
            .jobs
            .values()
            .filter(|j| j.outcome.is_some())
            .map(|j| j.id)
            .collect();
        for old in finished
            .iter()
            .take(finished.len().saturating_sub(KEEP_FINISHED))
        {
            s.jobs.remove(old);
            s.made.remove(old);
        }
    }
}

/// Reports one job's progress. `Progress::none()` reports nowhere (a caller that waits for
/// the result anyway). Dropped without finishing (a panic), the job ends as failed.
pub struct Progress {
    jobs: Option<Arc<Jobs>>,
    id: u64,
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Progress")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Progress {
    #[must_use]
    pub fn none() -> Self {
        Self { jobs: None, id: 0 }
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Start a phase: what it does, and how many steps the whole job now has (0: unknown).
    pub fn phase(&self, phase: Text, total: u32) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| {
                j.progress.phase = phase;
                j.progress.total = total.into();
                j.progress.current = None;
            });
        }
    }

    /// Count from 0 again, for a job that goes over the same things a second time.
    pub(crate) fn restart(&self) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| j.progress.done = 0);
        }
    }

    /// Start a phase measured in bytes, from 0.
    pub(crate) fn bytes_phase(&self, phase: Text, total: u64) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| {
                j.progress = JobProgress {
                    phase,
                    done: 0,
                    total,
                    bytes: true,
                    current: None,
                };
            });
        }
    }

    /// `n` more bytes done.
    pub(crate) fn bytes(&self, n: u64) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| {
                j.progress.done = j.progress.done.saturating_add(n);
            });
        }
    }

    /// `n` bytes done in all.
    pub(crate) fn bytes_done(&self, n: u64) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| j.progress.done = n);
        }
    }

    /// One more step done.
    pub fn step(&self, current: Option<&str>) {
        self.steps(1, current);
    }

    /// `n` more steps done; `current` is what comes next.
    pub fn steps(&self, n: u32, current: Option<&str>) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| {
                j.progress.done = j.progress.done.saturating_add(n.into());
                j.progress.current = current.map(str::to_owned);
            });
        }
    }

    /// What is being worked on now, without counting a step.
    pub fn working_on(&self, current: &str) {
        if let Some(jobs) = &self.jobs {
            jobs.update(self.id, |j| j.progress.current = Some(current.to_owned()));
        }
    }

    pub(crate) fn finish(mut self, outcome: JobOutcome) {
        if let Some(jobs) = self.jobs.take() {
            jobs.update(self.id, |j| {
                j.progress.done = j.progress.done.max(j.progress.total);
            });
            jobs.finish(self.id, outcome);
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if let Some(jobs) = self.jobs.take() {
            jobs.finish(
                self.id,
                JobOutcome::Failed {
                    message: text!("the job stopped unexpectedly"),
                },
            );
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_running_job_of_a_kind_per_space() {
        let jobs = Arc::new(Jobs::default());
        let p = jobs
            .start(JobKind::Import, Some(ClientKind::Deluge), 1)
            .unwrap();
        assert!(
            jobs.start(JobKind::Import, Some(ClientKind::Deluge), 1)
                .is_none()
        );
        assert!(
            jobs.start(JobKind::Import, Some(ClientKind::Deluge), 2)
                .is_some()
        );
        assert!(jobs.start(JobKind::TakeOver, None, 1).is_some());
        p.phase(Text::raw("Adding"), 4);
        p.step(Some("b"));
        let j = jobs.get(1).unwrap();
        assert_eq!((j.progress.done, j.progress.total), (1, 4));
        assert_eq!(j.progress.current.as_deref(), Some("b"));
        p.finish(JobOutcome::Failed {
            message: Text::raw("x"),
        });
        let j = jobs.get(1).unwrap();
        assert_eq!(j.progress.done, 4);
        assert!(j.finished_at.is_some());
        assert!(
            jobs.start(JobKind::Import, Some(ClientKind::Deluge), 1)
                .is_some()
        );
    }

    #[test]
    fn a_dropped_job_fails() {
        let jobs = Arc::new(Jobs::default());
        drop(jobs.start(JobKind::TakeOver, None, 1).unwrap());
        assert!(matches!(
            jobs.get(1).unwrap().outcome,
            Some(JobOutcome::Failed { .. })
        ));
    }

    #[test]
    fn old_finished_jobs_are_dropped() {
        let jobs = Arc::new(Jobs::default());
        for _ in 0..KEEP_FINISHED + 5 {
            jobs.start(JobKind::TakeOver, None, 1)
                .unwrap()
                .finish(JobOutcome::Failed {
                    message: Text::default(),
                });
        }
        assert_eq!(jobs.in_space(1).len(), KEEP_FINISHED);
        assert!(jobs.get(1).is_none());
    }
}
