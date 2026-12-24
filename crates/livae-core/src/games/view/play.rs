//! What a press, a key and the clock do to the game that shows, and how its screen moves.

use super::cells::{sureness, WORD_H, WORD_W};
use super::*;
use crate::games::board::Try;
use crate::games::cards::Card;
use crate::games::run::Answer;

/// Everything that is on its way somewhere: each part covers most of the way at once and the rest slower and slower.
#[derive(Clone, Debug, Default)]
pub(super) struct Motion {
    /// How long this screen has shown.
    pub since: u32,
    /// The panel's height now.
    pub height: f32,
    /// How far each half is filled.
    pub fill: [f32; 2],
    /// How far the answer has been told.
    pub told: f32,
    /// The number on its way from what was said to what is.
    pub rolled: f64,
    /// How far each of the board's words still is from its place.
    pub glide: Vec<(f32, f32)>,
    /// How much of each found group shows.
    bands: Vec<f32>,
    shake_ms: u32,
    /// No motion at all (the system's setting): everything is where it belongs at once.
    still: bool,
}

const SHAKE_MS: u32 = 260;

impl Motion {
    pub fn arrive(&mut self) {
        (self.since, self.fill, self.told, self.shake_ms) = (if self.still { SETTLED_MS } else { 0 }, [0.0; 2], 0.0, 0);
        self.glide.clear();
        self.bands.clear();
    }

    /// Everything in its place.
    pub fn finish(&mut self, height: f32) {
        (self.since, self.height, self.shake_ms) = (SETTLED_MS, height, 0);
        self.glide.clear();
        self.bands.iter_mut().for_each(|b| *b = 1.0);
    }

    pub fn band(&self, i: usize) -> f32 {
        self.bands.get(i).copied().unwrap_or(1.0)
    }

    /// A small sideways shake for what was refused.
    pub fn shake(&self) -> f32 {
        let t = 1.0 - self.shake_ms as f32 / SHAKE_MS as f32;
        match self.shake_ms {
            0 => 0.0,
            _ if t < 0.33 => 5.0,
            _ if t < 0.66 => -4.0,
            _ => 2.0,
        }
    }
}

/// `at` closer to `to` after `ms`, where `tau` ms cover about two thirds of what is left; the last bit at once.
fn ease(at: &mut f32, to: f32, ms: u32, tau: f32, near: f32) -> bool {
    if *at == to {
        return false;
    }
    *at += (to - *at) * (1.0 - (-(ms as f32) / tau).exp());
    if (to - *at).abs() < near {
        *at = to;
    }
    true
}

impl Session {
    /// Show everything in its place at once, from now on (Reduce Motion).
    pub fn hold_still(&mut self) {
        self.motion.still = true;
        self.motion.finish(self.lay().h);
    }

    /// Where each half's fill is going.
    fn fills(&self) -> [f32; 2] {
        let mut to = [0.0; 2];
        match (self.run.card(), self.run.answer(), self.lean) {
            (Card::Halves(c), Some(_), _) => to[c.right] = 1.0,
            (Card::Halves(_), None, Some((i, f))) => to[i] = f,
            _ => {}
        }
        to
    }

    /// Something is on its way: the clock should come every frame (about 60 times a second). Otherwise the screen
    /// rests and needs no clock.
    pub fn animating(&self) -> bool {
        let m = &self.motion;
        let run = matches!(self.stage, Stage::Run);
        m.since < SETTLED_MS
            || m.shake_ms > 0
            || m.height != self.height()
            || !m.glide.is_empty()
            || m.bands.iter().any(|b| *b < 1.0)
            || run && (m.fill != self.fills() || self.run.answer().is_some() && (m.told < 1.0 || self.rolling()))
    }

    fn rolling(&self) -> bool {
        matches!(self.run.card(), Card::Number(c) if self.run.answer().is_some() && self.motion.rolled != c.answer)
    }

    /// Time passing, while `animating`. True when there is something new to draw.
    pub fn tick(&mut self, ms: u32) -> bool {
        if !self.animating() {
            return false;
        }
        if self.motion.still {
            self.settle();
            return true;
        }
        let (height, fills, told) = (self.height(), self.fills(), self.run.answer().is_some());
        let rolling = if let (true, Card::Number(c)) = (self.rolling(), self.run.card()) { Some(c.answer) } else { None };
        let m = &mut self.motion;
        m.since = (m.since + ms).min(SETTLED_MS);
        m.shake_ms = m.shake_ms.saturating_sub(ms);
        ease(&mut m.height, height, ms, 95.0, 0.4);
        for (at, to) in m.fill.iter_mut().zip(fills) {
            // The hand is followed at once; what is told runs in.
            if told {
                ease(at, to, ms, 130.0, 0.003);
            } else {
                *at = to;
            }
        }
        if told {
            ease(&mut m.told, 1.0, ms, 140.0, 0.01);
        }
        if let Some(to) = rolling {
            m.rolled += (to - m.rolled) * (1.0 - (-(ms as f64) / 190.0).exp());
            if (m.rolled / to - 1.0).abs() < 0.004 {
                m.rolled = to;
            }
        }
        for (x, y) in &mut m.glide {
            ease(x, 0.0, ms, 90.0, 0.4);
            ease(y, 0.0, ms, 90.0, 0.4);
        }
        if m.glide.iter().all(|g| *g == (0.0, 0.0)) {
            m.glide.clear();
        }
        m.bands.iter_mut().for_each(|b| {
            ease(b, 1.0, ms, 130.0, 0.003);
        });
        true
    }

    /// What `tick` works towards, at once.
    fn settle(&mut self) {
        let (height, fills) = (self.height(), self.fills());
        self.motion.finish(height);
        (self.motion.fill, self.motion.told) = (fills, 1.0);
        if let Card::Number(c) = self.run.card() {
            self.motion.rolled = c.answer;
        }
    }

    /// The pointer over a half says how sure you are. True when that changed.
    pub(super) fn follow(&mut self, x: f32) -> bool {
        let lean = match self.hover {
            Some(Action::Half(i)) if self.run.answer().is_none() => Some((i, (x / W).clamp(0.0, 1.0))),
            _ => None,
        };
        let changed = lean != self.lean;
        self.lean = lean;
        if changed && self.run.answer().is_none() && matches!(self.stage, Stage::Run) {
            self.motion.fill = self.fills();
        }
        changed
    }

    /// A number as it can stand: whole up to a thousand, two figures beyond it.
    pub(super) fn pulled(&self, v: f64) -> f64 {
        let v = v.clamp(1.0, 9_999_999.0);
        if v < 1000.0 {
            return v.round();
        }
        let unit = 10f64.powf(v.log10().floor() - 1.0);
        ((v / unit).round() * unit).min(9_999_999.0)
    }

    /// Do `action` (a press, or a key that stands for one).
    pub fn act(&mut self, action: Action) -> Outcome {
        let done = match action {
            Action::Leave => return Outcome::Leave,
            Action::Next => self.go_on(),
            Action::Board => {
                // From the run's end to the day's board; from a finished board to another one.
                if matches!(&self.stage, Stage::Board(b) if b.over()) {
                    self.more += 1;
                    self.stage = Stage::Run;
                    self.kept = None;
                }
                self.open(Place::Board);
                true
            }
            Action::Half(i) => self.say(Answer::Half(i)),
            Action::Say(yes) => self.say(Answer::Said(yes)),
            Action::Number => {
                // A press without a pull: type it.
                let fresh = self.typed.is_none();
                if fresh {
                    self.typed = Some(String::new());
                }
                fresh
            }
            Action::Check if matches!(self.stage, Stage::Board(_)) => self.try_four(),
            Action::Check => self.say(Answer::Number(self.run.number)),
            Action::Word(i) => {
                let Stage::Board(b) = &mut self.stage else { return Outcome::None };
                let ok = b.toggle(i);
                if !ok {
                    self.motion.shake_ms = SHAKE_MS;
                }
                true
            }
            Action::Shuffle => self.moved(|b| b.shuffle()),
            Action::Dismiss | Action::Note(_) | Action::Sleep(_) => false,
        };
        if done { Outcome::Redraw } else { Outcome::None }
    }

    fn say(&mut self, answer: Answer) -> bool {
        let sure = self.lean.map_or(80, |(_, f)| sureness(f));
        let Some(round) = self.run.say(answer, sure) else { return false };
        (self.lean, self.typed, self.pull) = (None, None, None);
        (self.motion.told, self.motion.rolled) = (0.0, self.run.number);
        self.cursor = 0;
        self.log.add(round.clone());
        if let Some(path) = &self.store {
            self.written(state::record_round(path, self.date, round));
        }
        if let Some(result) = self.run.result() {
            self.finish(run::ID, &result);
        }
        true
    }

    fn go_on(&mut self) -> bool {
        if self.run.answer().is_none() {
            return false;
        }
        if !self.run.go_on() {
            self.stage = Stage::End;
        }
        self.arrive();
        true
    }

    /// Change the board; its words travel to their new places.
    fn moved(&mut self, change: impl FnOnce(&mut Board)) -> bool {
        let Stage::Board(b) = &mut self.stage else { return false };
        let place = |b: &Board| -> Vec<(&'static str, f32, f32)> {
            let top = b.shown().len() as f32 * WORD_H;
            b.words().enumerate().map(|(i, w)| (w, (i % 4) as f32 * WORD_W, top + (i / 4) as f32 * WORD_H)).collect()
        };
        let (before, shown) = (place(b), b.shown().len());
        change(b);
        let m = &mut self.motion;
        m.bands = (0..b.shown().len()).map(|i| if i < shown { 1.0 } else { 0.0 }).collect();
        m.glide = place(b).iter().map(|(w, x, y)| before.iter().find(|p| p.0 == *w).map_or((0.0, 0.0), |p| (p.1 - x, p.2 - y))).collect();
        true
    }

    fn try_four(&mut self) -> bool {
        let mut came = Try::Short;
        self.moved(|b| came = b.check());
        let Stage::Board(b) = &self.stage else { return false };
        let left = board::MISTAKES - b.mistakes();
        let tries = if left == 1 { "Last try".to_string() } else { format!("{left} tries left") };
        self.said = match came {
            Try::Short => {
                self.motion.shake_ms = SHAKE_MS;
                return true;
            }
            Try::Again => "You tried those".into(),
            _ if b.over() && !b.won() => format!("{} of {}. This is how it goes", b.found(), board::GROUPS),
            Try::Found(_) if b.won() => match b.mistakes() {
                0 => "Sorted, without a mistake".into(),
                1 => "Sorted, with one mistake".into(),
                n => format!("Sorted, with {n} mistakes"),
            },
            Try::Found(_) => format!("{} down", ["", "One", "Two", "Three", "Four"][b.found()]),
            Try::OneAway => format!("One away. {tries}"),
            Try::Wrong => format!("No. {tries}"),
        };
        if matches!(came, Try::Again | Try::OneAway | Try::Wrong) {
            self.motion.shake_ms = SHAKE_MS;
        }
        self.cursor = 0;
        if let Some(result) = b.result() {
            self.finish(board::ID, &result);
        }
        true
    }

    /// Where the keyboard is.
    pub(super) fn focus(&self) -> Option<Action> {
        let answered = self.run.answer().is_some();
        match &self.stage {
            Stage::Run if answered => Some(Action::Next),
            Stage::Run => match self.run.card() {
                Card::Halves(_) => Some(Action::Half(self.cursor.min(1))),
                Card::Number(_) => Some(Action::Number),
                _ => Some(Action::Say(self.cursor == 0)),
            },
            // Over: Done, or on the left the board (another one).
            Stage::End => Some(if self.cursor == 0 { Action::Leave } else { Action::Board }),
            Stage::Board(b) if b.over() => Some(if self.cursor == 0 { Action::Leave } else { Action::Board }),
            Stage::Board(b) => Some(Action::Word(self.cursor.min(b.left() - 1))),
        }
    }

    /// A key. Esc leaves; Enter does the screen's main action; the arrows choose.
    pub fn key(&mut self, key: Key) -> Outcome {
        if key == Key::Escape {
            return Outcome::Leave;
        }
        let first = !self.keys;
        self.keys = true;
        let focus = self.focus();
        let step = |by: isize, n: usize, at: usize| (at as isize + by).clamp(0, n as isize - 1) as usize;
        let out = match (&self.stage, focus, key) {
            (_, Some(a @ (Action::Next | Action::Leave | Action::Board)), Key::Enter | Key::Space) => self.act(a),
            (_, Some(Action::Leave | Action::Board), Key::Left | Key::Right) => {
                self.cursor = (key == Key::Left) as usize;
                Outcome::Redraw
            }
            // Halves: up and down choose the answer, left and right how sure you are.
            (Stage::Run, Some(Action::Half(i)), _) => match key {
                Key::Up | Key::Down => {
                    self.cursor = (key == Key::Down) as usize;
                    self.lean = Some((self.cursor, self.lean.map_or(0.61, |l| l.1)));
                    Outcome::Redraw
                }
                Key::Left | Key::Right => {
                    let f = self.lean.map_or(0.61, |l| l.1) + if key == Key::Left { -0.1 } else { 0.1 };
                    self.lean = Some((i, f.clamp(0.0, 1.0)));
                    Outcome::Redraw
                }
                // The first press only shows where the keyboard is.
                Key::Enter | Key::Space if self.lean.is_some() => self.act(Action::Half(i)),
                Key::Enter | Key::Space => {
                    self.lean = Some((i, 0.61));
                    Outcome::Redraw
                }
                _ => Outcome::None,
            },
            (Stage::Run, Some(Action::Say(yes)), _) => match key {
                Key::Left | Key::Right => {
                    self.cursor = (key == Key::Right) as usize;
                    Outcome::Redraw
                }
                Key::Enter | Key::Space if !first => self.act(Action::Say(yes)),
                _ => Outcome::None,
            },
            (Stage::Run, Some(Action::Number), _) => self.number_key(key),
            (Stage::Board(b), Some(Action::Word(i)), _) => {
                let n = b.left();
                match key {
                    Key::Left => self.cursor = step(-1, n, i),
                    Key::Right => self.cursor = step(1, n, i),
                    Key::Up => self.cursor = if i >= 4 { i - 4 } else { i },
                    Key::Down => self.cursor = if i + 4 < n { i + 4 } else { i },
                    Key::Space => return self.act(Action::Word(i)),
                    Key::Enter => return self.act(Action::Check),
                    _ => {}
                }
                Outcome::Redraw
            }
            _ => Outcome::None,
        };
        if matches!(self.stage, Stage::Run) && self.run.answer().is_none() {
            self.motion.fill = self.fills();
        }
        // The keyboard's place shows from the first key on, so even an unused key draws once.
        out.max(if first { Outcome::Redraw } else { Outcome::None })
    }

    fn number_key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Char(c) if c.is_ascii_digit() || c.eq_ignore_ascii_case(&'k') => {
                let mut t = self.typed.take().unwrap_or_default();
                // "12k" is twelve thousand.
                if c.is_ascii_digit() { t.push(c) } else if !t.is_empty() { t.push_str("000") }
                let t = t.trim_start_matches('0');
                let t = if t.len() > 7 { &t[..7] } else { t };
                self.run.number = t.parse().unwrap_or(0.0);
                self.typed = Some(t.to_string());
            }
            Key::Backspace => {
                let mut t = self.typed.take().unwrap_or_else(|| (self.run.number.round() as u64).to_string());
                t.pop();
                self.run.number = t.parse().unwrap_or(0.0);
                self.typed = Some(t);
            }
            Key::Up | Key::Right | Key::Down | Key::Left => {
                let v = self.run.number.max(1.0);
                let unit = if v < 100.0 { 1.0 } else { 10f64.powf(v.log10().floor() - 1.0) };
                self.typed = None;
                self.run.number = self.pulled(v + if matches!(key, Key::Up | Key::Right) { unit } else { -unit });
            }
            Key::Enter => return self.act(Action::Check),
            _ => return Outcome::None,
        }
        Outcome::Redraw
    }

    #[cfg(test)]
    pub(super) fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }

    #[cfg(test)]
    pub(super) fn board_mut(&mut self) -> Option<&mut Board> {
        if let Stage::Board(b) = &mut self.stage { Some(b) } else { None }
    }
}
