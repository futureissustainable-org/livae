//! The evening's run: seven quick cards. The window starts at sunrise, and every right answer moves the sun on; a miss
//! clouds it over and the day stands still. All seven right, and it is night.

use chrono::NaiveDate;

use super::cards::{packs, Card};
use super::state::{key, GamesState, Round};
use super::{day_index, deal};

pub const CARDS: usize = 7;
/// Where the sun stands with none right, one, two… all seven.
pub const HOURS: [f32; CARDS + 1] = [7.5, 9.0, 10.5, 12.5, 14.5, 16.5, 18.0, 20.5];
/// From this confidence on, an answer counts as a sure one.
const SURE: u8 = 75;
/// The run's id in the log.
pub const ID: &str = "run";

/// How a card went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub ok: bool,
    pub sure: Option<u8>,
}

/// What was answered on the card that shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Half(usize),
    Said(bool),
    Number(f64),
}

#[derive(Clone, Debug)]
pub struct Run {
    date: NaiveDate,
    cards: [Card; CARDS],
    told: Vec<Told>,
    /// The answer to the card that shows: it stays until the next one.
    answer: Option<Answer>,
    /// The number as it stands now.
    pub number: f64,
}

impl Run {
    /// The run of `date`, from the first card that is not in the log: the same on every machine, and no card twice
    /// before its whole pack has been dealt.
    pub fn daily(date: NaiveDate, log: &GamesState) -> Self {
        let (day, p) = (day_index(date), packs());
        let halves = |k: i64| Card::Halves(&p.halves[deal(day * 3 + k, "halves", p.halves.len())]);
        let statement = |k: i64| Card::Statement(&p.statements[deal(day * 2 + k, "statements", p.statements.len())]);
        let cards = [
            halves(0),
            statement(0),
            halves(1),
            Card::Number(&p.numbers[deal(day, "numbers", p.numbers.len())]),
            halves(2),
            Card::Dilemma(&p.dilemmas[deal(day, "dilemmas", p.dilemmas.len())]),
            statement(1),
        ];
        Self::of(date, cards, log.run(date))
    }

    pub(super) fn of(date: NaiveDate, cards: [Card; CARDS], told: Vec<Told>) -> Self {
        let mut run = Self { date, cards, told, answer: None, number: 0.0 };
        run.turn();
        run
    }

    /// The card that shows: the last one answered until `next`, then the one after it.
    pub fn at(&self) -> usize {
        (self.told.len() - self.answer.is_some() as usize).min(CARDS - 1)
    }

    pub fn card(&self) -> Card {
        self.cards[self.at()]
    }

    fn turn(&mut self) {
        self.answer = None;
        if let Card::Number(n) = self.card() {
            self.number = n.start;
        }
    }

    pub fn told(&self) -> &[Told] {
        &self.told
    }

    pub fn answer(&self) -> Option<Answer> {
        self.answer
    }

    pub fn right(&self) -> usize {
        self.told.iter().filter(|t| t.ok).count()
    }

    /// All seven are answered.
    pub fn finished(&self) -> bool {
        self.told.len() == CARDS
    }

    /// Where the sun stands.
    pub fn hour(&self) -> f32 {
        HOURS[self.right()]
    }

    /// Answer the card that shows. `sure`: how sure, for Halves. Returns the round to write down; None when the
    /// answer does not fit the card, or it is answered already.
    pub fn say(&mut self, answer: Answer, sure: u8) -> Option<Round> {
        if self.answer.is_some() || self.finished() {
            return None;
        }
        let (ok, sure) = match (self.card(), answer) {
            (Card::Halves(c), Answer::Half(i)) => (i == c.right, Some(sure.clamp(50, 99))),
            (Card::Statement(c), Answer::Said(yes)) => (yes == c.holds, None),
            // Nobody has it wrong.
            (Card::Dilemma(_), Answer::Said(_)) => (true, None),
            (Card::Number(c), Answer::Number(v)) if v > 0.0 => ((v / c.answer - 1.0).abs() <= c.within + 1e-9, None),
            _ => return None,
        };
        self.answer = Some(answer);
        self.told.push(Told { ok, sure });
        Some(Round { day: key(self.date), game: ID.into(), q: self.told.len().to_string(), sure, ok, ..Round::default() })
    }

    /// On to the next card, once this one is answered. False when there is none.
    pub fn go_on(&mut self) -> bool {
        if self.answer.is_none() || self.finished() {
            return false;
        }
        self.turn();
        true
    }

    /// The cards that were missed.
    pub fn missed(&self) -> impl Iterator<Item = Card> + '_ {
        self.told.iter().zip(self.cards).filter(|(t, _)| !t.ok).map(|(_, c)| c)
    }

    /// How often an answer was a sure one, and how often that was right.
    pub fn sure(&self) -> (usize, usize) {
        let sure = || self.told.iter().filter(|t| t.sure.is_some_and(|s| s >= SURE));
        (sure().count(), sure().filter(|t| t.ok).count())
    }

    /// "5/7".
    pub fn result(&self) -> Option<String> {
        self.finished().then(|| format!("{}/{CARDS}", self.right()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn day(n: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 24).unwrap() + chrono::TimeDelta::days(n)
    }

    /// The answer that is right, or wrong, on the card that shows.
    fn reply(run: &Run, right: bool) -> Answer {
        match run.card() {
            Card::Halves(c) => Answer::Half(if right { c.right } else { 1 - c.right }),
            Card::Statement(c) => Answer::Said(c.holds == right),
            Card::Dilemma(_) => Answer::Said(right),
            Card::Number(c) => Answer::Number(if right { c.answer } else { c.start }),
        }
    }

    #[test]
    fn no_card_comes_twice_before_its_pack_is_used_up() {
        let p = packs();
        let evenings = [p.halves.len() / 3, p.statements.len() / 2, p.dilemmas.len(), p.numbers.len()];
        let mut seen = HashSet::new();
        // Counted from 01.01.2026, as the packs are.
        for n in 0..*evenings.iter().max().unwrap() as i64 {
            let date = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap() + chrono::TimeDelta::days(n);
            for c in Run::daily(date, &GamesState::default()).cards {
                let (kind, first) = match c {
                    Card::Halves(h) => (0, h.answers[0].0.as_str()),
                    Card::Statement(_) => (1, ""),
                    Card::Dilemma(_) => (2, ""),
                    Card::Number(_) => (3, ""),
                };
                assert!((n as usize) >= evenings[kind] || seen.insert((c.question(), first)), "{} again on {date}", c.question());
            }
        }
        assert_eq!(seen.len(), evenings[0] * 3 + evenings[1] * 2 + evenings[2] + evenings[3]);
    }

    #[test]
    fn the_sun_moves_on_only_for_a_right_answer() {
        let mut run = Run::daily(day(0), &GamesState::default());
        assert_eq!((run.hour(), run.at(), run.finished()), (7.5, 0, false));
        for i in 0..CARDS {
            let right = i % 2 == 0 || matches!(run.card(), Card::Dilemma(_));
            let before = run.hour();
            assert!(!run.go_on(), "an open card is not passed over");
            assert!(run.say(reply(&run, right), 80).is_some());
            assert!(run.say(reply(&run, right), 80).is_none(), "one answer a card");
            assert_eq!((run.at(), run.hour() > before), (i, right));
            assert_eq!(run.go_on(), i + 1 < CARDS);
        }
        assert!(run.finished());
        assert_eq!(run.missed().count() + run.right(), CARDS);
        assert_eq!(run.result(), Some(format!("{}/7", run.right())));
    }

    #[test]
    fn a_run_goes_on_where_it_stopped() {
        let mut log = GamesState::default();
        let mut run = Run::daily(day(1), &log);
        for right in [true, false, true] {
            let round = run.say(reply(&run, right), 90).unwrap();
            assert!(log.add(round));
            run.go_on();
        }
        let again = Run::daily(day(1), &log);
        assert_eq!((again.at(), again.told(), again.hour()), (3, run.told(), run.hour()));
        assert_eq!(again.sure(), run.sure());
        // Another day starts at sunrise.
        assert_eq!(Run::daily(day(2), &log).at(), 0);
    }

    #[test]
    fn a_number_counts_within_its_margin() {
        let mut run = Run::daily(day(0), &GamesState::default());
        for _ in 0..3 {
            run.say(reply(&run, true), 60);
            run.go_on();
        }
        let Card::Number(c) = run.card() else { panic!("the fourth card is a number") };
        assert_eq!(run.number, c.start);
        let mut off = run.clone();
        assert!(run.say(Answer::Number(c.answer * (1.0 + c.within * 0.9)), 0).unwrap().ok);
        assert!(!off.say(Answer::Number(c.answer * (1.0 + c.within * 1.5)), 0).unwrap().ok);
    }
}
