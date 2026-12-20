//! Estimates of the heap memory a collection owns, from its capacity, for the structures
//! that report what they hold. They count the collection's own buffer, not what its
//! elements own in turn: callers add that where it matters.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

fn bytes(n: usize) -> u64 {
    n as u64
}

pub fn vec<T>(v: &Vec<T>) -> u64 {
    bytes(v.capacity() * size_of::<T>())
}

pub fn deque<T>(v: &VecDeque<T>) -> u64 {
    bytes(v.capacity() * size_of::<T>())
}

pub fn string(s: &String) -> u64 {
    bytes(s.capacity())
}

pub fn path(p: &std::path::PathBuf) -> u64 {
    bytes(p.capacity())
}

/// A slice the value owns alone, such as a `Box<[T]>`.
pub fn slice<T>(s: &[T]) -> u64 {
    bytes(size_of_val(s))
}

/// A swiss table (std's `HashMap` and `HashSet`) with room for `capacity` entries of `T`:
/// a power of two of buckets with one control byte each, at most 7/8 full.
fn table<T>(capacity: usize) -> u64 {
    if capacity == 0 {
        return 0;
    }
    let buckets = if capacity < 8 {
        (capacity + 1).next_power_of_two()
    } else {
        (capacity * 8 / 7).next_power_of_two()
    };
    bytes(buckets * (size_of::<T>() + 1) + 16)
}

pub fn map<K, V, S>(m: &HashMap<K, V, S>) -> u64 {
    table::<(K, V)>(m.capacity())
}

pub fn set<T, S>(s: &HashSet<T, S>) -> u64 {
    table::<T>(s.capacity())
}

/// B-tree nodes hold up to 11 entries and are about two thirds full; each has a few words
/// of bookkeeping.
fn tree<T>(len: usize) -> u64 {
    let nodes = len.div_ceil(7);
    bytes(nodes * (11 * size_of::<T>() + 16) + len.div_ceil(7 * 12) * 12 * size_of::<usize>())
}

pub fn btree_map<K, V>(m: &BTreeMap<K, V>) -> u64 {
    tree::<(K, V)>(m.len())
}

pub fn btree_set<T>(s: &BTreeSet<T>) -> u64 {
    tree::<T>(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_round_up_to_buckets() {
        let mut m: HashMap<u32, u32> = HashMap::new();
        assert_eq!(map(&m), 0);
        m.insert(1, 1);
        // Three entries fit four buckets: 4 × (8 + 1) + 16.
        assert_eq!(map(&m), 52);
        let m: HashMap<u64, u64> = (0..1000).map(|i| (i, i)).collect();
        // Every bucket of a table holding 1000 is at least 1000 × 17 bytes.
        assert!(map(&m) >= 17_000, "{}", map(&m));
        assert!(map(&m) <= 2048 * 17 + 16, "{}", map(&m));
    }

    #[test]
    fn vectors_count_their_capacity() {
        let v: Vec<u32> = Vec::with_capacity(100);
        assert_eq!(vec(&v), 400);
        let s = String::with_capacity(10);
        assert_eq!(string(&s), 10);
    }
}
