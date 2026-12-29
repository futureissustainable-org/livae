//! Command-line flags, the data folder (`%APPDATA%\Livae`, or `LIVAE_DATA` for a `--test` copy) and the settings
//! file, read again when it changes on disk: an edit applies within half a minute, without a restart.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;

use livae_core::gate::Gate;
use livae_core::settings::{self, Settings};
use serde::{Deserialize, Serialize};
use windows::Win32::UI::Shell::{FOLDERID_Profile, FOLDERID_RoamingAppData};

fn args() -> &'static [String] {
    static ARGS: OnceLock<Vec<String>> = OnceLock::new();
    ARGS.get_or_init(|| std::env::args().collect())
}

pub fn flag(name: &str) -> bool {
    args().iter().any(|a| a == name)
}

/// The word after `name` ("--query note" gives "note").
pub fn value(name: &str) -> Option<String> {
    let a = args();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

/// `--test`: a throwaway copy for checks; no shortcuts, no tray icon, no clipboard recording or saving, no
/// single-instance lock (it runs next to the real Livae).
pub fn test_mode() -> bool {
    flag("--test")
}

/// `--test --offscreen`: windows open far outside every monitor and never take the focus.
pub fn offscreen() -> bool {
    test_mode() && flag("--offscreen")
}

/// A `--test` copy's fixture folder (`LIVAE_DATA`), so checks never touch real history.
pub fn fixture() -> Option<PathBuf> {
    std::env::var_os("LIVAE_DATA").filter(|_| test_mode()).map(PathBuf::from)
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).or_else(|| crate::shell::known_folder(&FOLDERID_Profile)).unwrap_or_default()
}

pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = fixture().unwrap_or_else(|| {
            let roaming = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| crate::shell::known_folder(&FOLDERID_RoamingAppData));
            roaming.unwrap_or_else(home).join("Livae")
        });
        if !test_mode() {
            let _ = std::fs::create_dir_all(dir.join("clips"));
        }
        dir
    })
    .clone()
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.toml")
}

pub const HEADER: &str = "# Livae settings. Save the file and Livae applies it within half a minute.\n\
# Shortcuts: Alt+Space, Win+Shift+V, Ctrl+Alt+K ... Hyper+Space works too (Hyper = Ctrl+Alt+Shift, e.g. Caps Lock remapped with AutoHotkey).\n\
# glass: 0 clear to 1 dark. paste: paste the chosen clipboard item into the app in front.\n\
# file_search: extra folders to search besides Desktop, Documents and Downloads (\"~\" is your user folder).\n\
# ignore_apps: programs whose copies are never recorded (the name without .exe).\n\
# results: rows the search shows at once (4 to 15); the clipboard panel is the same size.\n\
# currency: default currency code, e.g. \"EUR\"; empty uses your region.\n\
# expansion: turn typed triggers on or off.\n\
# updates: look for a new version on GitHub when Livae starts and every hour; nothing installs without your click.\n\
# [[snippets]]: trigger and text; {date} {time} {clipboard} {cursor}.\n\
# [[quicklinks]]: name, keyword, url; {query} in the URL becomes your search words.\n\
# [hotkeys]: command id = shortcut, e.g. left-half = \"Hyper+Left\".\n\
# System ids: lock-screen, sleep, displays-off, restart, shut-down, log-out.\n\
# More system ids: empty-trash, dark-mode, night-shift, quit-app, force-quit-app.\n\
# Window ids: left-half, right-half, top-half, bottom-half, maximize, almost-maximize.\n\
# More window ids: center, restore, next-display, left-third, center-third, right-third.\n\
# More window ids: left-two-thirds, right-two-thirds, top-left, top-right, bottom-left, bottom-right.\n\
# [sound]: outputs and inputs = device names, first choice first; whenever a device comes or goes, the first one\n\
#   connected is put in use. eq = true runs [[sound.profiles]] through Equalizer APO (free; tick the output in its Configurator):\n\
#   device = the output's name (empty: every output), bands = 10 dB values 32 Hz to 16 kHz, boost = dB, filters = AutoEq text.\n\
# [windows]: liquid_glass = true draws Liquid Glass (refraction, as on the Mac); false keeps the frosted glass.\n\
# [breaks]: break reminders, off until enabled (minutes, seconds; strict breaks cannot be skipped).\n\
#   mode: \"standard\" (timed breaks with quotes) or \"look-away\" (20 s every 20 min, 3 s warning, no quotes, camera only during breaks).\n\
# [journal]: the evening note; at = \"HH:MM\", file = the Markdown file it is written to (\"~\" is your user folder).\n\
#   [[journal.habits]]: label and key, one table per daily Yes/No (add, rename the label, or delete the table; key is\n\
#   its line name in the journal, so keep it when renaming). snooze_pill = false hides the countdown capsule after a snooze.\n\
#   evening: \"journal-only\", \"journal-then-game\" (Save moves on to tonight's game), \"game-then-journal\" or \"game-only\".\n\
#   game: tonight's game; \"run\" (seven cards from sunrise to nightfall), \"board\" (twenty words, five groups) or \"turns\" (one evening each).\n\
# [sleep]: gentle late-evening sleep nudge; enabled = false until turned on, after = \"23:00\", every_min = 15.\n\
# [night_shift]: a darker, warmer screen at night; enabled = false until turned on. from = \"sunset\" and to = \"sunrise\", or \"HH:MM\";\n\
#   brightness = percent left at full night (50 to 100); warmth = 0 (as by day) to 100 (candlelight). A new look shows for 3 s.\n\
#   Windows lets no colour go under half: at warmth 50 the screen gets no darker than 70, at 0 it goes down to 51.\n\n";

struct Current {
    settings: Settings,
    /// The file's change time when it was read; None when it could not be, so the next check reads it again.
    stamp: Option<SystemTime>,
    windows: Windows,
    /// The `[gate]` and `[windows]` tables as written: Livae never changes them, so a save puts them back as they are.
    tables: String,
}

/// Settings only the PC has, in their own `[windows]` table, which the shared settings leave unread.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Windows {
    /// Liquid Glass on the panels (src/liquid.rs); false: the frosted glass.
    liquid_glass: bool,
}

impl Default for Windows {
    fn default() -> Self {
        Self { liquid_glass: true }
    }
}

/// The two tables this program keeps beside the shared settings.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Tables {
    gate: Gate,
    windows: Windows,
}

thread_local! {
    static CURRENT: RefCell<Current> = RefCell::new(read());
}

/// Liquid Glass is on (`[windows] liquid_glass`, on unless set to false).
pub fn liquid_glass() -> bool {
    CURRENT.with_borrow(|c| c.windows.liquid_glass)
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(settings_path()).and_then(|m| m.modified()).ok()
}

fn read() -> Current {
    let now = stamp();
    let text = std::fs::read_to_string(settings_path());
    // A file that cannot be read this moment (another program holds it) has no stamp: `reload` tries it again before
    // anything is saved, or the next change would save the defaults over it.
    let stamp = now.filter(|_| text.is_ok());
    let text = text.unwrap_or_default();
    let (settings, windows, tables) = parse(&text).unwrap_or_else(|| salvage(&text, ""));
    Current { settings, stamp, windows, tables }
}

/// The settings file is there and does not parse, so Livae runs on the settings from before, or the defaults: the
/// tray menu says so under what needs you (Mateus, 11.11.2026). Checked again only when the file changes.
pub fn broken() -> bool {
    thread_local! { static SEEN: std::cell::Cell<Option<(Option<SystemTime>, bool)>> = const { std::cell::Cell::new(None) }; }
    let now = stamp();
    if let Some((_, bad)) = SEEN.with(|s| s.get()).filter(|(at, _)| *at == now) {
        return bad;
    }
    let bad = std::fs::read_to_string(settings_path()).is_ok_and(|t| !t.trim().is_empty() && parse(&t).is_none());
    SEEN.with(|s| s.set(Some((now, bad))));
    bad
}

/// First start: write the defaults so there is a file to edit.
pub fn ensure_file() {
    if !test_mode() && !settings_path().exists() {
        let _ = save(&Settings::default(), &toml::to_string(&Tables::default()).unwrap_or_default());
    }
}

/// Look at the settings without copying them. `f` may read settings too, but not change them.
pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
    CURRENT.with_borrow(|c| f(&c.settings))
}

pub fn get() -> Settings {
    with(Settings::clone)
}

/// Change the settings and save them (a `--test` copy keeps the change in memory only).
/// Reloads any newer external edit from disk first so slow idle polling never clobbers hand edits,
/// returning `(before_in_memory, after_saved)` so callers can propagate every changed subsystem.
pub fn update(f: impl FnOnce(&mut Settings)) -> (Settings, Settings) {
    let before = get();
    if !test_mode() {
        let _ = reload();
    }
    let mut s = get();
    f(&mut s);
    // A file that is there and still could not be read is not written over: nobody knows what it holds. The next check
    // reads it, and what it says counts.
    let now = stamp();
    let unread = now.is_some() && CURRENT.with_borrow(|c| c.stamp) != now;
    if !test_mode() && !unread {
        let _ = save(&s, &CURRENT.with_borrow(|c| c.tables.clone()));
        CURRENT.with_borrow_mut(|c| c.stamp = stamp());
    }
    CURRENT.with_borrow_mut(|c| c.settings = s.clone());
    (before, s)
}

/// Read the file again if it changed on disk. Returns (before, after) when the settings differ.
pub fn reload() -> Option<(Settings, Settings)> {
    let now = stamp();
    CURRENT.with_borrow_mut(|cur| {
        if cur.stamp == now {
            return None;
        }
        // A file that cannot be read this moment (another program holds it, or it is being replaced) keeps the
        // settings in use and is read again at the next check: the defaults here would be saved by the next change.
        let Ok(text) = std::fs::read_to_string(settings_path()) else { return None };
        cur.stamp = now;
        let read = parse(&text);
        let whole = read.is_some();
        let (fresh, windows, tables) = read.unwrap_or_else(|| salvage(&text, &cur.tables));
        (cur.windows, cur.tables) = (windows, tables);
        // A half-edited file that does not parse keeps the settings in use; the next good save applies.
        if !whole || fresh == cur.settings {
            return None;
        }
        Some((std::mem::replace(&mut cur.settings, fresh.clone()), fresh))
    })
}

/// Folders the file search walks: Desktop, Documents and Downloads plus the `file_search` entries, without
/// missing folders, repeats, or folders inside another one. A fixture copy uses only its settings' folders.
pub fn search_roots(s: &Settings) -> Vec<PathBuf> {
    let mut roots = if fixture().is_some() { Vec::new() } else { crate::shell::user_folders() };
    roots.extend(s.file_search.iter().map(|e| settings::expand(e, &home())));
    roots.retain(|p| p.is_dir());
    let key = |p: &PathBuf| p.to_string_lossy().to_lowercase().trim_end_matches(['\\', '/']).to_string();
    let keys: Vec<String> = roots.iter().map(key).collect();
    roots
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let k = &keys[*i];
            !keys.iter().enumerate().any(|(j, o)| (j < *i && o == k) || (o != k && k.starts_with(&format!("{o}\\"))))
        })
        .map(|(_, p)| p.clone())
        .collect()
}

/// Save the shared settings, then the two tables as they were written.
fn save(s: &Settings, tables: &str) -> std::io::Result<()> {
    let path = settings_path();
    let body = toml::to_string_pretty(s).map_err(std::io::Error::other)?;
    // A file that did not parse (Livae is running on the settings from before, or the defaults) is kept aside.
    settings::keep_aside(&path, |t| parse(t).is_some());
    livae_core::write_atomic(&path, format!("{HEADER}{body}\n{tables}").as_bytes())
}

/// A settings file: the shared settings, the PC's own, and the text of the two tables a save must keep. None when any
/// of it does not parse; a `[windows]` value of another kind only counts as unset.
fn parse(text: &str) -> Option<(Settings, Windows, String)> {
    livae_core::gate::parse(text)?;
    let windows = toml::from_str::<Tables>(text.trim_start_matches('\u{feff}')).map(|t| t.windows).unwrap_or_default();
    Some((settings::parse(text)?, windows, own_tables(text, &[GATE, WINDOWS].concat())))
}

/// What a file with an error in it still gives: each of the two tables that reads on its own, else the one from
/// `before`. A save must not lose either.
fn salvage(text: &str, before: &str) -> (Settings, Windows, String) {
    let mut kept = String::new();
    for table in [GATE, WINDOWS] {
        let fresh = Some(own_tables(text, table)).filter(|t| !t.is_empty() && parse(t).is_some());
        kept.push_str(&fresh.unwrap_or_else(|| own_tables(before, table)));
        if !kept.is_empty() && !kept.ends_with('\n') {
            kept.push('\n');
        }
    }
    parse(&kept).unwrap_or_default()
}

/// The headers of the two tables, without spaces and quotes.
const GATE: &[&str] = &["[gate]", "[[gate.sites]]"];
const WINDOWS: &[&str] = &["[windows]"];

/// The tables under `headers` as they were written in a settings file, comments and blank lines included.
fn own_tables(text: &str, headers: &[&str]) -> String {
    let (mut kept, mut ours) = (String::new(), false);
    for statement in statements(text.trim_start_matches('\u{feff}')) {
        let t = statement.trim_start();
        if t.starts_with('[') {
            let header = t.split('#').next().unwrap_or_default();
            let header: String = header.chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect();
            ours = headers.contains(&header.as_str());
        }
        if ours {
            kept.push_str(statement);
        }
    }
    kept
}

/// Complete TOML statements, each with its comments and line breaks: a value may run over several lines. This only finds
/// where each one ends. In a text that does not parse, a quote left open ends with its line, as TOML has it.
fn statements(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let (mut start, mut i, mut depth) = (0, 0, 0i32);
    let (mut quote, mut triple, mut comment) = (0u8, false, false);
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if comment {
            if c == b'\n' {
                comment = false;
            }
        } else if quote != 0 {
            if quote == b'"' && c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'\n' && !triple {
                quote = 0;
            } else if c == quote {
                if triple {
                    if b.get(i..i + 3) == Some(&[quote; 3]) {
                        quote = 0;
                        i += 3;
                        continue;
                    }
                } else {
                    quote = 0;
                }
            }
        } else {
            match c {
                b'#' => comment = true,
                b'"' | b'\'' => {
                    quote = c;
                    triple = b.get(i..i + 3) == Some(&[c; 3]);
                    if triple {
                        i += 3;
                        continue;
                    }
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = (depth - 1).max(0),
                _ => {}
            }
        }
        if c == b'\n' && quote == 0 && depth == 0 {
            out.push(&text[start..=i]);
            start = i + 1;
        }
        i += 1;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// A test copy records actions instead of running them.
pub fn log_action(text: &str) {
    use std::io::Write;
    if test_mode() && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("actions.log")) {
        let _ = writeln!(file, "{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_and_windows_tables_are_kept_as_written() {
        let gate = "[ gate ] # for Zen\npass_minutes = 27\n\n[[gate.sites]]\nid = 'reading'\nlabel = '''Read\n[not.a.table]\nmore'''\ndomains = [\n 'example.com', # comment\n 'example.org',\n]\nseconds = 31\nstep = 7\n\n";
        let windows = "[windows]\nliquid_glass = false # frosted\n";
        let text = format!("\u{feff}glass = 0.7\n{gate}[journal]\nenabled = true\n\n{windows}");
        let (settings, own, tables) = parse(&text).unwrap();
        assert!(settings.glass == 0.7 && settings.journal.enabled && !own.liquid_glass);
        assert_eq!(tables, format!("{gate}{windows}"));
        assert_eq!(livae_core::gate::parse(&tables), livae_core::gate::parse(&text));
        // What a save writes reads back the same, however often it is saved.
        let saved = format!("{HEADER}{}\n{tables}", toml::to_string_pretty(&settings).unwrap());
        assert_eq!(parse(&saved).unwrap(), (settings, own, tables));
    }

    #[test]
    fn defaults_and_errors() {
        let first = toml::to_string(&Tables::default()).unwrap();
        assert!(first.contains("domains = [\"twitter.com\", \"x.com\"]") && first.contains("[windows]\nliquid_glass = true"), "{first}");
        assert_eq!(parse(&first).unwrap(), (Settings::default(), Windows::default(), first.clone()));
        assert!(parse("glass = 0.7\n").is_some_and(|(_, w, t)| w.liquid_glass && t.is_empty()));
        // A gate that does not parse is an error in the file; an odd `[windows]` value is only not set.
        for bad in ["[gate]\npass_minutes = -1\n", "[gate]\npass_minutes = 4294967296\n", "[[gate.sites]]\nid = 'missing-fields'\n", "[[gate.sites]]\n"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(parse("[windows]\nliquid_glass = 'no'\n").is_some_and(|(_, w, _)| w.liquid_glass));
    }

    #[test]
    fn an_error_in_the_file_costs_neither_table() {
        let gate = "[gate]\npass_minutes = 27\n";
        let windows = "[windows]\nliquid_glass = false # frosted\n";
        // A typo elsewhere, an open quote and a stray bracket among them, leaves both as written.
        for typo in ["glass = dark\n", "glass = dark's\n", "glass = 0.7]\n"] {
            let text = format!("{typo}{gate}\n{windows}");
            assert!(parse(&text).is_none(), "{typo}");
            let (settings, own, tables) = salvage(&text, "");
            assert_eq!((settings, own.liquid_glass, tables), (Settings::default(), false, format!("{gate}\n{windows}")), "{typo}");
        }
        // An error in one table takes the other's text from the file, and its own from before.
        let text = format!("[gate]\npass_minutes = -1\n{windows}");
        assert_eq!(salvage(&text, "").2, windows);
        assert_eq!(salvage(&text, gate).2, format!("{gate}{windows}"));
        // The last line of a file may have no line break.
        assert_eq!(salvage(&format!("glass = dark\n{windows}[gate]\npass_minutes = 27"), "").2, format!("{gate}{windows}"));
    }
}
