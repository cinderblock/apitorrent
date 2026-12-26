//! Letting a fast TCP connection's data gather before waking anyone for it.
//!
//! On a fast link, data comes a packet at a time, and waking for each costs more than reading it.
//! Linux can hold back the wake-up until enough has come (`SO_RCVLOWAT`). Elsewhere this does
//! nothing.

use std::future::Future as _;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::{Instant, Sleep};

/// How long each look at the rate lasts.
const LOOK_MICROS: u64 = 5_000;
const LOOK: Duration = Duration::from_micros(LOOK_MICROS);
/// Bytes in a millisecond that make a connection fast: 64 Mbit/s.
const FAST: u64 = 8 * 1024;
/// Reads in a look that make it worth it. A lost packet that comes at last brings much at once,
/// in few reads, and so does a network card that merges packets.
const OFTEN: u64 = 10;
/// Looks in a row that have to be fast before we wait for more: 50 ms. Over a slow or lossy link,
/// data comes in short bursts, and waiting after one of those only loses time.
const STEADY: u32 = 10;
/// The most to let gather. It stays below what the peer connections read at once.
const MOST: u64 = 48 * 1024;
/// How long to wait for that much. After this, what has come is read.
const PATIENCE: Duration = Duration::from_millis(5);

#[derive(Debug, Default)]
pub(crate) struct Gather {
    since: Option<Instant>,
    bytes: u64,
    reads: u64,
    /// Fast looks in a row.
    steady: u32,
    /// How much has to come before we are woken. 0: any.
    mark: u64,
    /// Ends the wait for `mark`. Kept, so that waiting allocates nothing.
    patience: Option<Pin<Box<Sleep>>>,
    waiting: bool,
}

impl Gather {
    /// `n` bytes were read.
    pub fn read(&mut self, stream: &TcpStream, n: usize) {
        self.waiting = false;
        self.bytes += n as u64;
        self.reads += 1;
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        let looked = now.saturating_duration_since(since);
        if looked < LOOK {
            return;
        }
        let looked = u64::try_from(looked.as_micros()).unwrap_or(u64::MAX);
        let mark = self.judge(looked);
        self.start_over(Some(now));
        if mark.abs_diff(self.mark) > FAST || (mark == 0) != (self.mark == 0) {
            self.set(stream, mark);
        }
    }

    /// How much to let gather, now that a look has ended after `looked` microseconds.
    fn judge(&mut self, looked: u64) -> u64 {
        let per_ms = self.bytes * 1000 / looked;
        // Once we wait for more, reads are few because of it.
        let often = self.mark > 0 || self.reads * LOOK_MICROS >= OFTEN * looked;
        if per_ms < FAST || !often {
            self.steady = 0;
            return 0;
        }
        self.steady = self.steady.saturating_add(1);
        if self.steady < STEADY {
            return 0;
        }
        // About a millisecond's worth, so it adds that much delay. In steps, so that a steady rate
        // doesn't set it again and again.
        per_ms.next_multiple_of(FAST).min(MOST)
    }

    /// Nothing could be read, and the system wakes us once `mark` has come. Returns whether to
    /// read again, since that took too long.
    pub fn poll_give_up(&mut self, stream: &TcpStream, cx: &mut Context<'_>) -> bool {
        if self.mark == 0 {
            return false;
        }
        let end = Instant::now() + PATIENCE;
        let patience = self
            .patience
            .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(end)));
        if !self.waiting {
            patience.as_mut().reset(end);
            self.waiting = true;
        }
        if patience.as_mut().poll(cx) == Poll::Pending {
            return false;
        }
        self.waiting = false;
        self.start_over(None);
        self.steady = 0;
        // Linux looks at what is there already when this changes, and wakes us for it.
        self.set(stream, 0);
        true
    }

    fn start_over(&mut self, since: Option<Instant>) {
        self.since = since;
        self.bytes = 0;
        self.reads = 0;
    }

    fn set(&mut self, stream: &TcpStream, mark: u64) {
        self.mark = if low_water(stream, mark.max(1)) {
            mark
        } else {
            0
        };
    }
}

/// Set how much has to arrive before the socket counts as readable. Returns whether it did.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn low_water(stream: &TcpStream, bytes: u64) -> bool {
    use std::os::fd::AsRawFd as _;
    let Ok(bytes) = libc::c_int::try_from(bytes) else {
        return false;
    };
    #[allow(clippy::cast_possible_truncation)] // the size of an int
    let len = size_of_val(&bytes) as libc::socklen_t;
    // SAFETY: the descriptor is open as long as `stream` is borrowed, and the option takes a
    // pointer to an int and its size, which outlive the call.
    let done = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVLOWAT,
            (&raw const bytes).cast(),
            len,
        )
    };
    done == 0
}

#[cfg(not(target_os = "linux"))]
fn low_water(_: &TcpStream, _: u64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mark after a look of the usual length with `reads` reads of `size` bytes each.
    fn look(gather: &mut Gather, reads: u64, size: u64) -> u64 {
        gather.reads = reads;
        gather.bytes = reads * size;
        gather.mark = gather.judge(LOOK_MICROS);
        gather.mark
    }

    #[test]
    fn waits_for_more_only_in_a_steady_fast_transfer() {
        let mut gather = Gather::default();
        // Bursts, as over a lossy link: fast for a while, then slow.
        for _ in 0..5 {
            for _ in 1..STEADY {
                assert_eq!(look(&mut gather, 100, 1448), 0);
            }
            assert_eq!(look(&mut gather, 10, 1448), 0);
        }
        // Much at once in few reads doesn't count.
        for _ in 0..2 * STEADY {
            assert_eq!(look(&mut gather, 3, 60_000), 0);
        }
        for _ in 1..STEADY {
            assert_eq!(look(&mut gather, 100, 1448), 0);
        }
        // 145 kB in 5 ms, rounded up to a whole step.
        assert_eq!(look(&mut gather, 100, 1448), 32 * 1024);
        // Now reads are few, and that's fine as long as it is fast.
        assert_eq!(look(&mut gather, 5, 32 * 1024), 32 * 1024);
        assert_eq!(look(&mut gather, 5, 1448), 0);
        assert_eq!(look(&mut gather, 100, 1448), 0);
    }
}
