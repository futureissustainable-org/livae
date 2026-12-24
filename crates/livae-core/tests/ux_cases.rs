//! Edge cases from the UI and UX climb of 11.11.2026. Each test is one case: `bad_` reproduced a real failure on the
//! snapshot the climb started from, `guard_` and `control_` protect what worked, `holdout_` was scored only at the end.

use livae_core::journal::{self, Entry, NaiveDate};
use livae_core::{calc, history, settings, snippets};

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn at(date: NaiveDate, h: u32, m: u32) -> chrono::NaiveDateTime {
    date.and_hms_opt(h, m, 0).unwrap()
}

const NOTE: &str = "Shipped the launcher fixes and went for a long walk in the evening, which cleared my head more than expected.";

fn entry(note: &str) -> Entry {
    let mut e = Entry { day: Some(3), note: note.to_string(), ..Entry::default() };
    e.set_habit("Exercise", Some(true));
    e
}

fn save(path: &std::path::Path, entry: &Entry, snoozes: u32, now: chrono::NaiveDateTime) -> std::io::Result<()> {
    journal::save(path, entry, snoozes, journal::day(now), now)
}

// ---- bad: failed on the baseline ----

/// A history file Livae cannot read (a damaged byte) must be kept aside, never left to be overwritten by the next copy.
#[test]
fn bad_unreadable_history_is_kept_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clipboard.json");
    let mut bytes = br#"[{"id":1,"kind":"Text","text":"caf"#.to_vec();
    bytes.push(0xE9); // Latin-1 é: not UTF-8
    bytes.extend_from_slice(br#""}]"#);
    std::fs::write(&path, &bytes).unwrap();
    assert!(history::load(&path).is_empty());
    history::save(&path, &[history::Clip { id: 9, text: "new".into(), ..Default::default() }]).unwrap();
    let kept = std::fs::read(dir.path().join("clipboard.json.bad")).expect("the unreadable history is kept as clipboard.json.bad");
    assert_eq!(kept, bytes);
}

/// A note with a Markdown heading line ("## Tomorrow") must read back whole, and editing that day must leave one
/// entry, with the older days untouched.
#[test]
fn bad_note_with_a_heading_line_survives_an_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Journal.md");
    let (d1, d2) = (day(2026, 11, 10), day(2026, 11, 11));
    save(&path, &entry(NOTE), 0, at(d1, 20, 5)).unwrap();
    let note = format!("{NOTE}\n## Tomorrow\nCall the architect before noon.");
    save(&path, &entry(&note), 0, at(d2, 20, 5)).unwrap();
    let read = journal::parse(&path, d2).unwrap().unwrap();
    assert_eq!(read.note, note);
    assert_eq!(read.habit("Exercise"), Some(true));
    // Edit the day: the body is swapped, nothing of the old body stays behind.
    let mut edited = read.clone();
    edited.day = Some(4);
    save(&path, &edited, 0, at(d2, 21, 0)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("Call the architect").count(), 1, "{text}");
    assert_eq!(text.matches("Exercise: Yes").count(), 2, "{text}");
    assert_eq!(journal::parse(&path, d2).unwrap().unwrap(), edited);
    assert_eq!(journal::parse(&path, d1).unwrap().unwrap().note, NOTE);
    assert_eq!(journal::year(&path, 2026).len(), 2);
}

/// A journal saved with Windows line ends (CRLF) keeps its check-ins: they are answers, not part of the note.
#[test]
fn bad_crlf_journal_keeps_its_habits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Journal.md");
    let lf = format!("# Journal\n\n## 2026-11-10 - 20:05\nDay: 🟢 Great\n{NOTE}\nExercise: Yes\nReading: No\n");
    std::fs::write(&path, lf.replace('\n', "\r\n")).unwrap();
    let e = journal::parse(&path, day(2026, 11, 10)).unwrap().unwrap();
    assert_eq!(e.day, Some(3));
    assert_eq!(e.note, NOTE);
    assert_eq!(e.habits, vec![("Exercise".to_string(), Some(true)), ("Reading".to_string(), Some(false))]);
    assert_eq!(e.legacy_exercise, "");
    assert_eq!(journal::streaks(&path, &["Exercise"], day(2026, 11, 11)), vec![("Exercise".to_string(), 1)]);
}

/// A snippet with a date format chrono cannot read ("{date:%Q}", a typo in settings.toml) must not crash Livae.
#[test]
fn bad_snippet_with_an_unreadable_date_format_does_not_panic() {
    let now = at(day(2026, 11, 11), 1, 2);
    let (text, left) = snippets::render("on {date:%Q} at {time:%H:%M}", now, || None);
    assert_eq!((text.as_str(), left), ("on {date:%Q} at 01:02", 0));
}

/// Division answers as a calculator does: 5/2 is 2.5, not 2.
#[test]
fn bad_calculator_divides_whole_numbers_exactly() {
    assert_eq!(calc::evaluate("5/2").as_deref(), Some("2.5"));
    assert_eq!(calc::evaluate("10/4").as_deref(), Some("2.5"));
    assert_eq!(calc::evaluate("1/3").as_deref(), Some("0.3333333333"));
    assert_eq!(calc::evaluate("7/2*2").as_deref(), Some("7"));
    assert_eq!(calc::evaluate("(1+2)/4").as_deref(), Some("0.75"));
}

/// Pasted text with thousands of nested brackets must not overflow the stack (1 MB: the Windows main thread's).
#[test]
fn bad_calculator_survives_deep_nesting() {
    let q = format!("{}1+1{}", "(".repeat(5000), ")".repeat(5000));
    let t = std::thread::Builder::new().stack_size(1 << 20).spawn(move || calc::evaluate(&q)).unwrap();
    assert_eq!(t.join().unwrap(), None);
}

/// A settings file with a typo is never destroyed by a save made from the app: it is kept as settings.toml.bad.
#[test]
fn bad_settings_with_a_typo_survive_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let mine = "launcher = \"Hyper+Space\"\nglass = dark\n\n[[snippets]]\ntrigger = \";sig\"\ntext = \"Best, M\"\n";
    std::fs::write(&path, mine).unwrap();
    let mut s = settings::load(&path); // the defaults: the file does not parse
    s.paste = false;
    settings::save(&path, &s, "").unwrap();
    assert_eq!(std::fs::read_to_string(dir.path().join("settings.toml.bad")).expect("the unreadable settings are kept"), mine);
    assert!(!settings::load(&path).paste);
}

// ---- guard and control: passed on the baseline and must keep passing ----

#[test]
fn guard_calculator_answers_stay() {
    for (q, a) in [("2+3*4", "14"), ("10/4.0", "2.5"), ("3 × 4", "12"), ("1,5*2", "3"), ("2^10", "1024"), ("7%3", "1"), ("(2+3)*4", "20"), ("8/2", "4"), ("0.1+0.2", "0.3")] {
        assert_eq!(calc::evaluate(q).as_deref(), Some(a), "{q}");
    }
    // Whole numbers stay exact where no division is asked for.
    assert_eq!(calc::evaluate("9007199254740993+1").as_deref(), Some("9007199254740994"));
    for q in ["2024", "notepad", "1/0.0", "1+", "", "   "] {
        assert_eq!(calc::evaluate(q), None, "{q}");
    }
}

#[test]
fn control_division_by_zero_gives_no_answer() {
    assert_eq!(calc::evaluate("1/0"), None);
    assert_eq!(calc::evaluate("5%0"), None);
}

/// The file format is Vesper's, byte for byte, for an ordinary note.
#[test]
fn guard_journal_file_format_stays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Journal.md");
    save(&path, &entry(NOTE), 2, at(day(2026, 11, 10), 20, 5)).unwrap();
    save(&path, &entry(NOTE), 0, at(day(2026, 11, 11), 20, 7)).unwrap();
    let want = format!("# Journal\n\n## 2026-11-11 - 20:07\nDay: 🟢 Great\n{NOTE}\nExercise: Yes\n\n## 2026-11-10 - 20:05   (snoozed 2×)\nDay: 🟢 Great\n{NOTE}\nExercise: Yes\n");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), want);
}

/// Lines that only look like headings are ordinary note text, written as typed.
#[test]
fn control_note_lines_that_are_not_headings_stay_as_typed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Journal.md");
    let note = format!("{NOTE}\n##notes without a space\n# one hash\n#tag and \\ a backslash");
    save(&path, &entry(&note), 0, at(day(2026, 11, 11), 20, 7)).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains(&note));
    assert_eq!(journal::parse(&path, day(2026, 11, 11)).unwrap().unwrap().note, note);
}

#[test]
fn guard_snippet_placeholders_stay() {
    let now = at(day(2026, 11, 11), 1, 2);
    let r = |t: &str| snippets::render(t, now, || Some("copied".into()));
    assert_eq!(r("{date}"), ("11.11.2026".to_string(), 0));
    assert_eq!(r("{date:%A} {time}"), ("Wednesday 01:02".to_string(), 0));
    assert_eq!(r("Hi {cursor}, {clipboard}"), ("Hi , copied".to_string(), 8));
    assert_eq!(r("{name} {unclosed"), ("{name} {unclosed".to_string(), 0));
}

/// A good settings file and a good history never leave a ".bad" copy behind.
#[test]
fn guard_good_files_are_saved_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let mut s = settings::Settings::defaults_for(settings::Platform::Mac);
    settings::save(&path, &s, "# Livae settings.\n\n").unwrap();
    s.paste = false;
    settings::save(&path, &s, "# Livae settings.\n\n").unwrap();
    assert_eq!(settings::load(&path), s);
    let clips = dir.path().join("clipboard.json");
    assert!(history::load(&clips).is_empty()); // no file yet
    history::save(&clips, &[history::Clip { id: 1, text: "a".into(), ..Default::default() }]).unwrap();
    assert_eq!(history::load(&clips).len(), 1);
    let names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert!(names.iter().all(|n| !n.ends_with(".bad") && !n.ends_with(".tmp")), "{names:?}");
}

// ---- holdout: scored only at the end ----

/// Editing a day in a CRLF journal leaves one entry for it, with its answers once.
#[test]
fn holdout_crlf_journal_edit_keeps_one_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Journal.md");
    let lf = format!("# Daily Learnings\n\n## 2026-11-11 - 20:05\nDay: 🟢 Great\n{NOTE}\nExercise: Yes\n\n## 2026-11-10 - 20:01\nDay: 🟡 Decent\n{NOTE}\nExercise: No\n");
    std::fs::write(&path, lf.replace('\n', "\r\n")).unwrap();
    let mut e = journal::parse(&path, day(2026, 11, 11)).unwrap().unwrap();
    e.day = Some(4);
    save(&path, &e, 0, at(day(2026, 11, 11), 22, 0)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# Daily Learnings"), "{text}");
    assert_eq!(text.matches("## 2026-11-11").count(), 1, "{text}");
    assert_eq!(text.matches("Exercise: Yes").count(), 1, "{text}");
    assert_eq!(journal::parse(&path, day(2026, 11, 11)).unwrap().unwrap(), e);
    assert_eq!(journal::parse(&path, day(2026, 11, 10)).unwrap().unwrap().habit("Exercise"), Some(false));
}

#[test]
fn holdout_calculator_mixed_division() {
    assert_eq!(calc::evaluate("2/3*3").as_deref(), Some("2"));
    assert_eq!(calc::evaluate("100/8").as_deref(), Some("12.5"));
    assert_eq!(calc::evaluate("1,5/2").as_deref(), Some("0.75"));
    assert_eq!(calc::evaluate("2^3/4").as_deref(), Some("2"));
}

#[test]
fn holdout_snippet_with_a_lone_percent_does_not_panic() {
    let now = at(day(2026, 11, 11), 1, 2);
    let (text, _) = snippets::render("{time:%H:%M %}", now, || None);
    assert_eq!(text, "{time:%H:%M %}");
}
