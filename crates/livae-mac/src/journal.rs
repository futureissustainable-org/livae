//! The evening popup: one calm screen at a time (Mateus, 07.12.2026), the journal or today's drill, never both.
//! The journal's face (date, the day's five words, each habit's check and cross, the hairline that fills to the
//! 90-character floor, More, the dismiss text and Save) is laid out once in `livae_core::games::view::note` and drawn
//! here on a `Canvas`; the note's text is AppKit's own text view on the place the core gives it. Drills are the
//! core's `Session`, drawn on the same glass; `livae_core::evening` says what comes first and what follows Save and
//! the drill. It asks at the hour set in Settings (checked every 30 s and on wake), snoozes, comes back to the front
//! until the evening is done, and edits today's entry. Entries are written by `livae_core::journal` in Vesper's exact
//! format, so a Vesper journal stays one file. While Vesper still runs, Livae never asks on its own; opening it by
//! hand still works.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::Instant;

use block2::RcBlock;
use livae_core::evening::{self, Role, Step};
use livae_core::games;
use livae_core::games::state::GamesState;
use livae_core::games::view::note::{self as face, Face, Press};
use livae_core::games::view::{Action, Key as GameKey, Outcome, Place, Session};
use livae_core::journal::{self as core, Draft, Entry, Mode, NaiveDate, NaiveDateTime, Schedule, Tracker};
use livae_core::settings::EveningFlow;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSBeep, NSBorderType,
    NSColor, NSEvent, NSEventMask, NSEventModifierFlags, NSFloatingWindowLevel, NSFontAttributeName, NSForegroundColorAttributeName, NSMenu, NSMenuItem,
    NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSResponder, NSRunningApplication, NSScreen, NSScrollView, NSTextDelegate, NSTextInputClient,
    NSTextView, NSTextViewDelegate, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSWindow,
    NSWindowCollectionBehavior, NSWindowDelegate, NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace, NSWorkspaceDidWakeNotification,
};
use objc2_foundation::{ns_string, MainThreadMarker, NSDictionary, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString, NSTimer};

use crate::config::{self, Habit};
use crate::games::{Canvas, Pointer};
use crate::glass::Glass;
use crate::ui::{self, TERTIARY, TEXT};

const W: f64 = face::W as f64;
const PANEL_RADIUS: f64 = 30.0;
/// Black over the full-screen blur, so the desktop behind stays quiet on an OLED screen.
const BACKDROP_WASH: f64 = 0.3;
/// A due prompt that lost the keyboard comes back after this many seconds (Vesper: 25).
const REFRONT_S: i64 = 25;
/// Test runs and `--journal` write here, inside `config::support_dir()`, never in the vault.
const TEST_FILE: &str = "journal-test.md";
/// A test copy's finished games, beside its `journal-test.md`: never the real `games-state.json`.
const GAMES_TEST_FILE: &str = "games-state-test.json";
/// A drill's clock: ten ticks a second, and every frame while a card glides to its place (`Session::animating`).
const GAME_TICK: f64 = 0.1;
const GAME_FRAME: f64 = 1.0 / 60.0;
/// The More menu's items, by tag.
const MORE_YEAR: isize = 1;
const MORE_HABITS: isize = 2;
const MORE_DRILL: isize = 3;
const MORE_ALL: isize = 4;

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
    glass: Glass,
    /// The journal: its face and the note's text view; hidden as a whole while a drill shows, so nothing typed is lost.
    form: Retained<NSView>,
    face: Retained<Canvas>,
    scroll: Retained<NSScrollView>,
    note: Retained<NSTextView>,
    placeholder: Retained<objc2_app_kit::NSTextField>,
    /// The drill in place of the journal, and why it is there.
    game_view: Retained<Canvas>,
    session: RefCell<Option<Session>>,
    role: Cell<Option<Role>>,
    game_clock: Cell<Instant>,
    game_timer: RefCell<Option<Retained<NSTimer>>>,
    game_fast: Cell<bool>,
    mode: Cell<Mode>,
    /// The rating, the habit answers and the entry they edit, until Save.
    draft: RefCell<Draft>,
    error: Cell<bool>,
    /// Under the pointer on the face, and where the keyboard is when the face has it (None: the note).
    hover: Cell<Option<Action>>,
    focus: Cell<Option<Action>>,
    saving: Cell<bool>,
    showing: Cell<bool>,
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

/// Today's drill, from the pool in Settings.
fn todays_drill(day: NaiveDate) -> Place {
    config::get().journal.drills.today(day)
}

/// Today's drill is over: played to its end, skipped, or played anyway.
fn drill_done(day: NaiveDate) -> bool {
    evening::drill_done(&GamesState::load(&games_store()), day, todays_drill(day))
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
            with_ui(|u| u.refresh());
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
        #[unsafe(method(more:))]
        fn more(&self, sender: Option<&AnyObject>) {
            let Some(tag) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|m| m.tag()) else { return };
            // After the menu has closed.
            dispatch2::DispatchQueue::main().exec_async(move || more_picked(tag));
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

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn regular(size: f64) -> Retained<objc2_app_kit::NSFont> {
    crate::font::regular(size)
}

/// The note's lines: 20 regular, 30 apart (the space a line lacks to 30 is added under it).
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
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [&color, &font, &para];
    NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values)
}

fn same(a: &AnyObject, b: &AnyObject) -> bool {
    std::ptr::eq(a, b)
}

/// What a key press in the prompt does.
enum Key {
    /// A key for the drill on screen.
    Game(GameKey, bool),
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
        self.face.setToolTip(None);
        self.focus.set(None);
        self.hover.set(None);
        // A prompt opens on its first step; a drill half played today goes on when it is opened again.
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
        self.refresh();
    }

    fn dismiss_title(&self) -> String {
        self.mode.get().dismiss_label(config::get().journal.snooze_min)
    }

    /// The face as it stands.
    fn face(&self) -> face::Laid {
        Face {
            saving: self.saving.get(),
            error: self.error.get(),
            dismiss: self.dismiss_title(),
            hover: self.hover.get(),
            focus: self.focus.get().filter(|_| self.face.focused()),
            ..Face::of(&self.draft.borrow(), &habits(), self.note.string().to_string(), core::day(core::now()))
        }
        .lay()
    }

    /// Draw the face, place the note on it, and size the panel to it (keeping its top edge).
    fn refresh(&self) {
        let laid = self.face();
        let h = laid.scene.h as f64;
        let (x, y, w, nh) = laid.note;
        let (x, y, w, nh) = (x as f64, y as f64, w as f64, nh as f64);
        self.face.setFrame(rect(0.0, 0.0, W, h));
        self.face.show(laid.scene);
        // The form is not flipped: the core's top-down places count from the bottom here.
        self.scroll.setFrame(rect(x, h - y - nh, w, nh));
        self.placeholder.setFrame(rect(x - 2.0, h - y - face::NOTE_LINE as f64, w + 4.0, face::NOTE_LINE as f64));
        self.placeholder.setHidden(self.note.string().length() > 0);
        let f = self.window.frame();
        if !self.in_game() && ((f.size.height - h).abs() > 0.5 || (f.size.width - W).abs() > 0.5) {
            self.window.setFrame_display(rect(f.origin.x + (f.size.width - W) / 2.0, f.origin.y + f.size.height - h, W, h), true);
        }
    }

    fn press(&self, a: Action) {
        match a {
            Action::Note(Press::More) => self.more_menu(),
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
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    /// The pointer on the face: what is under it lights up; a click presses it.
    fn face_pointer(&self, p: Pointer) {
        let at = |x: f32, y: f32| self.face.action_at(x, y);
        match p {
            Pointer::Move(x, y) | Pointer::Down(x, y) => {
                let over = at(x, y);
                if over != self.hover.get() {
                    self.hover.set(over);
                    self.refresh();
                }
            }
            Pointer::Up(x, y) => {
                if let Some(a) = at(x, y) {
                    self.press(a);
                }
            }
            Pointer::Leave => {
                if self.hover.take().is_some() {
                    self.refresh();
                }
            }
            Pointer::Focus => self.refresh(),
        }
    }

    /// Year view, Edit habits and the drills, under the More button.
    fn more_menu(&self) {
        let mtm = MainThreadMarker::new().unwrap();
        let menu = NSMenu::new(mtm);
        let t = target(mtm);
        let t: &AnyObject = &t;
        let drill = evening::title(todays_drill(core::day(core::now())));
        for (title, tag) in [("Year view", MORE_YEAR), ("Edit habits…", MORE_HABITS), (&format!("Today's drill: {drill}") as &str, MORE_DRILL), ("All drills", MORE_ALL)] {
            let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(sel!(more:)), ns_string!("")) };
            unsafe { item.setTarget(Some(t)) };
            item.setTag(tag);
            menu.addItem(&item);
        }
        let Some(hit) = self.face().scene.hit_of(Action::Note(Press::More)) else { return };
        // The canvas is flipped: the menu hangs from under the button.
        let at = NSPoint::new(hit.x as f64, (hit.y + hit.h) as f64 + 4.0);
        let view: &NSView = &self.face;
        menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(view));
    }

    /// Show `place` in place of the journal. The note's text, rating and answers stay as they are, behind it; a drill
    /// of today that was left unfinished goes on where it stopped.
    fn open_game(&self, place: Place, role: Role) {
        let today = core::day(core::now());
        match &mut *self.session.borrow_mut() {
            Some(g) if g.date() == today => g.open(place),
            session => *session = Some(Session::new(place, today, Some(games_store()))),
        }
        if let Some(g) = self.session.borrow_mut().as_mut() {
            g.set_exits(role.exits(flow(), self.dismiss_title()));
        }
        self.role.set(Some(role));
        self.hover.set(None);
        self.form.setHidden(true);
        self.game_view.setHidden(false);
        self.fit_game();
        self.redraw_game();
        let view: &NSResponder = &self.game_view;
        self.window.makeFirstResponder(Some(view));
        // Its clock, its fading lines and Pulse's steps: ten times a second while it shows.
        self.game_clock.set(Instant::now());
        self.game_fast.set(false);
        self.run_game_clock(GAME_TICK);
    }

    /// Start the drill's clock at one tick every `every` seconds, in place of the one that ran.
    fn run_game_clock(&self, every: f64) {
        let tick = RcBlock::new(|_t: NonNull<NSTimer>| {
            with_ui(|u| u.tick_game());
        });
        let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(every, true, &tick) };
        if let Some(old) = self.game_timer.replace(Some(timer)) {
            old.invalidate();
        }
    }

    /// Set the drill's clock to what it needs now: the frame pace while a card glides, else ten a second.
    fn pace_game(&self) {
        if !(self.showing.get() && self.in_game()) {
            return;
        }
        let fast = self.session.borrow().as_ref().is_some_and(Session::animating);
        if fast != self.game_fast.get() {
            self.game_fast.set(fast);
            self.run_game_clock(if fast { GAME_FRAME } else { GAME_TICK });
        }
    }

    /// The visible part of the screen the prompt is on.
    fn visible_frame(&self) -> NSRect {
        let mtm = MainThreadMarker::new().unwrap();
        self.window.screen().filter(|_| !crate::app::offscreen()).map(|s| s.visibleFrame()).unwrap_or_else(|| screen_frames(mtm).1)
    }

    /// Centre a panel `w` × `h` on the screen.
    fn centre(&self, w: f64, h: f64) {
        let visible = self.visible_frame();
        let x = visible.origin.x + ((visible.size.width - w) / 2.0).max(0.0);
        let y = visible.origin.y + ((visible.size.height - h) / 2.0).max(0.0);
        self.window.setFrame_display(rect(x.round(), y.round(), w, h), true);
    }

    /// Size the window for the drill, in the screen: smaller on a screen too low for it (never larger, never under
    /// half), the canvas scaling its drawing to match.
    fn fit_game(&self) {
        let Some((w, h)) = self.session.borrow().as_ref().map(Session::size) else { return };
        let zoom = ((self.visible_frame().size.height - 16.0) / h as f64).clamp(0.5, 1.0);
        let (w, h) = ((w as f64 * zoom).round(), (h as f64 * zoom).round());
        self.centre(w, h);
        self.game_view.setFrame(rect(0.0, 0.0, w, h));
    }

    fn redraw_game(&self) {
        let scene = self.session.borrow().as_ref().map(Session::scene);
        if let Some(scene) = scene {
            self.game_view.show(scene);
        }
    }

    fn tick_game(&self) {
        let ms = self.game_clock.get().elapsed().as_millis().min(1000) as u32;
        self.game_clock.set(Instant::now());
        let changed = self.session.borrow_mut().as_mut().is_some_and(|g| g.tick(ms));
        if changed && self.in_game() && self.showing.get() {
            self.redraw_game();
        }
        self.pace_game();
    }

    /// The pointer on the drill.
    fn game_pointer(&self, p: Pointer) {
        let outcome = {
            let mut session = self.session.borrow_mut();
            let Some(g) = session.as_mut() else { return };
            match p {
                Pointer::Down(x, y) => g.pointer_down(x, y),
                Pointer::Move(x, y) => g.pointer_move(x, y),
                Pointer::Up(x, y) => g.pointer_up(x, y),
                Pointer::Leave => g.pointer_leave(),
                Pointer::Focus => Outcome::None,
            }
        };
        self.after_game(outcome);
    }

    fn game_key(&self, key: GameKey, shift: bool) {
        let outcome = self.session.borrow_mut().as_mut().map_or(Outcome::None, |g| g.key(key, shift));
        self.after_game(outcome);
    }

    /// What an input to the drill came to.
    fn after_game(&self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::Redraw => self.redraw_game(),
            // Another page, perhaps of another height.
            Outcome::Resize => {
                self.fit_game();
                self.redraw_game();
            }
            Outcome::Back | Outcome::Dismiss if self.role.get() == Some(Role::Flow) => {
                dispatch2::DispatchQueue::main().exec_async(drill_over);
            }
            Outcome::Back => self.close_game(),
            Outcome::Dismiss => {
                dispatch2::DispatchQueue::main().exec_async(escape);
            }
        }
        self.pace_game();
    }

    /// The drill's view and clock go; the journal's controls are back.
    fn leave_game(&self) {
        if let Some(g) = self.session.borrow_mut().as_mut() {
            g.pause();
        }
        if let Some(t) = self.game_timer.take() {
            t.invalidate();
        }
        self.role.set(None);
        self.game_view.setHidden(true);
        self.form.setHidden(false);
    }

    /// The journal, exactly as it was left, centred again.
    fn close_game(&self) {
        self.leave_game();
        self.refresh();
        let f = self.window.frame();
        self.centre(f.size.width, f.size.height);
        let note: &NSResponder = &self.note;
        self.window.makeFirstResponder(Some(note));
    }

    fn present(&self, mtm: MainThreadMarker) {
        let (frame, _) = screen_frames(mtm);
        self.backdrop.setFrame_display(frame, false);
        unsafe { self.backdrop.addChildWindow_ordered(&self.window, NSWindowOrderingMode::Above) };
        self.showing.set(true);
        self.ticket.set(self.ticket.get() + 1);
        let was = crate::motion::shown(&self.window);
        self.backdrop.orderFrontRegardless();
        ui::test_backdrop(&self.backdrop);
        if crate::app::offscreen() {
            self.window.orderFrontRegardless();
        } else {
            self.window.makeKeyAndOrderFront(None);
        }
        if self.in_game() {
            self.fit_game();
        } else {
            let f = self.window.frame();
            self.centre(W, f.size.height);
        }
        if !was {
            crate::motion::show_passthrough(&self.backdrop, crate::motion::Kind::Fade);
            crate::motion::show(&self.window, crate::motion::Kind::Bloom);
        }
        if self.in_game() {
            let view: &NSResponder = &self.game_view;
            self.window.makeFirstResponder(Some(view));
        } else {
            let note: &NSResponder = &self.note;
            self.window.makeFirstResponder(Some(note));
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
        // A drill on screen stops its clock and fades out as it is.
        if let Some(g) = self.session.borrow_mut().as_mut() {
            g.pause();
        }
        if let Some(t) = self.game_timer.take() {
            t.invalidate();
        }
        self.backdrop.removeChildWindow(&self.window);
        crate::motion::hide(&self.window, crate::motion::Kind::Bloom);
        crate::motion::hide(&self.backdrop, crate::motion::Kind::Fade);
    }

    /// Tab: the day, each habit, the note, More, the dismiss text, Save.
    fn tab(&self, back: bool) {
        let at = if self.face.focused() { self.focus.get() } else { None };
        let next = face::tab(at, self.draft.borrow().day, habits().len(), back);
        self.focus.set(next);
        let view: &NSResponder = if next.is_some() { &self.face } else { &self.note };
        self.window.makeFirstResponder(Some(view));
        self.refresh();
    }

    /// Left and Right: along the day's words, or Yes and No on a habit.
    fn step(&self, by: isize) {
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
        // A drill on screen takes every key (the note behind it must not be typed into); ⌘ shortcuts pass.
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
            return Some(key.map_or(Key::Swallow, |k| Key::Game(k, shift)));
        }
        let focus = self.window.firstResponder();
        let focus: Option<&AnyObject> = focus.as_deref().map(|r| r as &AnyObject);
        let in_note = focus.is_some_and(|f| same(f, &self.note));
        if in_note && self.note.hasMarkedText() {
            return None; // an accent or IME composition owns Esc, Return and Tab
        }
        let on_face = self.face.focused().then(|| self.focus.get()).flatten();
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

/// The screen with the mouse: whole frame for the blur, visible frame to centre the prompt.
fn screen_frames(mtm: MainThreadMarker) -> (NSRect, NSRect) {
    let p = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let screen = screens.iter().find(|s| {
        let f = s.frame();
        p.x >= f.origin.x && p.x <= f.origin.x + f.size.width && p.y >= f.origin.y && p.y <= f.origin.y + f.size.height
    });
    let fallback = rect(0.0, 0.0, W, 400.0);
    let (frame, visible) = screen.or_else(|| NSScreen::mainScreen(mtm)).map(|s| (s.frame(), s.visibleFrame())).unwrap_or((fallback, fallback));
    if crate::app::offscreen() {
        let away = NSRect::new(NSPoint::new(ui::OFFSCREEN, ui::OFFSCREEN), frame.size);
        (away, away)
    } else {
        (frame, visible)
    }
}

fn panel_like(window: &NSWindow) {
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::Stationary,
    );
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
}

fn build(mtm: MainThreadMarker) -> Ui {
    let target = target(mtm);
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let start = rect(0.0, 0.0, W, 400.0);

    // Full-screen blur behind the prompt; clicks pass through it (Vesper).
    let backdrop = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        start,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel_like(&backdrop);
    backdrop.setIgnoresMouseEvents(true);
    backdrop.setHidesOnDeactivate(false);
    let blur = objc2_app_kit::NSVisualEffectView::new(mtm);
    blur.setMaterial(NSVisualEffectMaterial::HUDWindow);
    blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    blur.setState(NSVisualEffectState::Active);
    let wash = NSView::initWithFrame(NSView::alloc(mtm), start);
    wash.setAutoresizingMask(fill);
    wash.setWantsLayer(true);
    if let Some(l) = wash.layer() {
        l.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0.0, BACKDROP_WASH).CGColor()));
    }
    backdrop.setContentView(Some(&blur));
    wash.setFrame(blur.bounds());
    blur.addSubview(&wash);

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
    let glass = Glass::new(mtm, PANEL_RADIUS, config::get().glass.max(0.85));
    window.setContentView(Some(&glass.root));
    // The journal lives in one view, so a drill can take its place and give it back untouched.
    let form = NSView::initWithFrame(NSView::alloc(mtm), start);
    form.setAutoresizingMask(fill);
    glass.content.addSubview(&form);
    form.setFrame(glass.content.bounds());
    let game_view = Canvas::new(mtm, game_pointer, true);
    game_view.setHidden(true);
    glass.content.addSubview(&game_view);
    let face = Canvas::new(mtm, face_pointer, false);
    face.setAccessibilityLabel(Some(ns_string!("Today's journal")));
    form.addSubview(&face);

    // The note: open on the glass, no box; the placeholder behind the text view (which draws no background), so a
    // click on it still lands in the note.
    let placeholder = ui::label(mtm, face::NOTE_SIZE as f64, TERTIARY);
    placeholder.setFont(Some(&regular(face::NOTE_SIZE as f64)));
    placeholder.setStringValue(&NSString::from_str(face::PLACEHOLDER));
    form.addSubview(&placeholder);
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    form.addSubview(&scroll);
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
        glass,
        form,
        face,
        scroll,
        note,
        placeholder,
        game_view,
        session: RefCell::new(None),
        role: Cell::new(None),
        game_clock: Cell::new(Instant::now()),
        game_timer: RefCell::new(None),
        game_fast: Cell::new(false),
        mode: Cell::new(Mode::Early),
        draft: RefCell::new(Draft::default()),
        error: Cell::new(false),
        hover: Cell::new(None),
        focus: Cell::new(None),
        saving: Cell::new(false),
        showing: Cell::new(false),
        ticket: Cell::new(0),
        nag: RefCell::new(None),
        _monitor: monitor,
    }
}

fn face_pointer(p: Pointer) {
    with_ui(|u| u.face_pointer(p));
}

fn game_pointer(p: Pointer) {
    with_ui(|u| u.game_pointer(p));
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
        Key::Game(k, shift) => {
            with_ui(|u| u.game_key(k, shift));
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
            with_ui(|u| u.step(by));
        }
    }
    true
}

/// An item of the More menu. Year view and Edit habits put the prompt away first (as its dismiss button does).
fn more_picked(tag: isize) {
    let day = core::day(core::now());
    match tag {
        MORE_YEAR => {
            escape();
            crate::year::show();
        }
        MORE_HABITS => {
            escape();
            crate::settings::show();
            crate::settings::show_pane("journal");
        }
        MORE_DRILL => {
            with_ui(|u| u.open_game(todays_drill(day), Role::Browse));
        }
        MORE_ALL => {
            with_ui(|u| u.open_game(Place::Drills, Role::Browse));
        }
        _ => {}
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

/// The evening of `day` is over: the journal is saved, or with the drill alone, the drill is over.
fn evening_done(day: NaiveDate) -> bool {
    if flow().asks_journal() { done_on(day) } else { drill_done(day) }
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

/// The journal (or a drill) is on screen.
pub fn showing() -> bool {
    with_ui(|u| u.showing.get()).unwrap_or(false)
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
    let first = flow().first(todays_drill(day), drill_done(day));
    with_ui(|u| {
        u.prepare(mode, now);
        if let Step::Drill(place) = first {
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

/// Esc and the dismiss text: snooze when due, close until the hour when early, cancel an edit. On a drill that is
/// a step of the evening, it skips the drill.
fn escape() {
    let Some((mode, role)) = with_ui(|u| (u.showing.get() && !u.saving.get()).then(|| (u.mode.get(), u.role.get()))).flatten() else { return };
    if role == Some(Role::Flow) {
        return drill_over();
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

/// The evening's drill was played to its end or skipped: kept, so it is not dealt again today; then the journal
/// when it follows, else the popup closes.
fn drill_over() {
    let day = core::day(core::now());
    let played = with_ui(|u| u.session.borrow().as_ref().is_some_and(Session::finished)).unwrap_or(false);
    if let Err(e) = games::state::record_evening(&games_store(), day, played) {
        eprintln!("livae: drill not recorded: {e}");
    }
    match flow().after_drill() {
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

/// Save on a background thread; on failure the form stays as typed and the day stays pending. Save is quiet
/// (45%) until the entry is complete; a press then only beeps.
fn save() {
    let keys = keys(&habits());
    let entry = with_ui(|u| (u.showing.get() && !u.saving.get() && !u.in_game()).then(|| u.entry())).flatten();
    let Some(entry) = entry else { return };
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
        u.face.setToolTip(None);
        u.refresh();
    });
    std::thread::spawn(move || {
        let result = core::save(&path, &entry, snoozes, now).map_err(|e| format!("{}: {e}", path.display()));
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
            let next = flow().after_journal(todays_drill(day), drill_done(day));
            let centre = with_ui(|u| {
                u.saving.set(false);
                u.draft.borrow_mut().forget();
                // The evening is written: what follows never snoozes or nags.
                u.mode.set(Mode::Edit);
                u.nag_while_due();
                if let Some(Step::Drill(place)) = next {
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
                u.face.setToolTip(Some(&NSString::from_str(&e)));
                u.refresh();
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

/// `--game <id>` with `--journal`: the test popup opens straight on that page, as from More.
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

/// The Settings glass slider, live.
pub fn set_glass(darkness: f64) {
    with_ui(|u| u.glass.set_darkness(darkness.max(0.85)));
}

/// A habit was removed in Settings: its answer leaves the kept draft, unless the entry being edited holds it.
pub fn habit_removed(key: &str) {
    with_ui(|u| u.draft.borrow_mut().remove_habit(key));
}
