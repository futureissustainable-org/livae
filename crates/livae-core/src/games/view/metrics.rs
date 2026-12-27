//! Livae Sans's letter widths, read from the font files in `assets/fonts` (generated; do not edit by hand): the
//! advance of each character in thousandths of the text size, for Regular, Medium, SemiBold and Bold. With these the core
//! can place a label next to an icon or size a button to its title without asking either system to measure text.
//! Kerning is left out (it moves a word by a pixel at most), and both apps still align text inside the box they
//! are given, so a fallback font only shifts things slightly.

use super::{Style, Weight};

/// Characters 0x20 (space) to 0x7E (~), by weight.
const ASCII: [[u16; 95]; 4] = [
    [233, 283, 356, 821, 667, 800, 725, 205, 395, 395, 474, 605, 247, 349, 241, 482, 596, 340, 573, 614, 597, 592, 611, 526, 624, 596, 241, 313, 605, 605, 605, 513, 917, 694, 639, 660, 702, 596, 582, 721, 736, 317, 415, 643, 551, 855, 725, 727, 623, 726, 648, 588, 617, 698, 679, 921, 652, 627, 621, 395, 482, 395, 605, 688, 410, 526, 594, 520, 593, 541, 307, 594, 564, 240, 240, 535, 240, 871, 564, 564, 594, 594, 370, 486, 341, 564, 507, 720, 508, 507, 495, 395, 240, 395, 605],
    [227, 283, 356, 821, 667, 823, 725, 205, 395, 395, 474, 605, 278, 349, 271, 482, 609, 353, 576, 618, 613, 597, 615, 528, 637, 607, 270, 342, 605, 605, 605, 513, 917, 709, 640, 668, 702, 595, 578, 727, 737, 346, 404, 658, 550, 855, 727, 731, 633, 731, 654, 591, 621, 695, 687, 934, 674, 648, 630, 395, 482, 395, 605, 688, 410, 531, 595, 519, 596, 541, 311, 594, 564, 246, 246, 547, 246, 867, 564, 566, 595, 596, 382, 495, 338, 563, 509, 720, 513, 509, 500, 395, 240, 395, 605],
    [223, 283, 356, 821, 667, 825, 725, 205, 395, 395, 474, 605, 299, 349, 290, 482, 619, 366, 583, 621, 623, 604, 622, 532, 649, 615, 290, 352, 605, 605, 605, 513, 917, 721, 644, 672, 703, 597, 582, 731, 739, 369, 407, 672, 556, 862, 732, 734, 640, 734, 661, 596, 628, 697, 699, 944, 687, 663, 635, 395, 482, 395, 605, 688, 410, 545, 600, 525, 600, 549, 323, 601, 574, 255, 255, 562, 255, 880, 574, 570, 600, 600, 391, 502, 350, 574, 523, 741, 528, 523, 508, 395, 240, 395, 605],
    [219, 283, 356, 821, 667, 825, 725, 205, 395, 395, 474, 605, 321, 349, 312, 482, 626, 374, 585, 624, 627, 607, 626, 534, 655, 620, 313, 351, 605, 605, 605, 513, 917, 734, 649, 674, 703, 599, 584, 735, 741, 383, 410, 684, 562, 869, 736, 737, 647, 736, 667, 602, 638, 701, 710, 956, 703, 677, 641, 395, 482, 395, 605, 688, 410, 557, 606, 531, 606, 556, 338, 609, 584, 250, 266, 578, 261, 893, 584, 575, 606, 606, 401, 510, 361, 584, 538, 760, 545, 538, 514, 395, 240, 395, 605],
];

/// Figures of one width (the font's tabular figures), the same in every weight.
const TABULAR: u16 = 589;

/// Characters beyond ASCII that the cards and the panel use; every weight draws them as wide.
fn other(c: char) -> Option<u16> {
    Some(match c {
        '\u{00A3}' => 667,
        '\u{00B0}' => 371,
        '\u{00B2}' => 368,
        '\u{00B3}' => 360,
        '\u{00B7}' => 230,
        '\u{00BD}' => 789,
        '\u{00D7}' => 605,
        '\u{00DF}' => 594,
        '\u{00E0}' => 569,
        '\u{00E1}' => 569,
        '\u{00E2}' => 569,
        '\u{00E4}' => 569,
        '\u{00E5}' => 569,
        '\u{00E6}' => 923,
        '\u{00E7}' => 562,
        '\u{00E8}' => 571,
        '\u{00E9}' => 571,
        '\u{00EA}' => 571,
        '\u{00EB}' => 571,
        '\u{00ED}' => 215,
        '\u{00EE}' => 215,
        '\u{00EF}' => 215,
        '\u{00F1}' => 584,
        '\u{00F2}' => 591,
        '\u{00F3}' => 591,
        '\u{00F4}' => 591,
        '\u{00F6}' => 591,
        '\u{00F7}' => 605,
        '\u{00F8}' => 582,
        '\u{00FA}' => 552,
        '\u{00FB}' => 552,
        '\u{00FC}' => 552,
        '\u{0103}' => 569,
        '\u{010D}' => 562,
        '\u{0141}' => 587,
        '\u{0142}' => 297,
        '\u{0151}' => 591,
        '\u{0161}' => 508,
        '\u{0171}' => 552,
        '\u{017E}' => 477,
        '\u{0219}' => 508,
        '\u{021B}' => 364,
        '\u{2018}' => 273,
        '\u{2019}' => 273,
        '\u{201C}' => 449,
        '\u{201D}' => 449,
        '\u{2026}' => 580,
        '\u{20AC}' => 667,
        '\u{2212}' => 605,
        '\u{00C9}' => 553,
        '\u{010C}' => 723,
        _ => return None,
    })
}

fn row(weight: Weight) -> usize {
    match weight {
        Weight::Regular => 0,
        Weight::Medium => 1,
        Weight::SemiBold => 2,
        Weight::Bold => 3,
    }
}

/// The width of `text` set at `size`: `tabular` gives every figure the same width, `track` is the space added after
/// each letter, in ems.
pub fn width(text: &str, size: f32, weight: Weight, tabular: bool, track: f32) -> f32 {
    let row = &ASCII[row(weight)];
    let units: f32 = text
        .chars()
        .map(|c| match c {
            '0'..='9' if tabular => TABULAR,
            ' '..='~' => row[c as usize - 0x20],
            _ => other(c).unwrap_or(600),
        } as f32 / 1000.0
            + track)
        .sum();
    units * size
}

/// `text` in lines no wider than `room`, broken at spaces. Both apps draw these very lines, one by one.
pub fn broken(text: &str, room: f32, style: Style) -> Vec<&str> {
    let space = style.width(" ");
    let (mut lines, mut from, mut used, mut at) = (Vec::new(), 0, 0.0, 0);
    for word in text.split(' ') {
        let w = style.width(word);
        if used > 0.0 && used + space + w > room {
            lines.push(text[from..at].trim_end());
            (from, used) = (at, w);
        } else {
            used += if used > 0.0 { space + w } else { w };
        }
        at += word.len() + 1;
    }
    lines.push(&text[from..]);
    lines
}

/// How many lines that is.
pub fn lines(text: &str, room: f32, style: Style) -> usize {
    broken(text, room, style).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_follow_the_font() {
        // A space is narrower than a letter, an m wider than an i, heavier weights a little wider.
        let w = |t: &str| width(t, 1000.0, Weight::Regular, false, 0.0);
        assert!(w(" ") < w("n") && w("i") < w("m"));
        let snooze = |weight| width("Snooze", 14.0, weight, false, 0.0);
        assert!(snooze(Weight::Bold) > snooze(Weight::SemiBold) && snooze(Weight::SemiBold) > snooze(Weight::Regular));
        assert_eq!(w(""), 0.0);
        assert!((w("ab") - w("a") - w("b")).abs() < 0.01);
        // Tabular figures all share one width; the font's own figures do not.
        let t = |s: &str, tabular| width(s, 1000.0, Weight::Medium, tabular, 0.0);
        assert_eq!(t("11:11", true), t("00:00", true));
        assert_ne!(t("11", false), t("00", false));
        // Tracking adds its share of the size per letter; size scales everything.
        assert!((width("TARGET", 12.0, Weight::Regular, false, 0.05) - width("TARGET", 12.0, Weight::Regular, false, 0.0) - 3.6).abs() < 1e-3);
        assert!((width("Livae", 28.0, Weight::Medium, false, 0.0) - 2.0 * width("Livae", 14.0, Weight::Medium, false, 0.0)).abs() < 1e-3);
        // What the cards write beyond ASCII is known too, and anything else gets a middling width.
        assert!(w("\u{00D7}") > 0.0 && w("\u{2212}") > 0.0 && w("\u{00B0}") > 0.0);
        assert!((w("\u{4E2D}") - 600.0).abs() < 0.01);
    }

    #[test]
    fn lines_break_at_spaces() {
        let style = Style::new(10.0, Weight::Regular, 12.0);
        let one = style.width("word");
        // A word wider than the box keeps its own line.
        assert_eq!((lines("word word word", one * 2.4, style), lines("word", one / 2.0, style), lines("", 9.0, style)), (2, 1, 1));
    }

    #[test]
    fn every_letter_on_a_card_has_its_own_width() {
        let p = crate::games::cards::packs();
        let mut all = String::new();
        p.halves.iter().for_each(|c| all.extend([&c.q, &c.why, &c.answers[0].0, &c.answers[0].1, &c.answers[1].0, &c.answers[1].1].map(String::as_str)));
        p.statements.iter().for_each(|c| all.extend([&c.q, &c.why].map(String::as_str)));
        p.dilemmas.iter().for_each(|c| all.extend([&c.q, &c.yes, &c.no].map(String::as_str)));
        p.numbers.iter().for_each(|c| all.extend([&c.q, &c.why].map(String::as_str)));
        p.boards.iter().flat_map(|b| &b.groups).for_each(|g| all.extend(std::iter::once(g.0.as_str()).chain(g.1.iter().map(String::as_str))));
        let unknown: std::collections::BTreeSet<char> = all.chars().filter(|c| !c.is_ascii() && other(*c).is_none()).collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}
