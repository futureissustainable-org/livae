//! The evening note, written exactly as Vesper writes it (Vesper/Sources/LogWriter.swift, 13.09.2026),
//! so a journal Vesper started stays one continuous file.
//!
//! Format: a `# ` title line (Vesper's files say `# Daily Learnings`), then entries newest first:
//! ```text
//! ## 2026-10-31 - 20:05   (snoozed 2×)
//! Day: 🟢 Great
//! <note, at least 90 characters>
//! Exercise: Yes
//! Metacognitive distancing: No
//! ```
//! Saving again on the same day keeps that day's header line (time and snooze tag) and swaps the body.

pub use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use chrono::{TimeDelta, Timelike};
use std::collections::BTreeMap;
use std::{fs, io, path::Path};

pub const DAY_LABELS: [&str; 5] = ["Bad", "Ok", "Decent", "Great", "Perfect"];
pub const DAY_EMOJIS: [&str; 5] = ["🔴", "🟠", "🟡", "🟢", "🔵"];
/// Vesper's day colours, sRGB.
pub const DAY_COLORS: [(u8, u8, u8); 5] = [(255, 107, 99), (255, 173, 82), (245, 213, 74), (85, 206, 117), (105, 202, 250)];

/// The title line of a new journal file. An existing file keeps its own title (Vesper wrote "# Daily Learnings").
const HEADER: &str = "# Journal";

/// The file's title line (or the default for a new file) and everything after it. Tolerates CRLF files.
fn split_header(content: &str) -> (&str, &str) {
    match content.split_once('\n') {
        Some((first, rest)) if first.starts_with("# ") => (first.trim_end_matches('\r'), rest),
        None if content.starts_with("# ") => (content.trim_end(), ""),
        _ => (HEADER, content),
    }
}

/// Vesper's exercise line: its older entries hold free text there instead of Yes or No.
const EXERCISE: &str = "Exercise";

/// The answer to `key` in a list of check-ins.
fn answer_to(answers: &[(String, Option<bool>)], key: &str) -> Option<bool> {
    answers.iter().find(|(k, _)| k == key).and_then(|(_, v)| *v)
}

/// Answer `key` in place, or add it after the others.
fn put(answers: &mut Vec<(String, Option<bool>)>, key: &str, answer: Option<bool>) {
    match answers.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = answer,
        None => answers.push((key.to_string(), answer)),
    }
}

/// One day's answers. `None` means not answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// 0 = Bad ... 4 = Perfect.
    pub day: Option<usize>,
    /// Yes/No check-ins in file order, by their line name ("Exercise: Yes"). Lines of habits no longer in
    /// Settings stay here, so editing a day never drops them.
    pub habits: Vec<(String, Option<bool>)>,
    /// Free-text exercise notes from before the Yes/No check-in; kept when editing.
    pub legacy_exercise: String,
    pub note: String,
}

impl Entry {
    pub fn habit(&self, key: &str) -> Option<bool> {
        answer_to(&self.habits, key)
    }

    /// Answer `key` in place, or add it after the others.
    pub fn set_habit(&mut self, key: &str, answer: Option<bool>) {
        put(&mut self.habits, key, answer);
    }

    /// Saving needs the day and an answer for every habit in `keys`. The note may be as short as it likes, or empty
    /// (Mateus, 25.12.2026; Vesper asked for 90 characters).
    pub fn is_complete<K: AsRef<str>>(&self, keys: &[K]) -> bool {
        self.day.is_some_and(|d| d < DAY_LABELS.len()) && keys.iter().all(|k| self.habit(k.as_ref()).is_some())
    }

    fn body(&self) -> String {
        let day = match self.day {
            Some(d) if d < DAY_LABELS.len() => format!("{} {}", DAY_EMOJIS[d], DAY_LABELS[d]),
            _ => "—".to_string(),
        };
        // A note line the file would read as its own gets a backslash, so it stays in its note.
        let lines: Vec<&str> = self.note.trim().split('\n').collect();
        let note: Vec<String> = lines.iter().enumerate().map(|(i, l)| if is_ours(l, i + 1 == lines.len()) { format!("\\{l}") } else { l.to_string() }).collect();
        let mut lines = vec![format!("Day: {day}")];
        lines.extend(Some(note.join("\n")).filter(|n| !n.is_empty()));
        let legacy = (!self.legacy_exercise.is_empty()).then(|| format!("Exercise notes: {}", self.legacy_exercise));
        for (key, answer) in &self.habits {
            let answer = match answer {
                Some(true) => "Yes",
                Some(false) => "No",
                None => "Unanswered",
            };
            lines.push(format!("{key}: {answer}"));
            if key == EXERCISE {
                lines.extend(legacy.clone());
            }
        }
        if !self.habits.iter().any(|(k, _)| k == EXERCISE) {
            lines.extend(legacy);
        }
        lines.join("\n")
    }
}

/// Line names the file already uses for something else.
const RESERVED: [&str; 2] = ["Day", "Exercise notes"];

/// A habit name the file can hold as a line ("Name: Yes"), not taken by another habit. A backslash in front would make
/// the line part of the note (`is_ours`).
pub fn habit_name(text: &str, taken: &[&str]) -> Option<String> {
    let t = text.trim();
    let clash = |s: &str| s.eq_ignore_ascii_case(t);
    let ok = !t.is_empty() && !t.contains(':') && !t.contains('\n') && !t.starts_with('\\') && !RESERVED.iter().any(|r| clash(r)) && !taken.iter().any(|s| clash(s));
    ok.then(|| t.to_string())
}

/// The name typed for a new habit (`renaming` None) or for habit `renaming`, when the file can hold it and no other
/// habit has it. A new name must also differ from every habit's line name.
pub fn habit_name_for(text: &str, habits: &[crate::settings::Habit], renaming: Option<usize>) -> Option<String> {
    let taken: Vec<&str> = match renaming {
        None => habits.iter().flat_map(|h| [h.label.as_str(), h.key.as_str()]).collect(),
        Some(i) => habits.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, h)| h.label.as_str()).collect(),
    };
    habit_name(text, &taken)
}

/// What the prompt holds before Save, the same on both systems: the entry read back, the rating, the answers for
/// the habits in the settings, and the day typed answers belong to (a snooze keeps them, a new day clears them).
#[derive(Clone, Debug, Default)]
pub struct Draft {
    /// The entry being edited as read from the file (or empty for a new day): its lines for habits no longer in
    /// the settings are written back unchanged.
    pub base: Entry,
    pub day: Option<usize>,
    /// Answers by habit key.
    pub answers: Vec<(String, Option<bool>)>,
    /// The day the form was opened for. Save writes this one, whatever the clock says by then: a note finished at
    /// 04:05 is still the evening's.
    pub date: NaiveDate,
    kept_for: Option<NaiveDate>,
}

impl Draft {
    /// Fill the form: `saved` (today's entry, when editing it), else the kept draft for `today` with the answers to
    /// the habits there are now, else empty. Returns the text the note must show, or None when the note keeps what it
    /// has.
    pub fn prepare<K: AsRef<str>>(&mut self, saved: Option<Entry>, today: NaiveDate, keys: &[K]) -> Option<String> {
        self.date = today;
        if let Some(e) = saved {
            self.answers = keys.iter().map(|k| (k.as_ref().to_string(), e.habit(k.as_ref()))).collect();
            self.day = e.day;
            self.kept_for = None;
            let note = e.note.clone();
            self.base = e;
            return Some(note);
        }
        if self.kept_for != Some(today) {
            *self = Draft { answers: keys.iter().map(|k| (k.as_ref().to_string(), None)).collect(), date: today, kept_for: Some(today), ..Draft::default() };
            return Some(String::new());
        }
        self.answers = keys.iter().map(|k| (k.as_ref().to_string(), self.answer(k.as_ref()))).collect();
        None
    }

    pub fn answer(&self, key: &str) -> Option<bool> {
        answer_to(&self.answers, key)
    }

    /// A press on a habit: unanswered → Yes → No → Yes.
    pub fn toggle(&mut self, key: &str) {
        let next = toggled(self.answer(key));
        put(&mut self.answers, key, next);
    }

    /// A press on the habit's Yes or No.
    pub fn set(&mut self, key: &str, value: bool) {
        put(&mut self.answers, key, Some(value));
    }

    /// A habit removed from the settings: its answer goes, unless the entry being edited already holds it.
    pub fn remove_habit(&mut self, key: &str) {
        if self.base.habits.iter().all(|(k, _)| k != key) {
            self.answers.retain(|(k, _)| k != key);
        }
    }

    /// Saved: the next prompt starts empty.
    pub fn forget(&mut self) {
        self.kept_for = None;
    }

    /// The entry Save writes, with `note`.
    pub fn entry(&self, note: String) -> Entry {
        let mut e = self.base.clone();
        e.day = self.day;
        e.note = note;
        for (k, v) in &self.answers {
            e.set_habit(k, *v);
        }
        e
    }
}

/// A press on a habit: unanswered → Yes → No → Yes.
pub fn toggled(answer: Option<bool>) -> Option<bool> {
    Some(answer != Some(true))
}

/// Whether a day has an entry, read again only when the file or the day changed.
#[derive(Debug, Default)]
pub struct DoneCache(Option<(std::path::PathBuf, NaiveDate, Option<std::time::SystemTime>, bool)>);

impl DoneCache {
    pub fn get(&mut self, path: &Path, day: NaiveDate) -> bool {
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Some((p, d, m, hit)) = &self.0 && p == path && *d == day && *m == modified {
            return *hit;
        }
        // A file that does not open just now (held by another program, no permission yet) is asked again, not
        // remembered as a day without an entry: its change time stays the same.
        let Ok(hit) = has_entry(path, day) else { return false };
        self.0 = Some((path.to_path_buf(), day, modified, hit));
        hit
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }
}

/// Swift's `.newlines` set, used for its `trimmingCharacters(in: .newlines)`.
fn is_newline(c: char) -> bool {
    matches!(c, '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// The file's text with Unix line ends and no byte-order mark: a file saved with Windows line ends (CRLF), or by older
/// Notepad, reads the same, and is written back without them.
fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s.trim_start_matches('\u{feff}').replace("\r\n", "\n")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The body lines of the entry for `date`, or None when that day has no entry.
fn body_lines(content: &str, date: NaiveDate) -> Option<Vec<&str>> {
    let lines: Vec<&str> = content.split('\n').collect();
    let i = lines.iter().position(|l| entry_date(l) == Some(date))?;
    Some(lines[i + 1..].iter().take_while(|l| entry_date(l).is_none()).copied().collect())
}

/// The day a line starts an entry for: "## 2026-10-31 - 20:05". Any other "## " line (a heading typed in a note)
/// belongs to the entry it is in.
fn entry_date(line: &str) -> Option<NaiveDate> {
    let rest = line.strip_prefix("## ")?;
    let date = rest.get(..10)?;
    if rest.as_bytes().get(10).is_some_and(|b| !b.is_ascii_whitespace()) {
        return None;
    }
    let mut ymd = date.split('-').map(|p| p.parse::<u32>().ok());
    match (ymd.next().flatten(), ymd.next().flatten(), ymd.next().flatten()) {
        (Some(y), Some(m), Some(d)) => NaiveDate::from_ymd_opt(y as i32, m, d),
        _ => None,
    }
}

/// A note line the file would take for its own: a day's header, or, on the note's `last` line, a check-in ("Worth it:
/// Yes") that would join the habits under it. Such a line is written with a backslash in front, and so is one that was
/// typed with backslashes of its own: reading takes one away.
fn is_ours(line: &str, last: bool) -> bool {
    let line = line.trim_start_matches('\\');
    let check_in = || line.starts_with("Exercise notes: ") || line.split_once(": ").is_some_and(|(k, v)| k == EXERCISE || answer(v).is_some());
    entry_date(line).is_some() || (last && check_in())
}

/// Every dated entry, newest first as in the file.
fn entries(content: &str) -> Vec<(NaiveDate, Vec<&str>)> {
    let mut out: Vec<(NaiveDate, Vec<&str>)> = Vec::new();
    for line in content.split('\n') {
        if let Some(date) = entry_date(line) {
            out.push((date, Vec::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push(line);
        }
    }
    out
}

/// "Yes", "No", "Unanswered" (and Vesper's old "—") as an answer; anything else is not a check-in line.
fn answer(value: &str) -> Option<Option<bool>> {
    match value.trim_matches(|c: char| c == ' ' || c == '\t') {
        "Yes" => Some(Some(true)),
        "No" => Some(Some(false)),
        "Unanswered" | "—" => Some(None),
        _ => None,
    }
}

/// A body as written: "Day:" first, then the note, then the trailing block of "Key: Yes|No" lines. Vesper's
/// older entries hold free text in "Exercise:" or an "Exercise notes:" line; both stay as `legacy_exercise`.
fn parse_body(body: &[&str]) -> Entry {
    let mut lines = body.to_vec();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let mut e = Entry::default();
    let start = match lines.first().and_then(|l| l.strip_prefix("Day: ")) {
        Some(v) => {
            e.day = DAY_LABELS.iter().position(|l| v.contains(l));
            1
        }
        None => 0,
    };
    let mut end = lines.len();
    while end > start {
        let line = lines[end - 1];
        if line.starts_with('\\') {
            break; // the note's last line, kept from the check-ins
        } else if let Some(v) = line.strip_prefix("Exercise notes: ") {
            e.legacy_exercise = v.to_string();
        } else if let Some((key, value)) = line.split_once(": ") {
            match answer(value) {
                Some(a) => e.habits.push((key.to_string(), a)),
                None if key == EXERCISE => {
                    e.legacy_exercise = value.trim_matches(|c: char| c == ' ' || c == '\t').to_string();
                    e.habits.push((key.to_string(), None));
                }
                None => break,
            }
        } else {
            break;
        }
        end -= 1;
    }
    e.habits.reverse();
    let note: Vec<&str> = (start..end).map(|i| lines[i].strip_prefix('\\').filter(|rest| is_ours(rest, i + 1 == end)).unwrap_or(lines[i])).collect();
    e.note = note.join("\n").trim().to_string();
    e
}

/// True when the journal already holds an entry for `date` (this is what "done today" means).
pub fn has_entry(path: &Path, date: NaiveDate) -> io::Result<bool> {
    Ok(body_lines(&read(path)?, date).is_some())
}

/// Parse the entry for `date` back into its parts, so the editor can prefill it.
pub fn parse(path: &Path, date: NaiveDate) -> io::Result<Option<Entry>> {
    Ok(body_lines(&read(path)?, date).map(|b| parse_body(&b)))
}

/// Every day's entry by date; a date written twice keeps the upper (newer) one.
fn by_date(path: &Path) -> BTreeMap<NaiveDate, Entry> {
    let content = read(path).unwrap_or_default();
    let mut out = BTreeMap::new();
    for (date, body) in entries(&content) {
        out.entry(date).or_insert_with(|| parse_body(&body));
    }
    out
}

/// Consecutive days answered Yes, ending the day before `today`.
fn run_before(all: &BTreeMap<NaiveDate, Entry>, key: &str, today: NaiveDate) -> u32 {
    let mut n = 0;
    let mut day = today.pred_opt();
    while let Some(d) = day.filter(|d| all.get(d).and_then(|e| e.habit(key)) == Some(true)) {
        n += 1;
        day = d.pred_opt();
    }
    n
}

/// Each habit's current streak: through today when today is Yes; still alive up to yesterday while today is
/// unanswered; 0 once today is No. Unreadable files count as no history.
pub fn streaks<K: AsRef<str>>(path: &Path, habits: &[K], today: NaiveDate) -> Vec<(String, u32)> {
    let all = by_date(path);
    habits
        .iter()
        .map(|k| {
            let k = k.as_ref();
            let n = match all.get(&today).and_then(|e| e.habit(k)) {
                Some(true) => run_before(&all, k, today) + 1,
                Some(false) => 0,
                None => run_before(&all, k, today),
            };
            (k.to_string(), n)
        })
        .collect()
}

/// One day for the year view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySummary {
    pub date: NaiveDate,
    pub rating: Option<usize>,
    /// Answered check-ins only, in file order.
    pub habits: Vec<(String, bool)>,
    pub note: String,
}

/// Every day of `year` that has an entry, oldest first.
pub fn year(path: &Path, year: i32) -> Vec<DaySummary> {
    by_date(path)
        .into_iter()
        .filter(|(d, _)| d.year() == year)
        .map(|(date, e)| DaySummary {
            date,
            rating: e.day,
            habits: e.habits.iter().filter_map(|(k, v)| v.map(|v| (k.clone(), v))).collect(),
            note: e.note,
        })
        .collect()
}

/// Create the entry for `date` (prepended, newest on top), with `now`'s time in its header, or replace its body if it
/// exists. On replace the original header line (time and snooze tag) is kept. Writes atomically.
pub fn save(path: &Path, entry: &Entry, snoozes: u32, date: NaiveDate, now: NaiveDateTime) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let body = entry.body();
    let content = read(path)?;
    let (header, rest) = split_header(&content);
    let lines: Vec<&str> = rest.split('\n').collect();
    let out = if let Some(i) = lines.iter().position(|l| entry_date(l) == Some(date)) {
        let end = lines[i + 1..].iter().position(|l| entry_date(l).is_some()).map_or(lines.len(), |j| i + 1 + j);
        let mut out: Vec<&str> = lines[..=i].to_vec();
        out.extend(body.split('\n'));
        if end < lines.len() {
            out.push("");
            out.extend(&lines[end..]);
        }
        format!("{header}\n\n{}\n", out.join("\n").trim_matches(is_newline))
    } else {
        let tag = if snoozes > 0 { format!("   (snoozed {snoozes}×)") } else { String::new() };
        let block = format!("## {} - {}{tag}\n{body}\n", date.format("%Y-%m-%d"), now.format("%H:%M"));
        let existing = rest.trim_matches(is_newline);
        if existing.is_empty() { format!("{header}\n\n{block}") } else { format!("{header}\n\n{block}\n{existing}\n") }
    };
    crate::write_atomic(path, out.as_bytes())
}

/// Local wall-clock time.
pub fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// A journal day ends at 04:00, not at midnight: a note written at 00:40 belongs to the evening before, and that
/// evening's prompt stays due until then (Mateus, 11.11.2026).
pub const DAY_ENDS_HOUR: u32 = 4;

/// The journal day `now` belongs to.
pub fn day(now: NaiveDateTime) -> NaiveDate {
    (now - TimeDelta::hours(DAY_ENDS_HOUR.into())).date()
}

/// "Saturday, 31.10.2026".
pub fn date_label(date: NaiveDate) -> String {
    date.format("%A, %d.%m.%Y").to_string()
}

/// When the evening prompt asks, and how long a snooze and a nag last (Vesper/Sources/PromptController.swift).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub at: NaiveTime,
    pub snooze: TimeDelta,
    pub nag: TimeDelta,
}

/// How an open prompt may be dismissed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Past the hour and not done: comes back to the front until saved; dismissing snoozes.
    Due,
    /// Opened before the hour: dismissing closes it until the hour.
    Early,
    /// Today is done: today's entry, prefilled; dismissing cancels.
    Edit,
}

impl Mode {
    /// The dismiss button's words: "Snooze 15 min", "Close", "Cancel".
    pub fn dismiss_label(self, snooze_min: u32) -> String {
        match self {
            Mode::Due => format!("Snooze {} min", snooze_min.max(1)),
            Mode::Early => "Close".into(),
            Mode::Edit => "Cancel".into(),
        }
    }
}

impl Schedule {
    /// From the settings: `at` is "HH:MM" (anything unreadable means 20:00); minutes under 1 count as 1.
    pub fn new(at: &str, snooze_min: u32, nag_min: u32) -> Self {
        let parsed = at.trim().split_once(':').and_then(|(h, m)| NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0));
        Self {
            at: parsed.unwrap_or(NaiveTime::from_hms_opt(20, 0, 0).unwrap()),
            snooze: TimeDelta::minutes(snooze_min.max(1).into()),
            nag: TimeDelta::minutes(nag_min.max(1).into()),
        }
    }

    /// When `day`'s note is asked for. An hour before the day ends ("00:30") comes after its midnight: on the date
    /// itself it would be past from 04:00 on, and the prompt due all day.
    pub fn target(&self, day: NaiveDate) -> NaiveDateTime {
        let date = if self.at.hour() < DAY_ENDS_HOUR { day + TimeDelta::days(1) } else { day };
        date.and_time(self.at)
    }

    /// Since when today's note has been waiting: past the hour and not written (the menu's "Journal waits since 20:00").
    pub fn waiting_since(&self, now: NaiveDateTime, done: bool) -> Option<NaiveTime> {
        (!done && now >= self.target(day(now))).then_some(self.at)
    }

    /// The mode of a prompt opened at `now`.
    pub fn mode(&self, now: NaiveDateTime, done: bool) -> Mode {
        if done {
            Mode::Edit
        } else if now >= self.target(day(now)) {
            Mode::Due
        } else {
            Mode::Early
        }
    }
}

/// A countdown as the capsule shows it: 892 as "14:52", 59 as "00:59"; never below "00:00".
pub fn minutes_seconds(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// A test copy's own countdown (`--snooze-pill`) as the capsule shows it: `ms_left` in whole seconds, a part of a
/// second counting as one, and whether that is the last minute. None once it has run out.
pub fn test_countdown(ms_left: i64) -> Option<(i64, bool)> {
    let left = (ms_left + 999).div_euclid(1000);
    (left > 0).then_some((left, left < 60))
}

/// What brings the note back when the capsule's countdown runs out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillEnd {
    /// The journal's own snooze: the usual check, which asks again while the note is due.
    Check,
    /// A test copy's countdown: the test note, whatever the hour (the usual check stays silent outside the
    /// journal's hour, and a test must show the note come back).
    TestNote,
}

/// What the snooze capsule does on one of its ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillStep {
    /// Show the time left (or go on showing it).
    Show { seconds: i64, last_minute: bool },
    /// Go away while the countdown goes on: something is in the way (Focus, a break, an app in full screen).
    Hide,
    /// The countdown ran out with the capsule on screen: it goes, and the note comes back at once.
    Ended(PillEnd),
    /// Nothing to show and nothing on screen.
    Rest,
}

/// The capsule's next step. `left` is the countdown now (a test copy's own while it has one, `test`, else the
/// journal's snooze), `quiet` that the capsule must stay away, `showing` that it is on screen.
pub fn pill_step(left: Option<(i64, bool)>, test: bool, quiet: bool, showing: bool) -> PillStep {
    match left {
        Some((seconds, last_minute)) if !quiet => PillStep::Show { seconds, last_minute },
        Some(_) if showing => PillStep::Hide,
        None if showing => PillStep::Ended(if test { PillEnd::TestNote } else { PillEnd::Check }),
        _ => PillStep::Rest,
    }
}

/// Snoozes since the last save. Kept in memory, as Vesper does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracker {
    until: Option<NaiveDateTime>,
    snoozes: u32,
    /// The day the snoozes were counted on, so a missed evening never tags the next one.
    day: Option<NaiveDate>,
}

impl Tracker {
    /// The prompt should open by itself: past the hour, not snoozed, today not done.
    pub fn due(&self, s: &Schedule, now: NaiveDateTime, done: bool) -> bool {
        !done && now >= s.target(day(now)) && self.until.is_none_or(|u| now >= u)
    }

    pub fn snooze(&mut self, s: &Schedule, now: NaiveDateTime) {
        if self.day != Some(day(now)) {
            self.snoozes = 0;
            self.day = Some(day(now));
        }
        self.snoozes += 1;
        self.until = Some(now + s.snooze);
    }

    /// An early prompt was closed: quiet until the hour.
    pub fn close(&mut self, s: &Schedule, now: NaiveDateTime) {
        self.until = Some(s.target(day(now)));
    }

    pub fn saved(&mut self) {
        *self = Self::default();
    }

    /// Snoozes to write in a new entry's header ("(snoozed 2×)").
    pub fn snoozes(&self, now: NaiveDateTime) -> u32 {
        if self.day == Some(day(now)) { self.snoozes } else { 0 }
    }

    /// The snoozed prompt was opened before its time (a click on the countdown capsule): nothing counts down any
    /// more. The snoozes already counted stay, for the entry's header.
    pub fn wake(&mut self) {
        self.until = None;
    }

    /// Seconds until a snoozed prompt comes back by itself: only past the hour, while snoozed and today not
    /// written. None before the hour (an early prompt that was closed waits for the hour, it is not snoozed), once
    /// the snooze has run out, after `wake`, and once today is done.
    pub fn countdown(&self, s: &Schedule, now: NaiveDateTime, done: bool) -> Option<i64> {
        let until = self.until.filter(|u| !done && now >= s.target(day(now)) && now < *u)?;
        // Whole seconds, rounded up: 14:59.2 left still reads 15:00, and the last second reads 00:01.
        let ms = (until - now).num_milliseconds();
        Some((ms + 999).div_euclid(1000))
    }

    /// Seconds until the journal could next become due or roll over at 04:00 (clamped to `[1.0, 3600.0]` for DST
    /// and clock-change safety), so platforms schedule one deadline wakeup instead of polling every 30 s all day.
    pub fn next_check_secs(&self, s: &Schedule, now: NaiveDateTime, done: bool) -> f64 {
        let today = day(now);
        let next_at = if done {
            // Wake at the 04:00 day boundary so the menu-bar mark resets for the new day.
            (today + TimeDelta::days(1)).and_hms_opt(DAY_ENDS_HOUR, 0, 0).unwrap_or(now + TimeDelta::hours(1))
        } else if now < s.target(today) {
            s.target(today)
        } else if let Some(u) = self.until.filter(|u| now < *u) {
            u
        } else {
            // Due now (e.g. suppressed temporarily by a running break or Vesper): retry in 30 s.
            return 30.0;
        };
        let secs = (next_at - now).num_milliseconds() as f64 / 1000.0;
        secs.clamp(1.0, 3600.0)
    }

    /// One line for the menu.
    pub fn status(&self, s: &Schedule, now: NaiveDateTime, done: bool) -> String {
        let hm = |t: NaiveDateTime| t.format("%H:%M").to_string();
        if done {
            "Done today".into()
        } else if now < s.target(day(now)) {
            format!("Opens at {}", hm(s.target(day(now))))
        } else if let Some(u) = self.until.filter(|u| now < *u) {
            format!("Snoozed until {}", hm(u))
        } else {
            "Due now".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    /// The habit beside Exercise in Vesper's files.
    const DISTANCING: &str = "Metacognitive distancing";

    /// Saved on the day it is written for, as the apps do it.
    fn save(path: &Path, entry: &Entry, snoozes: u32, now: NaiveDateTime) -> io::Result<()> {
        super::save(path, entry, snoozes, super::day(now), now)
    }

    #[test]
    fn windows_line_ends_read_like_unix_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.md");
        let date = NaiveDate::from_ymd_opt(2026, 11, 11).unwrap();
        let note = "A day like any other.";
        fs::write(&path, format!("# Daily Learnings\r\n\r\n## 2026-11-11 - 20:05\r\nDay: 🟢 Great\r\n{note}\r\nExercise: Yes\r\n")).unwrap();
        let e = parse(&path, date).unwrap().unwrap();
        assert_eq!((e.day, e.note.as_str(), e.habit(EXERCISE)), (Some(3), note, Some(true)));
        save(&path, &e, 0, date.and_hms_opt(21, 0, 0).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("# Daily Learnings\n\n## 2026-11-11 - 20:05\nDay: 🟢 Great\n{note}\nExercise: Yes\n"));
    }

    #[test]
    fn a_heading_typed_in_a_note_stays_in_its_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.md");
        let date = NaiveDate::from_ymd_opt(2026, 11, 11).unwrap();
        // A plain heading is written as typed; a line that reads as a day's header is escaped in the file only.
        let note = "## Plan\n## 2026-11-12 - dentist\nand home".to_string();
        let e = Entry { day: Some(1), note: note.clone(), ..Entry::default() };
        save(&path, &e, 0, date.and_hms_opt(20, 0, 0).unwrap()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n## Plan\n\\## 2026-11-12 - dentist\n"), "{text}");
        assert_eq!(parse(&path, date).unwrap().unwrap().note, note);
        assert_eq!(year(&path, 2026).len(), 1);
        // Saving the day again swaps the whole body.
        save(&path, &e, 0, date.and_hms_opt(21, 0, 0).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    /// "Worth it: Yes" as a note's last words came back as a habit, and the note without it.
    #[test]
    fn a_note_may_end_with_a_line_that_reads_as_a_check_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.md");
        let habits = vec![(EXERCISE.to_string(), Some(true)), ("Read".to_string(), Some(false))];
        for tail in ["Worth it: Yes", "Exercise: felt great", "Exercise notes: none", "Sure: Yes\nReally: No", "## 2026-11-12 - out: Yes", "\\so: Yes", "\\Exercise notes: x", "\\\\Tea: No", "\\## 2026-11-12", "Rule: be kind"] {
            for habits in [habits.clone(), Vec::new()] {
                let e = Entry { day: Some(3), habits, note: format!("A long day.\n{tail}"), ..Entry::default() };
                save(&path, &e, 0, at(11, 20, 0)).unwrap();
                assert_eq!(parse(&path, at(11, 20, 0).date()).unwrap().unwrap(), e, "{}", fs::read_to_string(&path).unwrap());
            }
        }
        // Only the last line needs the backslash; the rest is written as typed.
        let e = Entry { note: "Tea: Yes\nand cake".into(), ..Entry::default() };
        save(&path, &e, 0, at(11, 20, 0)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\nTea: Yes\nand cake\n"));
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_title_or_the_first_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.md");
        fs::write(&path, "\u{feff}# Daily Learnings\n\n## 2026-10-10 - 20:00\nold\n").unwrap();
        save(&path, &entry("new"), 0, at(11, 20, 0)).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Daily Learnings\n\n## 2026-10-11 - 20:00\n") && text.matches("# ").count() == 3, "{text}");
        fs::write(&path, "\u{feff}## 2026-10-11 - 20:00\nold\n").unwrap();
        assert!(has_entry(&path, at(11, 20, 0).date()).unwrap());
    }

    /// A form opened at 03:50 and saved at 04:05 was filed under the new day, which then counted as written.
    #[test]
    fn a_note_is_saved_under_the_day_it_was_opened_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.md");
        let (evening, next) = (at(11, 0, 0).date(), at(12, 0, 0).date());
        let mut d = Draft::default();
        d.prepare(None, super::day(at(12, 3, 50)), &["Read"]);
        assert_eq!(d.date, evening);
        super::save(&path, &d.entry("late".into()), 0, d.date, at(12, 4, 5)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("## 2026-10-11 - 04:05\n"));
        assert!(!has_entry(&path, next).unwrap(), "the new day is still to be written");
        // Editing the evening's entry goes back to that evening too.
        d.prepare(parse(&path, evening).unwrap(), evening, &["Read"]);
        super::save(&path, &d.entry("edited".into()), 0, d.date, at(12, 4, 30)).unwrap();
        assert_eq!((parse(&path, evening).unwrap().unwrap().note.as_str(), year(&path, 2026).len()), ("edited", 1));
    }

    #[test]
    fn draft_keeps_answers_until_a_new_day_or_save() {
        let (d1, d2) = (at(1, 9, 0).date(), at(2, 9, 0).date());
        let mut d = Draft::default();
        assert_eq!(d.prepare(None, d1, &["Read"]), Some(String::new()));
        d.toggle("Read");
        d.day = Some(2);
        // A snooze and a habit added in the settings meanwhile: the answers stay, the new habit joins unanswered.
        assert_eq!(d.prepare(None, d1, &["Read", "Walk"]), None);
        assert_eq!((d.answer("Read"), d.answer("Walk"), d.day), (Some(true), None, Some(2)));
        d.toggle("Read");
        assert_eq!(d.answer("Read"), Some(false));
        // A habit deleted from the settings meanwhile leaves no "Walk: Unanswered" in the file.
        assert_eq!(d.prepare(None, d1, &["Read"]), None);
        assert_eq!(d.entry(String::new()).habits, vec![("Read".to_string(), Some(false))]);
        // A new day starts empty; so does the next prompt after a save.
        assert_eq!(d.prepare(None, d2, &["Read"]), Some(String::new()));
        assert_eq!((d.answer("Read"), d.day), (None, None));
        d.toggle("Read");
        d.forget();
        d.prepare(None, d2, &["Read"]);
        assert_eq!(d.answer("Read"), None);
    }

    #[test]
    fn draft_edits_a_saved_day_keeping_removed_habits() {
        let saved = Entry { day: Some(3), habits: vec![("Read".into(), Some(true)), ("Old".into(), Some(false))], note: "n".into(), ..Entry::default() };
        let mut d = Draft::default();
        assert_eq!(d.prepare(Some(saved), at(1, 9, 0).date(), &["Read", "Walk"]), Some("n".to_string()));
        assert_eq!((d.answer("Read"), d.answer("Walk"), d.day), (Some(true), None, Some(3)));
        d.set("Swim", true);
        d.remove_habit("Swim");
        d.remove_habit("Read");
        assert_eq!(d.answers.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["Read", "Walk"]);
        // The removed habit's line is written back as it was.
        let e = d.entry("new note".into());
        assert_eq!(e.habits, vec![("Read".into(), Some(true)), ("Old".into(), Some(false)), ("Walk".into(), None)]);
        assert_eq!((e.day, e.note.as_str()), (Some(3), "new note"));
    }

    #[test]
    fn habit_names_clash_with_other_habits_only() {
        let hs = [crate::settings::Habit { label: "Reading".into(), key: "Read".into() }, crate::settings::Habit { label: "Walk".into(), key: "Walk".into() }];
        assert_eq!(habit_name_for(" read ", &hs, None), None);
        assert_eq!(habit_name_for("walk", &hs, Some(0)), None);
        assert_eq!(habit_name_for("reading ", &hs, Some(0)), Some("reading".into()));
        assert_eq!(habit_name_for("Read", &hs, Some(1)), Some("Read".into()));
        assert_eq!(habit_name_for("Day", &hs, None), None);
    }

    fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, d).unwrap().and_hms_opt(h, m, 0).unwrap()
    }
    /// Mateus, 11.11.2026: a note written after midnight belongs to the evening before, until 04:00.
    #[test]
    fn a_journal_day_ends_at_four_in_the_morning() {
        assert_eq!(super::day(at(11, 23, 59)), at(11, 12, 0).date());
        assert_eq!(super::day(at(12, 0, 40)), at(11, 12, 0).date());
        assert_eq!(super::day(at(12, 3, 59)), at(11, 12, 0).date());
        assert_eq!(super::day(at(12, 4, 0)), at(12, 12, 0).date());
    }

    #[test]
    fn a_note_saved_after_midnight_is_filed_under_the_evening_before() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        save(&p, &entry("written late, long enough to count as a real note for the evening that just ended, yes"), 0, at(12, 0, 40)).unwrap();
        assert!(has_entry(&p, at(11, 12, 0).date()).unwrap(), "the evening before is done");
        assert!(!has_entry(&p, at(12, 12, 0).date()).unwrap(), "the new day is not");
        assert!(std::fs::read_to_string(&p).unwrap().contains("## 2026-10-11 - 00:40"), "the header keeps the real time");
        // The evening's own entry, written at 21:00, is edited by a late save, never doubled.
        save(&p, &entry("the same evening again, edited after midnight, and still long enough to count as a note, yes"), 0, at(12, 1, 10)).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.matches("## 2026-10-").count(), 1);
        assert!(text.contains("edited after midnight"));
    }

    #[test]
    fn the_evening_prompt_stays_due_until_four() {
        let s = Schedule::new("20:00", 15, 3);
        let t = Tracker::default();
        assert!(t.due(&s, at(12, 0, 40), false), "not written: still due after midnight");
        assert!(!t.due(&s, at(12, 0, 40), true));
        assert_eq!(s.mode(at(12, 0, 40), false), Mode::Due);
        assert_eq!(s.mode(at(12, 0, 40), true), Mode::Edit);
        assert!(!t.due(&s, at(12, 4, 0), false), "from 04:00 it is the new day, due at 20:00");
        assert_eq!(s.mode(at(12, 4, 0), false), Mode::Early);
        assert_eq!(s.waiting_since(at(12, 2, 0), false), Some(NaiveTime::from_hms_opt(20, 0, 0).unwrap()));
    }

    /// `at = "00:30"` made the prompt due from 04:00 on, all day.
    #[test]
    fn an_hour_after_midnight_is_that_nights() {
        let s = Schedule::new("00:30", 15, 3);
        let mut t = Tracker::default();
        assert_eq!(s.mode(at(11, 12, 0), false), Mode::Early);
        assert!(!t.due(&s, at(11, 12, 0), false) && !t.due(&s, at(12, 0, 29), false));
        assert_eq!((s.waiting_since(at(11, 23, 0), false), t.status(&s, at(11, 23, 0), false).as_str()), (None, "Opens at 00:30"));
        assert_eq!(t.next_check_secs(&s, at(12, 0, 0), false), 1800.0);
        assert!(t.due(&s, at(12, 0, 30), false) && t.due(&s, at(12, 3, 59), false));
        assert!(!t.due(&s, at(12, 4, 0), false), "the next one is a night away");
        t.snooze(&s, at(12, 0, 30));
        assert_eq!(t.countdown(&s, at(12, 0, 40), false), Some(300));
        // 04:00 itself is the new day's first hour.
        assert_eq!(Schedule::new("04:00", 15, 3).target(day(11)), at(11, 4, 0));
    }

    fn entry(note: &str) -> Entry {
        let habits = vec![(EXERCISE.into(), Some(true)), (DISTANCING.into(), Some(false))];
        Entry { day: Some(3), habits, legacy_exercise: String::new(), note: note.into() }
    }
    fn day(d: u32) -> NaiveDate {
        at(d, 0, 0).date()
    }

    #[test]
    fn new_file_gets_the_plain_title_and_crlf_titles_are_kept_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Journal.md");
        save(&p, &entry("first day"), 0, at(30, 20, 5)).unwrap();
        assert!(fs::read_to_string(&p).unwrap().starts_with("# Journal\n\n## 2026-10-30 - 20:05\n"));

        let w = dir.path().join("windows.md");
        fs::write(&w, "# Daily Learnings\r\n\r\n## 2026-10-29 - 20:00\r\nDay: 🟢 Great\r\nold\r\n").unwrap();
        save(&w, &entry("new"), 0, at(30, 20, 5)).unwrap();
        let s = fs::read_to_string(&w).unwrap();
        assert!(s.starts_with("# Daily Learnings\n\n## 2026-10-30 - 20:05\n"), "{s:?}");
        assert_eq!(s.matches("# Daily Learnings").count(), 1);
        assert!(s.contains("## 2026-10-29 - 20:00"));
    }

    #[test]
    fn creates_prepends_and_edits_like_vesper() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("3 - Personal/Daily Learnings.md");
        // Vesper's file: its title stays on every save.
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "# Daily Learnings\n").unwrap();

        save(&p, &entry("  first day  "), 0, at(30, 20, 5)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# Daily Learnings\n\n## 2026-10-30 - 20:05\nDay: 🟢 Great\nfirst day\nExercise: Yes\nMetacognitive distancing: No\n"
        );

        save(&p, &entry("second day"), 2, at(31, 20, 40)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# Daily Learnings\n\n## 2026-10-31 - 20:40   (snoozed 2×)\nDay: 🟢 Great\nsecond day\nExercise: Yes\nMetacognitive distancing: No\n\n\
             ## 2026-10-30 - 20:05\nDay: 🟢 Great\nfirst day\nExercise: Yes\nMetacognitive distancing: No\n"
        );

        // Editing today keeps its header line, swaps the body, keeps older entries.
        let mut e = entry("second day, edited");
        e.day = None;
        e.set_habit(DISTANCING, None);
        save(&p, &e, 0, at(31, 22, 0)).unwrap();
        let s = fs::read_to_string(&p).unwrap();
        assert!(s.starts_with("# Daily Learnings\n\n## 2026-10-31 - 20:40   (snoozed 2×)\nDay: —\nsecond day, edited\nExercise: Yes\nMetacognitive distancing: Unanswered\n\n## 2026-10-30"));
        assert!(s.ends_with("Metacognitive distancing: No\n"));
    }

    #[test]
    fn parses_back_including_legacy_exercise() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        fs::write(&p, "# Daily Learnings\n\n## 2026-10-31 - 20:00\nDay: 🔵 Perfect\nline one\nline two\nExercise: 5 km run\nMetacognitive distancing: Yes\n\n## 2026-10-30 - 20:00\nDay: 🔴 Bad\nold\n").unwrap();
        let e = parse(&p, at(31, 0, 0).date()).unwrap().unwrap();
        assert_eq!(e.day, Some(4));
        assert_eq!(e.habits, vec![(EXERCISE.to_string(), None), (DISTANCING.to_string(), Some(true))]);
        assert_eq!(e.legacy_exercise, "5 km run");
        assert_eq!(e.note, "line one\nline two");
        // Saved again it keeps Vesper's lines, the old exercise text after the Exercise line.
        let mut edited = e.clone();
        edited.set_habit(EXERCISE, Some(true));
        save(&p, &edited, 0, at(31, 21, 0)).unwrap();
        assert!(fs::read_to_string(&p).unwrap().contains("line two\nExercise: Yes\nExercise notes: 5 km run\nMetacognitive distancing: Yes\n"));
        assert!(has_entry(&p, at(30, 0, 0).date()).unwrap());
        assert!(!has_entry(&p, at(29, 0, 0).date()).unwrap());
        assert_eq!(parse(&dir.path().join("missing.md"), at(31, 0, 0).date()).unwrap(), None);
    }

    #[test]
    fn custom_habits_round_trip_and_note_lines_stay_note() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        let mut e = entry(&"x".repeat(90));
        e.note = format!("{}\nRule: keep calls short\n{}", "a".repeat(50), "b".repeat(50));
        e.set_habit("Read 20 pages", None);
        assert!(!e.is_complete(&[EXERCISE, DISTANCING, "Read 20 pages"]));
        assert!(e.is_complete(&[EXERCISE, DISTANCING]));
        e.set_habit("Read 20 pages", Some(true));
        assert!(e.is_complete(&[EXERCISE, DISTANCING, "Read 20 pages"]));
        save(&p, &e, 0, at(31, 20, 0)).unwrap();
        assert!(fs::read_to_string(&p).unwrap().ends_with("Exercise: Yes\nMetacognitive distancing: No\nRead 20 pages: Yes\n"));
        assert_eq!(parse(&p, day(31)).unwrap().unwrap(), e);
    }

    #[test]
    fn streaks_count_yes_days_up_to_today() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        let write = |d: u32, ex: Option<bool>, read: Option<bool>| {
            let mut e = entry(&"x".repeat(90));
            e.set_habit(EXERCISE, ex);
            e.set_habit("Read", read);
            save(&p, &e, 0, at(d, 20, 0)).unwrap();
        };
        // Exercise: 25 Yes, 26 missing (gap), 27-29 Yes. Read: 28 No, 29 Yes.
        write(25, Some(true), None);
        for d in 27..=29 {
            write(d, Some(true), Some(d == 29));
        }
        let keys = [EXERCISE, "Read", "Never"];
        // Today (30) has no entry yet: the streak ending yesterday is still alive.
        assert_eq!(streaks(&p, &keys, day(30)), vec![(EXERCISE.into(), 3), ("Read".into(), 1), ("Never".into(), 0)]);
        // Today Yes extends it; today No ends it.
        write(30, Some(true), Some(false));
        assert_eq!(streaks(&p, &keys, day(30)), vec![(EXERCISE.into(), 4), ("Read".into(), 0), ("Never".into(), 0)]);
        // Unanswered today keeps yesterday's run; a missed yesterday breaks it.
        write(31, None, None);
        assert_eq!(streaks(&p, &[EXERCISE], day(31)), vec![(EXERCISE.into(), 4)]);
        assert_eq!(streaks(&p, &[EXERCISE], NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()), vec![(EXERCISE.into(), 0)]);
    }

    #[test]
    fn year_lists_answered_days_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        fs::write(
            &p,
            "# Daily Learnings\n\n## 2027-01-01 - 20:00\nDay: 🔴 Bad\nnew year\nExercise: No\n\n\
             ## 2026-10-31 - 20:00\nDay: 🔵 Perfect\nlast\nExercise: Yes\nMetacognitive distancing: Unanswered\n\n\
             ## 2026-10-30 - 20:00\nold vesper note\nExercise: 5 km run\n",
        )
        .unwrap();
        let y = year(&p, 2026);
        assert_eq!(y.len(), 2);
        assert_eq!((y[0].date, y[0].rating, y[0].habits.clone(), y[0].note.as_str()), (day(30), None, vec![], "old vesper note"));
        assert_eq!((y[1].rating, y[1].habits.clone()), (Some(4), vec![(EXERCISE.to_string(), true)]));
        assert_eq!(year(&p, 2027)[0].habits, vec![(EXERCISE.to_string(), false)]);
    }

    #[test]
    fn schedule_asks_at_the_hour_snoozes_and_stops_when_done() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        assert!(!t.due(&s, at(31, 19, 59), false));
        assert!(t.due(&s, at(31, 20, 0), false));
        assert!(!t.due(&s, at(31, 20, 0), true));

        t.snooze(&s, at(31, 20, 1));
        assert!(!t.due(&s, at(31, 20, 15), false));
        assert!(t.due(&s, at(31, 20, 16), false));
        assert_eq!(t.status(&s, at(31, 20, 10), false), "Snoozed until 20:16");
        t.snooze(&s, at(31, 20, 16));
        assert_eq!(t.snoozes(at(31, 20, 40)), 2);

        // A missed evening never tags the next one.
        assert_eq!(t.snoozes(at(31, 23, 59)), 2);
        t.snooze(&s, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap().and_hms_opt(20, 5, 0).unwrap());
        assert_eq!(t.snoozes(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap().and_hms_opt(20, 30, 0).unwrap()), 1);

        t.saved();
        assert_eq!(t, Tracker::default());

        // Opened early and closed: quiet until the hour, then due.
        t.close(&s, at(30, 18, 0));
        assert!(!t.due(&s, at(30, 19, 0), false));
        assert!(t.due(&s, at(30, 20, 0), false));
    }

    fn at_s(d: u32, h: u32, m: u32, sec: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, d).unwrap().and_hms_opt(h, m, sec).unwrap()
    }

    #[test]
    fn a_snooze_counts_down_to_the_prompt_coming_back() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        // Nothing counts down before a snooze: not before the hour, not while the prompt is simply due.
        assert_eq!(t.countdown(&s, at(31, 19, 0), false), None);
        assert_eq!(t.countdown(&s, at(31, 20, 5), false), None);

        t.snooze(&s, at_s(31, 20, 5, 8));
        assert_eq!(t.countdown(&s, at_s(31, 20, 5, 8), false), Some(900));
        assert_eq!(t.countdown(&s, at_s(31, 20, 5, 16), false), Some(892));
        assert_eq!(minutes_seconds(892), "14:52");
        assert_eq!(t.countdown(&s, at_s(31, 20, 19, 8), false), Some(60));
        assert_eq!(t.countdown(&s, at_s(31, 20, 19, 9), false), Some(59));
        assert_eq!(t.countdown(&s, at_s(31, 20, 20, 7), false), Some(1));
        // Time is up: no countdown, and the prompt is due again.
        assert_eq!(t.countdown(&s, at_s(31, 20, 20, 8), false), None);
        assert!(t.due(&s, at_s(31, 20, 20, 8), false));
        // A part of a second left still shows as a whole one.
        let nearly = at_s(31, 20, 20, 7) + TimeDelta::milliseconds(400);
        assert_eq!(t.countdown(&s, nearly, false), Some(1));
        assert_eq!((minutes_seconds(0), minutes_seconds(59), minutes_seconds(900), minutes_seconds(-5), minutes_seconds(6000)), ("00:00".into(), "00:59".into(), "15:00".into(), "00:00".into(), "100:00".into()));
    }

    #[test]
    fn the_capsule_counts_a_test_down_and_opens_the_test_note_when_it_runs_out() {
        // `--snooze-pill 5`: five seconds, the last minute from the start, a part of a second still a whole one.
        assert_eq!(test_countdown(5000), Some((5, true)));
        assert_eq!(test_countdown(4001), Some((5, true)));
        assert_eq!(test_countdown(1), Some((1, true)));
        assert_eq!((test_countdown(0), test_countdown(-250), test_countdown(-5000)), (None, None, None));
        // The default quarter of an hour turns amber under a minute.
        assert_eq!(test_countdown(900_000), Some((900, false)));
        assert_eq!((test_countdown(60_000), test_countdown(59_999), test_countdown(59_000)), (Some((60, false)), Some((60, false)), Some((59, true))));

        // Counting: shown, whether it was on screen or not.
        let show = PillStep::Show { seconds: 5, last_minute: true };
        assert_eq!((pill_step(Some((5, true)), true, false, false), pill_step(Some((5, true)), true, false, true)), (show, show));
        // Run out to 0:00 on screen: a test's own countdown opens the test note, the journal's snooze asks the
        // usual check (which a test's would fail outside the journal's hour).
        assert_eq!(pill_step(test_countdown(0), true, false, true), PillStep::Ended(PillEnd::TestNote));
        assert_eq!(pill_step(None, false, false, true), PillStep::Ended(PillEnd::Check));
        // Something in the way: it hides and counts on; if it runs out while hidden, nothing opens over that.
        assert_eq!(pill_step(Some((5, true)), true, true, true), PillStep::Hide);
        assert_eq!(pill_step(Some((300, false)), false, true, true), PillStep::Hide);
        assert_eq!(pill_step(Some((5, true)), true, true, false), PillStep::Rest);
        assert_eq!((pill_step(None, true, true, false), pill_step(None, true, false, false), pill_step(None, false, false, false)), (PillStep::Rest, PillStep::Rest, PillStep::Rest));
        // Run out while it showed counts even if quiet began in that same second.
        assert_eq!(pill_step(None, true, true, true), PillStep::Ended(PillEnd::TestNote));

        // A whole test, second by second: 3, 2, 1 on screen, then the test note, once.
        let mut showing = false;
        let mut seen = Vec::new();
        for ms in [3000, 2000, 1000, 0, -1000] {
            let step = pill_step(test_countdown(ms), true, false, showing);
            showing = matches!(step, PillStep::Show { .. });
            seen.push(step);
        }
        let shown = |seconds| PillStep::Show { seconds, last_minute: true };
        assert_eq!(seen, [shown(3), shown(2), shown(1), PillStep::Ended(PillEnd::TestNote), PillStep::Rest]);
    }

    #[test]
    fn snoozing_again_starts_the_countdown_again() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        t.snooze(&s, at(31, 20, 1));
        assert_eq!(t.countdown(&s, at(31, 20, 11), false), Some(300));
        // The prompt came back at 20:16 and is snoozed once more: a full quarter of an hour from then.
        t.snooze(&s, at(31, 20, 17));
        assert_eq!(t.countdown(&s, at(31, 20, 17), false), Some(900));
        assert_eq!(t.countdown(&s, at(31, 20, 31), false), Some(60));
        assert_eq!(t.snoozes(at(31, 20, 31)), 2);
        // A snooze taken while one still runs (the note opened early from the capsule, then snoozed) also restarts it.
        t.snooze(&s, at(31, 20, 20));
        assert_eq!(t.countdown(&s, at(31, 20, 21), false), Some(840));
        // After midnight it is still the same evening: the countdown goes on.
        t.snooze(&s, at(31, 23, 55));
        assert_eq!(t.countdown(&s, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap().and_hms_opt(0, 5, 0).unwrap(), false), Some(300));
    }

    #[test]
    fn opening_early_ends_the_countdown_and_keeps_the_snooze_count() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        t.snooze(&s, at(31, 20, 1));
        assert!(t.countdown(&s, at(31, 20, 5), false).is_some());
        // A click on the capsule opens the note before the snooze ends.
        t.wake();
        assert_eq!(t.countdown(&s, at(31, 20, 5), false), None);
        assert!(t.due(&s, at(31, 20, 5), false), "with the note closed again without a snooze, it is simply due");
        assert_eq!(t.snoozes(at(31, 20, 5)), 1, "the entry's header still says it was snoozed once");
        // A prompt opened before the hour and closed waits for the hour: that is no snooze, so no capsule.
        let mut early = Tracker::default();
        early.close(&s, at(31, 18, 0));
        assert_eq!(early.countdown(&s, at(31, 18, 30), false), None);
        assert_eq!(early.countdown(&s, at(31, 19, 59), false), None);
        assert_eq!(early.countdown(&s, at(31, 20, 0), false), None);
    }

    #[test]
    fn writing_the_note_clears_the_countdown_for_the_day() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        t.snooze(&s, at(31, 20, 1));
        // The note was written elsewhere (the file says done): nothing counts down, though the snooze is still set.
        assert_eq!(t.countdown(&s, at(31, 20, 5), true), None);
        assert_eq!(t.countdown(&s, at(31, 20, 5), false), Some(660));
        // Saved here: the tracker starts over, and stays quiet for the rest of the day.
        t.saved();
        assert_eq!(t.countdown(&s, at(31, 20, 5), false), None);
        assert_eq!(t.countdown(&s, at(31, 23, 0), true), None);
        // A snooze left over from an evening never written does not count down the next day.
        let mut missed = Tracker::default();
        missed.snooze(&s, at(30, 23, 50));
        assert_eq!(missed.countdown(&s, at(30, 23, 55), false), Some(600));
        assert_eq!(missed.countdown(&s, at(31, 9, 0), false), None);
        assert_eq!(missed.countdown(&s, at(31, 20, 30), false), None, "the next evening is due, not snoozed");
    }

    #[test]
    fn mode_status_and_settings_fallbacks() {
        let s = Schedule::new("21:30", 0, 0);
        assert_eq!((s.snooze, s.nag), (TimeDelta::minutes(1), TimeDelta::minutes(1)));
        assert_eq!(Schedule::new("soon", 15, 3).at, NaiveTime::from_hms_opt(20, 0, 0).unwrap());
        assert_eq!(s.mode(at(31, 21, 29), false), Mode::Early);
        assert_eq!(s.mode(at(31, 21, 30), false), Mode::Due);
        assert_eq!(s.mode(at(31, 9, 0), true), Mode::Edit);
        assert_eq!([Mode::Due.dismiss_label(0), Mode::Early.dismiss_label(15), Mode::Edit.dismiss_label(15)], ["Snooze 1 min", "Close", "Cancel"]);
        assert_eq!(s.waiting_since(at(31, 21, 29), false), None);
        assert_eq!(s.waiting_since(at(31, 23, 0), false), Some(s.at));
        assert_eq!(s.waiting_since(at(31, 23, 0), true), None);
        let t = Tracker::default();
        assert_eq!(t.status(&s, at(31, 9, 0), false), "Opens at 21:30");
        assert_eq!(t.status(&s, at(31, 22, 0), false), "Due now");
        assert_eq!(t.status(&s, at(31, 22, 0), true), "Done today");
        assert_eq!(date_label(at(31, 0, 0).date()), "Saturday, 31.10.2026");
    }

    #[test]
    fn habit_names_fit_the_file_and_a_press_cycles() {
        // Names become "Name: Yes" lines: no colon, no line the file uses for something else, no repeats.
        assert_eq!(habit_name("  Read 20 pages ", &["Worked out"]), Some("Read 20 pages".into()));
        for bad in ["", "  ", "Sleep: 8 h", "day", "Exercise notes", "worked OUT", "\\odd"] {
            assert_eq!(habit_name(bad, &["Worked out"]), None, "{bad:?}");
        }

        // A press cycles unanswered → Yes → No → Yes.
        assert_eq!((toggled(None), toggled(Some(true)), toggled(Some(false))), (Some(true), Some(false), Some(true)));
    }

    #[test]
    fn done_cache_reads_again_after_a_save_or_on_a_new_day() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        let mut done = DoneCache::default();
        assert!(!done.get(&p, day(31)));
        save(&p, &entry(&"x".repeat(90)), 0, at(31, 20, 0)).unwrap();
        assert!(done.get(&p, day(31)));
        assert!(!done.get(&p, day(30)));
    }

    /// One failed read was kept as "not written" until the file changed, and the prompt came for a note that was there.
    #[test]
    fn done_cache_asks_again_after_a_file_that_did_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        let written = |bytes: &[u8]| {
            fs::write(&p, bytes).unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        };
        let mut done = DoneCache::default();
        written(b"\xff");
        assert!(!done.get(&p, day(31)));
        written(b"## 2026-10-31 - 20:00\nnote\n");
        assert!(done.get(&p, day(31)));
    }

    #[test]
    fn an_entry_needs_its_day_and_every_answer_but_no_words() {
        let keys = [EXERCISE, DISTANCING];
        let mut e = entry("");
        assert!(e.is_complete(&keys));
        // It is written without an empty line, reads back the same, and the day counts as written.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("j.md");
        save(&p, &e, 0, at(31, 20, 0)).unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(!text.split_once("Day: ").unwrap().1.contains("\n\n"), "{text}");
        assert_eq!((parse(&p, day(31)).unwrap().unwrap(), has_entry(&p, day(31)).unwrap()), (e.clone(), true));
        e.set_habit(EXERCISE, None);
        assert!(!e.is_complete(&keys));
        assert!(!Entry { day: None, ..entry("A long day.") }.is_complete(&keys));
    }

    #[test]
    fn next_check_secs_sleeps_until_hour_snooze_or_four_am() {
        let s = Schedule::new("20:00", 15, 3);
        let mut t = Tracker::default();
        // 19:40 -> exact 20 min (1200 s) to 20:00.
        assert_eq!(t.next_check_secs(&s, at(31, 19, 40), false), 1200.0);
        // 12:00 -> capped to 3600 s for DST safety.
        assert_eq!(t.next_check_secs(&s, at(31, 12, 0), false), 3600.0);
        // 20:05 not done and not snoozed -> due retry 30 s.
        assert_eq!(t.next_check_secs(&s, at(31, 20, 5), false), 30.0);
        // Snoozed 15 min -> exact 900 s.
        t.snooze(&s, at(31, 20, 5));
        assert_eq!(t.next_check_secs(&s, at(31, 20, 5), false), 900.0);
        // Done at 03:45 -> exact 15 min (900 s) to 04:00 rollover.
        assert_eq!(t.next_check_secs(&s, at(31, 3, 45), true), 900.0);
    }

    #[test]
    fn entry_date_rejects_trailing_digits_after_date() {
        assert_eq!(super::entry_date("## 2026-10-31 - 20:05"), Some(day(31)));
        assert_eq!(super::entry_date("## 2026-10-31"), Some(day(31)));
        assert_eq!(super::entry_date("## 2026-10-310"), None);
        assert_eq!(super::entry_date("## 2026-10-31x"), None);
    }
}
