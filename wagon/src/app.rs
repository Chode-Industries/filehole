//! What the screen is showing and what each key does. No drawing and no terminal here, so the tests can press every key.
use crate::demo::{self, Sim};
use crate::field::Field;
use crate::keys::{Input, Key};
use crate::picker::{existing, Item, Picker, Says};
use crate::text::{clip, tidy, width};
use crate::theme::{Pal, Theme};
use hole_core::api::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look { Quiet, Wagon }

/// What a confirmed question does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act { End, Leave, Shut, Stop(LoadId), Remove(String), Stealth }

/// A question that's asked once, saying exactly what will happen.
pub struct Sure { pub title: String, pub lines: Vec<String>, pub yes: String, pub act: Act }

pub enum Screen {
    Start { at: usize }, Names { at: usize, edit: Option<Field> }, Opening, Room,
    Files { p: Picker, to: Option<String> }, Folder { p: Picker }, Send(SendTo), Take { id: LoadId },
    Invite { at: usize }, Add { f: Field }, Chat, People { at: usize, edit: Option<Field> }, Detail { id: LoadId, top: usize },
    Options { at: usize, edit: Option<Field> }, Ask { at: usize, f: Field }, /// which of four codes someone at the door reads out
    Door { key: u64 }, Sure(Sure), Keys { top: usize }, Over { why: String },
}

pub struct SendTo { pub items: Vec<Item>, pub to: Vec<(String, bool)>, pub at: usize, pub note: Field }

/// What wants an answer, shown one at a time in the strip at the top.
#[derive(Clone, PartialEq, Debug)]
pub enum Need { Knock(u64), Offer(LoadId), Ask(String) }

pub enum Effect { Bell, Copy(String), ClearClipboard }

/// A row in the list of files: something asked for, or something moving.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Row { Ask(usize), Load(usize) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Opt { Limit, WhenDone, Padding, Check, Stealth, Look, Theme, Bell }

#[derive(Clone, Copy, Default)]
pub struct Shown { pub done: f32, pub speed: f64, pub left: Option<f64> }

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Llama { #[default] Gone, Coming, Waiting, GoingIn, GoingAway }

/// Everything that changes with time rather than with a key.
#[derive(Default)]
pub struct Motion { pub hist: Vec<f32>, pub by: HashMap<String, Vec<f32>>, pub flow: HashMap<String, f32>, pub shown: HashMap<LoadId, Shown>, pub llama: Llama, pub llama_x: f32, sample: f32, numbers: f32, gliding: bool }

pub const HISTORY: usize = 160;

pub struct App {
    pub now: f32, pub look: Look, pub pictures: bool, pub themes: Vec<Theme>, pub theme: usize, pub demo: bool, pub bell: bool,
    pub through: Option<Through>, /// For those who hide: somewhere to meet that isn't this computer.
    pub away: Option<Through>, /// Others are found through Tor.
    pub tor: bool, pub folder: PathBuf, /// Unfinished files go into the folder too, readable, instead of being encrypted until they're whole.
    pub straight: bool,
    pub room: Room, pub live: Option<Handle>, starting: Option<Receiver<Result<Handle, String>>>, pub screens: Vec<Screen>,
    links: Option<(String, Option<String>, f32)>, pub sel: Option<String>, pub chat: Field, pub typing: bool, pub up: usize, pub need: Option<(Need, f32)>,
    pub link: Field, pub hiding: bool, pub stealth: bool, pub check: bool, pub names: Vec<String>, pub own: Field, pub pick: usize,
    /// `page` and `wide` are filled in by whoever draws: how many rows fit, and whether chat has a column of its own.
    pub toast: Option<(f32, String)>, noticed: u64, pub hidden: bool, esc: f32, pub motion: Motion, pub effects: Vec<Effect>,
    pub page: Cell<usize>, pub wide: Cell<bool>, pub quit: bool, pub closing: Option<f32>, print: u64,
    pub scene: RefCell<Option<crate::scene::Still>>,
}

fn host_here(r: &Room) -> bool { r.host || r.people.iter().any(|p| p.host && p.id.is_some()) }
pub fn moving(s: State) -> bool { matches!(s, State::Asked | State::Checking | State::Moving | State::Paused | State::Waiting | State::Saving) }
/// Offered to us, or cut short and still to be had.
pub fn can_take(l: &Load) -> bool { l.incoming && matches!(l.state, State::Offered | State::Stopped | State::Failed) }
fn same(a: &str, b: &str) -> bool { tidy(a).to_lowercase() == tidy(b).to_lowercase() }
pub fn many(n: usize, one: &str, more: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {more}") } }

/// The address inside whatever was pasted: people paste the whole message.
pub fn find_link(s: &str) -> Option<String> {
    s.split(|c: char| c.is_whitespace() || "<>\"'“”".contains(c)).find(|w| (w.starts_with("https://") || w.starts_with("http://") || w.starts_with("filehole:")) && w.contains("#k=")).map(|w| w.trim_end_matches(['.', ',', ')', '!']).to_string())
}

impl App {
    pub fn new(themes: Vec<Theme>, theme: usize, look: Look) -> App {
        App {
            now: 0.0, look, pictures: true, themes, theme, demo: false, bell: true, through: None, away: None, tor: false, folder: PathBuf::from("."), straight: false,
            room: Room::default(), live: None, starting: None, screens: vec![Screen::Start { at: 0 }], links: None, sel: None, chat: Field::new("", 2000, true), typing: false, up: 0, need: None,
            link: Field::new("", 600, false), hiding: false, stealth: false, check: true, names: Vec::new(), own: Field::new("", 40, false), pick: 0,
            toast: None, noticed: 0, hidden: false, esc: -9.0, motion: Motion::default(), effects: Vec::new(), page: Cell::new(10), wide: Cell::new(false), quit: false, closing: None, print: 0, scene: Default::default(),
        }
    }

    pub fn pal(&self, look: Look) -> &Pal { let t = &self.themes[self.theme]; if look == Look::Wagon { &t.wagon } else { &t.quiet } }
    pub fn top(&self) -> &Screen { self.screens.last().unwrap_or(&Screen::Opening) }
    pub fn inside(&self) -> bool { self.live.is_some() && matches!(self.room.stage, Stage::Inside) }
    pub fn others(&self) -> impl Iterator<Item = &Person> { self.room.people.iter().filter(|p| !p.me) }
    pub fn is_stealth(&self) -> bool { self.stealth || self.room.stealth }
    pub fn say(&mut self, s: impl Into<String>) { self.toast = Some((self.now + 5.0, s.into())) }
    fn send(&self, d: Do) { if let Some(h) = &self.live { let _ = h.act.send(d); } }
    fn pop(&mut self) { if self.screens.len() > 1 { self.screens.pop(); } }
    fn home(&mut self) { self.screens.truncate(1) }
    fn random(&self, taken: &[String]) -> String { hole_core::random_name(taken) }

    /// The list of files: what needs an answer first, then what's moving, then what's finished.
    pub fn rows(&self) -> Vec<Row> {
        let r = &self.room;
        let mut v: Vec<Row> = (0..r.asks.len()).filter(|&i| !r.asks[i].mine).map(Row::Ask).collect();
        let class = |l: &Load| if l.incoming && l.state == State::Offered { 0 } else if moving(l.state) || l.state == State::Offered { 1 } else { 2 };
        for c in 0..3 { if c == 1 { v.extend((0..r.asks.len()).filter(|&i| r.asks[i].mine).map(Row::Ask)) } v.extend((0..r.loads.len()).filter(|&i| class(&r.loads[i]) == c).map(Row::Load)) }
        v
    }
    fn row_id(&self, r: Row) -> &str { match r { Row::Ask(i) => &self.room.asks[i].id, Row::Load(i) => &self.room.loads[i].id } }
    pub fn row_at(&self, rows: &[Row]) -> usize { self.sel.as_ref().and_then(|s| rows.iter().position(|r| self.row_id(*r) == s)).unwrap_or(0) }
    fn selected(&self) -> Option<Row> { let v = self.rows(); v.get(self.row_at(&v)).copied() }
    pub fn load(&self, id: &str) -> Option<&Load> { self.room.loads.iter().find(|l| l.id == id) }
    pub fn shown(&self, l: &Load) -> Shown { self.motion.shown.get(&l.id).copied().unwrap_or(Shown { done: part(l), speed: l.speed, left: l.left }) }

    /// How far along each person is with what's being sent to them now. None: nothing is.
    pub fn has(&self, name: &str) -> Option<f32> {
        let mine: Vec<(&Load, &LoadTo)> = self.room.loads.iter().filter(|l| !l.incoming).filter_map(|l| Some((l, l.to.iter().find(|t| t.name == name)?))).collect();
        let live: Vec<_> = mine.iter().filter(|(_, t)| moving(t.state)).collect();
        let (done, all) = live.iter().fold((0u64, 0u64), |a, (l, t)| (a.0 + t.done.min(l.size), a.1 + l.size));
        if all > 0 { Some(done as f32 / all as f32) } else if live.is_empty() && mine.iter().any(|(_, t)| t.state == State::Done) { Some(1.0) } else { None }
    }

    pub fn options(&self) -> Vec<Opt> {
        let mut v = vec![Opt::WhenDone, Opt::Limit, Opt::Padding];
        if self.room.host { v.push(Opt::Check) }
        v.extend([Opt::Stealth, Opt::Look, Opt::Theme, Opt::Bell]);
        v
    }

    /// The names on the invite screen, and one empty one for the general link.
    pub fn invited(&self) -> Vec<String> { self.others().map(|p| p.name.clone()).chain([String::new()]).collect() }
    /// The link on screen, if it's this person's.
    pub fn link_for(&self, name: &str) -> Option<&str> { self.links.as_ref().filter(|l| l.0 == name && self.room.link == Link::Open).and_then(|l| l.1.as_deref()) }

    /// Asking for a link takes the core a moment, so it's done when the choice changes and every other second, not for every frame.
    fn fetch_link(&mut self) -> bool {
        let Screen::Invite { at } = self.top() else { let had = self.links.is_some(); self.links = None; return had };
        let Some(who) = self.invited().get(*at).cloned() else { return false };
        if self.links.as_ref().is_some_and(|l| l.0 == who && l.2 > self.now) { return false }
        let link = if self.room.link != Link::Open { None } else if self.demo { Some(demo::link(&who)) } else { self.live.as_ref().and_then(|h| hole_core::personal_link(h, &who)).and_then(|s| find_link(&s)) };
        let new = Some((who, link, self.now + if self.room.link == Link::Open { 2.0 } else { 0.3 }));
        let changed = self.links.as_ref().map(|l| (&l.0, &l.1)) != new.as_ref().map(|l| (&l.0, &l.1));
        self.links = new;
        changed
    }

    // Time

    /// Takes what's new and moves everything along. True if there's something to draw.
    pub fn tick(&mut self, now: f32) -> bool {
        let dt = (now - self.now).clamp(0.0, 0.5);
        self.now = now;
        let mut fresh = false;
        if let Some(rx) = &self.starting {
            match rx.try_recv() {
                Ok(Ok(h)) => { self.starting = None; self.begin(h); fresh = true }
                Ok(Err(e)) => { self.starting = None; self.screens = vec![Screen::Start { at: 0 }]; self.toast = Some((now + 30.0, e)); fresh = true }
                Err(TryRecvError::Disconnected) => { self.starting = None; self.screens = vec![Screen::Start { at: 0 }]; self.toast = Some((now + 30.0, "The room couldn’t be opened.".into())); fresh = true }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut events = Vec::new();
        if let Some(h) = &self.live {
            while let Ok(e) = h.events.try_recv() { events.push(e) }
            // Only copied when it differs, so a quiet room costs next to nothing.
            if let Ok(r) = h.room.lock() { let p = print(&r); if p != self.print { self.print = p; self.room = r.clone(); fresh = true } }
        }
        for e in events { self.event(e) }
        if fresh { self.follow() }
        match self.screens.last_mut() { Some(Screen::Files { p, .. } | Screen::Folder { p }) => fresh |= p.tick(), _ => {} }
        if self.toast.as_ref().is_some_and(|t| t.0 < now) { self.toast = None; fresh = true }
        fresh |= self.fetch_link();
        self.animate(dt) | fresh
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::SomeoneAtTheDoor => if self.bell && !self.is_stealth() { self.effects.push(Effect::Bell) },
            Event::Arrived(id) => { let r = self.live.as_ref().and_then(|h| h.room.lock().ok()?.loads.iter().find(|l| l.id == id).map(|l| l.name.clone())); if let Some(n) = r { self.say(format!("{} is here, every piece checked.", clip(&n, 60))) } }
            Event::Trouble(s) => self.say(s),
            Event::CameIn(n) => self.say(format!("{n} is in.")),
            Event::Left(n) => self.say(format!("{n} left.")),
            Event::Fell(n) => self.say(format!("{n} fell out of window.")),
            Event::AllDone => { self.closing = Some(self.now + 3.0); if self.live.is_none() { self.quit = true } }
            Event::Offered(_) | Event::Said => {}
        }
    }

    /// Brings the screens in line with a room that changed under them.
    fn follow(&mut self) {
        if let Stage::Over(why) = &self.room.stage {
            let why = why.clone();
            self.forget();
            self.screens = vec![Screen::Over { why }];
            return;
        }
        if let Some((id, s)) = self.room.notice.clone() { if id != self.noticed { self.noticed = id; self.say(s) } }
        if !self.inside() { if self.live.is_some() && matches!(self.screens.last(), Some(Screen::Invite { .. } | Screen::Files { .. })) { self.home() } return }
        let ids: Vec<&String> = self.room.loads.iter().map(|l| &l.id).collect();
        self.motion.shown.retain(|k, _| ids.contains(&k));
        // Whatever a screen is about may be gone.
        let gone = match self.top() { Screen::Take { id } => self.load(id).is_none_or(|l| !can_take(l)), Screen::Detail { id, .. } => self.load(id).is_none(), Screen::Door { key } => !self.room.knocks.iter().any(|k| k.key == *key), Screen::Sure(s) => matches!(&s.act, Act::Stop(id) if self.load(id).is_none_or(|l| !moving(l.state) && l.state != State::Offered)), _ => false };
        if gone { self.pop() }
        let n = self.others().count();
        match self.screens.last_mut() { Some(Screen::People { at, .. }) => *at = (*at).min(n), Some(Screen::Invite { at }) => *at = (*at).min(n), Some(Screen::Ask { at, .. }) => *at = (*at).min(n.saturating_sub(1)), _ => {} }
        let r = &self.room;
        if let Some(Screen::Send(s)) = self.screens.last_mut() {
            s.to.retain(|(n, _)| r.people.iter().any(|p| &p.name == n && p.id.is_some()));
            for p in r.people.iter().filter(|p| !p.me && p.id.is_some()) { if !s.to.iter().any(|(n, _)| n == &p.name) { s.to.push((p.name.clone(), false)) } }
            s.at = s.at.min(s.to.len());
        }
        self.next_need();
    }

    /// One question at a time, and the one on screen stays there until it's answered, so a key never lands on a newer one.
    fn next_need(&mut self) {
        let r = &self.room;
        let still = |n: &Need| match n { Need::Knock(k) => r.knocks.iter().any(|x| x.key == *k), Need::Offer(id) => r.loads.iter().any(|l| &l.id == id && l.incoming && l.state == State::Offered), Need::Ask(id) => r.asks.iter().any(|a| &a.id == id && !a.mine && !a.refused) };
        if self.need.as_ref().is_some_and(|(n, _)| still(n)) { return }
        self.need = self.needs().into_iter().next().map(|n| (n, self.now));
    }

    pub fn needs(&self) -> Vec<Need> {
        let r = &self.room;
        r.knocks.iter().map(|k| Need::Knock(k.key)).chain(r.loads.iter().filter(|l| l.incoming && l.state == State::Offered).map(|l| Need::Offer(l.id.clone()))).chain(r.asks.iter().filter(|a| !a.mine && !a.refused).map(|a| Need::Ask(a.id.clone()))).collect()
    }

    fn animate(&mut self, dt: f32) -> bool {
        let m = &mut self.motion;
        let r = &self.room;
        let mut on = false;
        m.numbers -= dt; m.sample -= dt;
        let numbers = m.numbers <= 0.0;
        if numbers { m.numbers = 0.25 }
        m.gliding = false;
        for l in &r.loads {
            let real = part(l);
            let s = m.shown.entry(l.id.clone()).or_insert(Shown { done: real, speed: l.speed, left: l.left });
            let gap = real - s.done;
            if gap.abs() > 0.0005 { s.done += gap * (dt * 6.0).min(1.0); m.gliding = true } else { s.done = real }
            // Digits that change thirty times a second can't be read.
            if numbers || l.state != State::Moving { s.speed = if s.speed == 0.0 || l.speed == 0.0 { l.speed } else { s.speed * 0.6 + l.speed * 0.4 }; s.left = l.left }
            on |= m.gliding || l.speed > 0.0;
        }
        for p in r.people.iter().filter(|p| !p.me) {
            let v = (p.up + p.down) as f32 / 1e6;
            if v > 0.0 { let f = m.flow.entry(p.name.clone()).or_default(); *f = (*f + dt * (1.0 + v / 4.0).ln() * 1.1) % 1000.0; on = true }
        }
        if m.sample <= 0.0 && self.live.is_some() {
            m.sample = 0.5;
            let keep = |v: &mut Vec<f32>, n: f32| { if v.is_empty() { v.resize(HISTORY, 0.0) } v.remove(0); v.push(n) };
            keep(&mut m.hist, ((r.up + r.down) / 1e6) as f32);
            m.by.retain(|k, _| r.people.iter().any(|p| &p.name == k));
            for p in r.people.iter().filter(|p| !p.me) { keep(m.by.entry(p.name.clone()).or_default(), ((p.up + p.down) / 1e6) as f32) }
            on |= m.hist.iter().any(|v| *v > 0.0);
        }
        // The llama walks at one pace, whatever happens.
        let knocking = !r.knocks.is_empty() || matches!(r.stage, Stage::AtTheDoor { .. });
        if knocking && matches!(m.llama, Llama::Gone | Llama::GoingAway | Llama::GoingIn) { if m.llama == Llama::Gone || m.llama == Llama::GoingIn { m.llama_x = -12.0 } m.llama = Llama::Coming }
        if !knocking && matches!(m.llama, Llama::Coming | Llama::Waiting) { m.llama = Llama::GoingIn }
        match m.llama {
            Llama::Coming => { m.llama_x += dt * 26.0; if m.llama_x >= crate::scene::DOOR { m.llama_x = crate::scene::DOOR; m.llama = Llama::Waiting } on = true }
            Llama::GoingIn => { m.llama_x += dt * 34.0; if m.llama_x > 340.0 { m.llama = Llama::Gone } on = true }
            Llama::GoingAway => { m.llama_x -= dt * 34.0; if m.llama_x < -12.0 { m.llama = Llama::Gone } on = true }
            _ => {}
        }
        on
    }

    // Beginning and ending

    fn begin(&mut self, h: Handle) {
        self.live = Some(h);
        self.room = Room::default();
        (self.print, self.noticed) = (0, 0);
        self.screens = vec![Screen::Room];
        self.own = Field::new(&self.random(&[]), 40, false);
        self.pick = 0;
        self.toast = None;
    }

    /// Everything that says who was here goes, from memory too.
    fn forget(&mut self) {
        self.live = None;
        self.room = Room::default();
        self.motion = Motion::default();
        for n in &mut self.names { hole_core::wipe_str(n) }
        self.names.clear();
        self.chat.clear(); self.link.clear(); self.own.clear();
        (self.chat, self.link, self.own) = (Field::new("", 2000, true), Field::new("", 600, false), Field::new("", 40, false));
        self.links = None;
        self.effects.push(Effect::ClearClipboard);
        (self.sel, self.need, self.toast, self.typing, self.hidden, self.stealth, self.hiding, self.up) = (None, None, None, false, false, false, false, 0);
    }

    pub fn attach(&mut self, h: Handle) { self.begin(h) }

    fn start(&mut self, how: Start, after: Vec<Do>) {
        let (tx, rx) = channel();
        self.starting = Some(rx);
        self.screens = vec![Screen::Opening];
        if self.demo {
            let sim = match how { Start::Host { me, people, stealth, .. } => Sim::host(me, people, stealth), Start::Join { .. } => Sim::guest() };
            let h = sim.run();
            for d in after { let _ = h.act.send(d); }
            let _ = tx.send(Ok(h));
            return;
        }
        // The helper, if that's how, takes a moment to start; the screen stays alive meanwhile.
        std::thread::spawn(move || {
            let r = hole_core::start(how);
            if let Ok(h) = &r { for d in after { let _ = h.act.send(d); } }
            if let Err(gone) = tx.send(r) { if let Ok(h) = gone.0 { let _ = h.act.send(Do::Leave); } }
        });
    }

    pub fn join(&mut self) {
        let Some(link) = find_link(&self.link.text()) else {
            let s = if self.link.empty() { "Paste the link you were given first." } else { "That isn’t a room link. It starts with https:// and has #k= in it." };
            self.say(s); return
        };
        let after = if self.stealth { vec![Do::Stealth(true), Do::Padding(true)] } else { Vec::new() };
        self.link.clear();
        self.start(Start::Join { link, hiding: self.hiding || self.stealth, tor: self.tor }, after);
    }

    fn open(&mut self) {
        let Some(through) = self.through.clone().or_else(|| self.demo.then(|| Through::Relay(String::new()))) else { return };
        let through = match through { Through::Here if self.hiding || self.stealth => self.away.clone().unwrap_or(Through::Here), t => t };
        let mut names = std::mem::take(&mut self.names);
        let me = if names.is_empty() { self.random(&[]) } else { names.remove(0) };
        // The link starts shut; inviting people is the next thing anyone does.
        let mut after = vec![Do::OpenLink];
        if !self.check { after.insert(0, Do::Checking(false)) }
        self.start(Start::Host { me, people: names, hiding: self.hiding || self.stealth, stealth: self.stealth, through, tor: self.tor }, after);
    }

    /// The window is closing or a signal came. Tells everyone, then the main loop gives the core a moment.
    pub fn close(&mut self) {
        if self.closing.is_some() { return }
        self.closing = Some(self.now + 3.0);
        self.send(if self.room.host { Do::EndForEveryone } else { Do::Leave });
        // A room that's only just starting is told to leave by the thread that starts it.
        self.starting = None;
        if self.live.is_none() { self.quit = true }
    }

    // Words for the questions

    /// What would be cut off, one line each.
    pub fn unfinished(&self, only: Option<&str>) -> Vec<String> {
        let mut v = Vec::new();
        for p in self.others() {
            if only.is_some_and(|o| o != p.name) { continue }
            let n: usize = self.room.loads.iter().filter(|l| !l.incoming && l.to.iter().any(|t| t.name == p.name && moving(t.state))).map(|l| l.count.max(1)).sum();
            if n > 0 { v.push(format!("{} still on {} way to {}.", many(n, "file is", "files are"), if n == 1 { "its" } else { "their" }, clip(&p.name, 40))) }
            let n: usize = self.room.loads.iter().filter(|l| l.incoming && l.from == p.name && moving(l.state)).map(|l| l.count.max(1)).sum();
            if n > 0 { v.push(format!("{} still coming in from {}.", many(n, "file is", "files are"), clip(&p.name, 40))) }
        }
        if v.len() > 4 { let more = v.len() - 3; v.truncate(3); v.push(format!("And the same for {}.", many(more, "more person", "more people"))) }
        v
    }

    fn cut_off(&self, only: Option<&str>, lines: &mut Vec<String>) { let v = self.unfinished(only); if !v.is_empty() { lines.push(v.join("\n")) } }

    pub fn ask(&mut self, act: Act) {
        let mut lines = Vec::new();
        let (title, yes) = match &act {
            Act::End => { self.cut_off(None, &mut lines); lines.push("This disconnects everybody and wipes the room. Files that already arrived stay where they are.".into()); ("End the room for everyone?".to_string(), "end the room") }
            Act::Leave => { self.cut_off(None, &mut lines); lines.push("The others carry on. To come back you’d need a new link.".into()); ("Leave the room?".into(), "leave the room") }
            Act::Shut => {
                if self.others().any(|p| p.hides) { lines.push("Someone here hides their address, so the link itself has to stay open for them. Nobody new can come in."
                    .into()) } else { lines.push("Nobody new can come in, and the address stops working. The room carries on.".into()) }
                let out: Vec<&str> = self.others().filter(|p| p.id.is_none()).map(|p| p.name.as_str()).collect();
                if !out.is_empty() { lines.push(format!("Not here yet: {}.", clip(&out.join(", "), 200))) }
                ("Shut the link?".into(), "shut the link")
            }
            Act::Stop(id) => { let Some(l) = self.load(id) else { return }; lines.push(if l.incoming { "What already came in is thrown away.".into() } else if l.to.len() > 1 { "It stops for everyone who doesn’t have it yet. Those who have it keep it.".to_string() } else { "They won’t get the rest.".into() }); (format!("Stop {}?", clip(&l.name, 60)), "stop it") }
            Act::Remove(n) => { self.cut_off(Some(n), &mut lines); lines.push("They’re disconnected and their link stops working. Files they already have stay with them.".into()); (format!("Remove {}?", clip(n, 40)), "remove them") }
            Act::Stealth => { lines.extend(["From now on the window is called “Untitled”, nothing makes a sound, sizes are padded, and pressing Esc twice blanks the screen.".into(), "It can’t hide an address the others already have. For that, turn stealth on before the room opens.".into()]); ("Turn stealth on?".into(), "turn it on") }
        };
        self.screens.push(Screen::Sure(Sure { title, lines, yes: yes.into(), act }));
    }

    fn sure(&mut self, act: Act) {
        match act {
            Act::End => self.send(Do::EndForEveryone),
            Act::Leave => self.send(Do::Leave),
            Act::Shut => self.send(Do::ShutLink),
            Act::Stop(id) => self.send(Do::Stop(id)),
            Act::Remove(n) => self.send(Do::Remove(n)),
            Act::Stealth => { self.stealth = true; self.send(Do::Stealth(true)); self.send(Do::Padding(true)) }
        }
    }

    // Keys

    pub fn input(&mut self, i: Input) {
        match i {
            Input::Close => self.close(),
            Input::Resize => {}
            Input::Paste(s) => if !self.hidden { self.paste(&s) },
            Input::Key(k) => self.key(k),
        }
    }

    fn paste(&mut self, s: &str) {
        let inside = self.inside();
        let stealth = self.is_stealth();
        match self.screens.last_mut() {
            Some(Screen::Start { at }) => { *at = 1; self.link.clear(); self.link.insert(&find_link(s).unwrap_or(tidy(s))) }
            Some(Screen::Names { edit: Some(f), .. }) if !stealth => f.insert(s),
            Some(Screen::Files { p, .. } | Screen::Folder { p }) => { p.paste(s); }
            Some(Screen::Send(t)) => { t.at = t.to.len(); t.note.insert(s) }
            Some(Screen::Add { f } | Screen::Ask { f, .. } | Screen::People { edit: Some(f), .. } | Screen::Options { edit: Some(f), .. }) => f.insert(s),
            Some(Screen::Chat) => self.chat.insert(s.trim_end()),
            Some(Screen::Room) if inside && self.typing => self.chat.insert(s.trim_end()),
            // Dropping files on the window pastes their paths.
            Some(Screen::Room) if inside => { let items = existing(s); if items.is_empty() { self.say("Nothing was pasted. Press c to chat, or drop files here to send them.") } else { self.choose_who(items, None) } }
            Some(Screen::Room) if matches!(self.room.stage, Stage::PickName(_)) && !stealth => { self.pick = usize::MAX; self.own.clear(); self.own.insert(s) }
            _ => {}
        }
    }

    /// True while letters go into a text field instead of doing things.
    pub fn writing(&self) -> bool {
        match self.top() {
            Screen::Start { at } => *at == 1,
            Screen::Names { edit, .. } | Screen::People { edit, .. } | Screen::Options { edit, .. } => edit.is_some(),
            Screen::Files { .. } | Screen::Folder { .. } | Screen::Add { .. } | Screen::Ask { .. } | Screen::Chat => true,
            Screen::Send(s) => s.at == s.to.len(),
            Screen::Room => match &self.room.stage { Stage::Inside => self.typing, Stage::PickName(n) => !self.is_stealth() && self.pick >= n.len(), _ => false },
            _ => false,
        }
    }

    pub fn key(&mut self, k: Key) {
        // Hide now: everything goes blank until the same keys again.
        if self.is_stealth() || self.hidden {
            let twice = k == Key::Esc && self.now - self.esc < 0.5;
            if k == Key::Esc { self.esc = if twice { -9.0 } else { self.now } }
            if twice || k == Key::Ctrl('.') { self.hidden = !self.hidden; return }
            if self.hidden { return }
        }
        if k == Key::Ctrl('c') { return self.ctrl_c() }
        if !self.writing() {
            match k {
                Key::Char('g') => return self.flip_look(),
                Key::Char('p') if !self.is_stealth() || self.themes.len() > 1 => return self.next_theme(1),
                Key::Char('?') | Key::F(1) => { if let Screen::Keys { .. } = self.top() { self.pop() } else { self.screens.push(Screen::Keys { top: 0 }) } return }
                _ => {}
            }
        } else if k == Key::F(1) { self.screens.push(Screen::Keys { top: 0 }); return }
        let Some(mut s) = self.screens.pop() else { return };
        let depth = self.screens.len();
        let stay = self.on_screen(&mut s, k);
        // A screen that opened another one stays underneath it.
        if stay { self.screens.insert(depth.min(self.screens.len()), s) }
        if self.screens.is_empty() { self.screens.push(if self.live.is_some() { Screen::Room } else { Screen::Start { at: 0 } }) }
    }

    fn ctrl_c(&mut self) {
        match self.top() {
            Screen::Sure(Sure { act: Act::End | Act::Leave, .. }) => self.close(),
            _ if self.inside() => self.ask(if self.room.host { Act::End } else { Act::Leave }),
            _ => self.close(),
        }
    }

    fn flip_look(&mut self) {
        if !self.pictures { return self.say("Wagon needs a terminal with 256 colours or more.") }
        self.look = if self.look == Look::Quiet { Look::Wagon } else { Look::Quiet };
    }

    fn next_theme(&mut self, by: usize) { self.theme = (self.theme + by) % self.themes.len(); self.toast = Some((self.now + 1.6, format!("Theme: {}", self.themes[self.theme].name))) }

    /// Does what a key means on one screen. False: the screen is done.
    fn on_screen(&mut self, s: &mut Screen, k: Key) -> bool {
        match s {
            Screen::Start { at } => self.on_start(at, k),
            Screen::Names { at, edit } => return self.on_names(at, edit, k),
            Screen::Opening => if matches!(k, Key::Esc | Key::Char('q')) { self.starting = None; return false },
            Screen::Room => match self.room.stage.clone() { Stage::Inside => self.on_room(k), Stage::PickName(names) => self.on_pick(&names, k), _ => if matches!(k, Key::Char('q') | Key::Esc) { self.ask_leaving_early() } },
            Screen::Files { p, to } => match p.key(k, self.page.get()) { Says::Back => return false, Says::These(items) => { let to = to.take(); self.choose_who(items, to); return false } Says::Nothing => {} },
            Screen::Folder { p } => match p.key(k, self.page.get()) { Says::Back => return false, Says::These(v) => { if let Some(i) = v.into_iter().next() { self.folder = i.path } return false } Says::Nothing => {} },
            Screen::Send(t) => return self.on_send(t, k),
            Screen::Take { id } => match k {
                Key::Enter | Key::Char('y') => { self.send(Do::Accept { id: id.clone(), folder: self.folder.clone(), straight: self.straight }); self.sel = Some(id.clone()); return false }
                Key::Char('f') => self.screens.push(Screen::Folder { p: Picker::new(self.folder.clone(), true) }),
                Key::Char('s') => self.straight = !self.straight,
                Key::Char('n') => { self.send(Do::Refuse(id.clone())); return false }
                Key::Esc | Key::Char('q') => return false,
                _ => {}
            },
            Screen::Invite { at } => return self.on_invite(at, k),
            Screen::Add { f } => match k {
                Key::Esc => return false,
                Key::Tab => *f = Field::new(&self.random(&self.taken().into_iter().chain([f.text()]).collect::<Vec<_>>()), 40, false),
                Key::Enter => { let n = tidy(&f.text()); if let Some(e) = self.bad_name(&n, None) { self.say(e) } else { self.send(Do::AddPerson(n)); return false } }
                k => if !self.is_stealth() { f.key(k); },
            },
            Screen::Chat => match k { Key::Esc => { self.up = 0; return false } k => self.on_chat(k) },
            Screen::People { at, edit } => return self.on_people(at, edit, k),
            Screen::Detail { id, top } => match k {
                Key::Esc | Key::Enter | Key::Char('q') => return false,
                Key::Up | Key::Char('k') => *top = top.saturating_sub(1),
                Key::Down | Key::Char('j') => *top += 1,
                Key::PageUp => *top = top.saturating_sub(self.page.get()), Key::PageDown => *top += self.page.get(), Key::Home => *top = 0, Key::End => *top = usize::MAX / 2,
                Key::Char(' ') => self.pause(id), Key::Char('d') | Key::Delete => self.stop(id), Key::Char('r') => self.again(id),
                _ => {}
            },
            Screen::Options { at, edit } => return self.on_options(at, edit, k),
            Screen::Ask { at, f } => match k {
                Key::Esc => return false,
                Key::Up => *at = at.saturating_sub(1),
                Key::Down => *at = (*at + 1).min(self.others().filter(|p| p.id.is_some()).count().saturating_sub(1)),
                Key::Enter => { let who = self.others().filter(|p| p.id.is_some()).nth(*at).map(|p| p.name.clone()); let note = tidy(&f.text()); match who { Some(from) if !note.is_empty() => { self.send(Do::AskFor { from, note }); return false } Some(_) => self.say("Say what you’d like first."), None => return false } }
                k => { f.key(k); }
            },
            Screen::Door { key } => match k {
                Key::Char(c @ '1'..='4') => {
                    let code = self.room.knocks.iter().find(|n| n.key == *key).map(|n| n.codes[c as usize - '1' as usize].clone());
                    self.room.knocks.retain(|n| n.key != *key);
                    if let Some(code) = code { self.send(Do::LetIn(*key, code)) }
                    self.next_need();
                    return false
                }
                Key::Char('n') => { self.room.knocks.retain(|n| n.key != *key); if self.room.knocks.is_empty() { self.motion.llama = Llama::GoingAway } self.send(Do::TurnAway(*key)); self.next_need(); return false }
                Key::Esc => return false,
                _ => {}
            },
            Screen::Sure(q) => match k {
                Key::Char('y') => { self.sure(q.act.clone()); return false }
                Key::Esc | Key::Char('n' | 'q') => return false,
                _ => {}
            },
            Screen::Keys { top } => match k {
                Key::Up | Key::Char('k') => *top = top.saturating_sub(1), Key::Down | Key::Char('j') => *top += 1, Key::PageUp => *top = top.saturating_sub(self.page.get()), Key::PageDown => *top += self.page.get(), Key::Home => *top = 0, Key::End => *top = usize::MAX / 2,
                _ => return false,
            },
            Screen::Over { .. } => match k { Key::Enter => { self.screens.push(Screen::Start { at: 0 }); return false } Key::Char('q') | Key::Esc => self.quit = true, _ => {} },
        }
        true
    }

    fn ask_leaving_early(&mut self) { self.send(Do::Leave) }

    fn on_start(&mut self, at: &mut usize, k: Key) {
        match k {
            Key::Up | Key::BackTab => *at = (*at + 4) % 5,
            Key::Down | Key::Tab => *at = (*at + 1) % 5,
            Key::Esc if *at == 1 => { if self.link.empty() { *at = 0 } else { self.link.clear() } }
            Key::Enter if *at == 1 => self.join(),
            k if *at == 1 => { self.link.key(k); }
            Key::Enter if *at == 0 => {
                if self.through.is_none() && !self.demo { return self.say("To open rooms, this copy needs a relay’s address: start it with --relay and the address. You can join rooms without one.") }
                let me = self.random(&[]); let other = self.random(std::slice::from_ref(&me));
                self.names = vec![me, other]; self.check = true;
                self.screens.push(Screen::Names { at: 4, edit: None });
            }
            Key::Enter | Key::Char(' ') if *at == 2 => if !self.stealth { self.hiding = !self.hiding },
            Key::Enter | Key::Char(' ') if *at == 3 => self.stealth = !self.stealth,
            Key::Enter | Key::Char(' ') if *at == 4 => self.tor = !self.tor,
            Key::Char('q') | Key::Esc => self.quit = true,
            _ => {}
        }
    }

    fn taken(&self) -> Vec<String> { self.room.people.iter().map(|p| p.name.clone()).chain(self.names.iter().cloned()).collect() }

    fn bad_name(&self, n: &str, was: Option<&str>) -> Option<&'static str> {
        if n.is_empty() { return Some("A name needs at least one letter.") }
        if self.taken().iter().any(|t| same(t, n) && was.is_none_or(|w| w != t)) { return Some("Somebody already has that name.") }
        None
    }

    /// Rows: the names, "Add someone", "Check people", "Open the room".
    fn on_names(&mut self, at: &mut usize, edit: &mut Option<Field>, k: Key) -> bool {
        let n = self.names.len();
        if let Some(f) = edit {
            match k {
                Key::Esc => *edit = None,
                Key::Enter => { let name = tidy(&f.text()); let was = self.names[*at].clone(); if let Some(e) = self.bad_name(&name, Some(&was)) { self.say(e) } else { self.names[*at] = name; *edit = None } }
                k => { f.key(k); }
            }
            return true;
        }
        match k {
            Key::Up | Key::BackTab => *at = (*at + n + 2) % (n + 3),
            Key::Down | Key::Tab => *at = (*at + 1) % (n + 3),
            Key::Esc | Key::Char('q') => { self.names.clear(); return false }
            Key::Char('r') if *at < n => self.names[*at] = self.random(&self.names),
            Key::Char('R') => { let mut v: Vec<String> = Vec::new(); for _ in 0..n { let old: Vec<String> = v.iter().chain(&self.names).cloned().collect(); v.push(self.random(&old)) } self.names = v }
            Key::Char('a') | Key::Enter if k != Key::Enter || *at == n => { if n >= 12 { self.say("Twelve is the most a room takes at the start. You can invite more later.") } else { self.names.push(self.random(&self.names)); *at = n } }
            Key::Char('d') | Key::Delete if *at < n => { if *at == 0 { self.say("The first name is yours. Press r for another one.") } else { self.names.remove(*at); *at = (*at).min(self.names.len() - 1) } }
            Key::Char('c' | ' ') | Key::Enter if k != Key::Enter && (k == Key::Char('c') || *at == n + 1) || *at == n + 1 => self.check = !self.check,
            Key::Enter if *at < n => if self.stealth { self.say("In stealth, names are always random. Press r for another one.") } else { *edit = Some(Field::new(&self.names[*at], 40, false)) },
            Key::Enter => { self.open(); return false }
            _ => {}
        }
        true
    }

    fn on_pick(&mut self, names: &[(String, bool)], k: Key) {
        let n = names.len();
        self.pick = self.pick.min(n);
        match k {
            Key::Up | Key::BackTab => self.pick = (self.pick + n) % (n + 1),
            Key::Down => self.pick = (self.pick + 1) % (n + 1),
            Key::Enter => { let name = if self.pick < n { names[self.pick].0.clone() } else { tidy(&self.own.text()) }; if name.is_empty() { self.say("A name needs at least one letter.") } else { self.send(Do::PickName(name)) } }
            Key::Tab if self.pick == n => self.own = Field::new(&self.random(&names.iter().map(|n| n.0.clone()).chain([self.own.text()]).collect::<Vec<_>>()), 40, false),
            Key::Esc => self.ask_leaving_early(),
            Key::Char('q') if self.pick < n => self.ask_leaving_early(),
            k if self.pick == n && !self.is_stealth() => { self.own.key(k); }
            _ => {}
        }
    }

    fn on_room(&mut self, k: Key) {
        if self.typing { if k == Key::Esc { self.typing = false; self.up = 0 } else { self.on_chat(k) } return }
        let rows = self.rows();
        let at = self.row_at(&rows);
        let page = self.page.get().max(1);
        let mut go = |to: usize| self.sel = rows.get(to.min(rows.len().saturating_sub(1))).map(|r| self.row_id(*r).to_string());
        match k {
            Key::Up | Key::Char('k') => go(at.saturating_sub(1)), Key::Down | Key::Char('j') => go(at + 1),
            Key::PageUp => go(at.saturating_sub(page)), Key::PageDown => go(at + page),
            Key::Home => go(0), Key::End => go(usize::MAX),
            Key::Enter => match rows.get(at) {
                Some(Row::Load(i)) => { let l = &self.room.loads[*i]; let id = l.id.clone(); self.sel = Some(id.clone()); self.screens.push(if l.incoming && l.state == State::Offered { Screen::Take { id } } else { Screen::Detail { id, top: 0 } }) }
                Some(Row::Ask(i)) => { let a = &self.room.asks[*i]; if !a.mine { let who = a.who.clone(); self.pick_files(Some(who)) } }
                None => {}
            },
            Key::Char(' ') => match self.selected() { Some(Row::Load(i)) => { let id = self.room.loads[i].id.clone(); self.pause(&id) } _ => self.say("Choose something that’s moving first.") },
            Key::Char('d') | Key::Delete => match self.selected() { Some(Row::Load(i)) => { let id = self.room.loads[i].id.clone(); self.stop(&id) } Some(Row::Ask(i)) => { let id = self.room.asks[i].id.clone(); self.send(Do::RefuseAsk(id)) } None => self.say("There’s nothing to stop.") },
            Key::Char('y') => self.answer(true), Key::Char('n') => self.answer(false),
            Key::Char('s') => self.pick_files(None),
            Key::Char('a') => if self.others().any(|p| p.id.is_some()) { self.screens.push(Screen::Ask { at: 0, f: Field::new("", 200, false) }) } else { self.say("Nobody else is here yet.") },
            Key::Char('i') => if self.room.host { self.screens.push(Screen::Invite { at: 0 }) } else { self.say("Only the person who opened the room can invite people.") },
            Key::Char('c') => { if self.wide.get() { self.typing = true } else { self.screens.push(Screen::Chat) } }
            Key::Tab => self.screens.push(Screen::People { at: 0, edit: None }),
            Key::Char('o') => self.screens.push(Screen::Options { at: 0, edit: None }),
            Key::Char('x') => if self.is_stealth() { self.hidden = true } else { self.ask(Act::Stealth) },
            Key::Char('l') => match (self.room.host, self.room.link) {
                (false, _) => self.say("Only the person who opened the room can shut the link."),
                (_, Link::Open) => self.ask(Act::Shut),
                (_, Link::Opening) => self.say("The link is still opening."),
                _ => { self.send(Do::OpenLink); self.say("Opening the link again.") }
            },
            Key::Char('w') => self.when_done(),
            Key::Char('Q') => self.ask(if self.can_end() { Act::End } else { Act::Leave }),
            Key::Char('q') => self.ask(if self.room.host { Act::End } else { Act::Leave }),
            _ => {}
        }
    }

    /// Close the program by itself once everything has arrived, or not after all.
    fn when_done(&mut self) {
        let on = !self.room.when_done;
        self.send(Do::WhenDone(on));
        self.say(if on { "Pump Wagon closes by itself once everything has arrived. Press w to change your mind." } else { "Staying open." });
    }

    /// The host can end the room; so can anyone once the host is gone.
    pub fn can_end(&self) -> bool { self.room.host || !host_here(&self.room) }
    fn answer(&mut self, yes: bool) {
        let Some((need, since)) = self.need.clone() else { return self.say("Nothing is waiting for an answer.") };
        // Just swapped in: this key was meant for the one before.
        if self.now - since < 0.4 { return }
        match (need, yes) {
            (Need::Knock(key), true) => self.screens.push(Screen::Door { key }),
            (Need::Knock(k), false) => { self.room.knocks.retain(|n| n.key != k); if self.room.knocks.is_empty() { self.motion.llama = Llama::GoingAway } self.send(Do::TurnAway(k)) }
            (Need::Offer(id), true) => { self.sel = Some(id.clone()); self.screens.push(Screen::Take { id }) }
            (Need::Offer(id), false) => self.send(Do::Refuse(id)),
            (Need::Ask(id), true) => { let who = self.room.asks.iter().find(|a| a.id == id).map(|a| a.who.clone()); self.pick_files(who) }
            (Need::Ask(id), false) => { self.room.asks.retain(|a| a.id != id); self.send(Do::RefuseAsk(id)) }
        }
        self.next_need();
    }

    fn pause(&mut self, id: &str) {
        match self.load(id).map(|l| l.state) {
            Some(State::Moving | State::Checking | State::Asked | State::Waiting) => self.send(Do::Pause(id.into(), true)),
            Some(State::Paused) => self.send(Do::Pause(id.into(), false)),
            _ => self.say("That isn’t moving, so there’s nothing to pause."),
        }
    }

    fn stop(&mut self, id: &str) {
        match self.load(id) { Some(l) if l.incoming && l.state == State::Offered => self.send(Do::Refuse(id.into())), Some(l) if moving(l.state) || l.state == State::Offered => self.ask(Act::Stop(id.into())), Some(_) => self.send(Do::Stop(id.into())), None => {} }
    }

    fn again(&mut self, id: &str) {
        match self.load(id) { Some(l) if can_take(l) => self.screens.push(Screen::Take { id: id.into() }), Some(l) if l.state == State::Failed => self.send(Do::Pause(id.into(), false)), _ => self.say("There’s nothing to try again.") }
    }

    fn pick_files(&mut self, to: Option<String>) {
        if !self.others().any(|p| p.id.is_some()) { return self.say(if self.room.host { "Nobody else is here yet. Press i to invite someone." } else { "Nobody else is here yet." }) }
        let dir = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| self.folder.clone());
        self.screens.push(Screen::Files { p: Picker::new(dir, false), to });
    }

    fn choose_who(&mut self, items: Vec<Item>, to: Option<String>) {
        let v: Vec<(String, bool)> = self.others().filter(|p| p.id.is_some()).map(|p| (p.name.clone(), to.as_ref().is_none_or(|t| t == &p.name))).collect();
        if v.is_empty() { return self.say("Nobody else is here yet.") }
        self.screens.push(Screen::Send(SendTo { items, to: v, at: 0, note: Field::new("", 200, false) }));
    }

    fn on_send(&mut self, t: &mut SendTo, k: Key) -> bool {
        let n = t.to.len();
        match k {
            Key::Esc => return false,
            Key::Up | Key::BackTab => t.at = (t.at + n) % (n + 1),
            Key::Down | Key::Tab => t.at = (t.at + 1) % (n + 1),
            Key::Enter => {
                let to: Vec<String> = t.to.iter().filter(|t| t.1).map(|t| t.0.clone()).collect();
                if to.is_empty() { self.say("Choose at least one person."); return true }
                self.send(Do::Send { paths: t.items.iter().map(|i| i.path.clone()).collect(), to, note: tidy(&t.note.text()) });
                self.home_from_send();
                return false;
            }
            k if t.at == n => { t.note.key(k); }
            Key::Char(' ') => t.to[t.at].1 ^= true,
            Key::Char('a') => { let all = t.to.iter().all(|t| t.1); for p in &mut t.to { p.1 = !all } }
            _ => {}
        }
        true
    }
    fn home_from_send(&mut self) { self.screens.truncate(1); self.say("Offered. It starts as soon as they say yes.") }

    fn on_chat(&mut self, k: Key) {
        match k {
            Key::Enter => { let s = self.chat.text(); let s = s.trim(); if !s.is_empty() { self.send(Do::Say(s.into())); self.chat.clear(); self.up = 0 } }
            Key::Up | Key::PageUp => self.up += if k == Key::Up { 1 } else { self.page.get() },
            Key::Down | Key::PageDown => self.up = self.up.saturating_sub(if k == Key::Down { 1 } else { self.page.get() }),
            k => { self.chat.key(k); }
        }
    }

    fn on_people(&mut self, at: &mut usize, edit: &mut Option<Field>, k: Key) -> bool {
        // The host's own name can change too, so it's the last row.
        let v: Vec<String> = self.others().chain(self.room.people.iter().filter(|p| p.me)).map(|p| p.name.clone()).collect();
        let Some(name) = v.get(*at).or(v.last()).cloned() else { return k != Key::Esc };
        let mine = name == self.room.me;
        if let Some(f) = edit {
            match k { Key::Esc => *edit = None, Key::Tab => *f = Field::new(&self.random(&self.taken().into_iter().chain([f.text()]).collect::<Vec<_>>()), 40, false), Key::Enter => { let to = tidy(&f.text()); if to == name { *edit = None } else if let Some(e) = self.bad_name(&to, Some(&name)) { self.say(e) } else { self.send(Do::Rename(name, to)); *edit = None } } k => if !self.is_stealth() { f.key(k); } }
            return true;
        }
        let host = self.room.host;
        match k {
            Key::Esc | Key::Char('q') | Key::Tab => return false,
            Key::Up | Key::Char('k') => *at = at.saturating_sub(1), Key::Down | Key::Char('j') => *at = (*at + 1).min(v.len() - 1), Key::Home => *at = 0, Key::End => *at = v.len() - 1,
            Key::Char('r') | Key::Enter if host => *edit = Some(Field::new(&name, 40, false)),
            Key::Char('d') | Key::Delete if host && !mine => self.ask(Act::Remove(name)),
            Key::Char('d') | Key::Delete if host => self.say("That’s you. To go, end the room."),
            Key::Char('s') if !mine => self.pick_files(Some(name)),
            Key::Char('i') if host => self.screens.push(Screen::Invite { at: *at }),
            Key::Char('r' | 'd' | 'i') | Key::Delete => self.say("Only the person who opened the room can do that."),
            _ => {}
        }
        true
    }

    fn on_invite(&mut self, at: &mut usize, k: Key) -> bool {
        let v = self.invited();
        *at = (*at).min(v.len() - 1);
        let who = v[*at].clone();
        match k {
            Key::Esc | Key::Char('q') => return false,
            Key::Up | Key::Char('k') => *at = at.saturating_sub(1), Key::Down | Key::Char('j') => *at = (*at + 1).min(v.len().saturating_sub(1)), Key::Home => *at = 0, Key::End => *at = v.len().saturating_sub(1),
            Key::Char('a') => self.screens.push(Screen::Add { f: Field::new(&self.random(&self.taken()), 40, false) }),
            Key::Char('l') => match self.room.link { Link::Open => self.ask(Act::Shut), Link::Opening => self.say("The link is still opening."), _ => self.send(Do::OpenLink) },
            Key::Enter | Key::Char('m' | 'c') => match self.link_for(&who) {
                Some(l) => { let s = if k != Key::Char('m') { l.to_string() } else if who.is_empty() { format!("{l} Best opened in a private window.") } else { format!("You’re {who}. {l} Best opened in a private window.") }; self.effects.push(Effect::Copy(s)) }
                None => self.say(if self.room.link == Link::Open { "There’s no link for them yet. Press n for a new one." } else { "Open the link first, with l." }),
            },
            Key::Char('n') => if who.is_empty() { self.say("This one is for anyone with a name on the list, and stays the same.") } else { self.send(Do::NewLinkFor(who.clone())); self.links = None; self.say(format!("{who} gets a new link. The old one stops working.")) },
            _ => {}
        }
        true
    }

    fn on_options(&mut self, at: &mut usize, edit: &mut Option<Field>, k: Key) -> bool {
        let all = self.options();
        *at = (*at).min(all.len() - 1);
        let opt = all[*at];
        if let Some(f) = edit {
            match k {
                Key::Esc => *edit = None,
                Key::Enter => match tidy(&f.text()).replace(',', ".").trim_end_matches(|c: char| c.is_alphabetic() || c == '/' || c == ' ').parse::<f64>() {
                    Ok(v) if v > 0.0 && v < 1e6 => { self.send(Do::Limit(Some((v * 1e6) as u64))); *edit = None }
                    Ok(_) => { self.send(Do::Limit(None)); *edit = None }
                    Err(_) if f.empty() => { self.send(Do::Limit(None)); *edit = None }
                    Err(_) => self.say("A number of megabytes a second, like 5 or 0.5. Empty means no limit."),
                },
                k => { f.key(k); }
            }
            return true;
        }
        match k {
            Key::Esc | Key::Char('q' | 'o') => return false,
            Key::Up | Key::Char('k') => *at = at.saturating_sub(1), Key::Down | Key::Char('j') => *at = (*at + 1).min(all.len() - 1),
            Key::Enter | Key::Char(' ') | Key::Left | Key::Right => match opt {
                Opt::Limit => *edit = Some(Field::new(&self.room.limit.map(|l| format!("{}", l as f64 / 1e6)).unwrap_or_default(), 12, false)),
                Opt::Padding => if self.is_stealth() { self.say("In stealth, sizes are always padded.") } else { self.send(Do::Padding(!self.room.padding)) },
                Opt::WhenDone => self.when_done(),
                Opt::Check => self.send(Do::Checking(!self.room.checking)),
                Opt::Stealth => if self.is_stealth() { self.say("Stealth stays on until the room is over.") } else { self.ask(Act::Stealth) },
                Opt::Look => self.flip_look(),
                Opt::Theme => { let n = self.themes.len(); self.next_theme(if k == Key::Left { n - 1 } else { 1 }) }
                Opt::Bell => self.bell = !self.bell,
            },
            _ => {}
        }
        true
    }


    /// The keys along the bottom, most useful first. `?` always fits.
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        let host = self.room.host;
        match self.top() {
            Screen::Start { at: 1 } => vec![("enter", "join"), ("↑↓", "move"), ("esc", "clear"), ("ctrl+c", "quit"), ("F1", "all keys")],
            Screen::Start { at } => vec![("enter", if *at == 0 { "open a room" } else { "switch" }), ("↑↓", "move"), ("g", "graphics"), ("p", "theme"), ("q", "quit"), ("?", "all keys")],
            Screen::Names { edit: Some(_), .. } => vec![("enter", "keep"), ("esc", "never mind")],
            Screen::Names { at, .. } => { let n = self.names.len(); let mut v = vec![("enter", if *at < n { "type a name" } else if *at == n { "add someone" } else if *at == n + 1 { "switch" } else { "open the room" })]; if *at < n { v.push(("r", "another name")) } if *at > 0 && *at < n { v.push(("d", "remove")) } v.extend([("a", "add someone"), ("R", "all new names"), ("↑↓", "move"), ("esc", "back"), ("?", "all keys")]); v }
            Screen::Opening => vec![("esc", "never mind")],
            Screen::Door { .. } => vec![("1-4", "that’s what they said"), ("n", "none of these"), ("esc", "not now")],
            Screen::Room => match &self.room.stage {
                Stage::Inside if self.typing => vec![("enter", "say it"), ("ctrl+j", "new line"), ("↑↓", "scroll"), ("esc", "done")],
                Stage::Inside => {
                    let mut v = vec![("s", "send"), ("a", "ask for a file")];
                    if host { v.push(("i", "invite")) }
                    v.push(("w", if self.room.when_done { "stay open" } else { "close when done" }));
                    v.extend([("c", "chat"), ("space", "pause"), ("tab", "people"), ("o", "options"), ("g", "graphics")]);
                    v.push(("x", if self.is_stealth() { "hide the screen" } else { "stealth" }));
                    if host { v.push(("l", if self.room.link == Link::Open || self.room.link == Link::Opening { "shut link, keep room" } else { "open the link" })) }
                    v.push(if self.can_end() { ("Q", "end for everyone") } else { ("q", "leave the room") });
                    v.push(("?", "all keys"));
                    v
                }
                Stage::PickName(n) if self.pick >= n.len() => vec![("enter", "knock with this name"), ("tab", "another name"), ("↑↓", "move"), ("esc", "leave")],
                Stage::PickName(_) => vec![("enter", "this is me"), ("↑↓", "move"), ("esc", "leave"), ("?", "all keys")],
                _ => vec![("q", "leave"), ("g", "graphics"), ("?", "all keys")],
            },
            Screen::Files { p, .. } => {
                let mut v = vec![("enter", if p.shown.get(p.at).is_some_and(|_| p.row(p.at).folder) { "open" } else { "send" }), ("space", "choose several")];
                if !p.marked.is_empty() { v.push(("tab", "send what’s chosen")) }
                v.extend([("← →", "folders"), ("ctrl+a", "choose all"), ("esc", if p.filter.empty() { "never mind" } else { "clear the filter" })]);
                v
            }
            Screen::Folder { p } => vec![("tab", "save here"), ("enter", "open"), ("← →", "folders"), ("esc", if p.filter.empty() { "never mind" } else { "clear the filter" })],
            Screen::Send(s) => { let mut v = vec![("enter", "send")]; if s.at < s.to.len() { v.extend([("space", "choose"), ("a", "all or nobody")]) } v.extend([("↑↓", "move"), ("esc", "never mind")]); v }
            Screen::Take { .. } => vec![("enter", "save it there"), ("f", "folder"), ("s", if self.straight { "lock it" } else { "straight in" }), ("n", "no thanks"), ("esc", "decide later")],
            Screen::Invite { .. } => vec![("enter", "copy the link"), ("m", "copy a message"), ("n", "new link"), ("a", "add someone"), ("l", if self.room.link == Link::Open { "shut the link" } else { "open the link" }), ("esc", "back")],
            Screen::Add { .. } => vec![("enter", "add"), ("tab", "another name"), ("esc", "never mind")],
            Screen::Chat => vec![("enter", "say it"), ("ctrl+j", "new line"), ("↑↓", "scroll"), ("esc", "back")],
            Screen::People { edit: Some(_), .. } => vec![("enter", "rename"), ("tab", "another name"), ("esc", "never mind")],
            Screen::People { .. } if host => vec![("r", "rename"), ("d", "remove"), ("s", "send to them"), ("i", "their link"), ("↑↓", "move"), ("esc", "back")],
            Screen::People { .. } => vec![("s", "send to them"), ("↑↓", "move"), ("esc", "back")],
            Screen::Detail { id, .. } => { let mut v = Vec::new(); if let Some(l) = self.load(id) { if moving(l.state) { v.push(("space", if l.state == State::Paused { "carry on" } else { "pause" })); v.push(("d", "stop")) } else if l.state == State::Offered { v.push(("d", if l.incoming { "no thanks" } else { "take it back" })) } else { if can_take(l) || l.state == State::Failed { v.push(("r", "try again")) } v.push(("d", "take it off the list")) } } v.extend([("↑↓", "scroll"), ("esc", "back")]); v }
            Screen::Options { edit: Some(_), .. } => vec![("enter", "set"), ("esc", "never mind")],
            Screen::Options { .. } => vec![("enter", "change"), ("↑↓", "move"), ("esc", "back")],
            Screen::Ask { .. } => vec![("enter", "ask"), ("↑↓", "choose who"), ("esc", "never mind")],
            Screen::Sure(_) => vec![],
            Screen::Keys { .. } => vec![("↑↓", "scroll"), ("esc", "back")],
            Screen::Over { .. } => vec![("enter", "start again"), ("q", "quit")],
        }
    }

    /// How long nothing can change on screen by itself, in milliseconds.
    pub fn rest(&self, look: Look) -> u32 {
        if self.hidden { return 120 }
        let r = &self.room;
        let going = self.live.is_some() && (self.motion.gliding || r.up + r.down > 0.0);
        let walking = !matches!(self.motion.llama, Llama::Gone | Llama::Waiting);
        match look { Look::Wagon if going || walking => 33, Look::Quiet if going => 100, _ => 120 }
    }
}

pub fn part(l: &Load) -> f32 { if l.size == 0 { if l.state == State::Done { 1.0 } else { 0.0 } } else { (l.done as f64 / l.size as f64).clamp(0.0, 1.0) as f32 } }

/// A number that changes when anything on screen would.
fn print(r: &Room) -> u64 {
    use std::fmt::Write;
    use std::hash::Hasher;
    struct H(std::collections::hash_map::DefaultHasher);
    impl Write for H { fn write_str(&mut self, s: &str) -> std::fmt::Result { self.0.write(s.as_bytes()); Ok(()) } }
    let mut h = H(Default::default());
    // Files inside a load never change, and there may be a hundred thousand of them.
    let _ = write!(h, "{:?}{}{}{:?}{:?}{:?}{:?}{}{}{}{}{}{}{:?}{:?}{}", r.stage, r.me, r.host, r.people, r.knocks, r.asks, r.link, r.link_error, r.stealth, r.hiding, r.padding, r.checking, r.all_direct, r.limit, r.notice, r.chat.len());
    if let Some(l) = r.chat.last() { let _ = write!(h, "{l:?}"); }
    let _ = write!(h, "{}{:?}", r.when_done, r.closing);
    for l in &r.loads { let _ = write!(h, "{}{}{:?}{}{}{:?}{:?}{}{}{}", l.id, l.name, l.to, l.done, l.speed, l.left, l.state, l.note, l.place, l.trouble); }
    h.0.finish() | 1
}

/// What to call a group: "all three", "Comrade Turnip and Comrade Radish", "Comrade Turnip and 4 others".
pub fn crowd(names: &[&str], everyone: usize, max: usize) -> String {
    const N: [&str; 11] = ["two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    match names {
        [] => "nobody".into(),
        [one] => one.to_string(),
        _ if names.len() == everyone && everyone <= 12 => if everyone == 2 { "both".into() } else { format!("all {}", N[everyone - 2]) },
        _ if names.len() == everyone => "everyone".into(),
        [a, b] if width(a) + width(b) + 5 <= max => format!("{a} and {b}"),
        [a, rest @ ..] => format!("{a} and {}", many(rest.len(), "other", "others")),
    }
}
