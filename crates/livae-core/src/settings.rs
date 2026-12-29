//! Livae's settings, the same `settings.toml` fields on the Mac and the PC. Only the defaults differ.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(windows) { Platform::Windows } else { Platform::Mac }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Launcher shortcut, e.g. "Opt+Space" or "Hyper+Space" (Hyper = Cmd+Ctrl+Opt+Shift on the Mac, Ctrl+Alt+Shift
    /// on the PC, through a key remapper).
    pub launcher: String,
    /// Clipboard shortcut.
    pub clipboard: String,
    /// Glass darkness: 0 clear … 1 black gradient.
    pub glass: f64,
    /// Paste the chosen clipboard item into the app in front.
    pub paste: bool,
    /// Clipboard items kept (pinned ones are always kept).
    pub history: usize,
    /// Folders the file search looks in; "~" is the home folder.
    pub file_search: Vec<String>,
    /// Show the most used apps on the empty launcher (off unless turned on).
    pub recent_apps: bool,
    /// Rows the search shows at once; the clipboard panel is the same size (see `rows_shown`).
    pub results: u32,
    /// Apps whose copies the clipboard never records: bundle ids on the Mac, program names on the PC ("KeePass").
    pub ignore_apps: Vec<String>,
    /// Break reminders (the Stretchly Zen schedule).
    pub breaks: Breaks,
    /// The evening journal (the Vesper prompt).
    pub journal: Journal,
    /// Gentle late-evening sleep nudges (off until turned on in Settings).
    pub sleep: Sleep,
    /// The screen darker and warmer at night (off until turned on).
    pub night_shift: NightShift,
    /// Currency for money answers when none is named ("100 usd"); empty: the system's region decides.
    pub currency: String,
    /// Text expansion: typed triggers become their snippet in any app (off until turned on).
    pub expansion: bool,
    /// Look for a new version of Livae on GitHub when it starts and every hour (`crate::update`).
    pub updates: bool,
    pub snippets: Vec<crate::snippets::Snippet>,
    pub quicklinks: Vec<crate::quicklinks::Quicklink>,
    /// Shortcuts for launcher commands by id: "left-half" = "Hyper+Left", "lock-screen" = "Ctrl+Opt+L".
    pub hotkeys: BTreeMap<String, String>,
    /// The output and microphone kept in use, and the equaliser.
    pub sound: crate::sound::Sound,
}

impl Settings {
    pub fn defaults_for(platform: Platform) -> Self {
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (launcher, clipboard, file_search, ignore_apps) = match platform {
            // Public defaults on the Mac: Opt+Space as in Alfred and Raycast, Shift+Cmd+C as in Maccy.
            Platform::Mac => ("Opt+Space", "Shift+Cmd+C", list(&["~"]), list(&["com.apple.keychainaccess", "com.apple.Passwords"])),
            // The PC: Alt+Space as in PowerToys Run, Win+Shift+V beside Windows' own Win+V; Desktop, Documents and
            // Downloads are always searched.
            Platform::Windows => ("Alt+Space", "Win+Shift+V", Vec::new(), list(&["KeePass", "KeePassXC", "1Password", "Bitwarden"])),
        };
        Self {
            launcher: launcher.into(),
            clipboard: clipboard.into(),
            glass: 1.0,
            paste: true,
            history: 500,
            file_search,
            recent_apps: false,
            results: 9,
            ignore_apps,
            breaks: Breaks::default(),
            journal: Journal::defaults_for(platform),
            sleep: Sleep::default(),
            night_shift: NightShift::default(),
            currency: String::new(),
            expansion: false,
            updates: true,
            snippets: crate::snippets::defaults(),
            quicklinks: crate::quicklinks::defaults(),
            hotkeys: BTreeMap::new(),
            sound: crate::sound::Sound::default(),
        }
    }
}

/// How break reminders run: the classic timed break with quotes (`standard`), or a 20 s camera-gated look-away
/// break every 20 min with a 3 s warning and no quotes (`look-away`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BreakMode {
    #[default]
    Standard,
    LookAway,
}

impl BreakMode {
    pub const ALL: [BreakMode; 2] = [BreakMode::Standard, BreakMode::LookAway];

    pub fn label(self) -> &'static str {
        match self {
            BreakMode::Standard => "Standard (quotes)",
            BreakMode::LookAway => "Look away (camera)",
        }
    }
}

/// Off until turned on in Settings. Then: 20 s mini breaks every 20 min that cannot be skipped, long breaks off,
/// weekends off, the timer resets after 5 min away (Stretchly's rhythm).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Breaks {
    pub enabled: bool,
    pub mode: BreakMode,
    pub mini_every_min: u32,
    pub mini_seconds: u32,
    /// A mini break cannot be skipped (Stretchly "strict mode").
    pub mini_strict: bool,
    pub long_enabled: bool,
    /// A long break replaces every Nth mini break.
    pub long_every: u32,
    pub long_minutes: u32,
    /// Long breaks can be put off once, by this many minutes.
    pub long_postpone_min: u32,
    pub weekends_off: bool,
    /// Away this long (no input) counts as a break and restarts the timer.
    pub natural_reset_min: u32,
    /// Seconds of warning before a break.
    pub notice_seconds: u32,
    /// Minutes "Delay" in the warning moves the coming break.
    pub delay_min: u32,
    /// A chime when the warning appears, or when a break starts without one (Mateus, 03.11.2026).
    pub sound: bool,
}

impl Default for Breaks {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: BreakMode::Standard,
            mini_every_min: 20,
            mini_seconds: 20,
            mini_strict: true,
            long_enabled: false,
            long_every: 2,
            long_minutes: 5,
            long_postpone_min: 5,
            weekends_off: true,
            natural_reset_min: 5,
            notice_seconds: 10,
            delay_min: 30,
            sound: true,
        }
    }
}

impl Breaks {
    /// The scheduler's rules, in seconds. A break interval, a break and a long break last at least a minute, a
    /// second and a minute. In `LookAway` mode, the rhythm is fixed to 3 s warning and 20 s every 20 min with no
    /// long quote breaks, leaving the user's `Standard` schedule intact when switching back.
    pub fn rules(&self) -> crate::breaks::Rules {
        let standard = crate::breaks::Rules {
            enabled: self.enabled,
            mode: self.mode,
            every: self.mini_every_min.max(1) as f64 * 60.0,
            mini_seconds: self.mini_seconds.max(1) as f64,
            mini_strict: self.mini_strict,
            long_enabled: self.long_enabled,
            long_every: self.long_every,
            long_seconds: self.long_minutes.max(1) as f64 * 60.0,
            long_postpone: self.long_postpone_min as f64 * 60.0,
            weekends_off: self.weekends_off,
            natural_reset: self.natural_reset_min as f64 * 60.0,
            notice: self.notice_seconds as f64,
            delay: self.delay_min.max(1) as f64 * 60.0,
        };
        match self.mode {
            BreakMode::Standard => standard,
            BreakMode::LookAway => crate::breaks::Rules { every: 20.0 * 60.0, mini_seconds: 20.0, long_enabled: false, notice: 3.0, ..standard },
        }
    }
}

/// The evening prompt (Vesper's rhythm): ask at 20:00, snooze 15 min, ask again every 3 min.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, from = "JournalFile")]
pub struct Journal {
    pub enabled: bool,
    /// "HH:MM", local time.
    pub at: String,
    pub snooze_min: u32,
    pub nag_min: u32,
    /// The Markdown file the day is written to; "~" is the home folder.
    pub file: String,
    /// The daily Yes/No check-ins, in the order shown.
    pub habits: Vec<Habit>,
    /// What the evening popup shows, one thing at a time: the journal, tonight's game, or one after the other.
    pub evening: EveningFlow,
    pub game: Tonight,
    /// While the note is snoozed, a small countdown capsule at the top of the screen; a click opens the note early.
    pub snooze_pill: bool,
}

/// The evening popup's order (Mateus, 07.12.2026). It is only ever one thing at a time: the journal or a game.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum EveningFlow {
    /// The journal, closed by Save.
    JournalOnly,
    /// The journal; Save moves on to tonight's game, which can be left.
    #[default]
    JournalThenGame,
    /// Tonight's game, then the journal.
    GameThenJournal,
    /// Tonight's game only.
    GameOnly,
}

impl EveningFlow {
    pub const ALL: [EveningFlow; 4] = [EveningFlow::JournalOnly, EveningFlow::JournalThenGame, EveningFlow::GameThenJournal, EveningFlow::GameOnly];

    /// The name in Settings.
    pub fn label(self) -> &'static str {
        match self {
            EveningFlow::JournalOnly => "Journal only",
            EveningFlow::JournalThenGame => "Journal, then game",
            EveningFlow::GameThenJournal => "Game, then journal",
            EveningFlow::GameOnly => "Game only",
        }
    }
}

/// Tonight's game.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Tonight {
    /// Seven quick cards.
    #[default]
    Run,
    /// Twenty words in five groups.
    Board,
    /// One one evening, the other the next.
    Turns,
}

impl Tonight {
    pub const ALL: [Tonight; 3] = [Tonight::Run, Tonight::Board, Tonight::Turns];

    /// The name in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Tonight::Run => "The run",
            Tonight::Board => "The board",
            Tonight::Turns => "Take turns",
        }
    }
}

/// `[journal]` as written. Files from before the evening flow had `games = false` to hide the games: that still
/// means the journal alone, unless `evening` says otherwise. A `drills` table from before 0.3.0 is left unread.
#[derive(Deserialize)]
#[serde(default)]
struct JournalFile {
    enabled: bool,
    at: String,
    snooze_min: u32,
    nag_min: u32,
    file: String,
    habits: Vec<Habit>,
    evening: Option<EveningFlow>,
    game: Tonight,
    snooze_pill: bool,
    games: Option<bool>,
}

impl Default for JournalFile {
    fn default() -> Self {
        let j = Journal::default();
        Self {
            enabled: j.enabled,
            at: j.at,
            snooze_min: j.snooze_min,
            nag_min: j.nag_min,
            file: j.file,
            habits: j.habits,
            evening: None,
            game: j.game,
            snooze_pill: j.snooze_pill,
            games: None,
        }
    }
}

impl From<JournalFile> for Journal {
    fn from(f: JournalFile) -> Self {
        let evening = f.evening.unwrap_or(if f.games == Some(false) { EveningFlow::JournalOnly } else { EveningFlow::default() });
        Self { enabled: f.enabled, at: f.at, snooze_min: f.snooze_min, nag_min: f.nag_min, file: f.file, habits: f.habits, evening, game: f.game, snooze_pill: f.snooze_pill }
    }
}

/// One daily check-in. `key` is its line name in the journal file ("Exercise: Yes"), so Vesper's entries keep
/// counting; a new habit's key is its label, and renaming changes only the label.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Habit {
    pub label: String,
    pub key: String,
}

impl Journal {
    pub fn defaults_for(platform: Platform) -> Self {
        // Off until turned on in Settings; no habits until Settings adds them.
        let file = match platform {
            Platform::Mac => "~/Documents/Journal.md",
            Platform::Windows => "~\\Documents\\Journal.md",
        };
        Self {
            enabled: false,
            at: "20:00".into(),
            snooze_min: 15,
            nag_min: 3,
            file: file.into(),
            habits: Vec::new(),
            evening: EveningFlow::default(),
            game: Tonight::default(),
            snooze_pill: true,
        }
    }

    /// When the prompt asks, and how long a snooze and a nag last.
    pub fn schedule(&self) -> crate::journal::Schedule {
        crate::journal::Schedule::new(&self.at, self.snooze_min, self.nag_min)
    }
}

impl Default for Journal {
    fn default() -> Self {
        Self::defaults_for(Platform::current())
    }
}

/// Gentle late-evening sleep nudge: off until turned on in Settings. After `after` ("HH:MM", default 23:00),
/// pops up calmly every `every_min` minutes (default 15) until sleep or silenced for the night.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sleep {
    pub enabled: bool,
    /// "HH:MM", local evening hour (default "23:00").
    pub after: String,
    /// Minutes between gentle nudges (default 15, minimum 1).
    pub every_min: u32,
}

impl Default for Sleep {
    fn default() -> Self {
        Self { enabled: false, after: "23:00".into(), every_min: 15 }
    }
}

impl Sleep {
    pub fn schedule(&self) -> crate::sleep::SleepSchedule {
        crate::sleep::SleepSchedule::new(&self.after, self.every_min)
    }
}

/// Night shift: from `from` to `to` the screen is darker and warmer. Off until turned on.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NightShift {
    pub enabled: bool,
    /// "sunset", or "HH:MM".
    pub from: String,
    /// "sunrise", or "HH:MM".
    pub to: String,
    /// How bright the screen still is at full night, in percent (50 to 100).
    pub brightness: u32,
    /// How warm its white is then: 0 as by day, 100 as by candlelight.
    pub warmth: u32,
}

impl Default for NightShift {
    fn default() -> Self {
        Self { enabled: false, from: "sunset".into(), to: "sunrise".into(), brightness: 70, warmth: 50 }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::defaults_for(Platform::current())
    }
}

/// An hour in the settings, "HH:MM"; None for anything else.
pub fn clock(text: &str) -> Option<chrono::NaiveTime> {
    let (h, m) = text.trim().split_once(':')?;
    chrono::NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

/// The most rows a panel shows at once (and the row views each one keeps).
pub const RESULTS_MAX: usize = 15;

/// `results` as rows on screen: 4 to RESULTS_MAX.
pub fn rows_shown(results: u32) -> usize {
    (results as usize).clamp(4, RESULTS_MAX)
}

/// A byte-order mark (older Notepad, Windows PowerShell) is not part of the settings.
pub fn parse(text: &str) -> Option<Settings> {
    toml::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// The saved settings. A missing or unreadable file gives the defaults; an unreadable file is left as it is.
pub fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path).ok().and_then(|t| parse(&t)).unwrap_or_default()
}

/// Before the app saves over `path`: a file there that `readable` rejects (a typo made by hand, a damaged file) is
/// copied to `settings.toml.bad`, so a change made in the app never destroys what was typed. A missing or empty file
/// and one that reads fine are left alone.
pub fn keep_aside(path: &Path, readable: impl FnOnce(&str) -> bool) {
    let Ok(bytes) = std::fs::read(path) else { return };
    if std::str::from_utf8(&bytes).is_ok_and(|t| t.trim().is_empty() || readable(t)) {
        return;
    }
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    let _ = std::fs::write(bad, bytes);
}

/// Save with a comment header on top, swapped in atomically. An unreadable file already there is kept aside first.
pub fn save(path: &Path, settings: &Settings, header: &str) -> io::Result<()> {
    keep_aside(path, |t| parse(t).is_some());
    let body = toml::to_string_pretty(settings).map_err(io::Error::other)?;
    crate::write_atomic(path, format!("{header}{body}").as_bytes())
}

/// A `file_search` entry as a folder: "~", "~/Projects" and "~\Projects" start at the home folder.
pub fn expand(entry: &str, home: &Path) -> PathBuf {
    match entry.trim().strip_prefix('~') {
        Some(rest) => home.join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(entry.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_per_system_and_partial_files() {
        let win = Settings::defaults_for(Platform::Windows);
        assert_eq!((win.launcher.as_str(), win.clipboard.as_str()), ("Alt+Space", "Win+Shift+V"));
        assert_eq!(Settings::defaults_for(Platform::Mac).launcher, "Opt+Space");
        // Missing fields take the defaults; unknown fields are ignored.
        let s = parse("glass = 0.5\nrecent_apps = true\nfuture = 1\n").unwrap();
        assert_eq!((s.glass, s.recent_apps, s.history), (0.5, true, 500));
        assert!(parse("glass = \"dark\"").is_none());
        assert_eq!(parse("\u{feff}paste = false").map(|s| s.paste), Some(false));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        assert_eq!(load(&path), Settings::default());
        let mut s = Settings::defaults_for(Platform::Windows);
        s.file_search = vec!["~\\Projects".into(), "D:\\Work".into()];
        save(&path, &s, "# Livae settings.\n\n").unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("# Livae settings."));
        assert_eq!(load(&path), s);
        std::fs::write(&path, "launcher = [").unwrap();
        assert_eq!(load(&path), Settings::default());
        // Saving over a file that does not parse keeps it aside; a good or empty file leaves no copy.
        let bad = dir.path().join("settings.toml.bad");
        save(&path, &s, "").unwrap();
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "launcher = [");
        std::fs::remove_file(&bad).unwrap();
        save(&path, &s, "").unwrap();
        std::fs::write(&path, " \n").unwrap();
        save(&path, &s, "").unwrap();
        assert!(!bad.exists());
    }

    #[test]
    fn breaks_and_journal_tables() {
        // The settings' defaults are the scheduler's, switched off until chosen; zero lengths still give a minute,
        // a second, a minute.
        assert_eq!(Breaks::default().rules(), crate::breaks::Rules { enabled: false, ..crate::breaks::Rules::default() });
        let zero = Breaks { mini_every_min: 0, mini_seconds: 0, long_minutes: 0, ..Breaks::default() }.rules();
        assert_eq!((zero.every, zero.mini_seconds, zero.long_seconds), (60.0, 1.0, 60.0));
        assert_eq!(Settings::defaults_for(Platform::Windows).journal.file, "~\\Documents\\Journal.md");
        assert_eq!(Settings::defaults_for(Platform::Mac).journal.file, "~/Documents/Journal.md");
        assert!(!Journal::default().enabled && Journal::default().habits.is_empty());
        // A file from before these tables keeps their defaults; a partial table fills in the rest.
        let s = parse("glass = 0.5\n[breaks]\nmini_every_min = 90\n[journal]\nat = \"21:30\"\n").unwrap();
        assert_eq!((s.breaks.rules().every, s.breaks.mini_seconds, s.journal.schedule().at.to_string()), (5400.0, 20, "21:30:00".into()));
        assert_eq!(s.journal.habits, Journal::default().habits);
        // The capsule is on unless turned off; a file from before the evening flow reads as journal, then game.
        assert!(Journal::default().snooze_pill && s.journal.snooze_pill);
        assert_eq!((s.journal.evening, s.journal.game), (EveningFlow::JournalThenGame, Tonight::Run));
        let off = parse("[journal]\nenabled = true\nsnooze_pill = false\n").unwrap().journal;
        assert_eq!((off.enabled, off.snooze_pill, off.snooze_min), (true, false, 15));
        let text = toml::to_string_pretty(&Settings::defaults_for(Platform::Windows)).unwrap();
        assert!(text.contains("evening = \"journal-then-game\"") && text.contains("snooze_pill = true") && !text.contains("games ="), "{text}");
        // Look-away mode fixes the 20 min / 3 s / 20 s rhythm without overwriting custom Standard values.
        let la = parse("[breaks]\nenabled = true\nmode = \"look-away\"\nmini_every_min = 90\nmini_seconds = 60\nlong_enabled = true\nnotice_seconds = 10\n").unwrap().breaks;
        assert_eq!(la.mode, BreakMode::LookAway);
        let lr = la.rules();
        assert_eq!((lr.mode, lr.every, lr.mini_seconds, lr.notice, lr.long_enabled), (BreakMode::LookAway, 1200.0, 20.0, 3.0, false));
        assert_eq!((la.mini_every_min, la.mini_seconds, la.notice_seconds), (90, 60, 10));
    }

    #[test]
    fn the_evening_flow_and_tonights_game_round_trip() {
        // `games = false` from before the flow meant the journal alone, and still does; a written flow wins.
        assert_eq!(parse("[journal]\ngames = false\n").unwrap().journal.evening, EveningFlow::JournalOnly);
        assert_eq!(parse("[journal]\ngames = true\n").unwrap().journal.evening, EveningFlow::JournalThenGame);
        assert_eq!(parse("[journal]\ngames = false\nevening = \"game-only\"\n").unwrap().journal.evening, EveningFlow::GameOnly);
        assert!(parse("[journal]\nevening = \"games\"\n").is_none());
        let s = parse("[journal]\nevening = \"game-then-journal\"\ngame = \"turns\"\n").unwrap();
        assert_eq!(s.journal.evening, EveningFlow::GameThenJournal);
        assert_eq!(s.journal.game, Tonight::Turns);
        // The drills of 0.2.0 are gone; a file that still names them reads on.
        assert_eq!(parse("[journal]\nenabled = true\n[journal.drills]\npool = [\"lexis\"]\nmode = \"pick\"\npick = \"flaw\"\n").unwrap().journal.game, Tonight::Run);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        save(&path, &s, "").unwrap();
        assert_eq!(load(&path), s);
        let labels: std::collections::HashSet<&str> = EveningFlow::ALL.iter().map(|f| f.label()).collect();
        assert_eq!(labels.len(), 4);
    }

    #[test]
    fn snippets_quicklinks_and_hotkeys_tables() {
        let s = parse("expansion = true\n[[snippets]]\ntrigger = \";sig\"\ntext = \"Best, M\"\n[hotkeys]\nleft-half = \"Hyper+Left\"\n").unwrap();
        assert!(s.expansion);
        assert_eq!(s.snippets, vec![crate::snippets::Snippet { trigger: ";sig".into(), text: "Best, M".into() }]);
        assert_eq!(s.hotkeys.get("left-half").map(String::as_str), Some("Hyper+Left"));
        // Untouched lists keep their defaults; an emptied one stays empty.
        assert_eq!(s.quicklinks, crate::quicklinks::defaults());
        assert!(parse("quicklinks = []").unwrap().quicklinks.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        save(&path, &s, "").unwrap();
        assert_eq!(load(&path), s);
    }

    #[test]
    fn home_folder_entries() {
        let home = Path::new("/home/m");
        assert_eq!(expand("~", home), home.join(""));
        assert_eq!(expand("~/Projects", home), home.join("Projects"));
        assert_eq!(expand("~\\Projects", home), home.join("Projects"));
        assert_eq!(expand(" /data ", home), PathBuf::from("/data"));
    }

    #[test]
    fn night_shift_table_defaults_and_round_trip() {
        let d = NightShift::default();
        assert!(!d.enabled && (d.from.as_str(), d.to.as_str(), d.brightness, d.warmth) == ("sunset", "sunrise", 70, 50));
        let s = parse("[night_shift]\nenabled = true\nfrom = \"21:00\"\n").unwrap();
        assert_eq!(s.night_shift, NightShift { enabled: true, from: "21:00".into(), ..d });
        assert_eq!(parse(&toml::to_string_pretty(&s).unwrap()).unwrap(), s);
        assert_eq!((clock(" 7:05"), clock("sunset"), clock("24:00")), (chrono::NaiveTime::from_hms_opt(7, 5, 0), None, None));
    }

    #[test]
    fn sleep_table_defaults_and_round_trip() {
        let d = Sleep::default();
        assert!(!d.enabled && d.after == "23:00" && d.every_min == 15);
        let s = parse("[sleep]\nenabled = true\nafter = \"22:30\"\nevery_min = 20\n").unwrap();
        assert!(s.sleep.enabled && s.sleep.after == "22:30" && s.sleep.every_min == 20);
        // Existing files without [sleep] keep defaults cleanly.
        assert_eq!(parse("glass = 0.8\n").unwrap().sleep, d);
    }
}
