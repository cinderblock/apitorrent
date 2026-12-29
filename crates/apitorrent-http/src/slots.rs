//! How many files may be on their way out at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_media::in_use::{InUse, Use};

/// The files on their way out, by who gets them.
#[derive(Debug, Clone)]
pub struct Slots {
    now: Arc<Mutex<HashMap<String, usize>>>,
    in_use: InUse,
    most: usize,
    most_each: usize,
}

/// Held as long as an answer goes out.
#[derive(Debug)]
pub struct Slot {
    all: Slots,
    who: String,
    held: Use,
}

impl Slot {
    /// More of the answer went out.
    pub fn sent(&self) {
        self.held.sent();
    }
}

impl Slots {
    /// `most` at once, and `most_each` for each who gets them.
    pub fn new(in_use: &InUse, most: usize, most_each: usize) -> Self {
        Self {
            now: Arc::default(),
            in_use: in_use.clone(),
            most,
            most_each,
        }
    }

    /// How many have at least one.
    pub fn holders(&self) -> usize {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.len()
    }

    /// Take one, or wait up to `wait` for one to be free.
    pub async fn take_within(&self, who: &str, wait: Duration) -> Option<Slot> {
        let until = tokio::time::Instant::now() + wait;
        loop {
            let slot = self.take(who);
            if slot.is_some() || tokio::time::Instant::now() >= until {
                return slot;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn take(&self, who: &str) -> Option<Slot> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = now.get(who).copied().unwrap_or(0);
        if mine >= self.most_each || now.values().sum::<usize>() >= self.most {
            return None;
        }
        now.insert(who.to_owned(), mine + 1);
        Some(Slot {
            all: self.clone(),
            who: who.to_owned(),
            held: self.in_use.start(),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut now = self.all.now.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = now.get_mut(&self.who) {
            *n -= 1;
            if *n == 0 {
                now.remove(&self.who);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_run_out_and_come_back() {
        const MOST: usize = 64;
        const MOST_EACH: usize = 16;
        let in_use = InUse::default();
        let slots = Slots::new(&in_use, MOST, MOST_EACH);
        let mut one: Vec<_> = (0..MOST_EACH).map(|_| slots.take("a").unwrap()).collect();
        assert!(slots.take("a").is_none());
        assert_eq!(slots.holders(), 1);
        let others: Vec<_> = (0..MOST - MOST_EACH)
            .map(|i| slots.take(&format!("b{}", i / MOST_EACH)).unwrap())
            .collect();
        assert!(slots.take("c").is_none());
        one.pop();
        assert!(slots.take("c").is_some());
        assert!(in_use.is_open());
        drop((one, others));
        assert_eq!(slots.holders(), 0);
        assert!(!in_use.is_open());
    }
}
