//! Livae for Zen (the browser add-on) reads its sites, waits and quotes from Livae through Firefox native messaging. The
//! browser starts Livae's own program with the host manifest's path and the add-on's id as arguments; it answers on
//! stdin and stdout, then exits without starting the app. Sites and waits are the settings' `[gate]` table.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::breaks::Quote;

pub const HOST: &str = "com.mateus.livae";
/// The add-on's id, and the ids it had before the rename (installed copies keep calling with them).
pub const ADDONS: [&str; 3] = ["livae-for-zen@livae", "zen-gate@livae", "zen-gate@god.local"];
/// The longest request read, in bytes. The add-on's are a few dozen.
const LONGEST: usize = 1 << 20;

/// A pause before a site: `seconds` the first time each day, `step` more for every pass that day.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GateSite {
    pub id: String,
    pub label: String,
    pub domains: Vec<String>,
    pub seconds: u32,
    pub step: u32,
}

/// The add-on's own defaults (its config.js, 31.10.2026).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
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

/// The `[gate]` table in the text of a settings file. None when the file does not parse, here or anywhere else in it.
pub fn parse(text: &str) -> Option<Gate> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        gate: Gate,
    }
    crate::settings::parse(text)?;
    toml::from_str::<File>(text.trim_start_matches('\u{feff}')).ok().map(|f| f.gate)
}

/// The sites and waits saved in `settings`: the defaults when there is no file yet, None when it cannot be read or does
/// not parse.
pub fn saved(settings: &Path) -> Option<Gate> {
    match std::fs::read_to_string(settings) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(Gate::default()),
        Err(_) => None,
    }
}

/// True when the browser started this program as the native messaging host.
pub fn is_host_call() -> bool {
    calls_host(std::env::args().skip(1))
}

fn calls_host(mut args: impl Iterator<Item = String>) -> bool {
    let manifest = format!("{HOST}.json");
    args.any(|a| ADDONS.contains(&a.as_str()) || a.ends_with(&manifest))
}

/// The host manifest Firefox and Zen look up, for the program at `exe`.
pub fn manifest(exe: &Path) -> String {
    let manifest = json!({
        "name": HOST,
        "description": "Livae: Livae for Zen sites, waits and quotes",
        "path": exe.to_string_lossy(),
        "type": "stdio",
        "allowed_extensions": ADDONS,
    });
    serde_json::to_string_pretty(&manifest).unwrap_or_default()
}

/// The answer to one request. Without a `gate` (the settings file has an error) it is an error too: the add-on then
/// keeps the sites it has, where the default ones would replace them.
fn reply(request: &[u8], gate: impl FnOnce() -> Option<Gate>, quotes: impl FnOnce() -> Vec<Quote>) -> Value {
    let ask: Value = serde_json::from_slice(request).unwrap_or_default();
    if ask.get("get").and_then(Value::as_str) != Some("gate") {
        return json!({ "error": "unknown request" });
    }
    let Some(gate) = gate() else { return json!({ "error": "the settings file has an error" }) };
    let quotes: Vec<Value> = quotes().into_iter().map(|q| json!({ "text": q.text, "author": q.author.unwrap_or_default() })).collect();
    json!({ "version": 1, "pass_minutes": gate.pass_minutes, "sites": gate.sites, "quotes": quotes })
}

/// Answer the browser until it closes the pipe, from the settings file and `quotes.md` (the quotes the breaks show).
pub fn serve(settings: &Path, quotes: &Path) {
    let _ = answer(std::io::stdin().lock(), std::io::stdout().lock(), || saved(settings), || crate::breaks::load_quotes(quotes));
}

/// Each message is a 4-byte little-endian length, then that much UTF-8 JSON. Ends with the input, or at a message that
/// is too long, cut off, or cannot be answered.
fn answer(mut input: impl Read, mut output: impl Write, gate: impl Fn() -> Option<Gate>, quotes: impl Fn() -> Vec<Quote>) -> std::io::Result<()> {
    let mut len = [0u8; 4];
    loop {
        input.read_exact(&mut len)?;
        let n = u32::from_le_bytes(len) as usize;
        if n > LONGEST {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut request = vec![0u8; n];
        input.read_exact(&mut request)?;
        let out = reply(&request, &gate, &quotes).to_string();
        output.write_all(&(out.len() as u32).to_le_bytes())?;
        output.write_all(out.as_bytes())?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote() -> Vec<Quote> {
        vec![Quote { text: "Line one\n\"two\"".into(), author: None }]
    }

    fn ask(request: &str, gate: Option<Gate>) -> Value {
        reply(request.as_bytes(), || gate, quote)
    }

    #[test]
    fn only_a_valid_request_for_the_gate_is_answered() {
        for request in [r#"{"get":"gate"}"#, r#" { "get" : "g\u0061te", "extra": [null, true, -2.5e+3, {"x":"\ud83d\ude00"}] } "#] {
            let answer = ask(request, Some(Gate::default()));
            assert_eq!((answer["version"].as_u64(), answer["pass_minutes"].as_u64(), answer["sites"].as_array().map(Vec::len)), (Some(1), Some(15), Some(4)), "{request}");
            assert_eq!(answer["sites"][0], json!({ "id": "x", "label": "X", "domains": ["twitter.com", "x.com"], "seconds": 20, "step": 5 }));
            assert_eq!(answer["quotes"][0], json!({ "text": "Line one\n\"two\"", "author": "" }));
        }
        for request in [
            r#"{"nested":{"get":"gate"}}"#,
            r#"{"get":"g ate"}"#,
            r#"{"get":"gate",}"#,
            r#"{"get":"gate"}junk"#,
            r#"{"get":"gate","n":01}"#,
            r#"{"get":"gate","s":"\ud800"}"#,
            "",
        ] {
            assert_eq!(ask(request, Some(Gate::default())), json!({ "error": "unknown request" }), "{request}");
        }
    }

    #[test]
    fn a_settings_file_with_an_error_never_gives_the_default_sites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        assert_eq!(saved(&path), Some(Gate::default()), "no file yet: the defaults");
        let mine = "\u{feff}glass = 0.7\r\n[gate]\r\npass_minutes = 27\r\n\r\n[[gate.sites]]\r\nid = 'reading'\r\nlabel = 'Read' # mine\r\ndomains = [\r\n 'example.com',\r\n]\r\nseconds = 31\r\nstep = 7\r\n";
        std::fs::write(&path, mine).unwrap();
        let site = GateSite { id: "reading".into(), label: "Read".into(), domains: vec!["example.com".into()], seconds: 31, step: 7 };
        assert_eq!(saved(&path), Some(Gate { pass_minutes: 27, sites: vec![site] }));
        // A typo in the table, in another setting, or bytes that are no text: an error each time.
        for bad in [mine.replace("seconds = 31", "seconds = "), mine.replace("0.7", "dark"), mine.replace("step = 7", "")] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(saved(&path), None);
        }
        std::fs::write(&path, b"glass = 0.7 # \xff").unwrap();
        assert_eq!(saved(&path), None);
        let answer = ask(r#"{"get":"gate"}"#, None);
        assert!(answer["error"].is_string() && answer["sites"].is_null() && answer["quotes"].is_null(), "{answer}");
    }

    #[test]
    fn an_empty_site_list_stays_empty() {
        let none = parse("[gate]\nsites = []\n").unwrap();
        assert_eq!((none.pass_minutes, none.sites.len()), (15, 0));
        assert_eq!(ask(r#"{"get":"gate"}"#, Some(none.clone()))["sites"], json!([]));
        // The table as an app writes it reads back the same; a file without one has the defaults.
        #[derive(Serialize)]
        struct File {
            gate: Gate,
        }
        for gate in [none, Gate::default()] {
            assert_eq!(parse(&toml::to_string_pretty(&File { gate: gate.clone() }).unwrap()), Some(gate));
        }
        assert_eq!(parse("glass = 0.7\n"), Some(Gate::default()));
        assert_eq!(parse("[gate]\npass_minutes = -1\n"), None);
    }

    #[test]
    fn messages_are_framed_and_the_browsers_call_is_known() {
        let framed = |text: &str| [&(text.len() as u32).to_le_bytes()[..], text.as_bytes()].concat();
        let input = [framed(r#"{"get":"gate"}"#), framed("{}"), vec![9, 0, 0, 0, b'{']].concat();
        let mut out = Vec::new();
        assert!(answer(&input[..], &mut out, || Some(Gate::default()), quote).is_err(), "a message cut off ends it");
        let first = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        assert!(serde_json::from_slice::<Value>(&out[4..4 + first]).unwrap()["sites"].is_array());
        assert_eq!(out[4 + first..], framed(r#"{"error":"unknown request"}"#)[..]);
        let mut out = Vec::new();
        assert!(answer(&[0, 0, 0, 1][..], &mut out, || None, quote).is_err() && out.is_empty(), "too long to be the add-on's");

        let called = |args: &[&str]| calls_host(args.iter().map(|a| a.to_string()));
        assert!(called(&[r"C:\Users\m\AppData\Roaming\Livae\com.mateus.livae.json", "livae-for-zen@livae"]));
        assert!(called(&["zen-gate@god.local"]));
        assert!(!called(&["--show"]) && !called(&[]));
        let manifest: Value = serde_json::from_str(&manifest(Path::new(r"C:\Program Files\Livae\livae.exe"))).unwrap();
        assert_eq!((manifest["name"].as_str(), manifest["path"].as_str()), (Some(HOST), Some(r"C:\Program Files\Livae\livae.exe")));
    }
}
