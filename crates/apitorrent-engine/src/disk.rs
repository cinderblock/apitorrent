//! A fixed set of threads for the disk reads that serve peers.
//!
//! Each read used to be its own `spawn_blocking` job. While seeding to many peers, tokio's
//! blocking pool then grew a thread per read in flight (100–167 seeding 3 torrents to 8
//! peers), and glibc kept the freed read buffers in each thread's own arena: ~55 MiB of
//! the 235 MiB peak in that test. A fixed pool caps both, the way libtorrent's
//! `aio_threads` does.

use std::sync::{Arc, Mutex, mpsc};

/// Read threads per session. libtorrent's default `aio_threads` is 10.
const THREADS: usize = 10;

type Job = Box<dyn FnOnce() + Send>;

/// Runs jobs on [`THREADS`] threads, in the order they're queued. The threads end when
/// the pool is dropped and the queue is empty.
#[derive(Debug)]
pub(crate) struct DiskPool {
    tx: mpsc::Sender<Job>,
}

impl DiskPool {
    pub(crate) fn new() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..THREADS {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("disk-read-{i}"))
                .spawn(move || {
                    loop {
                        // Hold the lock only to take a job, not while running it.
                        let job = rx.lock().expect("disk queue poisoned").recv();
                        match job {
                            Ok(job) => job(),
                            Err(mpsc::RecvError) => return,
                        }
                    }
                })?;
        }
        Ok(Self { tx })
    }

    /// Queue `job` to run on one of the pool's threads.
    pub(crate) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.tx
            .send(Box::new(job))
            .expect("disk threads outlive the pool");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_every_job() {
        let pool = DiskPool::new().unwrap();
        let (tx, rx) = mpsc::channel();
        for i in 0..100 {
            let tx = tx.clone();
            pool.spawn(move || tx.send(i).unwrap());
        }
        drop(tx);
        let mut got: Vec<i32> = rx.iter().collect();
        got.sort_unstable();
        assert_eq!(got, (0..100).collect::<Vec<_>>());
    }

    #[test]
    fn runs_jobs_at_once() {
        // A job that waits for every other job only finishes if THREADS run together.
        let pool = DiskPool::new().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(THREADS));
        let (tx, rx) = mpsc::channel();
        for _ in 0..THREADS {
            let (barrier, tx) = (barrier.clone(), tx.clone());
            pool.spawn(move || {
                barrier.wait();
                tx.send(()).unwrap();
            });
        }
        drop(tx);
        assert_eq!(rx.iter().count(), THREADS);
    }
}
