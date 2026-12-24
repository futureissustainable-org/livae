//! The board: twenty words that sort into five groups of four, in the day's five colours, with one way only to sort
//! them all. Most boards hold words that look at home in two groups. Four mistakes and it gets dark.

use chrono::NaiveDate;

use super::cards::{packs, Sort};
use super::{day_index, deal, Rng};

pub const GROUPS: usize = 5;
pub const WORDS: usize = 4;
pub const MISTAKES: usize = 4;
/// How much of the window's light is left after each mistake.
pub const GLOW: [f32; MISTAKES + 1] = [1.0, 0.55, 0.26, 0.10, 0.0];
/// The board's id in the log.
pub const ID: &str = "board";

/// What a try came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Try {
    /// Fewer than four words are picked.
    Short,
    /// These four were tried before: no mistake counts twice.
    Again,
    /// A whole group.
    Found(usize),
    /// Three of the four belong together.
    OneAway,
    Wrong,
}

#[derive(Clone, Debug)]
pub struct Board {
    sort: &'static Sort,
    /// The words still to sort, as (group, word), in the order shown.
    left: Vec<(usize, usize)>,
    /// Picked words, as places in `left`.
    picked: Vec<usize>,
    /// The groups found, in that order; after the last mistake the others follow.
    shown: Vec<usize>,
    found: usize,
    mistakes: usize,
    tried: Vec<Vec<(usize, usize)>>,
    rng: Rng,
}

impl Board {
    /// The board of `date`, or with `more` the ones played after it that evening: from the far side of the pack, so
    /// none is met again soon.
    pub fn daily(date: NaiveDate, more: usize) -> Self {
        let all = &packs().boards;
        let n = day_index(date) + if more == 0 { 0 } else { (all.len() / 2 + more) as i64 };
        Self::of(&all[deal(n, "boards", all.len())], Rng::for_day(date, &format!("board/{more}")))
    }

    fn of(sort: &'static Sort, mut rng: Rng) -> Self {
        let mut left: Vec<(usize, usize)> = (0..GROUPS).flat_map(|g| (0..WORDS).map(move |w| (g, w))).collect();
        rng.shuffle(&mut left);
        Self { sort, left, picked: Vec::new(), shown: Vec::new(), found: 0, mistakes: 0, tried: Vec::new(), rng }
    }

    pub fn group(&self, g: usize) -> (&'static str, String) {
        let (name, words) = &self.sort.groups[g];
        (name, words.join(", "))
    }

    /// The words still to sort, in the order shown.
    pub fn words(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.left.iter().map(|&(g, w)| self.sort.groups[g].1[w].as_str())
    }

    pub fn left(&self) -> usize {
        self.left.len()
    }

    pub fn is_picked(&self, i: usize) -> bool {
        self.picked.contains(&i)
    }

    pub fn ready(&self) -> bool {
        self.picked.len() == WORDS
    }

    pub fn shown(&self) -> &[usize] {
        &self.shown
    }

    pub fn found(&self) -> usize {
        self.found
    }

    pub fn mistakes(&self) -> usize {
        self.mistakes
    }

    pub fn won(&self) -> bool {
        self.found == GROUPS
    }

    pub fn over(&self) -> bool {
        self.left.is_empty()
    }

    /// "4/5", once it is over.
    pub fn result(&self) -> Option<String> {
        self.over().then(|| format!("{}/{GROUPS}", self.found))
    }

    /// Pick or drop the word at place `i`; a fifth one is refused.
    pub fn toggle(&mut self, i: usize) -> bool {
        if let Some(at) = self.picked.iter().position(|p| *p == i) {
            self.picked.remove(at);
            return true;
        }
        let ok = i < self.left.len() && !self.ready();
        if ok {
            self.picked.push(i);
        }
        ok
    }

    /// Mix the words; the picked ones stay picked.
    pub fn shuffle(&mut self) {
        let picked: Vec<_> = self.picked.iter().map(|&i| self.left[i]).collect();
        self.rng.shuffle(&mut self.left);
        self.picked = picked.iter().filter_map(|p| self.left.iter().position(|w| w == p)).collect();
    }

    pub fn check(&mut self) -> Try {
        if !self.ready() {
            return Try::Short;
        }
        let mut four: Vec<_> = self.picked.iter().map(|&i| self.left[i]).collect();
        four.sort_unstable();
        let same = (0..GROUPS).map(|g| four.iter().filter(|w| w.0 == g).count()).max().unwrap_or(0);
        if same == WORDS {
            let g = four[0].0;
            self.take(g);
            self.found += 1;
            // The last four can only be the last group.
            if self.left.len() == WORDS {
                self.take(self.left[0].0);
                self.found += 1;
            }
            return Try::Found(g);
        }
        if self.tried.contains(&four) {
            return Try::Again;
        }
        self.tried.push(four);
        self.mistakes += 1;
        if self.mistakes == MISTAKES {
            for g in 0..GROUPS {
                if !self.shown.contains(&g) {
                    self.take(g);
                }
            }
        }
        if same == WORDS - 1 { Try::OneAway } else { Try::Wrong }
    }

    fn take(&mut self, g: usize) {
        self.shown.push(g);
        self.left.retain(|w| w.0 != g);
        self.picked.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board::daily(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap(), 0)
    }

    fn pick(b: &mut Board, words: &[(usize, usize)]) {
        b.picked.clear();
        for w in words {
            let i = b.left.iter().position(|l| l == w).unwrap();
            assert!(b.toggle(i));
        }
    }

    fn whole(g: usize) -> Vec<(usize, usize)> {
        (0..WORDS).map(|w| (g, w)).collect()
    }

    #[test]
    fn the_same_evening_deals_the_same_board_and_more_are_others() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        assert_eq!(board().words().collect::<Vec<_>>(), board().words().collect::<Vec<_>>());
        let first = |more| Board::daily(date, more).sort.groups[0].0.as_str();
        assert!((1..5).all(|m| first(m) != first(0) && first(m) != first(m + 1)));
    }

    #[test]
    fn four_groups_found_leave_the_fifth() {
        let mut b = board();
        assert_eq!((b.check(), b.left(), b.ready()), (Try::Short, 20, false));
        for g in [2, 0, 4] {
            pick(&mut b, &whole(g));
            assert!(!b.toggle((0..b.left()).find(|i| !b.is_picked(*i)).unwrap()), "a fifth word is refused");
            assert_eq!(b.check(), Try::Found(g));
        }
        assert_eq!((b.shown(), b.left(), b.over()), (&[2, 0, 4][..], 8, false));
        pick(&mut b, &whole(1));
        b.check();
        assert_eq!((b.shown(), b.won(), b.over(), b.result().as_deref()), (&[2, 0, 4, 1, 3][..], true, true, Some("5/5")));
    }

    #[test]
    fn a_mistake_counts_once_and_the_fourth_ends_it() {
        let mut b = board();
        let near = |w: usize| [(0, 0), (0, 1), (0, 2), (1, w)];
        pick(&mut b, &near(0));
        assert_eq!((b.check(), b.check(), b.mistakes()), (Try::OneAway, Try::Again, 1));
        // The picked words stay picked through a shuffle.
        b.shuffle();
        assert_eq!(b.check(), Try::Again);
        pick(&mut b, &[(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(b.check(), Try::Wrong);
        pick(&mut b, &whole(3));
        assert_eq!(b.check(), Try::Found(3));
        for w in 1..3 {
            pick(&mut b, &near(w));
            assert_eq!(b.check(), Try::OneAway);
        }
        assert_eq!((b.over(), b.won(), b.found(), b.result().as_deref()), (true, false, 1, Some("1/5")));
        // Every group is shown at the end, the found ones first.
        assert_eq!(b.shown(), [3, 0, 1, 2, 4]);
    }
}
