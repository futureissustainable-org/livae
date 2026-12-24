//! Drawing and the glass windows.
//!
//! A panel is two popups, a search capsule and a results card 10 px below it, each with the Windows 11 acrylic
//! backdrop (DWMSBT_TRANSIENTWINDOW) under a black gradient drawn with Direct2D, so it reads OLED black over any
//! wallpaper. Two windows, not one with a cut-out: a window region switches the system backdrop off, and DWM ignores
//! the backdrop on frameless popups, so each window keeps a thick frame that WM_NCCALCSIZE hides. Corners are DWM's
//! round corners. Windows draws acrylic only on a window it considers active, so the card (which never takes the
//! focus) is told it is active through WM_NCACTIVATE.
//!
//! Sizes are DIPs; each window's render target runs at the monitor's DPI.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BRUSH_PROPERTIES, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_DASH_STYLE_CUSTOM, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    ID2D1StrokeStyle, D2D1_LAYER_PARAMETERS, ID2D1DeviceContext, ID2D1Effect, ID2D1CommandList, ID2D1Image,
    CLSID_D2D1GaussianBlur, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT, D2D1_INTERPOLATION_MODE_LINEAR,
    ID2D1PathGeometry, D2D1_BITMAP_PROPERTIES1, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_NONE, D2D1_MAP_OPTIONS_READ,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteFontCollection1, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreatePolygonRgn, CreateRoundRectRgn, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, MonitorFromPoint,
    ReleaseDC, SelectObject, SetWindowRgn, ValidateRect, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    SRCCOPY, WINDING,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::liquid;
use crate::shell::{self, Pixels};
use crate::motion::{self, Family, Frame, Progress};
use livae_core::icons::{self, Icon};
use livae_core::{blur, paint, tokens};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

const fn token(c: [u8; 3]) -> Rgba {
    Rgba(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0)
}

pub const TEXT: Rgba = token(tokens::color::dark::TEXT);
pub const SECONDARY: Rgba = token(tokens::color::dark::TEXT_SECONDARY);
pub const TERTIARY: Rgba = token(tokens::color::dark::TEXT_TERTIARY);
/// The selected row's text.
pub const SELECTED: Rgba = token(paint::SELECTED);

pub fn white(a: f32) -> Rgba {
    Rgba(1.0, 1.0, 1.0, a)
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

/// Window parts, kept in GWLP_USERDATA so one window procedure can route each message to its owner.
pub const LAUNCHER_FIELD: isize = 1;
pub const LAUNCHER_CARD: isize = 2;
pub const CLIP_FIELD: isize = 3;
pub const CLIP_CARD: isize = 4;
pub const HUD: isize = 5;
pub const BREAK: isize = 6;
pub const JOURNAL: isize = 7;
pub const JOURNAL_VEIL: isize = 8;
pub const NOTICE: isize = 9;
pub const SNOOZE_PILL: isize = 10;
pub const SLEEP: isize = 11;
pub const SLEEP_VEIL: isize = 12;

/// Space between the capsule and the card.
pub const GAP: f32 = 10.0;

/// The results card's corners with Liquid Glass, as on the Mac.
const CARD_RADIUS: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Sans,
    /// The large-size cut of the system sans (the break quote).
    Display,
    Mono,
}

pub enum Trim {
    Head,
    Middle,
}

/// Direct2D and DirectWrite factories and the text formats, one set for the UI thread.
pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    families: HashMap<Font, Vec<u16>>,
    /// Livae Sans, loaded from the exe (never installed); the sans and display text use it when present.
    livae: Option<IDWriteFontCollection>,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
}

/// A text format by font, size (bits), weight, wrapping and right alignment.
type FormatKey = (Font, u32, i32, bool, bool);

thread_local! {
    static GFX: &'static Gfx = Box::leak(Box::new(Gfx::new()));
}

pub fn gfx() -> &'static Gfx {
    GFX.with(|g| *g)
}

/// Livae Sans (SIL Open Font License, assets/fonts): Regular, Medium, SemiBold and Bold, built into the exe.
pub const LIVAE_SANS: [&[u8]; 4] = [
    include_bytes!("../../../assets/fonts/LivaeSans-Regular.ttf"),
    include_bytes!("../../../assets/fonts/LivaeSans-Medium.ttf"),
    include_bytes!("../../../assets/fonts/LivaeSans-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/LivaeSans-Bold.ttf"),
];

/// The four Livae Sans faces as a private DirectWrite collection read from memory (Windows 10 1703 and later).
fn livae_collection(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    unsafe {
        let f5: IDWriteFactory5 = dw.cast().ok()?;
        let loader = f5.CreateInMemoryFontFileLoader().ok()?;
        f5.RegisterFontFileLoader(&loader).ok()?;
        let builder = f5.CreateFontSetBuilder().ok()?;
        for bytes in LIVAE_SANS {
            let file = loader.CreateInMemoryFontFileReference(&f5, bytes.as_ptr() as *const std::ffi::c_void, bytes.len() as u32, None).ok()?;
            builder.AddFontFile(&file).ok()?;
        }
        let set = builder.CreateFontSet().ok()?;
        let all: IDWriteFontCollection1 = f5.CreateFontCollectionFromFontSet(&set).ok()?;
        all.cast().ok()
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl Gfx {
    fn new() -> Self {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("Direct2D");
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite");
            let mut fonts: Option<IDWriteFontCollection> = None;
            let _ = dw.GetSystemFontCollection(&mut fonts, false);
            // The first installed family of each list (Windows 11 names first, Windows 10 after).
            let pick = |names: &[&str]| -> Vec<u16> {
                for name in names {
                    let w = wide(name);
                    let (mut index, mut exists) = (0u32, windows::core::BOOL(0));
                    if let Some(f) = &fonts && f.FindFamilyName(PCWSTR(w.as_ptr()), &mut index, &mut exists).is_ok() && exists.as_bool() {
                        return w;
                    }
                }
                wide(names[names.len() - 1])
            };
            let livae = livae_collection(&dw);
            let mut families = HashMap::new();
            if livae.is_some() {
                families.insert(Font::Sans, wide("Livae Sans"));
                families.insert(Font::Display, wide("Livae Sans"));
            } else {
                families.insert(Font::Sans, pick(&["Segoe UI Variable Text", "Segoe UI"]));
                families.insert(Font::Display, pick(&["Segoe UI Variable Display", "Segoe UI"]));
            }
            families.insert(Font::Mono, pick(&["Cascadia Mono", "Consolas"]));
            Self { d2d, dw, families, livae, formats: RefCell::new(HashMap::new()) }
        }
    }

    /// One line, vertically centred, ending in "…" when it does not fit; `wrap` allows more lines instead.
    pub fn format(&self, font: Font, size: f32, weight: DWRITE_FONT_WEIGHT, wrap: bool, right: bool) -> IDWriteTextFormat {
        let key = (font, (size * 10.0) as u32, weight.0, wrap, right);
        if let Some(f) = self.formats.borrow().get(&key) {
            return f.clone();
        }
        let f = unsafe {
            let family = PCWSTR(self.families[&font].as_ptr());
            let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
            let f = match (&self.livae, font) {
                (Some(livae), Font::Sans | Font::Display) => self.dw.CreateTextFormat(family, livae, weight, style, stretch, size, w!("en-us")),
                _ => self.dw.CreateTextFormat(family, None, weight, style, stretch, size, w!("en-us")),
            }
            .expect("text format");
            let _ = f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if right {
                let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            }
            if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&trim, &sign);
            }
            f
        };
        self.formats.borrow_mut().insert(key, f.clone());
        f
    }

    pub fn layout(&self, text: &str, fmt: &IDWriteTextFormat, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let t: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.dw.CreateTextLayout(&t, fmt, w.max(1.0), h.max(1.0)).ok() }
    }

    pub fn width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let Some(l) = self.layout(text, fmt, 100_000.0, 100.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { l.GetMetrics(&mut m) }.map_or(0.0, |_| m.widthIncludingTrailingWhitespace)
    }

    /// One long line as two that fit `w`: the first breaks at a space when it can; the second ends in "…" when
    /// drawn (DirectWrite's ellipsis only cuts a line's width, never a paragraph's height).
    pub fn two_lines(&self, text: &str, fmt: &IDWriteTextFormat, w: f32) -> (String, String) {
        if self.width(text, fmt) <= w {
            return (text.to_string(), String::new());
        }
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (1usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.width(&chars[..mid].iter().collect::<String>(), fmt) <= w { lo = mid } else { hi = mid - 1 }
        }
        let cut = match chars[..lo].iter().rposition(|c| c.is_whitespace()) {
            Some(sp) if sp > lo / 2 => sp + 1,
            _ => lo,
        };
        let first: String = chars[..cut].iter().collect();
        let rest: String = chars[cut..].iter().collect();
        (first.trim_end().to_string(), rest.trim_start().to_string())
    }

    /// Shorten `text` to `max_w`, cutting from the start (folders: the end is what tells them apart) or the
    /// middle (file names: start and extension both matter). Tail cuts are DirectWrite's ellipsis.
    pub fn fit(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32, trim: Trim) -> String {
        if self.width(text, fmt) <= max_w {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let make = |k: usize| -> String {
            match trim {
                Trim::Head => std::iter::once('…').chain(chars[chars.len() - k..].iter().copied()).collect(),
                _ => {
                    let front = k.div_ceil(2);
                    let back = k / 2;
                    chars[..front].iter().copied().chain(Some('…')).chain(chars[chars.len() - back..].iter().copied()).collect()
                }
            }
        };
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.width(&make(mid), fmt) <= max_w { lo = mid } else { hi = mid - 1 }
        }
        make(lo)
    }
}

/// Record in pixels so the blur radius scales with the window's DPI.
struct FocusBlur {
    context: ID2D1DeviceContext,
    effect: ID2D1Effect,
}

struct Recording {
    commands: ID2D1CommandList,
    target: ID2D1Image,
}

fn push_opacity(t: &ID2D1RenderTarget, w: f32, h: f32, opacity: f32) {
    if opacity < 1.0 {
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: rect(0.0, 0.0, w, h), maskTransform: Matrix3x2::identity(), opacity, ..Default::default()
        };
        unsafe { t.PushLayer(&params, None); }
    }
}

impl FocusBlur {
    fn new(t: &ID2D1RenderTarget) -> Option<Self> {
        let context: ID2D1DeviceContext = t.cast().ok()?;
        let effect = unsafe { context.CreateEffect(&CLSID_D2D1GaussianBlur).ok()? };
        // Hard edges: the blur stays inside the window, never fading its rim into the system backdrop.
        unsafe { effect.SetValue(D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32, D2D1_PROPERTY_TYPE_ENUM, &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes()).ok()? };
        Some(Self { context, effect })
    }

    fn begin(&self, scale: f32, radius: f32) -> Option<Recording> {
        unsafe {
            let commands = self.context.CreateCommandList().ok()?;
            let target = self.context.GetTarget().ok()?;
            self.effect.SetValue(D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_PROPERTY_TYPE_FLOAT, &(radius * scale).to_ne_bytes()).ok()?;
            self.context.SetTarget(&commands);
            self.context.SetDpi(96.0, 96.0);
            self.context.SetTransform(&Matrix3x2::scale(scale, scale));
            Some(Recording { commands, target })
        }
    }

    fn finish(&self, recording: Recording, t: &ID2D1RenderTarget, scale: f32, opacity: f32, size: (f32, f32)) {
        unsafe {
            self.context.SetTarget(&recording.target);
            self.context.SetDpi(96.0 * scale, 96.0 * scale);
            t.SetTransform(&Matrix3x2::identity());
            if recording.commands.Close().is_ok() {
                self.effect.SetInput(0, &recording.commands, true);
                push_opacity(t, size.0, size.1, opacity);
                // The recording is in pixels.
                t.SetTransform(&Matrix3x2::scale(1.0 / scale, 1.0 / scale));
                if let Ok(output) = self.effect.GetOutput() {
                    self.context.DrawImage(&output, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                }
                if opacity < 1.0 {
                    t.PopLayer();
                }
                self.effect.SetInput(0, None, true);
            }
        }
    }
}

/// One glass window and its Direct2D target; bitmaps (icons, thumbnails) belong to the target.
pub struct Surface {
    pub hwnd: HWND,
    motion: Cell<Progress>,
    blur: Option<FocusBlur>,
    motion_done: Cell<bool>,
    /// Hidden from the screen by DWM until its first frame is drawn, so Windows never shows the empty window
    /// (grey fill and a white frame) that appears for a moment between showing and painting.
    cloaked: bool,
    /// The window's render target; an offscreen test copy started over SSH draws into a bitmap instead.
    target: Option<ID2D1RenderTarget>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    /// This window's own blurred screen copy, in place of the panels' shared one (a break).
    pub backdrop: Option<Rc<Backdrop>>,
    /// Liquid Glass: this window's glass shape and tint (None: frosted glass only).
    pub look: Option<liquid::Look>,
    /// Where the window rests on the screen (pixels, top-left): its glass is drawn for that place, also while the
    /// window falls into it. None: where it is now.
    pub rest: Option<POINT>,
    /// The window region in use, for this size (None: no region, DWM's own corners).
    region: Option<(u32, u32, Shape)>,
    /// More is on its way: this picture is not one to keep (`test_shot`).
    pub busy: bool,
}

/// The outline a window takes in place of DWM's own frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// Liquid Glass, over the whole window.
    Glass(liquid::Look),
    /// A solid panel at the window's top, `h` pixels high; the rest of the window is not there.
    Panel { h: u32, corner: f32 },
}

impl Surface {
    /// `takes_focus` is false for the card and the toast: they never become the active window.
    pub fn new(part: isize, owner: Option<HWND>, takes_focus: bool) -> Self {
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let mut ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            if !takes_focus || crate::config::offscreen() {
                ex |= WS_EX_NOACTIVATE;
            }
            let hwnd = CreateWindowExW(ex, w!("LivaePanel"), w!("Livae"), WS_POPUP | WS_THICKFRAME, 0, 0, 100, 100, owner, None, Some(instance.into()), None)
                .unwrap_or_default();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, part);
            let set = |attr, value: u32| {
                let _ = DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as _, 4);
            };
            set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
            set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0 as u32);
            set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
            // No light frame line around the glass (DWMWA_COLOR_NONE).
            set(DWMWA_BORDER_COLOR, 0xFFFF_FFFE);
            let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
            // DWM applies the attributes on the next frame change.
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            Self {
                hwnd,
                motion: Cell::new(Progress::default()),
                blur: None,
                motion_done: Cell::new(true),
                cloaked: false,
                target: None,
                bitmaps: HashMap::new(),
                backdrop: None,
                look: None,
                rest: None,
                region: None,
                busy: false,
            }
        }
    }

    /// For a window that covers a whole monitor: square corners and no frame (its shadow would fall on the next
    /// monitor). Its drawing is opaque, so it needs no system backdrop either.
    pub fn full_screen(&self) {
        let value = DWMWCP_DONOTROUND.0 as u32;
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &value as *const u32 as _, 4);
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !(WS_THICKFRAME.0 as isize));
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    pub fn visible(&self) -> bool {
        shown(self.hwnd)
    }

    pub fn showing(&self) -> bool {
        self.visible() && self.motion.get().showing
    }

    pub fn moving(&self) -> bool {
        !self.motion_done.get()
    }

    pub fn frame(&self) -> Frame {
        self.motion.get().frame(Instant::now())
    }

    pub fn enter(&mut self, family: Family) {
        let mut progress = self.motion.get();
        progress.enter(family, motion::animations(), self.visible(), Instant::now());
        self.motion.set(progress);
        self.cloak_until_drawn();
        self.animate();
    }

    pub fn exit(&mut self) {
        if !self.visible() {
            return;
        }
        let mut progress = self.motion.get();
        progress.exit(Instant::now());
        self.motion.set(progress);
        self.animate();
    }

    fn animate(&self) {
        self.motion_done.set(false);
        unsafe { SetTimer(Some(self.hwnd), motion::FRAME_TIMER, 16, None); }
    }

    pub fn rows(&self, rows: usize) {
        let mut progress = self.motion.get();
        progress.set_rows(rows);
        self.motion.set(progress);
    }

    pub fn band_timer(&self, active: bool) {
        unsafe {
            if active && self.visible() {
                SetTimer(Some(self.hwnd), motion::BAND_TIMER, 16, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), motion::BAND_TIMER);
            }
        }
    }

    /// DWM's acrylic backdrop, round corners and window frame (the frosted path), or none of them (Liquid Glass,
    /// which paints every pixel inside its outline itself).
    fn dwm_frame(&self, on: bool) {
        unsafe {
            let set = |attr, value: u32| {
                let _ = DwmSetWindowAttribute(self.hwnd, attr, &value as *const u32 as _, 4);
            };
            set(DWMWA_SYSTEMBACKDROP_TYPE, if on { DWMSBT_TRANSIENTWINDOW.0 } else { DWMSBT_NONE.0 } as u32);
            set(DWMWA_WINDOW_CORNER_PREFERENCE, if on { DWMWCP_ROUND.0 } else { DWMWCP_DONOTROUND.0 } as u32);
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            let frame = WS_THICKFRAME.0 as isize;
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, if on { style | frame } else { style & !frame });
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    /// Call right before showing a hidden window; `draw` lifts the cloak once the first frame is on it.
    pub fn cloak_until_drawn(&mut self) {
        if !self.visible() {
            self.set_cloak(true);
        }
    }

    fn set_cloak(&mut self, on: bool) {
        let value: i32 = on.into();
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_CLOAK, &value as *const i32 as _, 4);
        }
        self.cloaked = on;
    }

    /// Tell DWM to draw this window as active, so its acrylic stays glass instead of a flat fill.
    pub fn keep_lit(&self) {
        unsafe {
            SendMessageW(self.hwnd, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
        }
    }

    /// With Liquid Glass the window takes the glass's own outline, 2 px wider so the glass's antialiased edge is
    /// whole: clicks around a capsule's ends and a card's corners go to what is behind (the drawing there is
    /// transparent, see `liquid_glass`). DWM's own glass, corners and frame go too: with a region DWM still painted its acrylic over the
    /// whole window rectangle, the grey corners Mateus saw (08.11.2026). A solid panel does the same with its own
    /// outline. Without either, all of it comes back.
    fn shape_window(&mut self, size: D2D_SIZE_U, scale: f32, shape: Option<Shape>) {
        let want = shape.map(|s| (size.width, size.height, s));
        if want == self.region {
            return;
        }
        if want.is_some() != self.region.is_some() {
            self.dwm_frame(want.is_none());
        }
        unsafe {
            let rgn = match want {
                Some((w, h, Shape::Glass(look))) => {
                    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
                    // Rounded away from the centre, so the region never cuts into the glass.
                    let away = |v: f32, c: f32| if v < c { v.floor() as i32 } else { v.ceil() as i32 };
                    let pts: Vec<POINT> = liquid::outline(look, w as f32 / scale, h as f32 / scale, 2.0 / scale, 24)
                        .into_iter()
                        .map(|(x, y)| POINT { x: away(x * scale, cx), y: away(y * scale, cy) })
                        .collect();
                    Some(CreatePolygonRgn(&pts, WINDING))
                }
                // A rounder outline would cut into the drawn corner: this one leaves it 2 px of air.
                Some((w, _, Shape::Panel { h, corner })) => {
                    let across = ((corner * scale - 2.0) * 2.0).max(1.0) as i32;
                    Some(CreateRoundRectRgn(0, 0, w as i32 + 1, h as i32 + 1, across, across))
                }
                None => None,
            };
            if let Some(rgn) = rgn {
                if rgn.is_invalid() || SetWindowRgn(self.hwnd, Some(rgn), false) == 0 {
                    if !rgn.is_invalid() {
                        let _ = DeleteObject(rgn.into());
                    }
                    return;
                }
            } else {
                SetWindowRgn(self.hwnd, None, false);
            }
        }
        self.region = want;
    }

    pub fn clear_bitmaps(&mut self, prefix: &str) {
        self.bitmaps.retain(|k, _| !k.starts_with(prefix));
    }

    pub fn draw(&mut self, scale: f32, f: impl FnOnce(&mut Canvas)) {
        if !self.visible() {
            return;
        }
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut r);
            let size = D2D_SIZE_U { width: (r.right - r.left).max(1) as u32, height: (r.bottom - r.top).max(1) as u32 };
            if self.target.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    ..Default::default()
                };
                let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: self.hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
                self.target = gfx().d2d.CreateHwndRenderTarget(&props, &hprops).ok().map(Into::into);
                if self.target.is_none() && crate::config::offscreen() {
                    self.target = bitmap_target(size);
                }
                self.bitmaps.clear();
                self.blur = self.target.as_ref().and_then(FocusBlur::new);
            }
            let Some(t) = self.target.clone() else { return };
            let now = t.GetPixelSize();
            if now.width != size.width || now.height != size.height {
                match t.cast::<ID2D1HwndRenderTarget>() {
                    Ok(window) => {
                        let _ = window.Resize(&size);
                    }
                    // A bitmap target keeps its size: a new one for the new size.
                    Err(_) => {
                        self.target = None;
                        self.blur = None;
                        return self.draw(scale, f);
                    }
                }
            }
            t.SetDpi(96.0 * scale, 96.0 * scale);
            t.BeginDraw();
            t.SetTransform(&Matrix3x2::identity());
            // Transparent clear lets the acrylic through; the owner paints the black gradient and the content.
            t.Clear(Some(&color(Rgba(0.0, 0.0, 0.0, 0.0))));
            let mut progress = self.motion.get();
            let now = Instant::now();
            let frame = progress.draw_frame(now);
            self.motion.set(progress);
            let (w, h) = (size.width as f32 / scale, size.height as f32 / scale);
            // Only while it comes in: on the way out the screen behind may have changed (an app opening).
            if frame.opacity < 1.0
                && progress.showing
                && let Some(b) = self.backdrop.clone()
            {
                draw_sharp(&t, self.hwnd, &mut self.bitmaps, &b, w, h, scale);
            }
            let recording = if frame.blur > 0.0 { self.blur.as_ref().and_then(|b| b.begin(scale, frame.blur)) } else { None };
            // The glass is drawn at `base` (pixels while recording for the blur); the contents grow around the centre.
            let base = if recording.is_some() { Matrix3x2::scale(scale, scale) } else { Matrix3x2::identity() };
            if recording.is_none() {
                push_opacity(&t, w, h, frame.opacity);
            }
            let s = frame.scale;
            t.SetTransform(&Matrix3x2 { M11: base.M11 * s, M22: base.M22 * s, M31: base.M11 * w / 2.0 * (1.0 - s), M32: base.M22 * h / 2.0 * (1.0 - s), ..base });
            let own = self.backdrop.clone();
            let mut canvas = Canvas {
                t: &t,
                w,
                h,
                scale,
                base,
                hwnd: self.hwnd,
                bitmaps: &mut self.bitmaps,
                own,
                progress,
                now,
                px: (size.width, size.height),
                look: self.look,
                rest: self.rest,
                clipped: false,
                shape: None,
            };
            f(&mut canvas);
            let (clipped, shape) = (canvas.clipped, canvas.shape);
            if clipped {
                t.PopLayer();
            }
            if let Some(recording) = recording {
                self.blur.as_ref().unwrap().finish(recording, &t, scale, frame.opacity, (w, h));
            } else if frame.opacity < 1.0 {
                t.PopLayer();
            }
            t.SetTransform(&Matrix3x2::identity());
            // Not while more input waits: a picture takes longer to save than a letter to type.
            if !progress.active(now) && !self.busy && GetQueueStatus(QS_ALLINPUT) >> 16 == 0 {
                test_shot(&t, self.hwnd, size);
            }
            if let Err(e) = t.EndDraw(None, None) && e.code() == D2DERR_RECREATE_TARGET {
                // Device lost (driver update, GPU reset): rebuilt on the next paint.
                self.target = None;
                self.blur = None;
                self.bitmaps.clear();
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                return;
            }
            self.shape_window(size, scale, shape);
            let _ = ValidateRect(Some(self.hwnd), None);
            if !progress.active(now) {
                self.motion_done.set(true);
                let _ = KillTimer(Some(self.hwnd), motion::FRAME_TIMER);
                if !self.motion.get().showing {
                    let _ = KillTimer(Some(self.hwnd), motion::BAND_TIMER);
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                    self.backdrop = None;
                }
            }
        }
        if self.cloaked {
            self.set_cloak(false);
        }
    }
}

pub struct Canvas<'a> {
    pub t: &'a ID2D1RenderTarget,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    /// The whole window's transform: the glass stays at it while the contents grow (a bloom).
    base: Matrix3x2,
    hwnd: HWND,
    bitmaps: &'a mut HashMap<String, Option<ID2D1Bitmap>>,
    own: Option<Rc<Backdrop>>,
    progress: Progress,
    now: Instant,
    /// The window's size in pixels.
    px: (u32, u32),
    look: Option<liquid::Look>,
    rest: Option<POINT>,
    /// The contents are clipped to the glass or the panel (a layer the surface pops after drawing).
    clipped: bool,
    /// The outline this frame drew itself.
    shape: Option<Shape>,
}

#[allow(clippy::too_many_arguments)] // drawing calls take a box, a radius and a colour
impl Canvas<'_> {
    /// Rows share the panel clock, so repainting never restarts the cascade.
    pub fn row(&mut self, index: usize, f: impl FnOnce(&mut Self)) {
        let frame = self.progress.row(index, self.now);
        let mut matrix = Matrix3x2::identity();
        unsafe {
            self.t.GetTransform(&mut matrix);
            let mut shifted = matrix;
            shifted.M31 += matrix.M21 * frame.y;
            shifted.M32 += matrix.M22 * frame.y;
            self.t.SetTransform(&shifted);
            push_opacity(self.t, self.w, self.h, frame.opacity);
        }
        // shortcut: rows use opacity and offset, avoiding one offscreen blur pass per row per frame.
        f(self);
        unsafe {
            if frame.opacity < 1.0 {
                self.t.PopLayer();
            }
            self.t.SetTransform(&matrix);
        }
    }

    fn brush(&self, c: Rgba) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.t.CreateSolidColorBrush(&color(c), None).ok() }
    }

    /// The panel's own blur of what is behind it (when it has one), then the black gradient: 0 clear … 1 black
    /// at the top fading to a dark veil at the bottom (the Mac's 92% to 45%). It covers the whole window and never
    /// moves with the contents.
    pub fn glass(&mut self, darkness: f32) {
        let mut contents = Matrix3x2::identity();
        unsafe {
            self.t.GetTransform(&mut contents);
            self.t.SetTransform(&self.base);
        }
        if self.liquid_glass(darkness) {
            unsafe { self.t.SetTransform(&contents) };
            return;
        }
        self.backdrop();
        let d = darkness.clamp(0.0, 1.0);
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: color(Rgba(0.0, 0.0, 0.0, 0.92 * d)) },
                D2D1_GRADIENT_STOP { position: 1.0, color: color(Rgba(0.0, 0.0, 0.0, 0.45 * d)) },
            ];
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(0.0, 0.0), endPoint: Vector2::new(0.0, self.h) };
            if let Ok(coll) = self.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                && let Ok(b) = self.t.CreateLinearGradientBrush(&props, None, &coll)
            {
                self.t.FillRectangle(&rect(0.0, 0.0, self.w, self.h), &b);
            }
            self.t.SetTransform(&contents);
        }
    }

    /// Liquid Glass (`crate::liquid`): the window's picture from the GPU (the screen copy with the glass drawn into
    /// it, made once per size), the Mac's black gradient inside the glass outline, and everything drawn after it
    /// clipped to that outline, as the Mac's glass clips its content view. False when this window has no look, the
    /// panel opened frosted, or the GPU could not draw it: the caller draws the frosted glass instead.
    fn liquid_glass(&mut self, darkness: f32) -> bool {
        let (Some(look), Some(b)) = (self.look, self.own.clone()) else { return false };
        if b.liquid.is_none() {
            return false;
        }
        let at = self.rest.unwrap_or_else(|| {
            let mut p = POINT::default();
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut p);
            }
            p
        });
        let (pw, ph) = self.px;
        let open = format!("liquid{}:", b.id);
        let key = format!("{open}{pw}x{ph}@{},{}", at.x, at.y);
        if !self.bitmaps.contains_key(&key) {
            // Sizes of this opening stay (the card changes height while typing); a few at most, nothing older.
            let kept = self.bitmaps.keys().filter(|k| k.starts_with(&open)).count();
            self.bitmaps.retain(|k, _| !k.starts_with("liquid") || (k.starts_with(&open) && kept < 6));
            let px = b.liquid_content().and_then(|c| liquid::render(c, (at.x - b.x, at.y - b.y, pw, ph), look, self.scale));
            let bmp = px.and_then(|p| self.bitmap_from(&p, 96.0 * self.scale));
            self.bitmaps.insert(key.clone(), bmp);
        }
        let Some(Some(bmp)) = self.bitmaps.get(&key).cloned() else { return false };
        let (w, h) = (self.w, self.h);
        self.shape = Some(Shape::Glass(look));
        unsafe {
            let Some(shape) = glass_outline(look, w, h) else {
                self.t.DrawBitmap(&bmp, Some(&rect(0.0, 0.0, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
                return true;
            };
            // The picture, the gradient and everything after them go through the glass outline with antialiased
            // edges; outside it the window stays transparent and the live desktop shows. The window's region cuts
            // whole pixels, and the screen copy it used to show between the outline and that cut was stale once the
            // desktop moved: the jagged ring around the corners Mateus saw (08.11.2026).
            let params = D2D1_LAYER_PARAMETERS {
                contentBounds: rect(0.0, 0.0, w, h),
                geometricMask: std::mem::ManuallyDrop::new(shape.cast().ok()),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.t.PushLayer(&params, None);
            drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
            self.t.DrawBitmap(&bmp, Some(&rect(0.0, 0.0, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            let d = darkness.clamp(0.0, 1.0);
            let stops: Vec<D2D1_GRADIENT_STOP> = look.tint.stops().iter().map(|&(position, a)| D2D1_GRADIENT_STOP { position, color: color(Rgba(0.0, 0.0, 0.0, a * d)) }).collect();
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(0.0, 0.0), endPoint: Vector2::new(0.0, h) };
            if let Ok(coll) = self.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                && let Ok(brush) = self.t.CreateLinearGradientBrush(&props, None, &coll)
            {
                self.t.FillRectangle(&rect(0.0, 0.0, w, h), &brush);
            }
        }
        self.clipped = true;
        true
    }

    /// A panel of pure black `h` DIPs high at the window's top, as wide as the window; what is drawn after it is cut
    /// to its round corners, and the window below it is not there. All of it moves together.
    pub fn solid(&mut self, h: f32, corner: f32) {
        let h = h.min(self.h);
        let (s, b) = (self.progress.frame(self.now).scale, self.base);
        let bounds = rect(0.0, 0.0, self.w, h);
        unsafe {
            // The panel shrinks around its own middle, not the window's.
            self.t.SetTransform(&Matrix3x2 { M11: b.M11 * s, M22: b.M22 * s, M31: b.M11 * self.w / 2.0 * (1.0 - s), M32: b.M22 * h / 2.0 * (1.0 - s), ..b });
            let Ok(shape) = gfx().d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: bounds, radiusX: corner, radiusY: corner }) else { return };
            let params = D2D1_LAYER_PARAMETERS {
                contentBounds: bounds,
                geometricMask: std::mem::ManuallyDrop::new(shape.cast().ok()),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.t.PushLayer(&params, None);
            drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
        }
        self.clipped = true;
        self.shape = Some(Shape::Panel { h: (h * self.scale).ceil() as u32, corner });
        self.fill(0.0, 0.0, self.w, h, Rgba(0.0, 0.0, 0.0, 1.0));
    }

    /// The solid panel's edge: a hairline inside it, brightest at the top left where the light comes in.
    pub fn edge(&self, w: f32, h: f32, corner: f32) {
        let stops = [(0.0, 0.62), (0.26, 0.10), (0.58, 0.05), (1.0, 0.30)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: color(white(a)) });
        let across = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(0.0, 0.0), endPoint: Vector2::new(1.0, 1.0) };
        let over = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: Matrix3x2::scale(w, h) };
        let rr = D2D1_ROUNDED_RECT { rect: rect(0.5, 0.5, w - 1.0, h - 1.0), radiusX: corner - 0.5, radiusY: corner - 0.5 };
        unsafe {
            if let Ok(coll) = self.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                && let Ok(b) = self.t.CreateLinearGradientBrush(&across, Some(&over), &coll)
            {
                self.t.DrawRoundedRectangle(&rr, &b, 1.0, None);
            }
        }
    }

    /// Only what lies in the box shows, until `pop_clip`.
    pub fn push_clip(&self, x: f32, y: f32, w: f32, h: f32) {
        unsafe { self.t.PushAxisAlignedClip(&rect(x, y, w, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }

    pub fn pop_clip(&self) {
        unsafe { self.t.PopAxisAlignedClip() };
    }

    /// Over clear Liquid Glass, a faint dark glow behind one line of text that runs from `x` for `w` DIPs, over the
    /// window's height: just enough that the line stays readable over a bright, busy backdrop (Mateus,
    /// 08.11.2026: the fix is the smallest local scrim behind the text, not frost on the glass). Nothing with
    /// frosted glass, whose blur already does it.
    pub fn text_scrim(&mut self, x: f32, w: f32) {
        if !matches!(self.shape, Some(Shape::Glass(_))) || w <= 0.0 {
            return;
        }
        // A soft glow, not a band: 18 % black on the text line, fading to nothing at the window's top and bottom and
        // over 28 DIPs at each end, so no edge of it shows. The first band (44 DIPs, 14 DIP edges, 35 %) read as a
        // dark box behind the text (Mateus, 08.11.2026: "way too strong").
        const SOFT: f32 = 28.0;
        const CORE: f32 = 0.18;
        let band = self.h;
        let (f, h) = ((SOFT * self.scale).round().max(1.0) as u32, (band * self.scale).round().max(2.0) as u32);
        let key = format!("scrim:{f}x{h}");
        if !self.bitmaps.contains_key(&key) {
            // The glow's left soft end, one full column, the right soft end; the middle column is stretched.
            let w_px = 2 * f + 1;
            let ramp = |d: f32| {
                let t = d.clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            let mut data = vec![0u8; (w_px * h * 4) as usize];
            for yy in 0..h {
                let fy = ramp((yy as f32 + 0.5).min(h as f32 - yy as f32 - 0.5) / (h as f32 / 2.0));
                for xx in 0..w_px {
                    let fx = ramp((xx as f32 + 0.5).min(w_px as f32 - xx as f32 - 0.5) / f as f32);
                    data[((yy * w_px + xx) * 4 + 3) as usize] = (CORE * fx * fy * 255.0).round() as u8;
                }
            }
            let bmp = self.bitmap_from(&Pixels { w: w_px, h, data }, 96.0 * self.scale);
            self.bitmaps.insert(key.clone(), bmp);
        }
        let Some(Some(bmp)) = self.bitmaps.get(&key).cloned() else { return };
        let soft = f as f32 / self.scale;
        let (x0, x1) = (x - soft, x + w + soft);
        let mid = (x1 - x0 - 2.0 * soft).max(0.0);
        let parts = [(0.0, soft, x0, soft), (soft, 1.0 / self.scale, x0 + soft, mid), (soft + 1.0 / self.scale, soft, x0 + soft + mid, soft)];
        for (sx, sw, dx, dw) in parts {
            if dw > 0.0 {
                unsafe { self.t.DrawBitmap(&bmp, Some(&rect(dx, 0.0, dw, band)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&rect(sx, 0.0, sw, band))) };
            }
        }
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            unsafe { self.t.FillRectangle(&rect(x, y, w, h), &b) };
        }
    }

    pub fn round(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            let rr = D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: radius, radiusY: radius };
            unsafe { self.t.FillRoundedRectangle(&rr, &b) };
        }
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            unsafe { self.t.DrawLine(Vector2::new(x0, y0), Vector2::new(x1, y1), &b, width, None) };
        }
    }

    /// Draw horizontal 1-DIP scanlines spaced by `step` using a single Direct2D solid brush.
    pub fn scanlines(&self, y_start: f32, y_end: f32, step: f32, c: Rgba) {
        if step <= 0.0 || y_end <= y_start || c.3 <= 0.001 {
            return;
        }
        let Some(b) = self.brush(c) else { return };
        let mut sy = y_start;
        while sy < y_end {
            unsafe { self.t.FillRectangle(&rect(0.0, sy, self.w, 1.0), &b) };
            sy += step;
        }
    }

    /// Cache a premultiplied BGRA bitmap per render target under `prefix:generation` (uploading only when `generation`
    /// changes) and draw it with linear filtering. Drops cached entries when `generation == 0` or `bgra` is empty.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_cached(&mut self, prefix: &str, generation: u64, bgra: &[u8], w: u32, h: u32, dst_x: f32, dst_y: f32, dst_w: f32, dst_h: f32, opacity: f32) {
        if generation == 0 || bgra.len() < (w * h * 4) as usize || opacity <= 0.002 {
            self.bitmaps.retain(|k, _| !k.starts_with(prefix));
            return;
        }
        let key = format!("{prefix}{generation}");
        if !self.bitmaps.contains_key(&key) {
            self.bitmaps.retain(|k, _| !k.starts_with(prefix));
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp = unsafe { self.t.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr() as _), w * 4, &props).ok() };
            self.bitmaps.insert(key.clone(), bmp);
        }
        if let Some(Some(bmp)) = self.bitmaps.get(&key) {
            unsafe {
                self.t.DrawBitmap(bmp, Some(&rect(dst_x, dst_y, dst_w, dst_h)), opacity.clamp(0.0, 1.0), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    /// A vertical gradient over (x, y, w, h): (position 0..1 from the top, colour) stops.
    pub fn gradient(&self, x: f32, y: f32, w: f32, h: f32, stops: &[(f32, Rgba)]) {
        let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, c)| D2D1_GRADIENT_STOP { position, color: color(c) }).collect();
        unsafe {
            let Ok(coll) = self.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(0.0, y), endPoint: Vector2::new(0.0, y + h) };
            if let Ok(b) = self.t.CreateLinearGradientBrush(&props, None, &coll) {
                self.t.FillRectangle(&rect(x, y, w, h), &b);
            }
        }
    }

    /// A rounded outline `width` thick inside (x, y, w, h); `dash` gives dash and gap lengths in widths.
    pub fn outline(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, c: Rgba, dash: Option<&[f32]>) {
        let Some(b) = self.brush(c) else { return };
        let half = width / 2.0;
        let rr = D2D1_ROUNDED_RECT { rect: rect(x + half, y + half, w - width, h - width), radiusX: (radius - half).max(0.0), radiusY: (radius - half).max(0.0) };
        unsafe {
            let style: Option<ID2D1StrokeStyle> = dash.and_then(|d| {
                let props = D2D1_STROKE_STYLE_PROPERTIES { dashStyle: D2D1_DASH_STYLE_CUSTOM, miterLimit: 10.0, ..Default::default() };
                gfx().d2d.CreateStrokeStyle(&props, Some(d)).ok()
            });
            self.t.DrawRoundedRectangle(&rr, &b, width, style.as_ref());
        }
    }

    pub fn layout(&self, l: &IDWriteTextLayout, x: f32, y: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            unsafe { self.t.DrawTextLayout(Vector2::new(x, y), l, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) };
        }
    }

    /// Text in a box, vertically centred, cut with "…" at the box's right edge.
    pub fn text(&self, s: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if let Some(l) = gfx().layout(s, fmt, w, h) {
            self.layout(&l, x, y, c);
        }
    }

    /// A bitmap from livae-core, made once under `key` at this window's scale and kept with the others.
    fn painted(&mut self, key: String, draw: impl FnOnce(f32) -> paint::Image) -> Option<ID2D1Bitmap> {
        if !self.bitmaps.contains_key(&key) {
            let img = draw(self.scale);
            let b = self.bitmap_from(&Pixels { w: img.w, h: img.h, data: img.bgra() }, 96.0 * self.scale);
            self.bitmaps.insert(key.clone(), b);
        }
        self.bitmaps.get(&key).cloned().flatten()
    }

    /// A Lucide icon (`livae_core::icons`) `size` DIPs square with its top-left at (x, y), in `c`.
    pub fn icon(&mut self, icon: Icon, size: f32, x: f32, y: f32, c: Rgba) {
        let rgb = [c.0, c.1, c.2].map(|v| (v * 255.0).round() as u8);
        let key = format!("icon:{}:{size}:{}:{}", icon.name(), paint::hex(rgb), self.scale);
        let Some(bmp) = self.painted(key, |scale| icons::icon(icon, (size * scale).round() as u32, rgb)) else { return };
        unsafe { self.t.DrawBitmap(&bmp, Some(&rect(x, y, size, size)), c.3, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
    }

    /// The selection's lit lane (`livae_core::paint::lane`) on (x, y, w, h), drawn for a row `rest_h` tall. While
    /// it slides to a row of another height, its top and bottom stay as drawn and only the middle stretches.
    pub fn lane(&mut self, x: f32, y: f32, w: f32, h: f32, rest_h: f32) {
        let Some(bmp) = self.painted(format!("lane:{w}x{rest_h}:{}", self.scale), |scale| paint::lane(w, rest_h, scale)) else { return };
        let cap = paint::LANE_CAP.min(rest_h / 2.0).min(h / 2.0);
        for (from, to, at, end) in [(0.0, cap, 0.0, cap), (cap, rest_h - cap, cap, h - cap), (rest_h - cap, rest_h, h - cap, h)] {
            if to > from && end > at {
                let (dst, src) = (rect(x, y + at, w, end - at), rect(0.0, from, w, to - from));
                unsafe { self.t.DrawBitmap(&bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&src)) };
            }
        }
    }

    /// A group's hairline: 1 DIP from (x, y), `w` long, white fading right (`livae_core::paint::HAIRLINE_STOPS`).
    pub fn hairline(&self, x: f32, y: f32, w: f32) {
        let stops: Vec<D2D1_GRADIENT_STOP> =
            paint::HAIRLINE_STOPS.iter().map(|&(position, a)| D2D1_GRADIENT_STOP { position, color: color(white(a)) }).collect();
        unsafe {
            let Ok(coll) = self.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(x, 0.0), endPoint: Vector2::new(x + w, 0.0) };
            if let Ok(b) = self.t.CreateLinearGradientBrush(&props, None, &coll) {
                self.t.FillRectangle(&rect(x, y, w, 1.0), &b);
            }
        }
    }

    /// An icon or thumbnail at (x, y, w, h) DIPs with rounded corners. `key` names the picture at this size; the
    /// shell worker makes it from `source` in the background and repaints this window when it is ready.
    pub fn picture(&mut self, key: &str, source: &str, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        let px = ((w * self.scale).round() as u32, (h * self.scale).round() as u32);
        let full = format!("{key}@{}x{}", px.0, px.1);
        if !self.bitmaps.contains_key(&full) {
            match shell::picture(&full, source, px, self.hwnd) {
                // Not made yet: drawn when the worker posts back.
                None => return,
                Some(p) => {
                    let b = self.bitmap(&p);
                    if self.bitmaps.len() > 400 {
                        self.bitmaps.clear();
                    }
                    self.bitmaps.insert(full.clone(), b);
                }
            }
        }
        let Some(Some(bmp)) = self.bitmaps.get(&full) else { return };
        unsafe {
            let size = bmp.GetSize();
            if radius <= 0.0 {
                self.t.DrawBitmap(bmp, Some(&rect(x, y, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                return;
            }
            let props = D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
            if let Ok(brush) = self.t.CreateBitmapBrush(bmp, Some(&props), None) {
                let m = Matrix3x2 { M11: w / size.width.max(1.0), M12: 0.0, M21: 0.0, M22: h / size.height.max(1.0), M31: x, M32: y };
                brush.SetTransform(&m);
                let rr = D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: radius, radiusY: radius };
                self.t.FillRoundedRectangle(&rr, &brush);
            }
        }
    }

    /// `p` (an opaque picture of this window's size, such as a screen copy) over the whole window at `opacity`,
    /// made into a bitmap once under `key`.
    pub fn cover(&mut self, key: &str, p: &Pixels, opacity: f32) {
        if !self.bitmaps.contains_key(key) {
            let b = self.bitmap_from(p, 96.0);
            self.bitmaps.insert(key.to_string(), b);
        }
        let Some(Some(bmp)) = self.bitmaps.get(key) else { return };
        unsafe { self.t.DrawBitmap(bmp, Some(&rect(0.0, 0.0, self.w, self.h)), opacity.clamp(0.0, 1.0), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
    }

    /// This window's part of the blurred backdrop (its own, else the panels' shared one), stretched back up from
    /// its quarter size (smooth by itself).
    pub fn backdrop(&mut self) {
        let Some(b) = self.own.clone() else { return };
        let mut at = POINT::default();
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut at);
        }
        let key = format!("backdrop{}", b.id);
        if !self.bitmaps.contains_key(&key) {
            self.bitmaps.retain(|k, _| !k.starts_with("backdrop"));
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let small = b.small();
            let size = D2D_SIZE_U { width: small.w as u32, height: small.h as u32 };
            let bmp = unsafe { self.t.CreateBitmap(size, Some(small.px.as_ptr() as _), small.w as u32 * 4, &props).ok() };
            self.bitmaps.insert(key.clone(), bmp);
        }
        let Some(Some(bmp)) = self.bitmaps.get(&key) else { return };
        let k = blur::SCALE as f32;
        let (sx, sy) = ((at.x - b.x) as f32 / k, (at.y - b.y) as f32 / k);
        let src = rect(sx, sy, self.w * self.scale / k, self.h * self.scale / k);
        unsafe { self.t.DrawBitmap(bmp, Some(&rect(0.0, 0.0, self.w, self.h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&src)) };
    }

    fn bitmap(&self, p: &Option<std::sync::Arc<Pixels>>) -> Option<ID2D1Bitmap> {
        self.bitmap_from(p.as_ref()?, 96.0 * self.scale)
    }

    fn bitmap_from(&self, p: &Pixels, dpi: f32) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
        };
        unsafe { self.t.CreateBitmap(D2D_SIZE_U { width: p.w, height: p.h }, Some(p.data.as_ptr() as _), p.w * 4, &props).ok() }
    }

    /// A one-line text field the window's height: placeholder when empty, selection, caret; scrolls to keep the
    /// caret in view. Returns where the caret is (x, top, height in DIPs) for the system caret that IMEs place
    /// their window at.
    pub fn field(&self, f: &livae_core::field::Field, fmt: &IDWriteTextFormat, x: f32, w: f32, placeholder: &str, caret: bool) -> (f32, f32, f32) {
        self.field_at(f, fmt, x, 0.0, w, self.h, placeholder, caret)
    }

    /// `field` in the box (x, y, w, h).
    pub fn field_at(&self, f: &livae_core::field::Field, fmt: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, placeholder: &str, caret: bool) -> (f32, f32, f32) {
        let g = gfx();
        let text = if f.is_empty() { placeholder } else { f.text() };
        let Some(l) = g.layout(text, fmt, 100_000.0, h) else { return (x, y, h) };
        let hit = |i: usize| -> (f32, DWRITE_HIT_TEST_METRICS) {
            let (mut px, mut py, mut m) = (0f32, 0f32, DWRITE_HIT_TEST_METRICS::default());
            let _ = unsafe { l.HitTestTextPosition(i as u32, false, &mut px, &mut py, &mut m) };
            (px, m)
        };
        let (cx, m) = if f.is_empty() { (0.0, hit(0).1) } else { hit(f.utf16(f.caret())) };
        let shift = (cx - (w - 2.0)).max(0.0);
        // An empty field's caret stands just before its hint text, so the clip makes room on the left.
        let room = if f.is_empty() { 8.0 } else { 0.0 };
        unsafe { self.t.PushAxisAlignedClip(&rect(x - room, y, w + room, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if let Some((a, b)) = f.selection() {
            let (xa, _) = hit(f.utf16(a));
            let (xb, _) = hit(f.utf16(b));
            self.fill(x + xa - shift, y + m.top, xb - xa, m.height, white(0.24));
        }
        self.layout(&l, x - shift, y, if f.is_empty() { TERTIARY } else { TEXT });
        if caret && f.selection().is_none() {
            // A plain caret like the system's: 2 DIP of text colour, the line's height, no halo (the glowing bar was
            // removed on 03.11.2026). Just after the last letter, or just before an empty field's hint text.
            let bx = if f.is_empty() { x - 4.0 } else { x + cx - shift };
            self.fill(bx, y + m.top, 2.0, m.height, TEXT);
        }
        unsafe { self.t.PopAxisAlignedClip() };
        (x + cx - shift, y + m.top, m.height)
    }
}

/// The panel glass: Windows 11 no longer draws its light blur-behind (tested 01.11.2026, the window came out
/// black), and acrylic lifts black to grey and blurs every shape away. So a panel blurs what is behind it once,
/// as it opens: a GDI copy of the screen, shrunk, blurred and dimmed to DIM by `livae_core::blur` so white text
/// stays readable over white. Black stays black, as on the Mac. With Liquid Glass (`crate::liquid`) the same copy,
/// unblurred and with a margin for the refraction at the edges, goes to the GPU instead.
pub struct Backdrop {
    id: u64,
    /// Top-left of the captured area in screen pixels.
    x: i32,
    y: i32,
    /// The blur: made with the copy in the frosted path; in the liquid one only if the GPU fails.
    small: OnceCell<blur::Small>,
    /// What the blur is made from, while it is not made yet: the copy's scale and dim.
    pending: Option<(f32, f32)>,
    /// The screen as it was (unblurred) where the windows open, with its top-left in screen pixels. A window draws
    /// it under itself while it fades in or out, so the fade starts from exactly what was there: Windows shows a
    /// window's acrylic at full size from the first frame, and it would read as a grey box behind the motion.
    /// With Liquid Glass it is the whole copy.
    sharp: Option<(i32, i32, Pixels)>,
    /// Liquid Glass: the copy on the GPU, put there by the first window that draws its glass (None inside when the
    /// GPU is not there or failed).
    liquid: Option<OnceCell<Option<liquid::Content>>>,
}

pub const DIM: f32 = 0.35;

/// Room around a liquid glass window in its screen copy, DIPs: the bevel refracts and the frost blurs what lies
/// just outside the glass.
const LIQUID_MARGIN: f32 = 48.0;

/// Liquid Glass for the next window that opens: the setting is on and the GPU is ready.
pub fn liquid_wanted() -> bool {
    crate::config::liquid_glass() && liquid::ready()
}

/// The screen under (x, y, w, h) for glass windows opening there, before they are on screen: blurred, or sharp
/// with a margin for Liquid Glass when that is on and ready.
pub fn capture_backdrop(x: i32, y: i32, w: i32, h: i32, scale: f32) -> Option<Rc<Backdrop>> {
    let t = std::time::Instant::now();
    let b = if liquid_wanted() {
        let m = (LIQUID_MARGIN * scale).round() as i32;
        screen_copy(x - m, y - m, w + 2 * m, h + 2 * m).map(|full| liquid_backdrop(full, x - m, y - m, scale))
    } else {
        screen_copy(x, y, w, h).map(|full| blurred_keeping(&full, x, y, scale, DIM, RECT { left: x, top: y, right: x + w, bottom: y + h }))
    };
    perf("panel_backdrop", t);
    b
}

/// `full`, a screen copy taken at (x, y), kept sharp for Liquid Glass; the blur waits until something needs it.
pub fn liquid_backdrop(full: Pixels, x: i32, y: i32, scale: f32) -> Rc<Backdrop> {
    Rc::new(Backdrop { id: next_backdrop_id(), x, y, small: OnceCell::new(), pending: Some((scale, DIM)), sharp: Some((x, y, full)), liquid: Some(OnceCell::new()) })
}

fn next_backdrop_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The liquid glass outline of a `w` x `h` DIP window as a Direct2D path (the gradient's shape and the contents'
/// clip).
fn glass_outline(look: liquid::Look, w: f32, h: f32) -> Option<ID2D1PathGeometry> {
    let pts: Vec<Vector2> = liquid::outline(look, w, h, 0.0, 24).into_iter().map(|(x, y)| Vector2::new(x, y)).collect();
    let first = *pts.first()?;
    unsafe {
        let path = gfx().d2d.CreatePathGeometry().ok()?;
        let sink = path.Open().ok()?;
        sink.BeginFigure(first, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&pts[1..]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some(path)
    }
}

/// An offscreen test copy started over SSH (session 0) runs on a desktop where no window target can be made: it
/// draws into a bitmap of the window's size instead, which `LIVAE_TEST_SHOT` reads like any other target.
fn bitmap_target(size: D2D_SIZE_U) -> Option<ID2D1RenderTarget> {
    use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = wic.CreateBitmap(size.width, size.height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            ..Default::default()
        };
        gfx().d2d.CreateWicBitmapRenderTarget(&bmp, &props).ok()
    }
}

/// `--test --offscreen` with `LIVAE_TEST_SHOT=<folder>`: each window's settled frame as `<part>.png` in that folder
/// and its place on the screen as `<part>.txt` ("x y w h" in pixels), so captures never need the screen.
fn test_shot(t: &ID2D1RenderTarget, hwnd: HWND, size: D2D_SIZE_U) {
    let Some(dir) = std::env::var_os("LIVAE_TEST_SHOT").filter(|_| crate::config::offscreen()) else { return };
    let part = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let read = || -> Option<Pixels> {
        unsafe {
            let dc: ID2D1DeviceContext = t.cast().ok()?;
            let props = |options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: options,
                ..Default::default()
            };
            let copy = dc.CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_NONE)).ok()?;
            copy.CopyFromRenderTarget(None, t, None).ok()?;
            let cpu = dc.CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)).ok()?;
            cpu.CopyFromBitmap(None, &copy, None).ok()?;
            let map = cpu.Map(D2D1_MAP_OPTIONS_READ).ok()?;
            let row = size.width as usize * 4;
            let mut data = Vec::with_capacity(row * size.height as usize);
            for y in 0..size.height as usize {
                data.extend_from_slice(std::slice::from_raw_parts(map.bits.add(y * map.pitch as usize), row));
            }
            let _ = cpu.Unmap();
            Some(Pixels { w: size.width, h: size.height, data })
        }
    };
    let Some(mut px) = read() else { return };
    // PNG wants straight alpha.
    for p in px.data.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let dir = std::path::PathBuf::from(dir);
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    shell::encode_png(&px, &dir.join(format!("{part}.png")));
    let _ = std::fs::write(dir.join(format!("{part}.txt")), format!("{} {} {} {}\n", r.left, r.top, r.right - r.left, r.bottom - r.top));
}

/// `--test --offscreen` with `LIVAE_TEST_SCALE=2`: windows drawn at that many pixels per DIP (the Mac's captures
/// are at 2), whatever the monitor.
fn test_scale() -> Option<f32> {
    std::env::var("LIVAE_TEST_SCALE").ok().filter(|_| crate::config::offscreen()).and_then(|v| v.parse().ok()).filter(|s: &f32| (0.5..=4.0).contains(s))
}

/// `--test --offscreen` with `LIVAE_TEST_BACKDROP=<png>`: the screen behind the windows is that picture instead of
/// the empty space they open in. It is a whole screen at the test scale, laid out as the Mac's captures lay out the
/// wallpaper: the launcher (720 DIPs wide, at `offscreen_origin`) centred, its top 22 % down.
fn test_backdrop(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    thread_local! {
        static PICTURE: Option<Pixels> = std::env::var_os("LIVAE_TEST_BACKDROP")
            .filter(|_| crate::config::offscreen())
            .and_then(|p| shell::decode_file(std::path::Path::new(&p), None, true));
    }
    PICTURE.with(|pic| {
        let pic = pic.as_ref()?;
        let k = test_scale().unwrap_or(1.0);
        let (ox, oy) = offscreen_origin();
        let (sw, sh) = (pic.w as f32 / k, pic.h as f32 / k);
        let dx = (((sw - 720.0) / 2.0).round() * k) as i32 - ox;
        let dy = ((sh * 0.22).round() * k) as i32 - oy;
        let mut out = vec![0u8; (w * h * 4) as usize];
        for row in 0..h {
            let py = y + row + dy;
            if py < 0 || py >= pic.h as i32 {
                continue;
            }
            let (x0, x1) = ((x + dx).max(0), (x + w + dx).min(pic.w as i32));
            if x1 <= x0 {
                continue;
            }
            let src = (py as usize * pic.w as usize + x0 as usize) * 4;
            let dst = (row as usize * w as usize + (x0 - x - dx) as usize) * 4;
            let n = (x1 - x0) as usize * 4;
            out[dst..dst + n].copy_from_slice(&pic.data[src..src + n]);
        }
        Some(out)
    })
}

/// `--test --liquid-bench N`: what opening the launcher costs the glass, without windows (so it also runs over SSH,
/// where windows are never shown): N times the screen copy (with LIVAE_TEST_BACKDROP, the picture), then the frosted
/// blur, then Liquid Glass (upload, capsule, a 4-row card). Times go to LIVAE_PERF.
pub fn liquid_bench(n: u32) {
    let m = monitor_at(POINT::default());
    let (x, y) = offscreen_origin();
    let px = |dip: f32| (dip * m.scale).round() as i32;
    let (w, field, card) = (px(720.0), px(72.0), px(16.0 + 4.0 * 46.0));
    let (fall, margin) = (px(28.0), px(LIQUID_MARGIN));
    for _ in 0..n {
        let t = Instant::now();
        let full = screen_copy(x, y - fall, w, fall + px(72.0 + GAP + 600.0));
        perf("bench_copy", t);
        let t = Instant::now();
        if let Some(full) = &full {
            let _ = blurred_keeping(full, x, y - fall, m.scale, DIM, RECT { left: x, top: y - fall, right: x + w, bottom: y + px(682.0) });
        }
        perf("bench_frost", t);
        let t = Instant::now();
        let Some(full) = screen_copy(x - margin, y - fall.max(margin), w + 2 * margin, fall.max(margin) + px(72.0 + GAP + 760.0) + margin) else { continue };
        perf("bench_liquid_copy", t);
        let t = Instant::now();
        let b = liquid_backdrop(full, x - margin, y - fall.max(margin), m.scale);
        let Some(content) = b.liquid_content() else { continue };
        perf("bench_liquid_upload", t);
        let (ox, oy) = (x - b.x, y - b.y);
        let t = Instant::now();
        let _ = liquid::render(content, (ox, oy, w as u32, field as u32), liquid::Look::new(36.0, liquid::Tint::Capsule), m.scale);
        let _ = liquid::render(content, (ox, oy + px(72.0 + GAP), w as u32, card as u32), liquid::Look::new(CARD_RADIUS, liquid::Tint::Card), m.scale);
        perf("bench_liquid_two_windows", t);
    }
}

/// A `--test` copy with `LIVAE_PERF=<file>`: adds "label microseconds" to that file, for timing checks.
pub fn perf(label: &str, since: std::time::Instant) {
    let us = since.elapsed().as_micros();
    if let Some(path) = std::env::var_os("LIVAE_PERF").filter(|_| crate::config::test_mode()) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{label} {us}");
        }
    }
}

/// `full`, a screen copy taken at (x, y), blurred and dimmed to `dim` (1 keeps it as bright).
pub fn blurred(full: &Pixels, x: i32, y: i32, scale: f32, dim: f32) -> Rc<Backdrop> {
    make_backdrop(full, x, y, scale, dim, None)
}

/// `blurred`, keeping the unblurred part of `full` inside `keep` (screen pixels) for windows fading in there.
pub fn blurred_keeping(full: &Pixels, x: i32, y: i32, scale: f32, dim: f32, keep: RECT) -> Rc<Backdrop> {
    make_backdrop(full, x, y, scale, dim, crop(full, x, y, keep))
}

fn make_backdrop(full: &Pixels, x: i32, y: i32, scale: f32, dim: f32, sharp: Option<(i32, i32, Pixels)>) -> Rc<Backdrop> {
    let small = OnceCell::from(blur::blur(&full.data, full.w as usize, full.h as usize, scale, dim));
    Rc::new(Backdrop { id: next_backdrop_id(), x, y, small, pending: None, sharp, liquid: None })
}

/// The part of `full` (taken at `fx`, `fy`) inside `r`, with its top-left, or None when they do not overlap.
fn crop(full: &Pixels, fx: i32, fy: i32, r: RECT) -> Option<(i32, i32, Pixels)> {
    let (x0, y0) = (r.left.max(fx), r.top.max(fy));
    let (x1, y1) = (r.right.min(fx + full.w as i32), r.bottom.min(fy + full.h as i32));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h, stride) = ((x1 - x0) as usize, (y1 - y0) as usize, full.w as usize * 4);
    let mut data = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        let start = ((y0 - fy) as usize + row) * stride + (x0 - fx) as usize * 4;
        data.extend_from_slice(&full.data[start..start + w * 4]);
    }
    Some((x0, y0, Pixels { w: w as u32, h: h as u32, data }))
}

/// Under a window that is fading: the screen as it was where the window now is (it may be falling), pixel for
/// pixel, so at opacity 0 the window shows exactly what is behind it.
fn draw_sharp(t: &ID2D1RenderTarget, hwnd: HWND, bitmaps: &mut HashMap<String, Option<ID2D1Bitmap>>, b: &Backdrop, w: f32, h: f32, scale: f32) {
    let Some((sx, sy, px)) = &b.sharp else { return };
    let key = format!("sharp{}", b.id);
    if !bitmaps.contains_key(&key) {
        bitmaps.retain(|k, _| !k.starts_with("sharp"));
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bmp = unsafe { t.CreateBitmap(D2D_SIZE_U { width: px.w, height: px.h }, Some(px.data.as_ptr() as _), px.w * 4, &props).ok() };
        bitmaps.insert(key.clone(), bmp);
    }
    let Some(Some(bmp)) = bitmaps.get(&key) else { return };
    let mut at = POINT::default();
    unsafe {
        let _ = ClientToScreen(hwnd, &mut at);
        let src = rect((at.x - sx) as f32, (at.y - sy) as f32, w * scale, h * scale);
        t.DrawBitmap(bmp, Some(&rect(0.0, 0.0, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Some(&src));
    }
}


impl Backdrop {
    /// The blur back at `w` x `h` pixels (bilinear), under `wash` black, as BGRA with alpha 255.
    pub fn full_size(&self, w: usize, h: usize, wash: f32) -> Vec<u8> {
        self.small().full_size(w, h, wash)
    }

    fn small(&self) -> &blur::Small {
        self.small.get_or_init(|| {
            let (scale, dim) = self.pending.unwrap_or((1.0, DIM));
            match &self.sharp {
                Some((_, _, full)) => blur::blur(&full.data, full.w as usize, full.h as usize, scale, dim),
                None => blur::blur(&[0, 0, 0, 255], 1, 1, 1.0, dim),
            }
        })
    }

    /// The copy on the GPU (uploaded by the first window that asks), for a liquid backdrop.
    fn liquid_content(&self) -> Option<&liquid::Content> {
        let cell = self.liquid.as_ref()?;
        cell.get_or_init(|| self.sharp.as_ref().and_then(|(_, _, full)| liquid::upload(full))).as_ref()
    }
}

/// The screen in a rectangle as an opaque picture (BGRA, alpha 255), or None when the copy fails.
pub fn screen_copy(x: i32, y: i32, w: i32, h: i32) -> Option<Pixels> {
    let mut data = screen_pixels(x, y, w, h)?;
    for a in data.iter_mut().skip(3).step_by(4) {
        *a = 255;
    }
    Some(Pixels { w: w as u32, h: h as u32, data })
}

/// The screen's pixels in a rectangle (BGRA, top row first), or None when the copy fails.
fn screen_pixels(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    if let Some(px) = test_backdrop(x, y, w, h) {
        return Some(px);
    }
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let out = match CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) if !bits.is_null() => {
                let old = SelectObject(mem, dib.into());
                let ok = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok();
                let px = ok.then(|| std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec());
                SelectObject(mem, old);
                let _ = DeleteObject(dib.into());
                px
            }
            _ => None,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        out
    }
}

/// A capsule and a card, positioned together. The owner (launcher, clipboard) draws into both.
pub struct Panel {
    pub capsule: Surface,
    pub card: Surface,
    pub width: f32,
    pub field_h: f32,
    pub card_h: f32,
    pub scale: f32,
    pub x: i32,
    pub top: i32,
    /// The window that was in front before the panel opened; focus goes back there.
    pub prev: HWND,
    pub family: Family,
}

impl Panel {
    pub fn new(field_part: isize, card_part: isize, width: f32, field_h: f32) -> Self {
        let mut capsule = Surface::new(field_part, None, true);
        let mut card = Surface::new(card_part, Some(capsule.hwnd), false);
        // The Mac's shapes: a capsule, and a card with 24 pt corners.
        capsule.look = Some(liquid::Look::new(field_h / 2.0, liquid::Tint::Capsule));
        card.look = Some(liquid::Look::new(CARD_RADIUS, liquid::Tint::Card));
        Self { capsule, card, width, field_h, card_h: 0.0, scale: 1.0, x: 0, top: 0, prev: HWND::default(), family: Family::Drop }
    }

    pub fn px(&self, dip: f32) -> i32 {
        (dip * self.scale).round() as i32
    }

    pub fn visible(&self) -> bool {
        self.capsule.visible()
    }

    pub fn showing(&self) -> bool {
        self.capsule.showing()
    }

    /// Height of capsule, gap and card in pixels for a card of `card_h` DIPs.
    pub fn total_px(&self, card_h: f32) -> i32 {
        self.px(self.field_h + if card_h > 0.0 { GAP + card_h } else { 0.0 })
    }

    /// Remember the app in front. When one of our windows is in front (the other panel is open), take the app
    /// that panel was opened over.
    pub fn remember_front(&mut self, other_prev: HWND) {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() && !crate::app::is_ours(fg) {
            self.prev = fg;
        } else if !other_prev.is_invalid() {
            self.prev = other_prev;
        }
    }

    /// Place the system caret (never shown) where the drawn caret is, so an IME opens its window there.
    pub fn set_caret(&self, at: (f32, f32, f32)) {
        unsafe {
            if GetFocus() == self.capsule.hwnd {
                let _ = SetCaretPos(self.px(at.0), self.px(at.1));
            }
        }
    }

    /// Show both windows at (x, top), falling onto it; with `activate`, take the keyboard focus.
    pub fn show(&mut self, activate: bool) {
        let w = self.px(self.width);
        if !self.visible() {
            // Room for the tallest card and the fall; captured before our windows are on screen, so they are not in
            // it. Each panel owns its copy: opening one panel hides the other, which must not clear the new one's.
            // Liquid Glass draws each card height from the copy, so it takes room for 15 rows.
            let fall = self.px(livae_core::motion::DROP_Y.max(livae_core::motion::EXIT_LIFT) as f32);
            let below = if liquid_wanted() { 760.0 } else { 600.0 };
            let b = capture_backdrop(self.x, self.top - fall, w, fall + self.px(self.field_h + GAP + below), self.scale);
            self.capsule.backdrop = b.clone();
            self.card.backdrop = b;
            self.capsule.rest = Some(POINT { x: self.x, y: self.top });
            self.card.rest = Some(POINT { x: self.x, y: self.top + self.px(self.field_h + GAP) });
        }
        self.capsule.enter(self.family);
        self.card.enter(Family::Card);
        unsafe {
            let flags = SWP_SHOWWINDOW | if activate { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOACTIVATE };
            let _ = SetWindowPos(self.capsule.hwnd, Some(HWND_TOPMOST), self.x, self.fallen(0.0), w, self.px(self.field_h), flags);
        }
        self.place_card();
        if activate {
            bring_to_front(self.capsule.hwnd);
            // An invisible system caret that follows the drawn one: IMEs open their window at it.
            let _ = unsafe { CreateCaret(self.capsule.hwnd, None, 1, self.px(self.field_h * 0.4)) };
        }
    }

    pub fn set_card(&mut self, card_h: f32) {
        self.card_h = card_h;
        if self.visible() {
            self.place_card();
        }
    }

    /// Screen y in pixels of a point `dip` below the panel's place, wherever its fall has it now.
    fn fallen(&self, dip: f32) -> i32 {
        self.top + self.px(self.capsule.frame().y + dip)
    }

    /// Move both windows with the panel's fall (the capsule's `Frame::y`) and repaint their backdrops at the new
    /// place; the capsule calls it as it paints. As on the Mac, the glass moves with its window, so no edge of the
    /// system backdrop ever shows.
    pub fn follow(&self) {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        for (s, below) in [(&self.capsule, 0.0), (&self.card, self.field_h + GAP)] {
            let (y, mut r) = (self.fallen(below), RECT::default());
            unsafe {
                if s.visible() && GetWindowRect(s.hwnd, &mut r).is_ok() && r.top != y {
                    let _ = SetWindowPos(s.hwnd, None, self.x, y, 0, 0, flags);
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(s.hwnd), None, false);
                }
            }
        }
    }

    fn place_card(&mut self) {
        self.card.cloak_until_drawn();
        unsafe {
            if self.card_h <= 0.0 {
                let _ = ShowWindow(self.card.hwnd, SW_HIDE);
                return;
            }
            let y = self.fallen(self.field_h + GAP);
            let _ = SetWindowPos(self.card.hwnd, Some(HWND_TOPMOST), self.x, y, self.px(self.width), self.px(self.card_h), SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
        self.card.keep_lit();
        if self.card.motion.get().active(Instant::now()) {
            self.card.animate();
        }
    }

    /// Hide both; with `restore`, first hand the focus back to the app that had it (while Windows still lets us).
    pub fn hide(&mut self, restore: bool) {
        unsafe {
            if GetFocus() == self.capsule.hwnd {
                let _ = DestroyCaret();
            }
            if restore && self.capsule.hwnd == GetForegroundWindow() && IsWindow(Some(self.prev)).as_bool() {
                let _ = SetForegroundWindow(self.prev);
            }
        }
        self.capsule.exit();
        self.card.exit();
    }

    /// Window rectangles for `--dump`: "x y w h" in pixels, or "hidden".
    pub fn geometry(&self) -> (String, String) {
        let r = |s: &Surface| {
            if !s.visible() {
                return "hidden".to_string();
            }
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(s.hwnd, &mut r) };
            format!("{} {} {} {}", r.left, r.top, r.right - r.left, r.bottom - r.top)
        };
        (r(&self.capsule), r(&self.card))
    }
}

/// Bring our window to the front. Windows refuses SetForegroundWindow to a background app unless it just got
/// input (our hotkey counts); if it still refuses, borrow the front app's input queue for the call.
pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let fg = GetForegroundWindow();
        if fg != hwnd {
            let theirs = GetWindowThreadProcessId(fg, None);
            let ours = GetCurrentThreadId();
            if theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, true).as_bool() {
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(ours, theirs, false);
            }
        }
        let _ = SetFocus(Some(hwnd));
    }
}

pub struct Monitor {
    pub work: RECT,
    /// The whole monitor, taskbar included.
    pub full: RECT,
    pub scale: f32,
}

/// The work area (screen minus taskbar) and DPI scale of the monitor nearest to `pt`.
pub fn monitor_at(pt: POINT) -> Monitor {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut work = mi.rcWork;
        if work.right <= work.left || work.bottom <= work.top {
            work = RECT { left: 0, top: 0, right: 1280, bottom: 800 };
        }
        let full = if mi.rcMonitor.right > mi.rcMonitor.left { mi.rcMonitor } else { work };
        Monitor { work, full, scale: test_scale().unwrap_or((dx.max(48) as f32 / 96.0).clamp(0.5, 5.0)) }
    }
}

/// Far outside every monitor, for `--offscreen` check copies.
pub fn offscreen_origin() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN) - 8000, GetSystemMetrics(SM_YVIRTUALSCREEN) - 8000) }
}

/// `v` kept within lo..=hi; on a work area narrower than the panel, the left edge wins (never a panic).
pub fn fit(v: i32, lo: i32, hi: i32) -> i32 {
    if hi < lo { lo } else { v.clamp(lo, hi) }
}

pub fn cursor() -> POINT {
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    pt
}

/// The window is shown. An offscreen test copy started over SSH runs on a desktop nobody sees, where no window
/// counts as visible: its own shown flag is what matters there.
fn shown(hwnd: HWND) -> bool {
    unsafe {
        if crate::config::offscreen() {
            return GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_VISIBLE.0 as isize != 0;
        }
        IsWindowVisible(hwnd).as_bool()
    }
}

/// The window class every glass window uses.
pub fn register() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(panel_proc),
            hInstance: instance.into(),
            lpszClassName: w!("LivaePanel"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let part = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let passive = matches!(part, LAUNCHER_CARD | CLIP_CARD | HUD | JOURNAL_VEIL | NOTICE | SNOOZE_PILL | SLEEP_VEIL);
        match msg {
            // The frame stays for DWM's backdrop but takes no room: the client area is the whole window.
            WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
            WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => return LRESULT(1),
            // No classic frame painting: with no non-client area it could only draw the white border that
            // flashed around the glass on opening and while scrolling.
            WM_NCPAINT => return LRESULT(0),
            WM_GETMINMAXINFO => {
                // A thick-frame window has a minimum and a maximum size (the screen's); ours are sized by us alone.
                let mm = lparam.0 as *mut MINMAXINFO;
                if let Some(mm) = mm.as_mut() {
                    mm.ptMinTrackSize = POINT { x: 1, y: 1 };
                    mm.ptMaxTrackSize = POINT { x: 32000, y: 32000 };
                }
                return LRESULT(0);
            }
            // Always "active", lParam -1: DWM keeps the acrylic lit (it turns a flat grey on an inactive window)
            // without repainting the frame. The window still loses the focus as usual.
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)),
            WM_MOUSEACTIVATE if passive => return LRESULT(MA_NOACTIVATE as isize),
            // We size each window for its monitor when it opens.
            WM_DPICHANGED => return LRESULT(0),
            WM_TIMER if matches!(wparam.0, motion::FRAME_TIMER | motion::BAND_TIMER) => {
                if shown(hwnd) {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
                    // Nothing on a desktop nobody sees gets WM_PAINT (the offscreen test copy over SSH): paint now.
                    if !IsWindowVisible(hwnd).as_bool() {
                        SendMessageW(hwnd, WM_PAINT, None, None);
                    }
                } else {
                    let _ = KillTimer(Some(hwnd), wparam.0);
                }
                return LRESULT(0);
            }
            // The light has a new picture. It is painted once nothing else waits: a posted message goes before the
            // mouse and the keyboard, and pictures come faster than they are shown.
            crate::pane::WM_LIGHT => {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
                if !IsWindowVisible(hwnd).as_bool() && shown(hwnd) {
                    SendMessageW(hwnd, WM_PAINT, None, None);
                }
                return LRESULT(0);
            }
            WM_TIMER if part == HUD && wparam.0 == 1 => {
                let _ = KillTimer(Some(hwnd), 1);
                HUD_STATE.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() && let Some(hud) = slot.as_mut() {
                        hud.surface.exit();
                    }
                });
                return LRESULT(0);
            }
            WM_PAINT if part == HUD => {
                hud_paint();
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_PAINT if part == NOTICE => {
                with_notice(draw_notice);
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            // The countdown stopped (away, Focus), or nobody pressed: the capsule goes.
            WM_TIMER if part == NOTICE && wparam.0 == 2 => {
                hide_notice();
                return LRESULT(0);
            }
            WM_LBUTTONUP if part == NOTICE => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
                let hit = NOTICE_STATE.with(|c| {
                    c.borrow().as_ref().and_then(|n| {
                        let (px, py, pw, ph) = n.pill;
                        let (x, y) = (x / n.scale, y / n.scale);
                        n.button.filter(|_| x >= px && x <= px + pw && y >= py && y <= py + ph)
                    })
                });
                if let Some((_, press)) = hit {
                    press();
                }
                return LRESULT(0);
            }
            _ => {}
        }
        let routed = match part {
            LAUNCHER_FIELD | LAUNCHER_CARD => crate::launcher::message(part, msg, wparam, lparam),
            CLIP_FIELD | CLIP_CARD => crate::clipboard::message(part, msg, wparam, lparam),
            BREAK => crate::breaks::message(hwnd, msg, wparam, lparam),
            JOURNAL | JOURNAL_VEIL => crate::journal::message(hwnd, msg, wparam, lparam),
            SNOOZE_PILL => crate::pill::message(hwnd, msg, wparam, lparam),
            SLEEP | SLEEP_VEIL => crate::sleep::message(hwnd, msg, wparam, lparam),
            _ => None,
        };
        if msg == WM_PAINT {
            let _ = ValidateRect(Some(hwnd), None);
            return LRESULT(0);
        }
        routed.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
    }
}

// The toast ("Copied 42"): a small glass capsule that never takes the focus and hides itself.

struct Hud {
    surface: Surface,
    text: String,
    scale: f32,
    width: f32,
}

thread_local! {
    static HUD_STATE: RefCell<Option<Hud>> = const { RefCell::new(None) };
}

/// Show `text` centred on `at` for a moment.
pub fn toast(text: &str, at: POINT) {
    HUD_STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let hud = slot.get_or_insert_with(|| {
            let mut surface = Surface::new(HUD, None, false);
            // A capsule of the Mac's frosted glass.
            surface.look = Some(liquid::Look::new(22.0, liquid::Tint::Frosted));
            Hud { surface, text: String::new(), scale: 1.0, width: 0.0 }
        });
        let m = monitor_at(at);
        hud.scale = m.scale;
        hud.text = text.to_string();
        let fmt = gfx().format(Font::Sans, 16.0, windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL, false, false);
        let w_dip = gfx().width(text, &fmt) + 48.0;
        hud.width = w_dip;
        let (w, h) = ((w_dip * m.scale).round() as i32, (44.0 * m.scale).round() as i32);
        let (x, y) = if crate::config::offscreen() {
            offscreen_origin()
        } else {
            (fit(at.x - w / 2, m.work.left + 8, m.work.right - w - 8), fit(at.y - h / 2, m.work.top + 8, m.work.bottom - h - 8))
        };
        if !hud.surface.visible() {
            hud.surface.backdrop = capture_backdrop(x, y, w, h, m.scale);
        }
        hud.surface.rest = Some(POINT { x, y });
        hud.surface.enter(Family::Bloom);
        unsafe {
            let _ = SetWindowPos(hud.surface.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            hud.surface.keep_lit();
            let hold = motion::duration(livae_core::motion::FOCUS_MS + 1300).as_millis().min(u32::MAX as u128) as u32;
            let _ = SetTimer(Some(hud.surface.hwnd), 1, hold, None);
        }
        draw_hud(hud);
    });
}

fn draw_hud(hud: &mut Hud) {
    let text = hud.text.clone();
    hud.surface.draw(hud.scale, |c| {
        c.glass(1.0);
        let fmt = gfx().format(Font::Sans, 16.0, windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL, false, false);
        let tw = gfx().width(&text, &fmt);
        c.text(&text, &fmt, (c.w - tw) / 2.0, 0.0, tw + 2.0, c.h, TEXT);
    });
}

fn hud_paint() {
    HUD_STATE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() && let Some(h) = slot.as_mut() {
            draw_hud(h);
        }
    });
}

// The break warning ("Break in 9 s" and Skip break): a capsule like the toast that never takes the focus, but whose
// button can be clicked. 48 DIP tall; the button sits in a 32 DIP fill inset 8 DIP, so its corners follow the capsule's.

const NOTICE_H: f32 = 48.0;
const PILL_H: f32 = 32.0;
const PILL_INSET: f32 = 8.0;

struct Notice {
    surface: Surface,
    text: String,
    /// The pill's words and what it does; None: only the line.
    button: Option<(&'static str, fn())>,
    scale: f32,
    width: f32,
    /// The button's fill in DIPs: x, y, width, height (no width without a button).
    pill: (f32, f32, f32, f32),
}

thread_local! {
    static NOTICE_STATE: RefCell<Option<Notice>> = const { RefCell::new(None) };
}

fn with_notice(f: impl FnOnce(&mut Notice)) {
    NOTICE_STATE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() && let Some(n) = slot.as_mut() {
            f(n);
        }
    });
}

fn notice_format() -> IDWriteTextFormat {
    gfx().format(Font::Sans, 14.0, windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_MEDIUM, false, false)
}

/// The warning's "Break in 10 s": a type step up from its button, semibold.
fn notice_title_format() -> IDWriteTextFormat {
    gfx().format(Font::Sans, 16.0, windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)
}

/// True black: the warning's surface, and the button's text on its light pill.
const INK: Rgba = Rgba(0.0, 0.0, 0.0, 1.0);

/// Show or update the capsule, its top edge centred on `top`; it pops in the first time and goes by itself after
/// `hold` ms without another call (for a break: when the countdown stops calling). A new version uses it too.
pub fn notice(text: &str, button: Option<(&'static str, fn())>, top: POINT, hold: u32) {
    NOTICE_STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let n = slot.get_or_insert_with(|| Notice { surface: Surface::new(NOTICE, None, false), text: String::new(), button: None, scale: 1.0, width: 0.0, pill: (0.0, 0.0, 0.0, 0.0) });
        let m = monitor_at(top);
        n.scale = m.scale;
        n.text = text.to_string();
        n.button = button;
        let fmt = notice_format();
        // The label fits its widest count ("in 10 s"), so the button stays put as the seconds tick down.
        let label_w = gfx().width(text, &notice_title_format()).max(110.0);
        let pill_w = button.map_or(0.0, |(b, _)| gfx().width(b, &fmt) + 32.0);
        n.width = 24.0 + label_w + if button.is_some() { 16.0 + pill_w + PILL_INSET } else { 24.0 };
        n.pill = (n.width - PILL_INSET - pill_w, (NOTICE_H - PILL_H) / 2.0, pill_w, PILL_H);
        let (w, h) = ((n.width * m.scale).round() as i32, (NOTICE_H * m.scale).round() as i32);
        let (x, y) = if crate::config::offscreen() { offscreen_origin() } else { (top.x - w / 2, top.y) };
        if !n.surface.showing() {
            if !n.surface.visible() {
                n.surface.backdrop = capture_backdrop(x, y, w, h, m.scale);
            }
            n.surface.enter(Family::Bloom);
        }
        unsafe {
            let _ = SetWindowPos(n.surface.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            n.surface.keep_lit();
            let _ = SetTimer(Some(n.surface.hwnd), 2, hold, None);
        }
        draw_notice(n);
    });
}

pub fn hide_notice() {
    with_notice(|n| {
        unsafe {
            let _ = KillTimer(Some(n.surface.hwnd), 2);
        }
        n.surface.exit();
    });
}

/// Opaque true black inside a light hairline, as on the Mac: glass vanished against a black desktop and a light
/// capsule was rejected (Mateus, 03.11.2026). Skip break, the one action, is the light pill.
fn draw_notice(n: &mut Notice) {
    let (text, button, pill) = (n.text.clone(), n.button, n.pill);
    n.surface.draw(n.scale, |c| {
        // DWM rounds the window's corners by 8 px: the edge follows them.
        c.round(0.0, 0.0, c.w, c.h, 8.0, white(0.45));
        c.round(1.5, 1.5, c.w - 3.0, c.h - 3.0, 6.5, INK);
        let title = notice_title_format();
        c.text(&text, &title, 24.0, 0.0, gfx().width(&text, &title) + 2.0, c.h, TEXT);
        let Some((button, _)) = button else { return };
        let fmt = notice_format();
        let (px, py, pw, ph) = pill;
        c.round(px, py, pw, ph, ph / 2.0, TEXT);
        let bw = gfx().width(button, &fmt);
        c.text(button, &fmt, px + (pw - bw) / 2.0, 0.0, bw + 2.0, c.h, INK);
    });
}
