//! The tray icon and its menu: first what needs you (each with its icon in its colour), then Search, Clipboard, the
//! journal and its status, Pause clipboard history, Breaks (what is next, take one now, skip, pause, resume),
//! Settings, Check for updates (and the version), Quit. The icon is Livae's logo, as in the Mac's menu bar, drawn at the tray's size in the taskbar's theme colour:
//! dimmed while the history is paused; a dot in the top-right pane's place while something needs you (one list,
//! `livae_core::needs`, feeds the dot and the menu).

use std::cell::{Cell, RefCell};

use livae_core::icons;
use livae_core::needs::{self, Need};
use livae_core::paint::{self, Corner};
use livae_core::settings::EveningFlow;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP};
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Rgba};
use crate::{app, config, shell};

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
pub const GAME: u32 = 24;
pub const NIGHT_TOGGLE: u32 = 25;
pub const NIGHT_TONIGHT: u32 = 26;

/// What the icon shows: (paused, the dot's colour, light taskbar).
type Look = (bool, Option<[u8; 3]>, bool);

thread_local! {
    /// The icon last drawn, and what it shows.
    static ICON: Cell<Option<(Look, HICON)>> = const { Cell::new(None) };
    /// The look and tooltip Explorer has taken, so `refresh` calls it only for a change; None: it has no icon of ours.
    static SHOWN: RefCell<Option<(Look, String)>> = const { RefCell::new(None) };
    /// Each need's menu icon, made once.
    static MENU_ICONS: RefCell<Vec<([u8; 3], icons::Icon, HBITMAP)>> = const { RefCell::new(Vec::new()) };
}

/// What needs you now: one list for the icon's dot and the menu's first lines.
fn needs_now() -> Vec<Need> {
    needs::needs(
        crate::breaks::due(),
        crate::hotkeys::taken(),
        config::broken(),
        crate::journal::waiting_since(),
        crate::sleep::waiting_since(),
        livae_core::update::available().map(|r| r.tag),
    )
}

/// The look and the tooltip the icon should have now.
fn wanted() -> (Look, String) {
    let paused = crate::clipboard::paused();
    let list = needs_now();
    let tip = match list.first() {
        Some(Need::ShortcutTaken) => "Livae: another app holds one of your shortcuts; retrying".to_string(),
        Some(need) => format!("Livae: {}", need.text()),
        None if paused => "Livae: clipboard history paused".to_string(),
        None => "Livae".to_string(),
    };
    ((paused, needs::dot(&list), shell::personalization(w!("SystemUsesLightTheme")) == Some(1)), tip)
}

/// The icon for `look`, drawn again only when the look changes.
fn icon(look: Look) -> HICON {
    let last = ICON.get();
    if let Some((_, icon)) = last.filter(|(shows, _)| *shows == look) {
        return icon;
    }
    let (paused, dot, light) = look;
    let ink = if light { Rgba(0.08, 0.09, 0.11, 1.0) } else { Rgba(1.0, 1.0, 1.0, 1.0) };
    let Some(icon) = mark(Rgba(ink.0, ink.1, ink.2, if paused { 0.45 } else { 1.0 }), dot) else { return last.map_or(HICON::default(), |(_, i)| i) };
    ICON.set(Some((look, icon)));
    if let Some((_, old)) = last {
        let _ = unsafe { DestroyIcon(old) };
    }
    icon
}

fn data() -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: app::main_hwnd(), uID: 1, ..Default::default() }
}

/// Explorer started again: it has no icon of ours any more.
pub fn add_again() {
    SHOWN.set(None);
    refresh();
}

/// Bring the icon and its tooltip up to date. Explorer can be too busy to take them (at sign-in above all): what it did
/// not take is offered again at the next look, every 30 s.
pub fn refresh() {
    if config::test_mode() {
        return;
    }
    let wanted = wanted();
    if SHOWN.with_borrow(|s| s.as_ref() == Some(&wanted)) {
        return;
    }
    let mut nid = data();
    nid.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon(wanted.0);
    for (d, s) in nid.szTip.iter_mut().zip(wanted.1.encode_utf16().take(127)) {
        *d = s;
    }
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() || Shell_NotifyIconW(NIM_ADD, &nid).as_bool() } {
        SHOWN.set(Some(wanted));
    }
}

pub fn remove() {
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data()) };
}

fn item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: u32, text: &str) {
    let _ = unsafe { AppendMenuW(menu, flags, id as usize, &HSTRING::from(text)) };
}

fn separator(menu: HMENU) {
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
}

/// A menu of its own under the line `text`: `status` in grey, then what `fill` adds.
fn submenu(menu: HMENU, text: &str, status: &str, fill: impl FnOnce(HMENU)) {
    let Ok(sub) = (unsafe { CreatePopupMenu() }) else { return };
    item(sub, MF_STRING | MF_GRAYED, 0, status);
    fill(sub);
    let _ = unsafe { AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(text)) };
}

fn checked(on: bool) -> MENU_ITEM_FLAGS {
    MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED }
}

/// Show the menu at the pointer; returns the chosen command (0 for none).
pub fn menu(hwnd: HWND) -> u32 {
    let s = config::get();
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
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
                    item(sub, MF_STRING, UPDATE, "Update and restart");
                    item(sub, MF_STRING, UPDATE_PAGE, "What\u{2019}s new");
                    separator(sub);
                    item(sub, MF_STRING, UPDATE_SKIP, "Skip this version");
                    let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, &HSTRING::from(need.text()));
                }
                None if id == UPDATE => item(m, MF_STRING | MF_GRAYED, 0, &livae_core::update::status_line()),
                None => item(m, MF_STRING, id, &need.text()),
            }
            if let Some(bitmap) = menu_icon(*need) {
                let info = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bitmap, ..Default::default() };
                let _ = SetMenuItemInfoW(m, (GetMenuItemCount(Some(m)) - 1) as u32, true, &info);
            }
        }
        if !list.is_empty() {
            separator(m);
        }
        item(m, MF_STRING, SEARCH, &format!("Search\t{}", s.launcher));
        item(m, MF_STRING, CLIPBOARD, &format!("Clipboard\t{}", s.clipboard));
        let journal = crate::journal::status_line();
        item(m, MF_STRING, JOURNAL, &if journal.is_empty() { "Journal\u{2026}".to_string() } else { format!("Journal\u{2026}\t{journal}") });
        item(m, MF_STRING, YEAR, "Year View");
        separator(m);
        // Breaks: what is next, and the few things one does with it.
        submenu(m, "Breaks", &crate::breaks::status_line(), |sub| {
            separator(sub);
            item(sub, MF_STRING, BREAK_NOW, "Take a break now");
            item(sub, MF_STRING, BREAK_SKIP, "Skip to next break");
            item(sub, MF_STRING, BREAK_PAUSE_HOUR, "Pause for 1 hour");
            item(sub, MF_STRING, BREAK_PAUSE_MORNING, "Pause until tomorrow");
            item(sub, MF_STRING, BREAK_RESUME, "Resume");
            separator(sub);
            item(sub, checked(s.breaks.mode == livae_core::settings::BreakMode::LookAway), BREAK_LOOK_AWAY, "Look-away mode (camera)");
        });
        // Sleep nudge: status, preview/open, or silence for tonight.
        submenu(m, "Sleep nudge", &crate::sleep::status_line(), |sub| {
            separator(sub);
            item(sub, MF_STRING, SLEEP_SHOW, "Show nudge now");
            item(sub, MF_STRING, SLEEP_OFF, "Off for tonight");
        });
        // Night shift: when it starts or ends, on or off, or only not tonight.
        submenu(m, "Night shift", &crate::night::status_line(), |sub| {
            separator(sub);
            item(sub, MF_STRING, NIGHT_TOGGLE, if s.night_shift.enabled { "Turn off" } else { "Turn on" });
            item(sub, if s.night_shift.enabled { MF_STRING } else { MF_GRAYED }, NIGHT_TONIGHT, if crate::night::off_tonight() { "Back on tonight" } else { "Off for tonight" });
        });
        // The equaliser: what it is doing, on or off, and where its profiles live (settings.toml, [sound]).
        submenu(m, "Equaliser", &crate::sound::status(), |sub| {
            if crate::sound::needs_apo() {
                item(sub, MF_STRING, EQ_APO, "Install Equalizer APO on this output\u{2026}");
            }
            separator(sub);
            item(sub, MF_STRING, EQ_TOGGLE, if s.sound.eq { "Turn off" } else { "Turn on" });
            item(sub, checked(s.sound.bypass) | if s.sound.eq { MF_ENABLED } else { MF_GRAYED }, EQ_COMPARE, "Filters off (compare)");
            item(sub, MF_STRING, EQ_EDIT, "Edit profiles\u{2026}");
        });
        item(m, checked(s.journal.evening != EveningFlow::JournalOnly), GAME, "Evening game");
        item(m, checked(crate::clipboard::paused()), PAUSE, "Pause clipboard history");
        separator(m);
        item(m, MF_STRING, SETTINGS, "Settings");
        if livae_core::update::available().is_none() {
            item(m, MF_STRING, UPDATE_CHECK, &format!("Check for updates\t{}", livae_core::update::current().0));
        }
        item(m, MF_STRING, QUIT, "Quit Livae");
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

/// Livae's logo in `ink` at the system's small-icon size; with `dot`, a dot in that colour takes the top-right pane's place.
fn mark(ink: Rgba, dot: Option<[u8; 3]>) -> Option<HICON> {
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
        let rgb = [ink.0, ink.1, ink.2].map(|v| (v * 255.0).round() as u8);
        let mut px = paint::mark(size, rgb, ink.3, false, dot.map_or(Corner::Pane, Corner::Dot)).bgra();
        // Icons take straight alpha: undo the premultiplied colour.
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, GetPixel, SelectObject};

    /// The icon as Windows draws it, on black: the L in the ink, the dot in its own colour, nothing round it.
    #[test]
    fn the_tray_icon_draws_in_its_colours() {
        unsafe {
            let size = GetSystemMetrics(SM_CXSMICON).max(16);
            let icon = mark(Rgba(1.0, 0.5, 0.0, 1.0), Some([0x55, 0xce, 0x75])).unwrap();
            let dc = CreateCompatibleDC(None);
            let sheet = dib(size as u32, &vec![0; (size * size * 4) as usize]).unwrap();
            let was = SelectObject(dc, sheet.into());
            DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL).unwrap();
            let at = |x: f32, y: f32| GetPixel(dc, (x * size as f32) as i32, (y * size as f32) as i32).0.to_le_bytes();
            let near = |got: [u8; 4], want: [u8; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 12);
            // Somewhere down the left column: the gaps between its panes are dark.
            let left: Vec<_> = (30..80).map(|y| at(0.35, y as f32 / 100.0)).collect();
            assert!(left.iter().any(|c| near(*c, [255, 128, 0])), "{left:?}");
            let dot = at(paint::DOT_CENTER.0, paint::DOT_CENTER.1);
            assert!(near(dot, [0x55, 0xce, 0x75]) && near(at(0.97, 0.90), [0, 0, 0]), "{dot:?}");
            SelectObject(dc, was);
            let _ = (DeleteDC(dc), DeleteObject(sheet.into()), DestroyIcon(icon));
        }
    }
}
