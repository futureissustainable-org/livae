//! Late-evening Sleep Nudge on Windows: Liquid Glass card over a click-through nocturnal blurred veil, drawn from
//! `livae_core::sleep::Face` via `crate::games::draw` so Windows and macOS render identically.
//!
//! Zero idle polling: `next_check_ms()` returns `None` when disabled, or the exact milliseconds to bedtime / next
//! snooze so `app.rs` schedules a single `T_SLEEP` deadline timer instead of polling.

use std::cell::RefCell;
use std::fmt::Write as _;

use livae_core::commands::System;
use livae_core::games::view::{Action, Scene};
use livae_core::sleep::{self as core, Face, Press, SleepSchedule, SleepTracker, TimeDelta, H, W};
use livae_core::tokens;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, ValidateRect, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, AC_SRC_ALPHA, AC_SRC_OVER,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL,
    VK_RETURN, VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Surface};
use crate::motion::Family;
use crate::{app, breaks, config, journal, liquid, shell, system};

const BACKDROP_WASH: f32 = 0.72;
const CLOCK_TIMER: usize = 31;
const ARM_TIMER: usize = 32;

struct Ui {
    panel: Surface,
    veil: HWND,
    scale: f32,
    scene: Scene,
    hover: Option<Action>,
    focus: Option<Action>,
    arm: core::ArmGuard,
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

fn show_veil(r: RECT, px: &[u8]) -> HWND {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let Ok(hwnd) = CreateWindowExW(ex, w!("LivaePanel"), w!("Livae"), WS_POPUP, r.left, r.top, w, h, None, None, Some(instance.into()), None) else {
            return HWND::default();
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, glass::SLEEP_VEIL);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len().min(w as usize * h as usize * 4));
                let old = SelectObject(mem, dib.into());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 0, AlphaFormat: AC_SRC_ALPHA as u8 };
                let (at, size, from) = (POINT { x: r.left, y: r.top }, SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
                let _ = UpdateLayeredWindow(hwnd, Some(screen), Some(&at), Some(&size), Some(mem), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
                SelectObject(mem, old);
            }
            let _ = DeleteObject(dib.into());
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        hwnd
    }
}

fn build() -> Ui {
    let mut panel = Surface::new(glass::SLEEP, None, true);
    panel.look = Some(liquid::Look::new(tokens::radius::PANEL as f32, liquid::Tint::Frosted));
    Ui {
        panel,
        veil: HWND::default(),
        scale: 1.0,
        scene: Scene::default(),
        hover: None,
        focus: None,
        arm: core::ArmGuard::default(),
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

    fn rebuild_scene(&mut self) {
        let s = schedule();
        let now = self.current_now();
        let nudges = SCHED.with(|x| x.borrow().tracker.nudges_tonight(now));
        let mut face = Face::new(&s, now, nudges);
        face.armed = self.arm.is_armed(core::now_utc_ms());
        face.hover = self.hover;
        face.focus = self.focus;
        self.scene = face.lay();
    }

    fn disarm(&mut self) -> bool {
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), ARM_TIMER);
        }
        self.arm.disarm()
    }

    fn draw(&mut self) {
        let darkness = config::get().glass.max(0.90) as f32;
        let scene = self.scene.clone();
        let scale = self.scale;
        self.panel.draw(scale, |c| {
            c.glass(darkness);
            crate::games::draw(c, &scene, 0.0, 0.0, 1.0);
        });
        if !self.veil.is_invalid() {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (self.panel.frame().opacity * 255.0).round() as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            unsafe {
                let _ = UpdateLayeredWindow(self.veil, None, None, None, None, None, COLORREF(0), Some(&blend), ULW_ALPHA);
            }
            if !self.panel.moving() && !self.showing {
                unsafe {
                    let _ = DestroyWindow(self.veil);
                }
                self.veil = HWND::default();
            }
        }
    }

    fn present(&mut self) {
        let m = glass::monitor_at(glass::cursor());
        self.scale = m.scale;
        let (pw, ph) = ((W * m.scale).round() as i32, (H * m.scale).round() as i32);
        let (x, y) = if config::offscreen() {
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
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), ARM_TIMER);
        }
        self.arm.reset();
        self.hover = None;
        self.focus = None;
        self.rebuild_scene();

        // Capture screen before showing so both the nocturnal veil and Liquid Glass see the clean desktop.
        let offscreen = config::offscreen();
        let panel_rect = RECT { left: x, top: y, right: x + pw, bottom: y + ph };
        if fresh {
            let (bx, by, bw, bh) = if offscreen {
                let r = glass::with_liquid_margin(panel_rect, m.scale);
                (r.left, r.top, r.right - r.left, r.bottom - r.top)
            } else {
                (m.full.left, m.full.top, m.full.right - m.full.left, m.full.bottom - m.full.top)
            };
            let backdrop = glass::screen_copy(bx, by, bw, bh).map(|p| glass::blurred_keeping(&p, bx, by, m.scale, glass::DIM, panel_rect));
            let liquid_on = glass::liquid_wanted();
            let veil = backdrop.as_ref().filter(|_| !offscreen || liquid_on).map(|b| b.full_size(bw as usize, bh as usize, BACKDROP_WASH));
            if !offscreen && let Some(px) = &veil {
                if !self.veil.is_invalid() {
                    unsafe { let _ = DestroyWindow(self.veil); }
                }
                self.veil = show_veil(m.full, px);
            }
            self.panel.backdrop = match veil.filter(|_| liquid_on) {
                Some(px) => glass::liquid_over(&shell::Pixels { w: bw as u32, h: bh as u32, data: px }, bx, by, panel_rect, m.scale),
                None => backdrop,
            };
        }
        self.panel.rest = Some(POINT { x, y });
        if fresh {
            self.panel.enter(Family::Bloom);
        }
        unsafe {
            let flags = if config::offscreen() { SWP_SHOWWINDOW | SWP_NOACTIVATE } else { SWP_SHOWWINDOW };
            let _ = SetWindowPos(self.panel.hwnd, Some(HWND_TOPMOST), x, y, pw, ph, flags);
            if !config::offscreen() {
                glass::bring_to_front(self.panel.hwnd);
            }
            if self.preview_now.is_none() {
                let _ = SetTimer(Some(self.panel.hwnd), CLOCK_TIMER, 30_000, None);
            }
        }
        // Start the 500 ms open grace only after backdrop rendering finishes and the panel is interactive.
        self.arm.opened(core::now_utc_ms());
        self.panel.keep_lit();
        self.draw();
    }

    fn dismiss(&mut self) {
        self.showing = false;
        self.is_preview = false;
        self.shown_night = None;
        self.arm.reset();
        self.preview_now = None;
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), CLOCK_TIMER);
            let _ = KillTimer(Some(self.panel.hwnd), ARM_TIMER);
            if !self.veil.is_invalid() {
                let veil = self.veil;
                self.veil = HWND::default();
                let _ = DestroyWindow(veil);
            }
        }
        self.panel.exit();
    }
}

fn handle_press(press: Press, from_keyboard: bool) {
    match press {
        Press::Snooze => {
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
        Press::DismissTonight => {
            let shown_night = with(|u| u.shown_night).flatten();
            if let Some(night) = shown_night {
                SCHED.with(|x| x.borrow_mut().tracker.dismiss_night(night));
            }
            with(|u| u.dismiss());
            app::reschedule_sleep();
            if !config::test_mode() {
                crate::tray::update(app::main_hwnd());
            }
        }
        Press::SleepNow => {
            if from_keyboard {
                let outcome = with(|u| {
                    let o = u.arm.activate_sleep(core::now_utc_ms());
                    if o == core::SleepKey::Armed {
                        u.focus = Some(Action::Sleep(Press::SleepNow));
                        unsafe {
                            let _ = SetTimer(Some(u.panel.hwnd), ARM_TIMER, core::ARM_WINDOW_MS as u32, None);
                        }
                        u.rebuild_scene();
                        u.draw();
                    }
                    o
                });
                if outcome != Some(core::SleepKey::Confirmed) {
                    return;
                }
            }
            let (s, now, utc) = (schedule(), core::now(), core::now_utc_ms());
            let shown_night = with(|u| u.shown_night).flatten();
            if let Some(night) = shown_night {
                SCHED.with(|x| x.borrow_mut().tracker.snooze_night_at(&s, night, now, utc));
            }
            with(|u| u.dismiss());
            app::reschedule_sleep();
            // Never actually sleep the machine from a daytime preview or simulated `--sleep-nudge`.
            if shown_night.is_some() {
                app::on_main(|| system::run(System::Sleep, HWND::default()));
            }
        }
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
            u.rebuild_scene();
            u.draw();
        }
    });
}

pub fn message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_CLOSE => {
            handle_press(Press::Snooze, true);
            Some(LRESULT(0))
        }
        WM_PAINT => {
            with(|u| {
                if u.panel.hwnd == hwnd {
                    u.draw();
                }
            });
            unsafe { let _ = ValidateRect(Some(hwnd), None); }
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
                    u.rebuild_scene();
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
        WM_TIMER if wparam.0 == ARM_TIMER => {
            with(|u| {
                if u.disarm() && u.showing {
                    u.rebuild_scene();
                    u.draw();
                }
            });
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
                    if over != Some(Action::Sleep(Press::SleepNow)) {
                        u.disarm();
                    }
                    u.rebuild_scene();
                    u.draw();
                }
            });
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with(|u| {
                u.tracking = false;
                if u.hover.take().is_some() {
                    u.rebuild_scene();
                    u.draw();
                }
            });
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let (px, py) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let act = with(|u| u.scene.action_at(px / u.scale, py / u.scale)).flatten();
            if let Some(Action::Sleep(press)) = act {
                handle_press(press, false);
            }
            Some(LRESULT(0))
        }
        WM_SYSKEYDOWN => {
            // Alt-modified shortcuts (e.g. Alt+Enter, Alt+F4) arrive via WM_SYSKEYDOWN; disarm so a following Enter
            // cannot sleep, and return None so Windows still handles system shortcuts normally.
            disarm_on_key(!is_modifier_vk(wparam.0 as u16));
            None
        }
        WM_KEYDOWN => {
            // Bit 30 of lParam is set on autorepeat: never let held Enter/Space arm and immediately sleep.
            if (lparam.0 & (1 << 30)) != 0 {
                return Some(LRESULT(0));
            }
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                handle_press(Press::Snooze, true);
                return Some(LRESULT(0));
            }
            if vk == VK_TAB.0 {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                with(|u| {
                    let next = core::tab(u.focus, shift);
                    u.focus = Some(next);
                    if next != Action::Sleep(Press::SleepNow) {
                        u.disarm();
                    }
                    u.rebuild_scene();
                    u.draw();
                });
                return Some(LRESULT(0));
            }
            // Space activates ONLY an explicitly focused button so mid-sentence typing never arms SleepNow.
            if vk == VK_SPACE.0 {
                let target = with(|u| u.focus).flatten();
                if let Some(Action::Sleep(p)) = target {
                    handle_press(p, true);
                } else {
                    with(|u| {
                        if u.disarm() {
                            u.focus = None;
                            u.rebuild_scene();
                            u.draw();
                        }
                    });
                }
                return Some(LRESULT(0));
            }
            let modified = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 || GetKeyState(VK_CONTROL.0 as i32) < 0 || GetKeyState(VK_MENU.0 as i32) < 0 };
            if vk == VK_RETURN.0 && !modified {
                let press = match with(|u| u.focus).flatten() {
                    Some(Action::Sleep(p)) => p,
                    _ => Press::SleepNow,
                };
                handle_press(press, true);
                return Some(LRESULT(0));
            }
            // Bare modifier presses (e.g. Shift before Shift+Tab) disarm without dropping focus; any other keystroke
            // (including Shift/Ctrl+Enter or typing) disarms and clears Enter-assigned SleepNow focus.
            disarm_on_key(!is_modifier_vk(vk));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

fn disarm_on_key(clear_focus: bool) {
    with(|u| {
        let disarmed = u.disarm();
        let cleared = clear_focus && u.focus == Some(Action::Sleep(Press::SleepNow));
        if cleared {
            u.focus = None;
        }
        if disarmed || cleared {
            u.rebuild_scene();
            u.draw();
        }
    });
}

fn is_modifier_vk(vk: u16) -> bool {
    vk == VK_SHIFT.0
        || vk == VK_LSHIFT.0
        || vk == VK_RSHIFT.0
        || vk == VK_CONTROL.0
        || vk == VK_LCONTROL.0
        || vk == VK_RCONTROL.0
        || vk == VK_MENU.0
        || vk == VK_LMENU.0
        || vk == VK_RMENU.0
}

pub fn dump() -> String {
    let mut s = String::new();
    let _ = writeln!(s, "panel sleep");
    with(|u| {
        let _ = writeln!(s, "showing {}", u.showing);
        for t in u.scene.texts() {
            let _ = writeln!(s, "text {t}");
        }
    });
    s
}
