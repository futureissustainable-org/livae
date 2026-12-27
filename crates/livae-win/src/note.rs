//! The evening's one thought. A native multi-line EDIT keeps it (keys, undo, clipboard, input methods, where its
//! lines break) and never shows: its window is cut to nothing, and the panel draws the lines, the selection and the
//! caret it holds, in Livae Sans on the design's own line height, so the words lie on the same black as the light.

use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use livae_core::games::view::note::{NOTE_LINE, NOTE_SIZE, NOTE_TRACK, PLACEHOLDER};
use livae_core::games::view::{Align, Weight, TERTIARY, TEXT};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_HIT_TEST_METRICS};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateFontW, CreateRectRgn, DeleteObject, GetDC, GetTextFaceW, GetTextMetricsW, ReleaseDC, SelectObject, SetWindowRgn, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FW_NORMAL, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TEXTMETRICW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    EM_EMPTYUNDOBUFFER, EM_GETFIRSTVISIBLELINE, EM_GETLINECOUNT, EM_GETSEL, EM_LINEFROMCHAR, EM_LINEINDEX, EM_LINELENGTH, EM_LINESCROLL, EM_REPLACESEL, EM_SCROLLCARET,
    EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::games::{rgba, text_layout};
use crate::glass::{white, Canvas};
use crate::journal;

/// The field reaches this far past its text on every side, for the pointer.
const REACH: f32 = 8.0;
/// The caret's height on its line, and its width.
const CARET: (f32, f32) = (25.0, 2.0);
/// How many wheel units move the thought by one line.
const WHEEL_LINE: i32 = WHEEL_DELTA as i32 / 3;

/// The EDIT's own window procedure, which ours passes everything else to.
static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);

/// What the pointer selects by: one press a letter, two a word, three a paragraph.
#[derive(Clone, Copy, PartialEq)]
enum By {
    Letter,
    Word,
    Paragraph,
}

pub struct Note {
    pub hwnd: HWND,
    font: HFONT,
    /// The height of one of the EDIT's own lines, in pixels.
    line_px: i32,
    /// The caret blinks from here.
    awake: Instant,
    /// A drag: what it began on (a range of letters) and what it selects by.
    drag: Option<((usize, usize), By)>,
    last_press: Option<(Instant, f32, f32, By)>,
    wheel: Cell<i32>,
}

/// One line as the EDIT breaks it: where it starts, its text, and whether the next line goes on in the same paragraph.
struct Line {
    start: usize,
    text: Vec<u16>,
    soft: bool,
}

impl Line {
    fn layout(&self) -> Option<IDWriteTextLayout> {
        styled(&String::from_utf16_lossy(&self.text))
    }

    /// Where letter `i` of the line begins, in DIPs from the line's start.
    fn x(&self, layout: &IDWriteTextLayout, i: usize) -> f32 {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        let _ = unsafe { layout.HitTestTextPosition(i.min(self.text.len()) as u32, false, &mut x, &mut y, &mut m) };
        x
    }

    /// Where a press at `x` puts the caret, counted in the whole text, and the letter it is on.
    fn at(&self, x: f32) -> (usize, usize) {
        let n = self.text.len();
        let Some(layout) = self.layout().filter(|_| n > 0) else { return (self.start, self.start) };
        let (mut after, mut inside, mut m) = (Default::default(), Default::default(), DWRITE_HIT_TEST_METRICS::default());
        if unsafe { layout.HitTestPoint(x, NOTE_LINE / 2.0, &mut after, &mut inside, &mut m) }.is_err() {
            return (self.start, self.start);
        }
        let on = m.textPosition as usize;
        let i = on + if after.as_bool() { m.length as usize } else { 0 };
        // Past the end of a line that goes on: before the space it was broken at, or the caret would be on the next line.
        (self.start + i.min(if self.soft { n.saturating_sub(1) } else { n }), self.start + on.min(n - 1))
    }
}

fn styled(text: &str) -> Option<IDWriteTextLayout> {
    text_layout(text, 4000.0, NOTE_LINE, NOTE_SIZE, Weight::Regular, Align::Left, false, NOTE_TRACK)
}

fn space(c: u16) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0D | 0x0A | 0xA0)
}

/// The word, or the run of spaces, around letter `i`.
fn word_at(text: &[u16], i: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let i = i.min(text.len() - 1);
    let same = |c: u16| space(c) == space(text[i]) && !matches!(c, 0x0D | 0x0A);
    let start = text[..i].iter().rposition(|c| !same(*c)).map_or(0, |p| p + 1);
    let end = text[i..].iter().position(|c| !same(*c)).map_or(text.len(), |p| i + p);
    (start, end.max(start))
}

/// The paragraph around letter `i`.
fn paragraph_at(text: &[u16], i: usize) -> (usize, usize) {
    let i = i.min(text.len());
    let ends = |c: &u16| matches!(*c, 0x0D | 0x0A);
    (text[..i].iter().rposition(ends).map_or(0, |p| p + 1), text[i..].iter().position(ends).map_or(text.len(), |p| i + p))
}

impl Note {
    pub fn new(panel: HWND) -> Self {
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            // An EDIT paints each line as it is typed, and by its class (CS_PARENTDC) anywhere on its parent, whatever its
            // own window is cut to; WS_CLIPSIBLINGS holds it to its own window.
            let style = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(), style, 0, 0, 10, 10, Some(panel), None, Some(instance.into()), None).unwrap_or_default();
            let original = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, note_proc as *const () as isize);
            EDIT_PROC.store(original, Ordering::SeqCst);
            SendMessageW(hwnd, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
            SendMessageW(hwnd, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
            // Nothing of it shows, and the pointer goes to the panel.
            let nothing = CreateRectRgn(0, 0, 0, 0);
            if SetWindowRgn(hwnd, Some(nothing), false) == 0 {
                let _ = DeleteObject(nothing.into());
            }
            Self { hwnd, font: HFONT::default(), line_px: 1, awake: Instant::now(), drag: None, last_press: None, wheel: Cell::new(0) }
        }
    }

    fn send(&self, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendMessageW(self.hwnd, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
    }

    /// The font for a panel with `scale` pixels to a DIP: only the EDIT measures with it, to break its lines.
    pub fn rescale(&mut self, scale: f32) {
        let old = std::mem::replace(&mut self.font, font(scale));
        self.send(WM_SETFONT, self.font.0 as usize, 0);
        unsafe {
            if !old.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(old.0));
            }
            let dc = GetDC(Some(self.hwnd));
            let was = SelectObject(dc, HGDIOBJ(self.font.0));
            let mut m = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut m);
            SelectObject(dc, was);
            ReleaseDC(Some(self.hwnd), dc);
            self.line_px = m.tmHeight.max(1);
        }
    }

    /// The EDIT where the thought is drawn (x, y, w, h in DIPs), as high as its own lines for as many of them.
    pub fn place(&self, at: (f32, f32, f32, f32), scale: f32) {
        let px = |v: f32| (v * scale).round() as i32;
        let rows = (at.3 / NOTE_LINE).round() as i32;
        unsafe {
            let _ = MoveWindow(self.hwnd, px(at.0), px(at.1), px(at.2), rows * self.line_px, false);
        }
        // It scrolls as a line is added, before there is room for it: with the room, back up.
        let (first, spare) = (self.first() as i32, rows - self.lines() as i32);
        let up = (first + spare).min(first);
        if up > 0 {
            self.send(EM_LINESCROLL, 0, -up as isize);
        }
    }

    fn raw(&self) -> Vec<u16> {
        unsafe {
            let n = GetWindowTextLengthW(self.hwnd).max(0) as usize;
            let mut buf = vec![0u16; n + 1];
            let got = GetWindowTextW(self.hwnd, &mut buf).max(0) as usize;
            buf.truncate(got);
            buf
        }
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.raw()).replace("\r\n", "\n")
    }

    pub fn set(&self, text: &str) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(text.replace('\n', "\r\n")));
        }
        self.send(EM_EMPTYUNDOBUFFER, 0, 0);
    }

    pub fn focused(&self) -> bool {
        unsafe { GetFocus() == self.hwnd }
    }

    /// How many lines the thought takes.
    pub fn lines(&self) -> usize {
        self.send(EM_GETLINECOUNT, 0, 0).max(1) as usize
    }

    pub fn caret_to_end(&self) {
        let end = unsafe { GetWindowTextLengthW(self.hwnd) }.max(0) as usize;
        self.select(end, end);
    }

    fn selection(&self) -> (usize, usize) {
        let (mut start, mut end) = (0u32, 0u32);
        self.send(EM_GETSEL, &mut start as *mut u32 as usize, &mut end as *mut u32 as isize);
        (start as usize, end as usize)
    }

    /// Select from `anchor` to `caret`, and bring the caret into view.
    fn select(&self, anchor: usize, caret: usize) {
        self.send(EM_SETSEL, anchor, caret as isize);
        self.send(EM_SCROLLCARET, 0, 0);
    }

    /// The caret shows for a full beat after anything happens to it.
    pub fn awake(&mut self) {
        self.awake = Instant::now();
    }

    fn first(&self) -> usize {
        self.send(EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize
    }

    fn line(&self, text: &[u16], i: usize, count: usize) -> Line {
        let start = (self.send(EM_LINEINDEX, i, 0).max(0) as usize).min(text.len());
        let end = (start + self.send(EM_LINELENGTH, start, 0).max(0) as usize).min(text.len());
        Line { start, text: text[start..end].to_vec(), soft: i + 1 < count && !matches!(text.get(end), Some(0x0D | 0x0A)) }
    }

    /// Whether (x, y) is on the thought, whose lines are drawn at `at`.
    pub fn covers(&self, at: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
        x >= at.0 - REACH && x < at.0 + at.2 + REACH && y >= at.1 - REACH && y < at.1 + at.3 + REACH
    }

    /// Where a press at (x, y) puts the caret, and the letter it is on. A line above or below the ones that show counts
    /// too, so a drag scrolls.
    fn letter(&self, at: (f32, f32, f32, f32), x: f32, y: f32) -> (usize, usize) {
        let (text, count) = (self.raw(), self.lines());
        let rows = (at.3 / NOTE_LINE).round() as isize;
        let row = (((y - at.1) / NOTE_LINE).floor() as isize).clamp(-1, rows);
        let i = (self.first() as isize + row).clamp(0, count as isize - 1) as usize;
        self.line(&text, i, count).at(x - at.0)
    }

    fn range(&self, (caret, on): (usize, usize), by: By) -> (usize, usize) {
        match by {
            By::Letter => (caret, caret),
            By::Word => word_at(&self.raw(), on),
            By::Paragraph => paragraph_at(&self.raw(), on),
        }
    }

    /// A press on the thought: the caret goes there. With Shift the selection grows to it; a second press takes the
    /// word, a third the paragraph.
    pub fn pointer_down(&mut self, at: (f32, f32, f32, f32), x: f32, y: f32, shift: bool) {
        let press = self.letter(at, x, y);
        let quick = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let by = match self.last_press {
            Some((when, px, py, by)) if !shift && when.elapsed() <= quick && (px - x).abs() < 4.0 && (py - y).abs() < 4.0 => match by {
                By::Letter => By::Word,
                By::Word => By::Paragraph,
                By::Paragraph => By::Letter,
            },
            _ => By::Letter,
        };
        self.last_press = Some((Instant::now(), x, y, by));
        let from = if shift {
            let (a, b) = self.selection();
            // The end further from the press stays.
            if press.0.abs_diff(a) > press.0.abs_diff(b) { (a, a) } else { (b, b) }
        } else {
            self.range(press, by)
        };
        self.drag = Some((from, by));
        self.drag_to(press);
    }

    fn drag_to(&self, to: (usize, usize)) {
        let Some(((a, b), by)) = self.drag else { return };
        let (from, to) = self.range(to, by);
        if from < a { self.select(b, from) } else { self.select(a, to.max(b)) }
    }

    /// The pointer moved; true while it drags a selection.
    pub fn pointer_move(&mut self, at: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
        if self.drag.is_some() {
            self.drag_to(self.letter(at, x, y));
        }
        self.drag.is_some()
    }

    /// The pointer came up; true when it had the thought.
    pub fn pointer_up(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub fn wheel(&self, delta: i32) {
        let turned = self.wheel.get() + delta;
        let lines = turned / WHEEL_LINE;
        self.wheel.set(turned - lines * WHEEL_LINE);
        if lines != 0 {
            self.send(EM_LINESCROLL, 0, -lines as isize);
        }
    }

    /// The line and the letter in it where the EDIT has its caret.
    fn caret(&self, i: usize) -> usize {
        let mut p = POINT::default();
        // At a soft break one letter is the end of a line and the start of the next: the EDIT's own caret knows.
        if self.focused() && unsafe { GetCaretPos(&mut p) }.is_ok() && p.y >= 0 {
            return self.first() + (p.y / self.line_px) as usize;
        }
        self.send(EM_LINEFROMCHAR, i, 0).max(0) as usize
    }

    /// Draw the thought's lines in the box `at`; `arrives` is how much of them shows, and how far below its place.
    pub fn draw(&self, c: &mut Canvas, at: (f32, f32, f32, f32), arrives: (f32, f32)) {
        let (x, y, _, h) = at;
        let (share, y) = (arrives.0, y + arrives.1);
        let faded = |c: livae_core::games::view::Color| rgba(c.alpha(c.a * share));
        let (text, count, first) = (self.raw(), self.lines(), self.first());
        let (from, to) = self.selection();
        let focused = self.focused();
        if text.is_empty()
            && let Some(l) = styled(PLACEHOLDER)
        {
            c.layout(&l, x, y, faded(TERTIARY));
        }
        let caret = (focused && from == to && self.lit()).then(|| self.caret(from));
        for row in 0..(h / NOTE_LINE).round() as usize {
            let (i, top) = (first + row, y + row as f32 * NOTE_LINE);
            if i >= count {
                break;
            }
            let line = self.line(&text, i, count);
            let Some(l) = line.layout() else { continue };
            let end = line.start + line.text.len();
            if from < to && from <= end && to > line.start {
                let (a, b) = (line.x(&l, from.saturating_sub(line.start)), line.x(&l, to.min(end) - line.start));
                // A selected line break shows as a little more than the text.
                let more = if to > end && !line.soft { 6.0 } else { 0.0 };
                c.round(x + a, top + 2.0, b - a + more, NOTE_LINE - 4.0, 3.0, white(0.24 * share));
            }
            c.layout(&l, x, top, faded(TEXT));
            if caret == Some(i) {
                let at = x + line.x(&l, from.saturating_sub(line.start));
                c.fill((at * c.scale).round() / c.scale, top + (NOTE_LINE - CARET.0) / 2.0, CARET.1, CARET.0, faded(TEXT));
            }
        }
    }

    /// The caret's blink, in Windows' own time.
    fn lit(&self) -> bool {
        let blink = unsafe { GetCaretBlinkTime() };
        blink == 0 || blink == u32::MAX || (self.awake.elapsed().as_millis() / blink as u128).is_multiple_of(2)
    }
}

/// The note's font at its size on the panel, in the monitor's pixels.
fn font(scale: f32) -> HFONT {
    let make = |face: &str| unsafe {
        let face = HSTRING::from(face);
        CreateFontW(
            -((NOTE_SIZE * scale).round() as i32),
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

/// The field's own procedure: Tab, Esc, Ctrl+Enter, Ctrl+A and Ctrl+Backspace are the prompt's, and it is told when
/// the caret may have moved.
extern "system" fn note_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let original = EDIT_PROC.load(Ordering::SeqCst);
    let pass = || unsafe { CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(original), hwnd, msg, wparam, lparam) };
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) < 0 };
    match msg {
        WM_KEYDOWN => {
            let ctrl = down(VK_CONTROL) && !down(VK_MENU);
            let r = match VIRTUAL_KEY(wparam.0 as u16) {
                k @ (VK_TAB | VK_ESCAPE) => {
                    journal::note_key(k, down(VK_SHIFT));
                    return LRESULT(0);
                }
                VK_RETURN if ctrl => {
                    journal::note_key(VK_RETURN, false);
                    return LRESULT(0);
                }
                VK_BACK if ctrl => {
                    delete_word_before(hwnd);
                    LRESULT(0)
                }
                k if ctrl && k.0 == b'A' as u16 => unsafe { SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) },
                _ => pass(),
            };
            journal::note_moved();
            r
        }
        // The characters those keys type (Tab, Esc, Ctrl+Enter, Ctrl+A, Ctrl+Backspace) are not text.
        WM_CHAR if matches!(wparam.0, 0x09 | 0x1B | 0x0A | 0x01 | 0x7F) => LRESULT(0),
        WM_SETFOCUS | WM_KILLFOCUS => {
            let r = pass();
            journal::note_moved();
            r
        }
        // The wheel goes to whatever has the keyboard: the panel scrolls the thought.
        WM_MOUSEWHEEL => unsafe { SendMessageW(GetParent(hwnd).unwrap_or_default(), msg, Some(wparam), Some(lparam)) },
        _ => pass(),
    }
}

/// Ctrl+Backspace: the selection, or the word before the caret (and the spaces after it).
fn delete_word_before(note: HWND) {
    unsafe {
        let (mut start, mut end) = (0u32, 0u32);
        SendMessageW(note, EM_GETSEL, Some(WPARAM(&mut start as *mut u32 as usize)), Some(LPARAM(&mut end as *mut u32 as isize)));
        if start == end {
            let n = GetWindowTextLengthW(note).max(0) as usize;
            let mut text = vec![0u16; n + 1];
            let got = GetWindowTextW(note, &mut text).max(0) as usize;
            let mut i = (end as usize).min(got);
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{GetPixel, PatBlt, BLACKNESS};

    /// Typing made its whole line white for a moment: the field painted it over the panel, though its window is cut to
    /// nothing (Mateus, 25.12.2026).
    #[test]
    fn the_field_paints_nothing_as_letters_are_typed() {
        unsafe {
            // On the screen, as only there Windows keeps what is painted, and wholly transparent.
            let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let panel = CreateWindowExW(style, w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 500, 200, None, None, None, None).unwrap();
            SetLayeredWindowAttributes(panel, COLORREF(0), 0, LWA_ALPHA).unwrap();
            let _ = SetWindowPos(panel, Some(HWND_BOTTOM), 0, 0, 500, 200, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let mut note = Note::new(panel);
            note.rescale(1.0);
            note.place((20.0, 20.0, 400.0, 96.0), 1.0);
            let dc = GetDC(Some(panel));
            let _ = PatBlt(dc, 0, 0, 500, 200, BLACKNESS);
            if GetPixel(dc, 100, 30).0 != 0 {
                return eprintln!("no screen in this session: nothing was checked");
            }
            for c in "It was a good day".chars() {
                note.send(WM_CHAR, c as usize, 1);
            }
            assert_eq!(note.text(), "It was a good day");
            let painted = (0..500).step_by(5).flat_map(|x| (0..200).step_by(4).map(move |y| (x, y))).filter(|&(x, y)| GetPixel(dc, x, y).0 != 0).count();
            ReleaseDC(Some(panel), dc);
            let _ = DestroyWindow(panel);
            assert_eq!(painted, 0, "points of the panel the field painted over");
        }
    }
}
