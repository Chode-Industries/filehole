//! Invented people and files, for pictures and for looking at a screen without anyone else.
use hole_core::*;

pub fn room(which: &str) -> Room {
    let person = |name: &str, here: bool, me: bool, host: bool, direct: bool| Person { id: here.then(|| name.into()), name: name.into(), me, host, checked: true, direct, ..Person::default() };
    let load = |id: &str, incoming: bool, name: &str, who: &str, size: u64, done: u64, state: State| Load { id: id.into(), incoming, name: name.into(), from: if incoming { who.into() } else { "Comrade Cabbage-Soup".into() }, to: vec![LoadTo { name: if incoming { "Comrade Cabbage-Soup".into() } else { who.into() }, state, done, speed: 0.0 }], files: vec![(name.into(), size)], count: 1, size, done, speed: if state == State::Moving { 11.4e6 } else { 0.0 }, left: (state == State::Moving).then_some(96.0), state, padded: false, note: String::new(), place: "/home/you/Downloads".into(), trouble: String::new() };
    let mut r = Room { stage: Stage::Inside, me: "Comrade Cabbage-Soup".into(), host: true, link: Link::Open, checking: true, all_direct: true, ..Room::default() };
    r.people = vec![person("Comrade Cabbage-Soup", true, true, true, false)];
    if which == "alone" { r.people.push(person("Comrade Turnip", false, false, false, false)); return r }
    r.people.extend([person("Comrade Turnip", true, false, false, true), person("Comrade Gazebo", true, false, false, true), person("Comrade Sausage", false, false, false, false)]);
    r.loads = vec![load("a", false, "T-30 schematics", "Comrade Turnip", 2_400_000_000, 1_310_000_000, State::Moving), load("b", true, "battleship_potemkin.mkv", "Comrade Gazebo", 810_000_000, 810_000_000, State::Done)];
    r.chat = vec![Line { who: "Comrade Gazebo".into(), me: false, text: "is from 1925. no spoilers".into() }, Line { who: "Comrade Cabbage-Soup".into(), me: true, text: "good film. schematics are on the way".into() }];
    if which == "door" { r.knocks = vec![Knock { key: 1, name: "Comrade Sausage".into(), codes: ["copper pancake 42", "velvet anchor 17", "sleepy trumpet 88", "marble otter 30"].map(String::from), listed: true, taken: false }] }
    if which == "offer" { let mut l = load("c", true, "Vodka recipe", "Comrade Gazebo", 3_200_000_000, 0, State::Offered); l.count = 214; l.note = "from babushka, some pages are wet".into(); r.loads.insert(0, l) }
    r
}
