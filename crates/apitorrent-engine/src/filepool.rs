//! The data files a session keeps open.
//!
//! Every torrent reads and writes its files through handles kept here, and only so many
//! stay open: opening one more closes the one used longest ago. A process may only have so
//! many files open (1,024 by default under systemd), and a seedbox can hold many more
//! torrents than that.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::reserve::Reserves;

/// Names one file in the pool: its storage's id and the file's index there.
pub(crate) type Key = (u64, usize);

/// Open files shared by every torrent in a session, closed least recently used first.
#[derive(Debug)]
pub struct FilePool {
    capacity: AtomicUsize,
    next_id: AtomicU64,
    inner: Mutex<Inner>,
    /// What reserving space shares across the torrents.
    pub(crate) reserves: Reserves,
}

#[derive(Debug, Default)]
struct Inner {
    /// Each open file and when it was last used.
    open: HashMap<Key, (Arc<File>, u64)>,
    /// The open files by last use, oldest first.
    by_use: BTreeMap<u64, Key>,
    clock: u64,
}

impl Inner {
    fn touch(&mut self, key: Key) -> Option<Arc<File>> {
        self.clock += 1;
        let now = self.clock;
        let (file, used) = self.open.get_mut(&key)?;
        self.by_use.remove(used);
        *used = now;
        self.by_use.insert(now, key);
        Some(file.clone())
    }

    fn remove(&mut self, key: Key) -> Option<Arc<File>> {
        let (file, used) = self.open.remove(&key)?;
        self.by_use.remove(&used);
        Some(file)
    }
}

impl FilePool {
    /// A pool keeping at most `capacity` files open (at least one).
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: AtomicUsize::new(capacity.max(1)),
            next_id: AtomicU64::new(0),
            inner: Mutex::new(Inner::default()),
            reserves: Reserves::default(),
        }
    }

    /// Most files kept open at once.
    pub fn capacity(&self) -> usize {
        self.capacity.load(Ordering::Relaxed)
    }

    /// Keep at most `capacity` files open (at least one), closing the least recently used
    /// at once if more are.
    pub fn set_capacity(&self, capacity: usize) {
        let capacity = capacity.max(1);
        self.capacity.store(capacity, Ordering::Relaxed);
        let closed = Self::trim(&mut self.lock(), capacity);
        drop(closed);
    }

    /// Close the least recently used files past `capacity`, returning them to drop
    /// outside the lock.
    fn trim(inner: &mut Inner, capacity: usize) -> Vec<Arc<File>> {
        let mut closed = Vec::new();
        while inner.open.len() > capacity {
            let (_, oldest) = inner.by_use.pop_first().expect("open files are in by_use");
            closed.extend(inner.open.remove(&oldest).map(|(f, _)| f));
        }
        closed
    }

    /// Files open now.
    pub fn open_count(&self) -> usize {
        self.lock().open.len()
    }

    /// A new id for a storage's keys.
    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("file pool lock poisoned")
    }

    /// The file under `key`, if it is open.
    pub(crate) fn get(&self, key: Key) -> Option<Arc<File>> {
        self.lock().touch(key)
    }

    /// Keep `file` open under `key`, closing the least recently used files past capacity.
    /// A file still in use elsewhere closes when that use ends.
    pub(crate) fn insert(&self, key: Key, file: Arc<File>) {
        let mut closed = Vec::new();
        {
            let mut inner = self.lock();
            closed.extend(inner.remove(key));
            inner.clock += 1;
            let now = inner.clock;
            inner.open.insert(key, (file, now));
            inner.by_use.insert(now, key);
            closed.extend(Self::trim(&mut inner, self.capacity()));
        }
        // Closing can take a while; not under the lock.
        drop(closed);
    }

    /// Close the file under `key`.
    pub(crate) fn remove(&self, key: Key) {
        let closed = self.lock().remove(key);
        drop(closed);
    }

    /// Close every file of the storage with id `id`.
    pub(crate) fn remove_all(&self, id: u64) {
        let closed: Vec<Arc<File>> = {
            let mut inner = self.lock();
            let keys: Vec<Key> = inner.open.keys().filter(|k| k.0 == id).copied().collect();
            keys.into_iter().filter_map(|k| inner.remove(k)).collect()
        };
        drop(closed);
    }
}

/// Raise this process's soft limit on open files to its hard limit, as a long-running
/// service with many torrents needs. systemd starts services with a soft limit of 1,024
/// and a much higher hard limit, and expects them to raise it. Returns the limit before
/// and after, or `None` where there is no such limit (Windows).
pub fn raise_open_file_limit() -> io::Result<Option<(u64, u64)>> {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let limit = getrlimit(Resource::Nofile);
        let before = limit.current.unwrap_or(u64::MAX);
        let hard = limit.maximum.unwrap_or(u64::MAX);
        // macOS refuses a soft limit above OPEN_MAX.
        #[cfg(target_os = "macos")]
        let hard = hard.min(10_240);
        if before >= hard {
            return Ok(Some((before, before)));
        }
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(hard),
                maximum: limit.maximum,
            },
        )?;
        Ok(Some((before, hard)))
    }
    #[cfg(not(unix))]
    {
        Ok(None)
    }
}

/// This process's soft limit on open files, where there is one.
pub(crate) fn open_file_limit() -> Option<u64> {
    #[cfg(unix)]
    {
        rustix::process::getrlimit(rustix::process::Resource::Nofile).current
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> Arc<File> {
        Arc::new(tempfile::tempfile().unwrap())
    }

    #[test]
    fn closes_the_least_recently_used_past_capacity() {
        let pool = FilePool::new(2);
        pool.insert((0, 0), file());
        pool.insert((0, 1), file());
        assert!(pool.get((0, 0)).is_some()); // (0, 1) is now the oldest.
        pool.insert((1, 0), file());
        assert_eq!(pool.open_count(), 2);
        assert!(pool.get((0, 1)).is_none());
        assert!(pool.get((0, 0)).is_some());
        assert!(pool.get((1, 0)).is_some());
    }

    #[test]
    fn removes_one_file_or_a_whole_storage() {
        let pool = FilePool::new(8);
        let a = pool.next_id();
        let b = pool.next_id();
        assert_ne!(a, b);
        for i in 0..3 {
            pool.insert((a, i), file());
        }
        pool.insert((b, 0), file());
        pool.remove((a, 1));
        assert!(pool.get((a, 1)).is_none());
        pool.remove_all(a);
        assert_eq!(pool.open_count(), 1);
        assert!(pool.get((b, 0)).is_some());
    }

    #[test]
    fn replacing_a_file_keeps_one_entry() {
        let pool = FilePool::new(2);
        pool.insert((0, 0), file());
        pool.insert((0, 0), file());
        pool.insert((0, 1), file());
        assert_eq!(pool.open_count(), 2);
        assert!(pool.get((0, 0)).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn the_soft_limit_can_be_raised_to_the_hard_limit() {
        let (before, after) = raise_open_file_limit().unwrap().unwrap();
        assert!(after >= before);
        assert_eq!(open_file_limit().unwrap_or(u64::MAX), after);
    }
}
