//! An invented room that answers everything a real one does. For `--demo`, for pictures, and for the tests.
//! Nothing here opens a connection or touches a file.
use hole_core::api::*;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MB: f64 = 1e6;
const NAMES: [&str; 14] = ["Comrade Turnip", "Comrade Radish", "Comrade Zeppelin", "Comrade Sausage", "Comrade Teapot", "Comrade Accordion", "Comrade Walrus", "Comrade Crumpet", "Comrade Badger", "Comrade Gherkin", "Comrade Trousers", "Comrade Narwhal", "Comrade Spatula", "Comrade Hedgehog"];
const CODES: [&str; 4] = ["copper pancake 42", "velvet harbor 17", "marble pigeon 88", "winter kettle 63"];

pub struct Sim { pub room: Room, t: f64, count: u64, base: Vec<(String, f64)>, plan: Vec<(f64, Plan)>, events: Vec<Event> }
enum Plan { Link(Link), Knock(String), Inside(bool), Says(String, &'static str), Wants(String, &'static str), Offers(String, &'static str, f64), Answers(LoadId), Over(&'static str) }

pub fn name(i: usize) -> String { NAMES[i % NAMES.len()].into() }

fn person(name: &str, id: bool) -> Person { Person { id: id.then(|| format!("demo-{name}")), name: name.into(), checked: id, direct: id, ..Default::default() } }

impl Sim {
    fn bare(me: &str, host: bool) -> Sim {
        let mut room = Room { stage: Stage::Inside, me: me.into(), host, checking: true, all_direct: true, ..Default::default() };
        room.people.push(Person { me: true, host, ..person(me, true) });
        Sim { room, t: 0.0, count: 0, base: Vec::new(), plan: Vec::new(), events: Vec::new() }
    }

    fn id(&mut self) -> LoadId { self.count += 1; format!("demo-{}", self.count) }

    /// How fast someone's line is: steady, with a wobble of its own.
    fn line(&self, who: &str) -> f64 {
        let i = self.base.iter().position(|b| b.0 == who).unwrap_or(0) as f64;
        let base = self.base.iter().find(|b| b.0 == who).map_or(9.0, |b| b.1);
        let t = self.t;
        base * MB * (1.0 + 0.16 * (t * 0.35 + i * 2.0).sin() + 0.08 * (t * 0.9 + i).sin() + 0.04 * (t * 2.3 + i * 3.0).sin())
    }

    fn join(&mut self, who: &str, speed: f64) { self.base.push((who.into(), speed)); match self.room.people.iter_mut().find(|p| p.name == who) { Some(p) => *p = Person { host: p.host, ..person(who, true) }, None => self.room.people.push(person(who, true)) } }

    fn load(&mut self, name: &str, size: f64, from: &str, to: &[(&str, f64)], state: State) {
        let id = self.id();
        let incoming = from != self.room.me;
        let size = (size * MB) as u64;
        let to: Vec<LoadTo> = to.iter().map(|(n, d)| LoadTo { name: n.to_string(), state, done: (size as f64 * d) as u64, speed: 0.0 }).collect();
        let done = if incoming || to.is_empty() { to.first().map_or(0, |t| t.done) } else { to.iter().map(|t| t.done).sum::<u64>() / to.len() as u64 };
        self.room.loads.push(Load { id, incoming, name: name.into(), from: from.into(), to, files: vec![(name.into(), size)], count: 1, size, done, speed: 0.0, left: None, state, padded: false, note: String::new(), place: String::new(), trouble: String::new() });
    }

    /// The room in the pictures: four people, three things on the move, someone at the door.
    pub fn busy() -> Sim {
        let mut s = Sim::bare("Comrade Cabbage-Soup", true);
        for (n, v) in [("Comrade Turnip", 21.4), ("Comrade Radish", 14.8), ("Comrade Zeppelin", 8.9)] { s.join(n, v) }
        let me = s.room.me.clone();
        s.load("Holiday footage", 4210.0, &me, &[("Comrade Turnip", 0.45), ("Comrade Radish", 0.22), ("Comrade Zeppelin", 0.58)], State::Moving);
        s.load("tractor_manual.pdf", 810.0, "Comrade Turnip", &[(&me, 0.67)], State::Moving);
        s.load("cabin plans", 64.0, &me, &[("Comrade Radish", 1.0)], State::Done);
        let files = ["The one with the goat.mov", "The other one with the goat.mov", "Lake at dawn.mov", "Dave falls in.mov", "Dave falls in again.mov", "Sunburn, a study.jpg", "Map with our route on it.pdf"];
        s.room.loads[0].files = files.iter().enumerate().map(|(i, f)| (format!("Holiday footage/{f}"), [1410, 1220, 640, 512, 400, 21, 7][i] * MB as u64)).collect();
        s.room.loads[0].padded = true; s.room.loads[0].count = 7; s.room.loads[2].count = 2;
        s.room.loads[1].place = "Downloads".into();
        s.room.loads[2].files = vec![("cabin plans/ground floor.pdf".into(), 41_000_000), ("cabin plans/loft.pdf".into(), 23_000_000)];
        s.room.people[2].route = Route::DirectAndShared; s.room.people[3].route = Route::Shared; s.room.people[1].route = Route::Direct;
        for (who, text) in [("Comrade Turnip", "is this the one with the goat"), ("Comrade Zeppelin", "there are two with the goat"), (&me, "sending both. brace yourselves"), ("Comrade Radish", "my barrel is filling up nicely"), ("Comrade Turnip", "that sentence is haunting me")] { s.says(who, text) }
        s.events.clear();
        s.knock("Comrade Sausage");
        s.t = 6.0;
        s.plan = vec![(20.0, Plan::Says(name(0), "the goat has entered the frame")), (34.0, Plan::Offers(name(1), "marigold_mix_final.flac", 41.0)), (55.0, Plan::Wants(name(2), "the photo where Dave falls in")), (70.0, Plan::Says(name(2), "I would like it framed"))];
        s
    }

    /// As many people and files as asked for, in every state there is.
    pub fn crowd(people: usize, loads: usize) -> Sim {
        let mut s = Sim::bare("Comrade Cabbage-Soup", true);
        for i in 0..people.saturating_sub(1) { s.join(&if i < NAMES.len() { name(i) } else { format!("{} {}", name(i), i) }, 3.0 + (i * 7 % 23) as f64) }
        let me = s.room.me.clone();
        let states = [State::Moving, State::Moving, State::Done, State::Paused, State::Waiting, State::Checking, State::Refused, State::Saving, State::Stopped, State::Failed, State::Asked, State::Offered];
        let kinds = ["Holiday footage", "tractor_manual.pdf", "cabin plans", "band practice.wav", "scans", "thesis_v9.docx", "Lake at dawn.mov"];
        let names: Vec<String> = s.room.people.iter().skip(1).map(|p| p.name.clone()).collect();
        if names.is_empty() { return s }
        for i in 0..loads {
            let st = states[i % states.len()];
            let d = match st { State::Done | State::Saving => 1.0, State::Offered | State::Asked | State::Refused => 0.0, _ => 0.1 + (i * 37 % 80) as f64 / 100.0 };
            let label = if i < kinds.len() { kinds[i].to_string() } else { format!("{} {}", kinds[i % kinds.len()], i / kinds.len() + 1) };
            let from = &names[i % names.len()];
            if i % 3 == 1 { s.load(&label, 30.0 + (i * 211 % 5000) as f64, from, &[(&me, d)], st) }
            else { let to: Vec<(&str, f64)> = names.iter().enumerate().filter(|(k, _)| i % 4 == 0 || k % (i + 1) == 0).map(|(k, n)| (n.as_str(), if st == State::Moving { (d * (0.6 + k as f64 * 0.13)) % 1.0 } else { d })).collect(); s.load(&label, 30.0 + (i * 211 % 5000) as f64, &me, &to, st) }
            if st == State::Failed { if let Some(l) = s.room.loads.last_mut() { l.trouble = "The disk is full.".into() } }
        }
        let routes = [Route::Direct, Route::Shared, Route::Carried, Route::DirectAndShared, Route::None];
        for (i, p) in s.room.people.iter_mut().enumerate().skip(1) { p.route = routes[i % 5]; p.hides = i % 5 == 2; p.checked = i % 4 != 3 }
        if people > 5 { let n = s.room.people.len() - 1; s.room.people[n] = Person { ..person(&names[n - 1], false) } }
        s.t = 6.0;
        s
    }

    /// Everything that can break a layout: long names, wide letters, emoji, and names that try to steer the terminal.
    pub fn odd() -> Sim {
        let mut s = Sim::bare("The Extremely Long-Winded Archduke of Upholstery 99", true);
        for (n, v) in [("ばななおばけのだいぼうけん", 12.0), ("Zo\u{308}e\u{301} 🦙🎺🎉", 7.0), ("\x1b[31mRed\x1b[2J\x07Herring", 4.0), ("\u{202e}gnorw yaw eht", 3.0)] { s.join(n, v) }
        let me = s.room.me.clone();
        s.load("2026-08-14 Family gathering at the lake house, everybody's cameras combined, final FINAL version (3).tar.gz", 98_210.0, &me, &[("ばななおばけのだいぼうけん", 0.31), ("Zo\u{308}e\u{301} 🦙🎺🎉", 0.12)], State::Moving);
        s.load("夏休みの動画 🏖️ とても長いファイル名のテスト.mov", 1810.0, "ばななおばけのだいぼうけん", &[(&me, 0.52)], State::Moving);
        s.load("👨‍👩‍👧‍👦👍🏽🇫🇷 \x1b]0;pwned\x07.zip", 0.004, "\x1b[31mRed\x1b[2J\x07Herring", &[(&me, 0.4)], State::Paused);
        s.load("a", 0.0, &me, &[("\u{202e}gnorw yaw eht", 1.0)], State::Done);
        s.says("Zo\u{308}e\u{301} 🦙🎺🎉", "안녕하세요 👋🏽 let's try a very long message without much of a point, to see how it folds in a narrow column, and then one_enormous_word_without_any_spaces_at_all_so_it_has_to_be_cut_somewhere");
        s.says("\x1b[31mRed\x1b[2J\x07Herring", "\x1b[2J\x1b]52;c;aGk=\x07 did it work\nsecond line\n\n\nfifth");
        s.events.clear();
        s.knock("Someone with quite a long name too, 日本語 included");
        s.t = 6.0;
        s
    }

    /// A host waiting for company: the link's open, nobody's here.
    pub fn alone() -> Sim { let mut s = Sim::bare("Comrade Cabbage-Soup", true); for i in 0..2 { s.room.people.push(person(&name(i), false)) } s.room.link = Link::Open; s }

    pub fn with(stage: Stage) -> Sim { let mut s = Sim::bare("Comrade Doorknob", false); s.room.stage = stage; s }

    pub fn host(me: String, people: Vec<String>, stealth: bool) -> Sim {
        let mut s = Sim::bare(&me, true);
        s.room.stage = Stage::Connecting; s.room.link = Link::Opening;
        (s.room.stealth, s.room.hiding, s.room.padding) = (stealth, stealth, stealth);
        s.plan = vec![(0.8, Plan::Inside(false)), (2.4, Plan::Link(Link::Open))];
        for (i, p) in people.iter().enumerate() { s.room.people.push(person(p, false)); s.plan.push((6.0 + 7.0 * i as f64, Plan::Knock(p.clone()))) }
        s
    }

    pub fn guest() -> Sim {
        let mut s = Sim::bare("", false);
        s.room.people.clear();
        s.room.stage = Stage::Connecting;
        s.plan = vec![(1.0, Plan::Inside(true))];
        s
    }

    fn says(&mut self, who: &str, text: &str) { self.room.chat.push(Line { who: who.into(), me: who == self.room.me, text: text.into() }); if who != self.room.me { self.events.push(Event::Said) } }

    fn knock(&mut self, who: &str) {
        self.count += 1;
        let listed = self.room.people.iter().any(|p| p.name == who) || who == "Comrade Sausage";
        self.room.knocks.push(Knock { key: self.count, name: who.into(), codes: CODES.map(String::from), listed, taken: self.room.people.iter().any(|p| p.name == who && p.id.is_some()) });
        self.events.push(Event::SomeoneAtTheDoor);
    }

    pub fn act(&mut self, d: Do) {
        let t = self.t;
        let me = self.room.me.clone();
        match d {
            Do::PickName(n) => { self.room.stage = Stage::AtTheDoor { name: n, code: CODES[0].into() }; self.plan.push((t + 6.0, Plan::Inside(false))) }
            Do::Send { paths, to, note } => {
                let files: Vec<(String, u64)> = paths.iter().map(|p| (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), std::fs::metadata(p).map_or(0, |m| if m.is_dir() { 48_000_000 } else { m.len() }))).collect();
                let size = files.iter().map(|f| f.1).sum::<u64>();
                let label = match files.len() { 1 => files[0].0.clone(), n => format!("{} and {} more", files[0].0, n - 1) };
                self.load(&label, size as f64 / MB, &me, &to.iter().map(|n| (n.as_str(), 0.0)).collect::<Vec<_>>(), State::Offered);
                let padded = self.room.padding;
                if let Some(l) = self.room.loads.last_mut() { l.count = files.len(); l.files = files; l.note = note; l.padded = padded; self.plan.push((t + 1.6, Plan::Answers(l.id.clone()))) }
            }
            Do::Accept { id, folder, .. } => if let Some(l) = self.room.loads.iter_mut().find(|l| l.id == id) { l.state = State::Moving; l.place = folder.display().to_string() },
            Do::Refuse(id) => self.state(&id, State::Refused),
            Do::Pause(id, on) => self.state(&id, if on { State::Paused } else { State::Moving }),
            Do::Stop(id) => if self.room.loads.iter().any(|l| l.id == id && (crate::app::moving(l.state) || l.state == State::Offered)) { self.state(&id, State::Stopped) } else { self.room.loads.retain(|l| l.id != id) },
            Do::AskFor { from, note } => { self.count += 1; let id = format!("ask-{}", self.count); self.room.asks.push(Ask { id, who: from.clone(), note, mine: true, refused: false }); self.plan.push((t + 4.0, Plan::Offers(from, "here you go.zip", 120.0))) }
            Do::RefuseAsk(id) => self.room.asks.retain(|a| a.id != id),
            Do::Say(s) => self.says(&me, &s),
            Do::Limit(n) => self.room.limit = n,
            Do::Padding(on) => self.room.padding = on || self.room.stealth,
            Do::Hiding(on) => self.room.hiding = on,
            Do::Stealth(on) => { self.room.stealth = on; self.room.padding |= on }
            Do::OpenLink => { self.room.link = Link::Opening; self.plan.push((t + 1.5, Plan::Link(Link::Open))) }
            Do::ShutLink => self.room.link = Link::Shut,
            Do::LetIn(k, _) => if let Some(i) = self.room.knocks.iter().position(|n| n.key == k) {
                let n = self.room.knocks.remove(i);
                self.join(&n.name, 6.0 + (self.count * 5 % 17) as f64);
                self.events.push(Event::CameIn(n.name.clone()));
                self.plan.push((t + 3.0, Plan::Says(n.name.clone(), "hello, is this the hole")));
                self.plan.push((t + 7.0, Plan::Offers(n.name, "colonel_recipes.pdf", 12.0)));
            },
            Do::TurnAway(k) => self.room.knocks.retain(|n| n.key != k),
            Do::AddPerson(n) => self.room.people.push(person(&n, false)),
            Do::Rename(a, b) => {
                for p in &mut self.room.people { if p.name == a { p.name = b.clone() } }
                for l in &mut self.room.loads { if l.from == a { l.from = b.clone() } for t in &mut l.to { if t.name == a { t.name = b.clone() } } }
                for (n, _) in &mut self.base { if *n == a { *n = b.clone() } }
                if self.room.me == a { self.room.me = b }
            }
            Do::Remove(n) => { self.room.people.retain(|p| p.name != n); for l in &mut self.room.loads { l.to.retain(|t| t.name != n) } }
            Do::Checking(on) => self.room.checking = on,
            Do::WhenDone(on) => self.room.when_done = on,
            Do::NewLinkFor(n) => self.notice(&format!("{n} has a new link. The old one no longer works.")),
            Do::EndForEveryone => self.over("You ended the room."),
            Do::Leave => self.over("You left the room."),
        }
    }

    fn notice(&mut self, s: &str) { self.count += 1; self.room.notice = Some((self.count, s.into())) }
    fn state(&mut self, id: &str, s: State) { if let Some(l) = self.room.loads.iter_mut().find(|l| l.id == id) { l.state = s; for t in &mut l.to { if t.state != State::Done { t.state = s } } } }
    fn over(&mut self, why: &str) { self.room = Room { stage: Stage::Over(why.into()), ..Default::default() }; self.plan.clear() }

    pub fn step(&mut self, dt: f64) {
        self.t += dt;
        if !matches!(self.room.stage, Stage::Over(_)) { while let Some(i) = self.plan.iter().position(|p| p.0 <= self.t) { let (_, p) = self.plan.remove(i); self.play(p); if matches!(self.room.stage, Stage::Over(_)) { return } } }
        self.flow(dt);
    }

    fn play(&mut self, p: Plan) {
        match p {
            Plan::Link(l) => self.room.link = l,
            Plan::Knock(n) => if self.room.link == Link::Open && self.room.people.iter().any(|p| p.name == n && p.id.is_none()) { self.knock(&n) },
            Plan::Inside(true) => self.room.stage = Stage::PickName(vec![(name(0), true), (name(1), false), (name(2), false), (name(3), true)]),
            Plan::Inside(false) => {
                if let Stage::AtTheDoor { name: n, .. } = &self.room.stage {
                    let n = n.clone();
                    let busy = Sim::busy();
                    let host = busy.room.me.clone();
                    let mut chat = Vec::new(); std::mem::swap(&mut chat, &mut self.room.chat);
                    self.room.people = vec![Person { me: true, ..person(&n, true) }];
                    self.room.me = n;
                    self.join(&host, 18.0); self.join(&name(0), 9.0);
                    self.room.people[1].host = true;
                    self.plan.push((self.t + 2.0, Plan::Says(host.clone(), "you made it")));
                    self.plan.push((self.t + 4.0, Plan::Offers(host.clone(), "Holiday footage", 1210.0)));
                    self.plan.push((self.t + 400.0, Plan::Over("The host closed the room.")));
                }
                self.room.stage = Stage::Inside;
            }
            Plan::Says(who, s) => if self.here(&who) { self.says(&who, s) },
            Plan::Wants(who, s) => if self.here(&who) { self.count += 1; self.room.asks.push(Ask { id: format!("ask-{}", self.count), who, note: s.into(), mine: false, refused: false }) },
            Plan::Offers(who, what, size) => if self.here(&who) { let me = self.room.me.clone(); self.room.asks.retain(|a| a.who != who || !a.mine); self.load(what, size, &who, &[(&me, 0.0)], State::Offered); let id = self.room.loads.last().map(|l| l.id.clone()).unwrap_or_default(); self.events.push(Event::Offered(id)) },
            Plan::Answers(id) => if self.room.loads.iter().any(|l| l.id == id && l.state == State::Offered) { self.state(&id, State::Moving) },
            Plan::Over(why) => self.over(why),
        }
    }
    fn here(&self, who: &str) -> bool { self.room.people.iter().any(|p| p.name == who && p.id.is_some()) }

    fn flow(&mut self, dt: f64) {
        let speeds: Vec<(String, f64)> = self.room.people.iter().filter(|p| !p.me && p.id.is_some()).map(|p| (p.name.clone(), self.line(&p.name))).collect();
        let of = |n: &str| speeds.iter().find(|s| s.0 == n).map_or(0.0, |s| s.1);
        for p in &mut self.room.people { (p.up, p.down) = (0.0, 0.0) }
        let cap = self.room.limit.map_or(f64::INFINITY, |l| l as f64);
        // Everyone's line is shared by what they're getting at once.
        let busy: Vec<(String, usize)> = speeds.iter().map(|(n, _)| (n.clone(), self.room.loads.iter().filter(|l| !l.incoming && l.state == State::Moving && l.to.iter().any(|t| &t.name == n && t.state == State::Moving)).count().max(1))).collect();
        let share = |n: &str| busy.iter().find(|b| b.0 == n).map_or(1, |b| b.1) as f64;
        let mut arrived = Vec::new();
        for l in &mut self.room.loads {
            l.speed = 0.0;
            if l.state != State::Moving { for t in &mut l.to { t.speed = 0.0 } continue }
            let from = l.from.clone();
            for t in &mut l.to {
                t.speed = 0.0;
                if t.state != State::Moving { continue }
                t.speed = if l.incoming { of(&from) * 0.68 } else { (of(&t.name) / share(&t.name)).min(cap) };
                t.done = (t.done + (t.speed * dt) as u64).min(l.size);
                if t.done >= l.size { t.state = State::Done; t.speed = 0.0 }
                l.speed += t.speed;
                let who = if l.incoming { &from } else { &t.name };
                if let Some(p) = self.room.people.iter_mut().find(|p| &p.name == who) { if l.incoming { p.down += t.speed } else { p.up += t.speed } if p.route == Route::None { p.route = Route::Direct } }
            }
            l.done = if l.to.is_empty() { 0 } else { l.to.iter().map(|t| t.done).sum::<u64>() / l.to.len() as u64 };
            let slowest = l.to.iter().filter(|t| t.speed > 0.0).map(|t| (l.size - t.done) as f64 / t.speed).fold(0.0, f64::max);
            l.left = (slowest > 0.0).then_some(slowest);
            if l.to.iter().all(|t| t.state == State::Done) { l.state = State::Done; l.done = l.size; if l.incoming { arrived.push(l.id.clone()) } }
        }
        for p in &mut self.room.people { if p.up + p.down == 0.0 && p.route != Route::None && dt > 0.0 { p.route = Route::None } }
        self.room.up = self.room.people.iter().map(|p| p.up).sum();
        self.room.down = self.room.people.iter().map(|p| p.down).sum();
        self.events.extend(arrived.into_iter().map(Event::Arrived));
    }

    /// Runs on a thread of its own from here on, like the real thing.
    pub fn run(mut self) -> Handle {
        let (act, acts): (_, Receiver<Do>) = channel();
        let (say, events) = channel();
        let room = Arc::new(Mutex::new(self.room.clone()));
        let out = room.clone();
        std::thread::spawn(move || {
            let mut last = Instant::now();
            loop {
                loop { match acts.try_recv() { Ok(d) => self.act(d), Err(TryRecvError::Empty) => break, Err(_) => return } }
                self.step(last.elapsed().as_secs_f64().min(0.5)); last = Instant::now();
                for e in self.events.drain(..) { if say.send(e).is_err() { return } }
                if let Ok(mut r) = out.lock() { *r = self.room.clone() }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        Handle { room, act, events }
    }

    /// A moment of it, for a picture.
    pub fn still(mut self) -> Room { self.flow(0.0); self.room }
}

pub fn link(name: &str) -> String { format!("https://example-made-up-words.trycloudflare.com/#k=bm90LWEtcmVhbC1rZXktanVzdC1mb3ItbG9va3M&t={}", name.bytes().map(|b| format!("{b:02x}")).collect::<String>().chars().cycle().take(22).collect::<String>()) }
