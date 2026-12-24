//! What was played: `games-state.json` next to the settings. The journal file never hears of the games (it stays
//! Vesper's format). Every answered card is kept as it is answered, so a half-played run goes on where it stopped.
//!
//! ```json
//! { "days": { "2026-12-24": { "run": "5/7", "board": "4/5", "evening": "played" } },
//!   "rounds": [{ "day": "2026-12-24", "game": "run", "q": "1", "sure": 80, "ok": true }] }
//! ```

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::run::{self, Told};

/// The file's name inside the app's data folder.
pub const FILE: &str = "games-state.json";
/// A day's entry for how the evening's game ended ("played" or "skipped"): no game has this id.
const EVENING: &str = "evening";
/// Days kept: enough for a year's look back, small enough to read on every open.
const KEEP_DAYS: i64 = 400;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamesState {
    /// Day ("2026-12-01") to game id to its short result.
    pub days: BTreeMap<String, BTreeMap<String, String>>,
    /// Every answered card, oldest first. Files from before 0.3.0 hold the older drills' rounds here too.
    pub rounds: Vec<Round>,
}

/// One answered card.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Round {
    /// "2026-12-24".
    pub day: String,
    /// The game's id ("run").
    pub game: String,
    /// The card's place in the run, from 1.
    pub q: String,
    /// How sure the answer was, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sure: Option<u8>,
    pub ok: bool,
    /// What else a round from before 0.3.0 says (its points, its day): written back as it was.
    #[serde(flatten)]
    pub older: BTreeMap<String, serde_json::Value>,
}

pub(super) fn key(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

impl GamesState {
    /// The saved state; a missing or unreadable file reads as nothing played.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
    }

    /// Written to a copy that is then swapped in, so a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string(self).map_err(io::Error::other)?;
        crate::write_atomic(path, format!("{text}\n").as_bytes())
    }

    pub fn result(&self, date: NaiveDate, game: &str) -> Option<&str> {
        self.days.get(&key(date)).and_then(|d| d.get(game)).map(String::as_str)
    }

    /// The day's first finish counts, as in any daily puzzle: playing again does not change it. True when stored.
    pub fn set(&mut self, date: NaiveDate, game: &str, result: &str) -> bool {
        let day = self.days.entry(key(date)).or_default();
        if day.contains_key(game) {
            return false;
        }
        day.insert(game.to_string(), result.to_string());
        true
    }

    /// How the evening's game of `date` ended: "played" or "skipped"; None until it has.
    pub fn evening(&self, date: NaiveDate) -> Option<&str> {
        self.result(date, EVENING)
    }

    /// The cards of `date`'s run answered so far, in their order.
    pub fn run(&self, date: NaiveDate) -> Vec<Told> {
        let day = key(date);
        let told = |n: usize| self.rounds.iter().find(|r| r.game == run::ID && r.day == day && r.q == n.to_string());
        (1..=run::CARDS).map_while(told).map(|r| Told { ok: r.ok, sure: r.sure }).collect()
    }

    /// Drop days more than `KEEP_DAYS` before `today`, and names that are not dates.
    fn prune(&mut self, today: NaiveDate) {
        let keep = |day: &str| NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok_and(|d| (today - d).num_days() <= KEEP_DAYS);
        self.days.retain(|day, _| keep(day));
        self.rounds.retain(|r| keep(&r.day));
    }

    /// Add an answered card. A run has each of its cards once, and the first answer counts. True when stored.
    pub fn add(&mut self, round: Round) -> bool {
        if self.rounds.iter().any(|r| (&r.day, &r.game, &r.q) == (&round.day, &round.game, &round.q)) {
            return false;
        }
        self.rounds.push(round);
        true
    }
}

/// Read, change, write, when `change` says there is something new. An unreadable file is started again (it only ever
/// held scores).
fn update(path: &Path, date: NaiveDate, change: impl FnOnce(&mut GamesState) -> bool) -> io::Result<()> {
    let mut state = GamesState::load(path);
    if change(&mut state) {
        state.prune(date);
        state.save(path)?;
    }
    Ok(())
}

/// Record that `game` was finished on `date` with `result`.
pub fn record(path: &Path, date: NaiveDate, game: &str, result: &str) -> io::Result<()> {
    update(path, date, |s| s.set(date, game, result))
}

/// Record an answered card.
pub fn record_round(path: &Path, date: NaiveDate, round: Round) -> io::Result<()> {
    update(path, date, |s| s.add(round))
}

/// Record how the evening's game of `date` ended (played to the end, or skipped).
pub fn record_evening(path: &Path, date: NaiveDate, played: bool) -> io::Result<()> {
    record(path, date, EVENING, if played { "played" } else { "skipped" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn round(d: u32, q: &str, ok: bool) -> Round {
        Round { day: key(day(d)), game: run::ID.into(), q: q.into(), sure: Some(80), ok, ..Round::default() }
    }

    #[test]
    fn results_and_cards_are_kept_and_the_first_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join(FILE);
        record(&path, day(1), "run", "3/7").unwrap();
        record(&path, day(1), "run", "7/7").unwrap();
        record(&path, day(2), "board", "4/5").unwrap();
        for (q, ok) in [("1", true), ("1", false), ("2", false)] {
            record_round(&path, day(2), round(2, q, ok)).unwrap();
        }
        let kept = GamesState::load(&path);
        assert_eq!((kept.result(day(1), "run"), kept.result(day(1), "board"), kept.result(day(2), "board")), (Some("3/7"), None, Some("4/5")));
        assert_eq!(kept.run(day(2)).iter().map(|t| t.ok).collect::<Vec<_>>(), [true, false]);
        assert!(kept.run(day(1)).is_empty());
        // No copy is left behind.
        let names: Vec<String> = std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, [FILE]);
        // How the evening's game ended sits beside the results; the first ending counts.
        assert_eq!(kept.evening(day(2)), None);
        record_evening(&path, day(2), false).unwrap();
        record_evening(&path, day(2), true).unwrap();
        let kept = GamesState::load(&path);
        assert_eq!((kept.evening(day(2)), kept.evening(day(1))), (Some("skipped"), None));
    }

    #[test]
    fn older_files_read_on_damaged_ones_start_again_and_old_days_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(GamesState::load(&path), GamesState::default());
        // A file with the drills of 0.2.0 (points, daily): their results stay, and none is taken for a run's card.
        std::fs::write(&path, "\u{feff}{\"version\":2,\"days\":{\"2026-12-01\":{\"lexis\":\"3/6\"}},\"rounds\":[{\"day\":\"2026-12-02\",\"game\":\"flaw\",\"q\":\"1\",\"sure\":80,\"ok\":true,\"points\":60,\"daily\":true}]}").unwrap();
        record_round(&path, day(2), round(2, "1", true)).unwrap();
        let s = GamesState::load(&path);
        assert_eq!((s.result(day(1), "lexis"), s.rounds.len(), s.run(day(2)).len()), (Some("3/6"), 2, 1));
        assert!(std::fs::read_to_string(&path).unwrap().contains(r#""points":60"#), "an old round is written back whole");

        let mut s = GamesState::default();
        s.set(NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(), "run", "6/7");
        s.set(day(1), "run", "7/7");
        s.days.insert("someday".into(), BTreeMap::new());
        s.add(Round { day: "2025-01-01".into(), ..round(1, "1", true) });
        s.add(round(1, "1", false));
        s.save(&path).unwrap();
        record(&path, day(2), "board", "5/5").unwrap();
        let s = GamesState::load(&path);
        assert_eq!(s.days.keys().collect::<Vec<_>>(), ["2026-12-01", "2026-12-02"]);
        assert_eq!(s.rounds.iter().map(|r| r.ok).collect::<Vec<_>>(), [false]);
    }
}
