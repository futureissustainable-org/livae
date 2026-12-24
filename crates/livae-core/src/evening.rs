//! The evening popup, one thing at a time (Mateus, 07.12.2026): the journal or tonight's game, never both on one
//! screen. `EveningFlow` (Settings) puts them in order and `Tonight` names the game; both apps ask here what opens
//! first, what follows Save and what follows the game, so the Mac and the PC walk the same evening.

use chrono::NaiveDate;

use crate::games::day_index;
use crate::games::state::GamesState;
use crate::games::view::Place;
use crate::settings::{EveningFlow, Tonight};

/// What the popup shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Journal,
    Game(Place),
}

/// Why a game is on screen: as a step of the evening, or opened from the menu. Left, the first moves the evening on
/// and the second goes back to the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Flow,
    Browse,
}

impl Tonight {
    /// The game of `date`, the same on the Mac and the PC.
    pub fn on(self, date: NaiveDate) -> Place {
        match self {
            Tonight::Run => Place::Run,
            Tonight::Board => Place::Board,
            Tonight::Turns if day_index(date).rem_euclid(2) == 0 => Place::Run,
            Tonight::Turns => Place::Board,
        }
    }
}

/// `place` is over for `date`: the evening's game was played to its end or left, or it was played anyway.
pub fn game_done(log: &GamesState, date: NaiveDate, place: Place) -> bool {
    log.evening(date).is_some() || log.result(date, place.id()).is_some()
}

impl EveningFlow {
    /// The journal is part of the evening: saving it is what ends the evening for the schedule. With the game alone,
    /// the game's end does.
    pub fn asks_journal(self) -> bool {
        self != EveningFlow::GameOnly
    }

    /// What the popup opens on.
    pub fn first(self, game: Place, game_done: bool) -> Step {
        match self {
            EveningFlow::JournalOnly | EveningFlow::JournalThenGame => Step::Journal,
            EveningFlow::GameThenJournal if game_done => Step::Journal,
            EveningFlow::GameThenJournal | EveningFlow::GameOnly => Step::Game(game),
        }
    }

    /// After Save: tonight's game when it follows and is not over yet; None closes the popup.
    pub fn after_journal(self, game: Place, game_done: bool) -> Option<Step> {
        (self == EveningFlow::JournalThenGame && !game_done).then_some(Step::Game(game))
    }

    /// After the game (played or left): the journal when it follows; None closes the popup.
    pub fn after_game(self) -> Option<Step> {
        (self == EveningFlow::GameThenJournal).then_some(Step::Journal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(n: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 7).unwrap() + chrono::TimeDelta::days(n)
    }

    #[test]
    fn each_flow_shows_one_thing_at_a_time_in_its_order() {
        use EveningFlow::*;
        let run = Place::Run;
        // Opening.
        assert_eq!(JournalOnly.first(run, false), Step::Journal);
        assert_eq!(JournalThenGame.first(run, false), Step::Journal);
        assert_eq!(GameThenJournal.first(run, false), Step::Game(run));
        assert_eq!(GameThenJournal.first(run, true), Step::Journal, "a game already over is not dealt again");
        assert_eq!(GameOnly.first(run, true), Step::Game(run));
        // After Save.
        assert_eq!(JournalOnly.after_journal(run, false), None);
        assert_eq!(JournalThenGame.after_journal(run, false), Some(Step::Game(run)));
        assert_eq!(JournalThenGame.after_journal(run, true), None);
        assert_eq!(GameThenJournal.after_journal(run, false), None);
        // After the game.
        assert_eq!(GameThenJournal.after_game(), Some(Step::Journal));
        assert!([JournalOnly, JournalThenGame, GameOnly].iter().all(|f| f.after_game().is_none()));
        // What ends the evening for the schedule: the journal, unless the game is all there is.
        assert!(!GameOnly.asks_journal() && [JournalOnly, JournalThenGame, GameThenJournal].iter().all(|f| f.asks_journal()));
    }

    #[test]
    fn tonight_is_one_game_or_the_other_in_turn() {
        assert!((0..4).all(|d| Tonight::Run.on(day(d)) == Place::Run && Tonight::Board.on(day(d)) == Place::Board));
        let turns: Vec<Place> = (0..4).map(|d| Tonight::Turns.on(day(d))).collect();
        assert!(turns.windows(2).all(|p| p[0] != p[1]), "{turns:?}");
    }

    #[test]
    fn a_game_is_over_once_played_left_or_finished_anyway() {
        let mut log = GamesState::default();
        assert!(!game_done(&log, day(0), Place::Run));
        log.set(day(0), Place::Run.id(), "3/7");
        assert!(game_done(&log, day(0), Place::Run) && !game_done(&log, day(0), Place::Board));
        log.set(day(1), "evening", "skipped");
        assert!(game_done(&log, day(1), Place::Run) && !game_done(&log, day(2), Place::Run));
    }
}
