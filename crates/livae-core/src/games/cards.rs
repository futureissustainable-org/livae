//! The evening's cards: written and checked by hand, each with its sources, in `packs/*.json`. Halves is two answers
//! and one press, a statement is true or not, a dilemma has no right answer, a number is a guess.

use std::sync::OnceLock;

use serde::Deserialize;

/// Two answers, one right. The second text of an answer is its figure, shown once it is answered ("1096").
#[derive(Debug, Deserialize)]
pub struct Halves {
    pub q: String,
    #[serde(rename = "a")]
    pub answers: [(String, String); 2],
    pub right: usize,
    pub why: String,
}

#[derive(Debug, Deserialize)]
pub struct Statement {
    pub q: String,
    #[serde(rename = "true")]
    pub holds: bool,
    pub why: String,
}

/// What it answers back to a yes, and to a no.
#[derive(Debug, Deserialize)]
pub struct Dilemma {
    pub q: String,
    pub yes: String,
    pub no: String,
}

#[derive(Debug, Deserialize)]
pub struct Number {
    pub q: String,
    /// Where the number stands before it is pulled.
    pub start: f64,
    pub answer: f64,
    /// How far off still counts, as a share of the answer.
    pub within: f64,
    pub why: String,
}

/// A board's five groups, the easiest first: a name and its four words.
#[derive(Debug, Deserialize)]
pub struct Sort {
    pub groups: [(String, [String; 4]); 5],
}

pub struct Packs {
    pub halves: Vec<Halves>,
    pub statements: Vec<Statement>,
    pub dilemmas: Vec<Dilemma>,
    pub numbers: Vec<Number>,
    pub boards: Vec<Sort>,
}

/// Every card and board, read once.
pub fn packs() -> &'static Packs {
    static PACKS: OnceLock<Packs> = OnceLock::new();
    fn read<T: serde::de::DeserializeOwned>(text: &str) -> Vec<T> {
        serde_json::from_str(text).expect("the packs are checked by the tests")
    }
    PACKS.get_or_init(|| Packs {
        halves: read(include_str!("packs/halves.json")),
        statements: read(include_str!("packs/statements.json")),
        dilemmas: read(include_str!("packs/dilemmas.json")),
        numbers: read(include_str!("packs/numbers.json")),
        boards: read(include_str!("packs/boards.json")),
    })
}

/// A card as dealt.
#[derive(Clone, Copy, Debug)]
pub enum Card {
    Halves(&'static Halves),
    Statement(&'static Statement),
    Dilemma(&'static Dilemma),
    Number(&'static Number),
}

impl Card {
    pub fn question(self) -> &'static str {
        match self {
            Card::Halves(c) => &c.q,
            Card::Statement(c) => &c.q,
            Card::Dilemma(c) => &c.q,
            Card::Number(c) => &c.q,
        }
    }

    /// A quote asks who said it.
    pub fn quote(self) -> bool {
        matches!(self, Card::Halves(c) if c.q.starts_with('\u{201C}'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn there_are_forty_evenings_without_a_repeat() {
        let p = packs();
        assert!(p.halves.len() >= 120 && p.statements.len() >= 80 && p.dilemmas.len() >= 30 && p.numbers.len() >= 40 && p.boards.len() >= 40);
        let asked: HashSet<(&str, &str)> = p.halves.iter().map(|c| (c.q.as_str(), c.answers[0].0.as_str())).collect();
        assert_eq!(asked.len(), p.halves.len());
        let said: HashSet<&str> = p.statements.iter().map(|c| c.q.as_str()).chain(p.dilemmas.iter().map(|c| c.q.as_str())).chain(p.numbers.iter().map(|c| c.q.as_str())).collect();
        assert_eq!(said.len(), p.statements.len() + p.dilemmas.len() + p.numbers.len());
    }

    #[test]
    fn every_card_can_be_answered() {
        let p = packs();
        for c in &p.halves {
            assert!(c.right < 2 && !c.why.is_empty(), "{}", c.q);
        }
        for c in &p.numbers {
            // The first value never counts as the answer.
            assert!(c.answer > 0.0 && c.start > 0.0 && (c.start / c.answer - 1.0).abs() > c.within, "{}", c.q);
        }
        // Neither side is the safe guess.
        let first = p.halves.iter().filter(|c| c.right == 0).count() * 100 / p.halves.len();
        let holds = p.statements.iter().filter(|c| c.holds).count() * 100 / p.statements.len();
        assert!((35..=65).contains(&first) && (35..=65).contains(&holds), "{first}% first, {holds}% true");
    }

    #[test]
    fn a_board_is_twenty_words_in_five_groups() {
        for b in &packs().boards {
            let words: HashSet<String> = b.groups.iter().flat_map(|g| g.1.iter().map(|w| w.to_lowercase())).collect();
            assert_eq!(words.len(), 20, "{:?}", b.groups[0]);
        }
    }

    #[test]
    fn every_card_and_board_names_its_sources() {
        for (name, text) in [
            ("halves", include_str!("packs/halves.json")),
            ("statements", include_str!("packs/statements.json")),
            ("dilemmas", include_str!("packs/dilemmas.json")),
            ("numbers", include_str!("packs/numbers.json")),
            ("boards", include_str!("packs/boards.json")),
        ] {
            let all: Vec<serde_json::Value> = serde_json::from_str(text).unwrap();
            for (i, c) in all.iter().enumerate() {
                let sources = c["sources"].as_array().map_or(0, |s| s.iter().filter(|u| u.as_str().is_some_and(|u| u.starts_with("http"))).count());
                assert!(sources > 0, "{name} {i} has no source");
            }
        }
    }
}
