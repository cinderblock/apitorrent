//! Handing freed memory back to the system.
//!
//! glibc keeps what a program frees, in up to eight pools per core, and by itself returns
//! only what lies at the end of a pool. A server that frees a lot now and then (a library
//! being loaded, a long list sent to the web UI) can come to hold more spare memory than
//! memory in use. [`keep_trimmed`] watches for that and asks glibc to return it.
//!
//! A trim returns whole pages, so every pool keeps the pages where something small is still
//! in use. [`limit_pools`] has the threads share a few pools, which leaves far fewer.
//!
//! Only on glibc: other allocators return memory on their own, or have no such call.

use std::time::Duration;

/// How often the spare memory is looked at.
const CHECK_EVERY: Duration = Duration::from_mins(1);

/// How far the spare memory may grow past what the last trim couldn't return.
const SLACK: u64 = 32 * 1024 * 1024;

/// How far it may stay past that while nothing changes: what starting up, or a download that
/// ended, left behind.
const QUIET_SLACK: u64 = 4 * 1024 * 1024;

/// Spare memory that changed by less than this since the last look is quiet.
const QUIET: u64 = 1024 * 1024;

/// How many pools the threads share. Four left as little behind after a trim as two did, and
/// transfers over loopback were as fast as with glibc's own limit (eight per core).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const POOLS: i32 = 4;

/// Have the threads share a few of glibc's memory pools. Call it before any thread starts:
/// pools already made stay. `MALLOC_ARENA_MAX` in the environment wins. Does nothing where
/// the allocator isn't glibc's.
pub fn limit_pools() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
        imp::limit_pools(POOLS);
    }
}

/// Decides when a trim is worth it.
///
/// Spare memory is counted as private memory that isn't in Rust's live allocations, so it
/// includes what no trim can return: V8's and SQLite's memory and the threads' stacks. That
/// part becomes the floor, and only growth past it counts. A busy server uses its spare memory
/// again and again, so it may keep more of it than a quiet one.
#[derive(Debug, Default)]
struct Trimmer {
    floor: u64,
    last: Option<u64>,
}

impl Trimmer {
    fn is_due(&mut self, spare: u64) -> bool {
        self.floor = self.floor.min(spare);
        let quiet = self
            .last
            .replace(spare)
            .is_some_and(|last| last.abs_diff(spare) < QUIET);
        spare - self.floor >= if quiet { QUIET_SLACK } else { SLACK }
    }

    fn trimmed(&mut self, spare: u64) {
        self.floor = spare;
        self.last = Some(spare);
    }
}

/// Private memory that isn't in Rust's live allocations, or `None` where either is unknown.
fn spare() -> Option<u64> {
    let private = crate::process()?.private?;
    Some(private.saturating_sub(crate::heap_live()?))
}

/// Start a thread that returns freed memory to the system when much is being kept. Does
/// nothing where the allocator isn't glibc's.
pub fn keep_trimmed() {
    if !imp::AVAILABLE {
        return;
    }
    // Its own thread: a trim holds up whoever calls it, and must not hold up a runtime.
    let spawned = std::thread::Builder::new()
        .name("memory-trim".to_owned())
        .spawn(|| {
            let mut trimmer = Trimmer::default();
            loop {
                std::thread::sleep(CHECK_EVERY);
                check(&mut trimmer);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "freed memory won't be returned to the system");
    }
}

fn check(trimmer: &mut Trimmer) {
    let Some(before) = spare() else { return };
    if !trimmer.is_due(before) {
        return;
    }
    let start = std::time::Instant::now();
    imp::trim();
    let took = start.elapsed();
    let after = spare().unwrap_or(before);
    trimmer.trimmed(after);
    tracing::debug!(
        before_mib = before >> 20,
        after_mib = after >> 20,
        ?took,
        "returned freed memory to the system"
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    #![allow(unsafe_code)]

    pub(super) const AVAILABLE: bool = true;

    pub(super) fn trim() {
        // SAFETY: thread-safe, and touches only memory that is already free. 0 is how much
        // to leave at the top of the main pool.
        unsafe { libc::malloc_trim(0) };
    }

    pub(super) fn limit_pools(most: i32) {
        // SAFETY: sets one of the allocator's own numbers, under its lock. It can only refuse
        // a number out of range, and then keeps its default.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, most) };
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
mod imp {
    pub(super) const AVAILABLE: bool = false;

    pub(super) fn trim() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn a_trim_is_due_once_enough_is_spare() {
        let mut t = Trimmer::default();
        assert!(!t.is_due(31 * MIB));
        // Below the slack nothing was trimmed, so 31 MiB is still spare, not the floor.
        assert!(t.is_due(32 * MIB));
    }

    #[test]
    fn a_quiet_server_keeps_less() {
        let mut t = Trimmer::default();
        // Just started.
        assert!(!t.is_due(14 * MIB));
        assert!(t.is_due(14 * MIB));
        t.trimmed(5 * MIB);
        assert!(!t.is_due(5 * MIB));
        // A download, then nothing.
        assert!(!t.is_due(25 * MIB));
        assert!(!t.is_due(18 * MIB));
        assert!(t.is_due(18 * MIB));
        t.trimmed(8 * MIB);
        assert!(!t.is_due(11 * MIB));
        assert!(!t.is_due(11 * MIB), "not worth it");
    }

    #[test]
    fn what_a_trim_leaves_does_not_count_again() {
        let mut t = Trimmer::default();
        assert!(t.is_due(300 * MIB));
        t.trimmed(50 * MIB);
        assert!(!t.is_due(50 * MIB));
        assert!(!t.is_due(81 * MIB));
        assert!(t.is_due(82 * MIB));
    }

    #[test]
    fn the_floor_follows_the_spare_memory_down() {
        let mut t = Trimmer::default();
        t.trimmed(100 * MIB);
        // A plugin was stopped, say.
        assert!(!t.is_due(20 * MIB));
        assert!(t.is_due(52 * MIB));
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn a_trim_returns_freed_memory() {
        // Small blocks, with every 64th kept, so the free ones can't be returned without it.
        let mut blocks: Vec<Option<Vec<u8>>> =
            (0..64 * 1024).map(|_| Some(vec![1; 1024])).collect();
        for (i, b) in blocks.iter_mut().enumerate() {
            if i % 64 != 0 {
                *b = None;
            }
        }
        let private = || crate::process().unwrap().private.unwrap();
        let before = private();
        imp::trim();
        let after = private();
        assert!(
            after + 32 * MIB < before,
            "{} MiB before, {} after",
            before / MIB,
            after / MIB
        );
        drop(blocks);
    }
}
