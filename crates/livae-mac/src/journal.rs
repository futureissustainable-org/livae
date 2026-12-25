//! The evening popup: one calm screen at a time (Mateus, 07.12.2026), the journal or tonight's game, never both. The
//! panel is pure black with the window's light on its head (`crate::pane::Stage`); the journal's face is laid out once
//! in `livae_core::games::view::note` and drawn here on the stage's `Canvas`; the thought is AppKit's own text view on
//! the place the core gives it. Games are the core's `Session` on the same canvas; `livae_core::evening` says what
//! comes first and what follows Save and the game. It asks at the hour set in Settings (checked every 30 s and on
//! wake), snoozes, comes back to the front until the evening is done, and edits today's entry. Entries are written by
//! `livae_core::journal` in Vesper's exact format, so a Vesper journal stays one file. While Vesper still runs, Livae
//! never asks on its own; opening it by hand still works.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use block2::RcBlock;
use livae_core::evening::{self, Role, Step};
use livae_core::games;
use livae_core::games::state::GamesState;
use livae_core::games::view::note::{self as face, Face, Press};
use livae_core::games::view::{Action, Clock, Key as GameKey, Outcome, Place, Session, Sky, TALLEST, W};
use livae_core::journal::{self as core, Draft, Entry, Mode, NaiveDate, NaiveDateTime, Schedule, Tracker};
use livae_core::settings::EveningFlow;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBeep, NSBorderType, NSEvent, NSEventMask, NSEventModifierFlags, NSFontAttributeName, NSForegroundColorAttributeName,
    NSKernAttributeName, NSMenu, NSMenuItem, NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSResponder, NSRunningApplication, NSScrollView, NSTextDelegate,
    NSTextInputClient, NSTextView, NSTextViewDelegate, NSView, NSWindow, NSWindowDelegate, NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace, NSWorkspaceDidWakeNotification,
};
use objc2_foundation::{ns_string, MainThreadMarker, NSDictionary, NSNotification, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString, NSTimer};

use crate::config::{self, Habit};
use crate::games::Pointer;
use crate::pane::{panel_like, rect, screen_frames, veil, Stage};
use crate::ui::{self, TERTIARY, TEXT};

/// Livae Sans rises 1.015 and falls 0.315 of its size: the lines of the thought stand in the middle of theirs.
const NOTE_DROP: f64 = (face::NOTE_LINE as f64 - 1.33 * face::NOTE_SIZE as f64) / 2.0;
/// A due prompt that lost the keyboard comes back after this many seconds (Vesper: 25).
const REFRONT_S: i64 = 25;
/// Test runs and `--journal` write here, inside `config::support_dir()`, never in the vault.
const TEST_FILE: &str = "journal-test.md";
/// A test copy's finished games, beside its `journal-test.md`: never the real `games-state.json`.
const GAMES_TEST_FILE: &str = "games-state-test.json";
/// The evening menu's items, by tag; from `MENU_GAMES` one for each of `Place::ALL`.
const MENU_YEAR: isize = 1;
const MENU_HABITS: isize = 2;
const MENU_GAMES: isize = 3;

/// For the menu bar: ✷ pending, ✦ done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalState {
    Pending,
    Done,
    Off,
}

#[derive(Default)]
struct Sched {
    tracker: Tracker,
    /// Set by `show_test`: every read and write goes to this file instead.
    test_file: Option<PathBuf>,
    /// The last look at the file: whether that day had an entry.
    done: core::DoneCache,
    listener: Option<fn()>,
}

struct Ui {
    backdrop: Retained<NSPanel>,
    window: Retained<Prompt>,
    /// The black panel: its light, and the canvas the face and the games are drawn on.
    stage: Stage,
    /// The thought's text view, on the canvas; hidden while a game shows, so nothing typed is lost.
    scroll: Retained<NSScrollView>,
    note: Retained<NSTextView>,
    placeholder: Retained<objc2_app_kit::NSTextField>,
    /// The evening's games, once opened, and why one shows in place of the journal.
    session: RefCell<Option<Session>>,
    role: Cell<Option<Role>>,
    mode: Cell<Mode>,
    /// The day, the habit answers and the entry they edit, until Save.
    draft: RefCell<Draft>,
    error: Cell<bool>,
    /// Under the pointer on the face, and where the keyboard is when the face has it (None: the note).
    hover: Cell<Option<Action>>,
    focus: Cell<Option<Action>>,
    saving: Cell<bool>,
    showing: Cell<bool>,
    /// The face's own motion, and the height it settles at.
    motion: Cell<face::Motion>,
    height: Cell<f32>,
    /// Changes on every open and close, so late callbacks can tell they are stale.
    ticket: Cell<u64>,
    nag: RefCell<Option<Retained<NSTimer>>>,
    _monitor: Option<Retained<AnyObject>>,
}

thread_local! {
    static SCHED: RefCell<Sched> = RefCell::new(Sched::default());
    /// Built once, then only ever borrowed shared, so AppKit callbacks may re-enter safely.
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static TARGET: OnceCell<Retained<Target>> = const { OnceCell::new() };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&Ui) -> R) -> Option<R> {
    UI.with(|u| u.borrow().as_ref().map(f))
}

fn habits() -> Vec<Habit> {
    config::get().journal.habits
}

fn keys(habits: &[Habit]) -> Vec<String> {
    habits.iter().map(|h| h.key.clone()).collect()
}

fn flow() -> EveningFlow {
    config::get().journal.evening
}

/// Tonight's game, from Settings.
fn tonights_game(day: NaiveDate) -> Place {
    config::get().journal.game.on(day)
}

/// Tonight's game is over: played to its end, left, or played anyway.
fn game_done(day: NaiveDate) -> bool {
    evening::game_done(&GamesState::load(&games_store()), day, tonights_game(day))
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeJournalTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSTextDelegate for Target {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, _n: &NSNotification) {
            with_ui(Ui::changed);
        }
    }

    unsafe impl NSTextViewDelegate for Target {}

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _n: &NSNotification) {
            resigned();
        }
    }

    impl Target {
        #[unsafe(method(menuPicked:))]
        fn menu_picked(&self, sender: Option<&AnyObject>) {
            let Some(tag) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|m| m.tag()) else { return };
            // After the menu has closed.
            dispatch2::DispatchQueue::main().exec_async(move || picked(tag));
        }

        #[unsafe(method(wake:))]
        fn wake(&self, _n: &NSNotification) {
            check();
        }
    }
);

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.get_or_init(|| {
            let this = Target::alloc(mtm).set_ivars(());
            unsafe { msg_send![super(this), init] }
        })
        .clone()
    })
}

define_class!(
    /// The prompt. Non-activating like the launcher, so it takes the keyboard without pulling Livae to the
    /// front, and the app you were in has it back when the prompt closes.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeJournalPanel"]
    struct Prompt;

    impl Prompt {
        /// Never in an offscreen test copy: it must not take the owner's typing.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            !crate::app::offscreen()
        }

        /// An accessory app has no Edit menu: ⌘A/C/V/X/Z are routed to the text by hand, as panel.rs does.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            let flags = event.modifierFlags();
            let mut handled = false;
            if flags.contains(NSEventModifierFlags::Command) {
                let key = event.charactersIgnoringModifiers().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
                let edit = match key.as_str() {
                    "a" => Some(sel!(selectAll:)),
                    "c" => Some(sel!(copy:)),
                    "x" => Some(sel!(cut:)),
                    "v" => Some(sel!(paste:)),
                    "z" if flags.contains(NSEventModifierFlags::Shift) => Some(sel!(redo:)),
                    "z" => Some(sel!(undo:)),
                    _ => None,
                };
                if let Some(action) = edit {
                    let app = NSApplication::sharedApplication(self.mtm());
                    handled = unsafe { app.sendAction_to_from(action, None, Some(&**self as &AnyObject)) };
                }
            }
            handled || unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

fn regular(size: f64) -> Retained<objc2_app_kit::NSFont> {
    crate::font::regular(size)
}

/// The thought's lines, `NOTE_LINE` apart (the space a line lacks to it is added under it).
fn note_paragraph() -> Retained<NSMutableParagraphStyle> {
    let font = regular(face::NOTE_SIZE as f64);
    let para = NSMutableParagraphStyle::new();
    para.setLineSpacing((face::NOTE_LINE as f64 - (font.ascender() - font.descender() + font.leading())).max(0.0));
    para
}

fn note_attributes() -> Retained<NSDictionary<NSString, AnyObject>> {
    let font = regular(face::NOTE_SIZE as f64);
    let para = note_paragraph();
    let color = ui::rgb(TEXT);
    let kern = NSNumber::new_f64((face::NOTE_TRACK * face::NOTE_SIZE) as f64);
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName, NSParagraphStyleAttributeName, NSKernAttributeName] };
    let values: [&AnyObject; 4] = [&color, &font, &para, &kern];
    NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values)
}

fn same(a: &AnyObject, b: &AnyObject) -> bool {
    std::ptr::eq(a, b)
}

/// What a key press in the prompt does.
enum Key {
    /// A key for the game on screen.
    Game(GameKey),
    /// A key nothing on screen uses: swallowed, so it never types into the hidden note or beeps.
    Swallow,
    Escape,
    Save,
    Tab(bool),
    /// Space or Return on the face's control with the keyboard.
    Press(Action),
    /// Left or Right on the face's control with the keyboard.
    Step(isize),
}

impl Ui {
    fn entry(&self) -> Entry {
        self.draft.borrow().entry(self.note.string().to_string())
    }

    fn in_game(&self) -> bool {
        self.role.get().is_some()
    }

    fn set_note(&self, text: &str) {
        self.note.setString(&NSString::from_str(text));
        if let Some(storage) = unsafe { self.note.textStorage() } {
            unsafe { storage.setAttributes_range(Some(&note_attributes()), NSRange::new(0, storage.length())) };
        }
        if let Some(undo) = self.note.undoManager() {
            undo.removeAllActions();
        }
    }

    /// Fill the journal for `mode`: today's entry when editing, the kept draft after a snooze, else empty.
    fn prepare(&self, mode: Mode, now: NaiveDateTime) {
        let today = core::day(now);
        self.mode.set(mode);
        self.saving.set(false);
        self.error.set(false);
        self.stage.canvas.setToolTip(None);
        self.focus.set(None);
        self.hover.set(None);
        // A prompt opens on its first step; a game half played today goes on when it is opened again.
        if self.in_game() {
            self.leave_game();
        }
        if self.session.borrow().as_ref().is_some_and(|g| g.date() != today) {
            *self.session.borrow_mut() = None;
        }
        let keys = keys(&habits());
        let saved = done_on(today).then(|| core::parse(&file(), today).ok().flatten().unwrap_or_default());
        if let Some(note) = self.draft.borrow_mut().prepare(saved, today, &keys) {
            self.set_note(&note);
        }
    }

    fn dismiss_title(&self) -> String {
        self.mode.get().dismiss_label(config::get().journal.snooze_min)
    }

    /// How many lines the thought takes in its text view.
    fn lines(&self) -> usize {
        let laid = unsafe { self.note.layoutManager() }.zip(unsafe { self.note.textContainer() });
        let Some((layout, container)) = laid else { return 1 };
        layout.ensureLayoutForTextContainer(&container);
        let bottom = |r: NSRect| r.origin.y + r.size.height;
        // An empty last line has a rectangle of its own.
        let h = bottom(layout.usedRectForTextContainer(&container)).max(bottom(layout.extraLineFragmentRect()));
        ((h / face::NOTE_LINE as f64).round() as usize).max(1)
    }

    /// The face as it stands.
    fn face(&self) -> Face {
        Face {
            saving: self.saving.get(),
            error: self.error.get(),
            dismiss: self.dismiss_title(),
            hover: self.hover.get(),
            focus: self.focus.get().filter(|_| self.stage.canvas.focused()),
            lines: self.lines(),
            motion: self.motion.get(),
            ..Face::of(&self.draft.borrow(), &habits(), self.note.string().to_string(), self.draft.borrow().date)
        }
    }

    /// What the screen asks of the light.
    fn sky(&self) -> Sky {
        if self.in_game()
            && let Some(g) = self.session.borrow().as_ref()
        {
            return g.sky();
        }
        face::sky(self.draft.borrow().day)
    }

    /// After anything changed: the light goes where the screen wants it, and whatever moves starts to.
    fn changed(&self) {
        let mut moves = self.stage.aim(self.sky());
        if self.in_game() {
            moves |= self.session.borrow().as_ref().is_some_and(Session::animating);
        } else {
            let day = self.draft.borrow().day;
            if crate::motion::reduce() {
                self.motion.set(face::Motion::settled(day));
            }
            self.height.set(self.face().lay().height);
            moves |= self.motion.get().tick(0, day, self.height.get());
        }
        if moves && self.showing.get() {
            self.stage.start();
        }
        self.draw();
    }

    /// One frame of everything that moves: the light, the face's lines or the game. The clock stops when all of it rests.
    fn step(&self) {
        let (ms, mut moves) = self.stage.step();
        if ms == 0 {
            return;
        }
        if self.in_game() {
            if let Some(g) = self.session.borrow_mut().as_mut() {
                g.tick(ms);
                moves |= g.animating();
            }
        } else {
            let mut motion = self.motion.get();
            moves |= motion.tick(ms, self.draft.borrow().day, self.height.get());
            self.motion.set(motion);
        }
        if !moves {
            self.stage.stop();
        }
        self.draw();
    }

    /// Draw the face with the thought on it, or the game, the panel as high as what it shows.
    fn draw(&self) {
        self.scroll.setHidden(self.in_game());
        if self.in_game() {
            self.placeholder.setHidden(true);
            let scene = self.session.borrow().as_ref().map(Session::scene);
            if let Some(scene) = scene {
                self.stage.show(&self.window, scene);
            }
            return;
        }
        let laid = self.face().lay();
        self.height.set(laid.height);
        let (x, y, w, h) = laid.note;
        let (share, below) = laid.note_arrives;
        let top = (y + below) as f64 + NOTE_DROP;
        self.scroll.setFrame(rect(x as f64, top, w as f64, h as f64));
        self.scroll.setAlphaValue(share as f64);
        self.placeholder.setFrame(rect(x as f64 - 2.0, top, w as f64 + 4.0, face::NOTE_LINE as f64));
        self.placeholder.setAlphaValue(share as f64);
        self.placeholder.setHidden(self.note.string().length() > 0);
        self.stage.show(&self.window, laid.scene);
    }

    fn press(&self, a: Action) {
        match a {
            Action::Note(Press::Save) => {
                dispatch2::DispatchQueue::main().exec_async(save);
            }
            Action::Dismiss => {
                dispatch2::DispatchQueue::main().exec_async(escape);
            }
            // The day and the habits.
            Action::Note(p) => {
                let changed = p.apply(&mut self.draft.borrow_mut(), &habits());
                if changed {
                    self.changed();
                }
            }
            _ => {}
        }
    }

    fn pointer(&self, p: Pointer) {
        if self.in_game() { self.game_pointer(p) } else { self.face_pointer(p) }
    }

    /// The pointer on the face: what is under it lights up; a click presses it, the other button opens the menu.
    fn face_pointer(&self, p: Pointer) {
        let at = |x: f32, y: f32| self.stage.canvas.action_at(x, y);
        match p {
            Pointer::Move(x, y) | Pointer::Down(x, y) => {
                let over = at(x, y);
                if over != self.hover.get() {
                    self.hover.set(over);
                    self.changed();
                }
            }
            Pointer::Up(x, y) => {
                if let Some(a) = at(x, y) {
                    self.press(a);
                }
            }
            Pointer::Leave => {
                if self.hover.take().is_some() {
                    self.changed();
                }
            }
            Pointer::Menu(x, y) => self.menu(x, y),
            Pointer::Focus => self.changed(),
        }
    }

    /// The evening's menu at the pointer: Year view, Edit habits and the games.
    fn menu(&self, x: f32, y: f32) {
        let mtm = MainThreadMarker::new().unwrap();
        let menu = NSMenu::new(mtm);
        let t = target(mtm);
        let t: &AnyObject = &t;
        let games = Place::ALL.iter().enumerate().map(|(i, p)| (p.title(), MENU_GAMES + i as isize));
        for (title, tag) in [("Year view", MENU_YEAR), ("Edit habits…", MENU_HABITS)].into_iter().chain(games) {
            let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(sel!(menuPicked:)), ns_string!("")) };
            unsafe { item.setTarget(Some(t)) };
            item.setTag(tag);
            menu.addItem(&item);
        }
        let view: &NSView = &self.stage.canvas;
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(x as f64, y as f64), Some(view));
    }

    /// Show `place` in place of the journal. The thought, the day and the answers stay as they are, behind it; a game
    /// of today that was left unfinished goes on where it stopped.
    fn open_game(&self, place: Place, role: Role) {
        let today = core::day(core::now());
        match &mut *self.session.borrow_mut() {
            Some(g) if g.date() == today => g.open(place),
            session => {
                let g = session.insert(Session::new(place, today, Some(games_store())));
                if crate::motion::reduce() {
                    g.hold_still();
                }
            }
        }
        self.role.set(Some(role));
        self.hover.set(None);
        self.stage.canvas.take_clicks(true);
        let view: &NSResponder = &self.stage.canvas;
        self.window.makeFirstResponder(Some(view));
        self.changed();
    }

    /// The pointer on the game.
    fn game_pointer(&self, p: Pointer) {
        let outcome = {
            let mut session = self.session.borrow_mut();
            let Some(g) = session.as_mut() else { return };
            match p {
                Pointer::Down(x, y) => g.pointer_down(x, y),
                Pointer::Move(x, y) => g.pointer_move(x, y),
                Pointer::Up(x, y) => g.pointer_up(x, y),
                Pointer::Leave => g.pointer_leave(),
                Pointer::Menu(..) | Pointer::Focus => Outcome::None,
            }
        };
        self.after_game(outcome);
    }

    fn game_key(&self, key: GameKey) {
        let outcome = self.session.borrow_mut().as_mut().map_or(Outcome::None, |g| g.key(key));
        self.after_game(outcome);
    }

    /// What an input to the game came to.
    fn after_game(&self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::Redraw => self.changed(),
            Outcome::Leave if self.role.get() == Some(Role::Flow) => {
                dispatch2::DispatchQueue::main().exec_async(game_over);
            }
            Outcome::Leave => self.close_game(),
        }
    }

    /// The game's clock stops; the journal's face comes back, its lines arriving as when it opened.
    fn leave_game(&self) {
        if let Some(g) = self.session.borrow_mut().as_mut() {
            g.pause();
        }
        self.role.set(None);
        self.stage.canvas.take_clicks(false);
        self.motion.set(face::Motion::opening(self.draft.borrow().day));
    }

    /// The journal, exactly as it was left.
    fn close_game(&self) {
        self.leave_game();
        self.changed();
        let note: &NSResponder = &self.note;
        self.window.makeFirstResponder(Some(note));
    }

    fn present(&self, mtm: MainThreadMarker) {
        let (frame, visible) = screen_frames(mtm);
        self.backdrop.setFrame_display(frame, false);
        unsafe { self.backdrop.addChildWindow_ordered(&self.window, NSWindowOrderingMode::Above) };
        self.showing.set(true);
        self.ticket.set(self.ticket.get() + 1);
        let was = crate::motion::shown(&self.window);
        if !was {
            // As high as the panel can get, whatever it shows: from here on only its lower edge moves.
            let day = self.draft.borrow().day;
            self.motion.set(if crate::motion::reduce() { face::Motion::settled(day) } else { face::Motion::opening(day) });
            let face = self.face();
            let opens = self.session.borrow().as_ref().filter(|_| self.in_game()).map_or_else(|| face.lay().height, |g| g.size().1);
            self.stage.place(&self.window, visible, opens, TALLEST.max(face.tallest()));
            let scale = self.window.screen().map_or(self.window.backingScaleFactor(), |s| s.backingScaleFactor());
            self.stage.light_up(livae_light::Pane::Evening, scale, Clock::at(core::now()), self.sky(), || {
                dispatch2::DispatchQueue::main().exec_async(|| {
                    with_ui(|u| u.stage.picture());
                });
            });
            self.stage.start();
        }
        self.changed();
        self.backdrop.orderFrontRegardless();
        ui::test_backdrop(&self.backdrop);
        if crate::app::offscreen() {
            self.window.orderFrontRegardless();
        } else {
            self.window.makeKeyAndOrderFront(None);
        }
        if !was {
            crate::motion::show_passthrough(&self.backdrop, crate::motion::Kind::Fade);
            // The black fades in where it stands; what is on it arrives by itself.
            crate::motion::show(&self.window, crate::motion::Kind::Fade);
        }
        let first: &NSResponder = if self.in_game() { &self.stage.canvas } else { &self.note };
        self.window.makeFirstResponder(Some(first));
        if !self.in_game() {
            let end = NSRange::new(self.note.string().length(), 0);
            self.note.setSelectedRange(end);
            self.note.scrollRangeToVisible(end);
        }
        self.nag_while_due();
    }

    /// While the evening is due, the prompt comes back to the front every few minutes.
    fn nag_while_due(&self) {
        if let Some(old) = self.nag.take() {
            old.invalidate();
        }
        if self.mode.get() == Mode::Due {
            let every = schedule().nag.num_seconds() as f64;
            let block = RcBlock::new(|_t: NonNull<NSTimer>| bring_front());
            *self.nag.borrow_mut() = Some(unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(every, true, &block) });
        }
    }

    fn dismiss(&self) {
        self.showing.set(false);
        self.ticket.set(self.ticket.get() + 1);
        if let Some(t) = self.nag.take() {
            t.invalidate();
        }
        // A game on screen stops its clock and fades out as it is; then the graphics card is let go.
        if let Some(g) = self.session.borrow_mut().as_mut() {
            g.pause();
        }
        self.stage.stop();
        self.backdrop.removeChildWindow(&self.window);
        crate::motion::hide_then(&self.window, crate::motion::Kind::Bloom, || {
            with_ui(|u| {
                if !u.showing.get() {
                    u.stage.light_off();
                }
            });
        });
        crate::motion::hide(&self.backdrop, crate::motion::Kind::Fade);
    }

    /// Tab: the note, the day, each habit, the left cell, Save.
    fn tab(&self, back: bool) {
        let at = if self.stage.canvas.focused() { self.focus.get() } else { None };
        let next = face::tab(at, self.draft.borrow().day, habits().len(), back);
        self.focus.set(next);
        let view: &NSResponder = if next.is_some() { &self.stage.canvas } else { &self.note };
        self.window.makeFirstResponder(Some(view));
        self.changed();
    }

    /// Left and Right: along the day's words, or Yes and No on a habit.
    fn arrow(&self, by: isize) {
        let Some(a) = face::arrow(self.focus.get(), by) else { return };
        if matches!(a, Action::Note(Press::Day(_))) {
            self.focus.set(Some(a));
        }
        self.press(a);
    }

    fn key(&self, ev: &NSEvent, mtm: MainThreadMarker) -> Option<Key> {
        let ours = ev.window(mtm).is_some_and(|w| same(&w, &self.window));
        if !self.showing.get() || !ours {
            return None;
        }
        let flags = ev.modifierFlags();
        let cmd = flags.contains(NSEventModifierFlags::Command);
        let shift = flags.contains(NSEventModifierFlags::Shift);
        let other = flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option);
        // A game on screen takes every key (the note behind it must not be typed into); ⌘ shortcuts pass.
        if self.in_game() {
            if cmd {
                return None;
            }
            let key = match ev.keyCode() {
                36 | 76 => Some(GameKey::Enter),
                51 => Some(GameKey::Backspace),
                53 => Some(GameKey::Escape),
                49 => Some(GameKey::Space),
                123 => Some(GameKey::Left),
                124 => Some(GameKey::Right),
                125 => Some(GameKey::Down),
                126 => Some(GameKey::Up),
                48 => None,
                _ => ev.charactersIgnoringModifiers().and_then(|s| s.to_string().chars().next()).filter(|c| !c.is_control() && *c != ' ' && !other).map(GameKey::Char),
            };
            return Some(key.map_or(Key::Swallow, Key::Game));
        }
        let focus = self.window.firstResponder();
        let focus: Option<&AnyObject> = focus.as_deref().map(|r| r as &AnyObject);
        let in_note = focus.is_some_and(|f| same(f, &self.note));
        if in_note && self.note.hasMarkedText() {
            return None; // an accent or IME composition owns Esc, Return and Tab
        }
        let on_face = self.stage.canvas.focused().then(|| self.focus.get()).flatten();
        match ev.keyCode() {
            53 => Some(Key::Escape),
            48 if !cmd && !other => Some(Key::Tab(shift)),
            // Return and Enter save from the note with ⌘; on the face they press what has the keyboard.
            36 | 76 if in_note && cmd => Some(Key::Save),
            36 | 76 if !in_note && !cmd => Some(on_face.map_or(Key::Save, Key::Press)),
            49 if !in_note && !cmd => Some(on_face.map_or(Key::Swallow, Key::Press)),
            123 if !in_note && !cmd => Some(Key::Step(-1)),
            124 if !in_note && !cmd => Some(Key::Step(1)),
            _ if !in_note && !cmd => Some(Key::Swallow),
            _ => None,
        }
    }
}

fn build(mtm: MainThreadMarker) -> Ui {
    let target = target(mtm);
    let start = rect(0.0, 0.0, W as f64, 400.0);
    let backdrop = veil(mtm);
    let this = Prompt::alloc(mtm).set_ivars(());
    let window: Retained<Prompt> = unsafe {
        msg_send![super(this), initWithContentRect: start,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered, defer: false]
    };
    panel_like(&window);
    window.setHidesOnDeactivate(false);
    // A see-through window lets clicks fall through to the app behind; take every click (panel.rs).
    window.setIgnoresMouseEvents(false);
    window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    let stage = Stage::new(mtm, W, pointer, false, || {
        with_ui(Ui::step);
    });
    window.setContentView(Some(&stage.root));
    stage.canvas.setAccessibilityLabel(Some(ns_string!("Today's journal")));

    // The thought: open on the black, no box; the placeholder behind the text view (which draws no background), so a
    // click on it still lands in the note.
    let placeholder = ui::label(mtm, face::NOTE_SIZE as f64, TERTIARY);
    placeholder.setFont(Some(&regular(face::NOTE_SIZE as f64)));
    placeholder.setStringValue(&NSString::from_str(face::PLACEHOLDER));
    stage.canvas.addSubview(&placeholder);
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    stage.canvas.addSubview(&scroll);
    // As wide as the thought from the start: its width breaks the lines the first height is counted from.
    let (x, y, w, h) = Face::default().lay().note;
    scroll.setFrame(rect(x as f64, y as f64, w as f64, h as f64));
    let note = scroll.documentView().and_then(|d| d.downcast::<NSTextView>().ok()).expect("scrollable text view");
    note.setDrawsBackground(false);
    note.setRichText(false);
    note.setAllowsUndo(true);
    note.setFont(Some(&regular(face::NOTE_SIZE as f64)));
    note.setTextColor(Some(&ui::rgb(TEXT)));
    note.setInsertionPointColor(Some(&ui::rgb(TEXT)));
    note.setTextContainerInset(NSSize::new(0.0, 0.0));
    if let Some(c) = unsafe { note.textContainer() } {
        c.setLineFragmentPadding(0.0);
    }
    unsafe { note.setTypingAttributes(&note_attributes()) };
    note.setDefaultParagraphStyle(Some(&note_paragraph()));
    note.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    note.setAccessibilityLabel(Some(ns_string!("Today's note")));

    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        if key_down(ev) { std::ptr::null_mut() } else { event.as_ptr() }
    });
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };

    Ui {
        backdrop,
        window,
        stage,
        scroll,
        note,
        placeholder,
        session: RefCell::new(None),
        role: Cell::new(None),
        mode: Cell::new(Mode::Early),
        draft: RefCell::new(Draft::default()),
        error: Cell::new(false),
        hover: Cell::new(None),
        focus: Cell::new(None),
        saving: Cell::new(false),
        showing: Cell::new(false),
        motion: Cell::new(face::Motion::default()),
        height: Cell::new(0.0),
        ticket: Cell::new(0),
        nag: RefCell::new(None),
        _monitor: monitor,
    }
}

fn pointer(p: Pointer) {
    with_ui(|u| u.pointer(p));
}

/// Where finished games are recorded: `games-state.json` in the support folder; a test copy (and anything opened
/// with `--journal`) keeps its own file, as it keeps its own journal.
fn games_store() -> PathBuf {
    let test = crate::app::test_mode() || SCHED.with(|s| s.borrow().test_file.is_some());
    config::support_dir().join(if test { GAMES_TEST_FILE } else { games::state::FILE })
}

/// Returns true when the prompt used the key.
fn key_down(ev: &NSEvent) -> bool {
    let mtm = MainThreadMarker::new().unwrap();
    let Some(key) = with_ui(|u| u.key(ev, mtm)).flatten() else { return false };
    match key {
        Key::Game(k) => {
            with_ui(|u| u.game_key(k));
        }
        Key::Swallow => {}
        Key::Escape => escape(),
        Key::Save => save(),
        Key::Tab(back) => {
            with_ui(|u| u.tab(back));
        }
        Key::Press(a) => {
            with_ui(|u| u.press(a));
        }
        Key::Step(by) => {
            with_ui(|u| u.arrow(by));
        }
    }
    true
}

/// An item of the evening's menu. Year view and Edit habits put the prompt away first (as its left cell does).
fn picked(tag: isize) {
    match tag {
        MENU_YEAR => {
            escape();
            crate::year::show();
        }
        MENU_HABITS => {
            escape();
            crate::settings::show();
            crate::settings::show_pane("journal");
        }
        _ => {
            if let Some(place) = usize::try_from(tag - MENU_GAMES).ok().and_then(|i| Place::ALL.get(i)) {
                with_ui(|u| u.open_game(*place, Role::Browse));
            }
        }
    }
}

fn schedule() -> Schedule {
    config::with(|s| s.journal.schedule())
}

/// The journal file: the test file under `--test` or after `show_test`, else the one in Settings.
pub fn file() -> PathBuf {
    if let Some(p) = SCHED.with(|s| s.borrow().test_file.clone()) {
        return p;
    }
    if crate::app::test_mode() {
        return config::support_dir().join(TEST_FILE);
    }
    let f = config::get().journal.file;
    match f.strip_prefix('~') {
        Some(rest) => config::home().join(rest.trim_start_matches('/')),
        None => PathBuf::from(f),
    }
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

/// Vesper (`com.mateus.vesper`) still running: it owns the evening prompt until the owner retires it.
fn vesper_running() -> bool {
    thread_local! {
        static RUNNING: RefCell<crate::apps::Running> = RefCell::new(Default::default());
    }
    let me = NSRunningApplication::currentApplication().processIdentifier();
    RUNNING.with(|r| {
        crate::apps::any_running(r, |pid, id, name| pid != me && (id.is_some_and(|id| id.to_lowercase().contains("vesper")) || name == Some("Vesper")))
    })
}

fn changed() {
    if let Some(f) = SCHED.with(|s| s.borrow().listener) {
        f();
    }
}

/// The journal (or a game) is on screen.
pub fn showing() -> bool {
    with_ui(|u| u.showing.get()).unwrap_or(false)
}

/// A note that was put away unfinished (snoozed, or closed before the hour) has something in it. Until Save it is kept
/// only here, so a restart would lose it. Today's saved entry, opened again, is safe in the file.
pub fn drafting() -> bool {
    with_ui(|u| {
        let d = u.draft.borrow();
        let written = d.day.is_some() || d.answers.iter().any(|(_, v)| v.is_some()) || u.note.string().length() > 0;
        written && u.mode.get() != Mode::Edit && d.date == core::day(core::now())
    })
    .unwrap_or(false)
}

/// Dynamic one-shot check timer: 0 wakeups/hr when disabled; sleeps directly to `at`, snooze end, or 04:00.
pub fn reschedule() {
    TIMER.with(|t| {
        if let Some(old) = t.borrow_mut().take() {
            old.invalidate();
        }
    });
    let test = crate::app::test_mode();
    if test && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return;
    }
    if !config::with(|s| s.journal.enabled) {
        return;
    }
    let (s, now) = (schedule(), core::now());
    let done = evening_done(core::day(now));
    let delay = SCHED.with(|x| x.borrow().tracker.next_check_secs(&s, now, done));
    let tick = RcBlock::new(|_t: NonNull<NSTimer>| check());
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(delay, false, &tick) };
    timer.setTolerance((delay * 0.05).clamp(0.5, 30.0));
    TIMER.with(|t| *t.borrow_mut() = Some(timer));
}

/// On deadline and on wake: open the prompt when it is due.
fn check() {
    let test = crate::app::test_mode();
    // A `--test` copy asks on its own only after `show_test`, and then only into the test file.
    if test && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return;
    }
    if !config::with(|s| s.journal.enabled) || showing() {
        reschedule();
        return;
    }
    // Never interrupt an active break or sleep nudge: re-check cleanly after.
    if crate::breaks::on_screen() || crate::sleep::showing() {
        reschedule();
        return;
    }
    let (s, now) = (schedule(), core::now());
    if !SCHED.with(|x| x.borrow().tracker.due(&s, now, false)) {
        reschedule();
        return;
    }
    if (!crate::app::offscreen() && vesper_running()) || evening_done(core::day(now)) {
        reschedule();
        return;
    }
    open(Mode::Due);
    reschedule();
}

fn open(mode: Mode) {
    let mtm = MainThreadMarker::new().unwrap();
    crate::sleep::hide_for_other();
    if showing() {
        bring_front();
        return;
    }
    if UI.with(|u| u.borrow().is_none()) {
        let built = build(mtm);
        UI.with(|u| *u.borrow_mut() = Some(built));
    }
    let now = core::now();
    let day = core::day(now);
    let first = flow().first(tonights_game(day), game_done(day));
    with_ui(|u| {
        u.prepare(mode, now);
        if let Step::Game(place) = first {
            u.open_game(place, Role::Flow);
        }
        u.present(mtm);
    });
    changed();
}

fn bring_front() {
    if crate::breaks::on_screen() || crate::sleep::showing() {
        return;
    }
    with_ui(|u| {
        if !u.showing.get() {
            return;
        }
        u.backdrop.orderFrontRegardless();
        if crate::app::offscreen() {
            u.window.orderFrontRegardless();
        } else {
            u.window.makeKeyAndOrderFront(None);
        }
    });
}

/// A due prompt that lost the keyboard comes back 25 s later (Vesper).
fn resigned() {
    let Some(ticket) = with_ui(|u| (u.showing.get() && u.mode.get() == Mode::Due).then(|| u.ticket.get())).flatten() else { return };
    let after = dispatch2::DispatchTime::NOW.time(REFRONT_S * 1_000_000_000);
    let _ = dispatch2::DispatchQueue::main().after(after, move || {
        if with_ui(|u| u.showing.get() && u.ticket.get() == ticket && !u.window.isKeyWindow()).unwrap_or(false) {
            bring_front();
        }
    });
}

/// Esc and the left cell: snooze when due, close until the hour when early, cancel an edit. On a game that is a step
/// of the evening, it leaves the game.
fn escape() {
    let Some((mode, role)) = with_ui(|u| (u.showing.get() && !u.saving.get()).then(|| (u.mode.get(), u.role.get()))).flatten() else { return };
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
    with_ui(|u| u.dismiss());
    if mode == Mode::Due {
        crate::pill::wake();
    }
    reschedule();
    changed();
}

/// The evening's game was played to its end or left: kept, so it is not dealt again today; then the journal when it
/// follows, else the popup closes.
fn game_over() {
    let day = core::day(core::now());
    let played = with_ui(|u| u.session.borrow().as_ref().is_some_and(Session::finished)).unwrap_or(false);
    if let Err(e) = games::state::record_evening(&games_store(), day, played) {
        eprintln!("livae: game not recorded: {e}");
    }
    match flow().after_game() {
        Some(Step::Journal) => {
            with_ui(|u| u.close_game());
        }
        _ => {
            if !flow().asks_journal() {
                SCHED.with(|s| s.borrow_mut().tracker.saved());
            }
            with_ui(|u| u.dismiss());
        }
    }
    changed();
}

/// Save on a background thread; on failure the form stays as typed and the day stays pending. Save is quiet until the
/// entry is complete; a press then only beeps.
fn save() {
    let keys = keys(&habits());
    let entry = with_ui(|u| (u.showing.get() && !u.saving.get() && !u.in_game()).then(|| (u.entry(), u.draft.borrow().date))).flatten();
    let Some((entry, date)) = entry else { return };
    if !entry.is_complete(&keys) {
        NSBeep();
        return;
    }
    let now = core::now();
    let snoozes = SCHED.with(|s| s.borrow().tracker.snoozes(now));
    let path = file();
    with_ui(|u| {
        u.saving.set(true);
        u.error.set(false);
        u.stage.canvas.setToolTip(None);
        u.changed();
    });
    std::thread::spawn(move || {
        let result = core::save(&path, &entry, snoozes, date, now).map_err(|e| format!("{}: {e}", path.display()));
        dispatch2::DispatchQueue::main().exec_async(move || saved(result));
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
            let centre = with_ui(|u| {
                u.saving.set(false);
                u.draft.borrow_mut().forget();
                // The evening is written: what follows never snoozes or nags.
                u.mode.set(Mode::Edit);
                u.nag_while_due();
                if let Some(Step::Game(place)) = next {
                    u.open_game(place, Role::Flow);
                    return None;
                }
                let f = u.window.frame();
                u.dismiss();
                Some(NSPoint::new(f.origin.x + f.size.width / 2.0, f.origin.y + f.size.height / 2.0))
            })
            .flatten();
            if let Some(c) = centre {
                crate::hud::show("Saved", c);
            }
            crate::year::refresh();
            reschedule();
            changed();
        }
        Err(e) => {
            eprintln!("livae: journal not saved: {e}");
            with_ui(|u| {
                u.saving.set(false);
                u.error.set(true);
                u.stage.canvas.setToolTip(Some(&NSString::from_str(&e)));
                u.changed();
            });
        }
    }
}

/// Start the schedule: deadline-scheduled check + wake observer, and one check now (as Vesper does at launch).
pub fn install(mtm: MainThreadMarker) {
    let target = target(mtm);
    let observer: &AnyObject = &target;
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    unsafe { center.addObserver_selector_name_object(observer, sel!(wake:), Some(NSWorkspaceDidWakeNotification), None) };
    check();
}

/// Open now. Before the hour it can be closed until then; once the evening is done it edits today's entry.
pub fn show() {
    let now = core::now();
    open(schedule().mode(now, evening_done(core::day(now))));
}

/// `--journal`: open with every read and write in a file under `config::support_dir()` (the fixture folder
/// under `--test`), never the vault. `fixture_file` seeds it (copied in unless it already lies there);
/// None starts from an empty journal.
pub fn show_test(fixture_file: Option<PathBuf>) {
    let dir = config::support_dir();
    let inside = |f: &Path| match (f.canonicalize(), dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => false,
    };
    let path = match fixture_file {
        Some(f) if inside(&f) => f,
        Some(f) => {
            let to = dir.join(TEST_FILE);
            if let Err(e) = std::fs::copy(&f, &to) {
                eprintln!("livae: journal fixture {} not copied: {e}", f.display());
            }
            to
        }
        None => {
            let to = dir.join(TEST_FILE);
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
    with_ui(|u| {
        if u.showing.get() {
            u.open_game(place, Role::Browse);
        }
    });
}

/// The snooze still running, for the capsule under the menu bar: seconds left and whether that is the last
/// minute. None while the prompt shows, with the capsule turned off, before a snooze, and once the evening is done.
pub fn snooze_left() -> Option<(i64, bool)> {
    let j = config::get().journal;
    if !j.enabled || !j.snooze_pill || showing() {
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

/// The capsule's countdown ran out: ask now, not at the next half minute.
pub fn check_now() {
    check();
}

pub fn state() -> JournalState {
    if !config::get().journal.enabled {
        JournalState::Off
    } else if evening_done(core::day(core::now())) {
        JournalState::Done
    } else {
        JournalState::Pending
    }
}

/// One line for the menu: "Opens at 20:00", "Snoozed until 20:15", "Due now", "Done today", "Vesper is running".
pub fn status_line() -> String {
    if !config::get().journal.enabled {
        return "Journal off".into();
    }
    if vesper_running() {
        return "Vesper is running".into();
    }
    let now = core::now();
    let done = evening_done(core::day(now));
    SCHED.with(|s| s.borrow().tracker.status(&schedule(), now, done))
}

/// Since when today's evening has been due and not done (the menu's "Journal waits since 20:00"); None while it is
/// off, early, done, or Vesper still runs.
pub fn waiting_since() -> Option<core::NaiveTime> {
    if !config::get().journal.enabled {
        return None;
    }
    let now = core::now();
    let since = schedule().waiting_since(now, evening_done(core::day(now)))?;
    (!vesper_running()).then_some(since)
}

/// Today's note is saved (for Settings, which shows the time in its own row).
pub fn written_today() -> bool {
    done_on(core::day(core::now()))
}

/// Called after the prompt opens, closes or saves, so the menu bar can redraw ✷ / ✦ at once.
pub fn on_change(f: fn()) {
    SCHED.with(|s| s.borrow_mut().listener = Some(f));
}

/// A habit was removed in Settings: its answer leaves the kept draft, unless the entry being edited holds it.
pub fn habit_removed(key: &str) {
    with_ui(|u| u.draft.borrow_mut().remove_habit(key));
}
