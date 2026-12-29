//! Night shift: from sunset the screen darkens and turns warmer over two hours, and in the hour after sunrise it is
//! itself again. Set hours can take the sun's place.
//!
//! `Night` says how far along the night is and what that does to each colour. `Shade` lays it over the screens through
//! the graphics card's own colour tables, which cost nothing while they hold: by day it touches nothing, and at night
//! the apps' 30 s housekeeping tick is enough for it, each step too small to see.

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveTime, TimeDelta, Timelike};

use crate::settings::{clock, NightShift};

const DAY: f64 = 1440.0;
/// How long the evening takes to fall and the morning to clear, in minutes.
const EVENING: f64 = 120.0;
const MORNING: f64 = 60.0;

/// Where the time zone's own city lies (tz database): near enough for the sun, and nobody is asked where they are.
fn place(zone: Option<&str>, now: DateTime<FixedOffset>) -> (f64, f64) {
    let row = |line: &str| {
        let mut parts = line.split(' ');
        (Some(parts.next()?) == zone).then_some(())?;
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    };
    // A zone without a city ("Etc/UTC"): the middle of the north, at the clock's own noon.
    include_str!("zones.txt").lines().find_map(row).unwrap_or((45.0, now.offset().local_minus_utc() as f64 / 240.0))
}

/// Sunrise and sunset on `now`'s day, in minutes of its clock (NOAA's general solar position formulas).
fn sun(now: DateTime<FixedOffset>, (lat, lon): (f64, f64)) -> (f64, f64) {
    let g = std::f64::consts::TAU / 365.0 * now.ordinal0() as f64;
    let equation = 229.18 * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin());
    let tilt = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let lat = lat.to_radians();
    let half = (90.833_f64.to_radians().cos() / (lat.cos() * tilt.cos()) - lat.tan() * tilt.tan()).clamp(-1.0, 1.0).acos();
    // Far north and south a day still lasts 6 to 22 hours.
    let half = half.to_degrees().clamp(45.0, 165.0);
    let noon = 720.0 - 4.0 * lon - equation + now.offset().local_minus_utc() as f64 / 60.0;
    ((noon - 4.0 * half).rem_euclid(DAY), (noon + 4.0 * half).rem_euclid(DAY))
}

/// One reading of the settings: when the night is, and how it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Night {
    /// None: with the sun.
    from: Option<NaiveTime>,
    to: Option<NaiveTime>,
    place: (f64, f64),
    brightness: f64,
    warmth: f64,
}

impl Night {
    pub fn new(s: &NightShift, now: DateTime<FixedOffset>) -> Self {
        Self {
            from: clock(&s.from),
            to: clock(&s.to),
            place: place(iana_time_zone::get_timezone().ok().as_deref(), now),
            brightness: s.brightness.clamp(50, 100) as f64 / 100.0,
            warmth: s.warmth.min(100) as f64 / 100.0,
        }
    }

    /// When it starts and ends, in minutes of the day.
    fn hours(&self, now: DateTime<FixedOffset>) -> (f64, f64) {
        let (rise, set) = sun(now, self.place);
        let at = |t: NaiveTime| t.num_seconds_from_midnight() as f64 / 60.0;
        (self.from.map_or(set, at), self.to.map_or(rise, at))
    }

    /// How far along the night is: 0 by day, 1 at full night.
    pub fn level(&self, now: DateTime<FixedOffset>) -> f64 {
        let (start, end) = self.hours(now);
        let since = |t: f64| (now.num_seconds_from_midnight() as f64 / 60.0 - t).rem_euclid(DAY);
        let long = (end - start).rem_euclid(DAY);
        let k = if since(start) < long { since(start) / EVENING } else { (long / EVENING).min(1.0) - since(end) / MORNING };
        let k = k.clamp(0.0, 1.0);
        k * k * (3.0 - 2.0 * k)
    }

    /// The next moment the screen is itself again.
    fn over(&self, now: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
        let left = (self.hours(now).1 + MORNING - now.num_seconds_from_midnight() as f64 / 60.0).rem_euclid(DAY);
        now + TimeDelta::seconds((left * 60.0) as i64 + 1)
    }

    /// What is left of red, green and blue at `level`. Some systems let no colour below `floor`: the warmth counts
    /// first there, so the screen stays a little brighter instead of turning blue again.
    fn light(&self, level: f64, floor: f64) -> [f64; 3] {
        let warm = self.warmth * level;
        // At 50 the white of 4500 K, at 100 about 3200 K.
        let tint = [1.0, 1.0 - 0.28 * warm, 1.0 - 0.54 * warm];
        let bright = (1.0 - (1.0 - self.brightness) * level).max((floor / tint[2]).min(1.0));
        tint.map(|t| (t * bright).max(floor))
    }
}

/// A screen's colour table: what it shows for red, green and blue from dark to bright, each 0 to 1.
pub type Table = [Vec<f32>; 3];

/// A screen as the system has it; equal while it is the same one.
pub trait Screen: PartialEq {
    /// The lowest share of a colour the system lets through.
    const FLOOR: f64;
    fn read(&self) -> Option<Table>;
    fn write(&self, table: &Table) -> bool;
}

/// The table a screen had before the night: its calibration, or a straight line. One whose white is dimmed already was
/// left behind by a Livae that did not get to quit.
fn own(read: Option<Table>) -> Table {
    read.filter(|t| t.iter().filter_map(|c| c.last()).any(|v| *v > 0.99))
        .unwrap_or_else(|| std::array::from_fn(|_| (0..256).map(|i| i as f32 / 255.0).collect()))
}

fn near(a: &Table, b: &Table) -> bool {
    a.iter().zip(b).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.002))
}

/// A change of more than this glides, in steps of this size; in larger ones where a screen is slow to take a table.
const STEP: f64 = 0.02;
const STEP_MS: u32 = 16;
const GLIDE_MS: f64 = 800.0;
/// How long a new look is shown by day.
const PREVIEW_MS: i64 = 3000;

/// The night as it lies over the screens now.
pub struct Shade<S> {
    screens: Vec<(S, Table)>,
    level: f64,
    /// When a change that still glides took its last step.
    step_at: Option<DateTime<FixedOffset>>,
    /// The screens may be others now.
    stale: bool,
    /// A screen did not take its table.
    refused: bool,
    off_until: Option<DateTime<FixedOffset>>,
    preview_until: Option<DateTime<FixedOffset>>,
}

impl<S> Default for Shade<S> {
    fn default() -> Self {
        Self { screens: Vec::new(), level: 0.0, step_at: None, stale: false, refused: false, off_until: None, preview_until: None }
    }
}

impl<S: Screen> Shade<S> {
    /// Bring the screens to where the night is. The time in ms until this wants to be called again, None when the next
    /// housekeeping tick will do. `list` gives the screens there are; by day it is not even asked.
    pub fn check(&mut self, s: &NightShift, list: impl FnOnce() -> Vec<S>) -> Option<u32> {
        if !s.enabled && self.level == 0.0 {
            return None;
        }
        let now = now();
        self.tick(s.enabled, &Night::new(s, now), now, list)
    }

    /// Screens came or went, or the system may have put them back: `check` looks which there are.
    pub fn look_again(&mut self) {
        self.stale = true;
    }

    /// The settings changed: a new look shows for a moment, also by day, and so does turning it on.
    pub fn changed(&mut self, before: &NightShift, after: &NightShift) {
        let look = |s: &NightShift| (s.enabled, s.brightness, s.warmth);
        if look(before) != look(after) {
            self.off_until = self.off_until.filter(|_| before.enabled && after.enabled);
            self.preview(now());
        }
    }

    /// Off for tonight, or back on (the menu, the launcher's command).
    pub fn toggle_tonight(&mut self, s: &NightShift) {
        let now = now();
        self.toggle(&Night::new(s, now), now);
    }

    /// Off until the coming night is over.
    pub fn off_tonight(&self) -> bool {
        self.off(now())
    }

    /// One line for the menu and Settings.
    pub fn status_line(&self, s: &NightShift) -> String {
        let now = now();
        self.status(s.enabled, &Night::new(s, now), now)
    }

    fn tick(&mut self, on: bool, night: &Night, now: DateTime<FixedOffset>, list: impl FnOnce() -> Vec<S>) -> Option<u32> {
        let preview = self.preview_until.map(|t| (t - now).num_milliseconds()).filter(|ms| on && (1..=PREVIEW_MS).contains(ms));
        let target = if preview.is_some() {
            1.0
        } else if !on || self.off(now) {
            0.0
        } else {
            night.level(now)
        };
        if target == 0.0 && self.level == 0.0 {
            return None;
        }
        let way = target - self.level;
        let step = self.step_at.map_or(STEP, |t| ((now - t).num_milliseconds() as f64 / GLIDE_MS).max(STEP));
        self.level = if way.abs() <= step { target } else { self.level + step.copysign(way) };
        self.step_at = (self.level != target).then_some(now);
        if std::mem::take(&mut self.stale) || self.screens.is_empty() {
            let mut known = std::mem::take(&mut self.screens);
            for screen in list() {
                let own = known.iter().position(|(s, _)| *s == screen).map_or_else(|| own(screen.read()), |i| known.swap_remove(i).1);
                self.screens.push((screen, own));
            }
        }
        let light = night.light(self.level, S::FLOOR);
        self.refused = false;
        for (screen, own) in &self.screens {
            let want: Table = std::array::from_fn(|i| own[i].iter().map(|v| v * light[i] as f32).collect());
            if self.step_at.is_some() || self.level == 0.0 {
                screen.write(&want);
                continue;
            }
            // At rest it is written when the night moved on, or when a game, a driver or a new mode put the screen back.
            let took = |t: &Table| near(t, &want);
            if screen.read().as_ref().is_some_and(took) {
                continue;
            }
            // Windows may say yes and do nothing, so it is asked.
            let said = screen.write(&want);
            let shows = screen.read();
            self.refused |= shows.as_ref().map_or(!said, |t| !took(t));
            // One that cannot be read may be gone: look which there are next time.
            self.stale |= shows.is_none();
        }
        if self.level == 0.0 {
            self.screens.clear();
        }
        if self.step_at.is_some() { Some(STEP_MS) } else { preview.map(|ms| ms as u32) }
    }

    fn preview(&mut self, now: DateTime<FixedOffset>) {
        self.preview_until = Some(now + TimeDelta::milliseconds(PREVIEW_MS));
    }

    fn off(&self, now: DateTime<FixedOffset>) -> bool {
        self.off_until.is_some_and(|t| now < t)
    }

    fn toggle(&mut self, night: &Night, now: DateTime<FixedOffset>) {
        self.off_until = (!self.off(now)).then(|| night.over(now));
        self.preview_until = None;
    }

    /// Give every screen its own table back at once (Livae quits).
    pub fn restore(&mut self) {
        for (screen, own) in self.screens.drain(..) {
            screen.write(&own);
        }
        self.level = 0.0;
    }

    fn status(&self, on: bool, night: &Night, now: DateTime<FixedOffset>) -> String {
        if !on {
            return "Off".into();
        }
        if self.off(now) {
            return "Off for tonight".into();
        }
        if self.refused {
            return "This screen does not allow it".into();
        }
        let (start, end) = night.hours(now);
        let at = |m: f64| format!("{:02}:{:02}", m as u32 / 60 % 24, m as u32 % 60);
        let since = (now.num_seconds_from_midnight() as f64 / 60.0 - start).rem_euclid(DAY);
        if since < (end - start).rem_euclid(DAY) { format!("On until {}", at(end)) } else { format!("Starts at {}", at(start)) }
    }
}

fn now() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const BUCHAREST: (f64, f64) = (44.4, 26.1);

    fn at(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    fn night() -> Night {
        Night { place: BUCHAREST, ..Night::new(&NightShift::default(), at("2026-12-29T12:00:00+02:00")) }
    }

    #[test]
    fn the_sun_rises_and_sets_where_the_time_zone_is() {
        // The almanac's times, to within three minutes: the city is known to a tenth of a degree.
        for (day, zone, rises, sets) in [
            ("2026-12-29T12:00:00+02:00", "Europe/Bucharest", "7:51", "16:43"),
            ("2026-06-21T12:00:00+03:00", "Europe/Bucharest", "5:31", "21:03"),
            ("2026-12-29T12:00:00+11:00", "Australia/Sydney", "5:46", "20:09"),
            ("2026-06-21T12:00:00-07:00", "America/Los_Angeles", "5:42", "20:08"),
        ] {
            let now = at(day);
            let (rise, set) = sun(now, place(Some(zone), now));
            let near = |m: f64, text: &str| (m - clock(text).unwrap().num_seconds_from_midnight() as f64 / 60.0).abs() <= 3.0;
            assert!(near(rise, rises) && near(set, sets), "{zone} {day}: {rise} {set}");
        }
        // No sunrise in Tromsoe's winter, no sunset in its summer: still a day and a night.
        for (day, hours) in [("2026-12-21T12:00:00+01:00", 6.0), ("2026-06-21T12:00:00+02:00", 22.0)] {
            let (rise, set) = sun(at(day), (69.6, 18.9));
            assert!(((set - rise).rem_euclid(DAY) / 60.0 - hours).abs() < 0.01, "{day}: {rise} {set}");
        }
        assert_eq!(place(Some("Etc/UTC"), at("2026-06-21T12:00:00+02:00")), (45.0, 30.0));
        assert!(include_str!("zones.txt").lines().all(|l| place(l.split(' ').next(), at("2026-06-21T12:00:00+13:00")) != (45.0, 195.0)));
    }

    #[test]
    fn the_evening_falls_in_two_hours_and_the_morning_clears_in_one() {
        let n = night();
        for (time, want) in [("16:43:00", 0.0), ("17:43:30", 0.5), ("18:46:00", 1.0), ("23:59:59", 1.0), ("00:00:00", 1.0), ("07:50:00", 1.0), ("08:21:30", 0.5), ("08:53:00", 0.0), ("12:00:00", 0.0)] {
            let level = n.level(at(&format!("2026-12-29T{time}+02:00")));
            assert!((level - want).abs() < 0.03, "{time}: {level}");
        }
        // Never a step anybody sees: between two ticks a colour moves by one of 255 steps in the evening, two at most in
        // the morning.
        let mut last = n.light(0.0, 0.51);
        for tick in 0..2880 {
            let now = n.light(n.level(at("2026-12-29T12:00:00+02:00") + TimeDelta::seconds(30 * tick)), 0.51);
            assert!(now.iter().zip(last).all(|(a, b)| a - b < 2.0 / 255.0 && b - a < 1.0 / 255.0), "tick {tick}: {last:?} {now:?}");
            last = now;
        }
    }

    #[test]
    fn set_hours_take_the_suns_place() {
        let s = NightShift { from: "22:00".into(), to: "06:30".into(), ..Default::default() };
        let n = Night::new(&s, at("2026-06-21T12:00:00+03:00"));
        let l = |t: &str| n.level(at(&format!("2026-06-21T{t}:00+03:00")));
        assert_eq!([l("21:59"), l("23:00"), l("00:00"), l("06:30"), l("07:30")], [0.0, 0.5, 1.0, 1.0, 0.0]);
        // A night too short to fall all the way clears from where it got to.
        let n = Night::new(&NightShift { from: "22:00".into(), to: "23:00".into(), ..s }, at("2026-06-21T12:00:00+03:00"));
        assert_eq!([n.level(at("2026-06-21T23:00:00+03:00")), n.level(at("2026-06-21T23:30:00+03:00"))], [0.5, 0.0]);
    }

    #[test]
    fn the_warmth_counts_before_the_dark() {
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
        let n = night();
        assert_eq!(n.light(0.0, 0.51), [1.0; 3]);
        assert!(near(n.light(1.0, 0.51), [0.7, 0.602, 0.511]), "{:?}", n.light(1.0, 0.51));
        // Where no colour goes under the floor, a warmer screen gets brighter and stays as warm.
        let warm = Night { warmth: 0.8, ..n };
        let (free, held) = (warm.light(1.0, 0.0), warm.light(1.0, 0.51));
        assert!(held[2] >= 0.51 && held[0] > free[0] && (held[2] / held[0] - free[2] / free[0]).abs() < 1e-9, "{free:?} {held:?}");
    }

    /// A screen of paper: its table, how often it was read and written, and whether it only says it takes one.
    #[derive(Clone)]
    struct Paper(u32, Rc<RefCell<(Table, u32, u32, bool)>>);

    impl PartialEq for Paper {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Screen for Paper {
        const FLOOR: f64 = 0.51;
        fn read(&self) -> Option<Table> {
            self.1.borrow_mut().1 += 1;
            Some(self.1.borrow().0.clone())
        }
        fn write(&self, table: &Table) -> bool {
            let mut s = self.1.borrow_mut();
            if !s.3 {
                s.0 = table.clone();
            }
            s.2 += 1;
            true
        }
    }

    impl Paper {
        fn new(id: u32, white: f32) -> Self {
            Paper(id, Rc::new(RefCell::new((std::array::from_fn(|_| (0..256).map(|i| (i as f32 / 255.0).powi(2) * white).collect()), 0, 0, false))))
        }
        fn white(&self) -> [f32; 3] {
            self.1.borrow().0.each_ref().map(|c| (c[255] * 1000.0).round() / 1000.0)
        }
        fn used(&self) -> (u32, u32) {
            (self.1.borrow().1, self.1.borrow().2)
        }
    }

    /// Tick until it rests; how many steps that took.
    fn settle(shade: &mut Shade<Paper>, now: DateTime<FixedOffset>, screens: &[Paper]) -> usize {
        (1..).find(|_| shade.tick(true, &night(), now, || screens.to_vec()).is_none()).unwrap()
    }

    const FULL: [f32; 3] = [0.7, 0.602, 0.511];

    #[test]
    fn by_day_no_screen_is_touched_and_at_night_only_when_it_must_be() {
        let screen = Paper::new(1, 1.0);
        let all = [screen.clone()];
        let before = screen.1.borrow().0.clone();
        let mut shade = Shade::default();
        settle(&mut shade, at("2026-12-29T12:00:00+02:00"), &all);
        assert_eq!(screen.used(), (0, 0));
        // Livae starts in the night: it glides there, then only looks.
        assert_eq!(settle(&mut shade, at("2026-12-29T23:00:00+02:00"), &all), 50);
        assert_eq!(screen.white(), FULL);
        let (_, writes) = screen.used();
        settle(&mut shade, at("2026-12-29T23:00:30+02:00"), &all);
        assert_eq!(screen.used().1, writes);
        // A game put the screen back: the next look lays the night over it again, at once.
        screen.1.borrow_mut().0 = before.clone();
        assert_eq!(settle(&mut shade, at("2026-12-29T23:01:00+02:00"), &all), 1);
        assert_eq!((screen.white(), screen.used().1), (FULL, writes + 1));
        // At rest that look is one read.
        let (reads, _) = screen.used();
        settle(&mut shade, at("2026-12-29T23:01:30+02:00"), &all);
        assert_eq!((screen.used().0, shade.refused), (reads + 1, false));
        // In the morning it has its own table back, curve and all.
        settle(&mut shade, at("2026-12-30T10:00:00+02:00"), &all);
        assert_eq!(screen.1.borrow().0, before);
    }

    #[test]
    fn a_slow_or_stubborn_screen_holds_nothing_up() {
        // 200 ms a table: the glide takes the same time in fewer steps.
        let (screen, mut now) = (Paper::new(1, 1.0), at("2026-12-29T23:00:00+02:00"));
        let mut shade = Shade::default();
        let steps = (1..)
            .find(|_| {
                now += TimeDelta::milliseconds(200);
                shade.tick(true, &night(), now, || vec![screen.clone()]).is_none()
            })
            .unwrap();
        assert_eq!((steps, screen.white()), (5, FULL));
        // One that says yes and does nothing: the menu says so.
        screen.1.borrow_mut().3 = true;
        shade.preview(now);
        let bright = Night { brightness: 0.9, ..night() };
        while shade.tick(true, &bright, now, || vec![screen.clone()]) == Some(STEP_MS) {}
        assert_eq!(shade.status(true, &bright, now), "This screen does not allow it");
    }

    #[test]
    fn screens_come_and_go_and_keep_their_own_colours() {
        let (one, two, left) = (Paper::new(1, 1.0), Paper::new(2, 1.0), Paper::new(3, 0.7));
        let own = two.1.borrow().0.clone();
        let mut shade = Shade::default();
        settle(&mut shade, at("2026-12-29T23:00:00+02:00"), std::slice::from_ref(&one));
        // One that a killed Livae left dimmed does not get darker still.
        shade.look_again();
        settle(&mut shade, at("2026-12-29T23:00:30+02:00"), &[two.clone(), one.clone(), left.clone()]);
        assert_eq!([one.white(), two.white(), left.white()], [FULL; 3]);
        shade.restore();
        assert_eq!((two.1.borrow().0.clone(), one.white(), left.white()), (own, [1.0; 3], [1.0; 3]));
    }

    #[test]
    fn off_for_tonight_ends_with_the_night_and_a_preview_after_three_seconds() {
        let screen = Paper::new(1, 1.0);
        let all = [screen.clone()];
        let (mut shade, n) = (Shade::default(), night());
        let evening = at("2026-12-29T23:00:00+02:00");
        assert_eq!(shade.status(true, &n, at("2026-12-29T12:00:00+02:00")), "Starts at 16:43");
        assert_eq!(shade.status(true, &n, evening), "On until 07:51");
        settle(&mut shade, evening, &all);
        shade.toggle(&n, evening);
        settle(&mut shade, evening, &all);
        assert_eq!((screen.white(), shade.status(true, &n, evening)), ([1.0; 3], "Off for tonight".into()));
        assert!(shade.off(at("2026-12-30T08:30:00+02:00")) && !shade.off(at("2026-12-30T08:55:00+02:00")));
        shade.toggle(&n, evening);
        settle(&mut shade, evening, &all);
        assert_eq!(screen.white(), FULL);
        // By day the look shows for three seconds, then the screen is itself again.
        let noon = at("2026-12-30T12:00:00+02:00");
        settle(&mut shade, noon, &all);
        shade.preview(noon);
        while shade.tick(true, &n, noon, || all.to_vec()) == Some(STEP_MS) {}
        assert_eq!((screen.white(), shade.tick(true, &n, noon, || all.to_vec())), (FULL, Some(3000)));
        settle(&mut shade, noon + TimeDelta::seconds(3), &all);
        assert_eq!((screen.white(), shade.status(false, &n, noon)), ([1.0; 3], "Off".into()));
    }
}
