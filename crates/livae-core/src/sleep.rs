//! Late-evening Sleep Nudge: a calm glass card that comes at a chosen bedtime and returns every N minutes (23:00,
//! every 15 min by default) until the user sleeps, pushes it back or turns it off for the night.
//!
//! Shared across macOS and Windows: scheduling (`SleepSchedule`, `SleepTracker`) and layout (`Face::lay` -> `Scene`)
//! live here once, so both apps draw the same card. The card is one drawing: the night as a half circle standing on
//! the horizon (the card's hairline), bedtime at its left foot and 05:00 (where the nudge's night ends) at its
//! right, a moon at now that is the sky's one light, the clock inside; under the horizon one calm line and the
//! footer.

pub use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};

use crate::games::view::{
    Action, Align, Color, Scene, Style, Weight, ACTION, INK, LINE_STRONG, SECONDARY, SURFACE, SURFACE_HOVER, TEXT,
};
use crate::icons::Icon;

/// A sleep-nudge night ends at 05:00 local time: nudges after midnight belong to the evening before, and at 05:00
/// any "Off tonight" dismissal or nudge count resets cleanly for the coming evening.
pub const NIGHT_ENDS_HOUR: u32 = 5;

/// Panel dimensions in logical points (Livae's centred glass card family: the same 32 pt sides, 40 pt footer pills
/// and 24 pt bottom as the evening journal).
pub const W: f32 = 520.0;
pub const H: f32 = 352.0;
const SIDE: f32 = 32.0;
const INNER: f32 = W - 2.0 * SIDE;
/// The horizon: the card's one hairline (DESIGN rule 7). The night's arch stands on it, so the dial and the line
/// are one drawing and nothing floats between them.
const HORIZON: f32 = 200.0;
/// The arch: a half circle from bedtime (left foot) to the night's end at 05:00 (right foot).
const ARCH_R: f32 = 152.0;
/// Degrees up from the left foot where the lit arc's core (2.5 pt) and its halo (6 pt) begin: half their widths.
const CORE_LIFT: f32 = 0.5;
const HALO_LIFT: f32 = 1.2;
/// The arch carries a short mark at each half hour of the clock up to this long a night; a longer one (a bedtime
/// set by hand in the settings file) keeps the hours only.
const HALF_HOURS_UP_TO_MIN: u32 = 480;
/// The moon covers the mark it stands on: no mark is drawn within this many degrees of it.
const MOON_COVERS: f32 = 2.5;
/// From an arch foot out to its time, and that time's box.
const ANCHOR_GAP: f32 = 16.0;
const ANCHOR_W: f32 = 48.0;
/// Footer pills are 40 pt tall like the journal's; a press counts on the full 44 pt target around them.
const FOOTER_H: f32 = 40.0;
const HIT_H: f32 = 44.0;
const BOTTOM: f32 = 24.0;
/// Left and right of a footer label: the quiet text button, then the two pills.
const QUIET_PAD: f32 = 12.0;
const PILL_PAD: f32 = 20.0;
const PILL_GAP: f32 = 8.0;
/// "Sleep now" and "Press again" share one width, so arming never moves the footer.
const PRIMARY_W: f32 = 120.0;
const SNOOZE_MIN_W: f32 = 96.0;

/// Cool moonlit silver-blue for early bedtime nudges (< 60 min past bedtime).
pub const MOONLIGHT: Color = Color::rgb([0x98, 0xb6, 0xeb]);
/// Soft warm lunar amber once past an hour overdue (>= 60 min past bedtime).
pub const LATE_AMBER: Color = Color::rgb([0xe8, 0xb8, 0x7e]);

/// Curated calm, non-preachy evening lines (zero em dashes, sized for one clean balanced line).
pub const LINES: [&str; 10] = [
    "Nothing left tonight is worth tomorrow morning.",
    "Close the lid. Everything stays clear until morning.",
    "Your best work tomorrow starts by stopping now.",
    "The screen stays bright after the mind is done.",
    "Leave a clean edge for tomorrow. Rest now.",
    "One more scroll never pays back an hour of sleep.",
    "Everything still open can wait until morning.",
    "Step away while the night is still quiet.",
    "Deep work tomorrow is built tonight.",
    "Let the day end here.",
];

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
    /// Number of nudges already dismissed/snoozed tonight.
    nudges: u32,
    /// Night the `nudges` count belongs to.
    day: Option<NaiveDate>,
}

impl SleepTracker {
    fn sync_night(&mut self, now: NaiveDateTime) -> NaiveDate {
        let night = night_day(now);
        if self.day != Some(night) {
            self.nudges = 0;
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
        self.nudges = self.nudges.saturating_add(1);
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
        self.nudges = self.nudges.saturating_add(1);
        self.until_utc = Some(utc_ms.saturating_add(s.every.num_milliseconds()));
        self.until = Some(now + s.every);
    }

    /// Silence nudges for a specific evening `night` (prevents a popup left open past 05:00 from silencing the next night).
    pub fn dismiss_night(&mut self, night: NaiveDate) {
        if self.day != Some(night) {
            self.nudges = 0;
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

    /// How many times tonight's nudge has already been pushed back.
    pub fn nudges_tonight(&self, now: NaiveDateTime) -> u32 {
        if self.day == Some(night_day(now)) { self.nudges } else { 0 }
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

/// Interactive actions on the Sleep Nudge card (`Action::Sleep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    DismissTonight,
    Snooze,
    SleepNow,
}

/// All visual state rendered into the Sleep Nudge `Scene`.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub now: NaiveDateTime,
    pub after: NaiveTime,
    pub every_min: u32,
    pub nudges_tonight: u32,
    /// When `true`, keyboard Enter already armed "Sleep now" once -> shows "Press again" so an accidental
    /// mid-typing Enter never suspends the computer.
    pub armed: bool,
    pub hover: Option<Action>,
    pub focus: Option<Action>,
}

impl Face {
    pub fn new(s: &SleepSchedule, now: NaiveDateTime, nudges_tonight: u32) -> Self {
        Self {
            now,
            after: s.after,
            every_min: s.every_min,
            nudges_tonight,
            armed: false,
            hover: None,
            focus: None,
        }
    }

    /// Minutes past `after` for this face (0 if previewed early).
    pub fn minutes_past(&self) -> u32 {
        let sched = SleepSchedule { after: self.after, every: TimeDelta::minutes(self.every_min.max(1).into()), every_min: self.every_min.max(1) };
        sched.minutes_past(self.now).unwrap_or(0)
    }

    /// How long this face's night is: from bedtime to 05:00, where the nudges stop. The arch spans exactly this,
    /// so the moon reaches the right foot as the night ends and never waits there.
    pub fn night_min(&self) -> u32 {
        let sched = SleepSchedule { after: self.after, every: TimeDelta::minutes(1), every_min: 1 };
        let night = night_day(self.now);
        let ends = (night + TimeDelta::days(1)).and_hms_opt(NIGHT_ENDS_HOUR, 0, 0).unwrap_or(self.now);
        (ends - sched.bedtime(night)).num_minutes().clamp(1, 24 * 60) as u32
    }

    /// Deterministic calm line for tonight and this nudge index.
    pub fn line(&self) -> &'static str {
        let night = night_day(self.now);
        let idx = (night.num_days_from_ce().unsigned_abs() as usize + self.nudges_tonight as usize) % LINES.len();
        LINES[idx]
    }

    /// The line under the clock: "Bedtime", "30 min past bedtime", "1 h 15 min past bedtime"; "Before bedtime"
    /// for a daytime preview. The hour itself is not repeated here: it stands at the arch's left foot.
    pub fn subtitle(&self) -> String {
        let sched = SleepSchedule { after: self.after, every: TimeDelta::minutes(self.every_min.max(1).into()), every_min: self.every_min.max(1) };
        let Some(mins) = sched.minutes_past(self.now) else { return "Before bedtime".into() };
        let (h, m) = (mins / 60, mins % 60);
        match (h, m) {
            (0, 0) => "Bedtime".into(),
            (0, m) => format!("{m} min past bedtime"),
            (h, 0) => format!("{h} h past bedtime"),
            (h, m) => format!("{h} h {m} min past bedtime"),
        }
    }

    fn hot(&self, a: Action) -> bool {
        self.hover == Some(a)
    }

    /// The family's keyboard outline (1 pt of the focus grey, 2 pt of air), as on the journal's footer.
    #[allow(clippy::too_many_arguments)] // a box, a radius
    fn ring(&self, s: &mut Scene, a: Action, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        if self.focus == Some(a) {
            s.ring(x, y, w, h, radius);
        }
    }

    /// Build the cross-platform `Scene` drawn identically on macOS AppKit and Windows Direct2D.
    pub fn lay(&self) -> Scene {
        let mut s = Scene::new(W, H);
        let mins = self.minutes_past();
        let accent = if mins >= 60 { LATE_AMBER } else { MOONLIGHT };
        // The whole night along the half circle: bedtime at the left foot, 05:00 at the right.
        let night = self.night_min();
        let sweep = 180.0 * (mins as f32 / night as f32).clamp(0.0, 1.0);
        let lit = sweep > 0.5;
        let cx = W / 2.0;
        let cy = HORIZON + 0.5;
        let r = ARCH_R;
        let tip = (-180.0 + sweep).to_radians();
        let (nx, ny) = (cx + r * tip.cos(), cy + r * tip.sin());

        // 1. The sky has one light, the moon where it stands now: its halo, its bloom and what it scatters across
        // the sky, in the night's colour. It moves with the clock, and the horizon cuts it as a horizon does.
        s.light(0.0, 0.0, W, HORIZON, (nx, ny), crate::tokens::radius::PANEL as f32, accent);

        // 2. The horizon (the signature hairline from the card's left edge, fading right) and the arch standing on it.
        s.hairline(0.0, HORIZON, W);
        s.arc(cx, cy, r, -180.0, 180.0, 1.5, Color::white(0.12));
        // A chapter ring just inside the track, on the clock's own hours: each a longer mark, each half hour a short
        // one. The feet need none (their times are written out), and the hours already behind take the night's colour.
        let first = 30 - self.after.minute() % 30;
        for past in (first..night).step_by(30) {
            let hour = (self.after.minute() + past).is_multiple_of(60);
            if !hour && night > HALF_HOURS_UP_TO_MIN {
                continue;
            }
            let at = 180.0 * past as f32 / night as f32;
            if (at - sweep).abs() < MOON_COVERS {
                continue;
            }
            let rad = (-180.0 + at).to_radians();
            let (cos, sin) = (rad.cos(), rad.sin());
            let (inner, outer) = (if hour { r - 11.0 } else { r - 8.0 }, r - 5.0);
            let color = match (lit && at <= sweep, hour) {
                (true, true) => accent.alpha(0.62),
                (true, false) => accent.alpha(0.34),
                (false, true) => Color::white(0.30),
                (false, false) => Color::white(0.15),
            };
            s.line(cx + inner * cos, cy + inner * sin, cx + outer * cos, cy + outer * sin, if hour { 1.25 } else { 1.0 }, color);
        }

        // The night so far (nothing at bedtime itself: the orb waits on the horizon), then the orb at now.
        // Both strokes start a hair up the arch, so their round ends rest on the horizon instead of dipping under it.
        if lit {
            if sweep > HALO_LIFT {
                s.arc(cx, cy, r, -180.0 + HALO_LIFT, sweep - HALO_LIFT, 6.0, accent.alpha(0.14));
            }
            s.arc(cx, cy, r, -180.0 + CORE_LIFT, (sweep - CORE_LIFT).max(0.0), 2.5, accent.alpha(0.95));
        }
        s.fill(nx - 4.0, ny - 4.0, 8.0, 8.0, 4.0, Color::white(0.98));

        // 3. Inside the arch, one centred stack: the moon, the clock (the view's one large figure) and what the
        // night has cost so far. The two feet's times stand outside the arch on the horizon, like the ends of a scale.
        s.icon(Icon::Moon, cx - 10.0, 68.0, 20.0, accent);
        s.text(self.now.format("%H:%M").to_string(), SIDE, 92.0, INNER, 64.0, CLOCK, TEXT, Align::Center);
        s.text(self.subtitle(), cx - r + 24.0, 156.0, 2.0 * r - 48.0, 20.0, LABEL, SECONDARY, Align::Center);

        let anchor_y = HORIZON - 24.0;
        let (start, end) = (self.after, NaiveTime::from_hms_opt(NIGHT_ENDS_HOUR, 0, 0).unwrap_or(self.after));
        s.text(start.format("%H:%M").to_string(), cx - r - ANCHOR_GAP - ANCHOR_W, anchor_y, ANCHOR_W, 20.0, LABEL, SECONDARY, Align::Right);
        s.text(end.format("%H:%M").to_string(), cx + r + ANCHOR_GAP, anchor_y, ANCHOR_W, 20.0, LABEL, SECONDARY, Align::Left);

        // One short mark per time tonight's nudge was pushed back, the latest lit.
        let pips = (self.nudges_tonight as usize).min(6);
        if pips > 0 {
            let (pip_w, pip_gap) = (12.0, 4.0);
            let total = pips as f32 * pip_w + (pips - 1) as f32 * pip_gap;
            let x0 = (cx - total / 2.0).round();
            for i in 0..pips {
                let alpha = if i + 1 == pips { 0.92 } else { 0.34 };
                s.fill(x0 + i as f32 * (pip_w + pip_gap), 184.0, pip_w, 2.0, 1.0, accent.alpha(alpha));
            }
        }

        // 4. Below the horizon: the one calm line, then the footer.
        s.text(self.line(), SIDE, 232.0, INNER, 24.0, PROMPT, TEXT, Align::Center);

        // 5. The footer: quiet "Off tonight" on the left; ordinary "In N min" and the one primary "Sleep now" on the
        // right. Each press counts 2 pt above and below its 40 pt pill.
        let fy = H - BOTTOM - FOOTER_H;
        let hy = fy - (HIT_H - FOOTER_H) / 2.0;
        let round = FOOTER_H / 2.0;

        let off = Action::Sleep(Press::DismissTonight);
        let off_label = "Off tonight";
        let off_w = BUTTON.width(off_label).ceil() + 2.0 * QUIET_PAD;
        let off_x = SIDE - QUIET_PAD;
        if self.hot(off) {
            s.fill(off_x, fy, off_w, FOOTER_H, round, SURFACE);
        }
        s.text(off_label, off_x, fy, off_w, FOOTER_H, BUTTON, if self.hot(off) { TEXT } else { SECONDARY }, Align::Center);
        self.ring(&mut s, off, off_x, fy, off_w, FOOTER_H, round);
        s.hit(off_x, hy, off_w, HIT_H, off);

        let sleep = Action::Sleep(Press::SleepNow);
        let sleep_label = if self.armed { "Press again" } else { "Sleep now" };
        let sleep_x = W - SIDE - PRIMARY_W;
        s.fill(sleep_x, fy, PRIMARY_W, FOOTER_H, round, if self.hot(sleep) { ACTION.alpha(0.90) } else { ACTION });
        s.text(sleep_label, sleep_x, fy, PRIMARY_W, FOOTER_H, BUTTON, INK, Align::Center);
        self.ring(&mut s, sleep, sleep_x, fy, PRIMARY_W, FOOTER_H, round);
        s.hit(sleep_x, hy, PRIMARY_W, HIT_H, sleep);

        // Ordinary: transparent with the stronger edge; the pointer over it is a surface change, nothing more.
        let snooze = Action::Sleep(Press::Snooze);
        let snooze_label = format!("In {} min", self.every_min.max(1));
        let snooze_w = (BUTTON.width(&snooze_label).ceil() + 2.0 * PILL_PAD).max(SNOOZE_MIN_W);
        let snooze_x = sleep_x - PILL_GAP - snooze_w;
        if self.hot(snooze) {
            s.fill(snooze_x, fy, snooze_w, FOOTER_H, round, SURFACE_HOVER);
        }
        s.stroke(snooze_x, fy, snooze_w, FOOTER_H, round, 1.0, LINE_STRONG);
        s.text(snooze_label, snooze_x, fy, snooze_w, FOOTER_H, BUTTON, TEXT, Align::Center);
        self.ring(&mut s, snooze, snooze_x, fy, snooze_w, FOOTER_H, round);
        s.hit(snooze_x, hy, snooze_w, HIT_H, snooze);

        s
    }
}

/// The card's four text styles (the system's limit for one screen): the clock, the 14 pt line and times, the calm
/// sentence, and the buttons. Tabular figures on the live clock keep hours and colon steady as minutes tick.
const CLOCK: Style = Style::new(56.0, Weight::Medium, 64.0).figures();
const LABEL: Style = Style::new(14.0, Weight::Regular, 20.0);
const PROMPT: Style = Style::new(16.0, Weight::Regular, 24.0);
const BUTTON: Style = Style::new(14.0, Weight::Medium, 20.0);

/// Duration a keyboard-armed "Sleep now" ("Press again") stays live before auto-disarming.
pub const ARM_WINDOW_MS: i64 = 3_000;
/// Brief settle window after the popup opens so an in-flight keystroke cannot arm sleep.
pub const OPEN_GRACE_MS: i64 = 500;

/// Outcome of a keyboard activation targeting `Press::SleepNow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepKey {
    /// Within open grace period: ignore the keystroke.
    Ignored,
    /// First deliberate Enter/Space on focused SleepNow: show "Press again" for 3 s.
    Armed,
    /// Second deliberate press within `ARM_WINDOW_MS` with no intervening keys: run `System::Sleep`.
    Confirmed,
}

/// Anti-accidental-sleep keyboard arming state shared across macOS and Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArmGuard {
    opened_ms: Option<i64>,
    armed_at_ms: Option<i64>,
}

impl ArmGuard {
    pub fn opened(&mut self, now_ms: i64) {
        self.opened_ms = Some(now_ms);
        self.armed_at_ms = None;
    }

    pub fn reset(&mut self) {
        self.opened_ms = None;
        self.armed_at_ms = None;
    }

    pub fn is_armed(&self, now_ms: i64) -> bool {
        self.armed_at_ms.is_some_and(|t| now_ms >= t && now_ms - t < ARM_WINDOW_MS)
    }

    /// Clear armed state (called on any non-activation key, hover away, focus move, or 3 s timeout).
    /// Returns `true` if the guard was armed and the UI should repaint "Sleep now".
    pub fn disarm(&mut self) -> bool {
        self.armed_at_ms.take().is_some()
    }

    pub fn activate_sleep(&mut self, now_ms: i64) -> SleepKey {
        if self.opened_ms.is_some_and(|t| now_ms >= t && now_ms - t < OPEN_GRACE_MS) {
            return SleepKey::Ignored;
        }
        if self.is_armed(now_ms) {
            self.armed_at_ms = None;
            SleepKey::Confirmed
        } else {
            self.armed_at_ms = Some(now_ms);
            SleepKey::Armed
        }
    }
}

/// Keyboard Tab stops across the Sleep Nudge footer.
pub fn stops() -> [Action; 3] {
    [Action::Sleep(Press::DismissTonight), Action::Sleep(Press::Snooze), Action::Sleep(Press::SleepNow)]
}

/// Move keyboard focus forward or backward across footer controls.
pub fn tab(current: Option<Action>, back: bool) -> Action {
    let all = stops();
    match current.and_then(|a| all.iter().position(|x| *x == a)) {
        Some(i) => all[if back { (i + all.len() - 1) % all.len() } else { (i + 1) % all.len() }],
        None => if back { all[all.len() - 1] } else { all[0] },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::view::{metrics, Item};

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
        assert_eq!(t.nudges_tonight(dt(20, 23, 5)), 1);
        assert!(!t.due(&s, dt(20, 23, 14)));
        assert_eq!(t.next_check_secs(&s, dt(20, 23, 5)), 600.0);
        assert!(t.due(&s, dt(20, 23, 15)));

        // Still same night after midnight.
        t.snooze(&s, dt(21, 0, 15));
        assert_eq!(t.nudges_tonight(dt(21, 0, 20)), 2);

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
        assert_eq!(t.nudges_tonight(dt(21, 23, 0)), 0);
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
    fn every_sleep_line_and_state_fits_scene_with_zero_em_dashes() {
        let s = SleepSchedule::new("23:00", 15);
        for (i, &line) in LINES.iter().enumerate() {
            assert!(!line.contains('\u{2014}'), "em dash in sleep line: {line}");
            let mins = (i as u32) * 20;
            let now = dt(20, 23, 0) + TimeDelta::minutes(mins.into());
            let mut face = Face::new(&s, now, i as u32);
            face.armed = i % 2 == 1;
            face.focus = Some(stops()[i % 3]);
            let scene = face.lay();
            assert_eq!((scene.w, scene.h), (W, H));
            for action in stops() {
                let hit = scene.hit_of(action).expect("footer button hit");
                assert!(hit.x >= 0.0 && hit.y >= 0.0 && hit.x + hit.w <= W && hit.y + hit.h <= H);
                assert!(hit.w >= 44.0 && hit.h >= 44.0, "a footer press counts on the full 44 pt target");
            }
            for item in &scene.items {
                if let Item::Text { text, w, h, size, weight, wrap, line: lh, tabular, caps, .. } = item {
                    assert!(!text.contains('\u{2014}'), "em dash in scene text: {text}");
                    if *wrap {
                        let used = metrics::lines(text, *w, *size, *weight) as i32;
                        let room = (*h / *lh).floor() as i32;
                        assert!(used <= room, "{text:?} needs {used} lines, fits {room}");
                    } else {
                        let tw = metrics::width(text, *size, *weight, *tabular, *caps);
                        assert!(tw <= *w + 1.0, "{text:?} width {tw:.1} > {w:.1}");
                    }
                }
            }
        }
        for line in LINES {
            assert!(!line.contains('\u{2014}'), "em dash in sleep copy: {line}");
            let w = metrics::width(line, 16.0, Weight::Regular, false, false);
            assert!(w <= INNER, "sleep line overflows single balanced line: {line:?} ({w:.1} > {INNER:.1})");
        }
    }

    #[test]
    fn card_keeps_the_design_rules_at_every_hour() {
        let footer_x = |scene: &Scene| stops().map(|a| scene.hit_of(a).unwrap().x);
        // Every bedtime Settings offers, the shortest and longest repeat, from a daytime preview to the last minute.
        for after in ["21:00", "23:00", "00:30", "01:00"] {
            for every in [1, 15, 60] {
                let s = SleepSchedule::new(after, every);
                let bedtime = s.bedtime(night_day(dt(20, 12, 0)));
                let last = (dt(21, 4, 59) - bedtime).num_minutes();
                for mins in [-60, 0, 1, 59, 60, 61, 239, 240, last] {
                    let face = Face::new(&s, bedtime + TimeDelta::minutes(mins), 9);
                    let scene = face.lay();
                    // At most four text styles on the card (the system's limit for one screen).
                    let mut styles: Vec<(u32, Weight)> = scene.items.iter().filter_map(|i| if let Item::Text { size, weight, .. } = i { Some((*size as u32, *weight)) } else { None }).collect();
                    styles.sort_by_key(|(size, weight)| (*size, *weight as u8));
                    styles.dedup();
                    assert!(styles.len() <= crate::tokens::limits::STYLES_PER_SCREEN, "{styles:?}");
                    for item in &scene.items {
                        match item {
                            // Nothing under 14 pt, so secondary text is always allowed; no dimmed text anywhere.
                            Item::Text { text, w, size, weight, color, tabular, caps, .. } => {
                                assert!(*size >= 14.0 && color.a == 1.0, "{text:?}");
                                if (*size - CLOCK.size).abs() < 0.5 {
                                    assert!(*tabular, "live clock must use tabular figures so minutes never shift horizontally");
                                }
                                assert!(metrics::width(text, *size, *weight, *tabular, *caps) <= *w, "{text:?} is cut at {after} +{mins}");
                            }
                            // Every drawn mark stays inside the card.
                            Item::Fill { x, y, w, h, .. } | Item::Stroke { x, y, w, h, .. } => assert!(*x >= 0.0 && *y >= 0.0 && x + w <= W && y + h <= H),
                            // The sky's light ends on the horizon and at the card's own edges and corners.
                            Item::Light { x, y, w, h, corner, .. } => {
                                assert_eq!((*x, *y, *w, *h), (0.0, 0.0, W, HORIZON));
                                assert_eq!(*corner, crate::tokens::radius::PANEL as f32);
                            }
                            Item::Line { x1, y1, x2, y2, .. } => assert!(y1.max(*y2) < HORIZON && x1.min(*x2) > 0.0 && x1.max(*x2) < W, "an hour mark under the horizon at {after} +{mins}"),
                            _ => {}
                        }
                    }
                    // Arming "Sleep now" changes its word, never the footer's layout.
                    let armed = Face { armed: true, focus: Some(Action::Sleep(Press::SleepNow)), ..face.clone() }.lay();
                    assert_eq!(footer_x(&scene), footer_x(&armed));
                    // The bedtime is written once: at the arch's left foot, not again under the clock.
                    let at = s.after.format("%H:%M").to_string();
                    assert!(!face.subtitle().contains(&at), "{}", face.subtitle());
                    assert!(scene.texts().contains(&at.as_str()));
                }
            }
        }
        let s = SleepSchedule::new("23:00", 15);
        let said = |d, h, m| Face::new(&s, dt(d, h, m), 0).subtitle();
        assert_eq!(said(20, 14, 0), "Before bedtime");
        assert_eq!(said(20, 23, 0), "Bedtime");
        assert_eq!(said(20, 23, 45), "45 min past bedtime");
        assert_eq!(said(21, 0, 0), "1 h past bedtime");
        assert_eq!(said(21, 1, 15), "2 h 15 min past bedtime");
    }

    #[test]
    fn the_arch_is_the_whole_night_and_the_moon_is_its_one_light() {
        let moon = |scene: &Scene| scene.items.iter().find_map(|i| if let Item::Fill { x, y, w, color, .. } = i { (*w == 8.0 && color.r == 255).then_some((x + 4.0, y + 4.0)) } else { None }).unwrap();
        let marks = |scene: &Scene| scene.items.iter().filter(|i| matches!(i, Item::Line { .. })).count();
        // Every night ends at 05:00, whatever the bedtime: the right foot says so, and the arch spans all of it.
        for (after, night) in [("21:00", 480), ("23:00", 360), ("23:30", 330), ("00:30", 270), ("01:00", 240)] {
            let s = SleepSchedule::new(after, 15);
            let bedtime = s.bedtime(night_day(dt(20, 12, 0)));
            let at = |mins: i64| Face::new(&s, bedtime + TimeDelta::minutes(mins), 0);
            assert_eq!(at(0).night_min(), night, "{after}");
            assert_eq!(at(i64::from(night) - 1).night_min(), night, "{after}");
            let scene = at(0).lay();
            assert!(scene.texts().contains(&"05:00"), "{after}");
            // At bedtime the moon rests on the left foot, on the horizon; halfway through the night it is at the
            // top; in the last minute it is just short of the right foot.
            let (cx, cy) = (W / 2.0, HORIZON + 0.5);
            let close = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
            assert!(close(moon(&scene), (cx - ARCH_R, cy)), "{after}: {:?}", moon(&scene));
            assert!(close(moon(&at(i64::from(night) / 2).lay()), (cx, cy - ARCH_R)), "{after}");
            let last = moon(&at(i64::from(night) - 1).lay());
            assert!(last.0 > cx + ARCH_R - 1.0 && last.0 < cx + ARCH_R && last.1 < cy, "{after}: {last:?}");
            // The sky's one light comes from the moon, wherever it stands.
            for mins in [0, 15, 90, i64::from(night) - 1] {
                let scene = at(mins).lay();
                let lights: Vec<(f32, f32)> = scene.items.iter().filter_map(|i| if let Item::Light { sx, sy, .. } = i { Some((*sx, *sy)) } else { None }).collect();
                assert_eq!(lights.len(), 1, "{after} +{mins}");
                assert!(close(lights[0], moon(&scene)), "{after} +{mins}");
            }
        }
        // The marks are the clock's own hours and half hours between the feet: 23:00 to 05:00 has five hours and
        // six half hours, 23:30 five and five; the moon covers the mark it stands on (00:30 is one).
        let s = SleepSchedule::new("23:00", 15);
        assert_eq!(marks(&Face::new(&s, dt(20, 23, 10), 0).lay()), 11);
        assert_eq!(marks(&Face::new(&s, dt(21, 0, 30), 0).lay()), 10);
        assert_eq!(marks(&Face::new(&SleepSchedule::new("23:30", 15), dt(20, 23, 40), 0).lay()), 10);
        // A long night set by hand keeps its hours only.
        assert_eq!(marks(&Face::new(&SleepSchedule::new("18:00", 15), dt(20, 18, 10), 0).lay()), 10);
    }

    #[test]
    fn arm_guard_blocks_mid_sentence_typing_and_expires_after_three_seconds() {
        let mut g = ArmGuard::default();
        g.opened(1_000);
        // Enter arriving inside the 500 ms open grace period is ignored.
        assert_eq!(g.activate_sleep(1_200), SleepKey::Ignored);
        assert!(!g.is_armed(1_200));
        // First deliberate Enter arms.
        assert_eq!(g.activate_sleep(2_000), SleepKey::Armed);
        assert!(g.is_armed(2_000));
        // Any intervening keystroke (e.g. typing a word or unfocused Space) disarms immediately.
        assert!(g.disarm());
        assert!(!g.is_armed(2_100));
        assert_eq!(g.activate_sleep(2_200), SleepKey::Armed);
        // Waiting past ARM_WINDOW_MS (3 s) expires the arm rather than confirming.
        assert!(!g.is_armed(2_200 + ARM_WINDOW_MS));
        assert_eq!(g.activate_sleep(2_200 + ARM_WINDOW_MS), SleepKey::Armed);
        // Second immediate Enter with no intervening keystroke confirms.
        assert_eq!(g.activate_sleep(2_200 + ARM_WINDOW_MS + 400), SleepKey::Confirmed);
        assert!(!g.is_armed(2_200 + ARM_WINDOW_MS + 400));
        // Tab from unfocused starts at the leftmost control ("Off tonight").
        assert_eq!(tab(None, false), Action::Sleep(Press::DismissTonight));
    }

    /// `LIVAE_PROOF_DIR=dir cargo test -p livae-core -- --ignored sleep_proof`: renders five Sleep Nudge states
    /// with the real Livae Sans font so they can be checked visually.
    #[test]
    #[ignore]
    fn sleep_proof() {
        let Some(dir) = std::env::var_os("LIVAE_PROOF_DIR").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").canonicalize().unwrap();
        let face_css = |weight: u32, file: &str| {
            format!("@font-face{{font-family:'Livae Sans';font-weight:{weight};src:url('file://{}/{file}')}}", fonts.display())
        };
        let all_fonts = format!(
            "{}{}{}{}",
            face_css(400, "LivaeSans-Regular.ttf"),
            face_css(500, "LivaeSans-Medium.ttf"),
            face_css(600, "LivaeSans-SemiBold.ttf"),
            face_css(700, "LivaeSans-Bold.ttf"),
        );
        let sched = SleepSchedule::new("23:00", 15);
        let states = [
            ("sleep-1-bedtime", Face::new(&sched, dt(20, 23, 0), 0)),
            ("sleep-2-nudge-3", Face::new(&sched, dt(20, 23, 45), 3)),
            ("sleep-3-late-amber", Face::new(&sched, dt(21, 0, 30), 5)),
            ("sleep-4-armed", Face { armed: true, focus: Some(Action::Sleep(Press::SleepNow)), ..Face::new(&sched, dt(21, 1, 15), 6) }),
            ("sleep-5-hover-snooze", Face { hover: Some(Action::Sleep(Press::Snooze)), ..Face::new(&sched, dt(20, 23, 15), 1) }),
        ];

        let mut figures = String::new();
        for (name, face) in &states {
            let scene = face.lay();
            let svg = render_proof_svg(&scene, name);
            let single = format!(
                "<!doctype html><meta charset=utf-8><style>{all_fonts}\nbody{{margin:0;padding:48px;background:radial-gradient(circle at 50% 25%, #121722 0%, #050608 65%, #000 100%);display:flex;justify-content:center;align-items:center;min-height:100vh;box-sizing:border-box}}</style>{svg}",
            );
            std::fs::write(dir.join(format!("{name}.html")), single).unwrap();
            figures.push_str(&format!("<figure><figcaption>{name}</figcaption>{svg}</figure>"));
        }
        let index = format!(
            "<!doctype html><meta charset=utf-8><style>{all_fonts}\nbody{{margin:0;padding:32px;background:#07080b;color:#cdd0d6;font:13px 'Livae Sans';display:flex;flex-wrap:wrap;gap:32px}}figure{{margin:0}}figcaption{{margin:0 0 10px;opacity:.7}}</style>{figures}",
        );
        std::fs::write(dir.join("sleep-proof.html"), index).unwrap();
    }

    fn render_proof_svg(scene: &Scene, id_prefix: &str) -> String {
        fn css(c: Color) -> String {
            format!("rgba({},{},{},{:.3})", c.r, c.g, c.b, c.a)
        }
        fn esc(t: &str) -> String {
            t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        }
        fn b64(bytes: &[u8]) -> String {
            const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
            for chunk in bytes.chunks(3) {
                let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
                for k in 0..4 {
                    out.push(if k <= chunk.len() { T[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
                }
            }
            out
        }
        let (w, h) = (scene.w, scene.h);
        let mut inner = String::new();
        for item in &scene.items {
            match item {
                Item::Fill { x, y, w, h, radius, color } => inner += &format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{radius}" fill="{}"/>"#, css(*color)),
                Item::Stroke { x, y, w, h, radius, width, color } => {
                    inner += &format!(r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="none" stroke="{}" stroke-width="{width}"/>"#, x + width / 2.0, y + width / 2.0, w - width, h - width, (radius - width / 2.0).max(0.0), css(*color))
                }
                Item::Line { x1, y1, x2, y2, width, color } => {
                    inner += &format!(r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{}" stroke-width="{width}" stroke-linecap="round"/>"#, css(*color))
                }
                Item::Light { x, y, w, h, sx, sy, corner, color } => {
                    // The very pixels both apps show, at 2x.
                    let img = crate::paint::light(*w, *h, 2.0, (sx - x, sy - y), [color.r, color.g, color.b], color.a, *corner);
                    inner += &format!(r#"<image x="{x}" y="{y}" width="{w}" height="{h}" href="data:image/png;base64,{}"/>"#, b64(&img.png()));
                }
                Item::Arc { cx, cy, r, start_deg, sweep_deg, width, color } => {
                    let sr = start_deg.to_radians();
                    let er = (start_deg + sweep_deg).to_radians();
                    let (x0, y0) = (cx + r * sr.cos(), cy + r * sr.sin());
                    let (x1, y1) = (cx + r * er.cos(), cy + r * er.sin());
                    let large = if sweep_deg.abs() > 180.0 { 1 } else { 0 };
                    let sweep = if *sweep_deg >= 0.0 { 1 } else { 0 };
                    inner += &format!(r#"<path d="M{x0:.2} {y0:.2} A{r} {r} 0 {large} {sweep} {x1:.2} {y1:.2}" fill="none" stroke="{}" stroke-width="{width}" stroke-linecap="round"/>"#, css(*color));
                }
                Item::Text { x, y, w, h, text, size, weight, color, align, wrap, line, tabular, caps } => {
                    let wt = match weight {
                        Weight::Regular => 400,
                        Weight::Medium => 500,
                        Weight::SemiBold => 600,
                    };
                    let justify = match align { Align::Left => "flex-start", Align::Center => "center", Align::Right => "flex-end" };
                    let ta = match align { Align::Left => "left", Align::Center => "center", Align::Right => "right" };
                    let extra = format!("{}{}", if *tabular { "font-variant-numeric:tabular-nums;" } else { "" }, if *caps { "letter-spacing:.05em;" } else { "" });
                    let body = if *wrap {
                        format!(r#"<div style="width:{w}px;height:{h}px;overflow:hidden;line-height:{line}px;text-align:{ta}">{}</div>"#, esc(text))
                    } else {
                        format!(r#"<div style="width:{w}px;height:{h}px;display:flex;align-items:center;justify-content:{justify}"><span style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis">{}</span></div>"#, esc(text))
                    };
                    inner += &format!(r#"<foreignObject x="{x}" y="{y}" width="{w}" height="{h}"><div xmlns="http://www.w3.org/1999/xhtml" style="font:{wt} {size}px 'Livae Sans';color:{};{extra}">{body}</div></foreignObject>"#, css(*color));
                }
                Item::Icon { icon, x, y, size, color } => {
                    let img = crate::icons::icon(*icon, (size * 3.0) as u32, [color.r, color.g, color.b]);
                    inner += &format!(r#"<image x="{x}" y="{y}" width="{size}" height="{size}" opacity="{}" href="data:image/png;base64,{}"/>"#, color.a, b64(&img.png()));
                }
                Item::Hairline { x, y, w } => inner += &format!(r#"<rect x="{x}" y="{y}" width="{w}" height="1" fill="url(#{id_prefix}-hair)"/>"#),
                _ => {}
            }
        }
        let r = crate::tokens::radius::PANEL;
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
<defs>
<clipPath id="{id_prefix}-clip"><rect width="{w}" height="{h}" rx="{r}"/></clipPath>
<linearGradient id="{id_prefix}-hair" x1="0" x2="1"><stop offset="0" stop-color="#fff" stop-opacity=".17"/><stop offset=".45" stop-color="#fff" stop-opacity=".08"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient>
<linearGradient id="{id_prefix}-glass" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="#050609" stop-opacity=".95"/><stop offset="1" stop-color="#000" stop-opacity=".86"/></linearGradient>
</defs>
<rect width="{w}" height="{h}" rx="{r}" fill="url(#{id_prefix}-glass)"/>
<g clip-path="url(#{id_prefix}-clip)">{inner}</g>
<rect x=".5" y=".5" width="{}" height="{}" rx="{}" fill="none" stroke="rgba(255,255,255,.13)"/></svg>"##,
            w - 1.0,
            h - 1.0,
            r - 0.5,
        )
    }
}
