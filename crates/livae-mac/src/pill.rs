//! The snooze capsule: while the evening note is snoozed, a small glass capsule under the menu bar (below the
//! notch, top centre of the main screen) counts down to its return, a green dot and MM:SS (amber in the last
//! minute). A click anywhere on it takes it away and opens the note at once; writing the note ends it for the day.
//! It never takes the keyboard (a non-activating panel that cannot become key), and it stays away while Focus is
//! on or the app in front runs full screen. What it does each second is decided in the core
//! (`journal::pill_step`), the same on the PC.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use block2::RcBlock;
use livae_core::games::view::{Align, Color, Weight};
use livae_core::journal::{minutes_seconds, pill_step, test_countdown, PillEnd, PillStep, DAY_COLORS};
use livae_core::needs;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAttributedStringNSStringDrawing, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezierPath, NSColor,
    NSEvent, NSPanel, NSResponder, NSScreen, NSStatusWindowLevel, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSTimer};

use crate::glass::Glass;
use crate::ui;

const H: f64 = 28.0;
const W: f64 = 76.0;
/// Under the menu bar.
const TOP: f64 = 8.0;
const DOT: f64 = 6.0;

pub struct FaceIvars {
    left: Cell<i64>,
    last_minute: Cell<bool>,
}

define_class!(
    /// The capsule's face: the dot and the time. The whole of it is one button.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeSnoozePill"]
    #[ivars = FaceIvars]
    struct Face;

    impl Face {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The click counts though the panel is never in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            clicked();
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let iv = self.ivars();
            // Livae's green while it waits; the day colours' amber for the last minute.
            let (dot, ink) = if iv.last_minute.get() {
                let (r, g, b) = DAY_COLORS[1];
                (NSColor::colorWithSRGBRed_green_blue_alpha(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0), Color::rgb([0xf4, 0xd6, 0xb2]))
            } else {
                (ui::rgb(needs::GREEN), Color::rgb(ui::TEXT))
            };
            let y = (H - DOT) / 2.0;
            dot.colorWithAlphaComponent(0.22).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(8.0, y - 3.0), NSSize::new(DOT + 6.0, DOT + 6.0))).fill();
            dot.setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(11.0, y), NSSize::new(DOT, DOT))).fill();
            let text = crate::games::styled(&minutes_seconds(iv.left.get()), 13.0, Weight::Medium, ink, Align::Left, false, 0.0, true, false);
            let th = text.size().height;
            text.drawInRect(NSRect::new(NSPoint::new(25.0, ((H - th) / 2.0).round()), NSSize::new(W - 25.0 - 8.0, th)));
        }
    }
);

struct Pill {
    panel: Retained<NSPanel>,
    _glass: Glass,
    face: Retained<Face>,
}

thread_local! {
    static PILL: RefCell<Option<Pill>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
    /// `--snooze-pill [seconds]`: a countdown of its own for a test copy, in place of the journal's.
    static TEST: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn build(mtm: MainThreadMarker) -> Pill {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(W, H));
    // Non-activating and never key: showing it, ticking it and clicking it leave the keyboard where it is.
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setIgnoresMouseEvents(false);
    panel.setHidesOnDeactivate(false);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle);
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    let glass = Glass::new(mtm, H / 2.0, 1.0);
    panel.setContentView(Some(&glass.root));
    let this = Face::alloc(mtm).set_ivars(FaceIvars { left: Cell::new(0), last_minute: Cell::new(false) });
    let face: Retained<Face> = unsafe { msg_send![super(this), initWithFrame: frame] };
    face.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    glass.content.addSubview(&face);
    face.setFrame(glass.content.bounds());
    Pill { panel, _glass: glass, face }
}

/// What to count down: the test's own deadline, else the journal's snooze.
fn left() -> Option<(i64, bool)> {
    if let Some(until) = TEST.with(Cell::get) {
        return test_countdown(until.saturating_duration_since(Instant::now()).as_millis() as i64);
    }
    crate::journal::snooze_left()
}

/// Top centre of the main screen (the one with the menu bar), just under the bar.
fn origin(mtm: MainThreadMarker) -> NSPoint {
    if crate::app::offscreen() {
        return NSPoint::new(ui::OFFSCREEN, ui::OFFSCREEN);
    }
    let visible = NSScreen::screens(mtm).iter().next().map(|s| s.visibleFrame()).unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)));
    NSPoint::new((visible.origin.x + (visible.size.width - W) / 2.0).round(), (visible.origin.y + visible.size.height - TOP - H).round())
}

fn shown() -> bool {
    PILL.with(|p| p.borrow().as_ref().is_some_and(|p| crate::motion::shown(&p.panel)))
}

fn hide() {
    PILL.with(|p| {
        if let Some(p) = p.borrow().as_ref()
            && crate::motion::shown(&p.panel)
        {
            crate::motion::hide(&p.panel, crate::motion::Kind::Bloom);
        }
    });
}

fn stop_timer() {
    TIMER.with(|t| {
        if let Some(old) = t.borrow_mut().take() {
            old.invalidate();
        }
    });
}

fn ensure_timer() {
    TIMER.with(|t| {
        if t.borrow().is_none() {
            let block = RcBlock::new(|_t: NonNull<NSTimer>| tick());
            let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0, true, &block) };
            timer.setTolerance(0.1);
            *t.borrow_mut() = Some(timer);
        }
    });
}

/// Every second while a snooze countdown is active: show, count on, or go away (and stop the timer when idle).
fn tick() {
    let mtm = MainThreadMarker::new().unwrap();
    let test = TEST.with(Cell::get).is_some();
    let left = left();
    // Asked only while something counts down; never show over an active break.
    let quiet = left.is_some() && (crate::breaks::quiet(mtm) || crate::breaks::on_screen());
    if left.is_none() {
        // A test's countdown is over once it has run out, shown or not: the journal's own snooze counts again.
        TEST.with(|t| t.set(None));
    }
    let (seconds, last_minute) = match pill_step(left, test, quiet, shown()) {
        PillStep::Show { seconds, last_minute } => (seconds, last_minute),
        PillStep::Hide => {
            hide();
            if left.is_none() {
                stop_timer();
            }
            return;
        }
        PillStep::Ended(end) => {
            hide();
            stop_timer();
            // Run out (and not turned off, written or quiet): the note comes back now, not at the next half
            // minute. A test's own countdown opens the test note; the usual check would stay silent outside the
            // journal's hour. A test note already open is left as it is (opening it anew would empty it).
            match end {
                PillEnd::TestNote if crate::journal::showing() => {}
                PillEnd::TestNote => crate::journal::show_test(None),
                PillEnd::Check => crate::journal::check_now(),
            }
            return;
        }
        PillStep::Rest => {
            // Stop the timer only when no snooze countdown remains; if temporarily suppressed by a break,
            // Focus mode, or fullscreen, keep ticking so the pill returns as soon as suppression ends.
            if left.is_none() {
                stop_timer();
            }
            return;
        }
    };
    PILL.with(|cell| {
        let mut slot = cell.borrow_mut();
        let p = slot.get_or_insert_with(|| build(mtm));
        p.face.ivars().left.set(seconds);
        p.face.ivars().last_minute.set(last_minute);
        p.face.setNeedsDisplay(true);
        if !crate::motion::shown(&p.panel) {
            p.panel.setFrame_display(NSRect::new(origin(mtm), NSSize::new(W, H)), true);
            // Ordered in front without becoming key or bringing Livae forward.
            p.panel.orderFrontRegardless();
            ui::test_backdrop(&p.panel);
            crate::motion::show(&p.panel, crate::motion::Kind::Bloom);
        }
    });
}

/// A click anywhere on the capsule: it goes, and the note opens early.
fn clicked() {
    hide();
    stop_timer();
    let test = TEST.with(|t| t.take()).is_some();
    // After this click's own event is done: opening the note makes another window key.
    dispatch2::DispatchQueue::main().exec_async(move || if test { crate::journal::show_test(None) } else { crate::journal::open_early() });
}

/// Demand-driven: starts no timer until a snooze actually begins (0 wakeups/hr while idle).
pub fn install(_mtm: MainThreadMarker) {}

/// Start ticking when a journal snooze or test countdown begins.
pub fn wake() {
    ensure_timer();
    tick();
}

/// `--snooze-pill [seconds]` (test copies): the capsule counting down from `seconds` (15 minutes unless given);
/// a click, or the countdown running out, opens the test note.
pub fn show_test(seconds: Option<u64>) {
    TEST.with(|t| t.set(Some(Instant::now() + Duration::from_secs(seconds.unwrap_or(900)))));
    wake();
}
