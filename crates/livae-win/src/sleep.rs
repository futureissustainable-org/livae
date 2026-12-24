//! The late-evening sleep nudge on Windows: the time by the night's own light, "Time for sleep" and Snooze on a pure
//! black panel (`crate::pane`) over the dimmed, blurred screen, laid out once in `livae_core::sleep::Face` and drawn
//! via `crate::games::draw`, so Windows and macOS show the same.
//!
//! Zero idle polling: `next_check_ms()` returns `None` when disabled, or the exact milliseconds to bedtime / next
//! snooze so `app.rs` schedules a single `T_SLEEP` deadline timer instead of polling.

use std::cell::RefCell;
use std::fmt::Write as _;

use livae_core::games::view::{Action, Clock, Scene, CORNER, SETTLED_MS};
use livae_core::sleep::{self as core, Face, Press, SleepSchedule, SleepTracker, TimeDelta, H, W};
use livae_light::{Pane, Window};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Surface};
use crate::motion::{self, Family};
use crate::pane::{self, Beat, Veil, BEAT_TIMER};
use crate::{app, breaks, config, journal};

const CLOCK_TIMER: usize = 31;

struct Ui {
    panel: Surface,
    /// The blurred screen behind the panel and the light on its head, while it shows.
    veil: Option<Veil>,
    light: Option<Window>,
    beat: Beat,
    /// How long the panel has shown, in ms: its lines arrive.
    since: u32,
    scale: f32,
    scene: Scene,
    hover: Option<Action>,
    focus: Option<Action>,
    showing: bool,
    is_preview: bool,
    shown_night: Option<core::NaiveDate>,
    tracking: bool,
    preview_now: Option<core::NaiveDateTime>,
}

#[derive(Default)]
struct Sched {
    tracker: SleepTracker,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static SCHED: RefCell<Sched> = RefCell::new(Sched::default());
}

fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

fn schedule() -> SleepSchedule {
    config::get().sleep.schedule()
}

fn build() -> Ui {
    Ui {
        panel: Surface::new(glass::SLEEP, None, true),
        veil: None,
        light: None,
        beat: Beat::default(),
        since: 0,
        scale: 1.0,
        scene: Scene::default(),
        hover: None,
        focus: None,
        showing: false,
        is_preview: false,
        shown_night: None,
        tracking: false,
        preview_now: None,
    }
}

impl Ui {
    fn current_now(&self) -> core::NaiveDateTime {
        self.preview_now.unwrap_or_else(core::now)
    }

    fn face(&self) -> Face {
        let mut face = Face::new(&schedule(), self.current_now());
        (face.hover, face.focus, face.since) = (self.hover, self.focus, self.since);
        face
    }

    /// Lay the panel out again and draw it.
    fn draw(&mut self) {
        self.scene = self.face().lay();
        self.panel.busy = self.beat.running() || self.light.as_ref().is_some_and(|l| !l.at_rest());
        let light = self.light.as_ref().and_then(Window::frame);
        let scene = &self.scene;
        self.panel.draw(self.scale, |c| {
            c.solid(scene.h, CORNER);
            crate::games::draw(c, scene, light.as_ref());
        });
        if let Some(veil) = &self.veil {
            veil.fade(self.panel.frame().opacity);
        }
        if !self.showing && !self.panel.moving() {
            (self.veil, self.light) = (None, None);
        }
    }

    /// One step of the light and of the lines that still arrive.
    fn step(&mut self) {
        let ms = self.beat.step();
        if ms == 0 {
            return;
        }
        self.since = (self.since + ms).min(SETTLED_MS);
        let moves = self.light.as_mut().is_some_and(|l| l.tick(ms)) || self.since < SETTLED_MS;
        if !moves {
            self.beat.stop(self.panel.hwnd);
        }
        self.draw();
    }

    fn present(&mut self) {
        let m = glass::monitor_at(glass::cursor());
        self.scale = m.scale;
        let (pw, ph) = ((W * m.scale).round() as i32, (H * m.scale).round() as i32);
        let offscreen = config::offscreen();
        let (x, y) = if offscreen {
            glass::offscreen_origin()
        } else {
            ((m.work.left + m.work.right - pw) / 2, (m.work.top + m.work.bottom - ph) / 2)
        };
        let fresh = !self.showing;
        self.showing = true;
        let real_now = core::now();
        // Simulated `--sleep-nudge` previews never mutate the real schedule; daytime manual previews do not either.
        let tracks_real = self.preview_now.is_none() && (!self.is_preview || schedule().active(real_now));
        self.shown_night = tracks_real.then(|| core::night_day(real_now));
        self.hover = None;
        self.focus = None;
        if fresh {
            // Blur the monitor before anything of ours is on it.
            self.veil = if offscreen { None } else { Veil::over(&m, glass::SLEEP_VEIL) };
            self.light = Some(pane::light(Pane::Nudge, W, m.scale, self.panel.hwnd, Clock::at(self.current_now()), self.face().sky()));
            self.since = if motion::animations() { 0 } else { SETTLED_MS };
            self.panel.enter(Family::Dusk);
        }
        unsafe {
            let flags = if offscreen { SWP_SHOWWINDOW | SWP_NOACTIVATE } else { SWP_SHOWWINDOW };
            let _ = SetWindowPos(self.panel.hwnd, Some(HWND_TOPMOST), x, y, pw, ph, flags);
            if !offscreen {
                glass::bring_to_front(self.panel.hwnd);
            }
            if self.preview_now.is_none() {
                let _ = SetTimer(Some(self.panel.hwnd), CLOCK_TIMER, 30_000, None);
            }
        }
        self.beat.start(self.panel.hwnd);
        self.draw();
    }

    fn dismiss(&mut self) {
        self.showing = false;
        self.is_preview = false;
        self.shown_night = None;
        self.preview_now = None;
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), CLOCK_TIMER);
        }
        self.beat.stop(self.panel.hwnd);
        self.panel.exit();
        self.draw();
    }
}

fn handle_snooze() {
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    let shown_night = with(|u| u.shown_night).flatten();
    if let Some(night) = shown_night {
        SCHED.with(|x| x.borrow_mut().tracker.snooze_night_at(&s, night, now, utc));
    }
    with(|u| u.dismiss());
    app::reschedule_sleep();
    if !config::test_mode() {
        crate::tray::update(app::main_hwnd());
    }
}

pub fn install() {
    check();
}

pub fn next_check_ms() -> Option<u32> {
    if config::test_mode() || !config::get().sleep.enabled || breaks::is_away() {
        return None;
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    let secs = SCHED.with(|x| x.borrow().tracker.next_check_secs_at(&s, now, utc));
    Some((secs * 1000.0).round().clamp(1000.0, 3_600_000.0) as u32)
}

pub fn check() {
    if config::test_mode() {
        return;
    }
    if !config::get().sleep.enabled {
        with(|u| {
            if u.showing && !u.is_preview {
                u.dismiss();
            }
        });
        return;
    }
    if showing() || breaks::on_screen() || journal::showing() || breaks::is_away() {
        return;
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    if SCHED.with(|x| x.borrow().tracker.due_at(&s, now, utc)) {
        open(None, false);
    }
}

fn open(preview_now: Option<core::NaiveDateTime>, is_preview: bool) {
    if UI.with(|u| u.borrow().is_none()) {
        let built = build();
        UI.with(|u| *u.borrow_mut() = Some(built));
    }
    with(|u| {
        u.preview_now = preview_now;
        u.is_preview = is_preview;
        u.present();
    });
}

/// Dismiss an open Sleep Nudge cleanly when a manual break or the evening journal opens.
pub fn hide_for_other() {
    with(|u| {
        if u.showing {
            u.dismiss();
        }
    });
}

pub fn show() {
    if breaks::on_screen() || journal::showing() {
        return;
    }
    open(None, true);
}

pub fn show_test(minutes_past: Option<u32>) {
    let s = schedule();
    let now = core::now();
    let simulated = s.bedtime(core::night_day(now)) + TimeDelta::minutes(i64::from(minutes_past.unwrap_or(15)));
    open(Some(simulated), true);
}

pub fn showing() -> bool {
    UI.with(|u| u.try_borrow().ok().and_then(|s| s.as_ref().map(|u| u.showing))).unwrap_or(false)
}

pub fn waiting_since() -> Option<core::NaiveTime> {
    if !config::get().sleep.enabled {
        return None;
    }
    let (s, now) = (schedule(), core::now());
    SCHED.with(|x| x.borrow().tracker.waiting_since(&s, now))
}

pub fn status_line() -> String {
    if !config::get().sleep.enabled {
        return "Sleep nudge off".into();
    }
    let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
    SCHED.with(|x| x.borrow().tracker.status_at(&s, now, utc))
}

pub fn dismiss_tonight() {
    let now = core::now();
    SCHED.with(|x| x.borrow_mut().tracker.dismiss_tonight(now));
    with(|u| {
        if u.showing {
            u.dismiss();
        }
    });
}

pub fn settings_changed() {
    SCHED.with(|s| s.borrow_mut().tracker.reset_for_settings());
    let keep_open = config::get().sleep.enabled && schedule().active(core::now());
    with(|u| {
        if u.showing {
            if !keep_open {
                u.shown_night = None;
                if !u.is_preview {
                    u.dismiss();
                    return;
                }
            }
            u.draw();
        }
    });
}

pub fn message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_CLOSE => {
            handle_snooze();
            Some(LRESULT(0))
        }
        WM_PAINT => {
            with(|u| {
                // While something moves, every picture asks for the next: the screen's own pace.
                if u.panel.hwnd == hwnd {
                    if u.beat.running() { u.step() } else { u.draw() }
                }
            });
            unsafe { let _ = ValidateRect(Some(hwnd), None); }
            Some(LRESULT(0))
        }
        WM_TIMER if wparam.0 == BEAT_TIMER => {
            with(Ui::step);
            Some(LRESULT(0))
        }
        WM_TIMER if wparam.0 == CLOCK_TIMER => {
            let mut auto_closed = false;
            with(|u| {
                if !u.showing {
                    return;
                }
                if !u.is_preview
                    && (!config::get().sleep.enabled || u.shown_night != Some(core::night_day(core::now())))
                {
                    u.dismiss();
                    auto_closed = true;
                } else {
                    u.draw();
                }
            });
            if auto_closed {
                app::reschedule_sleep();
                if !config::test_mode() {
                    crate::tray::update(app::main_hwnd());
                }
            }
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            let (px, py) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            with(|u| {
                if !u.tracking {
                    let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe { let _ = TrackMouseEvent(&mut tme); }
                    u.tracking = true;
                }
                let over = u.scene.action_at(px / u.scale, py / u.scale);
                if over != u.hover {
                    u.hover = over;
                    u.draw();
                }
            });
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with(|u| {
                u.tracking = false;
                if u.hover.take().is_some() {
                    u.draw();
                }
            });
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let (px, py) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let act = with(|u| u.scene.action_at(px / u.scale, py / u.scale)).flatten();
            if matches!(act, Some(Action::Sleep(Press::Snooze))) {
                handle_snooze();
            }
            Some(LRESULT(0))
        }
        WM_KEYDOWN => {
            if (lparam.0 & (1 << 30)) != 0 {
                return Some(LRESULT(0));
            }
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                handle_snooze();
                return Some(LRESULT(0));
            }
            if vk == VK_TAB.0 {
                with(|u| {
                    u.focus = Some(Action::Sleep(Press::Snooze));
                    u.draw();
                });
                return Some(LRESULT(0));
            }
            // Space activates Snooze only when explicitly focused so mid-sentence typing does not instantly dismiss it.
            if vk == VK_SPACE.0 {
                if with(|u| u.focus).flatten() == Some(Action::Sleep(Press::Snooze)) {
                    handle_snooze();
                }
                return Some(LRESULT(0));
            }
            let modified = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 || GetKeyState(VK_CONTROL.0 as i32) < 0 || GetKeyState(VK_MENU.0 as i32) < 0 };
            if vk == VK_RETURN.0 && !modified {
                handle_snooze();
                return Some(LRESULT(0));
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// `--dump` waits for this: everything has arrived.
pub fn settled() -> bool {
    with(|u| !u.beat.running() && u.light.as_ref().is_some_and(Window::at_rest)).unwrap_or(false)
}

pub fn dump() -> String {
    let mut s = String::new();
    let _ = writeln!(s, "panel sleep");
    with(|u| {
        let _ = writeln!(s, "showing {}", u.showing);
        let _ = writeln!(s, "light {}", u.light.as_ref().map_or("none".into(), Window::describe));
        for t in u.scene.texts() {
            let _ = writeln!(s, "text {t}");
        }
    });
    s
}
