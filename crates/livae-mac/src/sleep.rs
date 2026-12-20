//! Late-evening Sleep Nudge on macOS: a calm obsidian Liquid Glass panel over a soft click-through nocturnal veil,
//! drawn from `livae_core::sleep::Face` via `crate::games::Canvas` so macOS and Windows share identical visual craft.
//!
//! Zero idle polling: when disabled, no timer exists; when enabled, a single one-shot deadline `NSTimer` sleeps until
//! `after` (bedtime) or the next `every_min` snooze deadline (capped at 1 h for DST safety), plus wake notifications.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use livae_core::commands::System;
use livae_core::games::view::Action;
use livae_core::sleep::{self as core, Face, Press, SleepSchedule, SleepTracker, TimeDelta, H, W};
use livae_core::tokens;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent, NSEventMask,
    NSEventModifierFlags, NSFloatingWindowLevel, NSPanel, NSResponder, NSScreen, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidWakeNotification,
};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSTimer};

use crate::config;
use crate::games::{Canvas, Pointer};
use crate::glass::Glass;
use crate::ui;

const BACKDROP_WASH: f64 = 0.72;

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn same_window(a: &NSWindow, b: &NSWindow) -> bool {
    std::ptr::eq(a as *const NSWindow, b as *const NSWindow)
}

define_class!(
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeSleepPanel"]
    struct SleepPanel;

    impl SleepPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            !crate::app::offscreen()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            !crate::app::offscreen()
        }
    }
);

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeSleepTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(wake:))]
        fn wake(&self, _n: &NSNotification) {
            check();
        }
    }
);

struct Ui {
    backdrop: Retained<NSPanel>,
    window: Retained<SleepPanel>,
    glass: Glass,
    canvas: Retained<Canvas>,
    hover: Cell<Option<Action>>,
    focus: Cell<Option<Action>>,
    arm: Cell<core::ArmGuard>,
    arm_timer: RefCell<Option<Retained<NSTimer>>>,
    showing: Cell<bool>,
    /// True when opened explicitly via Settings Preview or `--sleep-nudge` rather than the nightly schedule.
    is_preview: Cell<bool>,
    /// Night (`night_day`) when this popup opened, so "Off tonight" after 05:00 can never mute the coming evening.
    shown_night: Cell<Option<core::NaiveDate>>,
    /// Fixed simulated clock for `--sleep-nudge [minutes_past]` test previews.
    preview_now: Cell<Option<core::NaiveDateTime>>,
    /// Minute-level clock refresh active ONLY while the popup is on screen.
    clock_timer: RefCell<Option<Retained<NSTimer>>>,
    _monitor: Option<Retained<AnyObject>>,
}

#[derive(Default)]
struct Sched {
    tracker: SleepTracker,
    listener: Option<fn()>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static SCHED: RefCell<Sched> = RefCell::new(Sched::default());
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&Ui) -> R) -> Option<R> {
    UI.with(|u| u.borrow().as_ref().map(f))
}

fn schedule() -> SleepSchedule {
    config::get().sleep.schedule()
}

fn changed() {
    if let Some(f) = SCHED.with(|s| s.borrow().listener) {
        f();
    }
}

fn screen_frames(mtm: MainThreadMarker) -> (NSRect, NSRect) {
    let p = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let screen = screens.iter().find(|s| {
        let f = s.frame();
        p.x >= f.origin.x && p.x <= f.origin.x + f.size.width && p.y >= f.origin.y && p.y <= f.origin.y + f.size.height
    });
    let fallback = rect(0.0, 0.0, W as f64, H as f64);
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
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let start = rect(0.0, 0.0, W as f64, H as f64);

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

    let this = SleepPanel::alloc(mtm).set_ivars(());
    let window: Retained<SleepPanel> = unsafe {
        msg_send![super(this), initWithContentRect: start,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered, defer: false]
    };
    panel_like(&window);
    window.setHidesOnDeactivate(false);
    window.setIgnoresMouseEvents(false);
    let glass = Glass::new(mtm, tokens::radius::PANEL, config::get().glass.max(0.90));
    glass.content.setWantsLayer(true);
    if let Some(layer) = glass.content.layer() {
        layer.setCornerRadius(tokens::radius::PANEL);
        layer.setMasksToBounds(true);
    }
    window.setContentView(Some(&glass.root));

    let canvas = Canvas::new(mtm, on_pointer, true);
    canvas.setAutoresizingMask(fill);
    glass.content.addSubview(&canvas);
    canvas.setFrame(glass.content.bounds());

    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        if on_key_down(ev) { std::ptr::null_mut() } else { event.as_ptr() }
    });
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };

    Ui {
        backdrop,
        window,
        glass,
        canvas,
        hover: Cell::new(None),
        focus: Cell::new(None),
        arm: Cell::new(core::ArmGuard::default()),
        arm_timer: RefCell::new(None),
        showing: Cell::new(false),
        is_preview: Cell::new(false),
        shown_night: Cell::new(None),
        preview_now: Cell::new(None),
        clock_timer: RefCell::new(None),
        _monitor: monitor,
    }
}

impl Ui {
    fn current_now(&self) -> core::NaiveDateTime {
        self.preview_now.get().unwrap_or_else(core::now)
    }

    fn face(&self) -> Face {
        let s = schedule();
        let now = self.current_now();
        let nudges = SCHED.with(|x| x.borrow().tracker.nudges_tonight(now));
        let mut f = Face::new(&s, now, nudges);
        f.armed = self.arm.get().is_armed(core::now_utc_ms());
        f.hover = self.hover.get();
        f.focus = self.focus.get();
        f
    }

    fn cancel_arm_timer(&self) {
        if let Some(old) = self.arm_timer.borrow_mut().take() {
            old.invalidate();
        }
    }

    fn disarm(&self) -> bool {
        self.cancel_arm_timer();
        let mut g = self.arm.get();
        let was = g.disarm();
        self.arm.set(g);
        was
    }

    fn start_arm_timer(&self) {
        self.cancel_arm_timer();
        let block = RcBlock::new(|_t: NonNull<NSTimer>| {
            with_ui(|u| {
                if u.disarm() && u.showing.get() {
                    u.refresh();
                }
            });
        });
        let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(core::ARM_WINDOW_MS as f64 / 1000.0, false, &block) };
        *self.arm_timer.borrow_mut() = Some(timer);
    }

    fn refresh(&self) {
        self.canvas.setFrame(rect(0.0, 0.0, W as f64, H as f64));
        self.canvas.show(self.face().lay());
    }

    fn present(&self, mtm: MainThreadMarker) {
        let (frame, visible) = screen_frames(mtm);
        self.backdrop.setFrame_display(frame, false);
        unsafe { self.backdrop.addChildWindow_ordered(&self.window, NSWindowOrderingMode::Above) };
        self.showing.set(true);
        let real_now = core::now();
        // Simulated `--sleep-nudge` previews never mutate the real schedule; daytime manual previews do not either.
        let tracks_real = self.preview_now.get().is_none() && (!self.is_preview.get() || schedule().active(real_now));
        self.shown_night.set(tracks_real.then(|| core::night_day(real_now)));
        self.cancel_arm_timer();
        let mut g = self.arm.get();
        g.reset();
        self.arm.set(g);
        self.hover.set(None);
        self.focus.set(None);
        self.refresh();
        let was = crate::motion::shown(&self.window);
        let x = visible.origin.x + ((visible.size.width - W as f64) / 2.0).round();
        let y = visible.origin.y + ((visible.size.height - H as f64) / 2.0).round();
        self.window.setFrame_display(rect(x, y, W as f64, H as f64), true);
        self.backdrop.orderFrontRegardless();
        ui::test_backdrop(&self.backdrop);
        if crate::app::offscreen() {
            self.window.orderFrontRegardless();
        } else {
            self.window.makeKeyAndOrderFront(None);
        }
        if !was {
            crate::motion::show_passthrough(&self.backdrop, crate::motion::Kind::Fade);
            crate::motion::show(&self.window, crate::motion::Kind::Bloom);
        }
        let view: &NSResponder = &self.canvas;
        self.window.makeFirstResponder(Some(view));
        // Start the 500 ms open grace once the panel is actually interactive on screen.
        let mut g = self.arm.get();
        g.opened(core::now_utc_ms());
        self.arm.set(g);
        self.start_clock();
    }

    fn start_clock(&self) {
        if let Some(old) = self.clock_timer.borrow_mut().take() {
            old.invalidate();
        }
        if self.preview_now.get().is_some() {
            return;
        }
        let block = RcBlock::new(|_t: NonNull<NSTimer>| {
            let mut auto_closed = false;
            with_ui(|u| {
                if !u.showing.get() {
                    return;
                }
                if !u.is_preview.get()
                    && (!config::with(|c| c.sleep.enabled) || u.shown_night.get() != Some(core::night_day(core::now())))
                {
                    u.dismiss();
                    auto_closed = true;
                } else {
                    u.refresh();
                }
            });
            if auto_closed {
                reschedule();
                changed();
            }
        });
        let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(30.0, true, &block) };
        timer.setTolerance(5.0);
        *self.clock_timer.borrow_mut() = Some(timer);
    }

    fn dismiss(&self) {
        self.showing.set(false);
        self.is_preview.set(false);
        self.shown_night.set(None);
        self.cancel_arm_timer();
        let mut g = self.arm.get();
        g.reset();
        self.arm.set(g);
        self.preview_now.set(None);
        if let Some(t) = self.clock_timer.borrow_mut().take() {
            t.invalidate();
        }
        self.backdrop.removeChildWindow(&self.window);
        crate::motion::hide(&self.window, crate::motion::Kind::Bloom);
        crate::motion::hide(&self.backdrop, crate::motion::Kind::Fade);
    }
}

fn on_pointer(p: Pointer) {
    let mut act = None;
    with_ui(|u| match p {
        Pointer::Move(x, y) | Pointer::Down(x, y) => {
            let over = u.canvas.action_at(x, y);
            if over != u.hover.get() {
                u.hover.set(over);
                if over != Some(Action::Sleep(Press::SleepNow)) {
                    u.disarm();
                }
                u.refresh();
            }
        }
        Pointer::Up(x, y) => {
            act = u.canvas.action_at(x, y);
        }
        Pointer::Leave => {
            if u.hover.take().is_some() {
                u.refresh();
            }
        }
        Pointer::Focus => u.refresh(),
    });
    if let Some(Action::Sleep(press)) = act {
        handle_press(press, false);
    }
}

fn on_key_down(ev: &NSEvent) -> bool {
    let mtm = MainThreadMarker::new().unwrap();
    let ours = with_ui(|u| u.showing.get() && ev.window(mtm).is_some_and(|w| same_window(&w, &u.window))).unwrap_or(false);
    if !ours {
        return false;
    }
    let flags = ev.modifierFlags();
    let cmd = flags.contains(NSEventModifierFlags::Command);
    let shift = flags.contains(NSEventModifierFlags::Shift);
    let other = flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option);
    if cmd || other {
        // Modified shortcuts (e.g. Option+2, Cmd+C) must disarm an armed SleepNow before passing through.
        with_ui(|u| {
            if u.disarm() {
                u.focus.set(None);
                u.refresh();
            }
        });
        return false;
    }
    // Never let a held Enter/Space autorepeat arm and immediately trigger System::Sleep.
    if ev.isARepeat() {
        return true;
    }
    match ev.keyCode() {
        // Esc -> snooze for configured interval.
        53 => {
            handle_press(Press::Snooze, true);
            true
        }
        // Tab / Shift+Tab -> move focus across footer buttons.
        48 => {
            with_ui(|u| {
                let next = core::tab(u.focus.get(), shift);
                u.focus.set(Some(next));
                if next != Action::Sleep(Press::SleepNow) {
                    u.disarm();
                }
                u.refresh();
            });
            true
        }
        // Space activates ONLY an explicitly focused button (never defaults to SleepNow while unfocused, so typing
        // mid-sentence when the nudge opens can never sleep the computer).
        49 => {
            let target = with_ui(|u| u.focus.get()).flatten();
            if let Some(Action::Sleep(p)) = target {
                handle_press(p, true);
            } else {
                with_ui(|u| {
                    if u.disarm() {
                        u.focus.set(None);
                        u.refresh();
                    }
                });
            }
            true
        }
        // Return / Enter (unshifted: Shift+Enter is a chat newline) -> activate focused control or arm SleepNow.
        36 | 76 if !shift => {
            let target = with_ui(|u| u.focus.get()).flatten();
            let press = match target {
                Some(Action::Sleep(p)) => p,
                _ => Press::SleepNow,
            };
            handle_press(press, true);
            true
        }
        // Any other key (including Shift+Enter or mid-sentence typing) disarms and clears Enter-assigned focus.
        _ => {
            with_ui(|u| {
                if u.disarm() || u.focus.get() == Some(Action::Sleep(Press::SleepNow)) {
                    u.focus.set(None);
                    u.refresh();
                }
            });
            true
        }
    }
}

fn handle_press(press: Press, from_keyboard: bool) {
    match press {
        Press::Snooze => {
            let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
            let shown_night = with_ui(|u| u.shown_night.get()).flatten();
            if let Some(night) = shown_night {
                SCHED.with(|x| x.borrow_mut().tracker.snooze_night_at(&s, night, now, utc));
            }
            with_ui(|u| u.dismiss());
            reschedule();
            changed();
        }
        Press::DismissTonight => {
            let shown_night = with_ui(|u| u.shown_night.get()).flatten();
            if let Some(night) = shown_night {
                SCHED.with(|x| x.borrow_mut().tracker.dismiss_night(night));
            }
            with_ui(|u| u.dismiss());
            reschedule();
            changed();
        }
        Press::SleepNow => {
            if from_keyboard {
                let outcome = with_ui(|u| {
                    let mut g = u.arm.get();
                    let o = g.activate_sleep(core::now_utc_ms());
                    u.arm.set(g);
                    if o == core::SleepKey::Armed {
                        u.focus.set(Some(Action::Sleep(Press::SleepNow)));
                        u.start_arm_timer();
                        u.refresh();
                    }
                    o
                });
                if outcome != Some(core::SleepKey::Confirmed) {
                    return;
                }
            }
            let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
            let shown_night = with_ui(|u| u.shown_night.get()).flatten();
            if let Some(night) = shown_night {
                SCHED.with(|x| x.borrow_mut().tracker.snooze_night_at(&s, night, now, utc));
            }
            with_ui(|u| u.dismiss());
            reschedule();
            changed();
            // Never actually sleep the machine from a daytime Settings preview or simulated `--sleep-nudge`.
            if shown_night.is_some() {
                dispatch2::DispatchQueue::main().exec_async(|| {
                    crate::system::run(System::Sleep, "sleep", None);
                });
            }
        }
    }
}

/// Dynamic one-shot deadline timer: 0 wakeups/hr when disabled or locked/away; sleeps straight to bedtime or next nudge.
pub fn reschedule() {
    TIMER.with(|t| {
        if let Some(old) = t.borrow_mut().take() {
            old.invalidate();
        }
    });
    if crate::app::test_mode() || !config::with(|c| c.sleep.enabled) || crate::breaks::is_away() {
        return;
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    let delay = SCHED.with(|x| x.borrow().tracker.next_check_secs_at(&s, now, utc));
    let block = RcBlock::new(|_t: NonNull<NSTimer>| check());
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(delay, false, &block) };
    timer.setTolerance((delay * 0.05).clamp(0.5, 30.0));
    TIMER.with(|t| *t.borrow_mut() = Some(timer));
}

pub fn check() {
    if crate::app::test_mode() {
        return;
    }
    if !config::with(|c| c.sleep.enabled) {
        with_ui(|u| {
            if u.showing.get() && !u.is_preview.get() {
                u.dismiss();
            }
        });
        reschedule();
        return;
    }
    if showing() || crate::breaks::on_screen() || crate::journal::showing() || crate::breaks::is_away() {
        reschedule();
        return;
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    let due = SCHED.with(|x| x.borrow().tracker.due_at(&s, now, utc));
    if due {
        open(None, false);
    }
    reschedule();
    changed();
}

fn open(preview_now: Option<core::NaiveDateTime>, is_preview: bool) {
    let mtm = MainThreadMarker::new().unwrap();
    if UI.with(|u| u.borrow().is_none()) {
        let built = build(mtm);
        UI.with(|u| *u.borrow_mut() = Some(built));
    }
    with_ui(|u| {
        u.preview_now.set(preview_now);
        u.is_preview.set(is_preview);
        u.present(mtm);
    });
}

pub fn install(mtm: MainThreadMarker) {
    let this = Target::alloc(mtm).set_ivars(());
    let target: Retained<Target> = unsafe { msg_send![super(this), init] };
    let observer: &AnyObject = &target;
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    unsafe {
        center.addObserver_selector_name_object(observer, sel!(wake:), Some(NSWorkspaceDidWakeNotification), None);
        center.addObserver_selector_name_object(observer, sel!(wake:), Some(NSWorkspaceScreensDidWakeNotification), None);
    }
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    check();
}

pub fn settings_changed() {
    SCHED.with(|s| s.borrow_mut().tracker.reset_for_settings());
    let keep_open = config::with(|c| c.sleep.enabled) && schedule().active(core::now());
    with_ui(|u| {
        if u.showing.get() {
            if !keep_open {
                u.shown_night.set(None);
                if !u.is_preview.get() {
                    u.dismiss();
                    return;
                }
            }
            u.refresh();
        }
    });
    reschedule();
    changed();
}

/// Dismiss an open Sleep Nudge cleanly when a manual break or the evening journal opens.
pub fn hide_for_other() {
    with_ui(|u| {
        if u.showing.get() {
            u.dismiss();
        }
    });
}

/// Open the Sleep Nudge card immediately (e.g. from Settings "Preview…" or the menu).
/// Never stacks over an active break or open evening journal.
pub fn show() {
    if crate::breaks::on_screen() || crate::journal::showing() {
        return;
    }
    open(None, true);
}

/// `--sleep-nudge [minutes_past]`: open a test preview cleanly at `bedtime + minutes_past`.
pub fn show_test(minutes_past: Option<u32>) {
    let s = schedule();
    let now = core::now();
    let simulated = s.bedtime(core::night_day(now)) + TimeDelta::minutes(i64::from(minutes_past.unwrap_or(15)));
    open(Some(simulated), true);
}

pub fn showing() -> bool {
    with_ui(|u| u.showing.get()).unwrap_or(false)
}

pub fn waiting_since() -> Option<core::NaiveTime> {
    if !config::with(|c| c.sleep.enabled) {
        return None;
    }
    let (s, now) = (schedule(), core::now());
    SCHED.with(|x| x.borrow().tracker.waiting_since(&s, now))
}

pub fn status_line() -> String {
    if !config::with(|c| c.sleep.enabled) {
        return "Sleep nudge off".into();
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    SCHED.with(|x| x.borrow().tracker.status_at(&s, now, utc))
}

pub fn dismiss_tonight() {
    let now = core::now();
    SCHED.with(|x| x.borrow_mut().tracker.dismiss_tonight(now));
    with_ui(|u| {
        if u.showing.get() {
            u.dismiss();
        }
    });
    reschedule();
    changed();
}

pub fn set_glass(darkness: f64) {
    with_ui(|u| u.glass.set_darkness(darkness.max(0.90)));
}

pub fn on_change(f: fn()) {
    SCHED.with(|s| s.borrow_mut().listener = Some(f));
}
