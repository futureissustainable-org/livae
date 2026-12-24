//! Break reminders, replacing Stretchly Zen. A 1 s timer feeds `livae_core::breaks::Scheduler` with idle time,
//! lock and sleep, Focus, and whether Stretchly still runs. A break covers every screen edge to edge with
//! black glass, one quote and a thin line that drains as the break runs; a notice capsule comes first.
//! Quotes live in `quotes.md` next to the settings.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use livae_core::breaks::{self, Action, Break, Deck, GazeReason, GazeState, NaiveDateTime, Quote, Rules, Scheduler, Status, Tick};
use livae_core::gaze::MonitorLayout;
use livae_core::rangefinder::RangefinderUpdate;
use livae_core::settings::BreakMode;
use livae_core::tokens::{self, text};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{class, define_class, msg_send, sel, AnyThread, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSBackingStoreType, NSButton, NSColor,
    NSEvent, NSFont, NSFontAttributeName, NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSForegroundColorAttributeName, NSLineBreakMode, NSPanel, NSParagraphStyleAttributeName, NSResponder, NSScreen, NSScreenSaverWindowLevel, NSTextAlignment,
    NSTextField, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{
    ns_string, MainThreadMarker, NSArray, NSAttributedString, NSDictionary, NSNotification, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRect,
    NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};

use crate::config;
use crate::ui::{self, SECONDARY, TEXT};
use crate::visual::MetalVisualView;
use objc2_quartz_core::{kCAGradientLayerConic, CABasicAnimation, CACurrentMediaTime, CAGradientLayer, CALayer, CAMediaTiming};

const STRETCHLY_ID: &str = "net.hovancik.stretchly";
/// The quote: 34 pt regular, line height 1.3, at most 720 pt wide; its block centred 45% down the screen.
const QUOTE: f64 = 34.0;
const QUOTE_LEADING: f64 = 1.3;
const MEASURE: f64 = 720.0;
const FROM_TOP: f64 = 0.45;
const AUTHOR_GAP: f64 = 20.0;
/// The time line: 2 x 240 pt, 72 pt above the bottom of the screen.
const LINE_W: f64 = 240.0;
const LINE_H: f64 = 2.0;
const LINE_Y: f64 = 72.0;
const TIME_GAP: f64 = 12.0;
const CONTROL_GAP: f64 = 24.0;
const FADE_IN_MS: u64 = 600;
const FADE_OUT_MS: u64 = 400;

/// Focus is read by a helper process off the main thread; these carry its answer back.
static FOCUS: AtomicBool = AtomicBool::new(false);
static FOCUS_BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Away {
    locked: bool,
    asleep: bool,
    displays_off: bool,
}

struct State {
    scheduler: Scheduler,
    deck: Deck,
    stretchly: bool,
    focus_checked: f64,
    /// Interval (seconds) that scheduled the current tick, for accurate sleep-gap detection.
    expected_s: f64,
    screens: Vec<Screen>,
    /// Redraws the time line (4–60 fps depending on mode) while a break is on screen.
    progress: Option<Retained<NSTimer>>,
    /// Active camera tracking session, present ONLY while a look-away break is on screen.
    camera: Option<crate::camera::Session>,
    /// When a look-away break has been continuously paused (for the 45 s "Switch to timed" escape).
    paused_since: Option<f64>,
    _target: Retained<Target>,
    timer: Option<Retained<NSTimer>>,
}

/// One break window, on one display.
struct Screen {
    panel: Retained<BreakPanel>,
    _blur: Retained<NSVisualEffectView>,
    /// 60 fps native Metal Rangefinder canvas (primary look-away screen only).
    visual: Option<Retained<MetalVisualView>>,
    /// Quiet bottom corner telemetry labels (primary look-away screen only).
    tele_left: Option<Retained<NSTextField>>,
    tele_right: Option<Retained<NSTextField>>,
    /// The part of the time line still to go.
    fill: Retained<NSView>,
    /// Minutes and seconds left (long breaks) or big seconds left (look-away breaks).
    time: Option<Retained<NSTextField>>,
    /// Calm 1-line gaze prompt (look-away breaks only).
    prompt: Option<Retained<NSTextField>>,
    /// Secondary safety escape shown after 45 s paused without progress (look-away breaks only).
    switch_timed: Option<Retained<NSButton>>,
    /// Primary "Skip break" button, re-centred when `switch_timed` appears.
    skip_btn: Retained<NSButton>,
    /// Screen width and control row baseline for re-centring.
    width: f64,
    control_y: f64,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static AWAY: Cell<Away> = const { Cell::new(Away { locked: false, asleep: false, displays_off: false }) };
    static NOTICE: RefCell<Option<Notice>> = const { RefCell::new(None) };
}

/// The warning before a break: "Break in 10 s" and Skip break, in a black capsule with a light edge at the top of the main
/// screen. Glass vanished against a black desktop and a light capsule was rejected (Mateus, 03.11.2026). A steady white
/// edge was rejected too: the white Aura runs round the rim like a loading ring and carries the capsule, over a
/// barely-there hairline that only holds the shape between laps.
struct Notice {
    panel: Retained<NSPanel>,
    /// The capsule, inset in the panel by `GLOW` so the Aura's glow has room.
    cap: Retained<NSView>,
    aura: Aura,
    _surface: Retained<objc2_app_kit::NSBox>,
    label: Retained<NSTextField>,
    delay: Retained<NSButton>,
    /// The fill behind Delay, so it reads as a button.
    pill: Retained<objc2_app_kit::NSBox>,
    /// Bumped by every countdown second; a countdown that stops (away, Focus) lets the capsule go.
    ticket: u64,
}

/// True when the screen is locked, the Mac is asleep, or the displays are asleep.
pub fn is_away() -> bool {
    let a = AWAY.with(|a| a.get());
    a.locked || a.asleep || a.displays_off
}

fn set_away(f: impl FnOnce(&mut Away)) {
    let was = is_away();
    AWAY.with(|a| {
        let mut v = a.get();
        f(&mut v);
        a.set(v);
    });
    let now_away = is_away();
    if now_away != was {
        crate::clipboard::set_away(now_away);
        // Immediately tick so any active break/camera shuts down BEFORE sleep suspends timers,
        // and timers re-arm immediately on unlock/wake without waiting.
        tick();
        if now_away {
            crate::sleep::reschedule();
        } else {
            crate::sleep::check();
        }
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeBreaksTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        /// The list of running apps changed (key-value observing of NSWorkspace's `runningApplications`).
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(&self, _path: Option<&NSString>, _object: Option<&AnyObject>, _change: Option<&AnyObject>, _context: *mut std::ffi::c_void) {
            crate::apps::list_changed();
            // Re-evaluate Stretchly presence immediately if breaks are enabled.
            if config::with(|s| s.breaks.enabled) {
                STATE.with(|c| {
                    if let Ok(mut slot) = c.try_borrow_mut()
                        && let Some(st) = slot.as_mut()
                    {
                        st.stretchly = stretchly_running();
                    }
                });
            }
        }

        #[unsafe(method(locked:))]
        fn locked(&self, _n: &NSNotification) {
            set_away(|a| a.locked = true);
        }

        #[unsafe(method(unlocked:))]
        fn unlocked(&self, _n: &NSNotification) {
            set_away(|a| a.locked = false);
        }

        #[unsafe(method(willSleep:))]
        fn will_sleep(&self, _n: &NSNotification) {
            set_away(|a| a.asleep = true);
        }

        #[unsafe(method(didWake:))]
        fn did_wake(&self, _n: &NSNotification) {
            set_away(|a| a.asleep = false);
        }

        #[unsafe(method(displaysSlept:))]
        fn displays_slept(&self, _n: &NSNotification) {
            set_away(|a| a.displays_off = true);
        }

        #[unsafe(method(displaysWoke:))]
        fn displays_woke(&self, _n: &NSNotification) {
            set_away(|a| a.displays_off = false);
        }

        /// Delay, in the warning or during a break: the next break comes `delay_min` of work later (a running one ends).
        #[unsafe(method(delay:))]
        fn delay(&self, _s: Option<&AnyObject>) {
            act(|s, _, _, _| s.skip_break());
            hide_notice();
        }

        #[unsafe(method(skip:))]
        fn skip(&self, _s: Option<&AnyObject>) {
            act(|s, _, _, local| s.skip(local));
        }

        #[unsafe(method(postpone:))]
        fn postpone(&self, _s: Option<&AnyObject>) {
            act(|s, r, _, _| s.postpone(r));
        }

        #[unsafe(method(switchTimed:))]
        fn switch_timed(&self, _s: Option<&AnyObject>) {
            let now = breaks::clock().0;
            let action = STATE.with(|cell| {
                let mut slot = cell.borrow_mut();
                let st = slot.as_mut()?;
                // Stop camera immediately so the webcam LED turns off and no further gaze events arrive.
                if let Some(mut cam) = st.camera.take() {
                    cam.stop();
                }
                for sc in &st.screens {
                    if let Some(vis) = &sc.visual {
                        vis.clear_visual();
                        vis.render_frame();
                        vis.setHidden(true);
                    }
                    if let Some(tl) = &sc.tele_left {
                        tl.setHidden(true);
                    }
                    if let Some(tr) = &sc.tele_right {
                        tr.setHidden(true);
                    }
                }
                let action = st.scheduler.force_timed(now);
                if let Some(b) = st.scheduler.running() {
                    refresh_look_away_ui(st, b, now);
                }
                Some(action)
            });
            if let Some(a) = action {
                apply(a);
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeBreakPanel"]
    struct BreakPanel;

    impl BreakPanel {
        /// Never in an offscreen test copy: it must not take the owner's typing.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            !crate::app::offscreen()
        }

        /// Esc skips a break that may be skipped; a strict break ignores it. Other keys stop here.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == 53 {
                act(|s, _, _, local| s.skip(local));
            }
        }
    }
);

impl BreakPanel {
    fn new(mtm: MainThreadMarker, rect: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let panel: Retained<Self> = unsafe {
            msg_send![super(this), initWithContentRect: rect,
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered, defer: false]
        };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        // Over everything, on every Space, full-screen apps included.
        panel.setLevel(NSScreenSaverWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setHidesOnDeactivate(false);
        panel.setIgnoresMouseEvents(false);
        panel.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        panel
    }
}

fn quotes_file() -> PathBuf {
    config::support_dir().join("quotes.md")
}

fn rules() -> Rules {
    config::with(|s| s.breaks.rules())
}

/// Starts the dynamic break scheduler and listens for lock, sleep and wake. Writes the built-in quotes once.
pub fn install(mtm: MainThreadMarker) {
    let path = quotes_file();
    if !path.exists() && !crate::app::test_mode() {
        let _ = livae_core::write_atomic(&path, breaks::DEFAULT_QUOTES.as_bytes());
    }
    let target = Target::new(mtm);
    observe(&target);
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    STATE.with(|c| {
        *c.borrow_mut() = Some(State {
            scheduler: Scheduler::new(),
            deck: Deck::new(seed),
            stretchly: false,
            focus_checked: 0.0,
            expected_s: 1.0,
            screens: Vec::new(),
            progress: None,
            camera: None,
            paused_since: None,
            _target: target,
            timer: None,
        })
    });
    reschedule();
}

/// Apply updated break settings immediately (closing any running break or warning when disabled) and re-arm timer.
pub fn settings_changed() {
    if !rules().enabled {
        hide_notice();
    }
    tick();
}

/// Schedule the next break wakeup from `Scheduler::next_tick_secs` (0 wakeups/hr when disabled or away).
pub fn reschedule() {
    let r = rules();
    STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let Some(st) = slot.as_mut() else { return };
        if let Some(old) = st.timer.take() {
            old.invalidate();
        }
        let (_, local) = breaks::clock();
        let Some(delay) = st.scheduler.next_tick_secs_at(&r, Some(local)) else {
            return;
        };
        st.expected_s = delay;
        let block = RcBlock::new(|_t: NonNull<NSTimer>| tick());
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(delay, false, &block) };
        timer.setTolerance((delay * 0.1).clamp(0.1, 5.0));
        unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        st.timer = Some(timer);
    });
}

fn observe(target: &Target) {
    // macOS tells when an app starts or quits, so "is Stretchly running" needs no look through all of them on a timer.
    let _: () = unsafe {
        msg_send![&*NSWorkspace::sharedWorkspace(), addObserver: target, forKeyPath: ns_string!("runningApplications"), options: 0usize, context: std::ptr::null_mut::<std::ffi::c_void>()]
    };
    crate::apps::watch_list();
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let workspace = unsafe {
        [
            (sel!(willSleep:), NSWorkspaceWillSleepNotification),
            (sel!(didWake:), NSWorkspaceDidWakeNotification),
            (sel!(displaysSlept:), NSWorkspaceScreensDidSleepNotification),
            (sel!(displaysWoke:), NSWorkspaceScreensDidWakeNotification),
        ]
    };
    for (selector, name) in workspace {
        unsafe { center.addObserver_selector_name_object(target, selector, Some(name), None) };
    }
    let distributed: Retained<AnyObject> = unsafe { msg_send![class!(NSDistributedNotificationCenter), defaultCenter] };
    let lock: [(Sel, &NSString); 2] = [(sel!(locked:), ns_string!("com.apple.screenIsLocked")), (sel!(unlocked:), ns_string!("com.apple.screenIsUnlocked"))];
    for (selector, name) in lock {
        let _: () = unsafe { msg_send![&*distributed, addObserver: target, selector: selector, name: name, object: None::<&AnyObject>] };
    }
}

pub fn idle_seconds() -> f64 {
    // kCGAnyInputEventType is ~0.
    CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, CGEventType(u32::MAX))
}

fn stretchly_running() -> bool {
    thread_local! {
        static RUNNING: RefCell<crate::apps::Running> = RefCell::new(Default::default());
    }
    RUNNING.with(|r| crate::apps::any_running(r, |_, id, name| id == Some(STRETCHLY_ID) || name.is_some_and(|n| n.starts_with("Stretchly"))))
}

/// Stretchly's macOS check: Focus is on while its menu-bar item shows. Runs `defaults` on a helper thread.
fn check_focus() {
    if FOCUS_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let on = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "com.apple.controlcenter", "NSStatusItem Visible FocusModes"])
            .output()
            .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "1")
            .unwrap_or(false);
        FOCUS.store(on, Ordering::SeqCst);
        FOCUS_BUSY.store(false, Ordering::SeqCst);
    });
}

/// Not a moment to put anything on screen: Focus is on, or the app in front runs full screen (a film, a
/// presentation). Focus is read again at most every five seconds, by the same helper the breaks use.
pub fn quiet(mtm: MainThreadMarker) -> bool {
    use objc2_app_kit::{NSApplication, NSApplicationPresentationOptions};
    use std::sync::atomic::AtomicU64;
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    // A test copy shows its windows whatever the owner is doing, so they can be checked.
    if crate::app::test_mode() {
        return false;
    }
    let now = breaks::clock().0 as u64;
    if now.saturating_sub(CHECKED.load(Ordering::SeqCst)) >= 5 {
        CHECKED.store(now, Ordering::SeqCst);
        check_focus();
    }
    let full_screen = NSApplication::sharedApplication(mtm).currentSystemPresentationOptions().contains(NSApplicationPresentationOptions::FullScreen);
    full_screen || FOCUS.load(Ordering::SeqCst)
}

fn tick() {
    let r = rules();
    let action = STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return None };
        let st = slot.as_mut()?;
        let test = crate::app::test_mode();
        let away = AWAY.with(|a| a.get());
        let is_away = !test && (away.locked || away.asleep || away.displays_off);
        if r.enabled && !is_away {
            st.stretchly = stretchly_running();
        }
        let (now, local) = breaks::clock();
        let t = Tick {
            now,
            local,
            idle: if test { 0.0 } else { idle_seconds() },
            away: is_away,
            focus: !test && (FOCUS.load(Ordering::SeqCst) || crate::sleep::showing()),
            other_app: st.stretchly && !test,
        };
        let completed_look_away = st.scheduler.running().is_some_and(|b| b.is_look_away() && b.left(now) <= 0.0);
        let mut action = st.scheduler.tick_with_interval(&r, t, st.expected_s);
        let already_degraded = st.scheduler.running().is_some_and(|b| matches!(b.gaze, Some(GazeState::Degraded(_))));
        if action == Action::None
            && !already_degraded
            && let Some(cam) = st.camera.as_mut()
            && let Some(stalled) = cam.check_stall(now)
        {
            action = st.scheduler.set_gaze(now, stalled);
        }
        // Focus matters only near a break, or while it holds one; reading it starts a process.
        let near = match st.scheduler.status(&r) {
            Status::Next { seconds, .. } => seconds <= r.notice + 35.0,
            Status::Focus => true,
            _ => false,
        };
        if near && now - st.focus_checked >= 5.0 {
            st.focus_checked = now;
            check_focus();
        }
        if let Some(b) = st.scheduler.running() {
            refresh_look_away_ui(st, b, now);
        }
        Some((action, completed_look_away && action == Action::End && !t.away))
    });
    if let Some((a, completed_look_away)) = action {
        apply(a);
        if completed_look_away {
            done_chime();
        }
    }
    reschedule();
}

fn refresh_look_away_ui(st: &mut State, b: Break, now: f64) {
    let text = if b.is_look_away() {
        breaks::countdown(b.left(now))
    } else {
        breaks::minutes_seconds(b.left(now))
    };
    let left = NSString::from_str(&text);
    for time in st.screens.iter().filter_map(|s| s.time.as_ref()) {
        time.setStringValue(&left);
    }
    if b.is_look_away() {
        if b.counting {
            st.paused_since = None;
        } else {
            st.paused_since.get_or_insert(now);
        }
        let degraded = matches!(b.gaze, Some(GazeState::Degraded(_)));
        let show_escape = st.paused_since.is_some_and(|s| now - s >= 45.0) && !degraded;
        let prompt = match b.gaze.unwrap_or(GazeState::Starting) {
            GazeState::Degraded(GazeReason::ModelMissing)
                if matches!(livae_core::gaze::download_status(&config::support_dir()), livae_core::gaze::DownloadStatus::Downloading) =>
            {
                "Downloading gaze model: running timed break"
            }
            other => other.prompt(),
        };
        let prompt_ns = NSString::from_str(prompt);
        let fill_alpha = if b.counting { 1.0 } else { 0.35 };
        let away = b.counting && !degraded;
        for sc in &st.screens {
            if let Some(vis) = &sc.visual {
                if degraded {
                    if !vis.isHidden() {
                        vis.clear_visual();
                        vis.render_frame();
                        vis.setHidden(true);
                    }
                } else {
                    vis.setHidden(false);
                    vis.set_looking_away(away);
                }
            }
            if let Some(tl) = &sc.tele_left {
                tl.setHidden(degraded);
            }
            if let Some(tr) = &sc.tele_right {
                tr.setHidden(degraded);
            }
            if let Some(p) = &sc.prompt {
                p.setStringValue(&prompt_ns);
            }
            if let Some(btn) = &sc.switch_timed {
                let was_hidden = btn.isHidden();
                btn.setHidden(!show_escape);
                if was_hidden != !show_escape {
                    let hit = tokens::size::HIT;
                    let sw = btn.frame().size.width;
                    let dw = sc.skip_btn.frame().size.width;
                    let spacing = tokens::space::S2;
                    if show_escape {
                        let start = ((sc.width - sw - dw - spacing) / 2.0).round();
                        btn.setFrame(NSRect::new(NSPoint::new(start, sc.control_y), NSSize::new(sw, hit)));
                        sc.skip_btn.setFrame(NSRect::new(NSPoint::new(start + sw + spacing, sc.control_y), NSSize::new(dw, hit)));
                    } else {
                        let start = ((sc.width - dw) / 2.0).round();
                        sc.skip_btn.setFrame(NSRect::new(NSPoint::new(start, sc.control_y), NSSize::new(dw, hit)));
                    }
                }
            }
            sc.fill.setAlphaValue(fill_alpha);
        }
    }
}

fn on_visual(update: RangefinderUpdate) {
    STATE.with(|cell| {
        let slot = cell.borrow();
        let Some(st) = slot.as_ref() else { return };
        let Some(b) = st.scheduler.running() else { return };
        if matches!(b.gaze, Some(GazeState::Degraded(_))) {
            return;
        }
        let counting = b.counting;
        let mut update = Some(update);
        for sc in &st.screens {
            if let Some(vis) = &sc.visual
                && let Some(u) = update.take()
            {
                vis.push_update(u);
                let (yaw, pitch, present) = vis.telemetry();
                if let Some(tr) = &sc.tele_right {
                    let status = if counting {
                        "RESTING"
                    } else if present {
                        "EYES ON SCREEN"
                    } else {
                        "SEARCHING"
                    };
                    let s = if present {
                        format!("YAW {yaw:+.1}° · PITCH {pitch:+.1}° · {status}")
                    } else {
                        status.to_string()
                    };
                    tr.setStringValue(&NSString::from_str(&s));
                }
            }
        }
    });
}

fn on_gaze(now: f64, state: GazeState) {
    let action = STATE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let st = slot.as_mut()?;
        let was_look_away = st.scheduler.running().is_some_and(|b| b.is_look_away());
        let action = st.scheduler.set_gaze(now, state);
        if let Some(b) = st.scheduler.running() {
            refresh_look_away_ui(st, b, now);
        }
        Some((action, was_look_away && action == Action::End))
    });
    if let Some((a, completed)) = action {
        apply(a);
        if completed {
            done_chime();
        }
    }
}

/// Run `f` on the scheduler with the current settings and time, then do what it returns.
fn act(f: impl FnOnce(&mut Scheduler, &Rules, f64, NaiveDateTime) -> Action) {
    let r = rules();
    let (now, local) = breaks::clock();
    let action = STATE.with(|c| c.borrow_mut().as_mut().map(|st| f(&mut st.scheduler, &r, now, local)));
    if let Some(a) = action {
        apply(a);
    }
}

fn apply(action: Action) {
    match action {
        Action::None => return,
        Action::Notice { seconds, long } => notice(seconds, long),
        Action::Start(b) => {
            crate::sleep::hide_for_other();
            hide_notice();
            show(b)
        }
        Action::End => hide(),
    }
    // The mark's dot says a break is due while the warning counts down.
    crate::app::refresh_mark();
}

pub fn pause_for(minutes: u32) {
    act(|s, _, _, local| s.pause_for(local, minutes));
    hide_notice();
    reschedule();
    crate::app::refresh_mark();
}

pub fn pause_until_morning() {
    act(|s, _, _, local| s.pause_until_morning(local));
    hide_notice();
    reschedule();
    crate::app::refresh_mark();
}

pub fn resume() {
    act(|s, _, _, _| {
        s.resume();
        Action::None
    });
    hide_notice();
    reschedule();
    crate::app::refresh_mark();
}

/// Ends a break that may be skipped; otherwise the next break comes a full interval from now.
pub fn skip_to_next_break() {
    act(|s, _, _, local| s.skip_to_next(local));
    hide_notice();
    reschedule();
    crate::app::refresh_mark();
}

/// The coming break, now (long when a long one is due). Nothing while Stretchly Zen runs.
pub fn start_now() {
    act(|s, r, now, _| s.start_now(r, now, None));
    reschedule();
}

/// `--break mini|long`: a break at once, of that kind.
/// `--notice [long]` in a test copy: the warning counting down from 10 s, without the break after it.
pub fn show_test_notice(long: bool) {
    for i in 0..10u32 {
        let _ = dispatch2::DispatchQueue::main().after(dispatch2::DispatchTime::NOW.time(i as i64 * 1_000_000_000), move || notice(10 - i, long));
    }
}

pub fn show_test_break(long: bool) {
    act(|s, r, now, _| s.start_now(r, now, Some(long)));
}

/// `--break look-away`: a look-away break at once (without altering saved settings).
pub fn show_test_look_away() {
    act(|s, r, now, _| {
        let mut lr = r.clone();
        lr.enabled = true;
        lr.mini_seconds = 20.0;
        lr.notice = 3.0;
        s.start_now_mode(&lr, now, Some(false), Some(BreakMode::LookAway))
    });
}

/// A break is due: its warning is counting down (the menu-bar mark and menu say so).
pub fn due() -> bool {
    let r = rules();
    STATE.with(|c| c.try_borrow().ok().and_then(|st| st.as_ref().map(|st| st.scheduler.due(&r)))).unwrap_or(false)
}

/// A break is on screen.
pub fn on_screen() -> bool {
    STATE.with(|c| c.try_borrow().ok().and_then(|st| st.as_ref().map(|st| !st.screens.is_empty()))).unwrap_or(false)
}

/// "Next break in 12 min", "Paused until 06:00", "Stretchly is running", …
pub fn status_line() -> String {
    let r = rules();
    STATE.with(|c| c.borrow().as_ref().map(|st| st.scheduler.status(&r).line())).unwrap_or_default()
}

const NOTICE_H: f64 = 48.0;
/// Delay's fill: a 32 pt pointer target, inset 8 pt so its corners follow the capsule's.
const PILL_H: f64 = 32.0;
const PILL_INSET: f64 = 8.0;

fn build_notice(mtm: MainThreadMarker) -> Option<Notice> {
    let target = STATE.with(|c| c.borrow().as_ref().map(|st| st._target.clone()))?;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, NOTICE_H)),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setLevel(objc2_app_kit::NSStatusWindowLevel);
    panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
    unsafe { panel.setReleasedWhenClosed(false) };
    // Opaque true black (no desktop showing through) inside a barely-there hairline; the Aura does the lighting.
    let surface = ui::band(mtm, NOTICE_H / 2.0);
    surface.setFillColor(&ui::rgb(INK));
    surface.setBorderWidth(EDGE_W);
    surface.setBorderColor(&ui::white(EDGE_ALPHA));
    surface.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    let label = ui::label(mtm, text::BODY.size, TEXT);
    label.setFont(Some(&crate::font::sans(text::BODY.size, unsafe { NSFontWeightSemibold })));
    let delay = quiet_button(mtm, "Skip break", sel!(delay:), &target);
    // Delay, the one action: a light pill with black text, the brightest thing in the capsule.
    let pill = ui::band(mtm, PILL_H / 2.0);
    pill.setFillColor(&ui::rgb(TEXT));
    let root = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0 + 2.0 * GLOW, NOTICE_H + 2.0 * GLOW)));
    let cap = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(GLOW, GLOW), NSSize::new(320.0, NOTICE_H)));
    cap.setClipsToBounds(false);
    root.setClipsToBounds(false);
    // A test copy draws on black, so a snapshot (which flattens clear pixels to white) shows the glow as on a dark desktop.
    if crate::app::offscreen() {
        panel.setBackgroundColor(Some(&NSColor::blackColor()));
    }
    surface.setFrame(cap.bounds());
    let aura = Aura::new(mtm);
    cap.addSubview(&surface);
    cap.addSubview(&aura.view);
    cap.addSubview(&label);
    cap.addSubview(&pill);
    cap.addSubview(&delay);
    root.addSubview(&cap);
    panel.setContentView(Some(&root));
    Some(Notice { panel, cap, aura, _surface: surface, label, delay, pill, ticket: 0 })
}

/// Room round the capsule for the Aura's glow.
const GLOW: f64 = 16.0;
/// One lap of the Aura at 10 s; it speeds up to 1.76 s a lap at 1 s.
const TURN: f64 = 3.2;

/// The white Aura (Mateus chose white, 03.11.2026): a short arc of light runs round the capsule's edge, brighter and
/// faster as the break nears. A conic sweep turns inside a mask that keeps only the edge; its glow sits on the
/// host. Under reduced motion the Aura stays away and the edge alone carries the capsule.
struct Aura {
    view: Retained<NSView>,
    host: Retained<CALayer>,
    rim: Retained<CALayer>,
    ring: Retained<CALayer>,
    sweep: Retained<CAGradientLayer>,
}

impl Aura {
    fn new(mtm: MainThreadMarker) -> Aura {
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        view.setWantsLayer(true);
        // The glow spreads past the capsule: nothing between it and the panel may clip.
        view.setClipsToBounds(false);
        let host = CALayer::new();
        host.setMasksToBounds(false);
        host.setShadowColor(Some(&NSColor::whiteColor().CGColor()));
        host.setShadowOpacity(1.0);
        host.setShadowRadius(8.0);
        host.setShadowOffset(CGSize::new(0.0, 0.0));
        let rim = CALayer::new();
        let ring = CALayer::new();
        ring.setBorderWidth(AURA_W);
        ring.setBorderColor(Some(&NSColor::blackColor().CGColor()));
        unsafe { rim.setMask(Some(&ring)) };
        let sweep = CAGradientLayer::new();
        sweep.setType(unsafe { kCAGradientLayerConic });
        sweep.setStartPoint(CGPoint::new(0.5, 0.5));
        sweep.setEndPoint(CGPoint::new(0.5, 1.0));
        sweep.setLocations(Some(&NSArray::from_retained_slice(&[0.0, 0.18, 0.30, 0.38, 0.52, 1.0].map(NSNumber::numberWithDouble))));
        rim.addSublayer(&sweep);
        host.addSublayer(&rim);
        if let Some(layer) = view.layer() {
            layer.addSublayer(&host);
        }
        let aura = Aura { view, host, rim, ring, sweep };
        aura.light(0.55);
        aura
    }

    /// The arc: clear, a lead-in at `lead` alpha, full white at its head, clear again (the approved preview's stops).
    fn light(&self, lead: f64) {
        let stops = [0.0, 0.0, lead, 1.0, 0.0, 0.0].map(|a| NSColor::colorWithWhite_alpha(1.0, a).CGColor());
        let as_object = |c: &CGColor| -> &AnyObject { unsafe { &*(c as *const CGColor as *const AnyObject) } };
        let colors: Vec<&AnyObject> = stops.iter().map(|c| as_object(c)).collect();
        unsafe { self.sweep.setColors(Some(&NSArray::from_slice(&colors))) };
    }

    /// Fit the capsule (`w` by `h`) and step to `seconds` left out of `total`; `fresh` starts the run from the top.
    fn tick(&self, w: f64, h: f64, seconds: u32, total: f64, fresh: bool) {
        let reduce = crate::motion::reduce();
        self.view.setHidden(reduce);
        if reduce {
            return;
        }
        self.view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
        let d = (w * w + h * h).sqrt();
        crate::motion::now(|| {
            let bounds = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h));
            self.host.setFrame(bounds);
            self.rim.setFrame(bounds);
            self.ring.setFrame(bounds);
            self.ring.setCornerRadius(h / 2.0);
            // A square as wide as the capsule's diagonal, so the turning sweep always covers the edge.
            self.sweep.setBounds(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(d, d)));
            self.sweep.setPosition(CGPoint::new(w / 2.0, h / 2.0));
        });
        let span = total.clamp(1.0, 10.0);
        let left = f64::from(seconds).clamp(1.0, span);
        let progress = if span <= 1.0 { 1.0 } else { (span - left) / (span - 1.0) };
        if fresh {
            self.sweep.removeAllAnimations();
            self.sweep.setSpeed(1.0);
            self.sweep.setTimeOffset(0.0);
            self.sweep.setBeginTime(0.0);
            let turn = CABasicAnimation::animationWithKeyPath(Some(ns_string!("transform.rotation.z")));
            unsafe {
                turn.setFromValue(Some(&NSNumber::new_f64(0.0)));
                // Clockwise on screen, as in the approved preview.
                turn.setToValue(Some(&NSNumber::new_f64(-std::f64::consts::TAU)));
            }
            turn.setDuration(TURN);
            turn.setRepeatCount(f32::INFINITY);
            turn.setRemovedOnCompletion(false);
            self.sweep.addAnimation_forKey(&turn, Some(ns_string!("livae.aura")));
        }
        // A new speed from where the arc is now: speeds up cleanly over `span` seconds (3 s or 10 s), no jump.
        let local = self.sweep.convertTime_fromLayer(CACurrentMediaTime(), None);
        self.sweep.setTimeOffset(local);
        self.sweep.setBeginTime(CACurrentMediaTime());
        self.sweep.setSpeed((TURN / (TURN - progress * 1.44)) as f32);
        // Brighter as it nears: the lead-in grows from 0.55 to full white at 1 s.
        self.light(0.55 + 0.45 * progress);
    }

    /// Stop the infinite rotation animation when the notice capsule hides so WindowServer burns 0 GPU idle.
    fn stop(&self) {
        self.sweep.removeAnimationForKey(ns_string!("livae.aura"));
    }
}

/// True black: the warning's surface, and Delay's text on its light pill.
const INK: [u8; 3] = [0, 0, 0];
/// The capsule's edge: a faint hairline under the Aura, never a steady white border (Mateus, 03.11.2026).
const EDGE_W: f64 = 1.5;
const EDGE_ALPHA: f64 = 0.08;
/// The Aura's line, a little wider than the hairline so its light radiates.
const AURA_W: f64 = 2.0;

thread_local! {
    /// When the last chime played, so a break that follows its warning does not chime twice.
    static CHIMED: Cell<f64> = const { Cell::new(0.0) };
}

/// The break chime (macOS "Glass"): with the warning, or with a break that comes without one. Never from a test copy.
fn chime() {
    if !config::get().breaks.sound {
        return;
    }
    if crate::app::offscreen() {
        eprintln!("livae: break chime (silent in a test copy)");
        CHIMED.with(|c| c.set(unix_now()));
        return;
    }
    CHIMED.with(|c| c.set(unix_now()));
    if let Some(sound) = objc2_app_kit::NSSound::soundNamed(ns_string!("Glass")) {
        sound.play();
    }
}

/// Gentle chime when a look-away break completes so the user knows they can look back.
fn done_chime() {
    if !config::get().breaks.sound {
        return;
    }
    if crate::app::offscreen() {
        eprintln!("livae: look-away break done chime (silent in a test copy)");
        return;
    }
    if let Some(sound) = objc2_app_kit::NSSound::soundNamed(ns_string!("Glass")) {
        sound.play();
    }
}

/// The countdown second `seconds` before a break: the capsule appears (popping in the first time) and counts down;
/// it goes when the break starts, Delay is pressed, or the countdown stops.
fn notice(seconds: u32, long: bool) {
    let mtm = MainThreadMarker::new().unwrap();
    let ticket = NOTICE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = build_notice(mtm);
        }
        let n = slot.as_mut()?;
        n.label.setStringValue(&NSString::from_str(&format!("{} in {seconds} s", if long { "Long break" } else { "Break" })));
        n.label.sizeToFit();
        n.delay.setTitle(ns_string!("Skip break"));
        n.delay.setAttributedTitle(&styled(&n.delay.title().to_string(), &crate::font::sans(text::LABEL.size, unsafe { NSFontWeightSemibold }), INK, text::LABEL.leading));
        n.delay.sizeToFit();
        // The label fits its widest count ("in 10 s"), so the button stays put as the seconds tick down.
        let (pad, gap) = (tokens::space::S6, tokens::space::S4);
        let label_w = n.label.frame().size.width.max(110.0);
        let (bw, bh) = (n.delay.frame().size.width, n.delay.frame().size.height);
        let pill_w = bw + 2.0 * tokens::space::S4;
        let w = pad + label_w + gap + pill_w + PILL_INSET;
        let pill_x = w - PILL_INSET - pill_w;
        n.pill.setFrame(NSRect::new(NSPoint::new(pill_x, (NOTICE_H - PILL_H) / 2.0), NSSize::new(pill_w, PILL_H)));
        n.delay.setFrame(NSRect::new(NSPoint::new(pill_x, (NOTICE_H - bh) / 2.0), NSSize::new(pill_w, bh)));
        // One line of two sizes: the title sits on Delay's baseline (centring each box left it 1 pt off).
        let lh = n.label.frame().size.height;
        let baseline = n.delay.frame().origin.y + n.delay.baselineOffsetFromBottom();
        n.label.setFrame(NSRect::new(NSPoint::new(pad, (baseline - n.label.baselineOffsetFromBottom()).round()), NSSize::new(label_w, lh)));
        let origin = if crate::app::offscreen() {
            NSPoint::new(ui::OFFSCREEN, ui::OFFSCREEN)
        } else {
            let f = NSScreen::mainScreen(mtm).map(|s| s.visibleFrame()).unwrap_or(NSRect::ZERO);
            NSPoint::new(f.origin.x + (f.size.width - w) / 2.0 - GLOW, f.origin.y + f.size.height - tokens::space::S4 - NOTICE_H - GLOW)
        };
        let shown = crate::motion::shown(&n.panel);
        n.panel.setFrame_display(NSRect::new(origin, NSSize::new(w + 2.0 * GLOW, NOTICE_H + 2.0 * GLOW)), true);
        n.cap.setFrame(NSRect::new(NSPoint::new(GLOW, GLOW), NSSize::new(w, NOTICE_H)));
        n._surface.setFrame(n.cap.bounds());
        let total = rules().notice.max(1.0);
        n.aura.tick(w, NOTICE_H, seconds, total, !shown);
        if !shown {
            n.panel.orderFrontRegardless();
            ui::test_backdrop(&n.panel);
            crate::motion::show(&n.panel, crate::motion::Kind::Bloom);
            chime();
        }
        n.ticket += 1;
        Some(n.ticket)
    });
    let Some(ticket) = ticket else { return };
    let after = dispatch2::DispatchTime::NOW.time(1_600_000_000);
    let _ = dispatch2::DispatchQueue::main().after(after, move || {
        if NOTICE.with(|c| c.borrow().as_ref().is_some_and(|n| n.ticket == ticket)) {
            hide_notice();
        }
    });
}

fn hide_notice() {
    NOTICE.with(|c| {
        if let Some(n) = c.borrow_mut().as_mut() {
            n.ticket += 1;
            n.aura.stop();
            if crate::motion::shown(&n.panel) {
                crate::motion::hide(&n.panel, crate::motion::Kind::Bloom);
            }
        }
    });
}

/// The quotes in `quotes.md` (the built-in 13 when the file is missing or empty). Livae for Zen gets the same list.
pub fn quotes() -> Vec<Quote> {
    breaks::load_quotes(&quotes_file())
}

fn next_quote() -> Quote {
    let mut quotes = quotes();
    let i = STATE.with(|c| c.borrow_mut().as_mut().and_then(|st| st.deck.next(quotes.len()))).unwrap_or(0);
    quotes.swap_remove(i.min(quotes.len().saturating_sub(1)))
}

/// Centred text with a fixed line height.
fn styled(text: &str, font: &NSFont, color: [u8; 3], leading: f64) -> Retained<NSAttributedString> {
    let para: Retained<AnyObject> = unsafe { msg_send![class!(NSMutableParagraphStyle), new] };
    unsafe {
        let _: () = msg_send![&*para, setAlignment: NSTextAlignment::Center];
        let _: () = msg_send![&*para, setMinimumLineHeight: leading];
        let _: () = msg_send![&*para, setMaximumLineHeight: leading];
    }
    let color = ui::rgb(color);
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &[font as &AnyObject, &*color as &AnyObject, &*para]);
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs)) }
}

fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A text-only control (Skip, Postpone), quiet so it never competes with the quote.
fn quiet_button(mtm: MainThreadMarker, title: &str, action: Sel, target: &Target) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target as &AnyObject), Some(action), mtm) };
    b.setBordered(false);
    let font = crate::font::sans(text::LABEL.size, unsafe { NSFontWeightMedium });
    b.setAttributedTitle(&styled(title, &font, SECONDARY, text::LABEL.leading));
    b.sizeToFit();
    b
}

/// A vignette over the blurred desktop: black at 0.40 in the middle, where the quote is, deepening to 0.92 at the
/// corners, so the desktop shows softly behind the words and the edges stay OLED black (the approved preview).
fn shade(mtm: MainThreadMarker, size: NSSize) -> Retained<NSView> {
    let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), size));
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    view.setWantsLayer(true);
    let layer = CAGradientLayer::new();
    layer.setType(unsafe { objc2_quartz_core::kCAGradientLayerRadial });
    layer.setStartPoint(CGPoint::new(0.5, 0.5));
    layer.setEndPoint(CGPoint::new(1.0, 1.0));
    let stops = [0.40, 0.55, 0.80, 0.92].map(|a| NSColor::colorWithWhite_alpha(0.0, a).CGColor());
    // CGColor is toll-free bridged to an object, which is what the layer's colour array holds.
    let as_object = |c: &CGColor| -> &AnyObject { unsafe { &*(c as *const CGColor as *const AnyObject) } };
    let colors: Vec<&AnyObject> = stops.iter().map(|c| as_object(c)).collect();
    unsafe { layer.setColors(Some(&NSArray::from_slice(&colors))) };
    layer.setLocations(Some(&NSArray::from_retained_slice(&[0.0, 0.45, 0.8, 1.0].map(NSNumber::numberWithDouble))));
    view.setLayer(Some(&layer));
    view
}

/// A layer-backed bar in one colour with round ends.
fn bar(mtm: MainThreadMarker, frame: NSRect, color: &NSColor) -> Retained<NSView> {
    let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setBackgroundColor(Some(&color.CGColor()));
        layer.setCornerRadius(LINE_H / 2.0);
    }
    view
}

fn build(
    mtm: MainThreadMarker,
    frame: NSRect,
    b: &Break,
    quote: Option<&Quote>,
    postpone: Option<u32>,
    target: &Target,
    is_primary: bool,
) -> Screen {
    let (w, h) = (frame.size.width, frame.size.height);
    let panel = BreakPanel::new(mtm, frame);
    // The desktop, strongly blurred (the system's dark HUD blur, as Stretchly's break had); the shade dims it.
    let blur = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
    blur.setMaterial(NSVisualEffectMaterial::HUDWindow);
    blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    blur.setState(NSVisualEffectState::Active);
    panel.setContentView(Some(&blur));
    let v: &NSView = &blur;

    let mut visual_view: Option<Retained<MetalVisualView>> = None;
    let mut tele_left: Option<Retained<NSTextField>> = None;
    let mut tele_right: Option<Retained<NSTextField>> = None;

    // Always keep the OLED vignette underneath so degrading from Metal visual to timed mode never exposes bright desktop.
    v.addSubview(&shade(mtm, frame.size));
    if b.is_look_away() && is_primary && !crate::app::offscreen()
        && let Some(mv) = MetalVisualView::new(mtm, NSRect::new(NSPoint::new(0.0, 0.0), frame.size))
    {
        v.addSubview(&mv);
        visual_view = Some(mv);
    }

    let mut look_away_time: Option<Retained<NSTextField>> = None;
    let mut prompt_field: Option<Retained<NSTextField>> = None;

    let delay = quiet_button(mtm, "Skip break", sel!(delay:), target);
    let switch_timed = b.is_look_away().then(|| {
        let btn = quiet_button(mtm, "Switch to timed", sel!(switchTimed:), target);
        btn.setHidden(true);
        btn
    });
    let visible_buttons: Vec<Retained<NSButton>> = postpone
        .map(|m| quiet_button(mtm, &format!("Postpone {m} min"), sel!(postpone:), target))
        .into_iter()
        .chain([delay.clone()])
        .collect();
    let row_h = text::LABEL.leading;
    let below = if b.long { TIME_GAP + row_h } else { 0.0 } + if visible_buttons.is_empty() { 0.0 } else { CONTROL_GAP + row_h };
    let line_y = if visible_buttons.is_empty() { LINE_Y } else { LINE_Y.max(below + tokens::space::S8) };

    if b.is_look_away() {
        // Look-away mode: NO quotes. Calm large tabular seconds and a single quiet gaze prompt.
        let count_sz = if visual_view.is_some() { 54.0 } else { 48.0 };
        let count = ui::label(mtm, count_sz, TEXT);
        count.setFont(Some(&crate::font::digits(count_sz, unsafe { NSFontWeightRegular })));
        count.setAlignment(NSTextAlignment::Center);
        count.setStringValue(&NSString::from_str(&breaks::countdown(b.seconds)));
        let count_h = count_sz + 10.0;
        let prompt = ui::label(mtm, text::BODY.size, SECONDARY);
        prompt.setAlignment(NSTextAlignment::Center);
        prompt.setStringValue(&NSString::from_str(b.gaze.unwrap_or(GazeState::Starting).prompt()));
        let prompt_h = text::BODY.leading;
        let col = ui::fit(w - 2.0 * tokens::space::S12, tokens::space::S32 * 2.0, MEASURE);
        let cx = ((w - col) / 2.0).round();
        if visual_view.is_some() {
            let prompt_y = (h * 0.21).max(line_y + 42.0).round();
            let count_y = prompt_y + prompt_h + 10.0;
            count.setFrame(NSRect::new(NSPoint::new(cx, count_y), NSSize::new(col, count_h)));
            prompt.setFrame(NSRect::new(NSPoint::new(cx, prompt_y), NSSize::new(col, prompt_h)));
        } else {
            let block = count_h + tokens::space::S3 + prompt_h;
            let top = (h * (1.0 - FROM_TOP) + block / 2.0).round().min(h - tokens::space::S12);
            count.setFrame(NSRect::new(NSPoint::new(cx, top - count_h), NSSize::new(col, count_h)));
            prompt.setFrame(NSRect::new(NSPoint::new(cx, top - count_h - tokens::space::S3 - prompt_h), NSSize::new(col, prompt_h)));
        }
        v.addSubview(&count);
        v.addSubview(&prompt);
        look_away_time = Some(count);
        prompt_field = Some(prompt);

        if visual_view.is_some() {
            let tl = ui::label(mtm, 10.5, SECONDARY);
            tl.setFont(Some(&crate::font::digits(10.5, unsafe { NSFontWeightMedium })));
            tl.setAlphaValue(0.46);
            tl.setStringValue(ns_string!("LOCAL 3D · 0 FRAMES SAVED"));
            tl.setFrame(NSRect::new(NSPoint::new(36.0, 28.0), NSSize::new(360.0, 16.0)));
            v.addSubview(&tl);
            tele_left = Some(tl);

            let tr = ui::label(mtm, 10.5, SECONDARY);
            tr.setFont(Some(&crate::font::digits(10.5, unsafe { NSFontWeightMedium })));
            tr.setAlignment(NSTextAlignment::Right);
            tr.setAlphaValue(0.46);
            tr.setStringValue(ns_string!("STARTING"));
            tr.setFrame(NSRect::new(NSPoint::new(w - 36.0 - 380.0, 28.0), NSSize::new(380.0, 16.0)));
            v.addSubview(&tr);
            tele_right = Some(tr);
        }
    } else if let Some(quote) = quote {
        // The quote with the owner's line breaks, and its author.
        let column = ui::fit(w - 2.0 * tokens::space::S12, tokens::space::S32 * 2.0, MEASURE);
        let x = ((w - column) / 2.0).round();
        let font = crate::font::sans(QUOTE, unsafe { NSFontWeightRegular });
        let words = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        words.setSelectable(false);
        words.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        words.setAttributedStringValue(&styled(&quote.text, &font, TEXT, (QUOTE * QUOTE_LEADING).round()));
        let fit = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(column, 10_000.0));
        let words_h = words.cell().map(|c| c.cellSizeForBounds(fit).height).unwrap_or(QUOTE * QUOTE_LEADING).ceil();
        let (gap, author_h) = if quote.author.is_some() { (AUTHOR_GAP, text::BODY.leading) } else { (0.0, 0.0) };
        let block = words_h + gap + author_h;
        let top = (h * (1.0 - FROM_TOP) + block / 2.0).round().min(h - tokens::space::S12);
        words.setFrame(NSRect::new(NSPoint::new(x, top - words_h), NSSize::new(column, words_h)));
        v.addSubview(&words);
        if let Some(name) = &quote.author {
            let author = ui::label(mtm, text::BODY.size, SECONDARY);
            author.setAlignment(NSTextAlignment::Center);
            author.setStringValue(&NSString::from_str(name));
            author.setFrame(NSRect::new(NSPoint::new(x, top - words_h - gap - author_h), NSSize::new(column, author_h)));
            v.addSubview(&author);
        }
    }

    // The time line; long breaks add minutes and seconds under it, then the controls. When controls show,
    // the stack rises so they keep a margin above the bottom edge.
    let track = bar(mtm, NSRect::new(NSPoint::new(((w - LINE_W) / 2.0).round(), line_y), NSSize::new(LINE_W, LINE_H)), &ui::white(0.12));
    let fill = bar(mtm, NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(LINE_W, LINE_H)), &ui::rgb(TEXT));
    if b.is_look_away() && !b.counting {
        fill.setAlphaValue(0.35);
    }
    track.addSubview(&fill);
    v.addSubview(&track);

    let mut row_top = line_y;
    let long_time = b.long.then(|| {
        let t = ui::label(mtm, text::LABEL.size, SECONDARY);
        t.setFont(Some(&crate::font::digits(text::LABEL.size, unsafe { NSFontWeightRegular })));
        t.setAlignment(NSTextAlignment::Center);
        t.setStringValue(&NSString::from_str(&breaks::minutes_seconds(b.seconds)));
        row_top = line_y - TIME_GAP - row_h;
        t.setFrame(NSRect::new(NSPoint::new((w - 200.0) / 2.0, row_top), NSSize::new(200.0, row_h)));
        v.addSubview(&t);
        t
    });

    let row_y = row_top - CONTROL_GAP - row_h;
    let hit = tokens::size::HIT;
    let control_y = row_y + (row_h - hit) / 2.0;
    let widths: Vec<f64> = visible_buttons.iter().map(|b| b.frame().size.width + 2.0 * tokens::space::S3).collect();
    let spacing = tokens::space::S2;
    let mut bx = ((w - widths.iter().sum::<f64>() - spacing * widths.len().saturating_sub(1) as f64) / 2.0).round();
    for (button, bw) in visible_buttons.iter().zip(widths) {
        button.setFrame(NSRect::new(NSPoint::new(bx, control_y), NSSize::new(bw, hit)));
        v.addSubview(button);
        bx += bw + spacing;
    }
    if let Some(btn) = &switch_timed {
        let sw = btn.frame().size.width + 2.0 * tokens::space::S3;
        btn.setFrame(NSRect::new(NSPoint::new(0.0, control_y), NSSize::new(sw, hit)));
        v.addSubview(btn);
    }

    Screen {
        panel,
        _blur: blur,
        visual: visual_view,
        tele_left,
        tele_right,
        fill,
        time: look_away_time.or(long_time),
        prompt: prompt_field,
        switch_timed,
        skip_btn: delay,
        width: w,
        control_y,
    }
}

/// Draws the time line (60 fps look-away with live Metal Rangefinder, 20 fps mini break, 4 fps long break).
fn start_progress(b: Break) -> Retained<NSTimer> {
    let step = RcBlock::new(|_t: NonNull<NSTimer>| {
        STATE.with(|c| {
            let slot = c.borrow();
            let Some(st) = slot.as_ref() else { return };
            let Some(b) = st.scheduler.running() else { return };
            let left = b.left(unix_now());
            let width = LINE_W * (left / b.seconds.max(1.0)).clamp(0.0, 1.0);
            let label = b.is_look_away().then(|| NSString::from_str(&breaks::countdown(left)));
            for s in &st.screens {
                if let Some(vis) = &s.visual
                    && !vis.isHidden()
                {
                    vis.render_frame();
                }
                if (s.fill.frame().size.width - width).abs() >= 0.25 {
                    s.fill.setFrameSize(NSSize::new(width, LINE_H));
                }
                if let (Some(t), Some(ns)) = (&s.time, &label)
                    && t.stringValue() != *ns
                {
                    t.setStringValue(ns);
                }
            }
        })
    });
    let hz = if b.is_look_away() {
        60.0
    } else if b.long {
        4.0
    } else {
        20.0
    };
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / hz, true, &step) };
    unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    timer
}

unsafe extern "C" {
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// Infer whether additional displays sit to the left or right of the camera's display.
/// Anchors on the built-in laptop display when present; on multi-monitor desktops with no built-in
/// display (external webcam position unknown), widens both sides so neither monitor counts as away.
fn monitor_layout(mtm: MainThreadMarker) -> MonitorLayout {
    if crate::app::offscreen() {
        return MonitorLayout::default();
    }
    let screens = NSScreen::screens(mtm);
    if screens.len() <= 1 {
        return MonitorLayout::default();
    }
    let key = ns_string!("NSScreenNumber");
    let mut builtin: Option<NSRect> = None;
    let mut frames = Vec::with_capacity(screens.len());
    for s in screens.iter() {
        let f = s.frame();
        frames.push(f);
        if builtin.is_none()
            && let Some(num) = s.deviceDescription().objectForKey(key)
            && let Ok(n) = num.downcast::<NSNumber>()
            && unsafe { CGDisplayIsBuiltin(n.unsignedIntValue()) } != 0
        {
            builtin = Some(f);
        }
    }
    let Some(anchor) = builtin else {
        return MonitorLayout { extra_left: true, extra_right: true };
    };
    let mut layout = MonitorLayout::default();
    let mid = anchor.origin.x + anchor.size.width * 0.5;
    for f in &frames {
        if *f == anchor {
            continue;
        }
        let fx = f.origin.x + f.size.width * 0.5;
        if fx < mid - 10.0 {
            layout.extra_left = true;
        } else if fx > mid + 10.0 {
            layout.extra_right = true;
        }
    }
    layout
}

/// Choose which display hosts the Rangefinder visual: prefer the built-in camera display when present,
/// otherwise fall back to `screens[0]` (macOS primary menu-bar display).
fn visual_screen_index(mtm: MainThreadMarker) -> usize {
    if crate::app::offscreen() {
        return 0;
    }
    let key = ns_string!("NSScreenNumber");
    for (i, s) in NSScreen::screens(mtm).iter().enumerate() {
        if let Some(num) = s.deviceDescription().objectForKey(key)
            && let Ok(n) = num.downcast::<NSNumber>()
            && unsafe { CGDisplayIsBuiltin(n.unsignedIntValue()) } != 0
        {
            return i;
        }
    }
    0
}

fn show(b: Break) {
    let mtm = MainThreadMarker::new().unwrap();
    close_now();
    // A break its warning already announced stays quiet; one without a warning (none set, or a test) chimes now.
    if unix_now() - CHIMED.with(Cell::get) > 30.0 {
        chime();
    }
    let quote = b.show_quotes().then(next_quote);
    let r = rules();
    let Some((postpone, target)) = STATE.with(|c| {
        c.borrow().as_ref().map(|st| {
            let postpone = st.scheduler.can_postpone(&r).then(|| (r.long_postpone / 60.0).round() as u32);
            (postpone, st._target.clone())
        })
    }) else {
        return;
    };

    let main = NSScreen::mainScreen(mtm).map(|s| s.frame());
    let frames: Vec<NSRect> = if crate::app::offscreen() {
        vec![main.unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1512.0, 982.0)))]
    } else {
        NSScreen::screens(mtm).iter().map(|s| s.frame()).collect()
    };
    let primary_idx = visual_screen_index(mtm).min(frames.len().saturating_sub(1));
    let screens: Vec<Screen> = frames
        .iter()
        .enumerate()
        .map(|(i, &f)| build(mtm, f, &b, quote.as_ref(), postpone, &target, i == primary_idx))
        .collect();
    for (s, frame) in screens.iter().zip(&frames) {
        s.panel.setAlphaValue(0.0);
        // The main screen's break takes the keyboard (Esc, and typing pauses with the break); an offscreen
        // test copy never does.
        if crate::app::offscreen() || Some(*frame) == main {
            ui::present(&s.panel);
            ui::test_backdrop(&s.panel);
        } else {
            s.panel.orderFrontRegardless();
        }
    }
    fade(screens.iter().map(|s| s.panel.clone()).collect(), 0.0, 1.0, FADE_IN_MS, || {});
    let progress = start_progress(b);
    let camera = b.is_look_away().then(|| {
        let layout = monitor_layout(mtm);
        crate::camera::Session::start(
            config::support_dir(),
            layout,
            |state| {
                on_gaze(breaks::clock().0, state);
            },
            |update| {
                on_visual(update);
            },
        )
    });
    STATE.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.screens = screens;
            st.progress = Some(progress);
            st.camera = camera;
            st.paused_since = b.is_look_away().then(|| breaks::clock().0);
        }
    });
}

fn take_screens() -> Vec<Screen> {
    STATE.with(|c| {
        c.borrow_mut()
            .as_mut()
            .map(|st| {
                // Stop the camera FIRST so the macOS green LED turns off immediately (before fade-out).
                if let Some(mut cam) = st.camera.take() {
                    cam.stop();
                }
                st.paused_since = None;
                if let Some(t) = st.progress.take() {
                    t.invalidate();
                }
                let screens = std::mem::take(&mut st.screens);
                for s in &screens {
                    if let Some(vis) = &s.visual {
                        vis.teardown();
                    }
                    if let Some(tl) = &s.tele_left {
                        tl.setHidden(true);
                    }
                    if let Some(tr) = &s.tele_right {
                        tr.setHidden(true);
                    }
                }
                screens
            })
            .unwrap_or_default()
    })
}

fn close_now() {
    for s in take_screens() {
        s.panel.orderOut(None);
    }
}

fn hide() {
    let screens = take_screens();
    if screens.is_empty() {
        return;
    }
    let panels = screens.iter().map(|s| s.panel.clone()).collect();
    fade(panels, 1.0, 0.0, FADE_OUT_MS, move || {
        for s in &screens {
            s.panel.orderOut(None);
        }
        if crate::journal::snooze_left().is_some() {
            crate::pill::wake();
        }
    });
}

/// Fade the windows' opacity with the system's ease-out; instant under Reduce Motion.
fn fade(panels: Vec<Retained<BreakPanel>>, from: f64, to: f64, ms: u64, done: impl FnOnce() + 'static) {
    let reduce: bool = unsafe { msg_send![&*NSWorkspace::sharedWorkspace(), accessibilityDisplayShouldReduceMotion] };
    if reduce || ms == 0 {
        for p in &panels {
            p.setAlphaValue(to);
        }
        done();
        return;
    }
    let start = std::time::Instant::now();
    let done: Cell<Option<Box<dyn FnOnce()>>> = Cell::new(Some(Box::new(done)));
    let step = RcBlock::new(move |timer: NonNull<NSTimer>| {
        let p = (start.elapsed().as_secs_f64() * 1000.0 / ms as f64).min(1.0);
        let eased = 1.0 - (1.0 - p).powi(3);
        for panel in &panels {
            panel.setAlphaValue(from + (to - from) * eased);
        }
        if p >= 1.0 {
            unsafe { timer.as_ref() }.invalidate();
            if let Some(d) = done.take() {
                d();
            }
        }
    });
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 60.0, true, &step) };
    unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
}
