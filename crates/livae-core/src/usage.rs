//! How often each launcher item was opened (app name or file path), for ranking. Kept in `usage.tsv` as
//! "count<TAB>key" lines, the Mac's format.

use std::collections::HashMap;
use std::path::Path;

use chrono::NaiveDate;

#[derive(Debug, Default)]
pub struct Usage {
    counts: HashMap<String, u32>,
}

impl Usage {
    pub fn load(path: &Path) -> Self {
        let counts = std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('\t').and_then(|(n, k)| Some((k.to_string(), n.parse().ok()?))))
            .collect();
        Self { counts }
    }

    /// Ranking bonus: frequent items win close matches, without burying a better text match.
    pub fn boost(&self, key: &str) -> u32 {
        self.counts.get(key).map_or(0, |&n| 30 * n.min(20))
    }

    pub fn count(&self, key: &str) -> u32 {
        self.counts.get(key).copied().unwrap_or(0)
    }

    pub fn bump(&mut self, key: &str) {
        *self.counts.entry(key.to_string()).or_default() += 1;
    }

    /// The 500 most used items.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut lines: Vec<_> = self.counts.iter().collect();
        lines.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let text: String = lines.iter().take(500).map(|(k, n)| format!("{n}\t{k}\n")).collect();
        crate::write_atomic(path, text.as_bytes())
    }
}

/// Ranking bonus for an app macOS says was last opened at `last` (Spotlight's kMDItemLastUsedDate, "2026-12-20
/// 10:11:12 +0000"), so a fresh install already ranks the apps in use; 0 for one never opened ("(null)").
pub fn recency(last: &str) -> u32 {
    recency_on(last, chrono::Utc::now().date_naive())
}

fn recency_on(last: &str, today: NaiveDate) -> u32 {
    let Some(day) = last.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else { return 0 };
    match (today - day).num_days() {
        ..=2 => 160,
        3..=7 => 120,
        8..=30 => 70,
        31..=180 => 25,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{recency_on, Usage};

    #[test]
    fn the_last_opening_ranks_by_its_age_in_days() {
        let today = "2027-01-02".parse().unwrap();
        let on = |day: &str| recency_on(&format!("{day} 23:59:59 +0000"), today);
        assert_eq!(on("2027-01-03"), 160, "a date ahead counts as now");
        assert_eq!((on("2026-12-31"), on("2026-12-30")), (160, 120));
        assert_eq!((on("2026-12-26"), on("2026-12-25")), (120, 70));
        assert_eq!((on("2026-12-03"), on("2026-12-02")), (70, 25));
        assert_eq!((on("2026-07-06"), on("2026-07-05")), (25, 0));
        assert_eq!((recency_on("(null)", today), recency_on("", today), recency_on("not a date", today)), (0, 0, 0));
    }

    #[test]
    fn counts_survive_a_save_and_cap_the_boost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.tsv");
        let mut u = Usage::load(&path);
        for _ in 0..25 {
            u.bump("Notepad");
        }
        u.bump(r"C:\Users\me\Documents\a.txt");
        u.save(&path).unwrap();
        let u = Usage::load(&path);
        assert_eq!(u.count("Notepad"), 25);
        assert_eq!(u.boost("Notepad"), 600);
        assert_eq!(u.boost(r"C:\Users\me\Documents\a.txt"), 30);
        assert_eq!(u.boost("Paint"), 0);
    }
}
