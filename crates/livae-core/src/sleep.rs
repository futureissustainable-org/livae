//! Late-evening Sleep Nudge: a calm glass card that comes at a chosen bedtime and returns every N minutes (23:00,
//! every 15 min by default) while the device is still awake.
//!
//! Shared across macOS and Windows: scheduling (`SleepSchedule`, `SleepTracker`) and layout (`Face::lay` -> `Scene`)
//! live here once, so both apps draw the same card (the approved design, Mateus 24.12.2026): the window by moonlight,
//! the time in the largest type there is, what it is time for, and Snooze. Nothing else: if the device is awake, you
//! are not sleeping.

pub use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};

use crate::games::view::{Action, Align, Color, Hit, Item, Scene, Sky, Style, Weight, COVER, HERO, INK, TEXT, UNDER};

/// A sleep-nudge night ends at 05:00 local time: nudges after midnight belong to the evening before, and at 05:00
/// any "Off tonight" dismissal or nudge count resets cleanly for the coming evening.
pub const NIGHT_ENDS_HOUR: u32 = 5;

/// The card's size in points.
pub const W: f32 = 480.0;
pub const H: f32 = 350.0;
const SIDE: f32 = 32.0;
const INNER: f32 = W - 2.0 * SIDE;
const CLOCK_Y: f32 = 122.0;
const SAY_Y: f32 = 224.0;
const SNOOZE_Y: f32 = 278.0;
const SNOOZE_H: f32 = 44.0;
const SNOOZE_PAD: f32 = 20.0;
const SNOOZE: Style = Style::new(16.0, Weight::Medium, 24.0);

/// Local wall-clock time.
pub fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// Current UTC epoch milliseconds for DST-immune snooze durations.
pub fn now_utc_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Which evening `now` belongs to (rolls over at `NIGHT_ENDS_HOUR`:00).
pub fn night_day(now: NaiveDateTime) -> NaiveDate {
    (now - TimeDelta::hours(NIGHT_ENDS_HOUR.into())).date()
}

/// When sleep nudges begin and how often they repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSchedule {
    pub after: NaiveTime,
    pub every: TimeDelta,
    pub every_min: u32,
}

impl SleepSchedule {
    /// Parse `after` as `"HH:MM"` (defaults to `23:00` if unreadable); `every_min` clamps to `>= 1`.
    pub fn new(after: &str, every_min: u32) -> Self {
        let parsed = after
            .trim()
            .split_once(':')
            .and_then(|(h, m)| NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0));
        let mins = every_min.max(1);
        Self {
            after: parsed.unwrap_or_else(|| NaiveTime::from_hms_opt(23, 0, 0).unwrap()),
            every: TimeDelta::minutes(mins.into()),
            every_min: mins,
        }
    }

    /// The exact bedtime timestamp for `night`. If `after` is between 00:00 and 04:59, it falls after midnight on
    /// `night + 1 day`; otherwise on `night` itself.
    pub fn bedtime(&self, night: NaiveDate) -> NaiveDateTime {
        let date = if self.after.hour() < NIGHT_ENDS_HOUR { night + TimeDelta::days(1) } else { night };
        date.and_time(self.after)
    }

    /// Minutes elapsed since tonight's bedtime, or `None` when still before bedtime.
    pub fn minutes_past(&self, now: NaiveDateTime) -> Option<u32> {
        let start = self.bedtime(night_day(now));
        (now >= start).then(|| (now - start).num_minutes().max(0) as u32)
    }

    /// True while inside the active late-evening window (`bedtime <= now < next 05:00`).
    pub fn active(&self, now: NaiveDateTime) -> bool {
        self.minutes_past(now).is_some()
    }
}

/// In-memory nightly sleep nudge tracker (resets automatically at 05:00 each morning).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SleepTracker {
    /// Local display timestamp of the next nudge (for Settings/menu status text).
    until: Option<NaiveDateTime>,
    /// Elapsed UTC deadline in epoch milliseconds so snoozes stay exact across DST fall-back/spring-forward.
    until_utc: Option<i64>,
    /// Night silenced via "Off tonight".
    dismissed: Option<NaiveDate>,
    /// The night the snooze belongs to.
    day: Option<NaiveDate>,
}

impl SleepTracker {
    fn sync_night(&mut self, now: NaiveDateTime) -> NaiveDate {
        let night = night_day(now);
        if self.day != Some(night) {
            self.until = None;
            self.until_utc = None;
            self.day = Some(night);
        }
        night
    }

    /// True when the popup should open by itself now (DST-safe via `utc_ms`).
    pub fn due_at(&self, s: &SleepSchedule, now: NaiveDateTime, utc_ms: i64) -> bool {
        let night = night_day(now);
        if self.dismissed == Some(night) {
            return false;
        }
        // Once tonight's snooze is armed, elapsed UTC time governs even if a DST fall-back dips local time before `after`.
        if self.day == Some(night)
            && let Some(u) = self.until_utc
        {
            return utc_ms >= u;
        }
        if !s.active(now) {
            return false;
        }
        true
    }

    /// True when the popup should open by itself now.
    pub fn due(&self, s: &SleepSchedule, now: NaiveDateTime) -> bool {
        self.due_at(s, now, now.and_utc().timestamp_millis())
    }

    /// Snooze an already-shown popup from `shown_night` for one `every_min` elapsed interval (DST-safe via `utc_ms`).
    /// Preserves the first snooze even across a DST fall-back before an after-midnight bedtime, while rejecting
    /// snoozes after the 05:00 night rollover (`shown_night != night_day(now)`).
    pub fn snooze_night_at(&mut self, s: &SleepSchedule, shown_night: NaiveDate, now: NaiveDateTime, utc_ms: i64) {
        if shown_night != night_day(now) {
            self.sync_night(now);
            return;
        }
        self.sync_night(now);
        let target_utc = utc_ms.saturating_add(s.every.num_milliseconds());
        self.until_utc = Some(target_utc);
        self.until = chrono::DateTime::from_timestamp_millis(target_utc)
            .map(|dt| dt.with_timezone(&chrono::Local).naive_local())
            .or(Some(now + s.every));
    }

    /// Snooze for one `every_min` elapsed interval (click "In N min" or press Esc), DST-safe via `utc_ms`.
    /// Ignored outside an active bedtime window (e.g. a 04:59 popup snoozed at 05:01 after rollover) so it
    /// can never arm a morning nudge before the coming evening's `after`.
    pub fn snooze_at(&mut self, s: &SleepSchedule, now: NaiveDateTime, utc_ms: i64) {
        let night = night_day(now);
        let active_night = s.active(now) || (self.day == Some(night) && self.until_utc.is_some());
        if !active_night {
            self.sync_night(now);
            return;
        }
        self.snooze_night_at(s, night, now, utc_ms);
    }

    /// Snooze for one `every_min` interval (pure local-time convenience wrapper for tests).
    pub fn snooze(&mut self, s: &SleepSchedule, now: NaiveDateTime) {
        let night = night_day(now);
        let active_night = s.active(now) || (self.day == Some(night) && self.until_utc.is_some());
        if !active_night {
            self.sync_night(now);
            return;
        }
        let utc_ms = now.and_utc().timestamp_millis();
        self.sync_night(now);
        self.until_utc = Some(utc_ms.saturating_add(s.every.num_milliseconds()));
        self.until = Some(now + s.every);
    }

    /// Silence nudges for a specific evening `night` (prevents a popup left open past 05:00 from silencing the next night).
    pub fn dismiss_night(&mut self, night: NaiveDate) {
        if self.day != Some(night) {
            self.day = Some(night);
        }
        self.dismissed = Some(night);
        self.until = None;
        self.until_utc = None;
    }

    /// Silence nudges for the rest of tonight (until next evening's `after`).
    pub fn dismiss_tonight(&mut self, now: NaiveDateTime) {
        self.dismiss_night(night_day(now));
    }

    /// Clear any active snooze deadline when schedule settings change (leaves an explicit "Off tonight" dismissal intact).
    pub fn reset_for_settings(&mut self) {
        self.until = None;
        self.until_utc = None;
    }

    /// Bedtime hour while active and not dismissed tonight (for `needs::Need::SleepTime`).
    pub fn waiting_since(&self, s: &SleepSchedule, now: NaiveDateTime) -> Option<NaiveTime> {
        let night = night_day(now);
        (self.dismissed != Some(night) && s.active(now)).then_some(s.after)
    }

    /// Recommended seconds until the next check (clamped to `[1.0, 3600.0]` for DST safety), using real elapsed UTC
    /// time for active snoozes so fall-back DST never stretches a 15 min snooze to 75 min.
    pub fn next_check_secs_at(&self, s: &SleepSchedule, now: NaiveDateTime, utc_ms: i64) -> f64 {
        let night = night_day(now);
        let bedtime = s.bedtime(night);
        if self.dismissed == Some(night) {
            let next_at = s.bedtime(night + TimeDelta::days(1));
            return ((next_at - now).num_milliseconds() as f64 / 1000.0).clamp(1.0, 3600.0);
        }
        if self.day == Some(night)
            && let Some(u) = self.until_utc
        {
            return if utc_ms < u { ((u - utc_ms) as f64 / 1000.0).clamp(1.0, 3600.0) } else { 30.0 };
        }
        if now < bedtime {
            return ((bedtime - now).num_milliseconds() as f64 / 1000.0).clamp(1.0, 3600.0);
        }
        // Due now (e.g. deferred while a break or journal is open): check again in 30 s.
        30.0
    }

    /// Recommended seconds until the next check (pure local-time convenience wrapper for tests).
    pub fn next_check_secs(&self, s: &SleepSchedule, now: NaiveDateTime) -> f64 {
        self.next_check_secs_at(s, now, now.and_utc().timestamp_millis())
    }

    /// One-line status for Settings and the menu (DST-safe via `utc_ms`).
    pub fn status_at(&self, s: &SleepSchedule, now: NaiveDateTime, utc_ms: i64) -> String {
        let night = night_day(now);
        // Also before bedtime: "Off for Tonight" in the menu works all day, and the line must not still promise a start.
        if self.dismissed == Some(night) {
            return "Off for tonight".into();
        }
        if self.day == Some(night)
            && let Some(u_utc) = self.until_utc
        {
            if utc_ms < u_utc
                && let Some(u) = self.until
            {
                return format!("Next nudge at {}", u.format("%H:%M"));
            }
            return "Time for sleep".into();
        }
        if !s.active(now) {
            return format!("Starts at {}, every {} min", s.after.format("%H:%M"), s.every_min);
        }
        "Time for sleep".into()
    }

    /// One-line status for Settings and the menu.
    pub fn status(&self, s: &SleepSchedule, now: NaiveDateTime) -> String {
        self.status_at(s, now, now.and_utc().timestamp_millis())
    }
}

/// Interactive action on the Sleep Nudge card (`Action::Sleep`). If the device is still awake, you are not sleeping,
/// so the card offers only Snooze.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Snooze,
}

/// What the card shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub now: NaiveDateTime,
    pub every_min: u32,
    pub hover: Option<Action>,
    pub focus: Option<Action>,
    /// How long the card has shown, in ms: its lines arrive one after the other.
    pub since: u32,
}

impl Face {
    pub fn new(s: &SleepSchedule, now: NaiveDateTime) -> Self {
        Self { now, every_min: s.every_min.max(1), hover: None, focus: None, since: u32::MAX }
    }

    /// The window's light is the night's own.
    pub fn sky(&self) -> Sky {
        Sky { cover: COVER[3], ..Sky::default() }
    }

    pub fn lay(&self) -> Scene {
        let mut s = Scene::panel(W);
        s.h = H;
        s.text(self.now.format("%H:%M").to_string(), SIDE - 1.0, CLOCK_Y - 6.0, INNER, 104.0, HERO, TEXT, Align::Left);
        s.rise(1, 0, self.since);
        let from = s.items.len();
        s.text("Time for sleep", SIDE, SAY_Y, INNER, UNDER.line, UNDER, TEXT, Align::Left);
        s.rise(from, 1, self.since);
        let from = s.items.len();
        let snooze = Action::Sleep(Press::Snooze);
        let label = format!("Snooze {} min", self.every_min);
        let w = (SNOOZE.width(&label) + 2.0 * SNOOZE_PAD).ceil();
        let hot = self.hover == Some(snooze);
        let round = crate::tokens::radius::MENU as f32;
        if hot {
            s.fill(SIDE, SNOOZE_Y, w, SNOOZE_H, round, Color::white(0.96));
        } else {
            s.stroke(SIDE, SNOOZE_Y, w, SNOOZE_H, round, if self.focus == Some(snooze) { 2.0 } else { 1.0 }, Color::white(if self.focus == Some(snooze) { 0.9 } else { 0.28 }));
        }
        s.text(label, SIDE, SNOOZE_Y, w, SNOOZE_H, SNOOZE, if hot { INK } else { TEXT }, Align::Center);
        s.hits.push(Hit { x: SIDE, y: SNOOZE_Y, w, h: SNOOZE_H, action: snooze });
        s.rise(from, 2, self.since);
        s.items.push(Item::Edge);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(d: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn schedule_handles_midnight_rollover_and_after_midnight_bedtimes() {
        let s = SleepSchedule::new("23:00", 15);
        assert!(!s.active(dt(20, 22, 59)));
        assert_eq!(s.minutes_past(dt(20, 23, 0)), Some(0));
        assert_eq!(s.minutes_past(dt(21, 0, 30)), Some(90));
        assert_eq!(s.minutes_past(dt(21, 4, 59)), Some(359));
        assert!(!s.active(dt(21, 5, 0)), "05:00 ends the night");

        // Bedtime set after midnight (00:30): belongs to the same evening's night_day.
        let late = SleepSchedule::new("00:30", 10);
        assert!(!late.active(dt(20, 23, 45)));
        assert_eq!(late.minutes_past(dt(21, 0, 30)), Some(0));
        assert_eq!(late.minutes_past(dt(21, 1, 15)), Some(45));
        assert!(!late.active(dt(21, 5, 0)));

        // Unreadable time falls back to 23:00 and 0 min clamps to 1 min.
        let fallback = SleepSchedule::new("late", 0);
        assert_eq!(fallback.after, NaiveTime::from_hms_opt(23, 0, 0).unwrap());
        assert_eq!(fallback.every_min, 1);
    }

    #[test]
    fn tracker_snoozes_dismisses_and_resets_next_evening() {
        let s = SleepSchedule::new("23:00", 15);
        let mut t = SleepTracker::default();

        assert!(!t.due(&s, dt(20, 22, 45)));
        assert_eq!(t.next_check_secs(&s, dt(20, 22, 45)), 900.0);
        assert_eq!(t.waiting_since(&s, dt(20, 22, 45)), None);

        assert!(t.due(&s, dt(20, 23, 0)));
        assert_eq!(t.waiting_since(&s, dt(20, 23, 0)), Some(s.after));

        t.snooze(&s, dt(20, 23, 0));
        assert!(!t.due(&s, dt(20, 23, 14)));
        assert_eq!(t.next_check_secs(&s, dt(20, 23, 5)), 600.0);
        assert!(t.due(&s, dt(20, 23, 15)));

        // Still same night after midnight.
        t.snooze(&s, dt(21, 0, 15));

        // Dismiss tonight silences until tomorrow evening.
        t.dismiss_tonight(dt(21, 0, 30));
        assert!(!t.due(&s, dt(21, 1, 0)));
        assert_eq!(t.waiting_since(&s, dt(21, 1, 0)), None);
        assert_eq!(t.status(&s, dt(21, 1, 0)), "Off for tonight");
        // Turned off from the menu in the afternoon: the status says so at once, and only for that night.
        let mut early = SleepTracker::default();
        assert_eq!(early.status(&s, dt(20, 15, 0)), "Starts at 23:00, every 15 min");
        early.dismiss_tonight(dt(20, 15, 0));
        assert_eq!(early.status(&s, dt(20, 15, 0)), "Off for tonight");
        assert_eq!(early.status(&s, dt(20, 23, 30)), "Off for tonight");
        assert_eq!(early.status(&s, dt(21, 15, 0)), "Starts at 23:00, every 15 min");
        // Next evening at 23:00 is fresh and due again.
        assert!(t.due(&s, dt(21, 23, 0)));
    }

    #[test]
    fn dst_fallback_snooze_uses_elapsed_time_and_dismiss_night_is_pinned() {
        let s = SleepSchedule::new("23:00", 15);
        let mut t = SleepTracker::default();
        // Snooze at 01:55 local (e.g. UTC+3 -> utc_ms = T0).
        let t0_utc: i64 = 1_792_882_500_000;
        t.snooze_at(&s, dt(21, 1, 55), t0_utc);
        // 15 real minutes later, clock fell back to 01:10 local (UTC+2 -> utc_ms = T0 + 15 min).
        let t15_utc = t0_utc + 15 * 60_000;
        assert!(t.due_at(&s, dt(21, 1, 10), t15_utc), "15 real elapsed minutes must fire despite DST fall-back");
        assert!(!t.due_at(&s, dt(21, 1, 9), t0_utc + 14 * 60_000));
        assert_eq!(t.next_check_secs_at(&s, dt(21, 1, 9), t0_utc + 14 * 60_000), 60.0);

        // Dismissing the night that opened at 04:59 must never silence the coming evening after 05:00.
        let shown_night = night_day(dt(21, 4, 59));
        t.dismiss_night(shown_night);
        assert!(t.due_at(&s, dt(21, 23, 0), t15_utc + 20 * 3_600_000));

        // After-midnight bedtime (01:30): snooze at 01:55, fall-back to 01:10 (earlier than 01:30 local) still fires at +15 min.
        let late = SleepSchedule::new("01:30", 15);
        let mut t2 = SleepTracker::default();
        t2.snooze_at(&late, dt(21, 1, 55), t0_utc);
        assert!(!t2.due_at(&late, dt(21, 1, 9), t0_utc + 14 * 60_000));
        assert_eq!(t2.next_check_secs_at(&late, dt(21, 1, 9), t0_utc + 14 * 60_000), 60.0);
        assert!(t2.due_at(&late, dt(21, 1, 10), t15_utc));
        assert_eq!(t2.status_at(&late, dt(21, 1, 10), t15_utc), "Time for sleep");

        // Snoozing a 04:59 popup at 05:01 (after night rollover) must NOT arm a 05:16 morning nudge.
        let mut t3 = SleepTracker::default();
        let morning_utc = t0_utc + 4 * 3_600_000;
        t3.snooze_at(&s, dt(21, 5, 1), morning_utc);
        assert!(!t3.due_at(&s, dt(21, 5, 16), morning_utc + 15 * 60_000));
        assert_eq!(t3.next_check_secs_at(&s, dt(21, 5, 16), morning_utc + 15 * 60_000), 3600.0);
        // First popup at 01:30 bedtime left open through DST fall-back and snoozed at repeated 01:01 still fires at 01:16.
        let mut t4 = SleepTracker::default();
        let fallback_0101_utc = t0_utc + 6 * 60_000;
        t4.snooze_night_at(&late, night_day(dt(21, 1, 30)), dt(21, 1, 1), fallback_0101_utc);
        assert!(!t4.due_at(&late, dt(21, 1, 15), fallback_0101_utc + 14 * 60_000));
        assert!(t4.due_at(&late, dt(21, 1, 16), fallback_0101_utc + 15 * 60_000));
        // But the same 04:59 popup snoozed after 05:00 rollover is still rejected.
        let mut t5 = SleepTracker::default();
        t5.snooze_night_at(&s, night_day(dt(21, 4, 59)), dt(21, 5, 1), morning_utc);
        assert!(!t5.due_at(&s, dt(21, 5, 16), morning_utc + 15 * 60_000));
    }

    #[test]
    fn the_card_is_the_time_what_it_is_time_for_and_snooze() {
        for (every, h, m) in [(15, 23, 45), (1, 0, 0), (60, 4, 59), (10, 11, 11)] {
            let face = Face { focus: Some(Action::Sleep(Press::Snooze)), ..Face::new(&SleepSchedule::new("23:00", every), dt(20, h, m)) };
            let scene = face.lay();
            let label = format!("Snooze {every} min");
            assert_eq!(scene.texts(), [format!("{h:02}:{m:02}").as_str(), "Time for sleep", label.as_str()]);
            assert_eq!((scene.w, scene.h, scene.hits.len(), scene.hits[0].action), (W, H, 1, Action::Sleep(Press::Snooze)));
            crate::games::view::proof::fits(&scene);
        }
    }

    #[test]
    fn its_lines_arrive_one_after_the_other() {
        let at = |since| Face { since, ..Face::new(&SleepSchedule::new("23:00", 15), dt(20, 23, 0)) }.lay();
        let shown = |s: &Scene| s.items.iter().filter_map(|i| if let Item::Text { color, .. } = i { Some(color.a) } else { None }).collect::<Vec<f32>>();
        assert!(shown(&at(0)).iter().all(|a| *a == 0.0));
        let half = shown(&at(200));
        assert!(half[0] > half[1] && half[1] > half[2] && half[2] > 0.0, "{half:?}");
        assert_eq!(at(crate::games::view::SETTLED_MS), at(u32::MAX));
    }
}
