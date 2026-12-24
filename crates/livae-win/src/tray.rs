//! The tray icon and its menu: first what needs you (each with its icon in its colour), then Search, Clipboard, the
//! journal and its status, Pause clipboard history, Breaks (what is next, take one now, skip, pause, resume),
//! Settings, Check for updates (and the version), Quit. The icon is the Mac's menu-bar mark, drawn at the tray's size in the taskbar's theme colour:
//! dimmed while the history is paused; a dot in the top-right day's place while something needs you (one list,
//! `livae_core::needs`, feeds the dot and the menu).

use std::cell::{Cell, RefCell};

use livae_core::icons;
use livae_core::needs::{self, Need};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ELLIPSE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Rgba};

pub const WM_TRAY: u32 = WM_APP + 1;

pub const SEARCH: u32 = 1;
pub const CLIPBOARD: u32 = 2;
pub const PAUSE: u32 = 3;
pub const SETTINGS: u32 = 4;
pub const QUIT: u32 = 5;
pub const JOURNAL: u32 = 6;
pub const BREAK_NOW: u32 = 7;
pub const BREAK_SKIP: u32 = 8;
pub const BREAK_PAUSE_HOUR: u32 = 9;
pub const BREAK_PAUSE_MORNING: u32 = 10;
pub const BREAK_RESUME: u32 = 11;
pub const YEAR: u32 = 12;
pub const EQ_TOGGLE: u32 = 13;
pub const EQ_EDIT: u32 = 14;
pub const EQ_COMPARE: u32 = 15;
pub const EQ_APO: u32 = 16;
pub const UPDATE: u32 = 17;
pub const UPDATE_PAGE: u32 = 18;
pub const UPDATE_SKIP: u32 = 19;
pub const UPDATE_CHECK: u32 = 20;
pub const BREAK_LOOK_AWAY: u32 = 21;
pub const SLEEP_SHOW: u32 = 22;
pub const SLEEP_OFF: u32 = 23;

/// What the icon shows: (paused, the dot's colour, light taskbar).
type Look = (bool, Option<[u8; 3]>, bool);

thread_local! {
    static ICON: Cell<HICON> = const { Cell::new(HICON(std::ptr::null_mut())) };
    /// What the icon last showed.
    static SHOWN: Cell<Option<Look>> = const { Cell::new(None) };
    /// Last applied tray state `(Look, tip)` so `update()` skips redundant `Shell_NotifyIconW(NIM_MODIFY)` IPCs.
    static LAST_APPLIED: RefCell<Option<(Look, String)>> = const { RefCell::new(None) };
    /// Each need's menu icon, made once.
    static MENU_ICONS: RefCell<Vec<([u8; 3], icons::Icon, HBITMAP)>> = const { RefCell::new(Vec::new()) };
}

/// What needs you now: one list for the icon's dot and the menu's first lines.
fn needs_now() -> Vec<Need> {
    needs::needs(
        crate::breaks::due(),
        crate::hotkeys::taken(),
        crate::config::broken(),
        crate::journal::waiting_since(),
        crate::sleep::waiting_since(),
        livae_core::update::available().map(|r| r.tag),
    )
}

fn light_taskbar() -> bool {
    let mut v = 0u32;
    let mut size = 4u32;
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, w!("SystemUsesLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut size)) };
    ok.is_ok() && v == 1
}

fn data(hwnd: HWND, with_icon: bool) -> NOTIFYICONDATAW {
    let paused = crate::clipboard::paused();
    let list = needs_now();
    let mut nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY, ..Default::default() };
    let tip = match list.first() {
        Some(Need::ShortcutTaken) => "Livae: another app holds one of your shortcuts; retrying".to_string(),
        Some(need) => format!("Livae: {}", need.text()),
        None if paused => "Livae: clipboard history paused".to_string(),
        None => "Livae".to_string(),
    };
    for (d, s) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *d = s;
    }
    if with_icon {
        let light = light_taskbar();
        let state = (paused, needs::dot(&list), light);
        if SHOWN.with(|s| s.get()) != Some(state) || ICON.with(|i| i.get()).is_invalid() {
            let ink = if light { Rgba(0.08, 0.09, 0.11, 1.0) } else { Rgba(1.0, 1.0, 1.0, 1.0) };
            if let Some(icon) = mark(Rgba(ink.0, ink.1, ink.2, if paused { 0.45 } else { 1.0 }), state.1) {
                let old = ICON.with(|i| i.replace(icon));
                if !old.is_invalid() {
                    let _ = unsafe { DestroyIcon(old) };
                }
                SHOWN.with(|s| s.set(Some(state)));
            }
        }
        nid.hIcon = ICON.with(|i| i.get());
        nid.uFlags |= NIF_ICON;
    }
    nid
}

pub fn add(hwnd: HWND) {
    LAST_APPLIED.with(|l| *l.borrow_mut() = None);
    let nid = data(hwnd, true);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// Refresh the icon and tooltip only when paused state, dot colour, taskbar theme or tooltip actually changed.
pub fn update(hwnd: HWND) {
    let paused = crate::clipboard::paused();
    let list = needs_now();
    let tip = match list.first() {
        Some(Need::ShortcutTaken) => "Livae: another app holds one of your shortcuts; retrying".to_string(),
        Some(need) => format!("Livae: {}", need.text()),
        None if paused => "Livae: clipboard history paused".to_string(),
        None => "Livae".to_string(),
    };
    let key = ((paused, needs::dot(&list), light_taskbar()), tip);
    if LAST_APPLIED.with(|l| l.borrow().as_ref() == Some(&key)) {
        return;
    }
    let nid = data(hwnd, true);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
    LAST_APPLIED.with(|l| *l.borrow_mut() = Some(key));
}

pub fn remove(hwnd: HWND) {
    let nid = data(hwnd, false);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Show the menu at the pointer; returns the chosen command (0 for none).
pub fn menu(hwnd: HWND) -> u32 {
    let s = crate::config::get();
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let add = |flags: MENU_ITEM_FLAGS, id: u32, text: &str| {
            let _ = AppendMenuW(m, flags, id as usize, &HSTRING::from(text));
        };
        // As on the Mac: first what needs you, each with its icon in its colour (a click deals with it), then the three
        // groups: what you open (most used first), what runs in the background, the app. The text after a tab shows
        // right-aligned, where menus show shortcuts; the journal shows its status there.
        let list = needs_now();
        for need in &list {
            let id = match need {
                Need::BreakDue => BREAK_NOW,
                Need::ShortcutTaken | Need::SettingsBroken => SETTINGS,
                Need::JournalWaits(_) => JOURNAL,
                Need::SleepTime(_) => SLEEP_SHOW,
                Need::Update(_) => UPDATE,
            };
            // A new version: update, read about it, or skip it; while it installs, the line only says so.
            let update = (id == UPDATE && !livae_core::update::installing()).then(|| CreatePopupMenu().ok()).flatten();
            match update {
                Some(sub) => {
                    let _ = AppendMenuW(sub, MF_STRING, UPDATE as usize, w!("Update and restart"));
                    let _ = AppendMenuW(sub, MF_STRING, UPDATE_PAGE as usize, w!("What\u{2019}s new"));
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(sub, MF_STRING, UPDATE_SKIP as usize, w!("Skip this version"));
                    let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, &HSTRING::from(need.text()));
                }
                None if id == UPDATE => add(MF_STRING | MF_GRAYED, 0, &livae_core::update::status_line()),
                None => add(MF_STRING, id, &need.text()),
            }
            if let Some(bitmap) = menu_icon(*need) {
                let info = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bitmap, ..Default::default() };
                let _ = SetMenuItemInfoW(m, (GetMenuItemCount(Some(m)) - 1) as u32, true, &info);
            }
        }
        if !list.is_empty() {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        }
        add(MF_STRING, SEARCH, &format!("Search\t{}", s.launcher));
        add(MF_STRING, CLIPBOARD, &format!("Clipboard\t{}", s.clipboard));
        let journal = crate::journal::status_line();
        add(MF_STRING, JOURNAL, &if journal.is_empty() { "Journal\u{2026}".to_string() } else { format!("Journal\u{2026}\t{journal}") });
        add(MF_STRING, YEAR, "Year View");
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        // Breaks: what is next, and the few things one does with it.
        if let Ok(breaks) = CreatePopupMenu() {
            let sub = |flags: MENU_ITEM_FLAGS, id: u32, text: &str| {
                let _ = AppendMenuW(breaks, flags, id as usize, &HSTRING::from(text));
            };
            sub(MF_STRING | MF_GRAYED, 0, &crate::breaks::status_line());
            let _ = AppendMenuW(breaks, MF_SEPARATOR, 0, PCWSTR::null());
            sub(MF_STRING, BREAK_NOW, "Take a break now");
            sub(MF_STRING, BREAK_SKIP, "Skip to next break");
            sub(MF_STRING, BREAK_PAUSE_HOUR, "Pause for 1 hour");
            sub(MF_STRING, BREAK_PAUSE_MORNING, "Pause until tomorrow");
            sub(MF_STRING, BREAK_RESUME, "Resume");
            let _ = AppendMenuW(breaks, MF_SEPARATOR, 0, PCWSTR::null());
            let look_away = s.breaks.mode == livae_core::settings::BreakMode::LookAway;
            sub(MF_STRING | if look_away { MF_CHECKED } else { MF_UNCHECKED }, BREAK_LOOK_AWAY, "Look-away mode (camera)");
            let _ = AppendMenuW(m, MF_POPUP, breaks.0 as usize, w!("Breaks"));
        }
        // Sleep nudge: status, preview/open, or silence for tonight.
        if let Ok(sleep) = CreatePopupMenu() {
            let sub = |flags: MENU_ITEM_FLAGS, id: u32, text: &str| {
                let _ = AppendMenuW(sleep, flags, id as usize, &HSTRING::from(text));
            };
            sub(MF_STRING | MF_GRAYED, 0, &crate::sleep::status_line());
            let _ = AppendMenuW(sleep, MF_SEPARATOR, 0, PCWSTR::null());
            sub(MF_STRING, SLEEP_SHOW, "Show nudge now");
            sub(MF_STRING, SLEEP_OFF, "Off for tonight");
            let _ = AppendMenuW(m, MF_POPUP, sleep.0 as usize, w!("Sleep nudge"));
        }
        // The equaliser: what it is doing, on or off, and where its profiles live (settings.toml, [sound]).
        if let Ok(eq) = CreatePopupMenu() {
            let sub = |flags: MENU_ITEM_FLAGS, id: u32, text: &str| {
                let _ = AppendMenuW(eq, flags, id as usize, &HSTRING::from(text));
            };
            sub(MF_STRING | MF_GRAYED, 0, &crate::sound::status());
            if crate::sound::needs_apo() {
                sub(MF_STRING, EQ_APO, "Install Equalizer APO on this output\u{2026}");
            }
            let _ = AppendMenuW(eq, MF_SEPARATOR, 0, PCWSTR::null());
            sub(MF_STRING, EQ_TOGGLE, if s.sound.eq { "Turn off" } else { "Turn on" });
            sub(MF_STRING | if s.sound.bypass { MF_CHECKED } else { MF_UNCHECKED } | if s.sound.eq { MF_ENABLED } else { MF_GRAYED }, EQ_COMPARE, "Filters off (compare)");
            sub(MF_STRING, EQ_EDIT, "Edit profiles\u{2026}");
            let _ = AppendMenuW(m, MF_POPUP, eq.0 as usize, w!("Equaliser"));
        }
        add(MF_STRING | if crate::clipboard::paused() { MF_CHECKED } else { MF_UNCHECKED }, PAUSE, "Pause clipboard history");
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        add(MF_STRING, SETTINGS, "Settings");
        if livae_core::update::available().is_none() {
            add(MF_STRING, UPDATE_CHECK, &format!("Check for updates\t{}", livae_core::update::current().0));
        }
        add(MF_STRING, QUIT, "Quit Livae");
        // A tray menu needs its window in front, or it never closes when you click elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let pt = glass::cursor();
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        cmd.0 as u32
    }
}

/// A need's icon in its colour at the small-icon size, as the premultiplied 32-bit bitmap a menu line draws with
/// its alpha. Made once and kept: a menu never frees its bitmaps.
fn menu_icon(need: Need) -> Option<HBITMAP> {
    let (color, icon) = (need.color(), need.icon());
    if let Some(b) = MENU_ICONS.with(|m| m.borrow().iter().find(|e| e.0 == color && e.1 == icon).map(|e| e.2)) {
        return Some(b);
    }
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let px = icons::icon(icon, size, color).bgra();
    let bitmap = unsafe { dib(size, &px)? };
    MENU_ICONS.with(|m| m.borrow_mut().push((color, icon, bitmap)));
    Some(bitmap)
}

/// A top-down 32-bit bitmap `size` square holding `px` (BGRA).
unsafe fn dib(size: u32, px: &[u8]) -> Option<HBITMAP> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len().min((size * size * 4) as usize)) };
    Some(bitmap)
}

/// Livae's mark in `ink` at the system's small-icon size: a 3 x 3 grid of days with the middle day lit, the other
/// days faint; with `dot`, a dot in that colour takes the top-right day's place.
fn mark(ink: Rgba, dot: Option<[u8; 3]>) -> Option<HICON> {
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = wic.CreateBitmap(size, size, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            ..Default::default()
        };
        let d2d = &glass::gfx().d2d;
        let rt = d2d.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        let s = size as f32;
        let (cell, gap) = (s * 0.26, s * 0.08);
        let o = (s - (3.0 * cell + 2.0 * gap)) / 2.0;
        for r in 0..3 {
            for c in 0..3 {
                if dot.is_some() && (r, c) == (0, 2) {
                    continue;
                }
                let lit = r == 1 && c == 1;
                let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: ink.0, g: ink.1, b: ink.2, a: ink.3 * if lit { 1.0 } else { 0.35 } }, None).ok()?;
                let (x, y) = (o + c as f32 * (cell + gap), o + r as f32 * (cell + gap));
                let rect = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + cell, bottom: y + cell }, radiusX: cell * 0.2, radiusY: cell * 0.2 };
                rt.FillRoundedRectangle(&rect, &brush);
            }
        }
        if let Some(d) = dot {
            let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: d[0] as f32 / 255.0, g: d[1] as f32 / 255.0, b: d[2] as f32 / 255.0, a: 1.0 }, None).ok()?;
            let radius = livae_core::paint::DOT_SIZE * s / 2.0;
            let center = windows_numerics::Vector2 { X: o + 2.0 * (cell + gap) + cell / 2.0, Y: o + cell / 2.0 };
            rt.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: radius, radiusY: radius }, &brush);
        }
        rt.EndDraw(None, None).ok()?;
        let mut px = vec![0u8; (size * size * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), size * 4, &mut px).ok()?;
        // Icons take straight alpha: undo Direct2D's premultiplied colour.
        for p in px.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            for v in &mut p[..3] {
                *v = (*v as u32 * 255 + a / 2).checked_div(a).map_or(0, |c| c.min(255) as u8);
            }
        }
        let color: HBITMAP = dib(size, &px)?;
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
