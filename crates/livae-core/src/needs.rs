//! What needs you now, from one place (Mateus, 04.11.2026): the menu-bar mark's dot and the first lines of its menu
//! read this one list, so a state never shows in one and hides in the other. Each app feeds it the same states:
//! a break about to start, the evening's journal not yet written, a shortcut another app holds, a settings file
//! that does not read, a new version of Livae.

use chrono::NaiveTime;

use crate::icons::Icon;
use crate::update::Tag;

/// A break or a held shortcut.
pub const AMBER: [u8; 3] = [0xff, 0xb3, 0x40];
/// The journal, and a new version: something waits, nothing is wrong.
pub const GREEN: [u8; 3] = [0x34, 0xc7, 0x59];
/// Past bedtime: calm moonlit silver-blue.
pub const SLEEP: [u8; 3] = [0x98, 0xb6, 0xeb];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// The break warning is counting down.
    BreakDue,
    /// Another app holds one of Livae's shortcuts; Livae keeps retrying.
    ShortcutTaken,
    /// settings.toml is there and does not parse: Livae runs on the settings from before, or the defaults.
    SettingsBroken,
    /// Past the journal's hour (the time) and today's note is not written.
    JournalWaits(NaiveTime),
    /// Past bedtime and not dismissed for the night.
    SleepTime(NaiveTime),
    /// A newer Livae is out and not skipped.
    Update(Tag),
}

impl Need {
    /// The menu line: "Break due now", "Journal waits since 20:00".
    pub fn text(self) -> String {
        match self {
            Need::BreakDue => "Break due now".into(),
            Need::ShortcutTaken => "A shortcut is taken".into(),
            Need::SettingsBroken => "Settings file has an error".into(),
            Need::JournalWaits(at) => format!("Journal waits since {}", at.format("%H:%M")),
            Need::SleepTime(at) => format!("Past bedtime since {}", at.format("%H:%M")),
            Need::Update(tag) => format!("Livae {tag} is out"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Need::BreakDue => Icon::Timer,
            Need::ShortcutTaken | Need::SettingsBroken => Icon::TriangleAlert,
            Need::JournalWaits(_) => Icon::NotebookPen,
            Need::SleepTime(_) => Icon::Moon,
            Need::Update(_) => Icon::Download,
        }
    }

    /// The icon's colour, and the mark's dot while this is the first need.
    pub fn color(self) -> [u8; 3] {
        match self {
            Need::BreakDue | Need::ShortcutTaken | Need::SettingsBroken => AMBER,
            Need::JournalWaits(_) | Need::Update(_) => GREEN,
            Need::SleepTime(_) => SLEEP,
        }
    }
}

/// Everything that needs you, the most pressing first.
pub fn needs(
    break_due: bool,
    shortcut_taken: bool,
    settings_broken: bool,
    journal_since: Option<NaiveTime>,
    sleep_since: Option<NaiveTime>,
    update: Option<Tag>,
) -> Vec<Need> {
    let mut out = Vec::new();
    if break_due {
        out.push(Need::BreakDue);
    }
    if shortcut_taken {
        out.push(Need::ShortcutTaken);
    }
    if settings_broken {
        out.push(Need::SettingsBroken);
    }
    out.extend(journal_since.map(Need::JournalWaits));
    out.extend(sleep_since.map(Need::SleepTime));
    out.extend(update.map(Need::Update));
    out
}

/// The mark's dot: the first need's colour, or none.
pub fn dot(needs: &[Need]) -> Option<[u8; 3]> {
    needs.first().map(|n| n.color())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_pressing_need_colours_the_dot() {
        let eight = NaiveTime::from_hms_opt(20, 0, 0).unwrap();
        let eleven = NaiveTime::from_hms_opt(23, 0, 0).unwrap();
        let tag = Tag { version: [0, 2, 0], build: 49 };
        let all = needs(true, true, true, Some(eight), Some(eleven), Some(tag));
        assert_eq!(all, [Need::BreakDue, Need::ShortcutTaken, Need::SettingsBroken, Need::JournalWaits(eight), Need::SleepTime(eleven), Need::Update(tag)]);
        assert_eq!(dot(&all), Some(AMBER));
        let journal = needs(false, false, false, Some(eight), Some(eleven), Some(tag));
        assert_eq!((dot(&journal), journal[0].text().as_str()), (Some(GREEN), "Journal waits since 20:00"));
        let sleep = needs(false, false, false, None, Some(eleven), None);
        assert_eq!((dot(&sleep), sleep[0].text().as_str()), (Some(SLEEP), "Past bedtime since 23:00"));
        assert_eq!(dot(&needs(false, false, false, None, None, None)), None);
        let update = needs(false, false, false, None, None, Some(tag));
        assert_eq!((dot(&update), update[0].text().as_str()), (Some(GREEN), "Livae 0.2.0 (49) is out"));
        let broken = needs(false, false, true, None, None, None);
        assert_eq!((dot(&broken), broken[0].text().as_str()), (Some(AMBER), "Settings file has an error"));
    }
}
