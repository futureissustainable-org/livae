//! The evening journal's one screen (Mateus, 24.12.2026), laid out once for both apps: the window's light, the date,
//! the day's own word as the title, one open thought, and the answers as the bottom of the panel, edge to edge: the
//! day's five words over one line of their five colours, each habit with a check and a cross, and Snooze and Save.
//! The thought itself is the system's own text field, placed on `Laid::note`; everything else is this scene.

use chrono::NaiveDate;

use super::cells::note_foot;
use super::*;
use crate::journal::{Draft, DAY_LABELS, MIN_CHARS};
use crate::settings::Habit;

/// The thought: 22 pt on 32 pt lines, three of them to start, six at most, then it scrolls.
pub const NOTE_SIZE: f32 = 22.0;
pub const NOTE_LINE: f32 = 32.0;
pub const NOTE_TRACK: f32 = -0.008;
const NOTE_LINES: (usize, usize) = (3, 6);
const NOTE_Y: f32 = 222.0;
const DAY_H: f32 = 76.0;
/// The line of colour under the five words; the pointer lifts it.
const COLOUR: f32 = 5.0;
const COLOUR_HOT: f32 = 14.0;
const HABIT_H: f32 = 64.0;
const MARK_W: f32 = 58.0;
const MARK: f32 = 22.0;
/// From a habit's cell's edge to its name: the left column stands under the title.
const NAME_X: [f32; 2] = [PAD, 20.0];
pub const ERROR_TEXT: &str = "Could not save. Check the file and retry.";
pub const PLACEHOLDER: &str = "One thought about today";

/// What a press on the note's face does (`Action::Note`); the left cell is `Action::Dismiss`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// One of the day's five words.
    Day(usize),
    /// A habit's check or cross.
    Yes(usize),
    No(usize),
    /// A habit's name: unanswered, Yes, No, Yes.
    Habit(usize),
    Save,
}

impl Press {
    /// A press on the day or a habit, written into `draft`. False for Save (the app's own) and for a habit the
    /// settings no longer have.
    pub fn apply(self, draft: &mut Draft, habits: &[Habit]) -> bool {
        match self {
            Press::Day(i) if i < DAY_LABELS.len() => draft.day = Some(i),
            Press::Yes(i) | Press::No(i) | Press::Habit(i) => {
                let Some(h) = habits.get(i) else { return false };
                match self {
                    Press::Habit(_) => draft.toggle(&h.key),
                    _ => draft.set(&h.key, matches!(self, Press::Yes(_))),
                }
            }
            _ => return false,
        }
        true
    }
}

/// What the window's light does on the face: the day's word clears the sky or closes it.
pub fn sky(day: Option<usize>) -> Sky {
    Sky { cover: day.map_or(COVER[3], |d| COVER[d.min(4)]), ..Sky::default() }
}

/// What moves on the face: its lines arrive, the chosen word's colour rises, the panel follows the thought's height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    since: u32,
    day: [f32; 5],
    height: f32,
}

impl Motion {
    /// The face as it opens on `day`.
    pub fn opening(day: Option<usize>) -> Self {
        Self { since: 0, day: std::array::from_fn(|i| (day == Some(i)) as u8 as f32), height: 0.0 }
    }

    /// Everything in its place (Reduce Motion).
    pub fn settled(day: Option<usize>) -> Self {
        Self { since: SETTLED_MS, ..Self::opening(day) }
    }

    /// Time passing. True while something still moves.
    pub fn tick(&mut self, ms: u32, day: Option<usize>, height: f32) -> bool {
        self.since = (self.since + ms).min(SETTLED_MS);
        let step = |at: &mut f32, to: f32, tau: f32, near: f32| {
            *at += (to - *at) * (1.0 - (-(ms as f32) / tau).exp());
            if (to - *at).abs() < near {
                *at = to;
            }
            *at != to
        };
        let mut moving = self.since < SETTLED_MS;
        for (i, at) in self.day.iter_mut().enumerate() {
            moving |= step(at, (day == Some(i)) as u8 as f32, 90.0, 0.003);
        }
        // The first height is where it starts, not where it goes.
        if self.height == 0.0 {
            self.height = height;
        }
        moving | step(&mut self.height, height, 80.0, 0.4)
    }
}

/// What the face shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    pub date: Option<NaiveDate>,
    pub day: Option<usize>,
    /// Each habit's name and answer, in the settings' order.
    pub habits: Vec<(String, Option<bool>)>,
    /// The note's length as Save counts it, and how many lines it takes in its field.
    pub chars: usize,
    pub lines: usize,
    pub complete: bool,
    pub saving: bool,
    /// The last Save failed.
    pub error: bool,
    /// "Snooze 15 min", "Close", "Cancel".
    pub dismiss: String,
    /// Under the pointer, and where the keyboard is.
    pub hover: Option<Action>,
    pub focus: Option<Action>,
    pub motion: Motion,
}

/// The face, and where the note's own text field goes (x, y, w, h).
pub struct Laid {
    pub scene: Scene,
    pub note: (f32, f32, f32, f32),
    /// The height the panel settles at, for `Motion::tick`; the scene's own is where it is now.
    pub height: f32,
    /// How much of the note's text shows while the face arrives, and how far below its place it still is.
    pub note_arrives: (f32, f32),
}

impl Face {
    /// What `draft` holds for `date`, with `note` in the text field: the day, each of `habits` with its answer, and
    /// whether Save has all it needs. The app adds what only it knows (saving, the error, the pointer, the keyboard,
    /// the note's lines, the motion).
    pub fn of(draft: &Draft, habits: &[Habit], note: String, date: NaiveDate) -> Self {
        let entry = draft.entry(note);
        let keys: Vec<&str> = habits.iter().map(|h| h.key.as_str()).collect();
        Self {
            date: Some(date),
            day: draft.day,
            habits: habits.iter().map(|h| (h.label.clone(), draft.answer(&h.key))).collect(),
            chars: entry.note_len(),
            complete: entry.is_complete(&keys),
            motion: Motion::settled(draft.day),
            ..Self::default()
        }
    }

    /// The highest this face gets: a thought of six lines or more.
    pub fn tallest(&self) -> f32 {
        Self { lines: NOTE_LINES.1, ..self.clone() }.lay().height
    }

    fn hot(&self, a: Action) -> bool {
        self.hover == Some(a)
    }

    pub fn lay(&self) -> Laid {
        let mut s = Scene::panel(W);
        let since = self.motion.since;
        let label = self.date.map(crate::journal::date_label).unwrap_or_default();
        // A failed save says so where the eye starts.
        let (line, ink) = if self.error { (ERROR_TEXT.to_string(), AMBER) } else { (label, TEXT) };
        s.text(line, PAD, LINE_Y, INNER, 20.0, LINE, ink, Align::Left);
        s.rise(1, 0, since);
        let from = s.items.len();
        s.text(self.day.map_or("How was today?", |d| DAY_LABELS[d.min(4)]), PAD - 1.0, TITLE_Y, INNER, TITLE.line, TITLE, TEXT, Align::Left);
        s.rise(from, 1, since);

        let lines = self.lines.clamp(NOTE_LINES.0, NOTE_LINES.1);
        let note = (PAD, NOTE_Y, INNER, lines as f32 * NOTE_LINE);
        let share = arrived(since, 2);
        let mut y = NOTE_Y + note.3 + 20.0;
        let from = s.items.len();
        // The answers' top line fills as the thought grows, and is full at 90 characters.
        s.rule(y);
        let written = (self.chars as f32 / MIN_CHARS as f32).min(1.0);
        if written > 0.0 {
            s.fill(0.0, y, (W * written).round(), 1.0, 0.0, Color::white(1.0));
        }
        self.days(&mut s, y + 1.0);
        y += DAY_H;
        s.rise(from, 3, since);

        let from = s.items.len();
        y = self.habits(&mut s, y);
        s.rise(from, 4, since);
        let from = s.items.len();
        let ready = self.complete || self.saving;
        note_foot(&mut s, y, &self.dismiss, (if self.saving { "Saving\u{2026}" } else { "Save" }, Action::Note(Press::Save), ready));
        s.rise(from, 5, since);
        if let Some(hit) = self.focus.and_then(|a| s.hit_of(a)) {
            s.ring(hit);
        }
        s.items.push(Item::Edge);
        let height = s.h;
        if self.motion.height > 0.0 {
            s.h = self.motion.height;
        }
        Laid { scene: s, note, height, note_arrives: (share, 12.0 * (1.0 - share)) }
    }

    /// The five words, each over its colour; the chosen one's colour fills its cell.
    fn days(&self, s: &mut Scene, y: f32) {
        let (w, h) = (W / 5.0, DAY_H - 1.0);
        for (i, word) in DAY_LABELS.iter().enumerate() {
            let (x, a) = (i as f32 * w, Action::Note(Press::Day(i)));
            let low = if self.hot(a) { COLOUR_HOT } else { COLOUR };
            let filled = self.motion.day[i];
            let tall = low + (h - low) * filled;
            s.fill(x, y + h - tall, w, tall, 0.0, Color::day(i));
            // Dark on its colour, light on the black: the word turns as the colour passes it.
            let on = filled > 0.5;
            s.text(*word, x, y, w, h - 1.0, if on { CHOSEN } else { CELL }, if on { INK } else { TEXT }, Align::Center);
            s.hit(x, y, w, h, a);
        }
    }

    /// The habits, two in a row while their names fit, each with a check and a cross. Returns where they end.
    fn habits(&self, s: &mut Scene, y: f32) -> f32 {
        let half = W / 2.0;
        let fits = |i: usize, name: &str| CELL.width(name) <= half - NAME_X[i % 2] - 2.0 * MARK_W - 8.0;
        let columns = if self.habits.iter().enumerate().all(|(i, h)| fits(i, &h.0)) && self.habits.len() > 1 { 2 } else { 1 };
        let w = W / columns as f32;
        for (i, (name, answer)) in self.habits.iter().enumerate() {
            let (col, row) = (i % columns, i / columns);
            let (x, top) = (col as f32 * w, y + row as f32 * HABIT_H);
            if col == 0 && row > 0 {
                s.rule(top);
            }
            if col == 1 {
                s.fill(x, top, 1.0, HABIT_H, 0.0, EDGE);
            }
            let whole = Action::Note(Press::Habit(i));
            let name_x = x + NAME_X[col];
            let marks_x = x + w - 2.0 * MARK_W;
            s.text(name.clone(), name_x, top, marks_x - name_x, HABIT_H, CELL, TEXT, Align::Left);
            s.hit(x, top, marks_x - x, HABIT_H, whole);
            for (k, (icon, value)) in [(Icon::Check, true), (Icon::X, false)].into_iter().enumerate() {
                let mx = marks_x + k as f32 * MARK_W;
                let a = Action::Note(if value { Press::Yes(i) } else { Press::No(i) });
                let chosen = *answer == Some(value);
                if chosen {
                    s.fill(mx, top, MARK_W, HABIT_H, 0.0, ACTION);
                }
                let ink = if chosen { INK } else if answer.is_some() && !self.hot(a) { Color::white(0.34) } else { TEXT };
                s.icon(icon, mx + (MARK_W - MARK) / 2.0, top + (HABIT_H - MARK) / 2.0, MARK, ink);
                s.hit(mx, top, MARK_W, HABIT_H, a);
            }
        }
        y + self.habits.len().div_ceil(columns) as f32 * HABIT_H
    }
}

/// The keyboard's stops, top down: the note (`None`), the day (its chosen word, or the first; the arrows move along
/// it), each habit, the left cell, Save.
pub fn stops(day: Option<usize>, habits: usize) -> Vec<Option<Action>> {
    let mut v = vec![None, Some(Action::Note(Press::Day(day.unwrap_or(0))))];
    v.extend((0..habits).map(|i| Some(Action::Note(Press::Habit(i)))));
    v.extend([Some(Action::Dismiss), Some(Action::Note(Press::Save))]);
    v
}

/// Tab from `at` (None: the note), forwards or back.
pub fn tab(at: Option<Action>, day: Option<usize>, habits: usize, back: bool) -> Option<Action> {
    let stops = stops(day, habits);
    let here = match at {
        Some(Action::Note(Press::Day(_))) => 1,
        Some(Action::Note(Press::Yes(i) | Press::No(i))) => 2 + i,
        at => stops.iter().position(|s| *s == at).unwrap_or(0),
    };
    let n = stops.len();
    stops[if back { (here + n - 1) % n } else { (here + 1) % n }]
}

/// Left (`by` < 0) or Right with the keyboard on `at`: the press it makes. Along the day's words (the keyboard goes
/// with the word), or Yes and No on a habit.
pub fn arrow(at: Option<Action>, by: isize) -> Option<Action> {
    Some(Action::Note(match at? {
        Action::Note(Press::Day(i)) => Press::Day((i as isize + by).clamp(0, DAY_LABELS.len() as isize - 1) as usize),
        Action::Note(Press::Habit(i)) if by < 0 => Press::Yes(i),
        Action::Note(Press::Habit(i)) => Press::No(i),
        _ => return None,
    }))
}
