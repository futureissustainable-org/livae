//! The year board, the same on both systems: every day of a year in weeks from Monday, by its rating (Mood) or by the
//! habits done (Streak). Pointing at a day or at the legend lights every day of the same group and counts them. Each
//! system draws it in its own sizes.

use std::collections::BTreeMap;
use std::path::Path;

use crate::journal::{self, DaySummary, Datelike, NaiveDate, DAY_COLORS, DAY_LABELS};
use crate::settings::Habit;

pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// The rows, from Monday.
pub const WEEKDAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
/// Columns that hold any year.
pub const WEEKS: usize = 54;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Mood,
    Streak,
}

/// What a day belongs to in the current tab: its rating, or how many habits it has done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Rating(usize),
    NoEntry,
    Habits(usize),
}

#[derive(Clone, Debug, Default)]
pub struct Year {
    pub year: i32,
    pub today: NaiveDate,
    pub habits: Vec<Habit>,
    pub days: BTreeMap<NaiveDate, DaySummary>,
    /// Each habit's current streak, by key.
    pub streaks: Vec<(String, u32)>,
    pub tab: Tab,
    /// The day under the pointer.
    pub hover: Option<NaiveDate>,
    /// The legend item under the pointer, when it is on the legend instead of a day.
    pub legend: Option<Group>,
}

impl Year {
    /// Read `year` and the streaks from the journal file. What is under the pointer stays: a new year or a new opening
    /// clears it.
    pub fn load(&mut self, path: &Path, habits: Vec<Habit>, year: i32) {
        self.year = year;
        self.today = journal::day(journal::now());
        self.days = journal::year(path, year).into_iter().map(|d| (d.date, d)).collect();
        self.streaks = journal::streaks(path, &habits.iter().map(|h| &h.key).collect::<Vec<_>>(), self.today);
        self.habits = habits;
    }

    /// The year `by` years on, never past this one; None when that is the one shown.
    pub fn stepped(&self, by: i32) -> Option<i32> {
        let year = self.year.saturating_add(by).min(self.today.year());
        (year != self.year && NaiveDate::from_ymd_opt(year, 1, 1).is_some()).then_some(year)
    }

    /// Every day of the year, in order.
    pub fn dates(&self) -> impl Iterator<Item = NaiveDate> + use<> {
        let year = self.year;
        jan1(year).iter_days().take_while(move |d| d.year() == year)
    }

    /// The day in column `week` and row `weekday` (0 is Monday), when the year has one there.
    pub fn date(&self, week: usize, weekday: usize) -> Option<NaiveDate> {
        let n = (week * 7 + weekday).checked_sub(lead(self.year))?;
        NaiveDate::from_yo_opt(self.year, u32::try_from(n).ok()? + 1)
    }

    /// The day's rating, when it has one there is a colour for.
    pub fn rating(day: &DaySummary) -> Option<usize> {
        day.rating.filter(|r| *r < DAY_COLORS.len())
    }

    /// Habits done and habits answered that day. Only habits in the settings that the day answered count, so a habit
    /// added later never changes older days.
    pub fn habits_done(&self, day: &DaySummary) -> (usize, usize) {
        let answers = self.habits.iter().filter_map(|h| day.habits.iter().find(|(k, _)| *k == h.key));
        answers.fold((0, 0), |(done, total), (_, yes)| (done + usize::from(*yes), total + 1))
    }

    /// The day's group in the current tab; days still to come have none.
    pub fn group(&self, d: NaiveDate) -> Option<Group> {
        if d > self.today {
            return None;
        }
        let Some(day) = self.days.get(&d) else { return Some(Group::NoEntry) };
        Some(match self.tab {
            Tab::Mood => Self::rating(day).map_or(Group::NoEntry, Group::Rating),
            Tab::Streak => Group::Habits(self.habits_done(day).0),
        })
    }

    /// What is lit: the legend item under the pointer, else the group of the day under it.
    pub fn focus(&self) -> Option<Group> {
        self.legend.or_else(|| self.hover.and_then(|d| self.group(d)))
    }

    /// Days of the year so far in group `g`.
    pub fn count(&self, g: Group) -> u32 {
        self.dates().take_while(|d| *d <= self.today).filter(|d| self.group(*d) == Some(g)).count() as u32
    }

    /// Consecutive days up to and including `d` on which habit `key` was done, within the year shown.
    pub fn streak_at(&self, key: &str, d: NaiveDate) -> u32 {
        std::iter::successors(Some(d), NaiveDate::pred_opt).take_while(|d| self.days.get(d).is_some_and(|day| done(day, key))).count() as u32
    }

    /// The current tab's groups in the legend's order, with their names; "No entry" comes last.
    pub fn groups(&self) -> Vec<(Group, String)> {
        let n = self.habits.len();
        let mut out: Vec<(Group, String)> = match self.tab {
            Tab::Mood => DAY_LABELS.iter().enumerate().map(|(i, l)| (Group::Rating(i), l.to_string())).collect(),
            Tab::Streak => (0..=n).map(|d| (Group::Habits(d), habits_label(d, n))).collect(),
        };
        out.push((Group::NoEntry, "No entry".into()));
        out
    }
}

fn habits_label(done: usize, of: usize) -> String {
    match (done, of) {
        (0, _) => "None".into(),
        (1, 1) => "Done".into(),
        (2, 2) => "Both habits".into(),
        (d, n) if d == n => "All habits".into(),
        (1, _) => "1 habit".into(),
        (d, _) => format!("{d} habits"),
    }
}

/// White for `done` of `total` habits: a 35% base for one, rising to full white for all. None when none is done: each
/// system has its own dim square for that.
pub fn alpha(done: usize, total: usize) -> Option<f64> {
    const BASE: f64 = 0.35;
    match (done, total) {
        (0, _) | (_, 0) => None,
        (_, 1) => Some(1.0),
        (d, t) => Some(BASE + (1.0 - BASE) * (d.min(t) - 1) as f64 / (t - 1) as f64),
    }
}

/// Habit `key` was done that day.
pub fn done(day: &DaySummary, key: &str) -> bool {
    day.habits.iter().any(|(k, yes)| k == key && *yes)
}

/// The day's column (its week) and row (0 is Monday) on the board.
pub fn cell(d: NaiveDate) -> (usize, usize) {
    let n = d.ordinal0() as usize + lead(d.year());
    (n / 7, n % 7)
}

fn jan1(year: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or_default()
}

/// Days before the year's first in its first week.
fn lead(year: i32) -> usize {
    jan1(year).weekday().num_days_from_monday() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn habit(key: &str) -> Habit {
        Habit { key: key.into(), label: key.into() }
    }

    /// 2024 up to 1 March, with two days written and a habit added after them.
    fn leap_year() -> (Year, impl Fn(u32, u32) -> NaiveDate) {
        let d = |m, d| NaiveDate::from_ymd_opt(2024, m, d).unwrap();
        let mut y = Year { year: 2024, today: d(3, 1), habits: vec![habit("Read"), habit("Added later")], ..Default::default() };
        for date in [d(2, 28), d(2, 29)] {
            y.days.insert(date, DaySummary { date, rating: Some(4), habits: vec![("Read".into(), true)], note: "Leap year".into() });
        }
        (y, d)
    }

    #[test]
    fn days_are_grouped_and_counted_without_the_future_and_new_habits() {
        let (mut y, d) = leap_year();
        assert_eq!((y.count(Group::Rating(4)), y.count(Group::NoEntry)), (2, 59));
        assert_eq!(y.group(d(3, 2)), None);
        assert_eq!((y.streak_at("Read", d(2, 29)), y.streak_at("Read", d(3, 1))), (2, 0));
        // The legend item under the pointer wins over the day.
        y.hover = Some(d(2, 28));
        assert_eq!(y.focus(), Some(Group::Rating(4)));
        y.legend = Some(Group::NoEntry);
        assert_eq!(y.focus(), Some(Group::NoEntry));
        y.tab = Tab::Streak;
        assert_eq!(y.habits_done(&y.days[&d(2, 29)]), (1, 1));
        assert_eq!((y.count(Group::Habits(1)), y.count(Group::Habits(0))), (2, 0));
        // A rating from a newer build has no colour here: the day counts as one without.
        y.tab = Tab::Mood;
        y.days.get_mut(&d(2, 28)).unwrap().rating = Some(9);
        assert_eq!(y.group(d(2, 28)), Some(Group::NoEntry));
    }

    #[test]
    fn every_day_has_its_own_place_on_the_board() {
        for year in [2018, 2024, 2026, 2028] {
            let y = Year { year, ..Default::default() };
            for date in y.dates() {
                let (week, weekday) = cell(date);
                assert!(week < WEEKS && weekday < 7);
                assert_eq!(y.date(week, weekday), Some(date));
            }
        }
        // 2026 starts on a Thursday: nothing before it, nothing after the last day.
        let y = Year { year: 2026, ..Default::default() };
        assert_eq!((y.date(0, 2), y.date(0, 3)), (None, NaiveDate::from_ymd_opt(2026, 1, 1)));
        assert_eq!((y.dates().count(), y.date(53, 6)), (365, None));
    }

    #[test]
    fn years_step_back_and_never_past_this_one() {
        let (mut y, _) = leap_year();
        assert_eq!((y.stepped(-1), y.stepped(1)), (Some(2023), None));
        y.year = 2020;
        assert_eq!((y.stepped(1), y.stepped(9)), (Some(2021), Some(2024)));
    }

    #[test]
    fn the_legend_names_each_group_and_white_grows_with_the_habits_done() {
        let names = |n: usize, tab| {
            let y = Year { habits: vec![habit("a"); n], tab, ..Default::default() };
            y.groups().into_iter().map(|(_, l)| l).collect::<Vec<_>>()
        };
        assert_eq!(names(0, Tab::Mood), ["Bad", "Ok", "Decent", "Great", "Perfect", "No entry"]);
        assert_eq!(names(1, Tab::Streak), ["None", "Done", "No entry"]);
        assert_eq!(names(2, Tab::Streak), ["None", "1 habit", "Both habits", "No entry"]);
        assert_eq!(names(3, Tab::Streak), ["None", "1 habit", "2 habits", "All habits", "No entry"]);
        assert_eq!((alpha(0, 2), alpha(1, 1), alpha(1, 2), alpha(2, 2), alpha(0, 0)), (None, Some(1.0), Some(0.35), Some(1.0), None));
        assert!(alpha(1, 3) < alpha(2, 3));
    }
}
