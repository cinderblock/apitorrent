//! Which parts of a file are here.

use std::ops::Range;

use serde::{Deserialize, Serialize};

/// Parts of a file, in order, none empty and none touching the next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ranges(Vec<(u64, u64)>);

impl From<Range<u64>> for Ranges {
    fn from(one: Range<u64>) -> Self {
        let mut all = Self::default();
        all.add(one);
        all
    }
}

impl Ranges {
    pub fn add(&mut self, new: Range<u64>) {
        if new.is_empty() {
            return;
        }
        // Those that touch it become one with it.
        let first = self.0.partition_point(|&(_, end)| end < new.start);
        let last = self.0.partition_point(|&(start, _)| start <= new.end);
        let mut all = (new.start, new.end);
        if let Some(touching) = self.0.get(first..last).filter(|t| !t.is_empty()) {
            all.0 = all.0.min(touching[0].0);
            all.1 = all.1.max(touching[touching.len() - 1].1);
        }
        self.0.splice(first..last, [all]);
    }

    /// How much is here from `at` on without a gap.
    pub fn len_from(&self, at: u64) -> u64 {
        let i = self.0.partition_point(|&(_, end)| end <= at);
        match self.0.get(i) {
            Some(&(start, end)) if start <= at => end - at,
            _ => 0,
        }
    }

    /// The first part at or behind `at` that is missing from a file this long.
    pub fn gap_from(&self, at: u64, length: u64) -> Option<Range<u64>> {
        let start = at + self.len_from(at);
        if start >= length {
            return None;
        }
        let i = self.0.partition_point(|&(s, _)| s <= start);
        let end = self.0.get(i).map_or(length, |&(s, _)| s.min(length));
        Some(start..end)
    }

    /// Add all of `others`.
    pub fn extend(&mut self, others: &Self) {
        for &(start, end) in &others.0 {
            self.add(start..end);
        }
    }

    pub fn total(&self) -> u64 {
        self.0.iter().map(|(start, end)| end - start).sum()
    }

    /// Where the last part ends.
    pub fn end(&self) -> u64 {
        self.0.last().map_or(0, |&(_, end)| end)
    }

    /// Whether they are what [`Self::add`] would make: they may come from a file.
    pub fn sound(&self) -> bool {
        self.0.iter().all(|(start, end)| start < end) && self.0.windows(2).all(|w| w[0].1 < w[1].0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(parts: &[(u64, u64)]) -> Ranges {
        let mut r = Ranges::default();
        for &(a, b) in parts {
            r.add(a..b);
            assert!(r.sound(), "{r:?}");
        }
        r
    }

    #[test]
    fn parts_that_touch_become_one() {
        assert_eq!(of(&[(5, 9), (0, 2)]).0, [(0, 2), (5, 9)]);
        assert_eq!(of(&[(0, 2), (5, 9), (2, 5)]).0, [(0, 9)]);
        assert_eq!(of(&[(0, 2), (5, 9), (12, 14), (1, 13)]).0, [(0, 14)]);
        assert_eq!(of(&[(0, 9), (3, 4)]).0, [(0, 9)]);
        assert_eq!(of(&[(3, 4), (4, 4)]).0, [(3, 4)]);
        assert_eq!(of(&[(0, 2), (4, 6), (8, 9)]).total(), 5);
        assert_eq!(of(&[(0, 2), (4, 6)]).end(), 6);
    }

    #[test]
    fn what_is_here_and_what_is_missing() {
        let r = of(&[(2, 5), (8, 10)]);
        assert_eq!(
            [0, 2, 4, 5, 9, 10].map(|at| r.len_from(at)),
            [0, 3, 1, 0, 1, 0]
        );
        assert_eq!(r.gap_from(0, 12), Some(0..2));
        assert_eq!(r.gap_from(3, 12), Some(5..8));
        assert_eq!(r.gap_from(6, 12), Some(6..8));
        assert_eq!(r.gap_from(8, 12), Some(10..12));
        assert_eq!(r.gap_from(8, 10), None);
        assert_eq!(Ranges::default().gap_from(0, 0), None);
    }

    #[test]
    fn what_a_file_says_is_checked() {
        for (bad, why) in [
            ("[[3,3]]", "empty"),
            ("[[0,4],[4,5]]", "touching"),
            ("[[5,6],[0,1]]", "order"),
        ] {
            let r: Ranges = serde_json::from_str(bad).unwrap();
            assert!(!r.sound(), "{why}");
        }
    }
}
