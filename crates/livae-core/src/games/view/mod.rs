//! What a game looks like, laid out once for both apps (as `paint::lane` draws the selection once): a `Scene` is a
//! list of plain shapes, texts and icons in points from the panel's top left, plus the places that can be pressed.
//! The Mac draws it with AppKit and the PC with Direct2D, each under its own Liquid Glass; clicks, drags, keys and
//! the clock go back into the `Session`, which owns the game being played. The clock comes ten times a second, and
//! every frame while something glides (`Session::animating`).
//!
//! Sizes and colours follow the approved designs (Opus 5.5, 01.12.2026; Daily Sharp, 04.12.2026) and DESIGN.md: a 560
//! pt panel with 28 pt sides, the title style for a game's name, 44 pt rows, fills instead of glass on glass, the lit
//! lane for a chosen row, hairlines that fade from the edge.

mod dial;
mod digits;
mod drills;
mod flaw;
mod groups;
mod lexis;
pub mod metrics;
pub mod note;
mod pulse;
mod run;
mod score;
mod timeline;
mod trivia;
mod verdict;

use std::path::PathBuf;

use chrono::NaiveDate;

use super::sharp::{Run, WEEKS};
use super::state::{self, GamesState};
use super::GameId;
use crate::icons::Icon;
use crate::journal::DAY_COLORS;
use crate::tokens::{self, color::dark};

/// A game panel's width; its height is the scene's.
pub const W: f32 = 560.0;
pub const PAD: f32 = 28.0;
pub const INNER: f32 = W - 2.0 * PAD;
/// The largest panel a game asks for (their one width, the tallest one's height): what a host needs room for, and
/// glass under, before it knows which game will open.
pub const LARGEST: (f32, f32) = (W, tallest());

const fn tallest() -> f32 {
    let all = [run::H, score::H, drills::H, groups::H, lexis::H, pulse::H, timeline::H, trivia::H];
    let (mut i, mut max) = (0, 0.0);
    while i < all.len() {
        if all[i] > max {
            max = all[i];
        }
        i += 1;
    }
    max
}

/// Where a game's own content starts, under the header.
const TOP: f32 = 80.0;
const HEADER_H: f32 = 28.0;
const BUTTON_H: f32 = 40.0;
const BOTTOM: f32 = 24.0;
/// The block under the fading hairline that says why an answer matters.
const WHY_H: f32 = 104.0;

/// What the panel can show in place of the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The day's three rounds, or their summary once they are played.
    Sharp,
    /// Every drill with how it is going, and the archive.
    Drills,
    /// Practice of one drill, or a game of the archive.
    Game(GameId),
}

impl Place {
    /// After `--game`: "sharp", "drills" or a game's id.
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "sharp" => Some(Place::Sharp),
            "drills" => Some(Place::Drills),
            id => GameId::from_id(id).map(Place::Game),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Place::Sharp => "sharp",
            Place::Drills => "drills",
            Place::Game(g) => g.id(),
        }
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

/// Text: the panel's three greys, as in every other Livae panel.
pub const TEXT: Color = Color::rgb(dark::TEXT);
pub const SECONDARY: Color = Color::rgb(dark::TEXT_SECONDARY);
pub const TERTIARY: Color = Color::rgb(dark::TEXT_TERTIARY);
/// Fills over glass: resting, hovered, picked (6.7%, 10%, 14% white), and the lines (9%, 15%).
pub const SURFACE: Color = Color::white(0.067);
pub const SURFACE_HOVER: Color = Color::white(0.10);
pub const SURFACE_STRONG: Color = Color::white(0.14);
pub const LINE: Color = Color::white(0.09);
pub const LINE_STRONG: Color = Color::white(0.15);
/// The one primary action of a view, and the text on it.
pub const ACTION: Color = Color::rgb(dark::ACTION);
pub const INK: Color = Color::rgb(dark::ACTION_TEXT);
/// The journal's day colours carry meaning here too: wrong, close, caution, right, and the calm blue.
pub const RED: Color = Color::day(0);
pub const AMBER: Color = Color::day(1);
pub const YELLOW: Color = Color::day(2);
pub const GREEN: Color = Color::day(3);
pub const BLUE: Color = Color::day(4);
/// The same colours as quiet fills (a solved group's banner, a right letter), dark enough for text on top.
const BLUE_FILL: Color = Color::rgb([0x14, 0x24, 0x2f]);
const GREEN_FILL: Color = Color::rgb([0x18, 0x30, 0x1f]);
const YELLOW_FILL: Color = Color::rgb([0x2d, 0x29, 0x18]);
const AMBER_FILL: Color = Color::rgb([0x2e, 0x22, 0x16]);
const RED_FILL: Color = Color::rgb([0x3a, 0x1c, 0x1a]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Livae Sans Regular, Medium or SemiBold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
}

/// One thing to draw. Boxes are (x, y, w, h) in points from the panel's top left; later items lie on top.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A filled box with round corners (`radius` half its height: a capsule or a circle).
    Fill { x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color },
    /// An outline `width` thick, inside the box.
    Stroke { x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, color: Color },
    /// A straight line with round ends.
    Line { x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color },
    /// A cubic curve from `from` to `to`.
    Curve { from: (f32, f32), c1: (f32, f32), c2: (f32, f32), to: (f32, f32), width: f32, color: Color },
    /// A filled triangle.
    Triangle { a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Color },
    /// Text in a box. One line, centred vertically and cut with an ellipsis; or, with `wrap`, lines `line` apart
    /// from the box's top. `tabular` gives figures one width; `caps` text is already upper case and gets the caps
    /// tracking (0.05 em).
    Text { x: f32, y: f32, w: f32, h: f32, text: String, size: f32, weight: Weight, color: Color, align: Align, wrap: bool, line: f32, tabular: bool, caps: bool },
    /// A Lucide icon, `size` square.
    Icon { icon: Icon, x: f32, y: f32, size: f32, color: Color },
    /// The lit lane of a chosen row (`paint::lane`), from the panel's left edge.
    Lane { x: f32, y: f32, w: f32, h: f32 },
    /// A group's hairline, fading right (`paint::HAIRLINE_STOPS`).
    Hairline { x: f32, y: f32, w: f32 },
    /// A soft radial glow centred at `(cx, cy)` with radius `r`, fading from `color` to nothing along `glow_falloff`.
    Glow { cx: f32, cy: f32, r: f32, color: Color },
    /// A circular stroke arc centred at `(cx, cy)` with radius `r`, starting at `start_deg` (0° = +x, clockwise in
    /// y-down screen space) and sweeping `sweep_deg` degrees, with round caps.
    Arc { cx: f32, cy: f32, r: f32, start_deg: f32, sweep_deg: f32, width: f32, color: Color },
}

/// Something a press can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The header's "<": back to the evening note.
    Back,
    /// The footer's left button: what closing the note does (snooze, close or cancel).
    Dismiss,
    /// The footer's right button: skip to the note, the next question, or continue once finished.
    Proceed,
    /// The note's card, its "All drills", or a tile of that page.
    Open(Place),
    /// Flaw: a part of the sheet.
    Part(usize),
    /// Flaw and Dial: a confidence; it locks the answer.
    Sure(usize),
    /// Dial: the ruler. A press or a drag moves the nearer handle.
    Ruler,
    /// Verdict: a side, then the reason.
    Side(usize),
    Reason(super::verdict::Reason),
    /// Digits: a key of its pad.
    Pad(char),
    Word(usize),
    Shuffle,
    Deselect,
    Submit,
    Letter(char),
    Enter,
    Erase,
    Level(usize),
    Play,
    Match,
    Card(usize),
    /// Move the picked card up (-1) or down (1).
    Shift(isize),
    Lock,
    Truth,
    Answer(usize),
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
    /// The same thing, moved.
    fn moved(mut self, dx: f32, dy: f32) -> Self {
        let shift = |p: &mut (f32, f32)| *p = (p.0 + dx, p.1 + dy);
        match &mut self {
            Item::Fill { x, y, .. } | Item::Stroke { x, y, .. } | Item::Text { x, y, .. } | Item::Icon { x, y, .. } | Item::Lane { x, y, .. } | Item::Hairline { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
            Item::Line { x1, y1, x2, y2, .. } => (*x1, *y1, *x2, *y2) = (*x1 + dx, *y1 + dy, *x2 + dx, *y2 + dy),
            Item::Curve { from, c1, c2, to, .. } => [from, c1, c2, to].into_iter().for_each(shift),
            Item::Triangle { a, b, c, .. } => [a, b, c].into_iter().for_each(shift),
            Item::Glow { cx, cy, .. } | Item::Arc { cx, cy, .. } => (*cx, *cy) = (*cx + dx, *cy + dy),
        }
        self
    }
}

impl Scene {
    pub(crate) fn new(w: f32, h: f32) -> Self {
        Self { w, h, items: Vec::new(), hits: Vec::new() }
    }

    /// What a press at (x, y) would do.
    pub fn action_at(&self, x: f32, y: f32) -> Option<Action> {
        self.hits.iter().rev().find(|h| x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h).map(|h| h.action)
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

    #[allow(clippy::too_many_arguments)] // a box, a radius, a colour
    pub(crate) fn stroke(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, color: Color) {
        self.items.push(Item::Stroke { x, y, w, h, radius, width, color });
    }

    pub(crate) fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
        self.items.push(Item::Line { x1, y1, x2, y2, width, color });
    }

    pub(crate) fn icon(&mut self, icon: Icon, x: f32, y: f32, size: f32, color: Color) {
        self.items.push(Item::Icon { icon, x, y, size, color });
    }

    pub(crate) fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, action: Action) {
        self.hits.push(Hit { x, y, w, h, action });
    }

    pub(crate) fn glow_radial(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        self.items.push(Item::Glow { cx, cy, r, color });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn arc(&mut self, cx: f32, cy: f32, r: f32, start_deg: f32, sweep_deg: f32, width: f32, color: Color) {
        self.items.push(Item::Arc { cx, cy, r, start_deg, sweep_deg, width, color });
    }

    pub(crate) fn hairline(&mut self, x: f32, y: f32, w: f32) {
        self.items.push(Item::Hairline { x, y, w });
    }

    /// One line of text in a box.
    #[allow(clippy::too_many_arguments)] // a box, a radius, a colour
    pub(crate) fn text(&mut self, text: impl Into<String>, x: f32, y: f32, w: f32, h: f32, style: Style, color: Color, align: Align) {
        let Style { size, weight, tabular, caps, .. } = style;
        self.items.push(Item::Text { x, y, w, h, text: text.into(), size, weight, color, align, wrap: false, line: 0.0, tabular, caps });
    }

    /// Wrapped text from the box's top.
    #[allow(clippy::too_many_arguments)] // a box, a radius, a colour
    pub(crate) fn paragraph(&mut self, text: impl Into<String>, x: f32, y: f32, w: f32, h: f32, style: Style, color: Color, align: Align) {
        let Style { size, weight, line, .. } = style;
        self.items.push(Item::Text { x, y, w, h, text: text.into(), size, weight, color, align, wrap: true, line, tabular: false, caps: false });
    }

    /// A trend in a box: a line through the weeks that have a value (`lo` at the bottom, `hi` at the top), the last one
    /// marked in `color`.
    #[allow(clippy::too_many_arguments)] // a box, a range, a colour
    fn trend(&mut self, x: f32, y: f32, w: f32, h: f32, weeks: &[Option<f32>; WEEKS], (lo, hi): (f32, f32), color: Color) {
        let at = |i: usize, v: f32| (x + w * i as f32 / (WEEKS - 1) as f32, y + h * (1.0 - ((v - lo) / (hi - lo)).clamp(0.0, 1.0)));
        let points: Vec<(f32, f32)> = weeks.iter().enumerate().filter_map(|(i, v)| v.map(|v| at(i, v))).collect();
        for p in points.windows(2) {
            let (from, to, mid) = (p[0], p[1], (p[0].0 + p[1].0) / 2.0);
            self.items.push(Item::Curve { from, c1: (mid, from.1), c2: (mid, to.1), to, width: 1.5, color: Color::white(0.55) });
        }
        if let Some((px, py)) = points.last() {
            self.fill(px - 3.0, py - 3.0, 6.0, 6.0, 3.0, color);
        }
    }

    /// The outline a control gets while the keyboard is on it: 1 pt of the focus grey, 3 pt outside.
    pub(crate) fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        self.stroke(x - 3.0, y - 3.0, w + 6.0, h + 6.0, radius + 3.0, 1.0, Color::rgb(dark::FOCUS));
    }

    /// A soft glow around a box: faint rings just outside it, fainter the further out (nothing under the box, so
    /// a see-through fill keeps its own colour).
    #[allow(clippy::too_many_arguments)] // a box, a radius, a colour
    fn glow(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color, strength: f32) {
        for (grow, a) in [(12.0, 0.03), (8.0, 0.04), (5.0, 0.06), (2.5, 0.09)] {
            self.stroke(x - grow, y - grow, w + 2.0 * grow, h + 2.0 * grow, radius + grow, grow, color.alpha(a * strength));
        }
    }
}

/// A glow's falloff: how much of its colour shows at `u` of its radius (0 at the centre, 1 at the edge). One curve
/// for every renderer (AppKit's rings, Direct2D's and the proofs' gradient stops), so a glow is the same light on the
/// Mac, on Windows and in the proofs.
pub fn glow_falloff(u: f32) -> f32 {
    let t = (1.0 - u).clamp(0.0, 1.0);
    t * t
}

/// The falloff as gradient stops (place, share of the colour) for renderers that draw a glow as a radial gradient:
/// nine are within half a percent of the curve.
pub fn glow_stops() -> [(f32, f32); 9] {
    std::array::from_fn(|i| {
        let u = i as f32 / 8.0;
        (u, glow_falloff(u))
    })
}

/// A text style: the few the games use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub weight: Weight,
    /// Line height for wrapped text.
    pub line: f32,
    pub tabular: bool,
    pub caps: bool,
}

impl Style {
    pub(crate) const fn new(size: f32, weight: Weight, line: f32) -> Self {
        Self { size, weight, line, tabular: false, caps: false }
    }

    pub(crate) const fn figures(self) -> Self {
        Self { tabular: true, ..self }
    }

    pub(crate) fn width(self, text: &str) -> f32 {
        metrics::width(text, self.size, self.weight, self.tabular, self.caps)
    }
}

/// Caps labels (TARGET, a question's field): caption size, tracked.
const CAPS: Style = Style { size: 12.0, weight: Weight::Regular, line: 16.0, tabular: false, caps: true };
const CAPTION: Style = Style::new(12.0, Weight::Regular, 16.0);
const SMALL: Style = Style::new(13.0, Weight::Regular, 18.0);
const LABEL: Style = Style::new(14.0, Weight::Regular, 20.0);
const BUTTON: Style = Style::new(14.0, Weight::Medium, 20.0);
const BODY: Style = Style::new(15.0, Weight::Regular, 22.0);
const BODY_STRONG: Style = Style::new(15.0, Weight::Medium, 22.0);
const ROW: Style = Style::new(16.0, Weight::Regular, 24.0);
/// A game's name and a question: the title style.
const TITLE: Style = Style::new(20.0, Weight::Medium, 28.0);
/// The one large figure of a view (a target, a readout).
const FIGURE: Style = Style { size: 56.0, weight: Weight::Medium, line: 64.0, tabular: true, caps: false };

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed.
    None,
    /// Draw again.
    Redraw,
    /// Another page shows, and its panel may have another size: place it again, then draw.
    Resize,
    /// Leave the game: the way on (`Exits::done`, `Exits::skip`, "<" and Esc at the top).
    Back,
    /// The footer's left button (`Exits::dismiss`): snooze, or skip the drill.
    Dismiss,
}

/// The footer's words for leaving, set by the app: the left button (`dismiss`: "Snooze 15m", "Skip"), the right one
/// on a page with nothing left to play (`done`: "Back to note", "Done"), and the right one while a game waits to be
/// played (`skip`: "Skip to note"; None shows none, as when the left one already skips).
#[derive(Clone, Debug, PartialEq)]
pub struct Exits {
    pub dismiss: String,
    pub done: String,
    pub skip: Option<String>,
}

impl Default for Exits {
    fn default() -> Self {
        Self { dismiss: "Snooze 15m".into(), done: "Back to note".into(), skip: Some("Skip to note".into()) }
    }
}

/// The line under a game's content that fades in and out: "One away", "Not in the word list".
#[derive(Clone, Debug, PartialEq)]
struct Notice {
    text: String,
    left_ms: u32,
}

const NOTICE_MS: u32 = 1600;
/// The notice's capsule is this high.
const TOAST_H: f32 = 28.0;
const SHAKE_MS: u32 = 240;

#[derive(Clone, Debug, PartialEq)]
enum Game {
    /// Three rounds of drills: the day's, or practice.
    Run(Box<Run>),
    /// How today went, and how it is going.
    Score,
    Drills,
    Groups(super::groups::Groups),
    Lexis(super::lexis::Lexis),
    Pulse(super::pulse::Pulse),
    Chrono(super::timeline::Chrono),
    Trivia(super::trivia::Trivia),
}

/// What shows in place of the note: a page, its clock, and where the pointer and the keyboard are. One session lasts
/// for a day; `open` goes from page to page.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    place: Place,
    date: NaiveDate,
    game: Game,
    /// The game was picked on the page with all drills: "<" goes back there, not to the note.
    from_drills: bool,
    /// The last game left half played, with its time: opened again, it goes on.
    parked: Option<(Place, Game, u64)>,
    /// What was played so far; `store` is where it is kept (`games-state.json`; None keeps nothing).
    log: GamesState,
    store: Option<PathBuf>,
    /// Time played, stopped once the game is finished.
    elapsed_ms: u64,
    /// The footer's ways out.
    exits: Exits,
    /// The control under the pointer, and the one a press went down on.
    hover: Option<Action>,
    pressed: Option<Action>,
    dragging: bool,
    /// Chrono: the card the pointer holds, and how far each card still has to glide to its row.
    held: Option<timeline::Held>,
    glide: [f32; super::timeline::CARDS],
    /// The last input came from the keyboard: its cursor shows.
    keys: bool,
    /// The keyboard's place in the game (a word, a card, an answer); each game reads it its own way.
    cursor: usize,
    /// The keyboard's place on the three confidences.
    sure: usize,
    notice: Option<Notice>,
    shake_ms: u32,
}

impl Session {
    /// `place` on `date`, with what was played so far read from `store` and written back there.
    pub fn new(place: Place, date: NaiveDate, store: Option<PathBuf>) -> Self {
        let mut s = Self {
            place: Place::Drills,
            date,
            game: Game::Drills,
            from_drills: false,
            parked: None,
            log: store.as_deref().map(GamesState::load).unwrap_or_default(),
            store,
            elapsed_ms: 0,
            exits: Exits::default(),
            hover: None,
            pressed: None,
            dragging: false,
            held: None,
            glide: [0.0; super::timeline::CARDS],
            keys: false,
            cursor: 0,
            sure: 1,
            notice: None,
            shake_ms: 0,
        };
        s.open(place);
        s
    }

    /// Show `place`. A game of today that was left half played goes on where it stopped.
    pub fn open(&mut self, place: Place) {
        self.from_drills = false;
        if place == self.place && self.half_played() {
            return;
        }
        self.pause();
        if self.half_played() {
            self.parked = Some((self.place, self.game.clone(), self.elapsed_ms));
        }
        (self.place, self.elapsed_ms, self.keys, self.notice, self.shake_ms) = (place, 0, false, None, 0);
        (self.cursor, self.sure) = (0, 1);
        if let Some((_, game, elapsed)) = self.parked.take_if(|(parked, ..)| *parked == place) {
            (self.game, self.elapsed_ms) = (game, elapsed);
            return;
        }
        let date = self.date;
        self.game = match place {
            Place::Sharp => Run::daily(date, &self.log).map_or(Game::Score, |run| Game::Run(Box::new(run))),
            Place::Drills => Game::Drills,
            Place::Game(GameId::Groups) => Game::Groups(super::groups::Groups::new(date)),
            Place::Game(GameId::Lexis) => Game::Lexis(super::lexis::Lexis::new(date)),
            Place::Game(GameId::Pulse) => Game::Pulse(super::pulse::Pulse::new(date)),
            Place::Game(GameId::Chrono) => Game::Chrono(super::timeline::Chrono::new(date)),
            Place::Game(GameId::Trivia) => Game::Trivia(super::trivia::Trivia::new(date)),
            Place::Game(id) => Game::Run(Box::new(Run::practice(id, date, &self.log))),
        };
    }

    /// A game is open and not at its end.
    fn half_played(&self) -> bool {
        !matches!(self.game, Game::Score | Game::Drills) && !self.finished()
    }

    /// The footer's ways out, as the popup's step needs them now.
    pub fn set_exits(&mut self, exits: Exits) {
        self.exits = exits;
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn date(&self) -> NaiveDate {
        self.date
    }

    /// A game of the archive, once it is finished: its short result ("3/6").
    fn result(&self) -> Option<String> {
        match &self.game {
            Game::Run(_) | Game::Score | Game::Drills => None,
            Game::Groups(g) => g.result(),
            Game::Lexis(g) => g.result(),
            Game::Pulse(g) => g.result(),
            Game::Chrono(g) => g.result(),
            Game::Trivia(g) => g.result(),
        }
    }

    pub fn finished(&self) -> bool {
        match &self.game {
            Game::Run(run) => run.finished(),
            _ => self.result().is_some(),
        }
    }

    /// The header's clock: what is left of a drill's round, or the time a game took so far ("0:07", "12:40").
    fn clock(&self) -> String {
        let s = match &self.game {
            Game::Run(run) => run.left().0 as u64,
            _ => self.elapsed_ms / 1000,
        };
        format!("{}:{:02}", s / 60, s % 60)
    }

    /// The panel's size for this game.
    pub fn size(&self) -> (f32, f32) {
        (W, self.height())
    }

    fn height(&self) -> f32 {
        match &self.game {
            Game::Run(_) => run::H,
            Game::Score => score::H,
            Game::Drills => drills::H,
            Game::Groups(_) => groups::H,
            Game::Lexis(_) => lexis::H,
            Game::Pulse(_) => pulse::H,
            Game::Chrono(_) => timeline::H,
            Game::Trivia(_) => trivia::H,
        }
    }

    /// Everything to draw, and where it can be pressed.
    pub fn scene(&self) -> Scene {
        let mut s = Scene::new(W, self.height());
        self.header(&mut s);
        match &self.game {
            Game::Run(run) => self.run(&mut s, run),
            Game::Score => self.score(&mut s),
            Game::Drills => self.drills(&mut s),
            Game::Groups(g) => self.groups(&mut s, g),
            Game::Lexis(g) => self.lexis(&mut s, g),
            Game::Pulse(g) => self.pulse(&mut s, g),
            Game::Chrono(g) => self.chrono(&mut s, g),
            Game::Trivia(g) => self.trivia(&mut s, g),
        }
        self.footer(&mut s);
        s
    }

    /// "< Lexis" on the left, the clock on the right.
    fn header(&self, s: &mut Scene) {
        let (x, y) = (PAD - 6.0, PAD);
        if self.hot(Action::Back) {
            s.fill(x, y, 28.0, 28.0, 14.0, SURFACE);
        }
        s.icon(Icon::ChevronLeft, x + 5.0, y + 5.0, 18.0, if self.hot(Action::Back) { TEXT } else { TERTIARY });
        // The whole "< Name" goes back, as a title bar's back button does.
        let title = match &self.game {
            Game::Run(run) => run.drill.id().title(),
            Game::Score => "Daily Sharp",
            Game::Drills => "All drills",
            _ => match self.place {
                Place::Game(id) => id.title(),
                _ => "",
            },
        };
        s.text(title, PAD + 28.0, y, 300.0, HEADER_H, TITLE, TEXT, Align::Left);
        s.hit(x, y, 34.0 + TITLE.width(title), HEADER_H, Action::Back);
        let (right, color) = match &self.game {
            Game::Drills => return,
            Game::Score => (self.date.format("%d.%m.%Y").to_string(), TERTIARY),
            // The last ten seconds.
            Game::Run(run) if !run.answered() && run.left().0 <= 10 => (self.clock(), AMBER),
            _ => (self.clock(), TERTIARY),
        };
        s.text(right, W - PAD - 100.0, y, 100.0, HEADER_H, LABEL.figures(), color, Align::Right);
    }

    /// The footer's right button: skip while playing, the next step of a round game, the way on once finished.
    fn proceed(&self) -> Option<(&str, bool)> {
        Some(match &self.game {
            Game::Score => (self.exits.done.as_str(), true),
            Game::Drills => (self.exits.done.as_str(), false),
            Game::Run(run) if run.finished() => (if run.is_daily() { "See today" } else { "Finish" }, true),
            Game::Run(run) if run.answered() => ("Next", true),
            _ if self.finished() => ("Continue", true),
            Game::Trivia(g) if g.picked().is_some() => ("Next question", true),
            _ => (self.exits.skip.as_deref()?, false),
        })
    }

    fn footer(&self, s: &mut Scene) {
        let y = self.height() - BOTTOM - BUTTON_H;
        let (left, action) = match self.game {
            Game::Score => ("All drills", Action::Open(Place::Drills)),
            _ => (self.exits.dismiss.as_str(), Action::Dismiss),
        };
        let w = self.button_width(left);
        self.quiet_button(s, PAD, y, w, BUTTON_H, left, action, true);
        let Some((title, primary)) = self.proceed() else { return };
        let w = self.button_width(title);
        if primary {
            self.primary_button(s, W - PAD - w, y, w, BUTTON_H, title, Action::Proceed, true);
        } else {
            self.quiet_button(s, W - PAD - w, y, w, BUTTON_H, title, Action::Proceed, true);
        }
    }

    /// A button as wide as its title plus 24 pt each side.
    fn button_width(&self, title: &str) -> f32 {
        (BUTTON.width(title) + 48.0).ceil()
    }

    /// An ordinary button on glass: a quiet fill, never glass on glass.
    #[allow(clippy::too_many_arguments)]
    fn quiet_button(&self, s: &mut Scene, x: f32, y: f32, w: f32, h: f32, title: &str, action: Action, enabled: bool) {
        s.fill(x, y, w, h, h / 2.0, if enabled && self.hot(action) { SURFACE_STRONG } else { SURFACE_HOVER });
        s.text(title, x, y, w, h, BUTTON, if enabled { TEXT } else { TEXT.alpha(0.45) }, Align::Center);
        if enabled {
            s.hit(x, y, w, h, action);
        }
    }

    /// The view's one primary action: the light pill. Disabled, it is a quiet fill at 45%.
    #[allow(clippy::too_many_arguments)]
    fn primary_button(&self, s: &mut Scene, x: f32, y: f32, w: f32, h: f32, title: &str, action: Action, enabled: bool) {
        if enabled {
            s.fill(x, y, w, h, h / 2.0, if self.down(action) { ACTION.alpha(0.86) } else { ACTION });
            s.text(title, x, y, w, h, BUTTON, INK, Align::Center);
            s.hit(x, y, w, h, action);
        } else {
            s.fill(x, y, w, h, h / 2.0, SURFACE);
            s.text(title, x, y, w, h, BUTTON, TEXT.alpha(0.45), Align::Center);
        }
    }

    /// A round icon button (erase, shuffle, play).
    #[allow(clippy::too_many_arguments)]
    fn icon_button(&self, s: &mut Scene, x: f32, y: f32, size: f32, icon: Icon, action: Action, enabled: bool, outlined: bool) {
        let hot = enabled && self.hot(action);
        if hot {
            s.fill(x, y, size, size, size / 2.0, SURFACE);
        }
        if outlined {
            s.stroke(x, y, size, size, size / 2.0, 1.0, Color::rgb(dark::LINE_STRONG).alpha(if enabled { 1.0 } else { 0.5 }));
        }
        let glyph = if size >= 44.0 { 18.0 } else { 16.0 };
        let color = if !enabled { TERTIARY.alpha(0.35) } else if hot || outlined { SECONDARY } else { TERTIARY };
        s.icon(icon, x + (size - glyph) / 2.0, y + (size - glyph) / 2.0, glyph, color);
        if enabled {
            s.hit(x, y, size, size, action);
        }
    }

    /// The block that says why an answer matters: a hairline from the panel's edge, the icon, the lines. `strong`
    /// is a first line in the text colour (a milestone's name); without `lit` it is a hint in the tertiary grey.
    fn why(&self, s: &mut Scene, y: f32, icon: Icon, strong: Option<&str>, text: &str, lit: bool) {
        s.items.push(Item::Hairline { x: 0.0, y, w: W });
        if text.is_empty() && strong.is_none() {
            return;
        }
        s.icon(icon, PAD, y + 18.0, 16.0, if lit { YELLOW } else { TERTIARY });
        let (x, w) = (PAD + 28.0, INNER - 28.0);
        let mut ty = y + 16.0;
        if let Some(strong) = strong {
            s.text(strong, x, ty, w, 22.0, BODY_STRONG, TEXT, Align::Left);
            ty += 22.0;
        }
        s.paragraph(text, x, ty, w, y + WHY_H - ty, BODY, if lit { SECONDARY } else { TERTIARY }, Align::Left);
    }

    /// Round pips for a game of rounds: each is `colors[i]`, the current one white, the rest dim.
    fn pips(&self, s: &mut Scene, y: f32, total: usize, at: usize, colors: &[Color]) {
        for i in 0..total {
            let color = colors.get(i).copied().unwrap_or(if i == at { Color::white(1.0) } else { SURFACE_HOVER });
            s.fill(PAD + i as f32 * 28.0, y + 8.0, 24.0, 4.0, 2.0, color);
        }
    }

    /// The fading message, as a light capsule centred on `y`.
    fn toast(&self, s: &mut Scene, y: f32) {
        let Some(n) = &self.notice else { return };
        let fade = (n.left_ms as f32 / 200.0).min(1.0);
        let w = (SMALL.width(&n.text) + 26.0).ceil();
        let x = ((W - w) / 2.0).round();
        let top = y - TOAST_H / 2.0;
        s.fill(x, top, w, TOAST_H, TOAST_H / 2.0, ACTION.alpha(fade));
        s.text(n.text.clone(), x, top, w, TOAST_H, Style { weight: Weight::Medium, ..SMALL }, INK.alpha(fade), Align::Center);
    }

    fn hot(&self, action: Action) -> bool {
        self.hover == Some(action) && !self.keys
    }

    fn down(&self, action: Action) -> bool {
        self.pressed == Some(action)
    }

    fn say(&mut self, text: &str) {
        self.notice = Some(Notice { text: text.to_string(), left_ms: NOTICE_MS });
    }

    /// A small sideways shake for what was refused: where it is in its 240 ms.
    fn shake(&self) -> f32 {
        let t = (SHAKE_MS - self.shake_ms.min(SHAKE_MS)) as f32 / SHAKE_MS as f32;
        if self.shake_ms == 0 {
            0.0
        } else if t < 0.3 {
            -4.0
        } else if t < 0.5 {
            4.0
        } else if t < 0.7 {
            -3.0
        } else {
            2.0
        }
    }

    /// The pointer went down at (x, y).
    pub fn pointer_down(&mut self, x: f32, y: f32) -> Outcome {
        self.keys = false;
        let scene = self.scene();
        self.pressed = scene.action_at(x, y);
        self.hover = self.pressed;
        match self.pressed {
            Some(Action::Ruler) => {
                self.dragging = true;
                self.grab_ruler(x);
            }
            Some(Action::Card(row)) => self.take_card(row, y),
            _ => {}
        }
        Outcome::Redraw
    }

    /// The pointer moved (with or without a button down).
    pub fn pointer_move(&mut self, x: f32, y: f32) -> Outcome {
        if self.dragging {
            return if self.drag_ruler(x) { Outcome::Redraw } else { Outcome::None };
        }
        if self.held.is_some() {
            return if self.carry_card(y) { Outcome::Redraw } else { Outcome::None };
        }
        let over = self.scene().action_at(x, y);
        if over == self.hover && !self.keys {
            return Outcome::None;
        }
        self.keys = false;
        self.hover = over;
        Outcome::Redraw
    }

    /// The pointer left the panel.
    pub fn pointer_leave(&mut self) -> Outcome {
        if self.hover.is_none() || self.dragging || self.held.is_some() {
            return Outcome::None;
        }
        self.hover = None;
        Outcome::Redraw
    }

    /// The pointer came up at (x, y): a press counts when it comes up on what it went down on.
    pub fn pointer_up(&mut self, x: f32, y: f32) -> Outcome {
        let pressed = self.pressed.take();
        if std::mem::take(&mut self.dragging) || self.drop_card() {
            return Outcome::Redraw;
        }
        match pressed {
            Some(action) if self.scene().action_at(x, y) == Some(action) => self.act(action).max(Outcome::Redraw),
            _ => Outcome::Redraw,
        }
    }

    /// Do `action` (a press, or a key that stands for one).
    pub fn act(&mut self, action: Action) -> Outcome {
        let out = match action {
            Action::Back => self.leave(),
            Action::Dismiss => {
                self.pause();
                Outcome::Dismiss
            }
            Action::Proceed => self.go_on(),
            Action::Open(place) => self.turn_to(place),
            _ => self.play(action),
        };
        self.record();
        out
    }

    /// Go to another page from inside the panel.
    fn turn_to(&mut self, place: Place) -> Outcome {
        self.open(place);
        self.from_drills = matches!(place, Place::Game(_));
        Outcome::Resize
    }

    /// The header's "<" and Esc: to the page the game was picked on, else to the note.
    fn leave(&mut self) -> Outcome {
        if self.from_drills { self.turn_to(Place::Drills) } else { Outcome::Back }
    }

    /// The footer's right button.
    fn go_on(&mut self) -> Outcome {
        if self.finished() {
            return match &self.game {
                Game::Run(run) if run.is_daily() => self.turn_to(Place::Sharp),
                Game::Run(_) => self.turn_to(Place::Drills),
                _ => self.leave(),
            };
        }
        let moved = match &mut self.game {
            Game::Run(run) => run.next_round(self.date, &self.log),
            Game::Trivia(g) => g.next_round(),
            _ => false,
        };
        if moved {
            (self.cursor, self.sure) = (0, 1);
            Outcome::Redraw
        } else {
            Outcome::Back
        }
    }

    /// A press inside the game.
    fn play(&mut self, action: Action) -> Outcome {
        let changed = match &self.game {
            Game::Run(_) => self.run_act(action),
            Game::Score | Game::Drills => false,
            Game::Groups(_) => self.groups_act(action),
            Game::Lexis(_) => self.lexis_act(action),
            Game::Pulse(_) => self.pulse_act(action),
            Game::Chrono(_) => self.chrono_act(action),
            Game::Trivia(_) => self.trivia_act(action),
        };
        if changed { Outcome::Redraw } else { Outcome::None }
    }

    /// A key. Esc goes back to the note; Enter does the view's main action; the rest is each game's own.
    pub fn key(&mut self, key: Key, shift: bool) -> Outcome {
        if key == Key::Escape {
            return self.leave();
        }
        self.keys = true;
        let out = match &self.game {
            Game::Run(_) => self.run_key(key, shift),
            Game::Score => self.score_key(key),
            Game::Drills => self.drills_key(key),
            Game::Groups(_) => self.groups_key(key),
            Game::Lexis(_) => self.lexis_key(key),
            Game::Pulse(_) => self.pulse_key(key),
            Game::Chrono(_) => self.chrono_key(key),
            Game::Trivia(_) => self.trivia_key(key),
        };
        self.record();
        // The cursor shows from the first key on, so even an unused key draws once.
        out.max(Outcome::Redraw)
    }

    /// Enter, where a game has nothing of its own for it: the footer's primary button once there is one.
    fn enter_proceeds(&mut self) -> Outcome {
        if self.proceed().is_some_and(|p| p.1) { self.go_on() } else { Outcome::None }
    }

    /// Something is gliding to its place: the clock should come every frame until it has (about 60 times a second
    /// in place of ten).
    pub fn animating(&self) -> bool {
        self.glide.iter().any(|g| *g != 0.0)
    }

    /// Time passing (call about ten times a second while the game shows, every frame while `animating`). True when
    /// there is something new to draw.
    pub fn tick(&mut self, ms: u32) -> bool {
        let mut changed = self.settle(ms);
        if let Game::Run(run) = &mut self.game {
            changed |= run.tick(ms);
        } else if self.half_played() {
            let before = self.elapsed_ms / 1000;
            self.elapsed_ms += ms as u64;
            changed |= self.elapsed_ms / 1000 != before;
        }
        if let Some(n) = &mut self.notice {
            n.left_ms = n.left_ms.saturating_sub(ms);
            if n.left_ms == 0 {
                self.notice = None;
            }
            changed = true;
        }
        if self.shake_ms > 0 {
            self.shake_ms = self.shake_ms.saturating_sub(ms);
            changed = true;
        }
        if let Game::Pulse(g) = &mut self.game {
            changed |= g.tick(ms);
        }
        self.record();
        changed
    }

    /// The panel is going away (snoozed, or back to the note): a running round waits.
    pub fn pause(&mut self) {
        if let Game::Pulse(g) = &mut self.game {
            g.pause();
        }
        self.hover = None;
        self.pressed = None;
        self.dragging = false;
        self.held = None;
        self.glide = Default::default();
    }

    /// Write down what was just answered or finished, once.
    fn record(&mut self) {
        let written = match &mut self.game {
            Game::Run(run) => {
                let Some(round) = run.settle(self.date) else { return };
                self.log.add(round.clone());
                self.store.as_deref().map(|path| state::record_round(path, self.date, round))
            }
            _ => {
                let (Some(result), Place::Game(id)) = (self.result(), self.place) else { return };
                if !self.log.set(self.date, id, &result) {
                    return;
                }
                self.store.as_deref().map(|path| state::record(path, self.date, id, &result))
            }
        };
        if let Some(Err(e)) = written {
            eprintln!("livae: game result not saved: {e}");
        }
    }
}

impl Outcome {
    /// The stronger of two outcomes (leaving beats drawing beats nothing).
    fn max(self, other: Outcome) -> Outcome {
        let rank = |o: Outcome| match o {
            Outcome::None => 0,
            Outcome::Redraw => 1,
            Outcome::Resize => 2,
            Outcome::Back => 3,
            Outcome::Dismiss => 4,
        };
        if rank(other) > rank(self) { other } else { self }
    }
}

/// The corner of rows, tiles and cards (the menu radius), and of small keys (the control radius).
const R_MENU: f32 = tokens::radius::MENU as f32;
const R_CONTROL: f32 = tokens::radius::CONTROL as f32;
const R_PANEL: f32 = tokens::radius::PANEL as f32;

#[cfg(test)]
mod tests;
