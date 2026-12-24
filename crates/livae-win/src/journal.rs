//! The evening popup: one calm screen at a time (Mateus, 07.12.2026), the journal or today's drill, never both, as
//! on the Mac. The journal's face (date, the day's five words, each habit's check and cross, the hairline that fills
//! to the 90-character floor, More, the dismiss text and Save) is laid out once in `livae_core::games::view::note` and
//! drawn here with Direct2D by `crate::games`; drills are the core's `Session` on the same glass, and
//! `livae_core::evening` says what comes first and what follows Save and the drill. It asks at the hour in the
//! settings (checked every 30 s and on wake), snoozes, comes back to the front until the evening is done, and edits
//! today's entry. Entries are written by `livae_core::journal` in Vesper's format, so the Obsidian file stays one
//! journal. While Vesper still runs, Livae never asks on its own; opening it from the tray still works.
//!
//! The note is a native multi-line EDIT (IME, selection, undo) on a black page: GDI controls draw opaque only outside
//! DWM's glass, so this one window gives up the glass frame. Behind the panel, a click-through blur of the monitor
//! (a layered window, so clicks reach the apps under it, as on the Mac).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use livae_core::evening::{self, Role, Step};
use livae_core::games;
use livae_core::games::state::GamesState;
use livae_core::games::view::note::{self as face, Face, Press};
use livae_core::games::view::{self as gview, Action, Key as GameKey, Outcome, Place, Session};
use livae_core::journal::{self as core, DoneCache, Draft, Entry, Mode, NaiveDate, Schedule, Tracker, DAY_LABELS, MIN_CHARS};
use livae_core::settings::{EveningFlow, Habit};
use livae_core::tokens::{self, color::dark};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GdiFlush, GetDC, GetStockObject, GetTextFaceW, InvalidateRect,
    ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLACK_BRUSH, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateRectRgn, SetWindowRgn, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_NOPREFIX,
    DT_WORDBREAK, FW_NORMAL, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{WM_MOUSELEAVE, EM_EMPTYUNDOBUFFER, EM_GETRECT, EM_GETSEL, EM_REPLACESEL, EM_SCROLLCARET, EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::glass::{self, Rgba, Surface};
use crate::{app, config, shell};

const W: f32 = face::W;
/// The black page the note sits on reaches this far past its text.
const PAGE_PAD: f32 = 12.0;
/// Black over the full-screen blur, so the desktop behind stays quiet on an OLED screen.
const BACKDROP_WASH: f32 = 0.3;
/// A due prompt that lost the keyboard comes back after this long (Vesper: 25 s).
const REFRONT_MS: u32 = 25_000;
/// `--journal` and test copies write here, inside the data folder, never in the vault.
const TEST_FILE: &str = "journal-test.md";
const NOTE_ID: usize = 1;
const NAG_TIMER: usize = 1;
const REFRONT_TIMER: usize = 2;
/// While a drill shows: its clock, its fading lines and Pulse's steps, ten times a second; every frame while a
/// card glides to its place (`Session::animating`).
const GAME_TIMER: usize = 3;
const GAME_TICK_MS: u32 = 100;
const GAME_FRAME_MS: u32 = 16;
/// A test copy's finished games, beside its `journal-test.md`: never the real `games-state.json`.
const GAMES_TEST_FILE: &str = "games-state-test.json";
/// The More menu's items.
const MORE_YEAR: u32 = 1;
const MORE_HABITS: u32 = 2;
const MORE_DRILL: u32 = 3;
const MORE_ALL: u32 = 4;

#[derive(Default)]
struct Sched {
    tracker: Tracker,
    /// Set by `show_test`: every read and write goes to this file instead.
    test_file: Option<PathBuf>,
    done: DoneCache,
}

struct Ui {
    panel: Surface,
    note: HWND,
    note_frame: Option<shell::Pixels>,
    note_clipped: bool,
    font: HFONT,
    font_scale: f32,
    /// The click-through blur behind the panel while it shows.
    veil: HWND,
    scale: f32,
    mode: Mode,
    date: NaiveDate,
    /// The rating, the habit answers and the entry they edit, until Save.
    draft: Draft,
    /// The last Save failed: its path and reason.
    error: Option<String>,
    saving: bool,
    showing: bool,
    /// Where the keyboard is on the face; None: the note.
    focus: Option<Action>,
    note_empty: bool,
    /// The window in front before the prompt; it gets the keyboard back when the prompt closes.
    prev: HWND,
    h: f32,
    /// The day's drills, once opened, and why one shows in place of the journal.
    game: Option<Session>,
    role: Option<Role>,
    game_clock: Instant,
    /// The drill's clock runs at the frame pace now.
    game_fast: bool,
    /// What of the face is under the pointer.
    hover: Option<Action>,
    /// WM_MOUSELEAVE is asked for.
    tracking: bool,
    /// Where the journal's panel rests (pixels), and the work area it was centred in: a drill's panel is centred there too.
    origin: POINT,
    work: RECT,
    /// Last painted face scene, cached so `WM_MOUSEMOVE` / `WM_LBUTTONUP` hit-test in O(hits) without rebuilding layout.
    last_scene: gview::Scene,
}

thread_local! {
    static SCHED: RefCell<Sched> = RefCell::new(Sched::default());
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// The EDIT's own window procedure, which ours passes everything else to.
static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);

/// Runs `f` on the prompt. Re-entrant calls (Windows calling back while we hold it) are skipped.
fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.as_mut().map(f)))
}

fn habits() -> Vec<Habit> {
    config::get().journal.habits
}

fn keys(habits: &[Habit]) -> Vec<String> {
    habits.iter().map(|h| h.key.clone()).collect()
}

fn schedule() -> Schedule {
    config::get().journal.schedule()
}

fn flow() -> EveningFlow {
    config::get().journal.evening
}

/// Today's drill, from the pool in the settings.
fn todays_drill(day: NaiveDate) -> Place {
    config::get().journal.drills.today(day)
}

/// Today's drill is over: played to its end, skipped, or played anyway.
fn drill_done(day: NaiveDate) -> bool {
    evening::drill_done(&GamesState::load(&games_store()), day, todays_drill(day))
}

fn colorref(c: [u8; 3]) -> COLORREF {
    COLORREF(c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16)
}

/// The journal file: the test file under `--test` or after `show_test`, else the one in the settings.
pub fn file() -> PathBuf {
    if let Some(p) = SCHED.with(|s| s.borrow().test_file.clone()) {
        return p;
    }
    if config::test_mode() {
        return config::data_dir().join(TEST_FILE);
    }
    livae_core::settings::expand(&config::get().journal.file, &config::home())
}

/// Where finished games are recorded: `games-state.json` in the data folder; a test copy (and anything opened with
/// `--journal`) keeps its own file, as it keeps its own journal.
fn games_store() -> PathBuf {
    let test = config::test_mode() || SCHED.with(|s| s.borrow().test_file.is_some());
    config::data_dir().join(if test { GAMES_TEST_FILE } else { games::state::FILE })
}

/// Whether `day` has a journal entry; the file is read again only when it changed.
fn done_on(day: NaiveDate) -> bool {
    let path = file();
    SCHED.with(|s| s.borrow_mut().done.get(&path, day))
}

/// The evening of `day` is over: the journal is saved, or with the drill alone, the drill is over.
fn evening_done(day: NaiveDate) -> bool {
    if flow().asks_journal() { done_on(day) } else { drill_done(day) }
}

/// Vesper still running: it owns the evening prompt until the owner retires it.
fn vesper_running() -> bool {
    shell::running("Vesper.exe")
}

/// The journal (or a drill in its place) is on screen.
pub fn showing() -> bool {
    with(|u| u.showing).unwrap_or(false)
}

/// The note's font: the panel's sans at the face's note size, in the monitor's pixels.
fn note_font(scale: f32) -> HFONT {
    let make = |face: &str| unsafe {
        let face = HSTRING::from(face);
        CreateFontW(
            -((face::NOTE_SIZE * scale).round() as i32),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH.0 as u32,
            &face,
        )
    };
    // Livae Sans (added to this process only, from the exe), else Windows 11's Segoe UI Variable, else Segoe UI.
    static ADDED: std::sync::Once = std::sync::Once::new();
    ADDED.call_once(|| unsafe {
        let regular = crate::glass::LIVAE_SANS[0];
        let count = 0u32;
        let _ = AddFontMemResourceEx(regular.as_ptr() as *const std::ffi::c_void, regular.len() as u32, None, &count);
    });
    for face in ["Livae Sans", "Segoe UI Variable Text"] {
        let font = make(face);
        unsafe {
            let dc = GetDC(None);
            let old = SelectObject(dc, HGDIOBJ(font.0));
            let mut name = [0u16; 64];
            let n = GetTextFaceW(dc, Some(&mut name)).max(0) as usize;
            SelectObject(dc, old);
            ReleaseDC(None, dc);
            if String::from_utf16_lossy(&name[..n.min(64)]).trim_end_matches('\0') == face {
                return font;
            }
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    make("Segoe UI")
}

/// The black page and the note's text field; Tab, Esc, Ctrl+Enter, Ctrl+A and Ctrl+Backspace are the prompt's.
extern "system" fn note_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let original = EDIT_PROC.load(Ordering::SeqCst);
    let pass = || unsafe { CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(original), hwnd, msg, wparam, lparam) };
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) < 0 };
    match msg {
        WM_KEYDOWN => {
            let ctrl = down(VK_CONTROL) && !down(VK_MENU);
            match VIRTUAL_KEY(wparam.0 as u16) {
                VK_TAB => tab(down(VK_SHIFT)),
                VK_ESCAPE => escape(),
                VK_RETURN if ctrl => save(),
                VK_BACK if ctrl => delete_word_before(hwnd),
                k if ctrl && k.0 == b'A' as u16 => unsafe {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                },
                _ => return pass(),
            }
            LRESULT(0)
        }
        // The characters those keys type (Tab, Esc, Ctrl+Enter, Ctrl+A, Ctrl+Backspace) are not text.
        WM_CHAR if matches!(wparam.0, 0x09 | 0x1B | 0x0A | 0x01 | 0x7F) => LRESULT(0),
        WM_SETFOCUS => {
            with(|u| {
                u.focus = None;
                u.paint();
            });
            pass()
        }
        WM_PAINT => {
            let r = pass();
            unsafe {
                if GetWindowTextLengthW(hwnd) == 0 {
                    let dc = GetDC(Some(hwnd));
                    draw_placeholder(hwnd, dc);
                    ReleaseDC(Some(hwnd), dc);
                }
            }
            r
        }
        WM_PRINTCLIENT => {
            let result = pass();
            unsafe {
                if GetWindowTextLengthW(hwnd) == 0 {
                    draw_placeholder(hwnd, HDC(wparam.0 as _));
                }
            }
            result
        }
        _ => pass(),
    }
}

/// "What did today teach you?" where the empty note's text starts.
unsafe fn draw_placeholder(hwnd: HWND, dc: HDC) {
    unsafe {
        let font = SendMessageW(hwnd, WM_GETFONT, None, None);
        let old = SelectObject(dc, HGDIOBJ(font.0 as *mut _));
        SetTextColor(dc, colorref(tokens::color::dark::TEXT_TERTIARY));
        SetBkMode(dc, TRANSPARENT);
        let mut r = RECT::default();
        SendMessageW(hwnd, EM_GETRECT, None, Some(LPARAM(&mut r as *mut RECT as isize)));
        let mut text: Vec<u16> = face::PLACEHOLDER.encode_utf16().collect();
        let _ = HideCaret(Some(hwnd));
        DrawTextW(dc, &mut text, &mut r, DT_NOPREFIX | DT_WORDBREAK);
        let _ = ShowCaret(Some(hwnd));
        SelectObject(dc, old);
    }
}

/// Ctrl+Backspace: the selection, or the word before the caret (and the spaces after it).
fn delete_word_before(note: HWND) {
    unsafe {
        let (mut start, mut end) = (0u32, 0u32);
        SendMessageW(note, EM_GETSEL, Some(WPARAM(&mut start as *mut u32 as usize)), Some(LPARAM(&mut end as *mut u32 as isize)));
        if start == end {
            let text = edit_text(note);
            let space = |c: u16| matches!(c, 0x20 | 0x09 | 0x0D | 0x0A);
            let mut i = (end as usize).min(text.len());
            while i > 0 && space(text[i - 1]) {
                i -= 1;
            }
            while i > 0 && !space(text[i - 1]) {
                i -= 1;
            }
            SendMessageW(note, EM_SETSEL, Some(WPARAM(i)), Some(LPARAM(end as isize)));
        }
        let empty = [0u16];
        SendMessageW(note, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(empty.as_ptr() as isize)));
    }
}

/// The EDIT's text as UTF-16, line breaks as "\r\n".
fn edit_text(note: HWND) -> Vec<u16> {
    unsafe {
        let n = GetWindowTextLengthW(note).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(note, &mut buf).max(0) as usize;
        buf.truncate(got);
        buf
    }
}

/// The click-through blur behind the prompt: `px`, the monitor's blurred copy under a black wash (`veil`), as a
/// layered window.
fn show_veil(r: RECT, px: &[u8]) -> HWND {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let Ok(hwnd) = CreateWindowExW(ex, w!("LivaePanel"), w!("Livae"), WS_POPUP, r.left, r.top, w, h, None, None, Some(instance.into()), None) else {
            return HWND::default();
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, glass::JOURNAL_VEIL);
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

/// WM_PRINTCLIENT keeps the native note's scroll, selection and font in the moving frame.
fn note_frame(note: HWND) -> Option<shell::Pixels> {
    unsafe {
        let mut r = RECT::default();
        GetClientRect(note, &mut r).ok()?;
        let (w, h) = (r.right.max(1), r.bottom.max(1));
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut result = None;
        if let Ok(dib) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                let len = w as usize * h as usize * 4;
                std::ptr::write_bytes(bits, 0, len);
                let old = SelectObject(dc, dib.into());
                SendMessageW(note, WM_PRINTCLIENT, Some(WPARAM(dc.0 as usize)), Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)));
                let _ = GdiFlush();
                let mut data = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
                for pixel in data.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                SelectObject(dc, old);
                result = Some(shell::Pixels { w: w as u32, h: h as u32, data });
            }
            let _ = DeleteObject(dib.into());
        }
        let _ = DeleteDC(dc);
        result
    }
}

fn build() -> Ui {
    let mut panel = Surface::new(glass::JOURNAL, None, true);
    panel.host_controls();
    // The Mac's frosted glass with 30 pt corners.
    panel.look = Some(crate::liquid::Look::new(30.0, crate::liquid::Tint::Frosted));
    let note = unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
        let note = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(), style, 0, 0, 10, 10, Some(panel.hwnd), Some(HMENU(NOTE_ID as _)), Some(instance.into()), None)
            .unwrap_or_default();
        let original = SetWindowLongPtrW(note, GWLP_WNDPROC, note_proc as *const () as isize);
        EDIT_PROC.store(original, Ordering::SeqCst);
        SendMessageW(note, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
        SendMessageW(note, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
        note
    };
    Ui {
        panel,
        note,
        note_frame: None,
        note_clipped: false,
        font: HFONT::default(),
        font_scale: 0.0,
        veil: HWND::default(),
        scale: 1.0,
        mode: Mode::Early,
        date: core::day(core::now()),
        draft: Draft::default(),
        error: None,
        saving: false,
        showing: false,
        focus: None,
        note_empty: true,
        prev: HWND::default(),
        h: 400.0,
        game: None,
        role: None,
        game_clock: Instant::now(),
        game_fast: false,
        hover: None,
        tracking: false,
        origin: POINT::default(),
        work: RECT::default(),
        last_scene: gview::Scene::default(),
    }
}

impl Ui {
    fn freeze_note(&mut self) {
        self.note_frame = note_frame(self.note);
        if !self.note_clipped {
            unsafe {
                let region = CreateRectRgn(0, 0, 0, 0);
                if SetWindowRgn(self.note, Some(region), false) == 0 {
                    let _ = DeleteObject(region.into());
                }
            }
            self.note_clipped = true;
        }
        self.panel.animate_controls();
    }

    fn finish_motion(&mut self) {
        if !self.veil.is_invalid() {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (self.panel.frame().opacity * 255.0).round() as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
            unsafe {
                let _ = UpdateLayeredWindow(self.veil, None, None, None, None, None, COLORREF(0), Some(&blend), ULW_ALPHA);
            }
        }
        if !self.panel.moving() && self.note_clipped {
            self.panel.host_controls();
            unsafe {
                SetWindowRgn(self.note, None, false);
                let _ = InvalidateRect(Some(self.note), None, false);
            }
            self.note_clipped = false;
            self.note_frame = None;
            if self.showing {
                self.paint();
            } else {
                unsafe {
                    if !self.veil.is_invalid() {
                        let _ = DestroyWindow(self.veil);
                        self.veil = HWND::default();
                    }
                }
            }
        }
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.scale).round() as i32
    }

    fn note_text(&self) -> String {
        String::from_utf16_lossy(&edit_text(self.note)).replace("\r\n", "\n")
    }

    fn entry(&self) -> Entry {
        self.draft.entry(self.note_text())
    }

    fn set_note(&mut self, text: &str) {
        unsafe {
            let _ = SetWindowTextW(self.note, &HSTRING::from(text.replace('\n', "\r\n")));
            SendMessageW(self.note, EM_EMPTYUNDOBUFFER, None, None);
            let _ = InvalidateRect(Some(self.note), None, true);
        }
        self.note_empty = text.is_empty();
    }

    /// Fill the journal for `mode`: today's entry once it is written, the kept draft after a snooze, else empty.
    fn prepare(&mut self, mode: Mode) {
        let today = core::day(core::now());
        self.mode = mode;
        self.date = today;
        self.saving = false;
        self.error = None;
        self.focus = None;
        self.hover = None;
        // A prompt opens on its first step; a drill half played today goes on when it is opened again.
        if self.role.is_some() {
            self.leave_game();
        }
        if self.game.as_ref().is_some_and(|g| g.date() != today) {
            self.game = None;
        }
        let keys = keys(&habits());
        let saved = done_on(today).then(|| core::parse(&file(), today).ok().flatten().unwrap_or_default());
        if let Some(note) = self.draft.prepare(saved, today, &keys) {
            self.set_note(&note);
        }
    }

    fn dismiss_title(&self) -> String {
        self.mode.dismiss_label(config::get().journal.snooze_min)
    }

    fn panel_focused(&self) -> bool {
        unsafe { GetFocus() == self.panel.hwnd }
    }

    /// The face as it stands.
    fn face(&self) -> face::Laid {
        Face {
            saving: self.saving,
            error: self.error.is_some(),
            dismiss: self.dismiss_title(),
            hover: self.hover,
            focus: self.focus.filter(|_| self.panel_focused()),
            ..Face::of(&self.draft, &habits(), self.note_text(), self.date)
        }
        .lay()
    }

    /// Size the panel and the note for the face, then draw.
    fn place(&mut self) {
        let laid = self.face();
        self.h = laid.scene.h;
        if self.panel.visible() {
            // The journal keeps its top left and grows downwards; a drill's panel is centred where the journal's was.
            let (x, y, w, h) = self.frame();
            let mut now = RECT::default();
            unsafe {
                let _ = GetWindowRect(self.panel.hwnd, &mut now);
                if (now.left, now.top, now.right - now.left, now.bottom - now.top) != (x, y, w, h) {
                    self.panel.rest = Some(POINT { x, y });
                    let _ = SetWindowPos(self.panel.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
        }
        let (nx, ny, nw, nh) = laid.note;
        unsafe {
            let _ = MoveWindow(self.note, self.px(nx), self.px(ny), self.px(nw), self.px(nh), true);
        }
        if self.note_clipped {
            self.freeze_note();
        }
        self.paint();
    }

    /// A drill in place of the journal: its scene from the core, drawn over the same glass.
    fn paint_game(&mut self) {
        let Some(scene) = self.game.as_ref().map(Session::scene) else { return };
        let dark_glass = config::get().glass.max(0.85) as f32;
        let zoom = self.zoom();
        self.panel.draw(self.scale, |c| {
            c.glass(dark_glass);
            crate::games::draw(c, &scene, 0.0, 0.0, zoom);
        });
        self.finish_motion();
    }

    fn paint(&mut self) {
        if self.role.is_some() {
            return self.paint_game();
        }
        let laid = self.face();
        let dark_glass = config::get().glass.max(0.85) as f32;
        let note_frame = self.note_frame.as_ref();
        let (nx, ny, nw, nh) = laid.note;
        self.panel.draw(self.scale, |c| {
            c.glass(dark_glass);
            // The note's black page, no edge (the EDIT draws the text on it; GDI draws opaque).
            c.round(nx - PAGE_PAD, ny - PAGE_PAD, nw + 2.0 * PAGE_PAD, nh + 2.0 * PAGE_PAD - 4.0, tokens::radius::CONTROL as f32, Rgba(0.0, 0.0, 0.0, 1.0));
            if let Some(frame) = note_frame {
                c.control(frame, nx, ny, nw, nh);
            }
            crate::games::draw(c, &laid.scene, 0.0, 0.0, 1.0);
        });
        self.last_scene = laid.scene;
        self.finish_motion();
    }

    /// The placeholder and the face; on every keystroke in the note.
    fn note_changed(&mut self) {
        if self.note_clipped {
            self.freeze_note();
        }
        let empty = unsafe { GetWindowTextLengthW(self.note) } == 0;
        if empty != self.note_empty {
            self.note_empty = empty;
            unsafe {
                let _ = InvalidateRect(Some(self.note), None, true);
            }
        }
        self.paint();
    }

    /// A press on the face. Returns what to run once the prompt is let go.
    fn press(&mut self, a: Action) -> Option<fn()> {
        match a {
            Action::Note(Press::More) => return Some(more_menu),
            Action::Note(Press::Save) => return Some(save),
            Action::Dismiss => return Some(escape),
            // The day and the habits.
            Action::Note(p) if p.apply(&mut self.draft, &habits()) => self.place(),
            _ => {}
        }
        None
    }

    fn set_focus(&mut self, f: Option<Action>) {
        self.focus = f;
        unsafe {
            let _ = SetFocus(Some(if f.is_none() { self.note } else { self.panel.hwnd }));
        }
        self.paint();
    }

    /// Tab: the day, each habit, the note, More, the dismiss text, Save.
    fn tab(&mut self, back: bool) {
        let at = if self.panel_focused() { self.focus } else { None };
        self.set_focus(face::tab(at, self.draft.day, habits().len(), back));
    }

    /// A drill's panel is shown smaller on a screen too low for it (never larger, never under half).
    fn zoom(&self) -> f32 {
        let Some(g) = self.game.as_ref().filter(|_| self.role.is_some()) else { return 1.0 };
        self.zoom_for(g.size().1)
    }

    /// `zoom` for a drill panel `h` DIPs high.
    fn zoom_for(&self, h: f32) -> f32 {
        let room = (self.work.bottom - self.work.top) as f32 / self.scale - 16.0;
        (room / h).clamp(0.5, 1.0)
    }

    /// Where the panel belongs, in pixels (x, y, width, height): the journal where it opened, as high as its face; a
    /// drill centred on the journal's middle and in the work area.
    fn frame(&self) -> (i32, i32, i32, i32) {
        let note = (self.origin.x, self.origin.y, self.px(W), self.px(self.h));
        let Some(g) = self.game.as_ref().filter(|_| self.role.is_some()) else { return note };
        self.game_frame(g.size())
    }

    /// Where the panel of a drill `size` DIPs large belongs, in pixels.
    fn game_frame(&self, size: (f32, f32)) -> (i32, i32, i32, i32) {
        let z = self.zoom_for(size.1);
        let (w, h) = (self.px(size.0 * z), self.px(size.1 * z));
        let x = self.origin.x + (self.px(W) - w) / 2;
        let y = if config::offscreen() { self.origin.y } else { self.work.top + ((self.work.bottom - self.work.top - h) / 2).max(0) };
        (x, y, w, h)
    }

    /// Every pixel the panel may cover while this opening lasts: the journal (`note`, as it opens) and the tallest
    /// drill's panel, which stands higher than the journal and so reaches past it above and below (every other drill
    /// lies inside that one). The glass's copy of the screen is taken around all of it.
    fn reach(&self, note: RECT) -> RECT {
        let (x, y, w, h) = self.game_frame(gview::LARGEST);
        RECT { left: note.left.min(x), top: note.top.min(y), right: note.right.max(x + w), bottom: note.bottom.max(y + h) }
    }

    /// Show `place` in place of the journal. The note's text, rating and answers stay as they are, behind it; a drill
    /// of today that was left unfinished goes on where it stopped.
    fn open_game(&mut self, place: Place, role: Role) {
        let today = self.date;
        match &mut self.game {
            Some(g) if g.date() == today => g.open(place),
            game => *game = Some(Session::new(place, today, Some(games_store()))),
        }
        let exits = role.exits(flow(), self.dismiss_title());
        if let Some(g) = &mut self.game {
            g.set_exits(exits);
        }
        self.role = Some(role);
        self.focus = None;
        self.hover = None;
        self.game_clock = Instant::now();
        self.game_fast = false;
        unsafe {
            let _ = ShowWindow(self.note, SW_HIDE);
            if !config::offscreen() {
                let _ = SetFocus(Some(self.panel.hwnd));
            }
            SetTimer(Some(self.panel.hwnd), GAME_TIMER, GAME_TICK_MS, None);
        }
        self.place();
    }

    /// The drill's clock stops; the journal's controls are back.
    fn leave_game(&mut self) {
        if let Some(g) = &mut self.game {
            g.pause();
        }
        self.role = None;
        self.focus = None;
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), GAME_TIMER);
            let _ = ShowWindow(self.note, SW_SHOWNA);
        }
    }

    /// Back to the journal, exactly as it was left.
    fn close_game(&mut self) {
        self.leave_game();
        self.place();
        if !config::offscreen() {
            unsafe {
                let _ = SetFocus(Some(self.note));
            }
        }
    }

    /// Keys while the face has the keyboard. Returns what to run once the prompt is let go.
    fn key(&mut self, vk: VIRTUAL_KEY) -> Option<fn()> {
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match vk {
            VK_ESCAPE => return Some(escape),
            VK_TAB => self.tab(shift),
            VK_RETURN | VK_SPACE => match self.focus {
                Some(a) => return self.press(a),
                None if vk == VK_RETURN => return Some(save),
                None => {}
            },
            VK_LEFT | VK_RIGHT => {
                if let Some(a) = face::arrow(self.focus, if vk == VK_LEFT { -1 } else { 1 }) {
                    if matches!(a, Action::Note(Press::Day(_))) {
                        self.focus = Some(a);
                    }
                    return self.press(a);
                }
            }
            _ => {}
        }
        None
    }

    /// Show the panel (and the blur behind it) on the monitor with the pointer, the keyboard in the note.
    fn present(&mut self) {
        let offscreen = config::offscreen();
        if self.panel.visible() {
            self.showing = true;
            self.panel.enter(crate::motion::Family::Bloom);
            // Reopened while it was still fading out: on the note, whatever showed before.
            if self.role.is_some() {
                self.leave_game();
            }
            self.place();
            if !offscreen {
                glass::bring_to_front(self.panel.hwnd);
                unsafe { let _ = SetFocus(Some(self.note)); }
            }
            if self.mode == Mode::Due {
                let every = schedule().nag.num_milliseconds().clamp(60_000, u32::MAX as i64) as u32;
                unsafe { SetTimer(Some(self.panel.hwnd), NAG_TIMER, every, None); }
            }
            return;
        }
        let m = glass::monitor_at(glass::cursor());
        self.scale = m.scale;
        if self.font_scale != m.scale {
            let old = std::mem::replace(&mut self.font, note_font(m.scale));
            self.font_scale = m.scale;
            unsafe {
                SendMessageW(self.note, WM_SETFONT, Some(WPARAM(self.font.0 as usize)), Some(LPARAM(1)));
                if !old.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(old.0));
                }
            }
        }
        self.h = self.face().scene.h;
        let (w, h) = (self.px(W), self.px(self.h));
        let (x, y) = if offscreen {
            glass::offscreen_origin()
        } else {
            (m.work.left + (m.work.right - m.work.left - w) / 2, m.work.top + ((m.work.bottom - m.work.top - h) / 2).max(0))
        };
        self.origin = POINT { x, y };
        self.work = if offscreen { RECT { left: x, top: y, right: x + w, bottom: y + self.px(900.0) } } else { m.work };
        let fg = unsafe { GetForegroundWindow() };
        self.prev = if fg.is_invalid() || app::is_ours(fg) { HWND::default() } else { fg };
        // Blur the monitor before anything of ours is on it; the panel shows its part of the same copy. A check
        // copy has no monitor under it: there the copy is what the note and any game cover, with the glass's margin.
        let panel = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let reach = self.reach(panel);
        let (bx, by, bw, bh) = if offscreen {
            let r = glass::with_liquid_margin(reach, m.scale);
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            (m.full.left, m.full.top, m.full.right - m.full.left, m.full.bottom - m.full.top)
        };
        let t = std::time::Instant::now();
        let backdrop = glass::screen_copy(bx, by, bw, bh).map(|p| glass::blurred_keeping(&p, bx, by, m.scale, glass::DIM, panel));
        glass::perf("journal_backdrop", t);
        let liquid = glass::liquid_wanted();
        let veil = backdrop.as_ref().filter(|_| !offscreen || liquid).map(|b| b.full_size(bw as usize, bh as usize, BACKDROP_WASH));
        if !offscreen && let Some(px) = &veil {
            self.veil = show_veil(m.full, px);
        }
        // Liquid Glass: the panel refracts the dimmed blur it sits on, as the Mac's glass does.
        self.panel.backdrop = match veil.filter(|_| liquid) {
            Some(px) => glass::liquid_over(&shell::Pixels { w: bw as u32, h: bh as u32, data: px }, bx, by, reach, m.scale),
            None => backdrop,
        };
        self.panel.rest = Some(POINT { x, y });
        self.place();
        unsafe {
            let end = GetWindowTextLengthW(self.note).max(0) as usize;
            SendMessageW(self.note, EM_SETSEL, Some(WPARAM(end)), Some(LPARAM(end as isize)));
            SendMessageW(self.note, EM_SCROLLCARET, None, None);
        }
        self.freeze_note();
        self.panel.enter(crate::motion::Family::Bloom);
        unsafe {
            let flags = SWP_SHOWWINDOW | if offscreen { SWP_NOACTIVATE } else { SET_WINDOW_POS_FLAGS(0) };
            let _ = SetWindowPos(self.panel.hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
        }
        self.showing = true;
        self.place();
        unsafe {
            // An offscreen check copy never takes the keyboard.
            if !offscreen {
                glass::bring_to_front(self.panel.hwnd);
                let _ = SetFocus(Some(self.note));
            }
            if self.mode == Mode::Due {
                let every = schedule().nag.num_milliseconds().clamp(60_000, u32::MAX as i64) as u32;
                let _ = SetTimer(Some(self.panel.hwnd), NAG_TIMER, every, None);
            }
        }
        self.focus = None;
        self.paint();
    }

    /// While the evening is due, the prompt comes back to the front every few minutes.
    fn nag_while_due(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), NAG_TIMER);
            if self.mode == Mode::Due {
                let every = schedule().nag.num_milliseconds().clamp(60_000, u32::MAX as i64) as u32;
                SetTimer(Some(self.panel.hwnd), NAG_TIMER, every, None);
            }
        }
    }

    fn dismiss(&mut self) {
        if !self.showing {
            return;
        }
        if !self.note_clipped {
            self.freeze_note();
        }
        self.showing = false;
        // A drill on screen stops its clock and fades out as it is.
        if let Some(g) = &mut self.game {
            g.pause();
        }
        unsafe {
            let _ = KillTimer(Some(self.panel.hwnd), GAME_TIMER);
            let _ = KillTimer(Some(self.panel.hwnd), NAG_TIMER);
            let _ = KillTimer(Some(self.panel.hwnd), REFRONT_TIMER);
            if GetForegroundWindow() == self.panel.hwnd && IsWindow(Some(self.prev)).as_bool() {
                let _ = SetForegroundWindow(self.prev);
            }
        }
        self.panel.exit();
        self.paint();
    }

    /// The pointer's place in a game's own points (the panel's DIPs, less the zoom of a small screen).
    fn game_point(&self, lparam: LPARAM) -> (f32, f32) {
        let k = self.scale * self.zoom();
        ((lparam.0 & 0xFFFF) as i16 as f32 / k, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / k)
    }

    /// Hand an input to the drill and do what comes of it.
    fn game_input(&mut self, f: impl FnOnce(&mut Session) -> Outcome) {
        let Some(outcome) = self.game.as_mut().map(f) else { return };
        match outcome {
            Outcome::None => {}
            Outcome::Redraw => self.paint(),
            // Another page, perhaps of another height.
            Outcome::Resize => self.place(),
            Outcome::Back | Outcome::Dismiss if self.role == Some(Role::Flow) => app::on_main(drill_over),
            Outcome::Back => self.close_game(),
            Outcome::Dismiss => app::on_main(escape),
        }
        self.pace_game();
    }

    /// Set the game's clock to what the game needs now: the frame pace while a card glides, else ten a second.
    fn pace_game(&mut self) {
        if !(self.showing && self.role.is_some()) {
            return;
        }
        let fast = self.game.as_ref().is_some_and(Session::animating);
        if fast != self.game_fast {
            self.game_fast = fast;
            unsafe {
                SetTimer(Some(self.panel.hwnd), GAME_TIMER, if fast { GAME_FRAME_MS } else { GAME_TICK_MS }, None);
            }
        }
    }

    /// Ask for WM_MOUSELEAVE once, so a hover never stays lit after the pointer has gone.
    fn track_leave(&mut self) {
        if !self.tracking {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.panel.hwnd, dwHoverTime: 0 };
            self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
        }
    }

    /// Messages while a game shows. None: the note's own handling applies (painting, focus, the nag timers).
    fn handle_game(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_LBUTTONDOWN => {
                let (x, y) = self.game_point(lparam);
                unsafe {
                    SetCapture(self.panel.hwnd);
                }
                self.game_input(|g| g.pointer_down(x, y));
            }
            WM_MOUSEMOVE => {
                self.track_leave();
                let (x, y) = self.game_point(lparam);
                self.game_input(|g| g.pointer_move(x, y));
            }
            WM_LBUTTONUP => {
                let (x, y) = self.game_point(lparam);
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.game_input(|g| g.pointer_up(x, y));
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.game_input(Session::pointer_leave);
            }
            WM_KEYDOWN => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                let key = match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_RETURN => Some(GameKey::Enter),
                    VK_BACK => Some(GameKey::Backspace),
                    VK_ESCAPE => Some(GameKey::Escape),
                    VK_SPACE => Some(GameKey::Space),
                    VK_LEFT => Some(GameKey::Left),
                    VK_RIGHT => Some(GameKey::Right),
                    VK_UP => Some(GameKey::Up),
                    VK_DOWN => Some(GameKey::Down),
                    _ => None,
                };
                if let Some(key) = key {
                    self.game_input(|g| g.key(key, shift));
                }
            }
            // Letters, figures and signs; the keys above already came as WM_KEYDOWN.
            WM_CHAR => {
                if let Some(c) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control() && *c != ' ') {
                    self.game_input(|g| g.key(GameKey::Char(c), false));
                }
            }
            WM_TIMER if wparam.0 == GAME_TIMER => {
                let ms = self.game_clock.elapsed().as_millis().min(1000) as u32;
                self.game_clock = Instant::now();
                if self.showing && self.game.as_mut().is_some_and(|g| g.tick(ms)) {
                    self.paint();
                }
                self.pace_game();
            }
            WM_RBUTTONUP => {}
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if self.role.is_some() && let Some(done) = self.handle_game(msg, wparam, lparam) {
            return Some(done);
        }
        let point = |l: LPARAM, scale: f32| ((l.0 & 0xFFFF) as i16 as f32 / scale, ((l.0 >> 16) & 0xFFFF) as i16 as f32 / scale);
        match msg {
            WM_PAINT => {
                self.paint();
                Some(LRESULT(0))
            }
            // Over the face: what is under the pointer lights up.
            WM_MOUSEMOVE => {
                self.track_leave();
                let (x, y) = point(lparam, self.scale);
                let over = self.last_scene.action_at(x, y);
                if over != self.hover {
                    self.hover = over;
                    self.paint();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    self.paint();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == GAME_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(self.panel.hwnd), GAME_TIMER);
                }
                Some(LRESULT(0))
            }
            WM_COMMAND if (wparam.0 >> 16) as u32 == EN_CHANGE => {
                self.note_changed();
                Some(LRESULT(0))
            }
            WM_SETFOCUS => {
                // Activated with the note as the last focus: give it back (never while a drill hides it).
                if self.focus.is_none() && self.role.is_none() {
                    let note = self.note.0 as isize;
                    app::on_main(move || unsafe {
                        let _ = SetFocus(Some(HWND(note as _)));
                    });
                }
                self.paint();
                None
            }
            WM_KILLFOCUS => {
                self.paint();
                None
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
                unsafe {
                    if active {
                        let _ = KillTimer(Some(self.panel.hwnd), REFRONT_TIMER);
                    } else if self.showing && self.mode == Mode::Due {
                        let _ = SetTimer(Some(self.panel.hwnd), REFRONT_TIMER, REFRONT_MS, None);
                    }
                }
                None
            }
            WM_KEYDOWN => {
                if let Some(run) = self.key(VIRTUAL_KEY(wparam.0 as u16)) {
                    app::on_main(run);
                }
                Some(LRESULT(0))
            }
            WM_CHAR => Some(LRESULT(0)),
            WM_LBUTTONUP => {
                let (x, y) = point(lparam, self.scale);
                if let Some(run) = self.last_scene.action_at(x, y).and_then(|a| self.press(a)) {
                    app::on_main(run);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == NAG_TIMER => {
                app::on_main(bring_front);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == REFRONT_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(self.panel.hwnd), REFRONT_TIMER);
                }
                if unsafe { GetForegroundWindow() } != self.panel.hwnd {
                    app::on_main(bring_front);
                }
                Some(LRESULT(0))
            }
            // Alt+F4 means what Esc means.
            WM_CLOSE => {
                app::on_main(escape);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

/// More: Year view, Edit habits (the settings file) and the drills, standing on the button (so it is there for the
/// keyboard too, wherever the pointer is).
fn more_menu() {
    let found = with(|u| {
        let hit = u.face().scene.hit_of(Action::Note(Press::More)).filter(|_| u.showing)?;
        let mut at = POINT { x: u.px(hit.x), y: u.px(hit.y - 4.0) };
        let _ = unsafe { ClientToScreen(u.panel.hwnd, &mut at) };
        Some((u.panel.hwnd, todays_drill(u.date), at))
    });
    let Some((panel, drill, pt)) = found.flatten() else { return };
    let cmd = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, MORE_YEAR as usize, w!("Year view"));
        let _ = AppendMenuW(m, MF_STRING, MORE_HABITS as usize, w!("Edit habits\u{2026}"));
        let _ = AppendMenuW(m, MF_STRING, MORE_DRILL as usize, &HSTRING::from(format!("Today's drill: {}", evening::title(drill))));
        let _ = AppendMenuW(m, MF_STRING, MORE_ALL as usize, w!("All drills"));
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_LEFTBUTTON | TPM_NONOTIFY | TPM_BOTTOMALIGN, pt.x, pt.y, None, panel, None);
        let _ = DestroyMenu(m);
        cmd.0 as u32
    };
    match cmd {
        // Year view and Edit habits put the prompt away first (as its dismiss button does).
        MORE_YEAR => {
            escape();
            crate::year::show();
        }
        MORE_HABITS => {
            escape();
            app::open_settings();
        }
        MORE_DRILL => {
            with(|u| u.open_game(todays_drill(u.date), Role::Browse));
        }
        MORE_ALL => {
            with(|u| u.open_game(Place::Drills, Role::Browse));
        }
        _ => {}
    }
}

/// Window messages for the prompt, its note and the blur behind it.
pub fn message(_hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    // The note asks for its colours while it paints, which can happen in the middle of our own calls.
    if msg == WM_CTLCOLOREDIT {
        let dc = HDC(wparam.0 as _);
        unsafe {
            SetTextColor(dc, colorref(dark::TEXT));
            SetBkColor(dc, COLORREF(0));
            return Some(LRESULT(GetStockObject(BLACK_BRUSH).0 as isize));
        }
    }
    with(|u| u.handle(msg, wparam, lparam)).flatten()
}

fn tab(back: bool) {
    with(|u| u.tab(back));
}

/// Dynamic deadline in ms until the journal next needs checking, or `None` when disabled (0 wakeups/hr).
pub fn next_check_ms() -> Option<u32> {
    if config::test_mode() && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return None;
    }
    if !config::get().journal.enabled {
        return None;
    }
    let (s, now) = (schedule(), core::now());
    let done = evening_done(core::day(now));
    let secs = SCHED.with(|x| x.borrow().tracker.next_check_secs(&s, now, done));
    Some((secs * 1000.0).round().clamp(1000.0, 3_600_000.0) as u32)
}

/// On deadline and on wake: open the prompt when it is due.
pub fn check() {
    // A `--test` copy asks on its own only after `show_test`, and then only into the test file.
    if config::test_mode() && SCHED.with(|s| s.borrow().test_file.is_none()) {
        return;
    }
    if !config::get().journal.enabled || showing() {
        return;
    }
    let (s, now) = (schedule(), core::now());
    if !SCHED.with(|x| x.borrow().tracker.due(&s, now, false)) {
        return;
    }
    if (!config::offscreen() && vesper_running()) || evening_done(core::day(now)) {
        return;
    }
    // Never over a break or active sleep nudge: the check after it asks.
    if crate::breaks::on_screen() || crate::sleep::showing() {
        return;
    }
    open(Mode::Due);
}

fn open(mode: Mode) {
    // Busy (a broadcast arrived in the middle of our own work): the next check asks again.
    crate::sleep::hide_for_other();
    let Ok(state) = UI.with(|u| u.try_borrow().map(|u| u.as_ref().map(|u| u.showing))) else { return };
    match state {
        Some(true) => return bring_front(),
        Some(false) => {}
        None => {
            let built = build();
            UI.with(|u| {
                if let Ok(mut slot) = u.try_borrow_mut() {
                    *slot = Some(built);
                }
            });
        }
    }
    let day = core::day(core::now());
    let first = flow().first(todays_drill(day), drill_done(day));
    with(|u| {
        if !u.showing {
            u.prepare(mode);
        }
        u.present();
        if let Step::Drill(place) = first {
            u.open_game(place, Role::Flow);
        }
    });
}

fn bring_front() {
    if crate::breaks::on_screen() || crate::sleep::showing() {
        return;
    }
    let Some((panel, veil, note, focus)) = with(|u| u.showing.then_some((u.panel.hwnd, u.veil, u.note, u.focus.is_none() && u.role.is_none()))).flatten() else { return };
    unsafe {
        if !veil.is_invalid() {
            let _ = SetWindowPos(veil, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        let _ = SetWindowPos(panel, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        if !config::offscreen() {
            glass::bring_to_front(panel);
            if focus {
                let _ = SetFocus(Some(note));
            }
        }
    }
}

/// Esc and the dismiss text: snooze when due, close until the hour when early, cancel an edit. On a drill that is
/// a step of the evening, it skips the drill.
fn escape() {
    let Some((mode, role)) = with(|u| (u.showing && !u.saving).then_some((u.mode, u.role))).flatten() else { return };
    if role == Some(Role::Flow) {
        return drill_over();
    }
    let (s, now) = (schedule(), core::now());
    SCHED.with(|x| {
        let mut x = x.borrow_mut();
        match mode {
            Mode::Due => x.tracker.snooze(&s, now),
            Mode::Early => x.tracker.close(&s, now),
            Mode::Edit => {}
        }
    });
    with(|u| u.dismiss());
    app::reschedule_journal();
    app::reschedule_breaks();
}

/// The evening's drill was played to its end or skipped: kept, so it is not dealt again today; then the journal
/// when it follows, else the popup closes.
fn drill_over() {
    let Some((day, played)) = with(|u| (u.date, u.game.as_ref().is_some_and(Session::finished))) else { return };
    if let Err(e) = games::state::record_evening(&games_store(), day, played) {
        eprintln!("livae: drill not recorded: {e}");
    }
    match flow().after_drill() {
        Some(Step::Journal) => {
            with(|u| u.close_game());
        }
        _ => {
            if !flow().asks_journal() {
                SCHED.with(|s| s.borrow_mut().tracker.saved());
            }
            with(|u| u.dismiss());
        }
    }
}

/// Save on a background thread; on failure the form stays as typed and the day stays pending. Save is quiet
/// (45%) until the entry is complete; a press then only beeps.
fn save() {
    let keys = keys(&habits());
    let Some(entry) = with(|u| (u.showing && !u.saving && u.role.is_none()).then(|| u.entry())).flatten() else { return };
    if !entry.is_complete(&keys) {
        unsafe {
            let _ = MessageBeep(MB_OK);
        }
        return;
    }
    let now = core::now();
    let snoozes = SCHED.with(|s| s.borrow().tracker.snoozes(now));
    let path = file();
    with(|u| {
        u.saving = true;
        u.error = None;
        u.place();
    });
    std::thread::spawn(move || {
        let result = core::save(&path, &entry, snoozes, now).map_err(|e| format!("{}: {e}", path.display()));
        app::on_main(move || saved(result));
    });
}

fn saved(result: Result<(), String>) {
    match result {
        Ok(()) => {
            SCHED.with(|s| {
                let mut s = s.borrow_mut();
                s.tracker.saved();
                s.done.clear();
            });
            let day = core::day(core::now());
            let next = flow().after_journal(todays_drill(day), drill_done(day));
            let centre = with(|u| {
                u.saving = false;
                u.draft.forget();
                // The evening is written: what follows never snoozes or nags.
                u.mode = Mode::Edit;
                u.nag_while_due();
                if let Some(Step::Drill(place)) = next {
                    u.open_game(place, Role::Flow);
                    return None;
                }
                let mut r = RECT::default();
                let _ = unsafe { GetWindowRect(u.panel.hwnd, &mut r) };
                u.dismiss();
                Some(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 })
            })
            .flatten();
            if let Some(c) = centre {
                glass::toast("Saved", c);
            }
            app::reschedule_journal();
            app::reschedule_breaks();
            if !config::test_mode() {
                crate::tray::update(app::main_hwnd());
            }
        }
        Err(e) => {
            eprintln!("livae: journal not saved: {e}");
            with(|u| {
                u.saving = false;
                u.error = Some(e);
                u.place();
            });
        }
    }
}

/// Start the schedule: the app checks every 30 s and on wake; one check now (as Vesper does at launch).
pub fn install() {
    check();
}

/// Open now. Before the hour it can be closed until then; once the evening is done it edits today's entry.
pub fn show() {
    let now = core::now();
    open(schedule().mode(now, evening_done(core::day(now))));
}

/// `--journal [file]`: open with every read and write in `journal-test.md` in the data folder (the fixture folder
/// under `--test`), never the vault. `fixture` seeds it (copied in unless it already lies there); none starts empty.
pub fn show_test(fixture: Option<PathBuf>) {
    let dir = config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let inside = |f: &Path| match (f.canonicalize(), dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => false,
    };
    let to = dir.join(TEST_FILE);
    let path = match fixture {
        Some(f) if inside(&f) => f,
        Some(f) => {
            if let Err(e) = std::fs::copy(&f, &to) {
                eprintln!("livae: journal fixture {} not copied: {e}", f.display());
            }
            to
        }
        None => {
            let _ = std::fs::remove_file(&to);
            to
        }
    };
    SCHED.with(|s| {
        let mut s = s.borrow_mut();
        s.test_file = Some(path);
        s.done.clear();
    });
    show();
}

/// `--game <id>` with `--journal`: the test popup opens straight on that page, as from More.
pub fn show_game_test(place: Place) {
    with(|u| {
        if u.showing {
            u.open_game(place, Role::Browse);
        }
    });
}

/// The snooze still running, for the capsule at the top of the screen: seconds left and whether that is the last
/// minute. None while the prompt shows, with the capsule turned off, before a snooze, and once the evening is done.
pub fn snooze_left() -> Option<(i64, bool)> {
    let j = config::get().journal;
    if !j.enabled || !j.snooze_pill || showing() {
        return None;
    }
    // The cheap question first: most seconds of the day nothing is snoozed, and nothing else is looked at.
    let (s, now) = (schedule(), core::now());
    let left = SCHED.with(|x| x.borrow().tracker.countdown(&s, now, false))?;
    (!vesper_running() && !evening_done(core::day(now))).then_some((left, left < 60))
}

/// A click on the capsule: the snooze is over, the prompt is back at once.
pub fn open_early() {
    SCHED.with(|s| s.borrow_mut().tracker.wake());
    let now = core::now();
    if !evening_done(core::day(now)) {
        open(Mode::Due);
    }
}

/// Since when today's evening has been due and not done (the tray menu's "Journal waits since 20:00"); None while
/// it is off, early, done, or Vesper still runs.
pub fn waiting_since() -> Option<core::NaiveTime> {
    if !config::get().journal.enabled {
        return None;
    }
    let now = core::now();
    let since = schedule().waiting_since(now, evening_done(core::day(now)))?;
    (!vesper_running()).then_some(since)
}

/// One line for the menu: "Opens at 20:00", "Snoozed until 20:15", "Due now", "Done today", "Vesper is running".
pub fn status_line() -> String {
    if !config::get().journal.enabled {
        return "Journal off".into();
    }
    if vesper_running() {
        return "Vesper is running".into();
    }
    let now = core::now();
    let done = evening_done(core::day(now));
    SCHED.with(|s| s.borrow().tracker.status(&schedule(), now, done))
}

/// `--dump`: what the prompt shows, top to bottom, and where its windows are.
pub fn dump() -> String {
    let path = file();
    let status = status_line();
    with(|u| {
        let mut s = String::new();
        let rect = |h: HWND| {
            if h.is_invalid() || !unsafe { IsWindowVisible(h) }.as_bool() {
                return "hidden".to_string();
            }
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(h, &mut r) };
            format!("{} {} {} {}", r.left, r.top, r.right - r.left, r.bottom - r.top)
        };
        let entry = u.entry();
        let _ = writeln!(s, "panel journal");
        let _ = writeln!(s, "file {}", path.display());
        let _ = writeln!(s, "mode {:?}", u.mode);
        let _ = writeln!(s, "evening {:?} drill {}", flow(), todays_drill(u.date).id());
        let _ = writeln!(s, "window {}", rect(u.panel.hwnd));
        let _ = writeln!(s, "note-box {}", rect(u.note));
        let _ = writeln!(s, "veil {}", rect(u.veil));
        // The screen copy under the glass: it must hold the panel, and any drill's, with the glass's margin.
        if let Some((x, y, w, h)) = u.panel.backdrop.as_ref().and_then(|b| b.area()) {
            let _ = writeln!(s, "glass-copy {x} {y} {w} {h}");
        }
        let _ = writeln!(s, "scale {}", u.scale);
        let _ = writeln!(s, "date {}", core::date_label(u.date));
        let ratings: Vec<String> = DAY_LABELS.iter().enumerate().map(|(i, l)| if u.draft.day == Some(i) { format!("[{l}]") } else { l.to_string() }).collect();
        let _ = writeln!(s, "ratings {}", ratings.join(" "));
        if let Some(g) = u.game.as_ref().filter(|_| u.role.is_some()) {
            let (w, h) = g.size();
            let _ = writeln!(s, "view game {} {w}x{h} zoom {} {:?}", g.place().id(), u.zoom(), u.role);
            for text in g.scene().texts() {
                let _ = writeln!(s, "game-text {text}");
            }
        } else {
            let _ = writeln!(s, "view note");
        }
        if entry.note.is_empty() {
            let _ = writeln!(s, "note (placeholder) {}", face::PLACEHOLDER);
        } else {
            let _ = writeln!(s, "note {:?}", entry.note);
        }
        let _ = writeln!(s, "meter {} / {MIN_CHARS}", entry.note_len().min(MIN_CHARS));
        for h in habits() {
            let answer = match u.draft.answer(&h.key) {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unanswered",
            };
            let _ = writeln!(s, "habit {}\t{answer}", h.label);
        }
        let _ = writeln!(s, "dismiss {}", u.dismiss_title());
        let state = if u.saving { "saving" } else if entry.is_complete(&keys(&habits())) { "ready" } else { "45%" };
        let _ = writeln!(s, "save {state}");
        let _ = writeln!(s, "error {}", u.error.as_deref().map_or("-".to_string(), |e| format!("{} ({e})", face::ERROR_TEXT)));
        let _ = writeln!(s, "keyboard {:?}", u.focus);
        let _ = writeln!(s, "status {status}");
        s
    })
    .unwrap_or_default()
}
