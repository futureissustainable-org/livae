//! What the evening's panel looks like, laid out once for both apps: a `Scene` is a list of plain shapes, texts and
//! icons in points from the panel's top left, plus the places that can be pressed. The Mac draws it with AppKit and the
//! PC with Direct2D; clicks, drags, keys and the clock go back into the `Session`, which owns the game being played.
//!
//! The approved design (Mateus, 24.12.2026): a 520 pt panel of pure black. Light falls through a window onto its head
//! (`Item::Window`, drawn by `livae-light`), the title stands where that light lets go, and the answers are the bottom
//! of the panel, edge to edge. White is what is chosen, green is right, amber is not. `Sky` is what the game asks of
//! the light: the hour, the clouds, how much of it is left.

mod cells;
pub mod metrics;
pub mod note;
mod play;
#[cfg(test)]
pub(crate) mod proof;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};

use super::board::{self, Board};
use super::run::{self, Run};
use super::state::{self, GamesState};
use crate::icons::Icon;
use crate::journal::DAY_COLORS;
use crate::tokens::{self, color::dark};

/// The panel's width and its sides; its height is the scene's.
pub const W: f32 = 520.0;
pub const PAD: f32 = 32.0;
pub const INNER: f32 = W - 2.0 * PAD;
/// The panel's corner.
pub const CORNER: f32 = tokens::radius::PANEL as f32;
/// The tallest the panel gets, whatever it shows: the room a host keeps for it.
pub const TALLEST: f32 = 760.0;

/// Where the small line over the title and the title itself start.
const LINE_Y: f32 = 134.0;
const TITLE_Y: f32 = 158.0;
/// The bottom row: the way out on the left, the way on on the right.
const FOOT_H: f32 = 64.0;

/// What the panel can show in place of the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The evening's seven cards, or how they went once they are played.
    Run,
    /// Twenty words in five groups.
    Board,
}

impl Place {
    pub const ALL: [Place; 2] = [Place::Run, Place::Board];

    /// After `--game`, and in the settings.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id().eq_ignore_ascii_case(id.trim()))
    }

    pub fn id(self) -> &'static str {
        match self {
            Place::Run => run::ID,
            Place::Board => board::ID,
        }
    }

    /// Its name in Settings and menus.
    pub fn title(self) -> &'static str {
        match self {
            Place::Run => "The run",
            Place::Board => "The board",
        }
    }
}

/// What a screen asks of the window's light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    /// The hour the light stands at; None: the evening's own.
    pub hour: Option<f32>,
    /// Clouds: 0 clear, 1 closed.
    pub cover: f32,
    /// How much of the light is left.
    pub glow: f32,
}

/// The clouds of a day, by its word: Bad closes the sky, Perfect clears it.
pub const COVER: [f32; 5] = [1.0, 0.74, 0.46, 0.16, 0.0];

impl Default for Sky {
    fn default() -> Self {
        Self { hour: None, cover: COVER[3], glow: 1.0 }
    }
}

/// The date and the hour as the window's light needs them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub year: i32,
    /// 1 to 366.
    pub day: u32,
    /// The local hour, 0 to 24, and how many hours it is ahead of UTC.
    pub hour: f32,
    pub utc: f32,
}

impl Clock {
    pub fn at(now: NaiveDateTime) -> Self {
        let ahead = Local.offset_from_local_datetime(&now).earliest().map_or(0, |o| o.local_minus_utc());
        Self { year: now.year(), day: now.ordinal(), hour: now.num_seconds_from_midnight() as f32 / 3600.0, utc: ahead as f32 / 3600.0 }
    }
}

/// A colour and how much of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl Color {
    pub const fn rgb(c: [u8; 3]) -> Self {
        Self { r: c[0], g: c[1], b: c[2], a: 1.0 }
    }

    pub const fn white(a: f32) -> Self {
        Self { r: 255, g: 255, b: 255, a }
    }

    pub const fn black(a: f32) -> Self {
        Self { r: 0, g: 0, b: 0, a }
    }

    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    const fn day(i: usize) -> Self {
        Self { r: DAY_COLORS[i].0, g: DAY_COLORS[i].1, b: DAY_COLORS[i].2, a: 1.0 }
    }
}

pub const TEXT: Color = Color::rgb(dark::TEXT);
pub const SECONDARY: Color = Color::rgb(dark::TEXT_SECONDARY);
pub const TERTIARY: Color = Color::rgb(dark::TEXT_TERTIARY);
/// What is chosen, and what is written on it (and on every other colour).
pub const ACTION: Color = Color::rgb(dark::ACTION);
pub const INK: Color = Color::rgb([0x0a, 0x0b, 0x0d]);
/// The lines between the cells.
pub const EDGE: Color = Color::white(0.16);
pub const AMBER: Color = Color::day(1);
pub const GREEN: Color = Color::day(3);
/// A board's groups, the easiest first.
const GROUPS: [Color; 5] = [Color::day(3), Color::day(4), Color::day(2), Color::day(1), Color::day(0)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Livae Sans's four weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Bold,
}

/// One thing to draw. Boxes are (x, y, w, h) in points from the panel's top left; later items lie on top. The host
/// cuts everything to the panel's outline (`CORNER`).
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// The window's light, from the panel's top left, as wide as the panel.
    Window,
    /// The panel's own edge: a hairline that is brightest at the top left.
    Edge,
    /// A filled box with round corners (`radius` half its height: a capsule or a circle).
    Fill { x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color },
    /// An outline `width` thick, inside the box.
    Stroke { x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, color: Color },
    /// Text in a box. One line, centred vertically and cut with an ellipsis; or, with `wrap`, the lines of
    /// `metrics::broken`, each centred in its own `line` from the box's top. `tabular` gives figures one width; `track` is the space added between letters, in ems.
    Text { x: f32, y: f32, w: f32, h: f32, text: String, size: f32, weight: Weight, color: Color, align: Align, wrap: bool, line: f32, tabular: bool, track: f32 },
    /// A Lucide icon, `size` square.
    Icon { icon: Icon, x: f32, y: f32, size: f32, color: Color },
    /// Only what lies inside the box.
    Clip { x: f32, y: f32, w: f32, h: f32, items: Vec<Item> },
}

/// Something a press can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The note's left cell: what closing it does (snooze, close or cancel).
    Dismiss,
    /// Leave the game: Skip game, Stop, and Done.
    Leave,
    /// The next card, or how the run went.
    Next,
    /// From the end of the run to the board, and from one board to another.
    Board,
    /// Halves: one of the two answers.
    Half(usize),
    /// True, or not true; plug in, or do not.
    Say(bool),
    /// The large number: a drag pulls it.
    Number,
    /// Lock the number, or try the four words.
    Check,
    Word(usize),
    Shuffle,
    /// The evening journal's own face (`note`).
    Note(note::Press),
    /// The late-evening sleep nudge (`crate::sleep`).
    Sleep(crate::sleep::Press),
}

/// A place that can be pressed; later ones lie on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub action: Action,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub w: f32,
    pub h: f32,
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
}

impl Item {
    /// The same thing `dy` lower, showing `share` of itself.
    fn arriving(&mut self, dy: f32, share: f32) {
        match self {
            Item::Window | Item::Edge => {}
            Item::Fill { y, color, .. } | Item::Stroke { y, color, .. } | Item::Text { y, color, .. } | Item::Icon { y, color, .. } => {
                *y += dy;
                color.a *= share;
            }
            Item::Clip { y, items, .. } => {
                *y += dy;
                items.iter_mut().for_each(|i| i.arriving(dy, share));
            }
        }
    }
}

impl Scene {
    /// An empty panel: its light and its edge.
    pub(crate) fn panel(w: f32) -> Self {
        Self { w, h: 0.0, items: vec![Item::Window], hits: Vec::new() }
    }

    /// What a press at (x, y) would do.
    pub fn action_at(&self, x: f32, y: f32) -> Option<Action> {
        self.hit_at(x, y).map(|h| h.action)
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|h| x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h).copied()
    }

    /// Where `action` can be pressed (its first place).
    pub fn hit_of(&self, action: Action) -> Option<Hit> {
        self.hits.iter().find(|h| h.action == action).copied()
    }

    /// Every text in drawing order, for checks and `--dump`.
    pub fn texts(&self) -> Vec<&str> {
        self.items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.as_str()) } else { None }).collect()
    }

    pub(crate) fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        self.items.push(Item::Fill { x, y, w, h, radius, color });
    }

    /// A line across the panel, 1 pt high.
    pub(crate) fn rule(&mut self, y: f32) {
        self.fill(0.0, y, self.w, 1.0, 0.0, EDGE);
    }

    #[allow(clippy::too_many_arguments)] // a box, a radius, a colour
    pub(crate) fn stroke(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, color: Color) {
        self.items.push(Item::Stroke { x, y, w, h, radius, width, color });
    }

    pub(crate) fn icon(&mut self, icon: Icon, x: f32, y: f32, size: f32, color: Color) {
        self.items.push(Item::Icon { icon, x, y, size, color });
    }

    pub(crate) fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, action: Action) {
        self.hits.push(Hit { x, y, w, h, action });
    }

    /// One line of text in a box.
    #[allow(clippy::too_many_arguments)] // a box, a style, a colour
    pub(crate) fn text(&mut self, text: impl Into<String>, x: f32, y: f32, w: f32, h: f32, style: Style, color: Color, align: Align) {
        let Style { size, weight, tabular, track, .. } = style;
        self.items.push(Item::Text { x, y, w, h, text: text.into(), size, weight, color, align, wrap: false, line: 0.0, tabular, track });
    }

    /// Wrapped text, `w` wide from the box's top. Returns its height.
    pub(crate) fn paragraph(&mut self, text: impl Into<String>, x: f32, y: f32, w: f32, style: Style, color: Color) -> f32 {
        let (text, Style { size, weight, line, tabular, track }) = (text.into(), style);
        let h = style.lines(&text, w) as f32 * line;
        self.items.push(Item::Text { x, y, w, h, text, size, weight, color, align: Align::Left, wrap: true, line, tabular, track });
        h
    }

    /// A heading over as many lines as it takes, all about as long. Returns its height.
    pub(crate) fn heading(&mut self, text: &str, y: f32, style: Style, color: Color) -> f32 {
        let lines = style.lines(text, INNER);
        let mut w = INNER;
        while lines > 1 && style.lines(text, w - 8.0) == lines {
            w -= 8.0;
        }
        self.paragraph(text, PAD, y, w, style, color)
    }

    /// The outline a control gets while the keyboard is on it, just inside its box.
    pub(crate) fn ring(&mut self, h: Hit) {
        self.stroke(h.x + 4.0, h.y + 4.0, h.w - 8.0, h.h - 8.0, 4.0, 1.5, Color::white(0.9));
    }

    /// Everything added since `from` rises into place: the `i`th group of a screen `since` ms old.
    pub(crate) fn rise(&mut self, from: usize, i: usize, since: u32) {
        let share = arrived(since, i);
        if share < 1.0 {
            self.items[from..].iter_mut().for_each(|item| item.arriving(12.0 * (1.0 - share), share));
        }
    }
}

/// Between one group of a screen and the next, and how long each takes to arrive.
const STAGGER_MS: f32 = 50.0;
const ARRIVE_MS: f32 = 800.0;
/// A screen has settled after this long.
pub const SETTLED_MS: u32 = 1300;

/// How far the `i`th group has arrived: fast at first, then slower and slower.
fn arrived(since: u32, i: usize) -> f32 {
    let t = ((since as f32 - 60.0 - i as f32 * STAGGER_MS) / ARRIVE_MS).clamp(0.0, 1.0);
    if t >= 1.0 { 1.0 } else { (1.0 - (-7.0 * t).exp()) / (1.0 - (-7.0f32).exp()) }
}

/// A text style: the few the evening uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub weight: Weight,
    /// Line height for wrapped text.
    pub line: f32,
    pub tabular: bool,
    /// Space between letters, in ems.
    pub track: f32,
}

impl Style {
    pub(crate) const fn new(size: f32, weight: Weight, line: f32) -> Self {
        Self { size, weight, line, tabular: false, track: 0.0 }
    }

    pub(crate) const fn tracked(self, track: f32) -> Self {
        Self { track, ..self }
    }

    pub(crate) fn width(self, text: &str) -> f32 {
        metrics::width(text, self.size, self.weight, self.tabular, self.track)
    }

    pub(crate) fn lines(self, text: &str, room: f32) -> usize {
        metrics::lines(text, room, self)
    }
}

/// The small line over a title.
pub(crate) const LINE: Style = Style::new(15.0, Weight::Medium, 20.0);
/// "How was today?", and a question.
pub(crate) const TITLE: Style = Style::new(42.0, Weight::Bold, 46.0).tracked(-0.04);
const QUESTION: Style = Style::new(34.0, Weight::Bold, 39.0).tracked(-0.024);
/// The clock's size: the nudge, the end of a run, the number.
pub(crate) const HERO: Style = Style::new(104.0, Weight::Bold, 92.0).tracked(-0.055);
/// A line right under a large figure.
pub(crate) const UNDER: Style = Style::new(24.0, Weight::Bold, 32.0).tracked(-0.015);
/// What stands in a cell, and the same once it is chosen.
pub(crate) const CELL: Style = Style::new(17.0, Weight::Medium, 24.0);
const CHOSEN: Style = Style::new(17.0, Weight::Bold, 24.0);
const TELL: Style = Style::new(18.0, Weight::Regular, 27.0);
const SMALL: Style = Style::new(16.0, Weight::Regular, 24.0);

/// A key the games understand; each app maps its own key codes to these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Escape,
    Space,
    Left,
    Right,
    Up,
    Down,
}

/// What an input came to, for the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// Nothing changed.
    None,
    /// Draw again; and ask `Session::sky` again.
    Redraw,
    /// The game was left: Skip game, Stop, Done, or Esc.
    Leave,
}

#[derive(Clone, Debug)]
enum Stage {
    Run,
    /// How the run went.
    End,
    Board(Box<Board>),
}

/// A game in place of the note: its screen, its motion, and where the pointer and the keyboard are. One session lasts
/// for an evening.
#[derive(Clone, Debug)]
pub struct Session {
    date: NaiveDate,
    stage: Stage,
    run: Run,
    /// Boards played this evening after the day's own.
    more: usize,
    /// The day's board, while the run shows.
    kept: Option<Box<Board>>,
    /// Something was played to its end since the session began.
    played: bool,
    log: GamesState,
    /// Where the log is kept (`games-state.json`; None keeps nothing).
    store: Option<PathBuf>,
    /// The small line over the board.
    said: String,
    hover: Option<Action>,
    pressed: Option<Action>,
    /// The half under the pointer or the keyboard, and how far the white has run into it.
    lean: Option<(usize, f32)>,
    /// A drag on the number: where it began, and the number then.
    pull: Option<(f32, f64)>,
    /// The number is being typed: the digits so far.
    typed: Option<String>,
    /// The last input came from the keyboard: its place shows.
    keys: bool,
    cursor: usize,
    motion: play::Motion,
}

impl Session {
    /// `place` on `date`, with what was played so far read from `store` and written back there.
    pub fn new(place: Place, date: NaiveDate, store: Option<PathBuf>) -> Self {
        let log = store.as_deref().map(GamesState::load).unwrap_or_default();
        let run = Run::daily(date, &log);
        let mut s = Self {
            date,
            stage: Stage::Run,
            run,
            more: 0,
            kept: None,
            played: false,
            log,
            store,
            said: String::new(),
            hover: None,
            pressed: None,
            lean: None,
            pull: None,
            typed: None,
            keys: false,
            cursor: 0,
            motion: play::Motion::default(),
        };
        s.open(place);
        s.motion.height = s.height();
        s
    }

    /// Show `place`: a run or a board left half played goes on where it stopped.
    pub fn open(&mut self, place: Place) {
        self.pause();
        if let Stage::Board(b) = std::mem::replace(&mut self.stage, Stage::Run) {
            self.kept = Some(b);
        }
        match place {
            Place::Run if self.run.finished() => self.stage = Stage::End,
            Place::Run => {}
            Place::Board => {
                let kept = self.kept.take().filter(|b| !b.over());
                self.stage = Stage::Board(kept.unwrap_or_else(|| {
                    // The day's own board first; once that is in the log, others.
                    if self.more == 0 && self.log.result(self.date, board::ID).is_some() {
                        self.more = 1;
                    }
                    Box::new(Board::daily(self.date, self.more))
                }));
                self.said = "Four mistakes and it gets dark".into();
            }
        }
        self.arrive();
    }

    /// A new screen: its lines rise, and the keyboard starts at its first answer.
    fn arrive(&mut self) {
        (self.cursor, self.lean, self.pull, self.typed) = (0, None, None, None);
        self.motion.arrive();
    }

    pub fn place(&self) -> Place {
        match self.stage {
            Stage::Run | Stage::End => Place::Run,
            Stage::Board(_) => Place::Board,
        }
    }

    pub fn date(&self) -> NaiveDate {
        self.date
    }

    /// Something was played to its end.
    pub fn finished(&self) -> bool {
        self.played
    }

    /// What the light should do now.
    pub fn sky(&self) -> Sky {
        match &self.stage {
            Stage::Run => {
                let cover = match self.run.told().last().filter(|_| self.run.answer().is_some()) {
                    None => COVER[3],
                    Some(true) => 0.0,
                    Some(false) => 1.0,
                };
                Sky { hour: Some(self.run.hour()), cover, glow: 1.0 }
            }
            Stage::End => Sky { hour: Some(self.run.hour()), cover: 0.0, glow: 1.0 },
            Stage::Board(b) => Sky { hour: None, cover: if b.won() { 0.0 } else { COVER[3] }, glow: board::GLOW[b.mistakes()] },
        }
    }

    /// The panel's size as it shows now: its height glides from screen to screen.
    pub fn size(&self) -> (f32, f32) {
        (W, self.motion.height)
    }

    /// The height this screen settles at.
    fn height(&self) -> f32 {
        self.lay().h
    }

    /// Everything to draw, and where it can be pressed.
    pub fn scene(&self) -> Scene {
        let mut s = self.lay();
        s.h = self.motion.height;
        s
    }

    fn lay(&self) -> Scene {
        let mut s = Scene::panel(W);
        match &self.stage {
            Stage::Run => self.lay_card(&mut s),
            Stage::End => self.lay_end(&mut s),
            Stage::Board(b) => self.lay_board(&mut s, b),
        }
        s.items.push(Item::Edge);
        s
    }

    fn hot(&self, action: Action) -> bool {
        self.hover == Some(action) && !self.keys
    }

    /// The pointer went down at (x, y).
    pub fn pointer_down(&mut self, x: f32, y: f32) -> Outcome {
        self.keys = false;
        self.pressed = self.lay().action_at(x, y);
        self.hover = self.pressed;
        if self.pressed == Some(Action::Number) {
            self.pull = Some((x, self.run.number));
        }
        self.follow(x);
        Outcome::Redraw
    }

    /// The pointer moved (with or without a button down).
    pub fn pointer_move(&mut self, x: f32, y: f32) -> Outcome {
        if let Some((from, value)) = self.pull {
            // A press that hardly moves is a press, not a pull.
            if (x - from).abs() >= 4.0 || self.typed.is_none() && self.run.number != value {
                self.typed = None;
                self.run.number = Self::pulled(value * ((x - from) as f64 / 200.0).exp());
                return Outcome::Redraw;
            }
            return Outcome::None;
        }
        let over = self.lay().action_at(x, y);
        let changed = over != self.hover || self.keys;
        (self.keys, self.hover) = (false, over);
        if self.follow(x) || changed { Outcome::Redraw } else { Outcome::None }
    }

    /// The pointer left the panel.
    pub fn pointer_leave(&mut self) -> Outcome {
        if self.hover.is_none() || self.pull.is_some() {
            return Outcome::None;
        }
        (self.hover, self.lean) = (None, None);
        Outcome::Redraw
    }

    /// The pointer went to another window in the middle of a press: the press is off.
    pub fn pointer_lost(&mut self) -> Outcome {
        if self.pressed.take().is_none() && self.pull.is_none() {
            return Outcome::None;
        }
        (self.pull, self.lean) = (None, None);
        Outcome::Redraw
    }

    /// The pointer came up at (x, y): a press counts when it comes up on what it went down on.
    pub fn pointer_up(&mut self, x: f32, y: f32) -> Outcome {
        self.pull = None;
        self.follow(x);
        match self.pressed.take() {
            Some(action) if self.lay().action_at(x, y) == Some(action) => self.act(action).max(Outcome::Redraw),
            _ => Outcome::Redraw,
        }
    }

    /// The panel is going away (snoozed, or back to the note).
    pub fn pause(&mut self) {
        (self.hover, self.pressed, self.lean, self.pull, self.typed) = (None, None, None, None, None);
        self.motion.finish(self.lay().h);
    }

    fn written(r: std::io::Result<()>) {
        if let Err(e) = r {
            eprintln!("livae: game result not saved: {e}");
        }
    }

    /// Write down a finished game, once.
    fn finish(&mut self, game: &str, result: &str) {
        self.played = true;
        if self.log.set(self.date, game, result)
            && let Some(path) = &self.store
        {
            Self::written(state::record(path, self.date, game, result));
        }
    }
}
