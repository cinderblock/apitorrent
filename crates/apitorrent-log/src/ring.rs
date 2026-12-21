//! The newest lines of a log, numbered so a reader can ask for what it hasn't seen.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use apitorrent_memory::heap;

/// Longer messages are cut, so one log call can't fill a ring's memory.
pub const MAX_MESSAGE: usize = 8 * 1024;

/// What a [`Ring`] needs to know of the lines it keeps.
pub trait Line {
    /// Bytes of heap memory the line holds.
    fn heap_bytes(&self) -> usize;
}

/// Keeps the newest lines: at most `max_lines` of them, holding at most `max_bytes`.
#[derive(Debug)]
pub struct Ring<T> {
    max_lines: usize,
    max_bytes: usize,
    inner: Mutex<Inner<T>>,
}

#[derive(Debug)]
struct Inner<T> {
    lines: VecDeque<T>,
    /// What `lines` hold, by [`Line::heap_bytes`].
    bytes: usize,
    /// The number of the first line in `lines`, or of the next one when there is none.
    first: u64,
}

impl<T: Line> Ring<T> {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            max_lines: max_lines.max(1),
            max_bytes,
            inner: Mutex::new(Inner {
                lines: VecDeque::new(),
                bytes: 0,
                first: 1,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        self.inner.lock().expect("log lock poisoned")
    }

    pub fn push(&self, line: T) {
        let bytes = line.heap_bytes();
        let mut inner = self.lock();
        while !inner.lines.is_empty()
            && (inner.lines.len() >= self.max_lines || inner.bytes + bytes > self.max_bytes)
        {
            let old = inner.lines.pop_front().expect("not empty");
            inner.bytes -= old.heap_bytes();
            inner.first += 1;
        }
        inner.bytes += bytes;
        inner.lines.push_back(line);
    }

    /// The lines after number `after` (0 for all of them), oldest first, made into what the
    /// caller wants of each and its number. Numbers start at 1 and grow by one per line.
    pub fn since<R>(&self, after: u64, mut each: impl FnMut(u64, &T) -> R) -> Vec<R> {
        let inner = self.lock();
        let skip = after.saturating_add(1).saturating_sub(inner.first);
        (inner.first..)
            .zip(&inner.lines)
            .skip(usize::try_from(skip).unwrap_or(usize::MAX))
            .map(|(seq, line)| each(seq, line))
            .collect()
    }

    /// Whether older lines had to make room.
    pub fn overflowed(&self) -> bool {
        self.lock().first > 1
    }

    /// Bytes of heap memory the ring holds.
    pub fn heap_bytes(&self) -> u64 {
        let inner = self.lock();
        heap::deque(&inner.lines) + inner.bytes as u64
    }
}

/// `message`, cut to about [`MAX_MESSAGE`] bytes, saying so.
pub fn cut(mut message: String) -> String {
    if message.len() > MAX_MESSAGE {
        let mut end = MAX_MESSAGE;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push_str(" … (truncated)");
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Line for String {
        fn heap_bytes(&self) -> usize {
            self.len()
        }
    }

    fn lines(ring: &Ring<String>, after: u64) -> Vec<String> {
        ring.since(after, |seq, l| format!("{seq}:{l}"))
    }

    #[test]
    fn keeps_the_newest_lines() {
        let ring = Ring::new(3, usize::MAX);
        assert!(lines(&ring, 0).is_empty());
        for i in 1..=5 {
            assert_eq!(ring.overflowed(), i > 4, "before line {i}");
            ring.push(format!("m{i}"));
        }
        assert_eq!(lines(&ring, 0), ["3:m3", "4:m4", "5:m5"]);
        assert_eq!(lines(&ring, 4), ["5:m5"]);
        assert!(lines(&ring, 5).is_empty());
        assert!(lines(&ring, u64::MAX).is_empty());
    }

    #[test]
    fn keeps_to_its_bytes() {
        let ring = Ring::new(100, 10);
        for _ in 0..9 {
            ring.push("four".to_owned());
        }
        assert_eq!(lines(&ring, 0).len(), 2);
        // One line over the limit still shows, alone.
        ring.push("a line of more than ten bytes".to_owned());
        assert_eq!(lines(&ring, 0).len(), 1);
        ring.push("four".to_owned());
        assert_eq!(lines(&ring, 0), ["11:four"]);
    }

    #[test]
    fn cuts_long_messages() {
        assert_eq!(cut("short".to_owned()), "short");
        let long = cut("é".repeat(MAX_MESSAGE));
        assert!(long.ends_with("(truncated)"));
        assert!(long.len() < MAX_MESSAGE + 32);
    }
}
