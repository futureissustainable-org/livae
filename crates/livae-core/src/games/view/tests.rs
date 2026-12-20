use super::*;
use crate::games::dial::Dial;
use crate::games::digits::Digits;
use crate::games::flaw::Flaw;
use crate::games::sharp::{self, Drill, ROUNDS};
use crate::games::state::Round;
use crate::games::verdict::{Reason, Verdict};
use crate::games::{lexis, pulse, timeline, Rng};
use chrono::TimeDelta;

fn day(n: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 1).unwrap() + TimeDelta::days(n)
}

/// `id` on `date`, kept nowhere.
fn game(id: GameId, date: NaiveDate) -> Session {
    Session::new(Place::Game(id), date, None)
}

/// Press `action` the way a pointer does: down and up on the middle of its place.
fn press(s: &mut Session, action: Action) -> Outcome {
    let scene = s.scene();
    let hit = scene.hit_of(action).unwrap_or_else(|| panic!("{action:?} cannot be pressed in {:?}: {:?}", s.place(), scene.hits.iter().map(|h| h.action).collect::<Vec<_>>()));
    let (x, y) = (hit.x + hit.w / 2.0, hit.y + hit.h / 2.0);
    assert_eq!(scene.action_at(x, y), Some(action), "{action:?} is covered by something else");
    s.pointer_down(x, y);
    s.pointer_up(x, y)
}

fn has(s: &Session, text: &str) -> bool {
    s.scene().texts().iter().any(|t| t.contains(text))
}

fn footer(s: &Session) -> (String, String) {
    let scene = s.scene();
    let texts = scene.texts();
    (texts[texts.len() - 2].to_string(), texts[texts.len() - 1].to_string())
}

/// A single line fits its box when the font's own widths say so (with a point of slack for rounding).
fn fits(item: &Item) -> Result<(), String> {
    let Item::Text { text, w, h, size, weight, wrap, line, tabular, caps, .. } = item else { return Ok(()) };
    let width = metrics::width(text, *size, *weight, *tabular, *caps);
    if !*wrap {
        return if width <= *w + 1.0 { Ok(()) } else { Err(format!("{text:?} is {width:.0} wide in a box of {w:.0}")) };
    }
    let lines = metrics::lines(text, *w, *size, *weight) as i32;
    let room = (*h / *line).floor() as i32;
    if lines <= room { Ok(()) } else { Err(format!("{text:?} needs {lines} lines of {line} in a box {h:.0} high")) }
}

fn check(scene: &Scene, what: &str) {
    assert!(scene.w > 0.0 && scene.h > 0.0);
    for item in &scene.items {
        if let Err(e) = fits(item) {
            panic!("{what}: {e}");
        }
        assert!(!matches!(item, Item::Text { text, .. } if text.contains('\u{2014}')), "{what}: {item:?} has an em dash");
        // Nothing is placed outside the panel (a glow and the thread's bow may reach a little past a box).
        let (x, y, w, h) = match *item {
            Item::Fill { x, y, w, h, .. } | Item::Stroke { x, y, w, h, .. } | Item::Text { x, y, w, h, .. } | Item::Lane { x, y, w, h } => (x, y, w, h),
            Item::Icon { x, y, size, .. } => (x, y, size, size),
            Item::Hairline { x, y, w } => (x, y, w, 1.0),
            Item::Line { x1, y1, x2, y2, .. } => (x1.min(x2), y1.min(y2), (x1 - x2).abs(), (y1 - y2).abs()),
            Item::Curve { .. } | Item::Triangle { .. } | Item::Glow { .. } | Item::Arc { .. } => continue,
        };
        assert!(x >= -12.0 && y >= -12.0 && x + w <= scene.w + 12.0 && y + h <= scene.h + 12.0, "{what}: {item:?} lies outside {}x{}", scene.w, scene.h);
        assert!(w >= 0.0 && h >= 0.0, "{what}: {item:?}");
    }
    for hit in &scene.hits {
        assert!(hit.x >= 0.0 && hit.y >= 0.0 && hit.x + hit.w <= scene.w + 0.5 && hit.y + hit.h <= scene.h + 0.5 && hit.w >= 28.0 && hit.h >= 28.0, "{what}: {hit:?}");
    }
}

#[test]
fn every_page_opens_with_its_header_and_footer() {
    let places = GameId::DRILLS.into_iter().chain(GameId::ARCHIVE).map(Place::Game).chain([Place::Sharp, Place::Drills]);
    let mut tallest: f32 = 0.0;
    for place in places {
        assert_eq!(Place::from_id(place.id()), Some(place));
        let s = Session::new(place, day(0), None);
        let scene = s.scene();
        check(&scene, place.id());
        assert_eq!((scene.w, scene.h), s.size());
        assert!(scene.h >= 480.0 && scene.h <= 700.0, "{place:?}: {} high", scene.h);
        tallest = tallest.max(scene.h);
        assert_eq!(footer(&s), ("Snooze 15m".to_string(), if place == Place::Drills { "Back to note" } else { "Skip to note" }.to_string()), "{place:?}");
        for action in [Action::Back, Action::Dismiss, Action::Proceed] {
            assert!(scene.hit_of(action).is_some(), "{place:?} lacks {action:?}");
        }
        assert!(!s.finished());
    }
    assert_eq!(Place::from_id("chess"), None);
    // What a host must have room and glass for before it knows the page: the one width, the tallest height.
    assert_eq!(LARGEST, (W, tallest));
}

#[test]
fn every_question_of_every_drill_fits_its_panel() {
    // Open, at its widest, and answered right and wrong, where the long texts show.
    let show = |drill: Drill, what: &str| {
        let mut s = game(GameId::Flaw, day(0));
        let Game::Run(run) = &mut s.game else { unreachable!() };
        run.drill = drill;
        check(&s.scene(), what);
        s
    };
    for at in 0..Flaw::count() {
        let what = Flaw::new(at).item().why.0;
        let mut s = show(Drill::Flaw(Flaw::new(at)), what);
        let item = Flaw::new(at).item();
        // A clause that nearly fills its line could break one way here and another in the app: none does.
        if let crate::games::flaw::Sheet::Text { lines, .. } = item.sheet {
            for (_, text) in lines {
                let n = |room: f32| metrics::lines(text, flaw::TEXT_W * room, LABEL.size, LABEL.weight);
                assert_eq!(n(0.985), n(1.035), "{text:?} nearly fills a line");
            }
        }
        // Every part can be pressed, lies in the sheet, and is not covered.
        for i in 0..item.parts() {
            let hit = s.scene().hit_of(Action::Part(i)).unwrap();
            assert!(hit.y >= run::BODY_Y && hit.y + hit.h <= run::BODY_Y + run::BODY_H, "{what}: part {i} at {hit:?}");
            press(&mut s, Action::Part(i));
            check(&s.scene(), what);
        }
        let mut wrong = s.clone();
        press(&mut wrong, Action::Part((item.flaw + 1) % item.parts()));
        press(&mut wrong, Action::Sure(2));
        check(&wrong.scene(), what);
        press(&mut s, Action::Part(item.flaw));
        press(&mut s, Action::Sure(1));
        check(&s.scene(), what);
        assert!(has(&s, item.why.0) && has(&s, item.why.1) && has(&s, "+60 points") && has(&wrong, "\u{2212}130 points"));
    }
    for at in 0..Dial::count() {
        let what = Dial::new(at).prompt().q;
        for f in [(0.0, 0.1), (0.4, 0.6), (0.9, 1.0)] {
            let mut g = Dial::new(at);
            for f in [f.0, f.1] {
                g.grab(if f == 0.0 || f == 0.4 || f == 0.9 { -1.0 } else { 2.0 });
                g.drag(f);
            }
            let mut s = show(Drill::Dial(g.clone()), what);
            press(&mut s, Action::Sure(0));
            check(&s.scene(), what);
            assert!(has(&s, g.prompt().why) && has(&s, g.prompt().how));
        }
    }
    for at in 0..Verdict::count() {
        let what = Verdict::new(at, Rng::new(0)).duel().why.0;
        for seed in 0..4 {
            let mut s = show(Drill::Verdict(Verdict::new(at, Rng::new(seed))), what);
            press(&mut s, Action::Side(seed as usize % 2));
            check(&s.scene(), what);
            press(&mut s, Action::Reason(Reason::ALL[seed as usize]));
            check(&s.scene(), what);
            assert!(has(&s, what));
        }
    }
    for at in 0..Digits::count() {
        for seed in 0..40 {
            let mut s = show(Drill::Digits(Digits::new(at, Rng::new(seed))), "digits");
            let Game::Run(run) = &s.game else { unreachable!() };
            let Drill::Digits(g) = &run.drill else { unreachable!() };
            let steps = g.sum().steps.clone();
            "999999".chars().for_each(|c| {
                press(&mut s, Action::Pad(c));
            });
            check(&s.scene(), "digits, typed");
            press(&mut s, Action::Submit);
            check(&s.scene(), "digits, answered");
            assert!(steps.iter().all(|step| has(&s, step)));
        }
    }
}

#[test]
fn a_year_of_every_game_fits_its_panel() {
    // Every board, milestone and question of the archive, laid out and measured with the font's own widths: at the
    // start, and at the end of each game where the long texts (reasons, banners, results) show.
    for n in 0..370 {
        for id in GameId::ARCHIVE {
            let mut s = game(id, day(n));
            check(&s.scene(), &format!("{id:?} on day {n}"));
            finish(&mut s);
            assert!(s.finished(), "{id:?} on day {n} did not finish");
            check(&s.scene(), &format!("{id:?} on day {n}, finished"));
        }
    }
}

/// Play a session to its end through presses (and, for Pulse, the clock).
fn finish(s: &mut Session) {
    let date = s.date();
    let Place::Game(id) = s.place() else { panic!("no game") };
    match id {
        GameId::Flaw | GameId::Dial | GameId::Verdict | GameId::Digits => {
            for _ in 0..ROUNDS {
                answer(s, true);
                press(s, Action::Proceed);
            }
        }
        GameId::Groups => {
            for group in 0..3 {
                let Game::Groups(g) = &s.game else { unreachable!() };
                let words = g.words();
                let places: Vec<usize> = g.board()[group].words.iter().map(|w| words.iter().position(|x| x == w).unwrap()).collect();
                for p in places {
                    press(s, Action::Word(p));
                }
                check(&s.scene(), "groups, four picked");
                press(s, Action::Submit);
            }
        }
        GameId::Lexis => {
            for c in lexis::answer(date).to_uppercase().chars() {
                press(s, Action::Letter(c));
            }
            press(s, Action::Enter);
        }
        GameId::Pulse => {
            press(s, Action::Play);
            for i in 0..pulse::STEPS {
                let Game::Pulse(g) = &s.game else { unreachable!() };
                if g.is_match(i) {
                    press(s, Action::Match);
                }
                s.tick(pulse::STEP_MS);
            }
        }
        GameId::Chrono => {
            press(s, Action::Lock);
        }
        GameId::Trivia => {
            for round in 0..3 {
                press(s, Action::Answer(round));
                check(&s.scene(), "trivia, answered");
                if !s.finished() {
                    assert_eq!(footer(s).1, "Next question");
                    assert_eq!(press(s, Action::Proceed), Outcome::Redraw);
                }
            }
        }
    }
}

/// Answer the drill's round on screen: right, or as wrong as can be.
fn answer(s: &mut Session, right: bool) {
    let Game::Run(run) = &mut s.game else { panic!("no drill on screen") };
    match &mut run.drill {
        Drill::Flaw(g) => {
            let part = if right { g.item().flaw } else { (g.item().flaw + 1) % g.item().parts() };
            press(s, Action::Part(part));
            press(s, Action::Sure(if right { 1 } else { 2 }));
        }
        Drill::Dial(g) => {
            let f = g.prompt().fraction(g.prompt().answer);
            // Open the range first, so neither handle stops at the other.
            for (end, to) in [(2.0, 1.0), (-1.0, if right { f - 0.03 } else { 0.0 }), (2.0, if right { f + 0.03 } else { f - 0.012 })] {
                g.grab(end);
                g.drag(to);
            }
            press(s, Action::Sure(1));
        }
        Drill::Verdict(g) => {
            let (side, reason) = (if right { g.winner() } else { 1 - g.winner() }, g.duel().reason);
            press(s, Action::Side(side));
            press(s, Action::Reason(reason));
        }
        Drill::Digits(g) => {
            let typed = if right { format!("{:.0}", g.sum().answer * 1000.0) } else { "1".into() };
            // Through the keyboard: figures, then the point three from the end.
            let (whole, rest) = typed.split_at(typed.len().saturating_sub(3));
            let text = if right && g.sum().answer < 1000.0 { format!("{whole}.{rest}") } else if right { whole.into() } else { typed.clone() };
            for c in text.chars().take(7) {
                s.key(Key::Char(c), false);
            }
            s.key(Key::Enter, false);
        }
    }
    assert!(matches!(&s.game, Game::Run(run) if run.answered()));
}

#[test]
fn a_daily_sharp_is_played_kept_and_summed_up() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join(state::FILE);
    let date = day(3);
    let mut s = Session::new(Place::Sharp, date, Some(store.clone()));
    let drills = sharp::today(date);
    assert!(has(&s, drills[0].title()) && has(&s, " points"));
    let size = s.size();
    answer(&mut s, true);
    assert_eq!(footer(&s).1, "Next");
    assert_eq!(GamesState::load(&store).rounds.len(), 1, "written the moment it is answered");
    assert_eq!(press(&mut s, Action::Proceed), Outcome::Redraw);
    assert!(has(&s, drills[1].title()) && s.size() == size, "the panel stays as it is from round to round");
    // Closed and started again: round two, with the points of round one.
    let mut s = Session::new(Place::Sharp, date, Some(store.clone()));
    let first = GamesState::load(&store).rounds[0].points;
    assert!(first > 0 && has(&s, drills[1].title()) && has(&s, &run::signed(first)));
    answer(&mut s, false);
    press(&mut s, Action::Proceed);
    answer(&mut s, true);
    assert_eq!((footer(&s).1.as_str(), s.finished()), ("See today", true));
    assert_eq!(press(&mut s, Action::Proceed), Outcome::Resize);
    // The summary: the score, each round with how it went, and both cards.
    let log = GamesState::load(&store);
    let total = log.score(date).unwrap();
    check(&s.scene(), "summary");
    assert!(has(&s, "Daily Sharp") && has(&s, &run::signed(total)) && has(&s, "Last 7 days") && has(&s, "Shows after 10 bets"));
    for r in &log.rounds {
        assert!(has(&s, &r.note()) && has(&s, &run::signed(r.points)), "{r:?}");
    }
    assert_eq!(footer(&s), ("All drills".to_string(), "Back to note".to_string()));
    assert_eq!(s.clone().key(Key::Enter, false), Outcome::Back);
    // Opened again today it is the summary; a new day deals new rounds.
    let mut again = Session::new(Place::Sharp, date, Some(store.clone()));
    assert!(has(&again, "Last 7 days"));
    assert_eq!(press(&mut again, Action::Open(Place::Drills)), Outcome::Resize);
    assert_eq!(again.place(), Place::Drills);
    assert!(Session::new(Place::Sharp, day(4), Some(store)).scene().hit_of(Action::Dismiss).is_some());
}

/// Eight weeks of play: sure of too much at first, then better.
fn practised(date: NaiveDate) -> GamesState {
    let mut log = GamesState::default();
    let mut dice = Rng::new(5);
    for back in (0..56).rev() {
        let then = date - TimeDelta::days(back);
        if back > 0 && dice.chance(5) {
            continue;
        }
        for id in sharp::today(then) {
            let level = dice.below(3);
            let chance = match level {
                0 => 52,
                1 => 64 + (56 - back as usize) / 4,
                _ => 74 + (56 - back as usize) / 3,
            };
            let ok = dice.below(100) < chance;
            let staked = matches!(id, GameId::Flaw | GameId::Dial);
            let points = if staked { let (win, loss) = sharp::stake(level, 0.9); if ok { win } else { loss } } else if ok { 52 } else { 0 };
            log.add(Round { day: state::key(then), game: id.id().into(), q: String::new(), sure: staked.then_some(sharp::SURE[level]), ok, points, daily: true });
        }
    }
    log
}

#[test]
fn the_summary_and_the_drills_show_eight_weeks() {
    let mut s = Session::new(Place::Drills, day(3), None);
    s.log = practised(day(3));
    s.open(Place::Sharp);
    check(&s.scene(), "summary of eight weeks");
    assert!(has(&s, "You say ") && has(&s, ", you are right ") && has(&s, " a round, ") && has(&s, " bets in 90 days"));
    press(&mut s, Action::Open(Place::Drills));
    let scene = s.scene();
    check(&scene, "drills of eight weeks");
    assert_eq!(scene.texts().iter().filter(|t| t.ends_with("% right")).count(), 4);
    assert!(scene.items.iter().filter(|i| matches!(i, Item::Curve { .. })).count() >= 12, "a trend on each card");
    // Scores far below and above fit too.
    for points in [-130, 70] {
        let mut s = Session::new(Place::Drills, day(3), None);
        for n in 0..7 {
            for id in sharp::today(day(3 - n)) {
                s.log.add(Round { day: state::key(day(3 - n)), game: id.id().into(), q: String::new(), sure: Some(95), ok: points > 0, points, daily: true });
            }
        }
        s.open(Place::Sharp);
        check(&s.scene(), "summary, all the same");
        assert!(has(&s, &run::signed(3 * points)));
    }
}

#[test]
fn all_drills_lead_to_each_game_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join(state::FILE);
    let mut s = Session::new(Place::Drills, day(0), Some(store.clone()));
    assert!(has(&s, "All drills") && has(&s, "Just for fun"));
    for id in GameId::DRILLS.into_iter().chain(GameId::ARCHIVE) {
        assert_eq!(press(&mut s, Action::Open(Place::Game(id))), Outcome::Resize, "{id:?}");
        assert!(has(&s, id.title()) && s.place() == Place::Game(id));
        // "<" and Esc go back to the page, "Skip to note" to the note.
        assert_eq!(press(&mut s.clone(), Action::Proceed), Outcome::Back, "{id:?}");
        assert_eq!(s.key(Key::Escape, false), Outcome::Resize, "{id:?}");
        assert_eq!(s.place(), Place::Drills);
        press(&mut s, Action::Open(Place::Game(id)));
        finish(&mut s);
        if GameId::ARCHIVE.contains(&id) {
            // The clock stops with the game.
            let clock = s.clock();
            s.tick(5000);
            assert_eq!((s.clock(), footer(&s).1.as_str()), (clock, "Continue"), "{id:?}");
            press(&mut s, Action::Proceed);
        }
        assert_eq!(s.place(), Place::Drills, "{id:?}");
    }
    let log = GamesState::load(&store);
    assert!(GameId::ARCHIVE.into_iter().all(|g| log.result(day(0), g).is_some()));
    assert_eq!((log.rounds.len(), log.rounds.iter().any(|r| r.daily)), (12, false));
    assert_eq!(s.scene().items.iter().filter(|i| matches!(i, Item::Icon { icon: Icon::Check, .. })).count(), 5);
    // Practising again deals other questions.
    let asked: std::collections::HashSet<&String> = log.rounds.iter().filter(|r| r.game == "flaw").map(|r| &r.q).collect();
    assert_eq!(asked.len(), 3);
    // The keyboard walks the tiles and opens one.
    let mut s = Session::new(Place::Drills, day(0), None);
    for key in [Key::Right, Key::Down, Key::Down, Key::Down, Key::Left, Key::Up] {
        assert_eq!(s.key(key, false), Outcome::Redraw);
    }
    check(&s.scene(), "drills, by keyboard");
    s.key(Key::Enter, false);
    assert!(matches!(s.place(), Place::Game(_)));
    // A game left half played goes on where it stopped.
    let mut s = Session::new(Place::Drills, day(0), None);
    press(&mut s, Action::Open(Place::Game(GameId::Lexis)));
    s.key(Key::Char('q'), false);
    s.tick(9000);
    press(&mut s, Action::Back);
    press(&mut s, Action::Open(Place::Game(GameId::Lexis)));
    let Game::Lexis(g) = &s.game else { unreachable!() };
    assert_eq!((g.typing(), s.clock().as_str()), ("Q", "0:09"));
}

#[test]
fn the_note_is_one_quiet_screen() {
    use note::{Face, Press};
    let habits = vec![("Exercise".to_string(), Some(true)), ("Metacognitive distancing".to_string(), None)];
    let face = Face { date: Some(day(6)), day: Some(3), habits, chars: 45, dismiss: "Snooze 15 min".into(), ..Face::default() };
    let laid = face.lay();
    check(&laid.scene, "note");
    // The date, the five words, the habits' names, More, the dismiss text and Save: no counter sentence, no hint,
    // no streak, no game card.
    assert_eq!(laid.scene.texts(), ["Monday, 07.12.2026", "Bad", "Ok", "Decent", "Great", "Perfect", "Exercise", "Metacognitive distancing", "More", "Save", "Snooze 15 min"]);
    // Only the chosen word is tinted, in its own colour; each habit has a check and a cross.
    let tinted: Vec<Color> = laid.scene.items.iter().filter_map(|i| if let Item::Fill { color, .. } = i { (0..5).any(|d| color.alpha(1.0) == Color::day(d)).then_some(*color) } else { None }).collect();
    assert_eq!(tinted, [Color::day(3).alpha(0.2)]);
    // The chosen word itself stays in the text colour: no day colour carries a word at this size.
    assert!(laid.scene.items.iter().all(|i| !matches!(i, Item::Text { color, .. } if (0..5).any(|d| *color == Color::day(d)))));
    let icons = |icon: Icon| laid.scene.items.iter().filter(|i| matches!(i, Item::Icon { icon: j, .. } if *j == icon)).count();
    assert_eq!((icons(Icon::Check), icons(Icon::X), icons(Icon::SlidersVertical)), (2, 2, 1));
    // Half the floor: the hairline under the note is half full; Save waits at 45%.
    let (x, y, w, h) = laid.note;
    let lines: Vec<f32> = laid.scene.items.iter().filter_map(|i| if let Item::Fill { y: fy, w: fw, h: 1.0, .. } = i { (*fy == y + h + 12.0).then_some(*fw) } else { None }).collect();
    assert_eq!(lines, [w, (w / 2.0).round()]);
    assert!(laid.scene.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == ACTION.alpha(0.45))));
    assert_eq!((x, w), (note::SIDE, note::INNER));
    // Every press lands where it is drawn; a check or a cross takes it on the whole 32 pt square around its circle.
    let yes = laid.scene.hit_of(Action::Note(Press::Yes(0))).unwrap();
    assert_eq!((yes.w, yes.h), (32.0, 32.0));
    for a in [Action::Note(Press::Day(0)), Action::Note(Press::Yes(1)), Action::Note(Press::No(0)), Action::Note(Press::Habit(1)), Action::Note(Press::More), Action::Dismiss, Action::Note(Press::Save)] {
        let hit = laid.scene.hit_of(a).unwrap();
        assert_eq!(laid.scene.action_at(hit.x + hit.w / 2.0, hit.y + hit.h / 2.0), Some(a), "{a:?}");
    }
    // Complete: the floor full, Save lit; a failed save says so above the footer, and the panel grows by its line.
    let done = Face { chars: 120, complete: true, ..face.clone() }.lay();
    assert!(done.scene.items.iter().any(|i| matches!(i, Item::Fill { color, .. } if *color == ACTION)));
    let failed = Face { error: true, ..face.clone() }.lay();
    check(&failed.scene, "note, failed");
    assert!(failed.scene.texts().contains(&note::ERROR_TEXT) && failed.scene.h > laid.scene.h);
}

#[test]
fn many_habits_wrap_and_none_leave_no_gap() {
    use note::{Face, Press};
    let few = Face { dismiss: "Close".into(), ..Face::default() }.lay();
    let habits: Vec<(String, Option<bool>)> = ["Exercise", "Metacognitive distancing", "Read 20 pages", "No sugar", "Walk after lunch", "Stretch"].iter().map(|n| (n.to_string(), Some(false))).collect();
    let many = Face { habits, dismiss: "Close".into(), ..Face::default() }.lay();
    check(&many.scene, "note, six habits");
    assert!(many.note.1 > few.note.1 + 2.0 * 32.0, "the note moves down by the habits' lines");
    // Nothing overlaps: every press has its own room.
    for (i, a) in many.scene.hits.iter().enumerate() {
        for b in &many.scene.hits[i + 1..] {
            let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
            assert!(apart, "{:?} and {:?}", a.action, b.action);
        }
        assert!(a.x >= 0.0 && a.x + a.w <= note::W, "{:?}", a.action);
    }
    // The keyboard goes top down and round: the day, each habit, the note, More, the dismiss text, Save.
    let stops = note::stops(Some(2), 2);
    assert_eq!(stops, [Some(Action::Note(Press::Day(2))), Some(Action::Note(Press::Habit(0))), Some(Action::Note(Press::Habit(1))), None, Some(Action::Note(Press::More)), Some(Action::Dismiss), Some(Action::Note(Press::Save))]);
    assert_eq!(note::tab(None, None, 0, false), Some(Action::Note(Press::More)));
    assert_eq!(note::tab(Some(Action::Note(Press::Save)), None, 0, false), Some(Action::Note(Press::Day(0))));
    assert_eq!(note::tab(Some(Action::Note(Press::Day(4))), Some(4), 1, true), Some(Action::Note(Press::Save)));
    assert_eq!(note::tab(Some(Action::Note(Press::Yes(0))), None, 1, false), None);
    // The arrows: along the day's words and no further, Yes and No on a habit, nothing elsewhere.
    let arrow = |at, by| note::arrow(Some(Action::Note(at)), by);
    assert_eq!((arrow(Press::Day(3), 1), arrow(Press::Day(4), 1), arrow(Press::Day(0), -1)), (Some(Action::Note(Press::Day(4))), Some(Action::Note(Press::Day(4))), Some(Action::Note(Press::Day(0)))));
    assert_eq!((arrow(Press::Habit(1), -1), arrow(Press::Habit(1), 1)), (Some(Action::Note(Press::Yes(1))), Some(Action::Note(Press::No(1)))));
    assert_eq!((arrow(Press::More, 1), note::arrow(None, 1)), (None, None));
}

#[test]
fn presses_fill_the_draft_and_the_face_shows_it() {
    use crate::journal::Draft;
    use crate::settings::Habit;
    use note::{Face, Press};
    let habits = [Habit { label: "Reading".into(), key: "Read".into() }, Habit { label: "Walk".into(), key: "Walk".into() }];
    let mut draft = Draft::default();
    let note = "x".repeat(crate::journal::MIN_CHARS);
    assert!(!Face::of(&draft, &habits, note.clone(), day(0)).complete);
    // The day, a cross, a name (unanswered to Yes); More, Save, a word or a habit that is not there change nothing.
    for (press, changed) in [(Press::Day(2), true), (Press::No(0), true), (Press::Habit(1), true), (Press::More, false), (Press::Save, false), (Press::Day(5), false), (Press::Yes(2), false)] {
        assert_eq!(press.apply(&mut draft, &habits), changed, "{press:?}");
    }
    let face = Face::of(&draft, &habits, note.clone(), day(0));
    assert_eq!((face.date, face.day, face.chars, face.complete), (Some(day(0)), Some(2), note.len(), true));
    assert_eq!(face.habits, [("Reading".to_string(), Some(false)), ("Walk".to_string(), Some(true))]);
    assert!(!Face::of(&draft, &habits, "short".into(), day(0)).complete);
}

#[test]
fn back_dismiss_and_escape_leave_the_game() {
    let mut s = game(GameId::Groups, day(0));
    s.set_exits(Exits { dismiss: "Close".into(), ..Exits::default() });
    assert_eq!(footer(&s).0, "Close");
    // As a step of the evening: Skip on the left and nothing on the right until there is a way on.
    let mut flow = game(GameId::Groups, day(0));
    flow.set_exits(Exits { dismiss: "Skip".into(), done: "Done".into(), skip: None });
    let scene = flow.scene();
    assert!(scene.texts().contains(&"Skip") && !scene.texts().contains(&"Skip to note") && scene.hit_of(Action::Proceed).is_none());
    assert_eq!(flow.key(Key::Enter, false).max(Outcome::Redraw), Outcome::Redraw);
    let mut summary = Session::new(Place::Sharp, day(0), None);
    summary.set_exits(Exits { dismiss: "Skip".into(), done: "Done".into(), skip: None });
    (0..ROUNDS).for_each(|_| {
        answer(&mut summary, true);
        press(&mut summary, Action::Proceed);
    });
    assert_eq!(footer(&summary), ("All drills".to_string(), "Done".to_string()));
    assert_eq!(press(&mut summary, Action::Proceed), Outcome::Back);
    assert_eq!(press(&mut s, Action::Back), Outcome::Back);
    assert_eq!(press(&mut s, Action::Dismiss), Outcome::Dismiss);
    assert_eq!(s.key(Key::Escape, false), Outcome::Back);
    // A press that slides off its button does nothing; one on empty glass neither.
    let hit = s.scene().hit_of(Action::Back).unwrap();
    s.pointer_down(hit.x + 4.0, hit.y + 4.0);
    assert_eq!(s.pointer_up(400.0, 300.0), Outcome::Redraw);
    s.pointer_down(545.0, 60.0);
    assert_eq!(s.pointer_up(545.0, 60.0), Outcome::Redraw);
    assert!(!s.finished());
}

#[test]
fn the_clock_counts_and_the_pointer_lights_what_it_is_over() {
    let mut s = game(GameId::Trivia, day(0));
    assert!(!s.tick(400));
    assert!(!s.tick(400));
    assert!(s.tick(400), "a new second is something to draw");
    assert_eq!(s.clock(), "0:01");
    s.tick(125_000);
    assert_eq!(s.clock(), "2:06");
    // Over an answer row: the lit lane. Moving within the row changes nothing; leaving clears it.
    let row = s.scene().hit_of(Action::Answer(2)).unwrap();
    let lanes = |s: &Session| s.scene().items.iter().filter(|i| matches!(i, Item::Lane { .. })).count();
    assert_eq!(lanes(&s), 0);
    assert_eq!(s.pointer_move(row.x + 40.0, row.y + 10.0), Outcome::Redraw);
    assert_eq!(lanes(&s), 1);
    assert_eq!(s.pointer_move(row.x + 90.0, row.y + 20.0), Outcome::None);
    assert_eq!(s.pointer_leave(), Outcome::Redraw);
    assert_eq!((lanes(&s), s.pointer_leave()), (0, Outcome::None));
    // The keyboard's cursor takes over from the pointer, and the pointer takes it back.
    s.pointer_move(row.x + 40.0, row.y + 10.0);
    assert_eq!(s.key(Key::Down, false), Outcome::Redraw);
    let lane_y = |s: &Session| s.scene().items.iter().find_map(|i| if let Item::Lane { y, .. } = i { Some(*y) } else { None });
    assert_eq!(lane_y(&s), Some(s.scene().hit_of(Action::Answer(1)).unwrap().y));
    s.pointer_move(row.x + 41.0, row.y + 10.0);
    assert_eq!(lane_y(&s), Some(row.y));
}

/// A run of practice with `drill` on the table.
fn with(drill: Drill) -> Session {
    let mut s = game(drill.id(), day(0));
    let Game::Run(run) = &mut s.game else { unreachable!() };
    run.drill = drill;
    s
}

#[test]
fn a_drill_counts_down_and_time_ends_it() {
    let mut s = game(GameId::Digits, day(0));
    assert_eq!(s.clock(), "0:30");
    let clock = |s: &Session| s.scene().items.iter().find_map(|i| if let Item::Text { text, color, .. } = i { (*text == s.clock()).then_some(*color) } else { None }).unwrap();
    assert!(s.tick(19_000) && clock(&s) == TERTIARY);
    assert!(s.tick(1_000) && s.clock() == "0:10" && clock(&s) == AMBER);
    s.key(Key::Char('1'), false);
    s.tick(20_000);
    assert!(has(&s, "0:00") && footer(&s).1 == "Next" && !s.tick(500), "answered: the clock rests");
    // A pause (the panel closed) costs nothing, and the next round starts with its full time.
    s.pause();
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    assert_eq!(s.clock(), "0:30");
}

#[test]
fn flaw_by_keyboard() {
    let mut s = with(Drill::Flaw(Flaw::new(0)));
    let item = Flaw::new(0).item();
    let picked = |s: &Session| if let Game::Run(run) = &s.game && let Drill::Flaw(g) = &run.drill { g.picked() } else { unreachable!() };
    assert!(s.scene().hit_of(Action::Sure(1)).is_none(), "a part comes first");
    s.key(Key::Enter, false);
    assert_eq!(picked(&s), None);
    s.key(Key::Down, false);
    s.key(Key::Down, false);
    s.key(Key::Up, false);
    assert_eq!(picked(&s), Some(0));
    s.key(Key::Char(char::from(b'1' + item.flaw as u8)), false);
    assert!(!has(&s, item.why.0), "nothing is given away");
    s.key(Key::Right, false);
    s.key(Key::Right, false);
    s.key(Key::Enter, false);
    assert!(has(&s, "+70 points") && has(&s, item.why.0));
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    assert_eq!(picked(&s), None, "the next round");
}

#[test]
fn groups_shows_banners_one_away_and_the_mistakes_left() {
    let mut s = game(GameId::Groups, day(0));
    let Game::Groups(g) = &s.game else { unreachable!() };
    let board = g.board();
    let place = |s: &Session, w: &str| {
        let Game::Groups(g) = &s.game else { unreachable!() };
        g.words().iter().position(|x| *x == w).unwrap()
    };
    assert!(has(&s, "Mistakes") && has(&s, "Submit") && has(&s, "Deselect"));
    assert!(s.scene().hit_of(Action::Submit).is_none(), "Submit waits for four words");
    // Three of one group and one of another: "One away", one mistake dot spent.
    for w in [board[0].words[0], board[0].words[1], board[0].words[2], board[1].words[0]] {
        let p = place(&s, w);
        press(&mut s, Action::Word(p));
    }
    let dots = |s: &Session| s.scene().items.iter().filter(|i| matches!(i, Item::Fill { w, h, color, .. } if *w == 8.0 && *h == 8.0 && *color == SECONDARY)).count();
    assert_eq!(dots(&s), 4);
    press(&mut s, Action::Submit);
    assert!(has(&s, "One away"));
    assert_eq!(dots(&s), 3);
    notice_keeps_clear(&s);
    press(&mut s, Action::Submit);
    assert!(has(&s, "Already tried"));
    assert_eq!(dots(&s), 3);
    notice_keeps_clear(&s);
    s.tick(NOTICE_MS + 1);
    assert!(!has(&s, "Already tried"));
    // Swap the odd one out by keyboard: Backspace clears, the cursor and Space pick, Enter submits.
    s.key(Key::Backspace, false);
    for w in board[0].words {
        let p = place(&s, w);
        s.cursor_to(p);
        s.key(Key::Space, false);
    }
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    assert!(has(&s, &board[0].title.to_uppercase()) && has(&s, &board[0].words.join(", ")));
    let Game::Groups(g) = &s.game else { unreachable!() };
    assert_eq!((g.words().len(), g.found(), g.mistakes()), (12, 1, 1));
    // Shuffle keeps the words; arrows move by one and by a row.
    let before: std::collections::BTreeSet<&str> = g.words().into_iter().collect();
    press(&mut s, Action::Shuffle);
    let Game::Groups(g) = &s.game else { unreachable!() };
    assert_eq!(g.words().into_iter().collect::<std::collections::BTreeSet<_>>(), before);
    s.cursor_to(0);
    s.key(Key::Right, false);
    s.key(Key::Down, false);
    assert_eq!(s.cursor, 5);
    s.key(Key::Up, false);
    s.key(Key::Left, false);
    s.key(Key::Left, false);
    assert_eq!(s.cursor, 0);
    for group in &board[1..3] {
        for w in group.words {
            let p = place(&s, w);
            press(&mut s, Action::Word(p));
        }
        press(&mut s, Action::Submit);
    }
    assert!(has(&s, "Solved with 1 mistake"));
    assert_eq!(s.result().as_deref(), Some("4/4 \u{00B7} 1 miss"));
    assert_eq!(s.scene().items.iter().filter(|i| matches!(i, Item::Fill { w, h, .. } if *w == INNER && *h == 60.0)).count(), 4, "four banners");
}

/// The notice's capsule ("One away") floats in a lane of its own: a tile gap clear of the last row of words above
/// it and of the buttons below it, whatever is picked or shaking.
fn notice_keeps_clear(s: &Session) {
    let scene = s.scene();
    let capsule = scene.items.iter().find_map(|i| match i {
        Item::Fill { x, y, w, h, color, .. } if *h == TOAST_H && *color == ACTION => Some((*x, *y, *w, *h)),
        _ => None,
    });
    let (x, y, w, h) = capsule.expect("the notice's capsule");
    assert!(x >= PAD && x + w <= W - PAD, "the capsule stays inside the panel's sides");
    let mut words = 0;
    for hit in &scene.hits {
        match hit.action {
            Action::Word(_) => {
                words += 1;
                assert!(hit.y + hit.h + 8.0 <= y, "the capsule at {y} touches the word row that ends at {}", hit.y + hit.h);
            }
            Action::Submit | Action::Deselect | Action::Shuffle => assert!(hit.y >= y + h + 8.0, "the capsule ends at {}, on the {:?} button at {}", y + h, hit.action, hit.y),
            _ => {}
        }
    }
    assert!(words >= 4, "words to keep clear of");
    // The drawn tiles too (a picked one shakes sideways, never down), and the row of mistakes.
    for item in &scene.items {
        match item {
            Item::Fill { y: ty, w: tw, h: th, .. } if *th == 60.0 && *tw < INNER => assert!(ty + th + 8.0 <= y, "a tile drawn to {} under the capsule at {y}", ty + th),
            Item::Text { text, y: ty, .. } if text == "Mistakes" => assert!(*ty >= y + h + 8.0),
            _ => {}
        }
    }
}

#[test]
fn groups_notice_has_its_own_lane_on_every_board() {
    // Every board of forty days, with none, one and two groups found: a near miss says "One away" between the
    // words and the buttons, never on them.
    for n in 0..40 {
        let mut s = game(GameId::Groups, day(n));
        for found in 0..3 {
            let Game::Groups(g) = &s.game else { unreachable!() };
            let (board, words) = (g.board(), g.words());
            let left: Vec<usize> = (0..4).filter(|group| !g.solved().contains(group)).collect();
            let at = |w: &str| words.iter().position(|x| *x == w).unwrap();
            let near = [at(board[left[0]].words[0]), at(board[left[0]].words[1]), at(board[left[0]].words[2]), at(board[left[1]].words[0])];
            let whole: Vec<usize> = board[left[0]].words.iter().map(|w| at(w)).collect();
            for p in near {
                press(&mut s, Action::Word(p));
            }
            press(&mut s, Action::Submit);
            assert!(has(&s, "One away"), "day {n}, {found} found");
            notice_keeps_clear(&s);
            check(&s.scene(), &format!("groups day {n}, one away with {found} found"));
            // Half faded, it is still in its lane; then it is gone.
            s.tick(NOTICE_MS - 100);
            notice_faded_keeps_its_place(&s);
            s.tick(200);
            assert!(!has(&s, "One away"));
            if found == 2 {
                break;
            }
            press(&mut s, Action::Deselect);
            for p in whole {
                press(&mut s, Action::Word(p));
            }
            press(&mut s, Action::Submit);
        }
    }
}

/// While it fades, the capsule stays where it was.
fn notice_faded_keeps_its_place(s: &Session) {
    let scene = s.scene();
    let y = scene.items.iter().find_map(|i| match i {
        Item::Text { text, y, h, .. } if text == "One away" => Some((*y, *h)),
        _ => None,
    });
    let (y, h) = y.expect("the fading notice");
    assert_eq!(h, TOAST_H);
    let last_row = scene.hits.iter().filter(|hit| matches!(hit.action, Action::Word(_))).map(|hit| hit.y + hit.h).fold(0.0, f32::max);
    let bar = scene.hit_of(Action::Deselect).or(scene.hit_of(Action::Shuffle)).unwrap().y;
    assert!(last_row + 8.0 <= y && y + h + 8.0 <= bar, "{last_row} / {y}..{} / {bar}", y + h);
}

#[test]
fn lexis_types_on_both_keyboards_and_says_what_is_wrong() {
    let mut s = game(GameId::Lexis, day(0));
    let answer = lexis::answer(day(0)).to_uppercase();
    assert_eq!(s.scene().hits.iter().filter(|h| matches!(h.action, Action::Letter(_))).count(), 26);
    // Too short, then no word: a line for each, and the letters stay to be corrected.
    s.key(Key::Char('q'), false);
    press(&mut s, Action::Letter('Z'));
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    assert!(has(&s, "Not enough letters"));
    for c in "xvk".chars() {
        s.key(Key::Char(c), false);
    }
    press(&mut s, Action::Enter);
    assert!(has(&s, "Not in the word list"));
    let Game::Lexis(g) = &s.game else { unreachable!() };
    assert_eq!((g.typing(), g.rows().len()), ("QZXVK", 0));
    for _ in 0..4 {
        s.key(Key::Backspace, false);
    }
    press(&mut s, Action::Erase);
    // A real word that is not the answer: marked, and its letters colour the keys.
    let other = ["crane", "about", "light"].into_iter().find(|w| w.to_uppercase() != answer).unwrap();
    for c in other.chars() {
        s.key(Key::Char(c), false);
    }
    s.key(Key::Enter, false);
    let Game::Lexis(g) = &s.game else { unreachable!() };
    assert_eq!(g.rows().len(), 1);
    assert_eq!(g.rows()[0].1, lexis::score(other, &answer));
    assert_eq!(s.key(Key::Char('1'), false), Outcome::Redraw);
    for c in answer.chars() {
        s.key(Key::Char(c.to_ascii_lowercase()), false);
    }
    s.key(Key::Enter, false);
    assert_eq!(s.result().as_deref(), Some("2/6"));
    assert!(s.scene().hits.iter().all(|h| !matches!(h.action, Action::Letter(_))), "the keyboard is done");
    assert_eq!(s.key(Key::Enter, false), Outcome::Back);
    // Six misses show the word.
    let mut lost = game(GameId::Lexis, day(0));
    let misses: Vec<&str> = ["crane", "about", "light", "would", "seven", "funny", "major"].into_iter().filter(|w| w.to_uppercase() != answer).take(6).collect();
    for w in misses {
        for c in w.chars() {
            lost.key(Key::Char(c), false);
        }
        lost.key(Key::Enter, false);
    }
    assert_eq!(lost.result().as_deref(), Some("X/6"));
    assert!(lost.scene().texts().contains(&answer.as_str()));
}

#[test]
fn pulse_runs_on_the_clock_and_space_is_match() {
    let mut s = game(GameId::Pulse, day(0));
    assert!(has(&s, "2-back") && has(&s, "3-back") && has(&s, "0 / 20") && has(&s, "Same square as 2 steps back? Match."));
    assert!(s.scene().hit_of(Action::Match).is_none(), "Match waits for Play");
    s.key(Key::Char('3'), false);
    assert!(has(&s, "Same square as 3 steps back? Match."));
    s.key(Key::Char('2'), false);
    // Space starts the round; then it is Match.
    assert_eq!(s.key(Key::Space, false), Outcome::Redraw);
    assert!(has(&s, "1 / 20"));
    let lit = |s: &Session| s.scene().items.iter().filter(|i| matches!(i, Item::Fill { w, h, color, .. } if *w == 88.0 && *h == 88.0 && *color == ACTION)).count();
    assert_eq!(lit(&s), 1);
    assert!(s.tick(pulse::LIT_MS));
    assert_eq!(lit(&s), 0, "the grid rests between squares");
    s.key(Key::Space, false);
    assert!(has(&s, "Not a match"), "the first step can never be a match");
    assert!(s.tick(pulse::STEP_MS - pulse::LIT_MS));
    assert!(has(&s, "2 / 20"));
    // Pausing holds the step; leaving the panel pauses too.
    press(&mut s, Action::Play);
    assert!(has(&s, "Paused"));
    s.tick(60_000);
    assert!(has(&s, "2 / 20"));
    s.key(Key::Char('p'), false);
    s.pause();
    let Game::Pulse(g) = &s.game else { unreachable!() };
    assert!(!g.running());
    // A whole perfect round.
    let mut done = game(GameId::Pulse, day(0));
    finish(&mut done);
    let Game::Pulse(g) = &done.game else { unreachable!() };
    assert_eq!((g.hits(), g.misses(), g.false_alarms()), (g.matches(), 0, 0));
    assert!(has(&done, &format!("{0} of {0} matches caught", g.matches())));
    assert_eq!(done.key(Key::Enter, false), Outcome::Back);
}

#[test]
fn chrono_swaps_moves_locks_and_shows_why() {
    let mut s = game(GameId::Chrono, day(0));
    let five = timeline::events(day(0));
    assert!(has(&s, "Earliest on top") && has(&s, "Lock order") && has(&s, "Drag a card to its place, press two cards to swap them"));
    assert!(five.iter().all(|e| has(&s, e.title) && has(&s, e.place) && !has(&s, &timeline::year_label(e.year))), "years stay hidden until the lock");
    // Two presses swap two cards.
    press(&mut s, Action::Card(0));
    assert!(s.scene().hit_of(Action::Shift(1)).is_some() && s.scene().hit_of(Action::Shift(-1)).is_none(), "the top card can only go down");
    press(&mut s, Action::Card(3));
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked()), ([3, 1, 2, 0, 4], None));
    // A picked card moves with its arrows and with the keyboard.
    press(&mut s, Action::Card(3));
    press(&mut s, Action::Shift(-1));
    s.key(Key::Up, false);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked()), ([3, 0, 1, 2, 4], Some(1)));
    s.key(Key::Space, false);
    s.key(Key::Down, false);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.picked(), s.cursor), (None, 2), "put down: the arrows move only the cursor");
    // Sort it by the keyboard (pick, move, put down), then lock with Enter.
    let mut order = g.rows();
    for target in 0..5 {
        let earliest = (target..5).min_by_key(|r| five[order[*r]].year).unwrap();
        s.cursor_to(earliest);
        s.key(Key::Space, false);
        for _ in target..earliest {
            s.key(Key::Up, false);
        }
        s.key(Key::Space, false);
        let Game::Chrono(g) = &s.game else { unreachable!() };
        order = g.rows();
    }
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    assert_eq!(s.result().as_deref(), Some("5/5"));
    assert!(has(&s, "exact") && has(&s, "True order") && !has(&s, "off"));
    assert!(five.iter().all(|e| has(&s, &timeline::year_label(e.year))));
    let first = five[order[0]];
    assert!(has(&s, &format!("{}, {}", first.title, timeline::year_label(first.year))) && has(&s, first.why));
    // Down shows the next card's reason; a press on a card does the same.
    s.key(Key::Down, false);
    assert!(has(&s, five[order[1]].why));
    press(&mut s, Action::Card(4));
    assert!(has(&s, five[order[4]].why));
    press(&mut s, Action::Truth);
    assert!(has(&s, "My order"));
    s.key(Key::Char('t'), false);
    assert!(has(&s, "True order"));
    assert_eq!(s.key(Key::Enter, false), Outcome::Back);
    // Locked as dealt: the thread bows where the true order jumps, and the tally adds up to five.
    let mut dealt = game(GameId::Chrono, day(0));
    press(&mut dealt, Action::Lock);
    let Game::Chrono(g) = &dealt.game else { unreachable!() };
    let (exact, close, off) = g.tally();
    assert_eq!(exact + close + off, 5);
    assert!(dealt.scene().items.iter().any(|i| matches!(i, Item::Curve { .. })), "the dealt order is never sorted");
}

/// Where the card titled `title` is drawn now (its top), gliding or carried.
fn card_top(s: &Session, title: &str) -> f32 {
    s.scene().items.iter().find_map(|i| match i {
        Item::Text { text, y, .. } if text == title => Some(*y - 9.0),
        _ => None,
    }).unwrap_or_else(|| panic!("no card {title:?}"))
}

fn chrono_rows(s: &Session) -> [usize; 5] {
    let Game::Chrono(g) = &s.game else { unreachable!() };
    g.rows()
}

/// Let every glide finish, frame by frame; the cards must be at rest well within half a second.
fn settle(s: &mut Session) {
    let mut frames = 0;
    while s.animating() {
        assert!(s.tick(16), "a glide is something to draw");
        frames += 1;
        assert!(frames <= 30, "a glide takes too long");
    }
}

#[test]
fn chrono_drags_a_card_to_its_row_and_the_others_glide_aside() {
    let mut s = game(GameId::Chrono, day(0));
    let five = timeline::events(day(0));
    let title = |card: usize| five[card].title;
    let place = |s: &Session, row: usize| s.scene().hit_of(Action::Card(row)).unwrap();
    let (top, pitch) = (place(&s, 0).y, place(&s, 1).y - place(&s, 0).y);
    let rest = |row: usize| top + row as f32 * pitch;
    let (x, grip) = (place(&s, 0).x + 200.0, 20.0);
    assert_eq!((top, pitch), (TOP, 64.0));
    assert!(!s.animating());

    // A press that barely moves stays a press: the card is picked, as before.
    s.pointer_down(x, rest(0) + grip);
    assert_eq!(s.pointer_move(x, rest(0) + grip + 3.0), Outcome::None);
    assert_eq!(s.pointer_up(x, rest(0) + grip + 3.0), Outcome::Redraw);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked()), ([0, 1, 2, 3, 4], Some(0)));
    assert!(!s.animating());

    // Past the slop it is a drag: the pick is let go, the card follows the pointer over an empty row of its own.
    s.pointer_down(x, rest(0) + grip);
    assert_eq!(s.pointer_move(x, rest(0) + grip + 10.0), Outcome::Redraw);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked()), ([0, 1, 2, 3, 4], None));
    assert_eq!(card_top(&s, title(0)), rest(0) + 10.0);
    let scene = s.scene();
    assert!(scene.items.iter().any(|i| matches!(i, Item::Stroke { y, color, .. } if *y == rest(0) && *color == Color::white(0.10))), "its row waits, empty");
    assert!(scene.hit_of(Action::Shift(1)).is_none(), "no arrows on a carried card");
    // It is drawn last of the cards, over them, on an opaque fill with a shadow.
    let last_title = scene.items.iter().rev().find_map(|i| match i {
        Item::Text { text, .. } if five.iter().any(|e| e.title == text) => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(last_title, Some(title(0)));
    assert!(scene.items.iter().any(|i| matches!(i, Item::Fill { y, color, .. } if *y == rest(0) + 10.0 && color.a == 1.0)));
    check(&scene, "chrono, a card carried");

    // More than half a row down: it takes row 1, and the card that was there glides up from where it was.
    assert_eq!(s.pointer_move(x, rest(0) + grip + 40.0), Outcome::Redraw);
    assert_eq!(chrono_rows(&s), [1, 0, 2, 3, 4]);
    assert_eq!((card_top(&s, title(0)), card_top(&s, title(1))), (rest(0) + 40.0, rest(1)));
    assert!(s.animating(), "the host ticks every frame now");
    assert!(s.tick(16));
    let on_the_way = card_top(&s, title(1));
    assert!(on_the_way < rest(1) && on_the_way > rest(0), "{on_the_way}");
    assert!(s.tick(16));
    assert!(card_top(&s, title(1)) < on_the_way, "closer with every frame");
    settle(&mut s);
    assert_eq!(card_top(&s, title(1)), rest(0));
    assert_eq!(card_top(&s, title(0)), rest(0) + 40.0, "the carried card waits for the pointer, not the clock");

    // Far below the panel: it stops at the last row, and everything it passed has moved up one.
    s.pointer_move(x, rest(0) + 2000.0);
    assert_eq!(chrono_rows(&s), [1, 2, 3, 4, 0]);
    assert_eq!(card_top(&s, title(0)), rest(4));
    assert_eq!(s.pointer_leave(), Outcome::None, "leaving the panel does not drop it");
    // Back up to just under row 2, and let go: it lands on row 2 and glides the last points home.
    s.pointer_move(x, rest(2) + grip + 6.0);
    assert_eq!(chrono_rows(&s), [1, 2, 0, 3, 4]);
    assert_eq!(s.pointer_up(x, rest(2) + grip + 6.0), Outcome::Redraw);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked(), s.cursor), ([1, 2, 0, 3, 4], None, 2), "let go: put down, not picked");
    assert_eq!(card_top(&s, title(0)), rest(2) + 6.0);
    settle(&mut s);
    for (row, card) in [1, 2, 0, 3, 4].into_iter().enumerate() {
        assert_eq!(card_top(&s, title(card)), rest(row));
    }
    assert_eq!(s.pointer_move(x, rest(4) + grip), Outcome::Redraw, "let go: the pointer only lights what it is over");
    assert_eq!(chrono_rows(&s), [1, 2, 0, 3, 4]);
    check(&s.scene(), "chrono, after a drag");

    // Upwards too, from the bottom to the top in one go.
    s.pointer_down(x, rest(4) + grip);
    s.pointer_move(x, rest(0) + grip - 30.0);
    assert_eq!(chrono_rows(&s), [4, 1, 2, 0, 3]);
    assert_eq!(card_top(&s, title(4)), rest(0), "never above the first row");
    s.pointer_up(x, rest(0) + grip - 30.0);
    settle(&mut s);

    // The other ways still work, and glide the same: two presses swap, the arrows and the keys move one row.
    press(&mut s, Action::Card(0));
    press(&mut s, Action::Card(4));
    assert_eq!(chrono_rows(&s), [3, 1, 2, 0, 4]);
    assert!(s.animating());
    assert_eq!((card_top(&s, title(3)), card_top(&s, title(4))), (rest(4), rest(0)), "both start where they were");
    settle(&mut s);
    assert_eq!((card_top(&s, title(3)), card_top(&s, title(4))), (rest(0), rest(4)));
    press(&mut s, Action::Card(1));
    press(&mut s, Action::Shift(1));
    assert_eq!(chrono_rows(&s), [3, 2, 1, 0, 4]);
    // Mid-glide the arrows are pressed where the row rests, so a second press lands without waiting.
    assert!(s.animating());
    assert_eq!(s.scene().hit_of(Action::Shift(1)).unwrap().y, rest(2) + 12.0);
    press(&mut s, Action::Shift(1));
    s.key(Key::Down, false);
    let Game::Chrono(g) = &s.game else { unreachable!() };
    assert_eq!((g.rows(), g.picked()), ([3, 2, 0, 4, 1], Some(4)));
    s.key(Key::Space, false);
    settle(&mut s);
    assert_eq!(card_top(&s, title(1)), rest(4));

    // A drag that ends where it began changes nothing; one cut short by the panel going away is dropped in place.
    s.pointer_down(x, rest(1) + grip);
    s.pointer_move(x, rest(1) + grip + 20.0);
    s.pointer_up(x, rest(1) + grip + 20.0);
    assert_eq!(chrono_rows(&s), [3, 2, 0, 4, 1]);
    s.pointer_down(x, rest(1) + grip);
    s.pointer_move(x, rest(3) + grip);
    assert_eq!(chrono_rows(&s), [3, 0, 4, 2, 1]);
    s.pause();
    assert!(!s.animating());
    assert_eq!(s.pointer_move(x, rest(0) + grip), Outcome::Redraw);
    assert_eq!(chrono_rows(&s), [3, 0, 4, 2, 1], "nothing is carried any more");
    assert_eq!(card_top(&s, title(2)), rest(3));

    // Locked, the cards stay: a press with a pull only shows that card's reason.
    press(&mut s, Action::Lock);
    s.pointer_down(x, rest(0) + grip);
    assert_eq!(s.pointer_move(x, rest(3) + grip), Outcome::Redraw);
    s.pointer_up(x, rest(3) + grip);
    assert_eq!(chrono_rows(&s), [3, 0, 4, 2, 1]);
    assert!(!s.animating() && s.finished());
}

#[test]
fn chrono_glides_by_the_clock_not_by_the_frame_count() {
    // The same 96 ms in six frames or in one coarse tick leave a card at the same place, give or take a point.
    let glide = |frames: &[u32]| {
        let mut s = game(GameId::Chrono, day(0));
        let title = timeline::events(day(0))[0].title;
        press(&mut s, Action::Card(0));
        press(&mut s, Action::Card(4));
        let from = card_top(&s, title);
        for ms in frames {
            s.tick(*ms);
        }
        (from, card_top(&s, title))
    };
    let (from, fine) = glide(&[16; 6]);
    let (_, coarse) = glide(&[96]);
    assert_eq!(from, TOP);
    assert!(fine > from + 150.0 && fine < TOP + 256.0, "most of the way to the last row after 96 ms: {fine}");
    assert!((fine - coarse).abs() < 1.0, "{fine} against {coarse}");
}

#[test]
fn dial_drags_both_handles_and_stakes() {
    let range = |s: &Session| if let Game::Run(run) = &s.game && let Drill::Dial(g) = &run.drill { g.range() } else { unreachable!() };
    let p = Dial::new(0).prompt();
    let mut s = with(Drill::Dial(Dial::new(0)));
    let well = s.scene().hit_of(Action::Ruler).unwrap();
    let (x, y) = (|f: f64| PAD + 24.0 + f as f32 * (INNER - 48.0), well.y + 60.0);
    // Taking a handle does not move it; a drag does, also outside the well, and never past the other one.
    let before = range(&s);
    s.pointer_down(x(p.fraction(before[0])) + 3.0, y);
    assert_eq!(range(&s), before);
    assert_eq!(s.pointer_move(x(0.1), y - 300.0), Outcome::Redraw);
    assert_eq!(range(&s), [p.at(0.1), before[1]]);
    s.pointer_move(x(0.95), y);
    assert!(range(&s)[0] < before[1]);
    s.pointer_up(x(0.95), y);
    s.pointer_move(x(0.2), y);
    assert!(range(&s)[0] > p.at(0.5), "the drag is over: the handle stays");
    // A press beside the handles brings the nearer one there, and a narrower range raises the stakes.
    let wide = with(Drill::Dial(Dial::new(0)));
    s.pointer_down(x(0.1), y);
    s.pointer_up(x(0.1), y);
    assert_eq!(range(&s)[0], p.at(0.1));
    assert!(has(&wide, "+36 or \u{2212}30") && !has(&s, "+36 or"), "{:?}", s.scene().texts());
    // The keyboard: Space changes hands, the arrows move (ten steps with Shift), up and down choose the confidence.
    s.key(Key::Space, false);
    let high = range(&s)[1];
    s.key(Key::Left, true);
    s.key(Key::Right, false);
    assert!(range(&s)[1] < high && range(&s)[0] == p.at(0.1));
    s.key(Key::Down, false);
    s.key(Key::Enter, false);
    let scene = s.scene();
    assert!(scene.hit_of(Action::Ruler).is_none() && has(&s, p.why) && has(&s, &p.with_unit(p.answer)) && has(&s, " points"));
    let Game::Run(run) = &s.game else { unreachable!() };
    assert_eq!(run.done()[0].sure, Some(50));
}

#[test]
fn verdict_asks_for_the_side_then_the_reason() {
    let g = Verdict::new(0, Rng::new(1));
    let (duel, winner) = (g.duel(), g.winner());
    let mut s = with(Drill::Verdict(g));
    assert!(has(&s, duel.q) && has(&s, "or") && s.scene().hit_of(Action::Reason(duel.reason)).is_none());
    s.key(if winner == 0 { Key::Right } else { Key::Left }, false);
    assert!(has(&s, "What makes it stronger?") && !has(&s, duel.why.0));
    s.key(Key::Up, false);
    let at = Reason::ALL.iter().position(|r| *r == duel.reason).unwrap();
    (0..at).for_each(|_| { s.key(Key::Right, false); });
    s.key(Key::Enter, false);
    assert!(has(&s, duel.why.0) && has(&s, "+60") && s.scene().hit_of(Action::Side(0)).is_none());
    assert!(s.scene().items.iter().any(|i| matches!(i, Item::Icon { icon: Icon::Check, .. })));
    let mut wrong = with(Drill::Verdict(Verdict::new(0, Rng::new(1))));
    press(&mut wrong, Action::Side(1 - winner));
    press(&mut wrong, Action::Reason(duel.reason));
    assert!(wrong.scene().items.iter().any(|i| matches!(i, Item::Icon { icon: Icon::X, .. })));
}

#[test]
fn digits_types_on_the_pad_and_the_keyboard() {
    let mut s = with(Drill::Digits(Digits::new(0, Rng::new(3))));
    assert!(has(&s, "Within 2% counts") && s.scene().hit_of(Action::Submit).is_none());
    press(&mut s, Action::Pad('6'));
    s.key(Key::Char('5'), false);
    press(&mut s, Action::Pad('.'));
    s.key(Key::Char('5'), false);
    press(&mut s, Action::Pad('k'));
    assert!(has(&s, "65.5k"));
    press(&mut s, Action::Erase);
    s.key(Key::Backspace, false);
    assert!(has(&s, "65.") && !has(&s, "65.5"));
    press(&mut s, Action::Submit);
    assert!(has(&s, "It is ") && has(&s, "Divide by ") && s.scene().hit_of(Action::Pad('1')).is_none());
}

#[test]
fn trivia_marks_right_and_wrong_and_says_why() {
    let mut s = game(GameId::Trivia, day(0));
    let Game::Trivia(g) = &s.game else { unreachable!() };
    let (q, correct) = (g.question(), g.correct());
    assert!(has(&s, q.q) && has(&s, &q.topic.label().to_uppercase()) && q.options.iter().all(|o| has(&s, o)) && !has(&s, q.why));
    // A wrong row by the pointer: the cross on it, the check on the right one, the reason under the hairline.
    let wrong = (correct + 1) % 4;
    press(&mut s, Action::Answer(wrong));
    let scene = s.scene();
    let icon_y = |icon: Icon| scene.items.iter().find_map(|i| matches!(i, Item::Icon { icon: k, .. } if *k == icon).then(|| if let Item::Icon { y, .. } = i { *y } else { 0.0 }));
    let row_y = |i: usize| TOP + 108.0 + i as f32 * 48.0 + 16.0;
    assert_eq!((icon_y(Icon::X), icon_y(Icon::Check)), (Some(row_y(wrong)), Some(row_y(correct))));
    assert!(has(&s, q.why));
    assert_eq!(footer(&s).1, "Next question");
    assert!(s.scene().hit_of(Action::Answer(0)).is_none());
    // The keyboard for the rest: Enter goes on, a letter or a number answers, the arrows and Enter too.
    assert_eq!(s.key(Key::Enter, false), Outcome::Redraw);
    let Game::Trivia(g) = &s.game else { unreachable!() };
    let right = g.correct();
    s.key(Key::Char(char::from(b'a' + right as u8)), false);
    s.key(Key::Space, false);
    let Game::Trivia(g) = &s.game else { unreachable!() };
    let right = g.correct();
    s.key(Key::Up, false);
    for _ in 0..right {
        s.key(Key::Down, false);
    }
    s.key(Key::Enter, false);
    assert_eq!(s.result().as_deref(), Some("2/3"));
    assert_eq!(footer(&s).1, "Continue");
    assert_eq!(s.key(Key::Enter, false), Outcome::Back);
}

// What the views look like, for checking by eye without a Mac or a PC:
// `LIVAE_PROOF_DIR=dir cargo test -p livae-core -- --ignored games_proof` writes a page for every view as SVG (the real
// font, icons and lane), over a black desktop with a wash of colour, as a panel sits on glass; `every-flaw.html` and
// its like show each question a drill can deal, answered.

/// The evening note's one screen, with its placeholder or a note in the open writing area.
fn note(face: &note::Face, text: &str) -> Scene {
    let laid = face.lay();
    let mut s = laid.scene;
    let (x, y, w, h) = laid.note;
    let (shown, color) = if text.is_empty() { (note::PLACEHOLDER, TERTIARY) } else { (text, TEXT) };
    s.paragraph(shown, x, y, w, h, Style::new(note::NOTE_SIZE, Weight::Regular, note::NOTE_LINE), color, Align::Left);
    s
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= chunk.len() { T[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn css(c: Color) -> String {
    format!("rgba({},{},{},{:.3})", c.r, c.g, c.b, c.a)
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn svg(scene: &Scene, dx: f32, dy: f32) -> String {
    let mut out = String::new();
    let mut glow_id = 0usize;
    for item in &scene.items {
        match item {
            Item::Fill { x, y, w, h, radius, color } => out += &format!(r#"<rect x="{}" y="{}" width="{w}" height="{h}" rx="{radius}" fill="{}"/>"#, x + dx, y + dy, css(*color)),
            Item::Stroke { x, y, w, h, radius, width, color } => {
                out += &format!(r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="none" stroke="{}" stroke-width="{width}"/>"#, x + dx + width / 2.0, y + dy + width / 2.0, w - width, h - width, (radius - width / 2.0).max(0.0), css(*color))
            }
            Item::Line { x1, y1, x2, y2, width, color } => {
                out += &format!(r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{width}" stroke-linecap="round"/>"#, x1 + dx, y1 + dy, x2 + dx, y2 + dy, css(*color))
            }
            Item::Curve { from, c1, c2, to, width, color } => {
                out += &format!(r#"<path d="M{} {} C{} {},{} {},{} {}" fill="none" stroke="{}" stroke-width="{width}" stroke-linecap="round"/>"#, from.0 + dx, from.1 + dy, c1.0 + dx, c1.1 + dy, c2.0 + dx, c2.1 + dy, to.0 + dx, to.1 + dy, css(*color))
            }
            Item::Triangle { a, b, c, color } => out += &format!(r#"<polygon points="{},{} {},{} {},{}" fill="{}"/>"#, a.0 + dx, a.1 + dy, b.0 + dx, b.1 + dy, c.0 + dx, c.1 + dy, css(*color)),
            Item::Text { x, y, w, h, text, size, weight, color, align, wrap, line, tabular, caps } => {
                let weight = match weight {
                    Weight::Regular => 400,
                    Weight::Medium => 500,
                    Weight::SemiBold => 600,
                };
                let justify = match align {
                    Align::Left => "flex-start",
                    Align::Center => "center",
                    Align::Right => "flex-end",
                };
                let ta = match align {
                    Align::Left => "left",
                    Align::Center => "center",
                    Align::Right => "right",
                };
                let extra = format!("{}{}", if *tabular { "font-variant-numeric:tabular-nums;" } else { "" }, if *caps { "letter-spacing:.05em;" } else { "" });
                let inner = if *wrap {
                    format!(r#"<div style="width:{w}px;height:{h}px;overflow:hidden;line-height:{line}px;text-align:{ta}">{}</div>"#, esc(text))
                } else {
                    format!(r#"<div style="width:{w}px;height:{h}px;display:flex;align-items:center;justify-content:{justify}"><span style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis">{}</span></div>"#, esc(text))
                };
                out += &format!(r#"<foreignObject x="{}" y="{}" width="{w}" height="{h}"><div xmlns="http://www.w3.org/1999/xhtml" style="font:{weight} {size}px 'Livae Sans';color:{};{extra}">{inner}</div></foreignObject>"#, x + dx, y + dy, css(*color))
            }
            Item::Icon { icon, x, y, size, color } => {
                let img = crate::icons::icon(*icon, (size * 3.0) as u32, [color.r, color.g, color.b]);
                out += &format!(r#"<image x="{}" y="{}" width="{size}" height="{size}" opacity="{}" href="data:image/png;base64,{}"/>"#, x + dx, y + dy, color.a, base64(&img.png()))
            }
            Item::Lane { x, y, w, h } => {
                let img = crate::paint::lane(*w, *h, 2.0);
                out += &format!(r#"<image x="{}" y="{}" width="{w}" height="{h}" href="data:image/png;base64,{}"/>"#, x + dx, y + dy, base64(&img.png()))
            }
            Item::Hairline { x, y, w } => out += &format!(r#"<rect x="{}" y="{}" width="{w}" height="1" fill="url(#hair)"/>"#, x + dx, y + dy),
            Item::Glow { cx, cy, r, color } => {
                glow_id += 1;
                let id = format!("g{glow_id}");
                let mid = color.alpha(color.a * 0.42);
                let end = color.alpha(0.0);
                out += &format!(
                    r#"<defs><radialGradient id="{id}" cx="50%" cy="50%" r="50%"><stop offset="0%" stop-color="{}"/><stop offset="40%" stop-color="{}"/><stop offset="100%" stop-color="{}"/></radialGradient></defs><circle cx="{}" cy="{}" r="{r}" fill="url(#{id})"/>"#,
                    css(*color),
                    css(mid),
                    css(end),
                    cx + dx,
                    cy + dy,
                );
            }
            Item::Arc { cx, cy, r, start_deg, sweep_deg, width, color } => {
                let s = start_deg.to_radians();
                let e = (start_deg + sweep_deg).to_radians();
                let (x0, y0) = (cx + dx + r * s.cos(), cy + dy + r * s.sin());
                let (x1, y1) = (cx + dx + r * e.cos(), cy + dy + r * e.sin());
                let large = if sweep_deg.abs() > 180.0 { 1 } else { 0 };
                let sweep = if *sweep_deg >= 0.0 { 1 } else { 0 };
                out += &format!(
                    r#"<path d="M{x0:.2} {y0:.2} A{r} {r} 0 {large} {sweep} {x1:.2} {y1:.2}" fill="none" stroke="{}" stroke-width="{width}" stroke-linecap="round"/>"#,
                    css(*color)
                );
            }
        }
    }
    out
}

fn page(title: &str, scene: &Scene) -> String {
    let (w, h) = (scene.w, scene.h);
    format!(
        r##"<figure><figcaption>{title}</figcaption><svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
<defs><linearGradient id="hair" x1="0" x2="1"><stop offset="0" stop-color="#fff" stop-opacity=".17"/><stop offset=".45" stop-color="#fff" stop-opacity=".08"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient>
<linearGradient id="glass" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="#000" stop-opacity=".92"/><stop offset="1" stop-color="#000" stop-opacity=".72"/></linearGradient></defs>
<rect width="{w}" height="{h}" rx="30" fill="url(#glass)"/><rect x=".5" y=".5" width="{}" height="{}" rx="29.5" fill="none" stroke="rgba(255,255,255,.14)"/>
{}</svg></figure>"##,
        w - 1.0,
        h - 1.0,
        svg(scene, 0.0, 0.0)
    )
}

#[test]
#[ignore]
fn games_proof() {
    let Some(dir) = std::env::var_os("LIVAE_PROOF_DIR").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").canonicalize().unwrap();
    let face = |weight: u32, file: &str| format!("@font-face{{font-family:'Livae Sans';font-weight:{weight};src:url('file://{}/{file}')}}", fonts.display());
    let date = std::env::var("LIVAE_PROOF_DATE").ok().and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()).unwrap_or(day(0));
    let mut pages: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, scene: &Scene| pages.push((name.to_string(), page(name, scene)));

    // The note, before and after; the day's three rounds and its summary; all drills.
    let log = practised(date);
    let mut before = log.clone();
    before.rounds.retain(|r| r.day != state::key(date));
    let first = note::Face { date: Some(date), habits: vec![("Exercise".to_string(), None), ("Metacognitive distancing".to_string(), None)], dismiss: "Snooze 15 min".into(), ..note::Face::default() };
    add("note-1-empty", &note(&first, ""));
    let typed = "Long day, but the hard part finally moved. Walked after lunch and";
    add("note-2-typing", &note(&note::Face { day: Some(3), habits: vec![("Exercise".to_string(), Some(true)), ("Metacognitive distancing".to_string(), Some(false))], chars: typed.chars().count(), ..first.clone() }, typed));
    let done = "Long day, but the hard part finally moved. Walked after lunch and the afternoon felt calmer.";
    add("note-3-ready", &note(&note::Face { day: Some(3), habits: vec![("Exercise".to_string(), Some(true)), ("Metacognitive distancing".to_string(), Some(false))], chars: done.chars().count(), complete: true, ..first.clone() }, done));
    add("note-4-failed", &note(&note::Face { day: Some(1), habits: vec![("Exercise".to_string(), Some(true)), ("Metacognitive distancing".to_string(), Some(false))], chars: done.chars().count(), complete: true, error: true, ..first.clone() }, done));
    let mut s = Session::new(Place::Drills, date, None);
    s.log = before;
    s.open(Place::Sharp);
    for n in 0..ROUNDS {
        s.tick(14_000);
        add(&format!("sharp-{}-open", n + 1), &s.scene());
        answer(&mut s, n != 1);
        add(&format!("sharp-{}-answered", n + 1), &s.scene());
        press(&mut s, Action::Proceed);
    }
    add("sharp-4-summary", &s.scene());
    press(&mut s, Action::Open(Place::Drills));
    add("drills-1", &s.scene());
    add("drills-2-first-evening", &Session::new(Place::Drills, date, None).scene());
    add("sharp-5-summary-first-evening", &{
        let mut s = Session::new(Place::Sharp, date, None);
        (0..ROUNDS).for_each(|_| {
            answer(&mut s, true);
            press(&mut s, Action::Proceed);
        });
        s.scene()
    });

    // Every question of every drill: in play, and answered.
    for id in GameId::DRILLS {
        let count = [Flaw::count(), Dial::count(), Verdict::count(), Digits::count()][GameId::DRILLS.iter().position(|g| *g == id).unwrap()];
        for at in 0..count {
            let mut s = with(match id {
                GameId::Flaw => Drill::Flaw(Flaw::new(at)),
                GameId::Dial => Drill::Dial(Dial::new(at)),
                GameId::Verdict => Drill::Verdict(Verdict::new(at, Rng::new(at as u64))),
                _ => Drill::Digits(Digits::new(at, Rng::new(at as u64))),
            });
            s.tick(21_000);
            let first = match id {
                GameId::Flaw => Some(Action::Part(at % 4)),
                GameId::Verdict => Some(Action::Side(0)),
                _ => None,
            };
            if at % 3 == 1 && let Some(a) = first {
                press(&mut s, a);
            }
            if id == GameId::Digits {
                "65.5".chars().for_each(|c| { s.key(Key::Char(c), false); });
                s.keys = false;
            }
            add(&format!("every-{}-{at:02}-a", id.id()), &s.scene());
            while id == GameId::Digits && has(&s, "6") && s.scene().hit_of(Action::Erase).is_some() {
                press(&mut s, Action::Erase);
            }
            answer(&mut s, at % 4 != 3);
            add(&format!("every-{}-{at:02}-b", id.id()), &s.scene());
        }
    }

    for id in GameId::ARCHIVE {
        let mut s = game(id, date);
        s.tick(7000);
        // A telling middle state of each.
        match id {
            GameId::Groups => {
                let Game::Groups(g) = &s.game else { unreachable!() };
                let (board, words) = (g.board(), g.words());
                let at = |w: &str| words.iter().position(|x| *x == w).unwrap();
                let picks: Vec<usize> = board[1].words.iter().map(|w| at(w)).collect();
                for p in picks {
                    press(&mut s, Action::Word(p));
                }
                press(&mut s, Action::Submit);
                let Game::Groups(g) = &s.game else { unreachable!() };
                let words = g.words();
                let near: Vec<usize> = [board[0].words[0], board[0].words[1], board[0].words[2], board[2].words[0]].iter().map(|w| words.iter().position(|x| x == w).unwrap()).collect();
                for p in near {
                    press(&mut s, Action::Word(p));
                }
                press(&mut s, Action::Submit);
            }
            GameId::Lexis => {
                for w in ["crane", "drips"] {
                    for c in w.chars() {
                        s.key(Key::Char(c), false);
                    }
                    s.key(Key::Enter, false);
                }
                s.key(Key::Char('s'), false);
                s.key(Key::Char('t'), false);
                s.pointer_move(1.0, 1.0);
            }
            GameId::Pulse => {
                press(&mut s, Action::Play);
                for i in 0..6 {
                    let Game::Pulse(g) = &s.game else { unreachable!() };
                    if g.is_match(i) && i != 3 {
                        press(&mut s, Action::Match);
                    }
                    s.tick(pulse::STEP_MS);
                }
                s.tick(300);
            }
            GameId::Chrono => {
                // A picked card with its arrows; then a card carried down past one neighbour, over the next.
                press(&mut s, Action::Card(1));
                add("chrono-2-picked", &s.scene());
                press(&mut s, Action::Card(1));
                let hit = s.scene().hit_of(Action::Card(1)).unwrap();
                s.pointer_down(hit.x + 200.0, hit.y + 30.0);
                s.pointer_move(hit.x + 200.0, hit.y + 30.0 + 90.0);
                s.tick(1000);
            }
            _ => {
                let hit = s.scene().hit_of(Action::Answer(1)).unwrap();
                s.pointer_move(hit.x + 30.0, hit.y + 20.0);
            }
        }
        add(&format!("{}-1-playing", id.id()), &s.scene());
        let mut end = game(id, date);
        end.tick(83_000);
        finish(&mut end);
        add(&format!("{}-2-finished", id.id()), &end.scene());
    }
    drop(add);
    let style = format!(
        "{}{}{}body{{margin:0;background:#000;color:#a1a4aa;font:13px 'Livae Sans'}}main{{display:flex;flex-wrap:wrap;gap:32px;padding:32px;background:radial-gradient(40% 30% at 20% 30%,#3a3024,transparent),radial-gradient(40% 40% at 80% 70%,#1f2a36,transparent),#000}}figure{{margin:0}}figcaption{{margin:0 0 8px 4px}}",
        face(400, "LivaeSans-Regular.ttf"),
        face(500, "LivaeSans-Medium.ttf"),
        face(600, "LivaeSans-SemiBold.ttf")
    );
    let write = |name: &str, body: &str| std::fs::write(dir.join(format!("{name}.html")), format!("<!doctype html><meta charset=utf-8><style>{style}</style><main>{body}</main>")).unwrap();
    // A page for each view, and one for each drill with all its questions.
    for (name, body) in pages.iter().filter(|(n, _)| !n.starts_with("every-")) {
        write(name, body);
    }
    for id in GameId::DRILLS {
        let of = format!("every-{}", id.id());
        write(&of, &pages.iter().filter(|(n, _)| n.starts_with(&of)).map(|(_, b)| b.as_str()).collect::<String>());
    }
}
