//! The evening popup: one calm screen at a time (Mateus, 07.12.2026), the journal or tonight's game, never both, as on
//! the Mac. The panel is pure black with the window's light on its head (`crate::pane`); the journal's face is laid
//! out once in `livae_core::games::view::note` and drawn here with Direct2D by `crate::games`; games are the core's
//! `Session` on the same panel, and `livae_core::evening` says what comes first and what follows Save and the game. It
//! asks at the hour in the settings (checked every 30 s and on wake), snoozes, comes back to the front until the
//! evening is done, and edits today's entry. Entries are written by `livae_core::journal` in Vesper's format, so the
//! Obsidian file stays one journal. While Vesper still runs, Livae never asks on its own; opening it from the tray
//! still works.
//!
//! The thought is a native multi-line EDIT that never shows: it keeps the text, the keys, the undo and the input
//! methods and breaks the lines, and the panel draws what it holds (`crate::note`). The window is as high as the panel
//! can get; its region follows the panel, so the rest of it is not there.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use livae_core::evening::{self, Role, Step};
use livae_core::games;
use livae_core::games::state::GamesState;
use livae_core::games::view::note::{self as face, Face, Press};
use livae_core::games::view::{Action, Clock, Key as GameKey, Outcome, Place, Session, Sky, CORNER, TALLEST, W};
use livae_core::journal::{self as core, DoneCache, Draft, Entry, Mode, NaiveDate, Schedule, Tracker, DAY_LABELS, MIN_CHARS};
use livae_core::settings::{EveningFlow, Habit};
use livae_light::{Pane, Window};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Surface};
use crate::motion::{self, Family};
use crate::note::Note;
use crate::pane::{self, Beat, Veil, BEAT_TIMER};
use crate::{app, config, shell};

/// Air the panel keeps to the screen's edges, in DIPs.
const MARGIN: f32 = 8.0;
/// A due prompt that lost the keyboard comes back after this long (Vesper: 25 s).
const REFRONT_MS: u32 = 25_000;
/// `--journal` and test copies write here, inside the data folder, never in the vault.
const TEST_FILE: &str = "journal-test.md";
const NAG_TIMER: usize = 1;
const REFRONT_TIMER: usize = 2;
/// The note's caret blinks.
const CARET_TIMER: usize = 3;
/// A test copy's finished games, beside its `journal-test.md`: never the real `games-state.json`.
const GAMES_TEST_FILE: &str = "games-state-test.json";
/// The menu's items.
const MENU_YEAR: u32 = 1;
const MENU_HABITS: u32 = 2;
/// And from here one for each of `Place::ALL`.
const MENU_GAMES: u32 = 3;

#[derive(Default)]
struct Sched {
    tracker: Tracker,
    /// Set by `show_test`: every read and write goes to this file instead.
    test_file: Option<PathBuf>,
    done: DoneCache,
}

struct Ui {
    panel: Surface,
    note: Note,
    /// The blurred screen behind the panel and the light on its head, while it shows.
    veil: Option<Veil>,
    light: Option<Window>,
    beat: Beat,
    /// Pixels to one of the panel's points: the monitor's scale, less where the screen is too low for the panel.
    scale: f32,
    mode: Mode,
    date: NaiveDate,
    /// The day, the habit answers and the entry they edit, until Save.
    draft: Draft,
    /// The last Save failed: its path and reason.
    error: Option<String>,
    saving: bool,
    showing: bool,
    /// Where the keyboard is on the face; None: the note.
    focus: Option<Action>,
    /// The window in front before the prompt; it gets the keyboard back when the prompt closes.
    prev: HWND,
    /// The evening's games, once opened, and why one shows in place of the journal.
    game: Option<Session>,
    role: Option<Role>,
    /// What of the face is under the pointer.
    hover: Option<Action>,
    /// WM_MOUSELEAVE is asked for.
    tracking: bool,
    /// The thought has the keyboard: its caret's timer runs.
    blinking: bool,
    motion: face::Motion,
    /// The face as last drawn, for the pointer.
    laid: face::Laid,
}

thread_local! {
    static SCHED: RefCell<Sched> = RefCell::new(Sched::default());
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Runs `f` on the prompt. Re-entrant calls (Windows calling back while we hold it) are skipped.
fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.as_mut().map(f)))
}

fn habits() -> Vec<Habit> {
    config::with(|s| s.journal.habits.clone())
}

fn keys(habits: &[Habit]) -> Vec<String> {
    habits.iter().map(|h| h.key.clone()).collect()
}

fn schedule() -> Schedule {
    config::with(|s| s.journal.schedule())
}

fn flow() -> EveningFlow {
    config::with(|s| s.journal.evening)
}

/// Tonight's game, from the settings.
fn tonights_game(day: NaiveDate) -> Place {
    config::with(|s| s.journal.game.on(day))
}

/// Tonight's game is over: played to its end, left, or played anyway.
fn game_done(day: NaiveDate) -> bool {
    evening::game_done(&GamesState::load(&games_store()), day, tonights_game(day))
}

/// The journal file: the test file under `--test` or after `show_test`, else the one in the settings.
pub fn file() -> PathBuf {
    if let Some(p) = SCHED.with(|s| s.borrow().test_file.clone()) {
        return p;
    }
    if config::test_mode() {
        return config::data_dir().join(TEST_FILE);
    }
    config::with(|s| livae_core::settings::expand(&s.journal.file, &config::home()))
}

/// Where finished games are recorded: `games-state.json` in the data folder; a test copy (and anything opened with
/// `--journal`) keeps its own file, as it keeps its own journal.
fn games_store() -> PathBuf {
    let test = config::test_mode() || SCHED.with(|s| s.borrow().test_file.is_some());
    config::data_dir().join(if test { GAMES_TEST_FILE } else { games::state::FILE })
}

/// Whether `day` has a journal entry; the file is read again only when it changed.
fn done_on(day: NaiveDate) -> bool {
    let path = file();
    SCHED.with(|s| s.borrow_mut().done.get(&path, day))
}

/// The evening of `day` is over: the journal is saved, or with the game alone, the game is over.
fn evening_done(day: NaiveDate) -> bool {
    if flow().asks_journal() { done_on(day) } else { game_done(day) }
}

/// Vesper still running: it owns the evening prompt until the owner retires it.
fn vesper_running() -> bool {
    shell::running("Vesper.exe")
}

/// The journal (or a game in its place) is on screen.
pub fn showing() -> bool {
    with(|u| u.showing).unwrap_or(false)
}

/// Tonight's journal is begun and not saved, on screen or put away by a snooze. It is kept only in this process, so
/// nothing may restart Livae meanwhile.
pub fn drafting() -> bool {
    with(|u| {
        let begun = u.draft.day.is_some() || u.draft.answers.iter().any(|(_, a)| a.is_some()) || !u.note.text().trim().is_empty();
        begun && u.mode != Mode::Edit && u.date == core::day(core::now())
    })
    .unwrap_or(false)
}

fn build() -> Ui {
    let panel = Surface::new(glass::JOURNAL, None, true);
    let note = Note::new(panel.hwnd);
    Ui {
        panel,
        note,
        veil: None,
        light: None,
        beat: Beat::default(),
        scale: 1.0,
        mode: Mode::Early,
        date: core::day(core::now()),
        draft: Draft::default(),
        error: None,
        saving: false,
        showing: false,
        focus: None,
        prev: HWND::default(),
        game: None,
        role: None,
        hover: None,
        tracking: false,
        blinking: false,
        motion: face::Motion::default(),
        laid: Face::default().lay(),
    }
}

impl Ui {
    fn px(&self, dip: f32) -> i32 {
        (dip * self.scale).round() as i32
    }

    /// A message's pointer place in the panel's own points.
    fn point(&self, l: LPARAM) -> (f32, f32) {
        ((l.0 & 0xFFFF) as i16 as f32 / self.scale, ((l.0 >> 16) & 0xFFFF) as i16 as f32 / self.scale)
    }

    fn entry(&self) -> Entry {
        self.draft.entry(self.note.text())
    }

    /// The game on screen, if one is.
    fn playing(&self) -> Option<&Session> {
        self.game.as_ref().filter(|_| self.role.is_some())
    }

    /// Fill the journal for `mode`: today's entry once it is written, the kept draft after a snooze, else empty.
    fn prepare(&mut self, mode: Mode) {
        let today = core::day(core::now());
        self.mode = mode;
        self.date = today;
        self.saving = false;
        self.error = None;
        self.focus = None;
        self.hover = None;
        // A prompt opens on its first step; a game half played today goes on when it is opened again.
        if self.role.is_some() {
            self.leave_game();
        }
        if self.game.as_ref().is_some_and(|g| g.date() != today) {
            self.game = None;
        }
        let keys = keys(&habits());
        let saved = done_on(today).then(|| core::parse(&file(), today).ok().flatten().unwrap_or_default());
        if let Some(note) = self.draft.prepare(saved, today, &keys) {
            self.note.set(&note);
        }
    }

    fn dismiss_title(&self) -> String {
        self.mode.dismiss_label(config::with(|s| s.journal.snooze_min))
    }

    fn panel_focused(&self) -> bool {
        unsafe { GetFocus() == self.panel.hwnd }
    }

    /// The face as it stands.
    fn face(&self) -> Face {
        Face {
            saving: self.saving,
            error: self.error.is_some(),
            dismiss: self.dismiss_title(),
            hover: self.hover,
            focus: self.focus.filter(|_| self.panel_focused()),
            lines: self.note.lines(),
            motion: self.motion,
            ..Face::of(&self.draft, &habits(), self.note.text(), self.date)
        }
    }

    /// What the screen asks of the light.
    fn sky(&self) -> Sky {
        self.playing().map_or_else(|| face::sky(self.draft.day), Session::sky)
    }

    /// After anything changed: the light goes where the screen wants it, and whatever moves starts to.
    fn changed(&mut self) {
        let sky = self.sky();
        let mut moves = self.light.as_mut().is_some_and(|l| l.aim(sky, !motion::animations()));
        if self.role.is_some() {
            moves |= self.game.as_ref().is_some_and(Session::animating);
        } else {
            self.laid = self.face().lay();
            self.note.place(self.laid.note, self.scale);
            if !motion::animations() {
                self.motion = face::Motion::settled(self.draft.day);
            }
            let mut ahead = self.motion;
            moves |= ahead.tick(0, self.draft.day, self.laid.height);
        }
        if moves && self.showing {
            self.beat.start(self.panel.hwnd);
        }
        self.paint();
    }

    /// One step of everything that moves: the light, the face's lines or the game. The clock stops when all of it rests.
    fn step(&mut self) {
        let ms = self.beat.step();
        if ms == 0 {
            return;
        }
        let mut moves = self.light.as_mut().is_some_and(|l| l.tick(ms));
        if self.role.is_some() {
            if let Some(g) = &mut self.game {
                g.tick(ms);
                moves |= g.animating();
            }
        } else {
            moves |= self.motion.tick(ms, self.draft.day, self.laid.height);
        }
        if !moves {
            self.beat.stop(self.panel.hwnd);
        }
        self.paint();
    }

    /// The caret blinks while the thought has the keyboard, in Windows' own time.
    fn blink(&mut self) {
        let typing = self.showing && self.role.is_none() && self.note.focused();
        if typing == std::mem::replace(&mut self.blinking, typing) {
            return;
        }
        unsafe {
            let every = GetCaretBlinkTime();
            if typing && (1..u32::MAX).contains(&every) {
                SetTimer(Some(self.panel.hwnd), CARET_TIMER, every, None);
            } else {
                let _ = KillTimer(Some(self.panel.hwnd), CARET_TIMER);
            }
        }
    }

    fn paint(&mut self) {
        self.blink();
        // Nor while more input waits: a test picture takes longer to save than a letter to type.
        self.panel.busy = self.beat.running() || self.light.as_ref().is_some_and(|l| !l.at_rest()) || unsafe { GetQueueStatus(QS_INPUT | QS_POSTMESSAGE) } >> 16 != 0;
        let light = self.light.as_ref().and_then(Window::frame);
        if let Some(scene) = self.playing().map(Session::scene) {
            self.panel.draw(self.scale, |c| {
                c.solid(scene.h, CORNER);
                crate::games::draw(c, &scene, light.as_ref());
            });
        } else {
            self.laid = self.face().lay();
            let (laid, note) = (&self.laid, &self.note);
            self.panel.draw(self.scale, |c| {
                c.solid(laid.scene.h, CORNER);
                crate::games::draw(c, &laid.scene, light.as_ref());
                note.draw(c, laid.note, laid.note_arrives);
            });
        }
        if let Some(veil) = &self.veil {
            veil.fade(self.panel.frame().opacity);
        }
        // It has faded out: what stood behind it goes, and the graphics card is let go.
        if !self.showing && !self.panel.moving() {
            (self.veil, self.light) = (None, None);
        }
    }

    /// The thought changed, or its caret did.
    fn note_changed(&mut self) {
        self.note.awake();
        self.changed();
    }

    /// A press on the face. Returns what to run once the prompt is let go.
    fn press(&mut self, a: Action) -> Option<fn()> {
        match a {
            Action::Note(Press::Save) => return Some(save),
            Action::Dismiss => return Some(escape),
            // The day and the habits.
            Action::Note(p) if p.apply(&mut self.draft, &habits()) => self.changed(),
            _ => {}
        }
        None
    }

    fn set_focus(&mut self, f: Option<Action>) {
        self.focus = f;
        let to = if f.is_none() { self.note.hwnd } else { self.panel.hwnd };
        unsafe {
            if GetFocus() != to {
                let _ = SetFocus(Some(to));
            }
        }
        self.paint();
    }

    fn tab(&mut self, back: bool) {
        let next = face::tab(self.focus, self.draft.day, habits().len(), back);
        self.set_focus(next);
    }

    /// Show `place` in place of the journal. The thought, the day and the answers stay as they are, behind it; a game
    /// of today that was left unfinished goes on where it stopped.
    fn open_game(&mut self, place: Place, role: Role) {
        let today = self.date;
        match &mut self.game {
            Some(g) if g.date() == today => g.open(place),
            game => {
                let g = game.insert(Session::new(place, today, Some(games_store())));
                if !motion::animations() {
                    g.hold_still();
                }
            }
        }
        self.role = Some(role);
        self.focus = None;
        self.hover = None;
        if !config::offscreen() {
            unsafe {
                let _ = SetFocus(Some(self.panel.hwnd));
            }
        }
        self.changed();
    }

    /// The game's clock stops; the journal's face comes back, its lines arriving as when it opened.
    fn leave_game(&mut self) {
        if let Some(g) = &mut self.game {
            g.pause();
        }
        self.role = None;
        self.focus = None;
        self.motion = face::Motion::opening(self.draft.day);
    }

    /// Back to the journal, exactly as it was left.
    fn close_game(&mut self) {
        self.leave_game();
        self.changed();
        if !config::offscreen() {
            unsafe {
                let _ = SetFocus(Some(self.note.hwnd));
            }
        }
    }

    /// Keys while the face has the keyboard. Returns what to run once the prompt is let go.
    fn key(&mut self, vk: VIRTUAL_KEY) -> Option<fn()> {
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match vk {
            VK_ESCAPE => return Some(escape),
            VK_TAB => self.tab(shift),
            VK_RETURN | VK_SPACE => match self.focus {
                Some(a) => return self.press(a),
                None if vk == VK_RETURN => return Some(save),
                None => {}
            },
            VK_LEFT | VK_RIGHT => {
                if let Some(a) = face::arrow(self.focus, if vk == VK_LEFT { -1 } else { 1 }) {
                    if matches!(a, Action::Note(Press::Day(_))) {
                        self.focus = Some(a);
                    }
                    return self.press(a);
                }
            }
            _ => {}
        }
        None
    }

    /// Show the panel (and the blur behind it) on the monitor with the pointer, the keyboard in the note or the game.
    fn present(&mut self) {
        let offscreen = config::offscreen();
        if self.panel.visible() {
            // Reopened while it was still fading out: the light goes on where it stopped.
            self.showing = true;
            self.panel.enter(Family::Dusk);
            self.beat.start(self.panel.hwnd);
            self.changed();
        } else {
            let m = glass::monitor_at(glass::cursor());
            // As high as the panel can get, whatever it shows: from here on only its lower edge moves.
            let tall = TALLEST.max(self.face().tallest());
            let room = if offscreen { tall } else { (m.work.bottom - m.work.top) as f32 / m.scale - 2.0 * MARGIN };
            self.scale = m.scale * (room / tall).clamp(0.5, 1.0);
            self.note.rescale(self.scale);
            self.motion = if motion::animations() { face::Motion::opening(self.draft.day) } else { face::Motion::settled(self.draft.day) };
            // Its width breaks the thought's lines; then the face knows how many there are.
            self.note.place(self.laid.note, self.scale);
            self.laid = self.face().lay();
            self.note.place(self.laid.note, self.scale);
            let (w, h) = (self.px(W), self.px(tall));
            let (x, y) = if offscreen {
                glass::offscreen_origin()
            } else {
                // Centred as it opens, and never so low that it could grow past the screen's edge.
                let opens = self.playing().map_or(self.laid.height, |g| g.size().1);
                let centred = m.work.top + (m.work.bottom - m.work.top - self.px(opens)) / 2;
                (m.work.left + (m.work.right - m.work.left - w) / 2, centred.min(m.work.bottom - h - self.px(MARGIN)).max(m.work.top))
            };
            let fg = unsafe { GetForegroundWindow() };
            self.prev = if fg.is_invalid() || app::is_ours(fg) { HWND::default() } else { fg };
            // Blur the monitor before anything of ours is on it.
            self.veil = if offscreen { None } else { Veil::over(&m, glass::JOURNAL_VEIL) };
            self.light = Some(pane::light(Pane::Evening, W, self.scale, self.panel.hwnd, Clock::at(core::now()), self.sky()));
            self.panel.enter(Family::Dusk);
            unsafe {
                let flags = SWP_SHOWWINDOW | if offscreen { SWP_NOACTIVATE } else { SET_WINDOW_POS_FLAGS(0) };
                let _ = SetWindowPos(self.panel.hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
            }
            self.showing = true;
            self.beat.start(self.panel.hwnd);
            self.note.caret_to_end();
            self.changed();
        }
        // An offscreen check copy never takes the keyboard.
        if !offscreen {
            glass::bring_to_front(self.panel.hwnd);
            unsafe {
                let _ = SetFocus(Some(if self.role.is_some() { self.panel.hwnd } else { self.note.hwnd }));
            }
        }
        self.focus = None;
        self.nag_while_due();
        self.paint();
    }

    /// While the evening is due, the prompt comes back to the front every few minutes.
    fn nag_while_due(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), NAG_TIMER);
            if self.mode == Mode::Due {
                let every = schedule().nag.num_milliseconds().clamp(60_000, u32::MAX as i64) as u32;
                SetTimer(Some(self.panel.hwnd), NAG_TIMER, every, None);
            }
        }
    }

    fn dismiss(&mut self) {
        if !self.showing {
            return;
        }
        self.showing = false;
        // A game on screen stops its clock and fades out as it is.
        if let Some(g) = &mut self.game {
            g.pause();
        }
        self.note.pointer_up();
        self.beat.stop(self.panel.hwnd);
        unsafe {
            for timer in [NAG_TIMER, REFRONT_TIMER] {
                let _ = KillTimer(Some(self.panel.hwnd), timer);
            }
            if GetForegroundWindow() == self.panel.hwnd && IsWindow(Some(self.prev)).as_bool() {
                let _ = SetForegroundWindow(self.prev);
            }
        }
        self.panel.exit();
        self.paint();
    }

    /// Hand an input to the game and do what comes of it.
    fn game_input(&mut self, f: impl FnOnce(&mut Session) -> Outcome) {
        let Some(outcome) = self.game.as_mut().map(f) else { return };
        match outcome {
            Outcome::None => {}
            Outcome::Redraw => self.changed(),
            Outcome::Leave if self.role == Some(Role::Flow) => app::on_main(game_over),
            Outcome::Leave => self.close_game(),
        }
    }

    /// Ask for WM_MOUSELEAVE once, so a hover never stays lit after the pointer has gone.
    fn track_leave(&mut self) {
        if !self.tracking {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.panel.hwnd, dwHoverTime: 0 };
            self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
        }
    }

    /// Messages while a game shows. None: the prompt's own handling applies (painting, focus, the timers).
    fn handle_game(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_LBUTTONDOWN => {
                let (x, y) = self.point(lparam);
                unsafe {
                    SetCapture(self.panel.hwnd);
                }
                self.game_input(|g| g.pointer_down(x, y));
            }
            WM_MOUSEMOVE => {
                self.track_leave();
                let (x, y) = self.point(lparam);
                self.game_input(|g| g.pointer_move(x, y));
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(lparam);
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.game_input(|g| g.pointer_up(x, y));
            }
            WM_CAPTURECHANGED => self.game_input(Session::pointer_lost),
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.game_input(Session::pointer_leave);
            }
            WM_KEYDOWN => {
                let key = match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_RETURN => Some(GameKey::Enter),
                    VK_BACK => Some(GameKey::Backspace),
                    VK_ESCAPE => Some(GameKey::Escape),
                    VK_SPACE => Some(GameKey::Space),
                    VK_LEFT => Some(GameKey::Left),
                    VK_RIGHT => Some(GameKey::Right),
                    VK_UP => Some(GameKey::Up),
                    VK_DOWN => Some(GameKey::Down),
                    _ => None,
                };
                if let Some(key) = key {
                    self.game_input(|g| g.key(key));
                }
            }
            // Letters, figures and signs; the keys above already came as WM_KEYDOWN.
            WM_CHAR => {
                if let Some(c) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control() && *c != ' ') {
                    self.game_input(|g| g.key(GameKey::Char(c)));
                }
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {}
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// The pointer on the journal's face: the thought's text, or what lights up and can be pressed.
    fn handle_pointer(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let (x, y) = self.point(lparam);
        match msg {
            WM_LBUTTONDOWN => {
                if self.note.covers(self.laid.note, x, y) {
                    unsafe {
                        SetCapture(self.panel.hwnd);
                    }
                    self.set_focus(None);
                    self.note.pointer_down(self.laid.note, x, y, wparam.0 & 4 != 0);
                    self.note_changed();
                }
            }
            WM_MOUSEMOVE => {
                self.track_leave();
                if self.note.pointer_move(self.laid.note, x, y) {
                    self.note_changed();
                    return Some(LRESULT(0));
                }
                let over = self.laid.scene.action_at(x, y);
                if over != self.hover {
                    self.hover = over;
                    self.paint();
                }
            }
            WM_LBUTTONUP => {
                if self.note.pointer_up() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                } else if let Some(run) = self.laid.scene.action_at(x, y).and_then(|a| self.press(a)) {
                    app::on_main(run);
                }
            }
            // Alt+Tab in the middle of a drag: it ends there.
            WM_CAPTURECHANGED => {
                self.note.pointer_up();
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    self.paint();
                }
            }
            WM_MOUSEWHEEL => {
                self.note.wheel((wparam.0 >> 16) as i16 as i32);
                self.paint();
            }
            // Over the thought the pointer is a text cursor.
            WM_SETCURSOR => {
                let mut p = glass::cursor();
                let _ = unsafe { ScreenToClient(self.panel.hwnd, &mut p) };
                if !self.note.covers(self.laid.note, p.x as f32 / self.scale, p.y as f32 / self.scale) {
                    return None;
                }
                unsafe {
                    SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
                }
                return Some(LRESULT(1));
            }
            // On the thought the field's own menu (Undo, Cut, Copy, Paste); elsewhere the evening's.
            WM_CONTEXTMENU => {
                let at = if lparam.0 == -1 {
                    let mut p = POINT { x: self.px(self.laid.note.0), y: self.px(self.laid.note.1) };
                    let _ = unsafe { ClientToScreen(self.panel.hwnd, &mut p) };
                    p
                } else {
                    POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 }
                };
                let mut p = at;
                let _ = unsafe { ScreenToClient(self.panel.hwnd, &mut p) };
                if lparam.0 != -1 && self.note.covers(self.laid.note, p.x as f32 / self.scale, p.y as f32 / self.scale) {
                    self.set_focus(None);
                    let note = self.note.hwnd.0 as isize;
                    app::on_main(move || unsafe {
                        SendMessageW(HWND(note as _), WM_CONTEXTMENU, Some(WPARAM(note as usize)), Some(lparam));
                    });
                } else {
                    app::on_main(move || menu(at));
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let done = if self.role.is_some() { self.handle_game(msg, wparam, lparam) } else { self.handle_pointer(msg, wparam, lparam) };
        if done.is_some() {
            return done;
        }
        match msg {
            // While something moves, every picture asks for the next: the screen's own pace.
            WM_PAINT => {
                if self.beat.running() { self.step() } else { self.paint() }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == BEAT_TIMER => {
                self.step();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == CARET_TIMER => {
                self.paint();
                Some(LRESULT(0))
            }
            WM_COMMAND if (wparam.0 >> 16) as u32 == EN_CHANGE => {
                self.note_changed();
                Some(LRESULT(0))
            }
            WM_SETFOCUS => {
                // Activated with the note as the last focus: give it back (never while a game hides it).
                if self.focus.is_none() && self.role.is_none() {
                    let note = self.note.hwnd.0 as isize;
                    app::on_main(move || unsafe {
                        let _ = SetFocus(Some(HWND(note as _)));
                    });
                }
                self.paint();
                None
            }
            WM_KILLFOCUS => {
                self.paint();
                None
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
                unsafe {
                    if active {
                        let _ = KillTimer(Some(self.panel.hwnd), REFRONT_TIMER);
                    } else if self.showing && self.mode == Mode::Due {
                        let _ = SetTimer(Some(self.panel.hwnd), REFRONT_TIMER, REFRONT_MS, None);
                    }
                }
                None
            }
            WM_KEYDOWN => {
                if let Some(run) = self.key(VIRTUAL_KEY(wparam.0 as u16)) {
                    app::on_main(run);
                }
                Some(LRESULT(0))
            }
            WM_CHAR => Some(LRESULT(0)),
            WM_TIMER if wparam.0 == NAG_TIMER => {
                app::on_main(bring_front);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == REFRONT_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(self.panel.hwnd), REFRONT_TIMER);
                }
                if unsafe { GetForegroundWindow() } != self.panel.hwnd {
                    app::on_main(bring_front);
                }
                Some(LRESULT(0))
            }
            // Alt+F4 means what Esc means.
            WM_CLOSE => {
                app::on_main(escape);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

/// The evening's menu, where the pointer is (or from the menu key): Year view, Edit habits (the settings file) and the
/// games.
fn menu(at: POINT) {
    let Some(panel) = with(|u| (u.showing && u.role.is_none()).then_some(u.panel.hwnd)).flatten() else { return };
    let cmd = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, MENU_YEAR as usize, w!("Year view"));
        let _ = AppendMenuW(m, MF_STRING, MENU_HABITS as usize, w!("Edit habits\u{2026}"));
        for (i, place) in Place::ALL.iter().enumerate() {
            let _ = AppendMenuW(m, MF_STRING, MENU_GAMES as usize + i, &HSTRING::from(place.title()));
        }
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_LEFTBUTTON | TPM_NONOTIFY, at.x, at.y, None, panel, None);
        let _ = DestroyMenu(m);
        cmd.0 as u32
    };
    match cmd {
        // Year view and Edit habits put the prompt away first (as its left cell does).
        MENU_YEAR => {
            escape();
            crate::year::show();
        }
        MENU_HABITS => {
            escape();
            app::open_settings();
        }
        i if i >= MENU_GAMES => {
            if let Some(place) = Place::ALL.get((i - MENU_GAMES) as usize) {
                with(|u| u.open_game(*place, Role::Browse));
            }
        }
        _ => {}
    }
}

/// Window messages for the prompt and the blur behind it.
pub fn message(_hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    with(|u| u.handle(msg, wparam, lparam)).flatten()
}

/// A key in the thought's field that is the prompt's: Tab, Esc, Ctrl+Enter.
pub fn note_key(vk: VIRTUAL_KEY, shift: bool) {
    match vk {
        VK_TAB => {
            with(|u| u.tab(shift));
        }
        VK_ESCAPE => escape(),
        _ => save(),
    }
}

/// The field took or lost the keyboard, or its caret moved.
pub fn note_moved() {
    with(|u| {
        if u.role.is_none() && u.showing {
            if u.note.focused() {
                u.focus = None;
            }
            u.note.awake();
            u.paint();
        }
    });
}

/// Dynamic deadline in ms until the journal next needs checking, or `None` when disabled (0 wakeups/hr).
pub fn next_check_ms() -> Option<u32> {
    if config::test_mode() && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return None;
    }
    if !config::with(|s| s.journal.enabled) {
        return None;
    }
    let (s, now) = (schedule(), core::now());
    let done = evening_done(core::day(now));
    let secs = SCHED.with(|x| x.borrow().tracker.next_check_secs(&s, now, done));
    Some((secs * 1000.0).round().clamp(1000.0, 3_600_000.0) as u32)
}

/// On deadline and on wake: open the prompt when it is due.
pub fn check() {
    // A `--test` copy asks on its own only after `show_test`, and then only into the test file.
    if config::test_mode() && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return;
    }
    if !config::with(|s| s.journal.enabled) || showing() {
        return;
    }
    let (s, now) = (schedule(), core::now());
    if !SCHED.with(|x| x.borrow().tracker.due(&s, now, false)) {
        return;
    }
    if (!config::offscreen() && vesper_running()) || evening_done(core::day(now)) {
        return;
    }
    // Never over a break or active sleep nudge: the check after it asks.
    if crate::breaks::on_screen() || crate::sleep::showing() {
        return;
    }
    open(Mode::Due);
}

fn open(mode: Mode) {
    // Busy (a broadcast arrived in the middle of our own work): the next check asks again.
    crate::sleep::hide_for_other();
    let Ok(state) = UI.with(|u| u.try_borrow().map(|u| u.as_ref().map(|u| u.showing))) else { return };
    match state {
        Some(true) => return bring_front(),
        Some(false) => {}
        None => {
            let built = build();
            UI.with(|u| {
                if let Ok(mut slot) = u.try_borrow_mut() {
                    *slot = Some(built);
                }
            });
        }
    }
    let day = core::day(core::now());
    let first = flow().first(tonights_game(day), game_done(day));
    with(|u| {
        if !u.showing {
            u.prepare(mode);
        }
        if let Step::Game(place) = first {
            u.open_game(place, Role::Flow);
        }
        u.present();
    });
}

fn bring_front() {
    if crate::breaks::on_screen() || crate::sleep::showing() {
        return;
    }
    let Some((panel, veil, note, focus)) = with(|u| u.showing.then(|| (u.panel.hwnd, u.veil.as_ref().map(Veil::hwnd), u.note.hwnd, u.focus.is_none() && u.role.is_none()))).flatten() else { return };
    unsafe {
        if let Some(veil) = veil {
            let _ = SetWindowPos(veil, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        let _ = SetWindowPos(panel, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        if !config::offscreen() {
            glass::bring_to_front(panel);
            if focus {
                let _ = SetFocus(Some(note));
            }
        }
    }
}

/// Esc and the left cell: snooze when due, close until the hour when early, cancel an edit. On a game that is a step
/// of the evening, it leaves the game.
fn escape() {
    let Some((mode, role)) = with(|u| (u.showing && !u.saving).then_some((u.mode, u.role))).flatten() else { return };
    if role == Some(Role::Flow) {
        return game_over();
    }
    let (s, now) = (schedule(), core::now());
    SCHED.with(|x| {
        let mut x = x.borrow_mut();
        match mode {
            Mode::Due => x.tracker.snooze(&s, now),
            Mode::Early => x.tracker.close(&s, now),
            Mode::Edit => {}
        }
    });
    with(|u| u.dismiss());
    app::reschedule_journal();
    app::reschedule_breaks();
}

/// The evening's game was played to its end or left: kept, so it is not dealt again today; then the journal when it
/// follows, else the popup closes.
fn game_over() {
    let Some((day, played)) = with(|u| (u.date, u.game.as_ref().is_some_and(Session::finished))) else { return };
    if let Err(e) = games::state::record_evening(&games_store(), day, played) {
        eprintln!("livae: game not recorded: {e}");
    }
    match flow().after_game() {
        Some(Step::Journal) => {
            with(Ui::close_game);
        }
        _ => {
            if !flow().asks_journal() {
                SCHED.with(|s| s.borrow_mut().tracker.saved());
            }
            with(Ui::dismiss);
        }
    }
}

/// Save on a background thread; on failure the form stays as typed and the day stays pending. Save is quiet until the
/// entry is complete; a press then only beeps.
fn save() {
    let keys = keys(&habits());
    let Some((entry, date)) = with(|u| (u.showing && !u.saving && u.role.is_none()).then(|| (u.entry(), u.draft.date))).flatten() else { return };
    if !entry.is_complete(&keys) {
        unsafe {
            let _ = MessageBeep(MB_OK);
        }
        return;
    }
    let now = core::now();
    let snoozes = SCHED.with(|s| s.borrow().tracker.snoozes(now));
    let path = file();
    with(|u| {
        u.saving = true;
        u.error = None;
        u.changed();
    });
    std::thread::spawn(move || {
        let result = core::save(&path, &entry, snoozes, date, now).map_err(|e| format!("{}: {e}", path.display()));
        app::on_main(move || saved(result));
    });
}

fn saved(result: Result<(), String>) {
    match result {
        Ok(()) => {
            SCHED.with(|s| {
                let mut s = s.borrow_mut();
                s.tracker.saved();
                s.done.clear();
            });
            let day = core::day(core::now());
            let next = flow().after_journal(tonights_game(day), game_done(day));
            let centre = with(|u| {
                u.saving = false;
                u.draft.forget();
                // The evening is written: what follows never snoozes or nags.
                u.mode = Mode::Edit;
                u.nag_while_due();
                if let Some(Step::Game(place)) = next {
                    u.open_game(place, Role::Flow);
                    return None;
                }
                // The middle of the panel, not of its window.
                let mut at = POINT { x: u.px(W / 2.0), y: u.px(u.laid.scene.h / 2.0) };
                let _ = unsafe { ClientToScreen(u.panel.hwnd, &mut at) };
                u.dismiss();
                Some(at)
            })
            .flatten();
            if let Some(c) = centre {
                glass::toast("Saved", c);
            }
            app::reschedule_journal();
            app::reschedule_breaks();
            crate::tray::refresh();
        }
        Err(e) => {
            eprintln!("livae: journal not saved: {e}");
            with(|u| {
                u.saving = false;
                u.error = Some(e);
                u.changed();
            });
        }
    }
}

/// Start the schedule: the app checks every 30 s and on wake; one check now (as Vesper does at launch).
pub fn install() {
    check();
}

/// Open now. Before the hour it can be closed until then; once the evening is done it edits today's entry.
pub fn show() {
    let now = core::now();
    open(schedule().mode(now, evening_done(core::day(now))));
}

/// `--journal [file]`: open with every read and write in `journal-test.md` in the data folder (the fixture folder
/// under `--test`), never the vault. `fixture` seeds it (copied in unless it already lies there); none starts empty.
pub fn show_test(fixture: Option<PathBuf>) {
    let dir = config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let inside = |f: &Path| match (f.canonicalize(), dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => false,
    };
    let to = dir.join(TEST_FILE);
    let path = match fixture {
        Some(f) if inside(&f) => f,
        Some(f) => {
            if let Err(e) = std::fs::copy(&f, &to) {
                eprintln!("livae: journal fixture {} not copied: {e}", f.display());
            }
            to
        }
        None => {
            let _ = std::fs::remove_file(&to);
            to
        }
    };
    SCHED.with(|s| {
        let mut s = s.borrow_mut();
        s.test_file = Some(path);
        s.done.clear();
    });
    show();
}

/// `--game <id>` with `--journal`: the test popup opens straight on that game, as from the menu.
pub fn show_game_test(place: Place) {
    with(|u| {
        if u.showing {
            u.open_game(place, Role::Browse);
        }
    });
}

/// The snooze still running, for the capsule at the top of the screen: seconds left and whether that is the last
/// minute. None while the prompt shows, with the capsule turned off, before a snooze, and once the evening is done.
pub fn snooze_left() -> Option<(i64, bool)> {
    if !config::with(|s| s.journal.enabled && s.journal.snooze_pill) || showing() {
        return None;
    }
    // The cheap question first: most seconds of the day nothing is snoozed, and nothing else is looked at.
    let (s, now) = (schedule(), core::now());
    let left = SCHED.with(|x| x.borrow().tracker.countdown(&s, now, false))?;
    (!vesper_running() && !evening_done(core::day(now))).then_some((left, left < 60))
}

/// A click on the capsule: the snooze is over, the prompt is back at once.
pub fn open_early() {
    SCHED.with(|s| s.borrow_mut().tracker.wake());
    let now = core::now();
    if !evening_done(core::day(now)) {
        open(Mode::Due);
    }
}

/// Since when today's evening has been due and not done (the tray menu's "Journal waits since 20:00"); None while
/// it is off, early, done, or Vesper still runs.
pub fn waiting_since() -> Option<core::NaiveTime> {
    if !config::with(|s| s.journal.enabled) {
        return None;
    }
    let now = core::now();
    let since = schedule().waiting_since(now, evening_done(core::day(now)))?;
    (!vesper_running()).then_some(since)
}

/// One line for the menu: "Opens at 20:00", "Snoozed until 20:15", "Due now", "Done today", "Vesper is running".
pub fn status_line() -> String {
    if !config::with(|s| s.journal.enabled) {
        return "Journal off".into();
    }
    if vesper_running() {
        return "Vesper is running".into();
    }
    let now = core::now();
    let done = evening_done(core::day(now));
    SCHED.with(|s| s.borrow().tracker.status(&schedule(), now, done))
}

/// `--dump` waits for this: everything has arrived.
pub fn settled() -> bool {
    with(|u| !u.beat.running() && u.light.as_ref().is_some_and(Window::at_rest)).unwrap_or(false)
}

/// `--dump`: what the prompt shows, top to bottom, and where its windows are.
pub fn dump() -> String {
    let path = file();
    let status = status_line();
    with(|u| {
        u.paint();
        let mut s = String::new();
        let rect = |h: HWND| {
            if h.is_invalid() || !unsafe { IsWindowVisible(h) }.as_bool() {
                return "hidden".to_string();
            }
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(h, &mut r) };
            format!("{} {} {} {}", r.left, r.top, r.right - r.left, r.bottom - r.top)
        };
        let entry = u.entry();
        let _ = writeln!(s, "panel journal");
        let _ = writeln!(s, "file {}", path.display());
        let _ = writeln!(s, "mode {:?}", u.mode);
        let _ = writeln!(s, "evening {:?} game {}", flow(), tonights_game(u.date).id());
        let _ = writeln!(s, "window {}", rect(u.panel.hwnd));
        let _ = writeln!(s, "note-box {:?}", u.laid.note);
        let _ = writeln!(s, "note-lines {}", u.note.lines());
        let _ = writeln!(s, "veil {}", u.veil.as_ref().map_or("none".into(), |v| rect(v.hwnd())));
        let _ = writeln!(s, "light {}", u.light.as_ref().map_or("none".into(), Window::describe));
        let _ = writeln!(s, "scale {}", u.scale);
        let _ = writeln!(s, "date {}", core::date_label(u.date));
        let ratings: Vec<String> = DAY_LABELS.iter().enumerate().map(|(i, l)| if u.draft.day == Some(i) { format!("[{l}]") } else { l.to_string() }).collect();
        let _ = writeln!(s, "ratings {}", ratings.join(" "));
        if let Some(g) = u.playing() {
            let (w, h) = g.size();
            let _ = writeln!(s, "view game {} {w}x{h} {:?}", g.place().id(), u.role);
            for text in g.scene().texts() {
                let _ = writeln!(s, "game-text {text}");
            }
        } else {
            let _ = writeln!(s, "view note {}x{}", W, u.laid.scene.h);
        }
        if entry.note.is_empty() {
            let _ = writeln!(s, "note (placeholder) {}", face::PLACEHOLDER);
        } else {
            let _ = writeln!(s, "note {:?}", entry.note);
        }
        let _ = writeln!(s, "meter {} / {MIN_CHARS}", entry.note_len().min(MIN_CHARS));
        for h in habits() {
            let answer = match u.draft.answer(&h.key) {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unanswered",
            };
            let _ = writeln!(s, "habit {}\t{answer}", h.label);
        }
        let _ = writeln!(s, "dismiss {}", u.dismiss_title());
        let state = if u.saving { "saving" } else if entry.is_complete(&keys(&habits())) { "ready" } else { "quiet" };
        let _ = writeln!(s, "save {state}");
        let _ = writeln!(s, "error {}", u.error.as_deref().map_or("-".to_string(), |e| format!("{} ({e})", face::ERROR_TEXT)));
        let _ = writeln!(s, "keyboard {:?}", u.focus);
        let _ = writeln!(s, "status {status}");
        s
    })
    .unwrap_or_default()
}
