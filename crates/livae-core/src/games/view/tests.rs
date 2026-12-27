use super::note::{Face, Laid, Press};
use super::*;
use crate::games::cards::{packs, Card};
use crate::games::run::{CARDS, HOURS};
use crate::journal::Draft;
use crate::settings::Habit;
use chrono::TimeDelta;

fn day(n: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 24).unwrap() + TimeDelta::days(n)
}

/// A session kept nowhere, with everything in its place.
fn still(place: Place, date: NaiveDate) -> Session {
    let mut s = Session::new(place, date, None);
    s.hold_still();
    s
}

fn press(s: &mut Session, action: Action) -> Outcome {
    let h = s.scene().hit_of(action).unwrap_or_else(|| panic!("{action:?} is not on the screen"));
    let (x, y) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
    s.pointer_down(x, y);
    let out = s.pointer_up(x, y);
    settle(s);
    out
}

fn settle(s: &mut Session) {
    let mut frames = 0;
    while s.animating() {
        s.tick(16);
        frames += 1;
        assert!(frames < 400, "never comes to rest");
    }
}

/// Answer the card that shows, right or wrong.
fn reply(s: &mut Session, right: bool) {
    match s.run_mut().card() {
        Card::Halves(c) => {
            press(s, Action::Half(if right { c.right } else { 1 - c.right }));
        }
        Card::Statement(c) => {
            press(s, Action::Say(c.holds == right));
        }
        Card::Dilemma(_) => {
            press(s, Action::Say(right));
        }
        Card::Number(c) => {
            s.run_mut().number = if right { c.answer } else { c.start };
            press(s, Action::Check);
        }
    }
}

/// A run whose first card is `card`.
fn showing(card: Card) -> Session {
    let mut s = still(Place::Run, day(0));
    *s.run_mut() = Run::of(day(0), [card; CARDS], Vec::new());
    s.hold_still();
    s
}

fn every_card() -> Vec<Card> {
    let p = packs();
    let mut all: Vec<Card> = p.halves.iter().map(Card::Halves).collect();
    all.extend(p.statements.iter().map(Card::Statement));
    all.extend(p.dilemmas.iter().map(Card::Dilemma));
    all.extend(p.numbers.iter().map(Card::Number));
    all
}

#[test]
fn every_card_fits_asked_and_answered() {
    for card in every_card() {
        for right in [true, false] {
            let mut s = showing(card);
            proof::fits(&s.scene());
            assert!(s.scene().h <= TALLEST, "{}", card.question());
            reply(&mut s, right);
            let told = s.scene();
            proof::fits(&told);
            assert!(told.h <= TALLEST, "{} is {} high", card.question(), told.h);
            assert!(told.hit_of(Action::Next).is_some());
            // A name never runs into its figure.
            for row in told.items.windows(2) {
                if let [Item::Text { text: name, size, weight, track, align: Align::Left, y, .. }, Item::Text { text: figure, size: fs, weight: fw, track: ft, align: Align::Right, y: fy, .. }] = row
                    && y == fy
                {
                    let w = metrics::width(name, *size, *weight, false, *track) + metrics::width(figure, *fs, *fw, false, *ft);
                    assert!(w + 16.0 <= INNER, "{name} runs into {figure}");
                }
            }
        }
    }
}

#[test]
fn every_board_fits_and_can_be_sorted() {
    for n in 0..packs().boards.len() as i64 {
        let mut s = still(Place::Board, day(n));
        proof::fits(&s.scene());
        assert_eq!(s.scene().hits.iter().filter(|h| matches!(h.action, Action::Word(_))).count(), 20);
        for g in 0..board::GROUPS - 1 {
            let words = s.board_mut().unwrap().group(g).1;
            for w in words.split(", ") {
                let i = s.board_mut().unwrap().words().position(|x| x == w).unwrap();
                press(&mut s, Action::Word(i));
            }
            press(&mut s, Action::Check);
            proof::fits(&s.scene());
        }
        assert!(s.finished() && s.scene().texts().contains(&"All five."), "board {n}");
        assert_eq!(s.sky().cover, 0.0);
    }
}

#[test]
fn a_run_goes_from_sunrise_to_night() {
    let mut s = still(Place::Run, day(0));
    for hour in HOURS.iter().take(CARDS) {
        assert_eq!(s.sky(), Sky { hour: Some(*hour), cover: COVER[3], glow: 1.0 });
        reply(&mut s, true);
        assert_eq!(s.sky().cover, 0.0);
        press(&mut s, Action::Next);
    }
    assert!(s.finished());
    let scene = s.scene();
    assert!(scene.texts().contains(&"20:30") && scene.texts().contains(&"The whole day. All seven."), "{:?}", scene.texts());
    // From there to the board, and out; the keyboard gets there too.
    let mut k = s.clone();
    assert_eq!(k.key(Key::Enter), Outcome::Leave);
    k.key(Key::Left);
    k.key(Key::Enter);
    assert_eq!(k.place(), Place::Board);
    press(&mut s, Action::Board);
    assert_eq!(s.place(), Place::Board);
    assert_eq!(press(&mut s, Action::Leave), Outcome::Leave);
}

#[test]
fn a_miss_clouds_the_window_over_and_the_day_stands_still() {
    let mut s = still(Place::Run, day(1));
    reply(&mut s, false);
    assert_eq!(s.sky(), Sky { hour: Some(HOURS[0]), cover: 1.0, glow: 1.0 });
    press(&mut s, Action::Next);
    assert_eq!(s.sky(), Sky { hour: Some(HOURS[0]), cover: COVER[3], glow: 1.0 });
    for _ in 1..CARDS {
        reply(&mut s, false);
        press(&mut s, Action::Next);
    }
    // Only the dilemma cannot be missed; the first two misses are kept.
    let scene = s.scene();
    proof::fits(&scene);
    assert!(scene.h <= TALLEST && scene.texts().contains(&"1 of 7 right. Six short of nightfall."), "{:?}", scene.texts());
}

/// The first two misses are each evening's first two cards: over a cycle every kind of card stands there.
#[test]
fn the_end_of_every_evening_fits() {
    for d in 0..120 {
        for right in 0..3 {
            let mut s = still(Place::Run, day(d));
            for i in 0..CARDS {
                reply(&mut s, i < right);
                press(&mut s, Action::Next);
            }
            let scene = s.scene();
            proof::fits(&scene);
            assert!(scene.h <= TALLEST, "{} is {} high", s.date(), scene.h);
        }
    }
}

#[test]
fn mistakes_on_the_board_take_the_light() {
    let mut s = still(Place::Board, day(0));
    let mut glow = Vec::new();
    for w in 0..4 {
        // Three of the first group and one of the second: one away, four times.
        let names: Vec<String> = (0..2).map(|g| s.board_mut().unwrap().group(g).1).collect();
        let (a, b): (Vec<&str>, Vec<&str>) = (names[0].split(", ").collect(), names[1].split(", ").collect());
        let four = [a[0], a[1], a[2], b[w]];
        let mark = |s: &mut Session| {
            for word in four {
                let i = s.board_mut().unwrap().words().position(|x| x == word).unwrap();
                press(s, Action::Word(i));
            }
        };
        mark(&mut s);
        press(&mut s, Action::Check);
        glow.push(s.sky().glow);
        if w < 3 {
            let said = s.scene().texts()[0].to_string();
            assert_eq!(said, ["One away. 3 tries left", "One away. 2 tries left", "One away. Last try"][w]);
            mark(&mut s);
        }
    }
    assert_eq!(glow, board::GLOW[1..]);
    let scene = s.scene();
    proof::fits(&scene);
    assert!(scene.texts().contains(&"The sun is down.") && s.finished());
    press(&mut s, Action::Board);
    assert_eq!((s.sky().glow, s.scene().hit_of(Action::Word(19)).is_some()), (1.0, true), "another board starts lit");
}

#[test]
fn white_runs_into_a_half_up_to_the_pointer() {
    let Some(card) = packs().halves.first().map(Card::Halves) else { panic!() };
    let mut s = showing(card);
    let h = s.scene().hit_of(Action::Half(1)).unwrap();
    s.pointer_move(W * 0.8, h.y + 20.0);
    let white = |s: &Session| s.scene().items.iter().filter_map(|i| if let Item::Clip { w, .. } = i { Some(*w) } else { None }).collect::<Vec<_>>();
    assert_eq!(white(&s), [W * 0.8]);
    // It lets go when the pointer leaves.
    s.pointer_leave();
    settle(&mut s);
    assert!(white(&s).is_empty());
    // The keyboard has no place in it: its half is white whole.
    s.key(Key::Down);
    settle(&mut s);
    assert_eq!(white(&s), [W]);
}

/// The evening's game can be left before it is begun, and says so (Mateus, 25.12.2026).
#[test]
fn a_game_nobody_began_can_be_skipped_whole() {
    let left = |s: &Session| {
        let scene = s.scene();
        proof::fits(&scene);
        let out = scene.hit_of(Action::Leave).unwrap();
        assert!(CELL.width("Skip game") <= out.w - PAD - 8.0, "{} in {}", CELL.width("Skip game"), out.w);
        ["Skip game", "Stop"].into_iter().find(|t| scene.texts().contains(t)).unwrap()
    };
    let mut s = Session::new(Place::Run, day(0), None);
    settle(&mut s);
    assert_eq!(left(&s), "Skip game");
    assert_eq!(s.clone().act(Action::Leave), Outcome::Leave);
    let a = s.focus();
    s.act(a);
    settle(&mut s);
    assert_eq!(left(&s), "Stop");
    let mut b = Session::new(Place::Board, day(0), None);
    settle(&mut b);
    assert_eq!(left(&b), "Skip game");
}

#[test]
fn the_number_is_pulled_or_typed() {
    let card = Card::Number(&packs().numbers[0]);
    let mut s = showing(card);
    let (h, from) = (s.scene().hit_of(Action::Number).unwrap(), s.run_mut().number);
    s.pointer_down(200.0, h.y + 40.0);
    assert_eq!(s.pointer_move(202.0, h.y + 40.0), Outcome::None, "a press that hardly moves is no pull");
    s.pointer_move(260.0, h.y + 40.0);
    s.pointer_up(260.0, h.y + 40.0);
    let pulled = s.run_mut().number;
    assert!(pulled > from * 1.2 && pulled < from * 1.5, "{from} to {pulled}");
    // Alt+Tab in the middle of a pull: moving on without the button pulls nothing.
    s.pointer_down(200.0, h.y + 40.0);
    s.pointer_lost();
    s.pointer_move(400.0, h.y + 40.0);
    assert_eq!((s.run_mut().number, s.pointer_lost()), (pulled, Outcome::None));
    for c in "12k".chars() {
        s.key(Key::Char(c));
    }
    assert_eq!((s.run_mut().number, s.scene().texts().contains(&"12,000")), (12_000.0, true));
    s.key(Key::Backspace);
    assert_eq!(s.run_mut().number, 1200.0);
    (0..12).for_each(|_| {
        s.key(Key::Char('9'));
    });
    proof::fits(&s.scene());
    s.key(Key::Enter);
    settle(&mut s);
    assert_eq!(s.run_mut().told().len(), 1);
}

#[test]
fn a_whole_evening_by_keyboard() {
    let mut s = still(Place::Run, day(3));
    for _ in 0..CARDS {
        // The first press shows where the keyboard is, the next one answers.
        while s.run_mut().answer().is_none() {
            s.key(Key::Enter);
        }
        settle(&mut s);
        assert_eq!(s.key(Key::Enter), Outcome::Redraw);
        settle(&mut s);
    }
    assert!(s.finished());
    s.open(Place::Board);
    s.key(Key::Right);
    s.key(Key::Down);
    s.key(Key::Space);
    assert!(s.board_mut().unwrap().is_picked(5));
    assert_eq!(s.key(Key::Escape), Outcome::Leave);
}

#[test]
fn what_was_played_is_kept_and_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(state::FILE);
    let open = |place| {
        let mut s = Session::new(place, day(0), Some(path.clone()));
        s.hold_still();
        s
    };
    let mut s = open(Place::Run);
    reply(&mut s, true);
    press(&mut s, Action::Next);
    reply(&mut s, false);
    // Closed in the middle: the third card is next.
    let mut s = open(Place::Run);
    assert_eq!(s.run_mut().told(), [true, false]);
    assert!(s.scene().texts()[0].starts_with("3 of 7"));
    for _ in 2..CARDS {
        reply(&mut s, true);
        press(&mut s, Action::Next);
    }
    assert_eq!(GamesState::load(&path).result(day(0), run::ID), Some("6/7"));
    // Opened again, it shows how it went.
    assert!(open(Place::Run).scene().texts().contains(&"18:00"));
    // A board already played that evening gives way to another one.
    let first = open(Place::Board).scene().texts().iter().map(|t| t.to_string()).collect::<Vec<_>>();
    state::record(&path, day(0), board::ID, "5/5").unwrap();
    assert_ne!(first, open(Place::Board).scene().texts());
}

#[test]
fn a_screen_arrives_and_comes_to_rest() {
    let mut s = Session::new(Place::Run, day(0), None);
    // The question; the bottom row stands still from card to card.
    let shown = |s: &Session| s.scene().items.iter().filter_map(|i| if let Item::Text { color, wrap: true, .. } = i { Some(color.a) } else { None }).fold(0.0, f32::max);
    assert_eq!(shown(&s), 0.0);
    assert!(s.animating());
    let mut before = 0.0;
    for _ in 0..20 {
        s.tick(16);
        assert!(shown(&s) >= before);
        before = shown(&s);
    }
    settle(&mut s);
    assert!(!s.tick(16) && shown(&s) == 1.0, "at rest nothing needs drawing");
    // The panel's height glides to the next screen's.
    let h = s.size().1;
    reply(&mut s, true);
    assert!(s.size().1 > h);
    // With Reduce Motion everything is there at once.
    let mut s = still(Place::Run, day(0));
    s.act(Action::Say(true));
    let _ = s.run_mut();
    s.tick(16);
    assert!(!s.animating());
}

fn face(note: &str, day_word: Option<usize>, habits: &[(&str, Option<bool>)]) -> Face {
    let list: Vec<Habit> = habits.iter().map(|(n, _)| Habit { key: n.to_string(), label: n.to_string() }).collect();
    let mut draft = Draft::default();
    draft.day = day_word;
    for (n, a) in habits {
        if let Some(a) = a {
            draft.set(n, *a);
        }
    }
    Face { dismiss: "Snooze 15 min".into(), lines: 3, ..Face::of(&draft, &list, note.into(), day(0)) }
}

#[test]
fn the_journal_is_one_calm_screen() {
    let two = [("Exercise", Some(true)), ("Distancing", None)];
    let Laid { scene, note, .. } = face("", None, &two).lay();
    proof::fits(&scene);
    assert_eq!((scene.w, scene.h, note), (520.0, 543.0, (32.0, 222.0, 456.0, 96.0)));
    assert!(scene.texts().starts_with(&["Thursday, 24.12.2026", "How was today?"]));
    // The answered day is the title, and Save lights up once everything is there.
    let long = "x".repeat(90);
    let f = face(&long, Some(3), &[("Exercise", Some(true)), ("Distancing", Some(false))]);
    let done = f.lay().scene;
    assert!(f.complete && done.texts()[1] == "Great" && note::sky(f.day).cover == COVER[3]);
    let save = |s: &Scene| s.items.iter().any(|i| matches!(i, Item::Fill { x, w, color, .. } if *x == W / 2.0 && *w == W / 2.0 && *color == ACTION));
    assert!(save(&done) && !save(&scene));
    // Any number of habits, and names too long for half a row, which then take a whole one.
    for n in 0..7 {
        let many: Vec<(String, Option<bool>)> = (0..n).map(|i| (format!("Habit {i}"), Some(i % 2 == 0))).collect();
        let f = Face { habits: many, ..face("", None, &[]) };
        proof::fits(&f.lay().scene);
    }
    let whole = Face { habits: vec![("Metacognitive distancing".into(), None), ("Exercise".into(), None)], ..face("", None, &[]) }.lay().scene;
    proof::fits(&whole);
    assert_eq!(whole.h, scene.h + 64.0);
    // The panel grows with the thought, up to six lines.
    let tall = |lines| Face { lines, ..face("", None, &two) }.lay();
    assert_eq!([1, 4, 9].map(|n| tall(n).scene.h), [543.0, 575.0, 639.0]);
    // A failed save is said where the eye starts.
    let failed = Face { error: true, ..face("", None, &two) }.lay().scene;
    proof::fits(&failed);
    assert_eq!(failed.texts()[0], note::ERROR_TEXT);
}

#[test]
fn the_keyboard_walks_the_journal() {
    let walk = |back| {
        let (mut at, mut seen) = (None, Vec::new());
        for _ in 0..6 {
            at = note::tab(at, Some(2), 2, back);
            seen.push(at);
        }
        seen
    };
    let n = |p| Some(Action::Note(p));
    assert_eq!(walk(false), [n(Press::Day(2)), n(Press::Habit(0)), n(Press::Habit(1)), Some(Action::Dismiss), n(Press::Save), None]);
    assert_eq!(walk(true)[0], n(Press::Save));
    assert_eq!(note::arrow(n(Press::Day(0)), -1), n(Press::Day(0)));
    assert_eq!((note::arrow(n(Press::Habit(1)), -1), note::arrow(n(Press::Habit(1)), 1)), (n(Press::Yes(1)), n(Press::No(1))));
    // A place the keyboard is on shows its ring.
    let rings = |f: Face| f.lay().scene.items.iter().filter(|i| matches!(i, Item::Stroke { .. })).count();
    assert_eq!((rings(face("", None, &[])), rings(Face { focus: n(Press::Day(1)), ..face("", None, &[]) })), (0, 1));
}

#[test]
fn the_chosen_day_rises_and_the_face_comes_to_rest() {
    let mut m = note::Motion::opening(None);
    let mut frames = 0;
    while m.tick(16, Some(3), 479.0) {
        frames += 1;
    }
    assert!((60..120).contains(&frames), "{frames}");
    let f = Face { motion: m, ..face("", Some(3), &[]) };
    assert_eq!(f.lay().scene, face("", Some(3), &[]).lay().scene);
}

/// `LIVAE_PROOF_DIR=dir cargo test -p livae-core -- --ignored evening_proof`: every kind of screen with the real font,
/// for checking by eye. `LIVAE_PROOF_LIGHT` is a picture of the window's light to put behind them.
#[test]
#[ignore]
fn evening_proof() {
    let Some(dir) = std::env::var_os("LIVAE_PROOF_DIR").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let light = std::env::var("LIVAE_PROOF_LIGHT").ok();
    let mut figures = Vec::new();
    let mut add = |name: &str, scene: Scene| figures.push((name.to_string(), proof::svg(&scene, name, light.as_deref())));
    let two = |a, b| [("Exercise", a), ("Distancing", b)];
    add("journal-open", face("", None, &two(None, None)).lay().scene);
    add("journal-ready", face(&"x".repeat(95), Some(3), &two(Some(true), Some(false))).lay().scene);
    add("journal-keyboard", Face { focus: Some(Action::Note(Press::Habit(1))), hover: Some(Action::Note(Press::Day(1))), ..face("", None, &two(None, None)) }.lay().scene);
    let p = packs();
    for (name, card) in [("halves", Card::Halves(&p.halves[0])), ("statement", Card::Statement(&p.statements[0])), ("dilemma", Card::Dilemma(&p.dilemmas[0])), ("number", Card::Number(&p.numbers[0]))] {
        for right in [None, Some(true), Some(false)] {
            let mut s = showing(card);
            match right {
                None if name == "halves" => {
                    let y = s.scene().hit_of(Action::Half(0)).unwrap().y + 9.0;
                    s.pointer_move(W * 0.61, y);
                }
                None => {}
                Some(r) => reply(&mut s, r),
            }
            add(&format!("{name}-{}", match right { None => "asked", Some(true) => "right", _ => "wrong" }), s.scene());
        }
    }
    let mut s = still(Place::Run, day(0));
    for i in 0..CARDS {
        reply(&mut s, i != 2 && i != 6);
        press(&mut s, Action::Next);
    }
    add("end", s.scene());
    let mut s = still(Place::Board, day(0));
    (0..3).for_each(|i| {
        press(&mut s, Action::Word(i * 5));
    });
    add("board-open", s.scene());
    (0..3).for_each(|i| {
        press(&mut s, Action::Word(i * 5));
    });
    for g in [0, 2] {
        for w in s.board_mut().unwrap().group(g).1.split(", ") {
            let i = s.board_mut().unwrap().words().position(|x| x == w).unwrap();
            press(&mut s, Action::Word(i));
        }
        press(&mut s, Action::Check);
    }
    add("board-two", s.scene());
    let sched = crate::sleep::SleepSchedule::new("23:00", 15);
    add("sleep", crate::sleep::Face::new(&sched, day(0).and_hms_opt(23, 45, 0).unwrap()).lay());
    std::fs::write(dir.join("evening.html"), proof::page(&figures)).unwrap();
}

/// How a card went, for `Run::of`.
#[test]
fn a_finished_run_shows_its_end() {
    let run = Run::of(day(0), std::array::from_fn(|_| Card::Dilemma(&packs().dilemmas[0])), vec![true; CARDS]);
    assert_eq!((run.finished(), run.hour(), run.right()), (true, 20.5, 7));
}
