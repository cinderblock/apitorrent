//! Terminates a plugin whose JavaScript runs too long without yielding.
//!
//! A plugin's thread stamps the start of every event-loop turn (module evaluation, a
//! callback, a resolved promise) in [`RunShared::busy_since`]. One watchdog thread per host
//! checks those stamps; a turn older than the limit gets `terminate_execution` and a
//! recorded reason. Waiting (on timers, `fetch`, messages) is not a turn, so only code that
//! hogs the thread counts.
//!
//! The watchdog sleeps until the earliest moment a turn can be over the limit: a whole limit
//! from now when none is under way, and for good while no plugin runs.

use apitorrent_text::text;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Duration;

use deno_core::v8;

use crate::runtime::{RunShared, mono_ms};

/// How soon a turn that was stopped is stopped again, if it is still running.
const AGAIN_MS: u64 = 20;

struct Watched {
    run: Weak<RunShared>,
    isolate: v8::IsolateHandle,
}

#[derive(Default)]
struct Shared {
    watched: Mutex<Vec<Watched>>,
    /// Something new is watched, or it is time to stop.
    changed: Condvar,
    stop: AtomicBool,
}

pub(crate) struct Watchdog {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Watchdog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watchdog").finish_non_exhaustive()
    }
}

impl Watchdog {
    pub fn start(limit: Duration) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let thread_shared = shared.clone();
        let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX).max(1);
        std::thread::Builder::new()
            .name("plugin-watchdog".to_owned())
            .spawn(move || {
                let Shared {
                    watched,
                    changed,
                    stop,
                } = &*thread_shared;
                let mut watched = watched.lock().expect("watchdog lock poisoned");
                while !stop.load(Ordering::Acquire) {
                    let now = mono_ms();
                    let mut wait = limit_ms;
                    watched.retain(|w| {
                        let Some(run) = w.run.upgrade() else {
                            return false;
                        };
                        let since = run.busy_since.load(Ordering::Acquire);
                        if since == 0 {
                            return true;
                        }
                        let ran = now.saturating_sub(since);
                        if ran > limit_ms {
                            run.set_kill_reason(text!(
                                "the watchdog stopped it: its code ran for more than {ms} ms \
                                 without yielding",
                                ms = limit_ms
                            ));
                            w.isolate.terminate_execution();
                            wait = wait.min(AGAIN_MS);
                        } else {
                            wait = wait.min(limit_ms - ran);
                        }
                        true
                    });
                    let woken = if watched.is_empty() {
                        changed.wait(watched)
                    } else {
                        // One more, as only a turn over the limit is stopped.
                        let wait = Duration::from_millis(wait + 1);
                        changed
                            .wait_timeout(watched, wait)
                            .map(|(watched, _)| watched)
                            .map_err(|e| PoisonError::new(e.into_inner().0))
                    };
                    watched = woken.expect("watchdog lock poisoned");
                }
            })?;
        Ok(Self { shared })
    }

    pub fn watch(&self, run: &Arc<RunShared>, isolate: v8::IsolateHandle) {
        self.shared
            .watched
            .lock()
            .expect("watchdog lock poisoned")
            .push(Watched {
                run: Arc::downgrade(run),
                isolate,
            });
        self.shared.changed.notify_one();
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        // Under the lock, or a thread that is about to sleep would miss it.
        let watched = self.shared.watched.lock();
        self.shared.stop.store(true, Ordering::Release);
        drop(watched);
        self.shared.changed.notify_one();
    }
}
