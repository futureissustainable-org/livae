//! The snooze capsule: while the evening note is snoozed, a small glass capsule at the top centre of the main
//! screen counts down to its return, a green dot and MM:SS (amber in the last minute). A click anywhere on it
//! takes it away and opens the note at once; writing the note ends it for the day. It never takes the keyboard,
//! and it stays away while Focus assist is on, an app runs full screen or a presentation is showing. What it does
//! each second is decided in the core (`journal::pill_step`), the same on the Mac.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use livae_core::games::view::{Align, Weight};
use livae_core::journal::{minutes_seconds, pill_step, test_countdown, PillEnd, PillStep, DAY_COLORS};
use livae_core::needs;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Rgba, Surface, TEXT};
use crate::motion::Family;
use crate::{app, breaks, config, journal, liquid};

const H: f32 = 28.0;
const W: f32 = 76.0;
/// From the top of the work area.
const TOP: f32 = 10.0;
const DOT: f32 = 6.0;

struct Pill {
    surface: Surface,
    scale: f32,
    left: i64,
    last_minute: bool,
    /// The glass shows the screen as it is now: the copy behind the capsule is taken again every second (the
    /// capsule itself is kept out of screen copies).
    live: bool,
}

thread_local! {
    static PILL: RefCell<Option<Pill>> = const { RefCell::new(None) };
    /// `--snooze-pill [seconds]`: a countdown of its own for a test copy, in place of the journal's.
    static TEST: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

fn rgb((r, g, b): (u8, u8, u8)) -> Rgba {
    Rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

/// What to count down: the test's own deadline, else the journal's snooze.
fn left() -> Option<(i64, bool)> {
    if let Some(until) = TEST.with(|t| *t.borrow()) {
        return test_countdown(until.saturating_duration_since(Instant::now()).as_millis() as i64);
    }
    journal::snooze_left()
}

/// Top centre of the main screen, in pixels: (x, y, width, height) and the screen's scale.
fn place() -> (i32, i32, i32, i32, f32) {
    let m = glass::monitor_at(POINT { x: 0, y: 0 });
    let (w, h) = ((W * m.scale).round() as i32, (H * m.scale).round() as i32);
    if config::offscreen() {
        let (x, y) = glass::offscreen_origin();
        return (x, y, w, h, m.scale);
    }
    ((m.work.left + m.work.right - w) / 2, m.work.top + (TOP * m.scale).round() as i32, w, h, m.scale)
}

fn draw(p: &mut Pill) {
    let text = minutes_seconds(p.left);
    // Livae's green while it waits; the day colours' amber for the last minute.
    let (dot, ink) = if p.last_minute { (rgb(DAY_COLORS[1]), Rgba(0.957, 0.839, 0.698, 1.0)) } else { (Rgba(needs::GREEN[0] as f32 / 255.0, needs::GREEN[1] as f32 / 255.0, needs::GREEN[2] as f32 / 255.0, 1.0), TEXT) };
    p.surface.draw(p.scale, |c| {
        c.glass(1.0);
        let y = (H - DOT) / 2.0;
        c.round(11.0 - 3.0, y - 3.0, DOT + 6.0, DOT + 6.0, (DOT + 6.0) / 2.0, Rgba(dot.0, dot.1, dot.2, 0.22));
        c.round(11.0, y, DOT, DOT, DOT / 2.0, dot);
        if let Some(l) = crate::games::text_layout(&text, W - 25.0 - 11.0, H, 13.0, Weight::Medium, Align::Left, false, 0.0, true, false) {
            c.layout(&l, 25.0, 0.0, ink);
        }
    });
}

/// True when a snooze countdown or capsule needs 1 s ticks from `T_BREAKS`.
pub fn active() -> bool {
    left().is_some()
        || PILL.with(|cell| cell.try_borrow().ok().and_then(|p| p.as_ref().map(|p| p.surface.showing()))).unwrap_or(false)
}

/// Every second, from the app: show, count on, or go away.
pub fn tick() {
    let test = TEST.with(|t| t.borrow().is_some());
    let left = left();
    // Asked only while something counts down.
    let quiet = left.is_some() && (breaks::quiet() || breaks::on_screen());
    let was = PILL.with(|cell| cell.try_borrow().ok().and_then(|p| p.as_ref().map(|p| p.surface.showing()))).unwrap_or(false);
    if left.is_none() {
        // A test's countdown is over once it has run out, shown or not: the journal's own snooze counts again.
        TEST.with(|t| t.borrow_mut().take());
    }
    let (seconds, last_minute) = match pill_step(left, test, quiet, was) {
        PillStep::Show { seconds, last_minute } => (seconds, last_minute),
        PillStep::Hide => return hide(),
        PillStep::Ended(end) => {
            hide();
            // Run out (and not turned off, written or quiet): the note comes back now, not at the next half
            // minute. A test's own countdown opens the test note; the usual check would stay silent outside the
            // journal's hour. A test note already open is left as it is (opening it anew would empty it).
            app::on_main(move || match end {
                PillEnd::TestNote if journal::showing() => {}
                PillEnd::TestNote => journal::show_test(None),
                PillEnd::Check => journal::check(),
            });
            return;
        }
        PillStep::Rest => return,
    };
    PILL.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let p = slot.get_or_insert_with(|| {
            let mut surface = Surface::new(glass::SNOOZE_PILL, None, false);
            surface.look = Some(liquid::Look::new(H / 2.0, liquid::Tint::Frosted));
            // Kept out of screen copies (Windows 10 2004 and later), so its own glass can be refreshed from the
            // screen without seeing itself.
            let live = unsafe { SetWindowDisplayAffinity(surface.hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok();
            Pill { surface, scale: 1.0, left: 0, last_minute: false, live }
        });
        let (x, y, w, h, scale) = place();
        (p.scale, p.left, p.last_minute) = (scale, seconds, last_minute);
        let fresh = !p.surface.showing();
        if fresh || p.live {
            p.surface.backdrop = glass::capture_backdrop(x, y, w, h, scale);
        }
        p.surface.rest = Some(POINT { x, y });
        if fresh {
            p.surface.enter(Family::Bloom);
        }
        unsafe {
            // Shown and kept on top without ever becoming the active window.
            let _ = SetWindowPos(p.surface.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
        p.surface.keep_lit();
        draw(p);
    });
}

fn hide() {
    PILL.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() && let Some(p) = slot.as_mut() {
            p.surface.exit();
        }
    });
}

/// The capsule's window: painting, and the one click.
pub fn message(hwnd: HWND, msg: u32, _wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_PAINT => {
            PILL.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() && let Some(p) = slot.as_mut() {
                    draw(p);
                }
            });
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            hide();
            let test = TEST.with(|t| t.borrow_mut().take()).is_some();
            app::on_main(move || if test { journal::show_test(None) } else { journal::open_early() });
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// `--snooze-pill [seconds]` (test copies): the capsule counting down from `seconds` (15 minutes unless given);
/// a click, or the countdown running out, opens the test note.
pub fn show_test(seconds: Option<u64>) {
    TEST.with(|t| *t.borrow_mut() = Some(Instant::now() + Duration::from_secs(seconds.unwrap_or(900))));
    tick();
    app::reschedule_breaks();
}

/// `--dump`: what the capsule shows and where.
pub fn dump() -> String {
    let mut s = String::new();
    let _ = writeln!(s, "panel snooze-pill");
    PILL.with(|cell| {
        let Ok(slot) = cell.try_borrow() else { return };
        let Some(p) = slot.as_ref() else {
            let _ = writeln!(s, "window hidden");
            return;
        };
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(p.surface.hwnd, &mut r) };
        let _ = writeln!(s, "window {} {} {} {}", r.left, r.top, r.right - r.left, r.bottom - r.top);
        let _ = writeln!(s, "showing {}", p.surface.showing());
        let _ = writeln!(s, "text {}", minutes_seconds(p.left));
        let _ = writeln!(s, "dot {}", if p.last_minute { "amber" } else { "green" });
        let style = unsafe { GetWindowLongPtrW(p.surface.hwnd, GWL_EXSTYLE) } as u32;
        let has = |f: WINDOW_EX_STYLE| style & f.0 != 0;
        let _ = writeln!(s, "no-activate {} topmost {} tool-window {}", has(WS_EX_NOACTIVATE), has(WS_EX_TOPMOST), has(WS_EX_TOOLWINDOW));
        let _ = writeln!(s, "live-glass {}", p.live);
    });
    s
}
