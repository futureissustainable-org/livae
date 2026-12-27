//! What the evening's two panels (the journal with its games, and the sleep nudge) share on the PC: the dimmed,
//! blurred screen behind them, and the window's light on their head (`livae_light`), which is drawn on a thread of
//! its own and picked up here.

use std::sync::Arc;

use livae_core::games::view::{Clock, Sky};
use livae_light::{Frame, Pane, Window};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Monitor};
use crate::motion;

/// Posted to a panel when the light has a new picture for it.
pub const WM_LIGHT: u32 = WM_APP + 50;
/// The clock of whatever moves on a panel; the light's pictures come between its beats and keep the screen's pace.
pub const BEAT_TIMER: usize = 0x4C01;
const BEAT_MS: u32 = 16;
/// Black over the blurred screen: the panel and its light are what is there.
const WASH: f32 = 0.86;

/// The blurred screen behind a panel: a layered window, so clicks reach the apps under it.
pub struct Veil(HWND);

impl Veil {
    /// Over the whole of `m`, not visible yet. `part` is the window's part for `glass::register`'s procedure.
    pub fn over(m: &Monitor, part: isize) -> Option<Self> {
        let r = m.full;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let t = std::time::Instant::now();
        let px = glass::blurred(&glass::screen_copy(r.left, r.top, w, h)?, r.left, r.top, m.scale, glass::DIM).full_size(w as usize, h as usize, WASH);
        glass::perf("evening_veil", t);
        unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let hwnd = CreateWindowExW(ex, w!("LivaePanel"), w!("Livae"), WS_POPUP, r.left, r.top, w, h, None, None, Some(instance.into()), None).ok()?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, part);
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
                    let (at, size, from) = (POINT { x: r.left, y: r.top }, SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
                    let _ = UpdateLayeredWindow(hwnd, Some(screen), Some(&at), Some(&size), Some(mem), Some(&from), COLORREF(0), Some(&blend(0.0)), ULW_ALPHA);
                    SelectObject(mem, old);
                }
                let _ = DeleteObject(dib.into());
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            Some(Self(hwnd))
        }
    }

    pub fn fade(&self, opacity: f32) {
        unsafe {
            let _ = UpdateLayeredWindow(self.0, None, None, None, None, None, COLORREF(0), Some(&blend(opacity)), ULW_ALPHA);
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.0
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn blend(opacity: f32) -> BLENDFUNCTION {
    BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8, AlphaFormat: AC_SRC_ALPHA as u8 }
}

/// The light as it stands now, and how far down the panel it reaches (DIPs).
pub type Picture = (Arc<Frame>, f32);

/// The window's light on `panel`, `width` DIPs wide with `scale` pixels to a DIP. It comes in from the right, unless
/// Windows' animations are off.
pub fn light(pane: Pane, width: f32, scale: f32, panel: HWND, clock: Clock, sky: Sky) -> Window {
    let panel = panel.0 as isize;
    let mut window = Window::new(pane, width, scale, clock, sky, move || unsafe {
        let _ = PostMessageW(Some(HWND(panel as _)), WM_LIGHT, WPARAM(0), LPARAM(0));
    });
    if motion::animations() {
        window.enter();
    }
    window
}

/// The time between two steps of a panel's motion. Parts of a millisecond are kept for the next step.
pub struct Beat {
    last: std::time::Instant,
    running: bool,
}

impl Default for Beat {
    fn default() -> Self {
        Self { last: std::time::Instant::now(), running: false }
    }
}

impl Beat {
    /// Something on `panel` starts to move.
    pub fn start(&mut self, panel: HWND) {
        if !self.running {
            (self.running, self.last) = (true, std::time::Instant::now());
            unsafe {
                SetTimer(Some(panel), BEAT_TIMER, BEAT_MS, None);
            }
        }
    }

    pub fn stop(&mut self, panel: HWND) {
        if std::mem::take(&mut self.running) {
            unsafe {
                let _ = KillTimer(Some(panel), BEAT_TIMER);
            }
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Whole milliseconds since the last step; 0 when that was only just now (no screen shows more than 250 a second).
    pub fn step(&mut self) -> u32 {
        let ms = self.last.elapsed().as_millis() as u64;
        if ms < 4 {
            return 0;
        }
        self.last += std::time::Duration::from_millis(ms);
        ms.min(100) as u32
    }
}
