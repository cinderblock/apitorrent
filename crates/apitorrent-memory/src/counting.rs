//! A global allocator that counts the bytes in live allocations.
//!
//! It wraps the system allocator and adds each allocation's size to one of a few counters,
//! picked per thread, so threads allocating at once don't fight over one cache line. Reading
//! adds the counters up. The count is of the sizes asked for: what the allocator rounds up
//! to, and what it keeps after a free, show as the difference from the system's figure.
//!
//! This is the crate's only `unsafe` code: `GlobalAlloc` is an unsafe trait.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};

/// Counts live allocations, around the system allocator. See the crate docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counting;

const SHARDS: usize = 32;

/// One counter on its own cache line. A shard can go below zero: a thread may free what
/// another allocated. The sum can't.
#[repr(align(128))]
struct Shard(AtomicIsize);

static COUNTS: [Shard; SHARDS] = [const { Shard(AtomicIsize::new(0)) }; SHARDS];
static NEXT_SHARD: AtomicUsize = AtomicUsize::new(0);
/// Set by the first allocation through [`Counting`]: until then it isn't the global
/// allocator, and there is nothing to report.
static INSTALLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    // A `const` thread local with no destructor: reading it never allocates, so the
    // allocator can use it.
    static SHARD: Cell<usize> = const { Cell::new(usize::MAX) };
}

fn shard() -> &'static AtomicIsize {
    let i = SHARD
        .try_with(|s| {
            let mut i = s.get();
            if i == usize::MAX {
                i = NEXT_SHARD.fetch_add(1, Ordering::Relaxed) % SHARDS;
                s.set(i);
            }
            i
        })
        // A thread being torn down: any counter will do.
        .unwrap_or(0);
    &COUNTS[i].0
}

#[allow(clippy::cast_possible_wrap)]
fn add(bytes: usize) {
    shard().fetch_add(bytes as isize, Ordering::Relaxed);
}

#[allow(clippy::cast_possible_wrap)]
fn sub(bytes: usize) {
    shard().fetch_sub(bytes as isize, Ordering::Relaxed);
}

// SAFETY: every call goes straight to `System` with the caller's arguments; the counters
// only watch.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is passed on unchanged.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            add(layout.size());
            INSTALLED.store(true, Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as in `alloc`.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            add(layout.size());
            INSTALLED.store(true, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: as in `alloc`.
        unsafe { System.dealloc(ptr, layout) };
        sub(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as in `alloc`.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                add(new_size - layout.size());
            } else {
                sub(layout.size() - new_size);
            }
        }
        p
    }
}

/// Bytes in Rust's live allocations, or `None` when [`Counting`] isn't the global
/// allocator (a test binary, say).
pub fn heap_live() -> Option<u64> {
    if !INSTALLED.load(Ordering::Relaxed) {
        return None;
    }
    let sum: isize = COUNTS.iter().map(|s| s.0.load(Ordering::Relaxed)).sum();
    // Counters read one after another can be caught between a thread's alloc and free.
    Some(u64::try_from(sum).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    // This test binary doesn't install `Counting`, so drive it directly.
    #[test]
    fn allocations_are_counted_until_freed() {
        let before: isize = COUNTS.iter().map(|s| s.0.load(Ordering::Relaxed)).sum();
        let layout = Layout::from_size_align(1000, 8).unwrap();
        // SAFETY: a non-zero layout, freed with the same layout and allocator.
        unsafe {
            let p = Counting.alloc(layout);
            assert!(!p.is_null());
            let p = Counting.realloc(p, layout, 3000);
            assert!(!p.is_null());
            let mid: isize = COUNTS.iter().map(|s| s.0.load(Ordering::Relaxed)).sum();
            assert_eq!(mid - before, 3000);
            Counting.dealloc(p, Layout::from_size_align(3000, 8).unwrap());
        }
        let after: isize = COUNTS.iter().map(|s| s.0.load(Ordering::Relaxed)).sum();
        assert_eq!(after, before);
        assert!(heap_live().is_some());
    }
}
