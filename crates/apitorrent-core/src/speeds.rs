//! Alternative speed limits (see [`apitorrent_types::speeds`]): when the schedule has them on,
//! and the switch that overrules it until its next change.

use apitorrent_text::{Text, text};
use std::sync::{Mutex, MutexGuard};

use apitorrent_types::Settings;
use apitorrent_types::speeds::{
    AltSpeeds, AltSpeedsStatus, SpeedPeriod, SpeedSchedule, Weekday as Day,
};
use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{Core, CoreError, now_ms};

/// Where the switch is stored, so it outlasts a restart.
pub(crate) const SWITCH_KEY: &str = "alt-speeds-switch";
const DAY_MINUTES: u16 = 24 * 60;
/// Far more than a week of distinct changes needs.
const MAX_PERIODS: usize = 100;

/// What the switch was set to, if it was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Switch {
    on: bool,
    /// With a schedule: its next change, where it takes over again (Unix milliseconds).
    until: Option<i64>,
}

#[derive(Debug, Default)]
struct State {
    switch: Option<Switch>,
    /// What the engine was last given; `None` before the first time.
    applied: Option<bool>,
}

#[derive(Debug, Default)]
pub(crate) struct AltSpeedsState(Mutex<State>);

/// Reject alternative limits that make no sense.
pub(crate) fn validate(alt: &AltSpeeds) -> Result<(), Text> {
    if alt.schedule.periods.len() > MAX_PERIODS {
        return Err(text!(
            "the speed schedule can have at most {most} periods",
            most = MAX_PERIODS
        ));
    }
    for p in &alt.schedule.periods {
        if p.days.is_empty() {
            return Err(text!("each period of the speed schedule needs a day"));
        }
        if p.start >= DAY_MINUTES || p.end >= DAY_MINUTES {
            return Err(text!(
                "a time in the speed schedule must be from 00:00 to 23:59"
            ));
        }
    }
    Ok(())
}

fn day(d: Weekday) -> Day {
    match d {
        Weekday::Monday => Day::Monday,
        Weekday::Tuesday => Day::Tuesday,
        Weekday::Wednesday => Day::Wednesday,
        Weekday::Thursday => Day::Thursday,
        Weekday::Friday => Day::Friday,
        Weekday::Saturday => Day::Saturday,
        Weekday::Sunday => Day::Sunday,
    }
}

/// Whether `p` covers a minute of a day, by the clock on the wall.
fn covers(p: &SpeedPeriod, today: Weekday, minute: u16) -> bool {
    let overnight = p.end <= p.start;
    let from_today =
        p.days.contains(&day(today)) && minute >= p.start && (overnight || minute < p.end);
    let from_yesterday = overnight && p.days.contains(&day(today.previous())) && minute < p.end;
    from_today || from_yesterday
}

/// Whether the schedule has the alternative limits on at `at`.
fn scheduled(s: &SpeedSchedule, tz: &TimeZone, at: Timestamp) -> bool {
    let local = tz.to_datetime(at);
    let minute =
        u16::try_from(i32::from(local.hour()) * 60 + i32::from(local.minute())).unwrap_or_default();
    s.periods
        .iter()
        .any(|p| covers(p, local.date().weekday(), minute))
}

/// When, after `at`, the schedule next turns the alternative limits on or off; `None` when it
/// never does.
fn next_change(s: &SpeedSchedule, tz: &TimeZone, at: Timestamp) -> Option<Timestamp> {
    let now_on = scheduled(s, tz, at);
    // A week repeats, so a change comes within one (and a day, for clocks that change).
    let end = at.checked_add(SignedDuration::from_hours(8 * 24)).ok()?;
    let mut candidates: Vec<Timestamp> = Vec::new();
    let mut date: Date = tz.to_datetime(at).date();
    for _ in 0..=8 {
        for minute in s.periods.iter().flat_map(|p| [p.start, p.end]) {
            let hour = i8::try_from(minute / 60).unwrap_or_default();
            let minute = i8::try_from(minute % 60).unwrap_or_default();
            // The time comes twice on the day clocks go back.
            let local = date.at(hour, minute, 0, 0);
            candidates.extend(tz.to_ambiguous_timestamp(local).earlier());
            candidates.extend(tz.to_ambiguous_timestamp(local).later());
        }
        date = date.tomorrow().ok()?;
    }
    // Clocks that change can jump over a period's start or end.
    candidates.extend(
        tz.following(at)
            .map(|t| t.timestamp())
            .take_while(|t| *t <= end),
    );
    candidates.sort_unstable();
    candidates
        .into_iter()
        .find(|c| *c > at && scheduled(s, tz, *c) != now_on)
}

/// Which limits apply, and until when.
fn status(s: &Settings, switch: Option<Switch>, tz: &TimeZone, now: Timestamp) -> AltSpeedsStatus {
    let alt = &s.alt_speeds;
    let plan = &alt.schedule;
    let switch = switch.filter(|w| in_force(w, now));
    let by_schedule = plan.enabled && scheduled(plan, tz, now);
    // While the switch holds, the schedule's next change leaves things as they are.
    let from = match switch {
        Some(Switch { until, .. }) => until.and_then(|u| Timestamp::from_millisecond(u).ok()),
        None => Some(now),
    };
    AltSpeedsStatus {
        on: switch.map_or(by_schedule, |w| w.on),
        differs: (alt.download_rate, alt.upload_rate) != (s.download_rate, s.upload_rate),
        download_rate: alt.download_rate,
        upload_rate: alt.upload_rate,
        scheduled: plan.enabled,
        held: plan.enabled && switch.is_some(),
        next_change_at: from
            .filter(|_| plan.enabled)
            .and_then(|from| next_change(plan, tz, from))
            .map(Timestamp::as_millisecond),
        time_zone: if tz.is_unknown() {
            "UTC".into()
        } else {
            tz.iana_name().unwrap_or("local time").into()
        },
        utc_offset_minutes: tz.to_offset(now).seconds() / 60,
    }
}

fn in_force(w: &Switch, now: Timestamp) -> bool {
    w.until.is_none_or(|u| now.as_millisecond() < u)
}

/// What to remember of the switch being set: nothing when the schedule agrees anyway.
fn switched(plan: &SpeedSchedule, on: bool, tz: &TimeZone, now: Timestamp) -> Option<Switch> {
    if !plan.enabled {
        return Some(Switch { on, until: None });
    }
    (scheduled(plan, tz, now) != on).then(|| Switch {
        on,
        until: next_change(plan, tz, now).map(Timestamp::as_millisecond),
    })
}

fn now() -> Timestamp {
    Timestamp::from_millisecond(now_ms()).unwrap_or(Timestamp::UNIX_EPOCH)
}

impl Core {
    fn alt_speeds(&self) -> MutexGuard<'_, State> {
        self.inner
            .alt_speeds
            .0
            .lock()
            .expect("alternative speeds lock poisoned")
    }

    /// Take up the switch as it was before the restart.
    pub(crate) async fn restore_alt_speeds(&self) -> Result<(), CoreError> {
        let Some(json) = self.db(|db| db.meta(SWITCH_KEY)).await? else {
            return Ok(());
        };
        match serde_json::from_str(&json) {
            Ok(switch) => self.alt_speeds().switch = switch,
            Err(e) => {
                tracing::error!(error = %e, "the stored alternative speeds switch is unreadable");
            }
        }
        Ok(())
    }

    /// Which server-wide speed limits are in force, and until when.
    pub fn alt_speeds_status(&self) -> AltSpeedsStatus {
        let switch = self.alt_speeds().switch;
        status(&self.settings(), switch, &TimeZone::system(), now())
    }

    /// Turn the alternative limits on or off. With a schedule, that holds until the
    /// schedule's next change.
    pub async fn set_alt_speeds(&self, on: bool) -> Result<AltSpeedsStatus, CoreError> {
        let plan = self.settings().alt_speeds.schedule;
        self.store_switch(switched(&plan, on, &TimeZone::system(), now()))
            .await?;
        self.apply_speeds();
        Ok(self.alt_speeds_status())
    }

    async fn store_switch(&self, switch: Option<Switch>) -> Result<(), CoreError> {
        let json = serde_json::to_string(&switch).expect("the switch serializes");
        self.db(move |db| db.set_meta(SWITCH_KEY, &json)).await?;
        self.alt_speeds().switch = switch;
        Ok(())
    }

    /// Set the switch as a backup has it, after its settings.
    pub(crate) async fn restore_switch(&self, json: &str) -> Result<(), CoreError> {
        let switch = serde_json::from_str(json).map_err(|e| {
            CoreError::InvalidRequest(text!("the alternative speeds switch can't be read"; e))
        })?;
        self.store_switch(switch).await?;
        self.apply_speeds();
        Ok(())
    }

    /// The settings changed: a changed schedule takes over from the switch.
    pub(crate) async fn alt_speeds_settings_changed(
        &self,
        old: &AltSpeeds,
    ) -> Result<(), CoreError> {
        if self.settings().alt_speeds.schedule != old.schedule {
            self.store_switch(None).await?;
        }
        Ok(())
    }

    /// Give the engine the server-wide limits in force.
    pub(crate) fn apply_speeds(&self) {
        let s = self.settings();
        let on = self.alt_speeds_status().on;
        let (download, upload) = if on {
            (s.alt_speeds.download_rate, s.alt_speeds.upload_rate)
        } else {
            (s.download_rate, s.upload_rate)
        };
        self.inner.session.set_rate_limits(download, upload);
        let before = self.alt_speeds().applied.replace(on);
        if before.unwrap_or(false) != on {
            tracing::info!(on, download, upload, "alternative speeds switched");
        }
    }

    /// Follow the schedule; called every second.
    pub(crate) fn follow_speed_schedule(&self) {
        if !self.settings().alt_speeds.schedule.enabled {
            return;
        }
        let on = self.alt_speeds_status().on;
        if self.alt_speeds().applied != Some(on) {
            self.apply_speeds();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEEKDAYS: [Day; 5] = [
        Day::Monday,
        Day::Tuesday,
        Day::Wednesday,
        Day::Thursday,
        Day::Friday,
    ];

    fn period(days: &[Day], start: u16, end: u16) -> SpeedPeriod {
        SpeedPeriod {
            days: days.to_vec(),
            start,
            end,
        }
    }

    fn plan(periods: Vec<SpeedPeriod>) -> SpeedSchedule {
        SpeedSchedule {
            enabled: true,
            periods,
        }
    }

    /// Los Angeles, as a rule, so the tests don't need the system's zone files.
    fn la() -> TimeZone {
        TimeZone::posix("PST8PDT,M3.2.0,M11.1.0").unwrap()
    }

    fn at(s: &str) -> Timestamp {
        s.parse::<jiff::civil::DateTime>()
            .unwrap()
            .to_zoned_datetime(la())
            .unwrap()
            .timestamp()
    }

    #[test]
    fn a_period_on_weekdays() {
        let s = plan(vec![period(&WEEKDAYS, 9 * 60, 17 * 60)]);
        // 2026-12-18 is a Friday.
        assert!(!scheduled(&s, &la(), at("2026-12-18T08:59:59")));
        assert!(scheduled(&s, &la(), at("2026-12-18T09:00")));
        assert!(!scheduled(&s, &la(), at("2026-12-18T17:00")));
        assert!(!scheduled(&s, &la(), at("2026-12-19T12:00")));
        assert_eq!(
            next_change(&s, &la(), at("2026-12-18T12:00")),
            Some(at("2026-12-18T17:00"))
        );
        // Over the weekend.
        assert_eq!(
            next_change(&s, &la(), at("2026-12-18T17:00")),
            Some(at("2026-12-21T09:00"))
        );
    }

    #[test]
    fn a_period_over_midnight_belongs_to_the_day_it_starts() {
        let s = plan(vec![period(&[Day::Friday], 22 * 60, 6 * 60)]);
        assert!(scheduled(&s, &la(), at("2026-12-19T05:59")));
        assert!(!scheduled(&s, &la(), at("2026-12-19T06:00")));
        assert!(!scheduled(&s, &la(), at("2026-12-18T05:00")));
        assert_eq!(
            next_change(&s, &la(), at("2026-12-18T23:00")),
            Some(at("2026-12-19T06:00"))
        );
        // Equal times are a whole day.
        let s = plan(vec![period(&[Day::Friday], 60, 60)]);
        assert!(scheduled(&s, &la(), at("2026-12-19T00:59")));
        assert_eq!(
            next_change(&s, &la(), at("2026-12-18T01:00")),
            Some(at("2026-12-19T01:00"))
        );
    }

    #[test]
    fn periods_that_touch_change_once_and_all_week_never() {
        let s = plan(vec![
            period(&[Day::Friday], 9 * 60, 12 * 60),
            period(&[Day::Friday], 12 * 60, 15 * 60),
        ]);
        assert_eq!(
            next_change(&s, &la(), at("2026-12-18T10:00")),
            Some(at("2026-12-18T15:00"))
        );
        let mut week = WEEKDAYS.to_vec();
        week.extend([Day::Saturday, Day::Sunday]);
        let s = plan(vec![period(&week, 0, 0)]);
        assert!(scheduled(&s, &la(), at("2026-12-18T10:00")));
        assert_eq!(next_change(&s, &la(), at("2026-12-18T10:00")), None);
        assert_eq!(
            next_change(&plan(vec![]), &la(), at("2026-12-18T10:00")),
            None
        );
    }

    #[test]
    fn clocks_that_change() {
        let sunday = |start, end| plan(vec![period(&[Day::Sunday], start, end)]);
        // 2027-03-14: 2 AM becomes 3 AM, so 2:30 never comes and it starts at 3.
        let s = sunday(2 * 60 + 30, 4 * 60);
        assert_eq!(
            next_change(&s, &la(), at("2027-03-14T01:00")),
            Some(at("2027-03-14T03:00"))
        );
        // A period inside the missing hour doesn't come that day.
        let s = sunday(2 * 60, 2 * 60 + 30);
        assert_eq!(
            next_change(&s, &la(), at("2027-03-14T01:00")),
            Some(at("2027-03-21T02:00"))
        );
        // 2026-11-01: 1 AM comes twice, and so does a period that starts and ends in it.
        let s = sunday(60, 90);
        let first = at("2026-11-01T01:00");
        assert_eq!(next_change(&s, &la(), at("2026-11-01T00:30")), Some(first));
        let off = next_change(&s, &la(), first).unwrap();
        assert_eq!(off, first + SignedDuration::from_mins(30));
        let again = next_change(&s, &la(), off).unwrap();
        assert_eq!(again, first + SignedDuration::from_hours(1));
    }

    #[test]
    fn the_switch_holds_until_the_schedules_next_change() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        s.alt_speeds.upload_rate = 1000;
        s.alt_speeds.schedule = plan(vec![period(&WEEKDAYS, 9 * 60, 17 * 60)]);
        let get = |switch, t: &str| status(&s, switch, &la(), at(t));
        let ms = |t: &str| Some(at(t).as_millisecond());

        let early = "2026-12-18T08:00";
        let off = get(None, early);
        assert!(!off.on && !off.held && off.scheduled && off.differs);
        assert_eq!(off.next_change_at, ms("2026-12-18T09:00"));
        assert_eq!(off.utc_offset_minutes, -480);

        // On an hour early: it runs on into the period, and ends with it.
        let switch = switched(&s.alt_speeds.schedule, true, &la(), at(early));
        let on = get(switch, early);
        assert!(on.on && on.held);
        assert_eq!(on.next_change_at, ms("2026-12-18T17:00"));
        let later = get(switch, "2026-12-18T09:00");
        assert!(later.on && !later.held);
        assert_eq!(later.next_change_at, ms("2026-12-18T17:00"));
        assert!(!get(switch, "2026-12-18T17:00").on);

        // Set to what the schedule says anyway: nothing to hold.
        assert_eq!(
            switched(&s.alt_speeds.schedule, false, &la(), at(early)),
            None
        );

        // Without a schedule it stays as it was set.
        s.alt_speeds.schedule.enabled = false;
        let switch = switched(&s.alt_speeds.schedule, true, &la(), at(early));
        let on = status(&s, switch, &la(), at("2027-12-18T08:00"));
        assert!(on.on && !on.held && !on.scheduled);
        assert_eq!(on.next_change_at, None);
    }

    #[test]
    fn schedules_that_make_no_sense_are_refused() {
        let with = |p| AltSpeeds {
            schedule: plan(vec![p]),
            ..AltSpeeds::default()
        };
        assert!(validate(&with(period(&WEEKDAYS, 0, 1439))).is_ok());
        assert!(validate(&with(period(&[], 0, 60))).is_err());
        assert!(validate(&with(period(&WEEKDAYS, 0, 1440))).is_err());
    }
}
