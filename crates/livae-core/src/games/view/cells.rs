//! How each screen of a game is laid out: the question, the answers edge to edge, how the run is going, and the way on.

use super::*;
use crate::games::cards::Card;
use crate::games::grouped;
use crate::games::run::{Answer, CARDS, HOURS};

/// One of the two answers, and its name's two sizes.
pub(super) const HALF_H: f32 = 104.0;
const NAME: Style = Style::new(42.0, Weight::Bold, 46.0).tracked(-0.038);
const LONG_NAME: Style = Style::new(32.0, Weight::Bold, 38.0).tracked(-0.032);
/// Names longer than this take the smaller size.
const LONG: usize = 15;
const SURENESS: Style = Style::new(16.0, Weight::Medium, 24.0);
const FIGURE: Style = Style::new(24.0, Weight::Bold, 30.0).tracked(-0.025);
const SAY_H: f32 = 128.0;
const MARK: f32 = 52.0;
const NUMBER_H: f32 = 108.0;
const STRIP_H: f32 = 5.0;
/// A word of the board, and a group once it is found.
pub(super) const WORD_H: f32 = 58.0;
pub(super) const WORD_W: f32 = W / 4.0;

/// 7.5 as "07:30".
fn clock(hour: f32) -> String {
    let m = (hour * 60.0).round() as u32;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// 0 to 7 in a sentence.
fn count(n: usize) -> &'static str {
    ["None", "One", "Two", "Three", "Four", "Five", "Six", "Seven"][n.min(7)]
}

/// The bottom row, from `y`: a way out on the left, and on the right the way on, lit when it can be taken.
fn foot(s: &mut Scene, y: f32, left: (&str, Action), right: Option<(&str, Action, bool)>) {
    let half = s.w / 2.0;
    s.text(left.0, PAD, y, half - PAD, FOOT_H, CELL, SECONDARY, Align::Left);
    s.hit(0.0, y, half, FOOT_H, left.1);
    match right {
        Some((title, action, ready)) => {
            if ready {
                s.fill(half, y, half, FOOT_H, 0.0, ACTION);
            } else {
                s.fill(half, y, 1.0, FOOT_H, 0.0, EDGE);
            }
            s.text(title, half, y, half, FOOT_H, CELL, if ready { INK } else { TEXT.alpha(0.46) }, Align::Center);
            s.hit(half, y, half, FOOT_H, action);
        }
        None => s.fill(half, y, 1.0, FOOT_H, 0.0, EDGE),
    }
    s.h = y + FOOT_H;
}

/// The note's own bottom row uses the same one.
pub(super) fn note_foot(s: &mut Scene, y: f32, dismiss: &str, save: (&str, Action, bool)) {
    s.rule(y);
    foot(s, y + 1.0, (dismiss, Action::Dismiss), Some(save));
}

impl Session {
    /// How the seven are going: green, amber, and the one that shows.
    fn strip(&self, s: &mut Scene, y: f32) {
        let w = (W - 2.0 * (CARDS - 1) as f32) / CARDS as f32;
        for i in 0..CARDS {
            let color = match self.run.told().get(i) {
                Some(t) if t.ok => GREEN,
                Some(_) => AMBER,
                None if i == self.run.at() => Color::white(0.62),
                None => Color::white(0.17),
            };
            s.fill(i as f32 * (w + 2.0), y, w, STRIP_H, 0.0, color);
        }
    }

    pub(super) fn lay_card(&self, s: &mut Scene) {
        let (run, m) = (&self.run, &self.motion);
        let card = run.card();
        let answer = run.answer();
        let kind = match card {
            Card::Dilemma(_) => ", no wrong answer",
            _ if card.quote() => ", who said it?",
            _ => "",
        };
        let from = s.items.len();
        s.text(format!("{} of {CARDS}{kind}", run.at() + 1), PAD, LINE_Y, INNER, 20.0, LINE, TEXT, Align::Left);
        s.rise(from, 0, m.since);
        let from = s.items.len();
        let mut y = TITLE_Y + s.heading(card.question(), TITLE_Y, QUESTION, TEXT) + 22.0;
        s.rise(from, 1, m.since);

        let from = s.items.len();
        let mut why = None;
        match card {
            Card::Halves(c) => {
                for (i, (name, figure)) in c.answers.iter().enumerate() {
                    let top = y + i as f32 * HALF_H;
                    s.rule(top);
                    self.half(s, top, i, name, figure, c.right);
                }
                y += 2.0 * HALF_H;
                s.rule(y);
                y += 1.0;
                why = answer.map(|_| c.why.as_str());
            }
            Card::Statement(_) | Card::Dilemma(_) => {
                y += 6.0;
                s.rule(y);
                y += 1.0;
                s.fill(W / 2.0, y, 1.0, SAY_H, 0.0, EDGE);
                for (i, yes) in [true, false].into_iter().enumerate() {
                    self.say_cell(s, i as f32 * W / 2.0, y, yes, card);
                }
                y += SAY_H;
                s.rule(y);
                y += 1.0;
                why = match (card, answer) {
                    (Card::Statement(c), Some(_)) => Some(c.why.as_str()),
                    (Card::Dilemma(c), Some(Answer::Said(yes))) => Some(if yes { c.yes.as_str() } else { c.no.as_str() }),
                    _ => None,
                };
            }
            Card::Number(c) => {
                let ok = run.told().last().is_some_and(|t| t.ok);
                let shown = if answer.is_some() { grouped(m.rolled.round() as u64) } else { self.number_text() };
                let color = if answer.is_some() && ok { GREEN } else { TEXT };
                // A long number takes the size that fits.
                let style = Style { size: (104.0 * INNER / HERO.tracked(-0.036).width(&shown).max(INNER)).floor(), ..HERO.tracked(-0.036) };
                s.text(shown.clone(), PAD - 4.0, y - 4.0, INNER + 8.0, NUMBER_H, style, color, Align::Left);
                if answer.is_none() {
                    if self.typed.is_some() {
                        s.fill(PAD + style.width(&shown) + 2.0, y + 14.0, 3.0, NUMBER_H - 36.0, 1.5, Color::white(1.0));
                    }
                    s.hit(0.0, y - 4.0, W, NUMBER_H, Action::Number);
                    // Lit while the keyboard is on the number: a ring would cut its comma.
                    let ink = if self.keys && self.focus() == Some(Action::Number) { TEXT } else { SECONDARY };
                    s.text("Drag the number, or type it", PAD, y + NUMBER_H + 2.0, INNER, 24.0, SMALL, ink, Align::Left);
                    y += NUMBER_H + 48.0;
                } else {
                    y += NUMBER_H - 4.0;
                    why = Some(c.why.as_str());
                }
            }
        }
        s.rise(from, 2, m.since);
        if let Some(why) = why {
            y += self.tell(s, y, why, card);
        }
        self.strip(s, y);
        let right = match (answer, card) {
            (Some(_), _) => Some((if run.finished() { "See the day" } else { "Next" }, Action::Next, true)),
            (None, Card::Number(_)) => Some(("Check", Action::Check, true)),
            _ => None,
        };
        foot(s, y + STRIP_H, ("Stop", Action::Leave), right);
        self.ring(s);
    }

    /// Why, under the answers: it arrives once the card is answered.
    fn tell(&self, s: &mut Scene, y: f32, why: &str, card: Card) -> f32 {
        let from = s.items.len();
        let mut at = y + 18.0;
        if let (Card::Number(c), Some(Answer::Number(v))) = (card, self.run.answer()) {
            let ok = self.run.told().last().is_some_and(|t| t.ok);
            let said = if v == c.answer { "Exactly.".to_string() } else { format!("You said {}.", grouped(v.round() as u64)) };
            s.text(said, PAD, at, INNER, TELL.line, Style { weight: Weight::Bold, ..TELL }, if ok { GREEN } else { AMBER }, Align::Left);
            at += TELL.line;
        }
        at += s.paragraph(why, PAD, at, INNER, TELL, TEXT);
        let share = self.motion.told;
        s.items[from..].iter_mut().for_each(|i| i.arriving(12.0 * (1.0 - share), share));
        at + 20.0 - y
    }

    /// One answer: white runs in from the left as far as you are sure, green over the right one once it is told.
    fn half(&self, s: &mut Scene, y: f32, i: usize, name: &str, figure: &str, right: usize) {
        let action = Action::Half(i);
        let told = self.run.answer();
        let style = if name.chars().count() > LONG { LONG_NAME } else { NAME };
        // A name never runs into its figure: a very long one is set a little smaller.
        let room = INNER - FIGURE.width(figure) - 20.0;
        let style = Style { size: (style.size * (room / style.width(name)).min(1.0)).floor(), ..style };
        let words = |s: &mut Scene, ink: Color, note: Color| {
            s.text(name, PAD - 2.0, y, INNER, HALF_H, style, ink, Align::Left);
            match (told, self.lean) {
                (Some(_), _) => s.text(figure, PAD, y, INNER, HALF_H, FIGURE, note.alpha(note.a * self.motion.told), Align::Right),
                (None, Some((at, f))) if at == i => s.text(format!("{}% sure", sureness(f)), PAD, y, INNER, HALF_H, SURENESS, note, Align::Right),
                _ => {}
            }
        };
        let ink = match told {
            None => TEXT,
            Some(Answer::Half(p)) if p == i && i != right => AMBER,
            Some(_) => Color::white(0.5),
        };
        words(s, ink, ink);
        let fill = self.motion.fill[i];
        if fill > 0.0 {
            let mut over = Scene::panel(W);
            over.items.clear();
            over.fill(0.0, y, W, HALF_H, 0.0, if told.is_some() && i == right { GREEN } else { ACTION });
            words(&mut over, INK, INK);
            s.items.push(Item::Clip { x: 0.0, y, w: W * fill, h: HALF_H, items: over.items });
        }
        if told.is_none() {
            s.hit(0.0, y, W, HALF_H, action);
        }
    }

    fn say_cell(&self, s: &mut Scene, x: f32, y: f32, yes: bool, card: Card) {
        let action = Action::Say(yes);
        let said = if let Some(Answer::Said(v)) = self.run.answer() { Some(v) } else { None };
        let (fill, ink) = match (said, card) {
            (None, _) if self.hot(action) => (Some(ACTION), INK),
            (None, _) => (None, TEXT),
            (Some(v), Card::Statement(c)) => match (v == yes, c.holds == yes) {
                (true, true) => (Some(GREEN), INK),
                (true, false) => (None, AMBER),
                (false, true) => (None, GREEN),
                (false, false) => (None, Color::white(0.3)),
            },
            (Some(v), _) if v == yes => (Some(ACTION), INK),
            _ => (None, Color::white(0.3)),
        };
        if let Some(color) = fill {
            s.fill(x, y, W / 2.0, SAY_H, 0.0, color);
        }
        s.icon(if yes { Icon::Check } else { Icon::X }, x + (W / 2.0 - MARK) / 2.0, y + (SAY_H - MARK) / 2.0, MARK, ink);
        if said.is_none() {
            s.hit(x, y, W / 2.0, SAY_H, action);
        }
    }

    pub(super) fn lay_end(&self, s: &mut Scene) {
        let (run, m) = (&self.run, &self.motion);
        let right = run.right();
        let from = s.items.len();
        s.text(crate::journal::date_label(self.date), PAD, LINE_Y, INNER, 20.0, LINE, TEXT, Align::Left);
        s.rise(from, 0, m.since);
        let from = s.items.len();
        s.text(clock(HOURS[right]), PAD - 3.0, TITLE_Y - 2.0, INNER, 104.0, HERO, TEXT, Align::Left);
        s.rise(from, 1, m.since);
        let mut y = TITLE_Y + 108.0;
        let from = s.items.len();
        let line = if right == CARDS { "The whole day. All seven.".to_string() } else { format!("{right} of {CARDS} right. {} short of nightfall.", count(CARDS - right)) };
        s.text(line, PAD, y, INNER, 32.0, UNDER, TEXT, Align::Left);
        s.rise(from, 2, m.since);
        y += 52.0;
        // What is worth keeping: the first two that were missed.
        for (i, card) in run.missed().take(2).enumerate() {
            let from = s.items.len();
            s.fill(PAD, y, INNER, 1.0, 0.0, Color::white(0.12));
            y += 13.0;
            // Each with its answer, or a false statement would stand there as a fact.
            let title = match card {
                Card::Halves(c) => format!("{} {}", c.q, c.answers[c.right].0),
                Card::Number(c) => format!("{} {}", c.q, grouped(c.answer.round() as u64)),
                Card::Statement(c) => format!("{} {}", c.q, if c.holds { "True." } else { "Not true." }),
                Card::Dilemma(_) => continue,
            };
            y += s.paragraph(title, PAD, y, INNER, CHOSEN, TEXT);
            let why = match card {
                Card::Halves(c) => &c.why,
                Card::Statement(c) => &c.why,
                Card::Number(c) => &c.why,
                Card::Dilemma(_) => continue,
            };
            y += s.paragraph(why, PAD, y, INNER, SMALL, SECONDARY) + 12.0;
            s.rise(from, 3 + i, m.since);
        }
        let (sure, held) = run.sure();
        if sure > 1 {
            s.fill(PAD, y, INNER, 1.0, 0.0, Color::white(0.12));
            s.text(format!("You were sure {sure} times, and right {held}."), PAD, y + 13.0, INNER, 24.0, SMALL, SECONDARY, Align::Left);
            y += 55.0;
        }
        self.strip(s, y);
        foot(s, y + STRIP_H, (Place::Board.title(), Action::Board), Some(("Done", Action::Leave, true)));
        self.ring(s);
    }

    pub(super) fn lay_board(&self, s: &mut Scene, b: &Board) {
        let m = &self.motion;
        let from = s.items.len();
        s.text(self.said.clone(), PAD, LINE_Y, INNER, 20.0, LINE, TEXT, Align::Left);
        s.rise(from, 0, m.since);
        let from = s.items.len();
        let title = match (b.over(), b.won()) {
            (false, _) => "Five groups of four",
            (true, true) => "All five.",
            (true, false) => "The sun is down.",
        };
        let mut y = TITLE_Y + s.heading(title, TITLE_Y, QUESTION, TEXT) + 20.0;
        s.rise(from, 1, m.since);
        let from = s.items.len();
        s.rule(y);
        y += 1.0;
        for (i, &g) in b.shown().iter().enumerate() {
            let top = y + i as f32 * WORD_H;
            let (name, words) = b.group(g);
            let mut band = Vec::new();
            std::mem::swap(&mut s.items, &mut band);
            s.fill(0.0, top, W, WORD_H, 0.0, GROUPS[g]);
            s.text(name, PAD, top + 8.0, INNER, 22.0, Style::new(18.0, Weight::Bold, 22.0).tracked(-0.015), INK, Align::Left);
            s.text(words, PAD, top + 30.0, INNER, 20.0, Style::new(15.0, Weight::Regular, 20.0), INK, Align::Left);
            std::mem::swap(&mut s.items, &mut band);
            s.items.push(Item::Clip { x: 0.0, y: top, w: W * m.band(i), h: WORD_H, items: band });
        }
        y += b.shown().len() as f32 * WORD_H;
        let rows = b.left().div_ceil(4);
        for row in 0..rows {
            s.rule(y + (row + 1) as f32 * WORD_H - 1.0);
        }
        for col in 1..4 {
            s.fill(col as f32 * WORD_W - 1.0, y, 1.0, rows as f32 * WORD_H, 0.0, EDGE);
        }
        for (i, word) in b.words().enumerate() {
            let (cx, cy) = ((i % 4) as f32 * WORD_W, y + (i / 4) as f32 * WORD_H);
            let (dx, dy) = m.glide.get(i).copied().unwrap_or_default();
            let (x, top) = (cx + dx + if b.is_picked(i) { m.shake() } else { 0.0 }, cy + dy);
            let action = Action::Word(i);
            if b.is_picked(i) {
                s.fill(x, top, WORD_W, WORD_H - 1.0, 0.0, ACTION);
            } else if self.hot(action) {
                s.stroke(x, top, WORD_W - 1.0, WORD_H - 1.0, 0.0, 1.0, Color::white(0.5));
            }
            let (style, ink) = if b.is_picked(i) { (CHOSEN, INK) } else { (CELL, TEXT) };
            s.text(word, x, top, WORD_W, WORD_H, style.tracked(-0.012), ink, Align::Center);
            s.hit(cx, cy, WORD_W, WORD_H, action);
        }
        y += rows as f32 * WORD_H;
        s.rise(from, 2, m.since);
        if b.over() {
            foot(s, y, ("Another", Action::Board), Some(("Done", Action::Leave, true)));
        } else {
            foot(s, y, ("Stop", Action::Leave), Some(("Check", Action::Check, b.ready())));
            // Shuffle stands between them, in the left cell's second half.
            if let Some(stop) = s.hits.iter_mut().find(|h| h.action == Action::Leave) {
                stop.w = WORD_W;
            }
            s.fill(WORD_W, y, 1.0, FOOT_H, 0.0, EDGE);
            s.text("Shuffle", WORD_W, y, WORD_W, FOOT_H, CELL, SECONDARY, Align::Center);
            s.hit(WORD_W, y, WORD_W, FOOT_H, Action::Shuffle);
        }
        self.ring(s);
    }

    /// The number as it stands, or as it is typed.
    fn number_text(&self) -> String {
        match &self.typed {
            Some(t) if t.is_empty() => String::new(),
            Some(t) => grouped(t.parse().unwrap_or(0)),
            None => grouped(self.run.number.round() as u64),
        }
    }

    /// Where the keyboard is, once it is used.
    fn ring(&self, s: &mut Scene) {
        if self.keys
            && let Some(hit) = self.focus().filter(|a| *a != Action::Number).and_then(|a| s.hit_of(a))
        {
            s.ring(hit);
        }
    }
}

/// How sure a press is, by where in its half it lands: 50% at the left edge, 99% at the right.
pub(super) fn sureness(f: f32) -> u8 {
    (50.0 + f.clamp(0.0, 1.0) * 49.0).round() as u8
}
