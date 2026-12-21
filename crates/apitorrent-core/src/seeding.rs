//! Seed limits: when a finished torrent has shared enough.
//!
//! A torrent stops seeding at a share ratio, after a total seeding time, or after a time
//! without uploading anything, whichever comes first, and is then paused, removed, or removed
//! with its files. The limits come from the torrent
//! itself, else its group, else the instance. They act once: a torrent the user resumes
//! afterwards seeds on, until its own limits change.

use apitorrent_types::{GroupSettings, SeedLimits, Settings};

/// What is kept per torrent, in memory and in the `seeding` table.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SeedState {
    /// Time spent seeding, in milliseconds, across restarts (stored in whole seconds).
    pub seed_ms: u64,
    /// How much of that has gone by since it last uploaded anything.
    pub idle_ms: u64,
    /// What it had uploaded when that was last looked at. Only in memory.
    pub uploaded: Option<u64>,
    /// The torrent's own limits, overriding its group's and the instance's.
    pub limits: Option<SeedLimits>,
    /// The limits were reached and acted on.
    pub reached: bool,
}

impl SeedState {
    /// Count `elapsed` milliseconds of seeding, with `uploaded` bytes uploaded in all.
    pub fn count(&mut self, elapsed: u64, uploaded: u64) {
        self.seed_ms += elapsed;
        // The first look after a start has nothing to compare with.
        if self.uploaded.is_some_and(|before| before != uploaded) {
            self.idle_ms = 0;
        } else {
            self.idle_ms += elapsed;
        }
        self.uploaded = Some(uploaded);
    }
}

/// The limits that apply to a torrent in `group`, given its own.
pub fn effective(settings: &Settings, group: Option<&str>, own: Option<SeedLimits>) -> SeedLimits {
    own.or_else(|| {
        let g: &GroupSettings = settings
            .groups
            .iter()
            .find(|g| Some(g.name.as_str()) == group)?;
        g.seed_limits
    })
    .unwrap_or(settings.seed_limits)
}

/// The share ratio: uploaded over downloaded, or over the size for a torrent that
/// downloaded nothing (it came from the library, or was added complete).
#[allow(clippy::cast_precision_loss)]
pub fn ratio(uploaded: u64, downloaded: u64, size: u64) -> f64 {
    let base = if downloaded > 0 { downloaded } else { size };
    if base == 0 {
        return 0.0;
    }
    uploaded as f64 / base as f64
}

/// Whether one of `limits` is reached.
pub fn reached(limits: &SeedLimits, ratio: f64, s: &SeedState) -> bool {
    let over = |ms: u64, minutes: u32| minutes > 0 && ms >= u64::from(minutes) * 60_000;
    (limits.ratio > 0.0 && ratio >= limits.ratio)
        || over(s.seed_ms, limits.seed_minutes)
        || over(s.idle_ms, limits.idle_minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::SeedLimitAction;

    fn limits(ratio: f64, seed_minutes: u32) -> SeedLimits {
        SeedLimits {
            ratio,
            seed_minutes,
            idle_minutes: 0,
            action: SeedLimitAction::Pause,
        }
    }

    fn seeded(secs: u64) -> SeedState {
        SeedState {
            seed_ms: secs * 1000,
            ..SeedState::default()
        }
    }

    #[test]
    fn the_most_specific_limits_win() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        s.seed_limits = limits(2.0, 0);
        s.groups.push(GroupSettings {
            name: "linux".into(),
            labels: vec!["iso".into()],
            download_rate: 0,
            upload_rate: 0,
            max_connections: 0,
            seed_limits: Some(limits(0.0, 60)),
            file_order: None,
            move_completed: None,
            unpack: None,
        });
        assert_eq!(effective(&s, None, None), limits(2.0, 0));
        assert_eq!(effective(&s, Some("linux"), None), limits(0.0, 60));
        assert_eq!(
            effective(&s, Some("linux"), Some(limits(5.0, 0))),
            limits(5.0, 0)
        );
        // An explicit "no limits" of its own beats both.
        assert!(!effective(&s, Some("linux"), Some(limits(0.0, 0))).active());
    }

    #[test]
    fn ratio_and_time() {
        assert!((ratio(300, 100, 1000) - 3.0).abs() < 1e-9);
        assert!(
            (ratio(500, 0, 1000) - 0.5).abs() < 1e-9,
            "by size when nothing was downloaded"
        );
        assert!(ratio(5, 0, 0).abs() < 1e-9);
        assert!(reached(&limits(1.0, 0), 1.0, &seeded(0)));
        assert!(!reached(&limits(1.0, 0), 0.99, &seeded(1_000_000)));
        assert!(reached(&limits(0.0, 2), 0.0, &seeded(120)));
        assert!(!reached(&limits(0.0, 2), 0.0, &seeded(119)));
        assert!(
            !reached(&limits(0.0, 0), 100.0, &seeded(1_000_000)),
            "no limits, never"
        );
    }

    #[test]
    fn idle_time_starts_over_with_every_upload() {
        let idle = SeedLimits {
            idle_minutes: 1,
            ..SeedLimits::default()
        };
        assert!(idle.active());
        let mut s = seeded(1_000_000);
        // What it uploaded before this start isn't an upload now.
        s.count(30_000, 500);
        s.count(29_999, 500);
        assert!(!reached(&idle, 0.0, &s));
        s.count(1, 500);
        assert!(reached(&idle, 0.0, &s));
        s.count(1_000, 501);
        assert_eq!((s.idle_ms, s.seed_ms), (0, 1_000_061_000));
        assert!(!reached(&idle, 0.0, &s));
        s.count(60_000, 501);
        assert!(reached(&idle, 0.0, &s));
    }
}
