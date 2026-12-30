//! Presses the keys. Every screen is drawn and used with invented data; no terminal, no network.
use crate::app::*;
use crate::demo::{self, Sim};
use crate::keys::{Input, Key};
use crate::{draw, shots, text, theme};
use hole_core::api::*;

fn app(look: Look) -> App { let (t, i) = theme::load(None, None).unwrap(); App::new(t, i, look) }
fn picture(a: &App) -> String { let g = draw(a, 200, 60); let mut s = String::new(); g.ansi(None, false, crate::cells::Colours::True, &mut s); s }

fn key(name: &str) -> Vec<Key> {
    match name { "enter" => vec![Key::Enter], "esc" => vec![Key::Esc], "tab" => vec![Key::Tab], "space" => vec![Key::Char(' ')], "ctrl+c" => vec![Key::Ctrl('c')], "ctrl+j" => vec![Key::AltEnter], "ctrl+a" => vec![Key::Ctrl('a')], "F1" => vec![Key::F(1)], "↑↓" => vec![Key::Up, Key::Down], "← →" => vec![Key::Left, Key::Right], k => vec![Key::Char(k.chars().next().unwrap())] }
}

#[test]
fn every_key_in_every_footer_does_something() {
    let mut pressed = 0;
    for look in [Look::Quiet, Look::Wagon] { for screen in shots::NAMES {
        if screen == "hidden" { continue }
        let mut a = app(look); let _ = shots::set(&mut a, screen).unwrap();
        for (k, what) in a.keys() {
            // Up or down may be at its end; one of the two has to do something. Scrolling needs something to scroll.
            if what == "scroll" { continue }
            let did = key(k).into_iter().any(|k| {
                let mut a = app(look); let sent = shots::set(&mut a, screen).unwrap();
                // An empty line has nothing to say or to clear.
                if screen == "chat" { a.chat.insert("hello") }
                let before = picture(&a);
                a.key(k);
                a.quit || a.closing.is_some() || !a.effects.is_empty() || sent.try_recv().is_ok() || picture(&a) != before
            });
            assert!(did, "{look:?} {screen}: {k} ({what}) did nothing");
            pressed += 1;
        }
    } }
    assert!(pressed > 200, "{pressed}");
}

#[test]
fn every_screen_at_every_size() {
    for look in [Look::Quiet, Look::Wagon] { for screen in shots::NAMES { let mut a = app(look); let _ = shots::set(&mut a, screen).unwrap(); for (w, h) in [(20, 8), (60, 16), (79, 23), (80, 24), (96, 28), (100, 30), (123, 28), (124, 60), (140, 42), (300, 24), (300, 90), (500, 200)] { let g = draw(&a, w, h); assert_eq!((g.w, g.h), (w, h)) } } }
}

#[test]
fn any_keys_in_any_order() {
    let mut x = 99u32;
    let mut roll = |n: u32| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x % n };
    let all = [Key::Enter, Key::Esc, Key::Tab, Key::BackTab, Key::Up, Key::Down, Key::Left, Key::Right, Key::PageDown, Key::PageUp, Key::Home, Key::End, Key::Back, Key::Delete, Key::AltEnter, Key::F(1), Key::Ctrl('a'), Key::Ctrl('u'), Key::WordLeft];
    for round in 0..60 {
        let mut sim = match round % 6 { 0 => Sim::busy(), 1 => Sim::crowd(12, 50), 2 => Sim::odd(), 3 => Sim::alone(), 4 => Sim::crowd(1, 0), _ => Sim::crowd(2, 3) };
        let mut a = app(if round % 2 == 0 { Look::Quiet } else { Look::Wagon }); a.demo = true;
        let (act, acts) = std::sync::mpsc::channel(); let (_say, events) = std::sync::mpsc::channel();
        let room = std::sync::Arc::new(std::sync::Mutex::new(sim.room.clone()));
        a.attach(Handle { room: room.clone(), act, events });
        let mut now = 0.0;
        for step in 0..400 {
            let k = if roll(3) == 0 { all[roll(all.len() as u32) as usize] } else { Key::Char(char::from(32 + roll(95) as u8)) };
            if roll(40) == 0 { a.input(Input::Paste("日本 🎉\x1b[2J\nhttps://a.example/#k=1".into())) }
            a.input(Input::Key(k));
            for d in acts.try_iter() { sim.act(d) }
            sim.step(0.3); now += 0.3;
            *room.lock().unwrap() = sim.room.clone();
            a.tick(now); a.effects.clear();
            // Opening another demo room would leave a thread behind for each one.
            if a.quit || a.closing.is_some() || matches!(a.top(), Screen::Over { .. } | Screen::Start { .. } | Screen::Names { .. } | Screen::Opening) { break }
            if step % 7 == 0 { draw(&a, 60 + roll(200) as usize, 16 + roll(60) as usize); }
        }
    }
}

#[test]
fn a_key_never_answers_a_question_it_was_not_meant_for() {
    let mut a = app(Look::Quiet); let sent = shots::set(&mut a, "room").unwrap();
    let first = a.room.knocks[0].key;
    let mut later = a.room.knocks[0].clone(); later.key = 77; later.name = "Stranger".into();
    // Someone else turns up first in the list: the strip stays with the one it's showing.
    a.live.as_ref().unwrap().room.lock().unwrap().knocks.insert(0, later);
    a.tick(9.0); a.key(Key::Char('y'));
    assert!(sent.try_recv().is_err() && draw(&a, 100, 30).plain().contains("Which code do they read out?"));
    a.key(Key::Enter); a.key(Key::Char('y')); assert!(sent.try_recv().is_err(), "only picking a code does it");
    let said = a.room.knocks.iter().find(|k| k.key == first).unwrap().codes[2].clone();
    a.key(Key::Char('3'));
    assert!(matches!(sent.try_recv(), Ok(Do::LetIn(k, c)) if k == first && c == said));
    // The next one is up now. A second press straight away is ignored, a later one counts.
    a.key(Key::Char('y')); assert!(sent.try_recv().is_err());
    a.now += 1.0; a.key(Key::Char('n')); assert!(matches!(sent.try_recv(), Ok(Do::TurnAway(77))));
}

#[test]
fn ending_and_stopping_ask_first_and_say_what_is_cut_off() {
    let mut a = app(Look::Quiet); let sent = shots::set(&mut a, "room").unwrap();
    a.key(Key::Char('Q'));
    assert!(draw(&a, 100, 30).plain().contains("7 files are still on their way to Baron von Toast."), "{}", draw(&a, 100, 30).plain());
    a.key(Key::Enter); a.key(Key::Char(' ')); assert!(sent.try_recv().is_err(), "only y does it");
    a.key(Key::Esc); assert!(matches!(a.top(), Screen::Room));
    a.key(Key::Char('d')); assert!(sent.try_recv().is_err()); a.key(Key::Char('y')); assert!(matches!(sent.try_recv(), Ok(Do::Stop(_))));
    a.key(Key::Ctrl('c')); a.key(Key::Ctrl('c')); assert!(matches!(sent.try_recv(), Ok(Do::EndForEveryone))); assert!(a.closing.is_some());
}

#[test]
fn stealth_is_silent_nameless_and_hides_on_esc_esc() {
    let mut a = app(Look::Wagon); let _ = shots::set(&mut a, "room").unwrap();
    a.room.stealth = true;
    a.now = 10.0; a.key(Key::Esc); a.now = 10.2; a.key(Key::Esc);
    assert_eq!(draw(&a, 100, 30).plain().trim(), "");
    a.key(Key::Char('Q')); a.input(Input::Paste("x".into())); assert!(a.hidden, "nothing else wakes it");
    a.now = 20.0; a.key(Key::Esc); a.now = 21.0; a.key(Key::Esc); assert!(a.hidden, "too slow is not twice");
    a.now = 21.2; a.key(Key::Esc); assert!(!a.hidden);
    // Names can only be rerolled.
    let mut a = app(Look::Quiet); a.demo = true; a.stealth = true; let _ = shots::set(&mut a, "names").unwrap(); a.stealth = true;
    a.key(Key::Up); a.key(Key::Up); a.key(Key::Up); a.key(Key::Enter); assert!(!a.writing());
}

#[test]
fn nothing_is_left_when_the_room_is_over() {
    let mut a = app(Look::Quiet); let _ = shots::set(&mut a, "typing").unwrap();
    a.live.as_ref().unwrap().room.lock().unwrap().stage = Stage::Over("The host closed the room.".into());
    a.tick(9.0);
    assert!(matches!(a.top(), Screen::Over { .. }) && a.live.is_none() && a.room.people.is_empty() && a.room.chat.is_empty() && a.chat.empty() && a.names.is_empty() && a.motion.by.is_empty() && a.sel.is_none());
    let s = draw(&a, 140, 42).plain(); for n in ["Baron", "goat", "Moose", "walrus"] { assert!(!s.contains(n)) }
}

#[test]
fn strangers_text_stays_text() {
    for look in [Look::Quiet, Look::Wagon] { for (w, h) in [(80, 24), (140, 42)] {
        let mut a = app(look); let _ = shots::set(&mut a, "room-odd").unwrap();
        let mut s = String::new(); draw(&a, w, h).ansi(None, true, crate::cells::Colours::True, &mut s);
        // Every escape in the output is one of the two this program writes: colours and cursor moves.
        for part in s.split('\x1b').skip(1) { let end = part.find(|c: char| c.is_ascii_alphabetic()).unwrap(); assert!(part.starts_with('[') && matches!(&part[end..end + 1], "m" | "H") && part[1..end].bytes().all(|b| b.is_ascii_digit() || b == b';'), "{part:?}") }
        assert!(!s.chars().any(|c| c != '\x1b' && text::gone(c)));
        // And every row is exactly as wide as the window.
        for row in draw(&a, w, h).plain().lines() { assert!(text::width(row) <= w, "{row}") }
    } }
}

#[test]
fn links() {
    let l = demo::link("x");
    assert_eq!(find_link(&format!("You’re Baron von Toast. {l} Best opened in a private window.")).as_deref(), Some(l.as_str()));
    assert_eq!(find_link(&format!("<{l}>.")).as_deref(), Some(l.as_str()));
    let l = format!("filehole:#k={0}&d={1}&t={1}", "A".repeat(43), "B".repeat(22));
    assert_eq!(find_link(&format!("Come in: {l}. Bring snacks")).as_deref(), Some(l.as_str()));
    for s in ["", "https://example.com/", "javascript:#k=1", "file:///x#k=1"] { assert_eq!(find_link(s), None) }
}
