//! What the search and the clipboard share of the keyboard and the wheel: typed characters, the keys that edit a one-line
//! field, and scrolling by rows.

use livae_core::field::Field;
use windows::Win32::Foundation::WPARAM;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::clipboard;

pub fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Text from WM_CHAR. A character outside the BMP (an emoji) comes in two messages, its first half kept until the second.
#[derive(Default)]
pub struct Typed(Option<u16>);

impl Typed {
    /// What `unit` completes; None for half a character and for control characters.
    pub fn text(&mut self, unit: WPARAM) -> Option<String> {
        let u = unit.0 as u16;
        let text = match u {
            0xD800..0xDC00 => {
                self.0 = Some(u);
                None
            }
            0xDC00..0xE000 => self.0.take().and_then(|first| String::from_utf16(&[first, u]).ok()),
            _ => char::from_u32(u.into()).map(String::from),
        };
        text.filter(|t| !t.chars().any(char::is_control))
    }
}

/// A key that moves in the field or edits it, with Shift and Ctrl held or not. True when the text may have changed, None
/// when the key is not the field's.
pub fn edit(field: &mut Field, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> Option<bool> {
    let letter = u8::try_from(vk.0).ok().filter(|_| ctrl);
    match (vk, letter) {
        (VK_LEFT, _) => field.left(shift, ctrl),
        (VK_RIGHT, _) => field.right(shift, ctrl),
        (VK_HOME, _) => field.home(shift),
        (VK_END, _) => field.end(shift),
        (VK_BACK, _) => {
            field.backspace(ctrl);
            return Some(true);
        }
        (VK_DELETE, _) => {
            field.delete(ctrl);
            return Some(true);
        }
        (_, Some(b'A')) => field.select_all(),
        (_, Some(b'C')) => {
            if let Some(t) = field.selected_text() {
                clipboard::put_text(t);
            }
        }
        (_, Some(b'X')) => {
            if let Some(t) = field.cut() {
                clipboard::put_text(&t);
                return Some(true);
            }
        }
        (_, Some(b'V')) => {
            if let Some(t) = clipboard::get_text() {
                field.insert(&t);
                return Some(true);
            }
        }
        _ => return None,
    }
    Some(false)
}

/// Rows a wheel has turned by: three to a notch, as Windows scrolls lines. A touchpad or a smooth wheel sends parts of a
/// notch, which add up until they make a row.
#[derive(Default)]
pub struct Wheel(i32);

impl Wheel {
    /// `wparam` of WM_MOUSEWHEEL: the rows to move down the list (up is negative).
    pub fn rows(&mut self, wparam: WPARAM) -> isize {
        self.turn((wparam.0 >> 16) as i16 as i32)
    }

    fn turn(&mut self, delta: i32) -> isize {
        const ROW: i32 = 40;
        self.0 += delta;
        let rows = self.0 / ROW;
        self.0 -= rows * ROW;
        -rows as isize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notch_is_three_rows_and_its_parts_add_up_to_as_many() {
        let mut w = Wheel::default();
        assert_eq!((w.turn(-120), w.turn(120), w.turn(-240)), (3, -3, 6));
        assert_eq!((0..12).map(|_| w.turn(-10)).sum::<isize>(), 3);
        assert_eq!((w.turn(30), w.turn(-30)), (0, 0));
    }

    #[test]
    fn both_halves_of_an_emoji_make_one_character() {
        let mut typed = Typed::default();
        let mut type_units = |text: &str| text.encode_utf16().filter_map(|u| typed.text(WPARAM(u as usize))).collect::<Vec<_>>();
        assert_eq!(type_units("é😀"), ["é", "😀"]);
        assert!(type_units("\u{8}\u{7f}\r").is_empty());
        assert!(typed.text(WPARAM(0xDE00)).is_none(), "a second half on its own");
    }
}
