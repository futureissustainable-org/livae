//! Command-line flags, the data folder (`%APPDATA%\Livae`, or `LIVAE_DATA` for a `--test` copy) and the settings
//! file, read again whenever it changes on disk so an edit applies within seconds, without a restart.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;

use livae_core::settings::{self, Settings};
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

pub const HEADER: &str = "# Livae settings. Save the file and Livae applies it within a few seconds.\n\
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
# More system ids: empty-trash, dark-mode, quit-app, force-quit-app.\n\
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
#   evening: \"journal-only\", \"journal-then-game\" (Save moves on to today's drill), \"game-then-journal\" or \"game-only\".\n\
# [journal.drills]: pool = the drills today's is dealt from: sharp, flaw, dial, verdict, digits, groups, lexis, pulse,\n\
#   chrono, trivia. mode = \"random\" (one of the pool each day, none twice before the pool is used up) or \"pick\" (always pick = \"id\").\n\
# [sleep]: gentle late-evening sleep nudge; enabled = false until turned on, after = \"23:00\", every_min = 15.\n\n";

struct Current {
    settings: Settings,
    stamp: Option<SystemTime>,
    gate: Gate,
    gate_text: String,
    windows: Windows,
    windows_text: String,
}

/// Settings only the PC has, in their own `[windows]` table: the shared settings never read it, and saving keeps it
/// as written (like the gate).
#[derive(Clone, Debug, PartialEq)]
pub struct Windows {
    /// Liquid Glass on the panels (src/liquid.rs); false: the frosted glass.
    pub liquid_glass: bool,
}

impl Default for Windows {
    fn default() -> Self {
        Self { liquid_glass: true }
    }
}

impl Windows {
    fn toml(&self) -> String {
        format!("[windows]\nliquid_glass = {}\n", self.liquid_glass)
    }
}

/// The `[windows]` table of a settings file and its text as written.
fn windows_table(text: &str) -> (Windows, String) {
    let (mut windows, mut raw, mut table) = (Windows::default(), String::new(), String::new());
    for statement in statements(text.trim_start_matches('\u{feff}')) {
        let t = statement.trim();
        if t.starts_with('[') {
            let header = t.split('#').next().unwrap_or_default();
            table = header.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect();
        }
        if table != "[windows]" {
            continue;
        }
        raw.push_str(statement);
        if let Some((key, value)) = t.split_once('=')
            && key.trim().trim_matches(['"', '\'']) == "liquid_glass"
        {
            match value.split('#').next().unwrap_or_default().trim() {
                "true" => windows.liquid_glass = true,
                "false" => windows.liquid_glass = false,
                _ => {}
            }
        }
    }
    (windows, raw)
}

/// Liquid Glass is on (`[windows] liquid_glass`, on unless set to false).
pub fn liquid_glass() -> bool {
    CURRENT.with(|c| c.borrow_mut().get_or_insert_with(read).windows.liquid_glass)
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(settings_path()).and_then(|m| m.modified()).ok()
}

fn read() -> Current {
    let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
    let (settings, gate, gate_text) = parse(&text).unwrap_or_default();
    let (windows, windows_text) = windows_table(&text);
    Current { settings, gate, gate_text, windows, windows_text, stamp: stamp() }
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
        let _ = save(&Settings::default(), &Gate::default().toml(), &Windows::default().toml());
    }
}

pub fn get() -> Settings {
    CURRENT.with(|c| c.borrow_mut().get_or_insert_with(read).settings.clone())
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
    if !test_mode() {
        let (gate_text, windows_text) = CURRENT.with(|c| c.borrow().as_ref().map(|c| (c.gate_text.clone(), c.windows_text.clone()))).unwrap_or_default();
        let _ = save(&s, &gate_text, &windows_text);
    }
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let cur = c.get_or_insert_with(read);
        cur.settings = s.clone();
        cur.stamp = stamp();
    });
    (before, s)
}

/// Read the file again if it changed on disk. Returns (before, after) when the settings differ.
pub fn reload() -> Option<(Settings, Settings)> {
    let now = stamp();
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let cur = c.get_or_insert_with(read);
        if cur.stamp == now {
            return None;
        }
        // A file that cannot be read this moment (another program holds it, or it is being replaced) keeps the
        // settings in use and is read again at the next check: the defaults here would be saved by the next change.
        let Ok(text) = std::fs::read_to_string(settings_path()) else { return None };
        cur.stamp = now;
        // A half-edited file that does not parse keeps the settings in use; the next good save applies.
        let (fresh, gate, gate_text) = parse(&text)?;
        let (windows, windows_text) = windows_table(&text);
        cur.gate = gate;
        cur.gate_text = gate_text;
        cur.windows = windows;
        cur.windows_text = windows_text;
        if fresh == cur.settings {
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

/// Gate stays local until the shared settings own it; Cargo and core are outside this port's scope.
#[derive(Clone, Debug, PartialEq)]
pub struct GateSite {
    pub id: String,
    pub label: String,
    pub domains: Vec<String>,
    pub seconds: u32,
    pub step: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gate {
    pub pass_minutes: u32,
    pub sites: Vec<GateSite>,
}

impl Default for Gate {
    fn default() -> Self {
        let site = |id: &str, label: &str, domains: &[&str], seconds, step| GateSite {
            id: id.into(),
            label: label.into(),
            domains: domains.iter().map(|d| d.to_string()).collect(),
            seconds,
            step,
        };
        Self {
            pass_minutes: 15,
            sites: vec![
                site("x", "X", &["twitter.com", "x.com"], 20, 5),
                site("reddit", "Reddit", &["reddit.com"], 20, 5),
                site("youtube", "YouTube", &["youtube.com"], 5, 0),
                site("instagram", "Instagram", &["instagram.com"], 5, 0),
            ],
        }
    }
}

impl Gate {
    fn toml(&self) -> String {
        let mut text = format!("[gate]\npass_minutes = {}\n", self.pass_minutes);
        for s in &self.sites {
            // JSON basic strings are also TOML basic strings for these built-in values.
            let domains = s.domains.iter().map(|d| crate::gate::quote(d)).collect::<Vec<_>>().join(", ");
            text.push_str(&format!(
                "\n[[gate.sites]]\nid = {}\nlabel = {}\ndomains = [{domains}]\nseconds = {}\nstep = {}\n",
                crate::gate::quote(&s.id),
                crate::gate::quote(&s.label),
                s.seconds,
                s.step
            ));
        }
        text
    }
}

pub fn gate() -> Gate {
    CURRENT.with(|c| c.borrow_mut().get_or_insert_with(read).gate.clone())
}

/// Keep Gate intact when an existing journal control saves shared settings. Stage the shared serializer's
/// output before replacing the real file, so a failed write cannot discard Gate.
fn save(s: &Settings, gate: &str, windows: &str) -> std::io::Result<()> {
    let path = settings_path();
    let stage = path.with_extension("toml.livae-stage");
    let result = (|| {
        settings::save(&stage, s, HEADER)?;
        let mut text = std::fs::read_to_string(&stage)?;
        text.push('\n');
        text.push_str(gate);
        if !windows.is_empty() {
            text.push('\n');
            text.push_str(windows);
        }
        // A file that did not parse (Livae is running on the settings from before, or the defaults) is kept aside.
        settings::keep_aside(&path, |t| parse(t).is_some());
        livae_core::write_atomic(&path, text.as_bytes())
    })();
    let _ = std::fs::remove_file(stage);
    result
}

/// Complete TOML statements, retaining multiline strings, arrays and comments. The core parser validates
/// syntax; this scanner only identifies the Gate tables and assignments for projection onto shared types.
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
            if c == quote {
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
                b']' | b'}' => depth -= 1,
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

fn parse(text: &str) -> Option<(Settings, Gate, String)> {
    let settings = settings::parse(text)?;
    let mut gate = Gate::default();
    let mut raw = String::new();
    let (mut table, mut site) = (String::new(), Vec::new());
    let mut sites: Vec<Vec<&str>> = Vec::new();
    let mut pass = None;
    let mut saw_site = false;
    for statement in statements(text.trim_start_matches('\u{feff}')) {
        let t = statement.trim();
        if t.starts_with('[') {
            let header = t.split('#').next()?.trim();
            table = header.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect();
            if table == "[[gate.sites]]" {
                if saw_site {
                    sites.push(std::mem::take(&mut site));
                }
                saw_site = true;
            }
        }
        if table == "[gate]" || table == "[[gate.sites]]" {
            raw.push_str(statement);
            if table == "[gate]" {
                if let Some((key, value)) = t.split_once('=')
                    && key.trim().trim_matches(['"', '\'']) == "pass_minutes" {
                        pass = Some(u32::try_from(settings::parse(&format!("history = {value}"))?.history).ok()?);
                    }
            } else if !t.starts_with('[') {
                site.push(statement);
            }
        }
    }
    if saw_site {
        sites.push(site);
    }
    if let Some(n) = pass {
        gate.pass_minutes = n;
    }
    if !sites.is_empty() {
        let mut parsed = Vec::new();
        for fields in sites {
            let mut projected = String::new();
            let mut step = None;
            let (mut id, mut label, mut domains, mut seconds) = (false, false, false, false);
            for field in fields {
                let Some((key, value)) = field.trim().split_once('=') else {
                    continue;
                };
                let key = key.trim().trim_matches(['"', '\'']);
                let to = match key {
                    "id" => {
                        id = true;
                        "launcher"
                    }
                    "label" => {
                        label = true;
                        "clipboard"
                    }
                    "domains" => {
                        domains = true;
                        "file_search"
                    }
                    "seconds" => {
                        seconds = true;
                        "history"
                    }
                    "step" => {
                        step = Some(u32::try_from(settings::parse(&format!("history = {value}"))?.history).ok()?);
                        continue;
                    }
                    _ => continue,
                };
                projected.push_str(&format!("{to} = {value}\n"));
            }
            if !(id && label && domains && seconds) {
                return None;
            }
            let s = settings::parse(&projected)?;
            parsed.push(GateSite { id: s.launcher, label: s.clipboard, domains: s.file_search, seconds: u32::try_from(s.history).ok()?, step: step? });
        }
        gate.sites = parsed;
    } else if raw.lines().any(|l| l.trim().starts_with("sites")) {
        // The Mac serializes an explicitly empty list as sites = [].
        let projected = raw.replace("[gate]", "").replace("sites", "file_search");
        if settings::parse(&projected)?.file_search.is_empty() {
            gate.sites.clear();
        }
    }
    Some((settings, gate, raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_gate_tables_preserve_custom_sites_and_multiline_values() {
        let text = "\u{feff}glass = 0.7\n[gate]\npass_minutes = 27\n\n[[gate.sites]]\nid = 'reading'\nlabel = '''Read\n[not.a.table]\nmore'''\ndomains = [\n 'example.com', # comment\n 'example.org',\n]\nseconds = 31\nstep = 7\n\n[journal]\nenabled = false\n";
        let (settings, gate, raw) = parse(text).unwrap();
        assert_eq!(settings.glass, 0.7);
        assert_eq!(gate.pass_minutes, 27);
        assert_eq!(gate.sites.len(), 1);
        assert_eq!(
            gate.sites[0],
            GateSite {
                id: "reading".into(),
                label: "Read\n[not.a.table]\nmore".into(),
                domains: vec!["example.com".into(), "example.org".into()],
                seconds: 31,
                step: 7,
            }
        );
        assert_eq!(parse(&raw).unwrap().1, gate);
        assert!(!raw.contains("[journal]"));
        assert!(parse("[gate]\npass_minutes = -1\n").is_none());
        assert!(parse("[gate]\npass_minutes = 4294967296\n").is_none());
        assert!(parse("[[gate.sites]]\nid = 'missing-fields'\n").is_none());
        assert!(parse("[[gate.sites]]\n").is_none());
        assert!(parse("[gate]\nsites = []\n").unwrap().1.sites.is_empty());
        let defaults = Gate::default();
        assert_eq!(parse(&defaults.toml()).unwrap().1, defaults);
    }

    #[test]
    fn windows_table_is_read_and_kept_as_written() {
        let text = "glass = 0.7\n[windows]\nliquid_glass = false # frosted\n\n[journal]\nenabled = true\n";
        let (w, raw) = windows_table(text);
        assert!(!w.liquid_glass);
        assert!(raw.contains("liquid_glass = false # frosted") && !raw.contains("[journal]"));
        assert_eq!(windows_table(&raw).0, w, "saving appends the table as written");
        assert!(windows_table("glass = 0.7\n").0.liquid_glass, "on when the table is missing");
        assert_eq!(windows_table(&Windows::default().toml()).0, Windows::default());
    }
}

/// A test copy records actions instead of running them.
pub fn log_action(text: &str) {
    use std::io::Write;
    if test_mode() && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("actions.log")) {
        let _ = writeln!(file, "{text}");
    }
}
