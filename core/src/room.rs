//! The room as a screen sees it: turns `Do` into messages, and what comes back into `Room`. The counterpart of web/room.js.
//! One thread owns all of it. Everything else (network, engine, screen) only puts `Msg`s in its queue.
//! Nothing here is stored or logged. When the room ends, `finale` forgets it all.
use crate::api::{Do, Event, Handle, Knock, Line, Link, Load, Person, Room, Route, Stage, Start, Through};
use crate::chat::{clean_chat, Pace, KEPT};
use crate::crypto::{new_id, unb64};
use crate::disk::Source;
use crate::engine::{Engine, Limiter, Trouble};
use crate::door::Door;
use crate::helper::Running;
use crate::json::whole;
use crate::loads::{Inward, Out};
use crate::mesh::{self, Mesh};
use crate::names::{alike, clean, clean_name};
use crate::pipe::Json;
use crate::relay::Relay;
use crate::socket::Place;
use serde_json::json;
use crate::tor::Tor;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) enum Msg {
    Mesh(mesh::In),
    Do(Do),
    /// The screen has let go of its handle.
    Dropped,
    Link(String, Sender<Option<String>>),
    /// A walk through the picked files is done.
    Gathered(Result<Source, Trouble>, Vec<String>, String),
    /// From the engine: something to tell a member.
    Tell(String, Json),
    /// From the engine, about the arriving load with this key.
    Fetch(String, crate::loads::Fetched),
    /// Hashes of one of ours: offer id, first piece, 32 bytes each.
    Hashes(String, u32, Vec<u8>),
    /// One of ours can't be read any more.
    Spoiled(String, Trouble),
    /// Answered a `sum` for this offer and member.
    Summed(String, String),
    /// A channel through the link that the engine wants to someone.
    Relay(String, Arc<Relay>),
}

/// Something asked for, by us or by someone else.
struct Ask { id: String, name: String, person: String, pid: Option<String>, note: String, mine: bool, refused: bool }

pub(crate) struct State {
    pub tx: Sender<Msg>,
    pub events: Sender<Event>,
    pub mesh: Mesh,
    pub engine: Arc<Engine>,
    room: Arc<Mutex<Room>>,
    helper: Option<Running>, door: Option<Door>, tor: Option<crate::tor::Stay>, opened: Option<Instant>, alone: Option<Instant>,
    /// Leave when done: how many had arrived when that was asked, since when nothing has moved, and how much we had carried for others then.
    when_done: Option<usize>, still: Option<Instant>, carried: u64,
    // before being let in
    stage: Stage, ticket: String, names: Vec<(String, bool)>,
    // people
    asks: Vec<Ask>, knocks: Vec<Knock>, codes: Vec<(u64, String)>, seen: Vec<(String, Option<String>)>, byes: Vec<String>,
    speeds: HashMap<String, (f64, f64)>,
    // files
    pub outs: Vec<Out>, pub ins: Vec<Inward>, pub order: u64,
    pub limiters: BTreeMap<String, Arc<Limiter>>, told_limit: HashMap<String, u64>, limit: Option<u64>,
    /// Channels through the link that nobody has named yet, and requests that name one that isn't here yet.
    pub channels: Vec<(String, String, Arc<Relay>, Instant)>, pub wanted: Vec<(String, Json, Instant)>,
    pub padding: bool,
    stealth: bool,
    // chat
    chat: VecDeque<Line>, said: u64, heard: HashMap<String, (u64, Pace)>, my_pace: Pace,
    // the link
    link: Link, link_error: String, were_here: HashSet<String>, shut_at: Option<Instant>,
    notice: Option<(u64, String)>,
    pub dirty: bool, last: Instant,
    over: Option<String>,
}

/// What a link says: where, the room's key, and a ticket if it's somebody's own.
fn parse_link(link: &str) -> Result<(Place, Vec<u8>, String, String), String> {
    let inside = link.trim().starts_with("filehole:");
    let bad = "That doesn’t look like a File Hole link.";
    let link = link.trim();
    let (url, hash) = link.split_once('#').ok_or(if link.starts_with("http") { "That link is missing its last part, after the #. Ask for the whole link." } else { bad })?;
    let mut place = if inside { Place { tls: false, host: "127.0.0.1".into(), port: 0, room: Some(crate::door::ONLY.into()), door: None, tor: None } } else { Place::parse(url).filter(Place::fine).ok_or(bad)? };
    let (mut key, mut ticket, mut print) = (None, String::new(), String::new());
    for part in hash.split('&') {
        match part.split_once('=') {
            Some(("k", v)) => key = unb64(v).filter(|k| k.len() == 32),
            Some(("t", v)) if v.len() <= 64 => ticket = v.into(),
            Some(("p", v)) if v.len() == 22 => print = v.into(),
            Some(("d", v)) if inside && v.len() == 22 => place.door = Some(v.into()),
            _ => return Err(bad.into()),
        }
    }
    if inside && (url != "filehole:" || place.door.is_none()) { return Err(bad.into()) }
    Ok((place, key.ok_or(bad)?, ticket, print))
}

/// How long a room waits for the person who opened it to come back.
const LONE: Duration = Duration::from_secs(60);
/// Between everything being done and leaving, for someone to change their mind.
const COUNTDOWN: Duration = Duration::from_secs(10);
const SEEN: Duration = Duration::from_secs(8);

/// Which room thread belongs to which `Room`, for `personal_link`.
static ROOMS: Mutex<Vec<(usize, Sender<Msg>)>> = Mutex::new(vec![]);
fn mark(r: &Arc<Mutex<Room>>) -> usize { Arc::as_ptr(r) as usize }

fn tor_or(want: bool) -> Result<(Option<Tor>, Option<crate::tor::Stay>), String> { let t = want.then(Tor::get).transpose()?; let s = t.as_ref().map(Tor::stay); Ok((t, s)) }

pub fn start(how: Start) -> Result<Handle, String> {
    crate::tor::sweep(&std::env::temp_dir());
    match how {
        Start::Join { link, hiding, tor } => {
            let (tor, stay) = tor_or(tor)?; let (mut place, key, ticket, print) = parse_link(&link)?;
            let mut door = None;
            if let Some(d) = &place.door {
                if hiding { return Err("This room runs on the computer of the person who opened it, and going there shows them your address. Turn hiding off, or ask them to open the room at a temporary address.".into()) }
                let d = Door::guest(&key, d, tor.clone())?;
                place.port = d.port;
                door = Some(d);
            } else { place.tor = tor.clone() }
            // On a relay with Tor enabled, bar direct clearnet UDP/STUN/QUIC so the real IP cannot leak.
            let hiding = hiding || (door.is_none() && tor.is_some());
            run(place, key, vec![], ticket, hiding, false, None, door, stay, move |s| s.mesh.expect(&print)) }
        Start::Host { me, people, hiding, stealth, through, tor } => {
            let (tor, stay) = tor_or(tor)?;
            let mut door = None;
            let (place, key, token, h) = match through {
                Through::Here => {
                    if hiding || stealth { return Err("Your computer is where the others meet, so your address can’t be hidden that way. To hide it, open the room at a temporary address or on a relay.".into()) }
                    let (key, token) = (crate::crypto::random::<32>().to_vec(), crate::crypto::random::<32>().to_vec());
                    let d = Door::host(&key, &token, tor.clone())?;
                    let place = Place { tls: false, host: "127.0.0.1".into(), port: d.port, room: Some(crate::crypto::room_id(&token)), door: Some(d.print.clone()), tor: None };
                    door = Some(d);
                    (place, key, token, None)
                }
                Through::Helper(_) if tor.is_some() => return Err("A temporary address can’t be reached through Tor from here. Turn one of the two off.".into()),
                Through::Helper(helper) => { let h = Running::start(&helper)?; (Place { tls: false, host: "127.0.0.1".into(), port: h.port, room: None, door: None, tor: None }, h.key.clone(), h.token.clone(), Some(h)) }
                Through::Relay(at) => {
                    let mut place = Place::parse(at.trim()).filter(|p| p.fine() && p.room.is_none()).ok_or("That isn’t a relay’s address. It starts with https:// and has nothing after the name.")?;
                    let token = crate::crypto::random::<32>().to_vec();
                    place.room = Some(crate::crypto::room_id(&token));
                    place.tor = tor.clone();
                    (place, crate::crypto::random::<32>().to_vec(), token, None)
                }
            };
            let hiding = hiding || stealth || (door.is_none() && tor.is_some());
            run(place, key, token, String::new(), hiding, stealth, h, door, stay, move |s| {
                s.mesh.me(&me);
                for p in &people { s.mesh.add_name(p); }
                s.stage = Stage::Inside;
            })
        }
    }
}
/// The right code among three others, in any order.
fn among(right: &str) -> [String; 4] {
    let b = crate::crypto::random::<32>();
    let mut all: [String; 4] = Default::default();
    let mut n = 0;
    while n < 4 {
        // Fresh randomness for each try, so a clash costs nothing but another go.
        let r = crate::crypto::random::<8>();
        let two = |i: usize| u16::from_be_bytes([r[i], r[i + 1]]) as usize;
        let code = if n == b[0] as usize % 4 { right.to_string() } else { format!("{} {} {}", crate::words::word(two(0)), crate::words::word(two(2)), 10 + u32::from_be_bytes([r[4], r[5], r[6], r[7]]) % 90) };
        if all[..n].contains(&code) || (code == right) != (n == b[0] as usize % 4) { continue }
        all[n] = code; n += 1;
    }
    all
}

#[allow(clippy::too_many_arguments)]
fn run(place: Place, key: Vec<u8>, token: Vec<u8>, ticket: String, hides: bool, stealth: bool, helper: Option<Running>, door: Option<Door>, tor: Option<crate::tor::Stay>, first: impl FnOnce(&mut State) + Send + 'static) -> Result<Handle, String> {
    let (tx, rx) = channel();
    let (act, acts) = channel();
    let (events, heard) = channel();
    let room = Arc::new(Mutex::new(Room::default()));
    let (r, t) = (room.clone(), tx.clone());
    let failed = |_| "Couldn’t start.".to_string();
    std::thread::Builder::new().name("acts".into()).spawn(move || { for d in acts { if t.send(Msg::Do(d)).is_err() { return } } let _ = t.send(Msg::Dropped); }).map_err(failed)?;
    if let Ok(mut l) = ROOMS.lock() { l.push((mark(&room), tx.clone())) }
    std::thread::Builder::new().name("room".into()).spawn(move || {
        let t = tx.clone();
        let pieces = crate::crypto::hmac(&key, "pieces");
        let mesh = Mesh::new(place, key, token, hides, stealth, Arc::new(move |m| { let _ = t.send(Msg::Mesh(m)); }));
        let engine = Engine::new(mesh.lanes.clone(), pieces);
        let now = Instant::now();
        let mut s = State {
            tx, events, mesh, engine, room: r, helper, door, tor, opened: None, alone: None, when_done: None, still: None, carried: 0, stage: Stage::Connecting, ticket, names: vec![], asks: vec![], knocks: vec![], codes: vec![], seen: vec![], byes: vec![], speeds: HashMap::new(), outs: vec![], ins: vec![], order: 0,
            limiters: BTreeMap::new(), told_limit: HashMap::new(), limit: None, channels: vec![], wanted: vec![], padding: stealth, stealth, chat: VecDeque::new(), said: 0, heard: HashMap::new(), my_pace: Pace::default(),
            link: Link::Shut, link_error: String::new(), were_here: HashSet::new(), shut_at: None, notice: None, dirty: true, last: now, over: None,
        };
        first(&mut s);
        if !s.mesh.host && !s.ticket.is_empty() { let t = s.ticket.clone(); s.mesh.claim("", &t) }
        s.run(&rx);
    }).map_err(failed)?;
    Ok(Handle { room, act, events: heard })
}

/// Host only: one person's own link. Without a name, the link for anyone on the list. Made on demand, never kept in `Room`.
/// None while the link isn't open, and for someone who isn't on the list.
pub fn personal_link(handle: &Handle, name: &str) -> Option<String> {
    let to = ROOMS.lock().ok()?.iter().find(|r| r.0 == mark(&handle.room)).map(|r| r.1.clone())?;
    let (tx, rx) = channel();
    to.send(Msg::Link(name.into(), tx)).ok()?;
    rx.recv_timeout(Duration::from_secs(3)).ok()?
}

impl State {
    fn run(&mut self, rx: &Receiver<Msg>) {
        self.publish();
        let mut shown = Instant::now();
        while self.over.is_none() {
            let moving = self.outs.iter().any(Out::moving) || self.ins.iter().any(Inward::busy);
            let wait = Duration::from_millis(if self.dirty { 33 } else if self.mesh.busy() { 50 } else if moving { 100 } else { 250 });
            match rx.recv_timeout(wait) {
                Ok(m) => {
                    self.on(m);
                    // What piled up meanwhile, but not so much that the clock below stands still.
                    for _ in 0..200 { let Ok(m) = rx.try_recv() else { break }; self.on(m) }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.mesh.tick();
            self.on_mesh();
            self.clock();
            if self.dirty && shown.elapsed() >= Duration::from_millis(30) { self.dirty = false; shown = Instant::now(); self.publish() }
        }
        self.finale();
    }

    fn on(&mut self, m: Msg) {
        self.dirty = true;
        match m {
            Msg::Mesh(m) => self.mesh.take(m),
            Msg::Do(d) => self.act(d),
            Msg::Dropped => self.act(if self.mesh.host { Do::EndForEveryone } else { Do::Leave }),
            Msg::Link(name, to) => { let _ = to.send(self.mesh.link_for(&name, false)); }
            Msg::Gathered(s, to, note) => self.gathered(s, to, note),
            Msg::Tell(pid, m) => self.tell(&pid, &m),
            Msg::Fetch(key, f) => self.fetched(&key, f),
            Msg::Hashes(id, at, b) => self.hashed(&id, at, &b),
            Msg::Spoiled(id, t) => self.spoiled(&id, &t),
            Msg::Summed(id, pid) => self.summed(&id, &pid),
            Msg::Relay(pid, r) => self.mesh.start_relay(&pid, r),
        }
        self.on_mesh();
    }

    pub fn tell(&mut self, pid: &str, m: &Json) { self.mesh.send(pid, m) }
    pub fn emit(&self, e: Event) { let _ = self.events.send(e); }
    /// One line for the screen, once.
    pub fn note(&mut self, text: impl Into<String>) { let n = self.notice.as_ref().map_or(0, |n| n.0) + 1; self.notice = Some((n, text.into())); self.dirty = true }
    pub fn inside(&self) -> bool { matches!(self.stage, Stage::Inside) && !self.mesh.over }

    // ---------- people ----------
    /// The page id of someone by name, if they're here.
    pub fn here(&self, name: &str) -> Option<String> { self.mesh.people().into_iter().find(|p| alike(&p.name, name)).and_then(|p| p.id) }
    /// Which person has that name now, as the host tells it. The same as before only if they proved it.
    pub fn person(&self, name: &str) -> String { self.mesh.people().into_iter().find(|p| alike(&p.name, name)).map_or(String::new(), |p| p.who) }
    /// The name behind a page id, if they're here.
    pub fn name_of(&self, pid: &str) -> Option<String> { self.mesh.people().into_iter().find(|p| p.id.as_deref() == Some(pid)).map(|p| p.name) }

    fn on_mesh(&mut self) {
        while let Some(e) = self.mesh.events.pop_front() {
            self.dirty = true;
            match e {
                mesh::Event::Names { other: Some(why), .. } => self.over = Some(why),
                mesh::Event::Names { names, stealth, closed, .. } => {
                    self.names = names;
                    if stealth && !self.stealth { self.stealth = true; self.padding = true; self.note("This room hides addresses. You join hidden too.") }
                    if closed && matches!(self.stage, Stage::Connecting) { self.note("The room isn’t taking anyone new.") }
                    if self.ticket.is_empty() && matches!(self.stage, Stage::Connecting | Stage::PickName(_)) { self.stage = Stage::PickName(self.names.clone()) }
                }
                mesh::Event::Waiting { name, code } => self.stage = Stage::AtTheDoor { name, code },
                mesh::Event::LetIn => { self.stage = Stage::Inside; self.ticket.clear(); if self.mesh.stealth { self.stealth = true; self.padding = true } self.roster() }
                mesh::Event::Refused(why) => { self.ticket.clear(); self.stage = Stage::PickName(self.names.clone()); self.note(why) }
                mesh::Event::People => self.roster(),
                mesh::Event::Link => {}
                mesh::Event::Msg(from, m) => self.listen(&from, &m),
                mesh::Event::Relay(from, r) => { self.channels.push((from, r.name(), r, Instant::now())); self.match_channels() }
                mesh::Event::NoGood => self.over = Some("That link doesn’t work. Ask for a new one.".into()),
                mesh::Event::Aside => self.over = Some("You’re not in this room any more. Either a newer window took your place, or you were taken off the list.".into()),
                mesh::Event::Closed(_) => self.over = Some("The room is over. Every connection is gone.".into()),
                mesh::Event::Door { key, name, code, expected, taken } => {
                    // Several knocks under one name: only the newest counts.
                    for old in self.knocks.iter().filter(|k| alike(&k.name, &name)).map(|k| k.key).collect::<Vec<_>>() { self.mesh.deny(old) }
                    self.knocks.retain(|k| !alike(&k.name, &name));
                    if self.knocks.len() >= 20 { self.mesh.deny(key); continue }
                    self.knocks.push(Knock { key, name, codes: among(&code), listed: expected, taken });
                    self.codes.push((key, code)); let k = &self.knocks; self.codes.retain(|c| k.iter().any(|k| k.key == c.0));
                    self.emit(Event::SomeoneAtTheDoor);
                }
                mesh::Event::DoorGone(key) => self.knocks.retain(|k| k.key != key),
                mesh::Event::Portal(p) => {
                    self.link = match p.state.as_str() { "open" => Link::Open, "opening" => Link::Opening, "failed" => Link::Failed, _ => Link::Shut };
                    self.link_error = p.err;
                    self.opened = None;
                    self.found();
                }
                mesh::Event::Left { name, bye: true } => self.byes.push(name),
                mesh::Event::Left { name, .. } => if self.mesh.host && self.link != Link::Open && !name.is_empty() { self.note(format!("{name} fell out of window. Open the link again to let them back in.")) },
            }
        }
    }

    /// Everything here goes by name, so a new name has to reach all of it. Same place in the list, other name: renamed.
    fn renamed(&mut self, now: &[(String, Option<String>)]) {
        if now.len() != self.seen.len() { return }
        for k in 0..now.len() {
            let ((old, old_id), (name, id)) = (self.seen[k].clone(), &now[k]);
            if old == *name || (id.is_some() && old_id.is_some() && *id != old_id) { continue }
            if !alike(&old, name) && (now.iter().any(|p| alike(&p.0, &old)) || self.seen.iter().any(|p| alike(&p.0, name))) { continue }
            let swap = |n: &mut String| if alike(n, &old) { *n = name.clone() };
            for p in self.outs.iter_mut().flat_map(|s| &mut s.to) { swap(&mut p.name) }
            for d in &mut self.ins { swap(&mut d.who) }
            for a in &mut self.asks { swap(&mut a.name) }
            for l in &mut self.chat { swap(&mut l.who) }
        }
    }

    /// Someone came, left, or opened a new page.
    fn roster(&mut self) {
        if !self.inside() { return }
        let now: Vec<_> = self.mesh.people().into_iter().map(|p| (p.name, p.id)).collect();
        self.renamed(&now);
        for (name, id) in &now {
            if alike(name, &self.mesh.name) { continue }
            let was = self.seen.iter().find(|p| alike(&p.0, name)).and_then(|p| p.1.clone());
            if id.is_some() && was.is_none() { self.byes.retain(|b| !alike(b, name)); self.emit(Event::CameIn(name.clone())) }
            else if id.is_none() && was.is_some() { let bye = self.byes.iter().any(|b| alike(b, name)); self.byes.retain(|b| !alike(b, name)); self.emit(if bye { Event::Left(name.clone()) } else { Event::Fell(name.clone()) }) }
        }
        let here: HashSet<String> = now.iter().filter_map(|p| p.1.clone()).collect();
        self.seen = now;
        self.roster_loads(&here);
        let mut again = vec![];
        let people_who: Vec<(String, String)> = self.mesh.people().into_iter().map(|p| (p.name, p.who)).collect();
        self.asks.retain_mut(|a| {
            if !a.mine { return a.pid.as_ref().is_some_and(|p| here.contains(p)) }
            let current_who = people_who.iter().find(|p| alike(&p.0, &a.name)).map(|p| p.1.as_str()).unwrap_or("");
            let same_person = a.person.is_empty() || (!current_who.is_empty() && a.person == current_who);
            let id = if same_person { self.seen.iter().find(|p| alike(&p.0, &a.name)).and_then(|p| p.1.clone()) } else { None };
            if id != a.pid { a.pid = id; if let (Some(p), false) = (&a.pid, a.refused) { again.push((p.clone(), json!({ "t": "want", "id": a.id, "note": a.note }))) } }
            true
        });
        for (p, m) in again { self.tell(&p, &m) }
        self.heard.retain(|p, _| here.contains(p));
        self.speeds.retain(|p, _| here.contains(p));
        self.limiters.retain(|p, _| here.contains(p));
        self.told_limit.retain(|p, _| here.contains(p));
        if self.mesh.hides && !self.mesh.host && self.mesh.cut_off() && here.len() < 2 { self.note("The link was shut. You hide your address, so it was your only way to reach the others.") }
    }

    // ---------- what the screen wants ----------
    fn act(&mut self, d: Do) {
        match d {
            Do::PickName(n) => { if !self.mesh.admitted && !self.mesh.host { if clean_name(&n).is_empty() { self.note("Type a name first.") } else { self.mesh.claim(&n, "") } } }
            Do::Hiding(true) | Do::Stealth(true) if self.door.is_some() => self.note("The others meet at the computer of the person who opened this room, so nobody’s address can be hidden from it. For that, open a room at a temporary address or on a relay."),
            Do::Hiding(on) => { let s = self.mesh.stealth; if on != self.mesh.hides { if !self.mesh.cover(on, s) { self.note("Hiding your address only works from before you come in.") } else if self.mesh.hides != on { self.note("It stays hidden while you go through Tor.") } } }
            Do::Stealth(on) => {
                // In an open room it can't hide what others have seen already, but the rest still counts.
                if on { self.mesh.cover(true, true); self.stealth = true; self.padding = true }
                else if !self.mesh.stealth || self.mesh.cover(false, false) { self.stealth = false }
            }
            Do::Padding(on) => self.padding = on || self.stealth,
            Do::WhenDone(on) => { self.when_done = on.then(|| self.arrived()); self.still = None }
            Do::Checking(on) => self.mesh.checking = on,
            Do::Leave if !self.mesh.host => { self.last_offers(); self.mesh.leave(true); self.over = Some("You left the room. To come back, you need a link again.".into()) }
            Do::Leave | Do::EndForEveryone => {
                if !self.mesh.admitted { self.mesh.leave(true); self.over = Some("You left.".into()) }
                else if !self.mesh.close_all() { self.note("The person who opened the room is still here, so only they can end it.") }
            }
            _ if !self.inside() => {}
            Do::Send { paths, to, note } => self.send(paths, to, note),
            Do::Accept { id, folder, straight } => self.accept(&id, folder, straight),
            Do::Refuse(id) => self.refuse(&id),
            Do::Pause(id, on) => self.pause(&id, on),
            Do::Stop(id) => self.stop(&id),
            Do::AskFor { from, note } => {
                let (id, pid, person, note) = (new_id(), self.here(&from), self.person(&from), clean(&note).chars().take(300).collect::<String>());
                if let Some(p) = &pid { self.tell(p, &json!({ "t": "want", "id": id, "note": note })) }
                self.asks.push(Ask { id, name: from, person, pid, note, mine: true, refused: false });
            }
            Do::RefuseAsk(id) => {
                let Some(k) = self.asks.iter().position(|a| a.id == id) else { return };
                let a = self.asks.remove(k);
                if let (Some(p), false) = (&a.pid, a.refused) { self.tell(p, &json!({ "t": "wantno", "id": a.id })) }
            }
            Do::Say(text) => {
                let Some(text) = clean_chat(&text) else { return if text.trim().is_empty() {} else { self.note("That’s too long for the chat.") } };
                if !self.my_pace.ok(Instant::now()) { return self.note("That’s a lot at once. Wait a second.") }
                self.said += 1;
                let m = json!({ "t": "chat", "n": self.said, "text": text });
                let to: Vec<_> = self.mesh.people().into_iter().filter_map(|p| p.id).filter(|p| *p != self.mesh.id).collect();
                for p in to { self.tell(&p, &m) }
                let who = self.mesh.name.clone();
                self.line(Line { who, me: true, text });
            }
            Do::Limit(n) => { self.limit = n.filter(|n| *n > 0); self.share() }
            _ if !self.mesh.host => {}
            Do::OpenLink => {
                self.were_here = self.mesh.people().into_iter().filter_map(|p| p.id).collect();
                self.mesh.closed_to_new = false; self.link_error.clear();
                if self.link != Link::Open { self.link = Link::Opening }
                self.mesh.open_link(true);
            }
            Do::ShutLink => self.mesh.open_link(false),
            Do::LetIn(key, said) => {
                let name = self.knocks.iter().find(|k| k.key == key).map(|k| k.name.clone());
                let right = self.codes.iter().any(|c| c.0 == key && crate::crypto::same(c.1.as_bytes(), said.as_bytes()));
                self.knocks.retain(|k| k.key != key); self.codes.retain(|c| c.0 != key);
                if right { self.mesh.allow(key) } else {
                    self.mesh.deny(key);
                    if let Some(n) = name { self.note(format!("That isn’t the code {n} has, so they weren’t let in. Someone may be in between. They can knock again.")) }
                }
            }
            Do::TurnAway(key) => { self.knocks.retain(|k| k.key != key); self.mesh.deny(key) }
            Do::AddPerson(n) => if !self.mesh.add_name(&n) { self.note(if clean_name(&n).is_empty() { "A name can’t be empty." } else { "Two names look the same. Pick another." }) } else { self.roster() },
            Do::Rename(a, b) => if !self.mesh.rename(&a, &b) { self.note(if clean_name(&b).is_empty() { "A name can’t be empty." } else { "Two names look the same. Pick another." }) } else { self.roster() },
            Do::Remove(n) => { self.mesh.kick(&n); self.roster() }
            Do::NewLinkFor(n) => if self.mesh.link_for(&n, true).is_some() { self.note(format!("{n}’s old link is dead. Send the new one.")) } else { self.note("Open the link first.") },
        }
    }

    // ---------- what other members say ----------
    /// Nothing here trusts what comes in: a bad message is ignored and never touches anyone else's transfer.
    fn listen(&mut self, from: &str, m: &Json) {
        let Some(who) = self.name_of(from).filter(|_| self.inside()) else { return };
        let person = self.person(&who);
        if m.get("id").is_some_and(|i| i.as_str().is_none_or(|i| i.is_empty() || i.len() > 40)) { return }
        let id = m["id"].as_str().unwrap_or("");
        match m["t"].as_str().unwrap_or("") {
            "chat" => {
                let Some(n) = whole(&m["n"]) else { return };
                let h = self.heard.entry(from.into()).or_default();
                let Some(text) = m["text"].as_str().filter(|_| n > h.0).and_then(clean_chat) else { return };
                if !h.1.ok(Instant::now()) { return }
                h.0 = n;
                self.line(Line { who, me: false, text });
                self.emit(Event::Said);
            }
            "want" => {
                if id.is_empty() || self.asks.iter().any(|a| a.id == id) || self.asks.iter().filter(|a| !a.mine && a.pid.as_deref() == Some(from)).count() >= 20 { return }
                let note = clean(m["note"].as_str().unwrap_or("")).chars().take(300).collect();
                self.asks.push(Ask { id: id.into(), name: who, person, pid: Some(from.into()), note, mine: false, refused: false });
            }
            "wantno" => {
                if let Some(a) = self.asks.iter_mut().find(|a| a.id == id && a.mine && alike(&a.name, &who) && (a.person.is_empty() || a.person == person)) { a.refused = true }
                self.asks.retain(|a| a.mine || a.id != id || a.pid.as_deref() != Some(from));
            }
            "limit" => self.limiter(from).set_theirs(m["n"].as_f64().filter(|n| *n > 0.0)),
            t => self.on_load(t, from, &who, &person, id, m),
        }
    }
    /// They sent something we had asked for.
    pub fn answered(&mut self, id: &str, who: &str, person: &str) {
        self.asks.retain(|a| !(a.mine && a.id == id && alike(&a.name, who) && (a.person.is_empty() || a.person == person)))
    }
    /// If this one person asked us for something, this answers it.
    pub fn answers(&mut self, to: &[String]) -> Option<String> {
        let [one] = to else { return None };
        let k = self.asks.iter().position(|a| !a.mine && alike(&a.name, one))?;
        Some(self.asks.remove(k).id)
    }
    fn line(&mut self, l: Line) { self.chat.push_back(l); while self.chat.len() > KEPT { self.chat.pop_front(); } }

    // ---------- speed ----------
    pub fn limiter(&mut self, pid: &str) -> Arc<Limiter> { self.limiters.entry(pid.into()).or_insert_with(Limiter::new).clone() }
    /// One limit for everything: split between the people we're sending to, and between the ones sending to us.
    pub(crate) fn share(&mut self) {
        let to = self.limiters.keys().filter(|p| self.outs.iter().any(|s| s.serves(p)) || self.ins.iter().any(|d| d.serving.contains_key(*p))).count().max(1);
        for l in self.limiters.values() { l.set_mine(self.limit.map(|n| n as f64 / to as f64)) }
        let from: HashSet<String> = self.ins.iter().filter(|d| d.busy()).flat_map(|d| d.pid.iter().chain(&d.swarm).cloned()).collect();
        for p in &from {
            let n = self.limit.map_or(0, |n| (n / from.len() as u64).max(1));
            if self.told_limit.get(p).copied().unwrap_or(0) != n { self.told_limit.insert(p.clone(), n); self.tell(p, &json!({ "t": "limit", "n": n })) }
        }
    }

    // ---------- time passing ----------
    fn clock(&mut self) {
        if self.mesh.over { return }
        self.settle();
        self.channels.retain(|c| c.3.elapsed() < Duration::from_secs(10) || { c.2.end(); false });
        self.wanted.retain(|w| w.2.elapsed() < Duration::from_secs(5));
        if self.helper.as_mut().is_some_and(Running::gone) {
            self.helper = None;
            self.mesh.give_up();
            self.link = Link::Failed; self.link_error = "The part that makes the link has stopped. Those already connected stay connected, but nobody new can come in.".into();
            self.dirty = true;
        }
        if self.link == Link::Opening || self.opened.is_some() { self.found() }
        // The room lives with the person who opened it. Without them it's over, once what's still moving between the others has arrived.
        if self.mesh.at_the_hosts() && self.mesh.admitted && self.mesh.host_gone() {
            let gone = *self.alone.get_or_insert_with(Instant::now);
            let moving = self.ins.iter().any(|d| d.busy() && d.speed > 1000.0) || self.outs.iter().any(Out::moving);
            // Long enough after the last piece for someone to see that it has arrived.
            if moving { self.alone = Instant::now().checked_sub(LONE - SEEN).filter(|t| *t > gone).or(Some(gone)) }
            if gone.elapsed() > LONE && !moving { self.mesh.leave(true); self.over = Some("The person who opened the room fell out of window, so it’s over.".into()); return }
        } else { self.alone = None }
        if self.all_done() { return }
        if !self.mesh.admitted && self.mesh.cut_off() { self.over = Some("Couldn’t reach the room. It may be over, or its link shut. Ask for a new link.".into()) }
        self.auto_shut();
        let dt = self.last.elapsed().as_secs_f64();
        if dt < 0.5 { return }
        self.last = Instant::now();
        let moved = self.ease(dt);
        for (pid, (up, down)) in &moved { let s = self.speeds.entry(pid.clone()).or_default(); *s = (blend(s.0, *up), blend(s.1, *down)); }
        for (pid, s) in &mut self.speeds { if !moved.contains_key(pid) { *s = (0.0, 0.0) } }
        self.share();
        if !moved.is_empty() || self.speeds.values().any(|s| s.0 + s.1 > 0.0) { self.dirty = true }
    }

    /// Asked to leave when done: counts down once everything has arrived and nobody needs us any more. True if we left.
    fn all_done(&mut self) -> bool {
        let Some(had) = self.when_done else { return false };
        let had = had.min(self.arrived()); // some may have been taken off the list
        self.when_done = Some(had);
        let carried = self.door.as_ref().map_or(0, Door::carried);
        // Others may still be getting pieces from us, or sending each other things through us.
        let quiet = self.arrived() > had && self.settled() && self.asks.iter().all(|a| a.mine) && self.knocks.is_empty() && carried == self.carried && self.speeds.values().all(|s| s.0 + s.1 == 0.0);
        self.carried = carried;
        if !quiet { if self.still.take().is_some() { self.dirty = true } return false }
        let since = *self.still.get_or_insert_with(Instant::now);
        self.dirty = true;
        if since.elapsed() < COUNTDOWN { return false }
        // Whoever opened the room just goes: what the others are still sending each other arrives, and then the room ends by itself.
        if self.mesh.host && !self.mesh.can_slip() { self.mesh.close_all(); } else { self.mesh.leave(!self.mesh.host) }
        self.emit(Event::AllDone);
        self.over = Some("Everything has arrived, so you left the room.".into());
        true
    }

    /// A door is open once a tracker knows of it: before that nobody can find it.
    fn found(&mut self) {
        let Some(d) = &self.door else { return };
        if !self.mesh.host || matches!(self.link, Link::Shut) { return }
        let was = self.link;
        if d.trackers() > 0 { self.link = Link::Open; self.opened = None; self.link_error.clear() } else {
            let t = *self.opened.get_or_insert_with(Instant::now);
            if t.elapsed() < Duration::from_secs(25) { self.link = Link::Opening } else { self.link = Link::Failed; self.link_error = "None of the public trackers answered, so nobody could find the room. Is this computer online? It keeps trying.".into() }
        }
        if was != self.link { self.dirty = true }
    }

    /// Once everyone's in, the link has done its job.
    fn auto_shut(&mut self) {
        let ready = self.mesh.host && self.link == Link::Open && self.knocks.is_empty() && !(self.mesh.closed_to_new && self.mesh.any_hides()) && {
            let ps = self.mesh.people();
            ps.len() > 1 && ps.iter().all(|p| p.id.as_ref().is_some_and(|id| *id == self.mesh.id || self.mesh.direct(id) || self.mesh.hidden(id))) && ps.iter().any(|p| p.id.as_ref().is_some_and(|id| !self.were_here.contains(id)))
        };
        if !ready { self.shut_at = None; return }
        let at = *self.shut_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(1500));
        if Instant::now() < at { return }
        self.shut_at = None;
        // Whoever hides their address needs the link to stay in the room, so then it only stops letting people in.
        if self.mesh.any_hides() { self.mesh.closed_to_new = true; self.note("The link stays open while someone hides their address, but nobody new can come in.") } else { self.mesh.open_link(false) }
    }

    // ---------- the picture ----------
    fn publish(&self) {
        let ps = self.mesh.people();
        let mut r = Room {
            stage: self.stage.clone(), me: self.mesh.name.clone(), host: self.mesh.host, link: self.link, link_error: self.link_error.clone(), stealth: self.stealth, hiding: self.mesh.hides,
            padding: self.padding, checking: self.mesh.checking, when_done: self.when_done.is_some(), closing: self.still.map(|t| COUNTDOWN.saturating_sub(t.elapsed()).as_secs() + 1), all_direct: self.mesh.all_direct(), limit: self.limit, notice: self.notice.clone(), ..Room::default()
        };
        if self.inside() {
            for p in ps {
                let me = p.id.as_ref() == Some(&self.mesh.id);
                let direct = p.id.as_ref().is_some_and(|id| self.mesh.direct(id));
                let (up, down) = p.id.as_ref().and_then(|id| self.speeds.get(id)).copied().unwrap_or_default();
                r.up += up; r.down += down;
                r.people.push(Person { route: if me || p.id.is_none() { Route::None } else if direct { Route::Direct } else { Route::Carried }, me, direct, up, down, id: p.id, name: p.name, host: p.host, checked: p.checked, hides: p.hides });
            }
            let mut loads: Vec<(u64, Load)> = self.outs.iter().map(|s| (s.order, s.show(&self.mesh.name))).chain(self.ins.iter().map(|d| (d.order, d.show(&self.mesh.name)))).collect();
            loads.sort_by_key(|l| std::cmp::Reverse(l.0));
            r.loads = loads.into_iter().map(|l| l.1).collect();
            r.chat = self.chat.iter().cloned().collect();
            r.knocks = self.knocks.clone();
            r.asks = self.asks.iter().map(|a| crate::api::Ask { id: a.id.clone(), who: a.name.clone(), note: a.note.clone(), mine: a.mine, refused: a.refused }).collect();
        }
        if let Ok(mut now) = self.room.lock() { *now = r }
    }

    /// Forget everything, tell the others, and leave a screen that says nothing about who or what.
    fn finale(&mut self) {
        let why = self.over.take().unwrap_or_default();
        self.drop_loads();
        crate::crypto::wipe_str(&mut self.ticket);
        for l in &mut self.chat { crate::crypto::wipe_str(&mut l.who); crate::crypto::wipe_str(&mut l.text) }
        for k in &mut self.knocks { crate::crypto::wipe_str(&mut k.name); for c in &mut k.codes { crate::crypto::wipe_str(c) } }
        for (_, c) in &mut self.codes { crate::crypto::wipe_str(c) }
        for a in &mut self.asks { crate::crypto::wipe_str(&mut a.name); crate::crypto::wipe_str(&mut a.note) }
        for (n, _) in &mut self.names { crate::crypto::wipe_str(n) }
        self.chat.clear(); self.knocks.clear(); self.codes.clear(); self.asks.clear(); self.names.clear(); self.seen.clear(); self.heard.clear(); self.speeds.clear(); self.limiters.clear(); self.told_limit.clear(); self.were_here.clear();
        for c in self.channels.drain(..) { c.2.end() }
        self.mesh.hang_up(600);
        if let Ok(mut l) = ROOMS.lock() { let m = mark(&self.room); l.retain(|r| r.0 != m) }
        if let Ok(mut r) = self.room.lock() { *r = Room { stage: Stage::Over(why), ..Room::default() } }
        self.helper = None;
        self.door = None; // the trackers are told first
        self.tor = None;
    }
}

fn blend(was: f64, now: f64) -> f64 { if was > 0.0 { was * 0.7 + now * 0.3 } else { now } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_codes_and_nothing_gives_it_away() {
        let mut at = [0; 4];
        for _ in 0..4000 {
            let four = among("copper pancake 42");
            for k in 0..4 { for j in 0..k { assert_ne!(four[k], four[j]) } }
            at[four.iter().position(|c| c == "copper pancake 42").unwrap()] += 1;
        }
        assert!(at.iter().all(|n| (850..1150).contains(n)), "{at:?}");
    }

    #[test]
    fn links() {
        let k = "A".repeat(43);
        let (p, key, t, _) = parse_link(&format!(" https://soggy-llama.trycloudflare.com/#k={k}&t=AAAAAAAAAAAAAAAAAAAAAA\n")).unwrap();
        assert!(p.tls && p.host == "soggy-llama.trycloudflare.com" && key.len() == 32 && t.len() == 22);
        assert!(parse_link(&format!("http://127.0.0.1:47613/#k={k}")).is_ok());
        let d = "B".repeat(22);
        let (p, _, _, print) = parse_link(&format!("filehole:#k={k}&d={d}&p={d}")).unwrap();
        assert!(p.door == Some(d.clone()) && p.host == "127.0.0.1" && print == d);
        for bad in [format!("filehole:#k={k}"), format!("filehole:x#k={k}&d={d}"), format!("filehole:#d={d}"), format!("filehole:#k={k}&d=short"), format!("https://a.com/#k={k}&d={d}")] { assert!(parse_link(&bad).is_err(), "{bad}") }
        for bad in ["", "llama", "https://a.trycloudflare.com/", &format!("http://example.com/#k={k}"), "https://a.com/#k=AAAA", &format!("https://a.com/#h={k}"), &format!("https://a.com/x#k={k}")] { assert!(parse_link(bad).is_err(), "{bad}") }
    }
}
