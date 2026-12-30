//! Who is in the room, and how they talk. The counterpart of web/mesh.js, message for message; web/PROTOCOL.md describes both.
//! Everyone meets on the program's socket, then each pair opens its own direct connection. From then on the socket may vanish:
//! members reach each other directly or through one another. Whatever doesn't come straight from its sender is signed by them
//! and sealed for the receiver. All of this runs on one thread: the owner feeds `take` and `tick`, and empties `events`.
use zeroize::Zeroize;
use crate::crypto::{b64, b64url, check_code, good_key, hmac, new_id, nonce, print_of, promise, random, same, unb64, Checker, Keys, Public, Sealer};
use crate::json::{parse, whole};
use crate::names::{clean, clean_name, fold};
use crate::pipe::{LaneEvents, LaneId, LaneMaker, Pipe, PipeRef};
use crate::relay::{Relay, Way};
use crate::quic::{Kind, Lanes};
use crate::socket::{Place, Socket};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const VER: u64 = 3; // members of different versions don't mix
const PART: usize = 60_000; // bytes per slice of a long message
const FULL: usize = 1 << 20; // wait when this much is queued on a connection
const GRACE: u64 = 4000; // out of reach this long means not here
const MOST: usize = 64_000_000; // bytes of unfinished messages kept per person
const PARTS: u64 = 1066; // slices in one message
const TRY: u64 = 15_000; // one attempt at a direct connection
const BACK: u64 = 10_000; // someone coming back waits this long for their old page to go
const WAITS: [u64; 7] = [0, 1000, 2000, 4000, 8000, 15_000, 30_000];
// Why the program closed our socket.
const SHUT: u16 = 4000;
const NEWER: u16 = 4001;
const OVER: u16 = 4002;
const WRONG: u16 = 4003;
const OTHER: &str = "This room was opened with another version of File Hole. Everyone needs the same one.";
const IMPOSTOR: &str = "This isn’t the room your link is for. Someone may be in between. Ask for a new link, some other way.";
const BAD: &str = "That didn’t work. Open the link again.";
const NOT_IN: &str = "You weren’t let in.";

/// What the owner's thread hands to `take`.
pub enum In {
    Socket(u64, crate::socket::In),
    Lane(String, u64, OnLane),
}
/// Takes them from any thread.
pub type Post = Arc<dyn Fn(In) + Send + Sync>;
pub enum OnLane { Signal(Value), Open(PipeRef), Data(Vec<u8>), Drained, Closed }

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Portal { pub state: String, pub url: String, pub err: String }

pub enum Event {
    /// The list, before being let in. `other`: this room can't be joined, and why.
    Names { names: Vec<(String, bool)>, stealth: bool, closed: bool, other: Option<String> },
    /// At the door, with the code to read out.
    Waiting { name: String, code: String },
    LetIn,
    Refused(String),
    People,
    Link,
    Msg(String, Value),
    Relay(String, Arc<Relay>),
    /// The link itself is wrong.
    NoGood,
    /// A newer page took our place, or we were taken off the list.
    Aside,
    Closed(String),
    // Host only
    Door { key: u64, name: String, code: String, expected: bool, taken: bool },
    /// Whoever waited under this key has gone or been dealt with.
    DoorGone(u64),
    Portal(Portal),
    /// "set", "none", or "short" when it was too short and nothing changed.
    Left { name: String, bye: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Someone { /// Stays the same for as long as it's provably the same person, whatever page or computer they're on. Someone new under an old name gets a new one.
    pub who: String, pub name: String, pub id: Option<String>, pub host: bool, pub checked: bool, pub hides: bool }

#[derive(Clone, Default)]
struct Entry { uid: u64, who: String, name: String, id: Option<String>, keys: Public, checked: bool, hides: bool, back: Option<[u8; 16]> }

struct Ticket { uid: u64, e: u64, bytes: [u8; 16], used: bool, was: String, knocks: u32, last_knock: u64 }

/// Someone on the socket who hasn't been let in. `key` is 0 until they've asked for a name and wait for an answer.
#[derive(Clone, Default)]
struct Waiting { key: u64, /// proved they're who had this place before
    proved: bool, id: String, name: String, keys: Public, hides: bool, e: Option<u64>, t: Option<u64>, was: String, expected: bool, knocks: u32, /// what they promised, our number, and theirs once they've shown it
    c: String, r: String, n: String }

struct Claim { int: u32, id: String, m: Value, back: String, until: u64 }
struct Wish { name: String, ticket: String, until: u64, asked: u32, n: String, c: String, /// the host's id, key and number: the first answer counts, and only that one
    pin: Option<[String; 3]> }
struct Early { at: u64, int: u32, from: String, e: Value }
struct Item { s: u64, parts: Vec<String> }

struct Peer {
    id: String, keys: Public, vk: Option<Checker>, key: Option<Arc<Sealer>>,
    sock: u32, here: bool, at: u64, left: bool, hidden: bool, sees: HashSet<String>,
    // the direct connection
    lane: Option<LaneId>, ch: Option<PipeRef>, g: String, tag: u64, down: bool, trying: bool, linked: bool, tries: usize, next: u64, held: VecDeque<(String, Vec<Value>)>,
    // messages to them
    run: String, seq: u64, q: VecDeque<Item>, sent: usize, part: usize, via: Option<Path>, heard: u64,
    // messages from them
    in_run: String, want: u64, parts: HashMap<u64, (u64, HashMap<u64, String>)>, kept: usize, count: u64,
}

/// One step: straight to someone, or over the socket.
#[derive(Clone, PartialEq, Debug)]
enum Step { Direct(u64), Socket(u32, u32) }
#[derive(Clone, PartialEq, Debug)]
enum Path { Near(Step), Via(String, Step) }

struct Replay { floor: u64, ids: HashSet<u64>, order: VecDeque<u64> }

struct Shutting { until: u64, half: u64, told: bool, quit: bool }

/// What each lane of ours calls back to.
struct OnMesh { pid: String, tag: u64, post: Post }
impl OnMesh { fn say(&self, m: OnLane) { (self.post)(In::Lane(self.pid.clone(), self.tag, m)) } }
impl LaneEvents for OnMesh {
    fn signal(&self, _: LaneId, s: Value) { self.say(OnLane::Signal(s)) }
    fn open(&self, _: LaneId, p: PipeRef) { self.say(OnLane::Open(p)) }
    fn data(&self, _: LaneId, f: Vec<u8>) { self.say(OnLane::Data(f)) }
    fn drained(&self, _: LaneId) { self.say(OnLane::Drained) }
    fn closed(&self, _: LaneId) { self.say(OnLane::Closed) }
}

pub struct Mesh {
    print: String, // of the host, at the end of its links
    pub events: VecDeque<Event>,
    pub id: String, pub name: String, pub host: bool, pub over: bool, pub admitted: bool,
    /// Host: codes are compared before anyone comes in.
    pub checking: bool,
    /// Host: the link stays open for those already in, and only them.
    pub closed_to_new: bool,
    pub hides: bool, pub stealth: bool,
    place: Place, post: Post, room: Vec<u8>, token: Vec<u8>, key: Sealer, keys: Keys, start: Instant,
    /// Barred while we hide.
    pub lanes: Arc<Lanes>,
    host_id: String, host_keys: Public, host_since: u64,
    list: Vec<Entry>, peers: BTreeMap<String, Peer>, relays: HashMap<(String, String), Arc<Relay>>, /// every channel anyone ever opened to us: a name works once
    used: HashSet<(String, String)>,
    /// On a relay: our own way past the door, and as the host, the one each person got.
    pass: String, passes: HashMap<String, String>,
    /// The host wants its link open. It can say so before there's a line, or while there isn't one.
    open: bool, asked: bool,
    leaving: HashMap<String, u64>,
    waiting: BTreeMap<u32, Waiting>, doors: HashMap<u32, String>, claims: Vec<Claim>, tickets: Vec<Ticket>, door_knocks: VecDeque<u64>, there: HashSet<u32>,
    replay: HashMap<String, Replay>, early: Vec<Early>, last_id: u64, last_uid: u64,
    // the socket: our number on it, the host's, which try it is, and when to try again
    door: String, int: u32, host_int: u32, on: bool, ws: Option<Arc<Socket>>, line: u64, answered: bool, tries: u32, refusals: u32, again: Option<u64>,
    v: u64, wish: Option<Wish>, closing: Option<(String, u64)>, told_people: Vec<Someone>, told_seen: (Vec<String>, Vec<String>),
    portal: Portal, shutting: Option<Shutting>, looking: bool, relook: bool, given_up: bool,
}

fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }
fn small(v: &Value) -> Option<u32> { whole(v).and_then(|n| u32::try_from(n).ok()) }
fn good_id(s: &str) -> bool { s.len() == 12 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') }
fn claim_text(door: &str, id: &str, name: &str, ticket: &str, keys: &Public, c: &str, back: &str, hides: bool) -> String {
    let mut a = vec![json!(door), json!(id), json!(name), json!(ticket), json!(keys.sign), json!(keys.seal), json!(c)];
    if !back.is_empty() { a.push(json!(format!("back:{back}"))) }
    if hides { a.push(json!(1)) }
    Value::Array(a).to_string()
}
fn keys_of(v: &Value) -> Public { Public { sign: text(&v["pub"]).into(), seal: text(&v["box"]).into() } }

/// Slices of at most PART characters as JavaScript counts them, never cutting one in half.
/// Cut between characters, no slice longer than PART.
fn slices(text: String) -> Vec<String> {
    if text.len() <= PART { return vec![text] }
    let (mut out, mut rest) = (vec![], text.as_str());
    while !rest.is_empty() { let mut n = PART.min(rest.len()); while !rest.is_char_boundary(n) { n -= 1 } out.push(rest[..n].to_string()); rest = &rest[n..] }
    out
}
/// Can the others take a message this long? One that they'd drop would hold up everything after it.
pub fn fits(m: &Value) -> bool { m.to_string().len() < PART / 2 * PARTS as usize }

impl Mesh {
    /// `token` makes us the host. `hides` and `stealth` can change until someone is let in, with `cover`.
    pub fn new(place: Place, room: Vec<u8>, token: Vec<u8>, hides: bool, stealth: bool, post: Post) -> Mesh {
        let (host, id) = (!token.is_empty(), new_id());
        let mut m = Mesh {
            events: VecDeque::new(), name: String::new(), host, over: false, admitted: host, checking: true, closed_to_new: false, hides: hides || stealth, stealth,
            place, post, key: Sealer::new(&room, b"", "mesh"), room, token, keys: Keys::new(), start: Instant::now(), lanes: Arc::new(Lanes::new()),
            host_id: if host { id.clone() } else { String::new() }, id, host_keys: Public::default(), host_since: 0,
            list: vec![], peers: BTreeMap::new(), relays: HashMap::new(), used: HashSet::new(), pass: String::new(), passes: HashMap::new(), open: false, asked: false, leaving: HashMap::new(), waiting: BTreeMap::new(), doors: HashMap::new(), claims: vec![], tickets: vec![], door_knocks: VecDeque::new(), there: HashSet::new(),
            replay: HashMap::new(), early: vec![], last_id: 0, last_uid: 0,
            door: String::new(), int: 0, host_int: 0, on: false, ws: None, line: 0, answered: false, tries: 0, refusals: 0, again: None,
            print: String::new(), v: 0, wish: None, closing: None, told_people: vec![], told_seen: Default::default(), portal: Portal { state: "shut".into(), ..Default::default() },
            shutting: None, looking: false, relook: false, given_up: false,
        };
        if host { m.print = print_of(&m.keys.public.sign) }
        m.lanes.bar(m.hides);
        m.connect();
        m
    }

    /// Milliseconds since we began, with some to spare so that "a while ago" is never below zero.
    fn now(&self) -> u64 { self.start.elapsed().as_millis() as u64 + 100_000 }
    fn uid(&mut self) -> u64 { self.last_uid += 1; self.last_uid }
    fn emit(&mut self, e: Event) { self.events.push_back(e) }

    // ---- the program's socket ----

    fn connect(&mut self) {
        if self.over { return }
        self.line += 1; self.answered = false; self.asked = false; self.again = None;
        let (line, post) = (self.line, self.post.clone());
        self.ws = Some(Socket::connect(self.place.clone(), move |m| post(In::Socket(line, m))));
    }

    fn retry(&mut self) {
        let most = if self.admitted && self.place.room.is_some() { 60 } else { 6 };
        if self.over || self.given_up || (!self.host && self.tries > most) { self.given_up = true; return }
        self.again = Some(self.now() + (500u64 << self.tries.min(10)).min(if self.host { 5000 } else { 30_000 }));
        self.tries += 1;
    }

    /// The program itself has gone: no more trying to reach it.
    pub fn give_up(&mut self) { self.given_up = true; self.again = None }
    /// No line to the program, and none will be tried.
    pub fn cut_off(&self) -> bool { !self.on && self.given_up }

    /// Something happened. `tick` has to be called now and then too.
    pub fn take(&mut self, m: In) {
        if self.over { return }
        match m {
            In::Socket(line, _) if line != self.line => {}
            In::Socket(_, crate::socket::In::Text(t)) => { let size = t.len(); if let Some(m) = parse(&t) { self.on_text(m, size) } }
            In::Socket(_, crate::socket::In::Binary(b)) => self.on_binary(&b),
            In::Socket(_, crate::socket::In::Closed(code)) => self.on_hang_up(code),
            In::Lane(pid, tag, m) => self.on_lane(&pid, tag, m),
        }
    }

    fn on_text(&mut self, m: Value, size: usize) {
        if let Some(n) = m["n"].as_str().filter(|_| !self.answered) {
            self.answered = true;
            if self.place.room.is_some() {
                let a = self.prove(n);
                if let Some(w) = &self.ws { w.text(a.to_string()) }
                // Better to ask the relay how we look from outside than one more company — unless hiding or using Tor.
                if !self.hides && self.place.tor.is_none() {
                    if let Some(p) = m["stun"].as_u64().and_then(|p| u16::try_from(p).ok()) { self.lanes.near(&self.place.host, p) }
                }
                return;
            }
            let mut a = json!({ "a": b64(&hmac(&self.room, &format!("door|{n}"))) });
            if self.host { a["h"] = b64(&hmac(&self.token, &format!("host|{n}"))).into() }
            if let Some(w) = &self.ws { w.text(a.to_string()) }
            return;
        }
        if m.get("from").is_none() { return self.on_server(&m) }
        let Some(int) = small(&m["from"]) else { return };
        let Some(o) = m["d"].as_str().and_then(unb64).and_then(|u| self.key.open(&u, "")).and_then(|u| parse(std::str::from_utf8(&u).ok()?)) else { return };
        if o["m"]["t"].is_string() { self.on_sealed(int, &o, size) }
    }

    /// For a relay. It never gets the room's key, only another made from it, which proves that we have the link and opens nothing.
    fn prove(&self, n: &str) -> Value {
        let door = hmac(&self.room, "relay door");
        let mut a = json!({ "a": b64url(&hmac(&door, &format!("door|{n}"))) });
        if self.host {
            a["h"] = b64url(&hmac(&self.token, &format!("host|{n}"))).into();
            // In case it doesn't have the room: it's new, or the relay was restarted.
            a["make"] = json!({ "door": b64url(&door), "token": b64url(&self.token), "open": self.open, "passes": self.passes.values().collect::<Vec<_>>() });
        } else if !self.pass.is_empty() { a["pass"] = self.pass.as_str().into() }
        a
    }
    /// Lets someone past the relay's door, so they hear of the others and can reach them.
    fn let_past(&mut self, int: u32, id: &str) {
        if self.place.room.is_none() { return }
        let new = b64url(&random::<18>());
        self.cmd(json!({ "cmd": "let", "id": int, "pass": new }));
        if let Some(old) = self.passes.insert(id.into(), new) { self.cmd(json!({ "cmd": "drop", "pass": old })) }
    }

    fn on_hang_up(&mut self, code: u16) {
        let was = self.on;
        self.on = false; self.int = 0; self.host_int = 0;
        self.there.clear(); self.doors.clear(); self.claims.clear(); self.door.clear();
        for w in std::mem::take(&mut self.waiting).into_values() { if w.key != 0 { self.emit(Event::DoorGone(w.key)) } }
        self.used.clear();
        for r in std::mem::take(&mut self.relays).into_values() { r.end() }
        if self.host && code == NEWER { return self.step_aside() }
        if !self.host && code == OVER { return self.program_over() }
        if was { self.look() } else {
            if self.answered && code != SHUT { self.refusals += 1 }
            if code == WRONG || self.refusals >= 2 { return self.cut() }
        }
        // Once the portal is shut its address is gone for good. A relay's stays.
        if code != SHUT || !self.admitted || self.place.room.is_some() { self.retry() }
    }

    fn cut(&mut self) { self.end(); self.emit(Event::NoGood) }
    fn program_over(&mut self) { if self.admitted { let by = self.name_of(&self.host_id); self.finish(by) } else { self.cut() } }

    fn on_server(&mut self, m: &Value) {
        if m["over"] == true && !self.host { return self.program_over() }
        if let (Some(id), Some(peers)) = (small(&m["id"]), m["peers"].as_array()) {
            self.on = true; self.int = id; self.host_int = small(&m["host"]).unwrap_or(0); self.tries = 0; self.refusals = 0; self.door.clear();
            self.there = peers.iter().filter_map(small).filter(|i| *i != id).collect();
            if !self.host && self.admitted { for p in self.ids() { self.say(&p, &json!({ "t": "!sock", "n": id })) } }
            self.greet_host();
        } else if let Some(h) = small(&m["host"]).filter(|h| *h != self.host_int) { self.host_int = h; self.door.clear(); self.greet_host() }
        if let Some(n) = small(&m["came"]).filter(|n| *n != 0) { self.there.insert(n); }
        if let Some(n) = small(&m["gone"]).filter(|n| *n != 0) {
            self.there.remove(&n); self.doors.remove(&n); self.claims.retain(|c| c.int != n);
            self.not_waiting(n);
            if n == self.host_int { self.host_int = 0 }
            if let Some(p) = self.by_socket(n) { self.end_relays(&p) }
        }
        if let Some(p) = m["pass"].as_str().filter(|p| p.len() <= 40 && self.place.room.is_some()) { self.pass = p.into() }
        if self.host {
            if let Some(mut s) = m["portal"].as_str() {
                // The first word on a new line: is that still what we want?
                if !std::mem::replace(&mut self.asked, true) && self.open != matches!(s, "open" | "opening") { self.cmd(json!({ "cmd": "portal", "open": self.open })); if self.open { s = "opening" } }
                self.portal = Portal { state: s.into(), url: if self.place.room.is_some() { self.place.url() } else { text(&m["url"]).into() }, err: text(&m["err"]).into() };
                self.emit(Event::Portal(self.portal.clone()));
            }
            if m["bye"] == true { self.shut_room(500, false) }
        }
        self.look()
    }

    fn not_waiting(&mut self, int: u32) { if let Some(w) = self.waiting.remove(&int) { if w.key != 0 { self.emit(Event::DoorGone(w.key)) } } }
    fn by_socket(&self, int: u32) -> Option<String> { self.peers.values().find(|p| p.sock == int).map(|p| p.id.clone()) }
    fn ids(&self) -> Vec<String> { self.peers.keys().cloned().collect() }

    /// With the room's key only: enough for the door, and as a cover against the address provider.
    fn seal(&self, int: u32, to: &str, m: &Value) {
        let Some(w) = self.ws.as_ref().filter(|_| self.on) else { return };
        let d = self.key.seal(json!({ "from": self.id, "to": to, "m": m }).to_string().as_bytes(), "");
        w.text(json!({ "to": int, "d": b64(&d) }).to_string());
    }

    /// Signed by us and readable only by them. kind says how it travels: '!w' over the socket, '!p' through another page.
    fn wrap(&mut self, kind: &str, pid: &str, o: &Value) -> Option<Value> {
        let clock = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) * 1000;
        self.last_id = clock.max(self.last_id + 1);
        let m = b64(&self.peers.get(pid)?.key.as_ref()?.seal(o.to_string().as_bytes(), ""));
        let s = self.keys.sign(kind, &json!([self.id, pid, self.last_id, m]).to_string());
        Some(json!({ "t": kind, "from": self.id, "to": pid, "id": self.last_id, "m": m, "s": s }))
    }

    /// The message inside, or None if it isn't really from them, isn't for us, or was here before.
    fn unwrap(&mut self, kind: &str, pid: &str, e: &Value) -> Option<Value> {
        let (id, m) = (whole(&e["id"])?, e["m"].as_str().filter(|m| m.len() <= 1_000_000)?);
        if e["t"] != kind || e["from"] != pid || e["to"] != self.id.as_str() { return None }
        let p = self.peers.get(pid)?;
        if !p.vk.as_ref()?.ok(kind, &json!([pid, self.id, id, m]).to_string(), text(&e["s"])) { return None }
        let r = self.replay.entry(pid.into()).or_insert_with(|| Replay { floor: 0, ids: HashSet::new(), order: VecDeque::new() });
        if id <= r.floor || !r.ids.insert(id) { return None }
        r.order.push_back(id);
        if r.order.len() > 4096 { if let Some(first) = r.order.pop_front() { r.ids.remove(&first); r.floor = r.floor.max(first) } }
        let o = parse(std::str::from_utf8(&p.key.as_ref()?.open(&unb64(m)?, "")?).ok()?)?;
        o["t"].is_string().then_some(o)
    }

    fn greet_host(&self) { if !self.host && self.host_int != 0 { self.seal(self.host_int, "", &json!({ "t": "!hi" })) } }

    /// Ask to be let in, proving we hold our key. door is the host's fresh word for this socket.
    fn send_claim(&mut self) {
        let (name, ticket) = match &self.wish { Some(w) => (w.name.clone(), w.ticket.clone()), None if self.admitted => (self.name.clone(), String::new()), None => return };
        if self.door.is_empty() || self.host_int == 0 { return }
        let k = &self.keys.public;
        let n = nonce();
        let c = promise(&n, &k.sign, &self.id);
        let s = self.keys.sign("claim", &claim_text(&self.door, &self.id, &name, &ticket, k, &c, "", self.hides));
        // A new number each time, and the old answer no longer counts. Someone who keeps making us ask again gets no further.
        if let Some(w) = &mut self.wish {
            w.asked += 1;
            if w.asked > 20 { self.wish = None; return self.emit(Event::Refused("Something keeps getting in the way. Ask for a new link.".into())) }
            (w.n, w.c, w.pin) = (n, c.clone(), None);
        }
        let mut m = json!({ "c": c, "t": "!claim", "ver": VER, "name": name, "ticket": ticket, "pub": k.sign, "box": k.seal, "s": s });
        if self.hides { m["hides"] = 1.into() }
        self.seal(self.host_int, "", &m)
    }

    fn on_sealed(&mut self, int: u32, o: &Value, size: usize) {
        let (from, to, m) = (text(&o["from"]).to_string(), text(&o["to"]), &o["m"]);
        if !to.is_empty() && to != self.id { return }
        let t = text(&m["t"]);
        if t == "!w" { // from someone already in the room
            if !self.peers.contains_key(&from) { if (self.admitted || self.wish.is_some()) && size < 100_000 { self.hold(int, from, m.clone()) } return }
            let Some(o) = self.unwrap("!w", &from, m) else { return };
            if self.peers[&from].sock != int { // now proven
                if let Some(q) = self.by_socket(int).and_then(|q| self.peers.get_mut(&q)) { q.sock = 0 }
                if let Some(p) = self.peers.get_mut(&from) { p.sock = int }
            }
            return self.hear(&from, o);
        }
        if self.host {
            if t == "!hi" {
                let door = self.doors.entry(int).or_insert_with(|| new_id() + &new_id()).clone();
                self.waiting.entry(int).or_insert_with(|| Waiting { id: from.clone(), ..Default::default() });
                let mut g = self.greeting();
                g["door"] = door.into();
                self.seal(int, &from, &g);
            } else if t == "!claim" { self.on_claim(int, from, m.clone(), None) } else if t == "!open" { self.on_open(int, &from, text(&m["n"])) }
        } else if int == self.host_int { self.on_host(t, m) } // the program vouches for this socket
    }

    /// What the host says at the door.
    fn on_host(&mut self, t: &str, m: &Value) {
        match t {
            "!names" => {
                let mut names = vec![];
                let mut other = None;
                if m["ver"] != VER {
                    self.wish = None;
                    other = Some(OTHER.into());
                } else {
                    if m["stealth"] == true { self.hide() } // before anything could connect to anyone
                    names = m["names"].as_array().into_iter().flatten().take(500).map(|n| (clean_name(text(&n["name"])), n["here"] == true)).filter(|n| !n.0.is_empty()).collect();
                }
                let fine = other.is_none();
                if !self.admitted { self.emit(Event::Names { names, stealth: m["stealth"] == true, closed: m["closed"] == true, other }) }
                if let Some(d) = m["door"].as_str().filter(|_| fine) { self.door = d.into(); self.send_claim() }
            }
            "!in" => self.let_in(m),
            "!wait" => {
                let Some(w) = &mut self.wish else { return };
                let pin = [&m["host"], &m["pub"], &m["r"]].map(|v| text(v).to_string());
                if m["c"] != w.c.as_str() || pin.iter().any(|x| x.is_empty() || x.len() > 100) { return } // about something we asked earlier
                let (n, first) = (w.n.clone(), w.pin.is_none());
                if w.pin.as_ref().is_some_and(|p| *p != pin) { return }
                w.pin = Some(pin.clone());
                if first && !self.print.is_empty() && print_of(&pin[1]) != self.print { self.wish = None; return self.emit(Event::Refused(IMPOSTOR.into())) }
                if first { self.seal(self.host_int, "", &json!({ "t": "!open", "n": n })) }
                let code = check_code(&pin[1], &self.keys.public.sign, &pin[0], &self.id, &pin[2], &n);
                self.emit(Event::Waiting { name: clean_name(text(&m["name"])), code });
            }
            "!no" => {
                if self.wish.take().is_some() { self.emit(Event::Refused(clean(text(&m["why"])).chars().take(200).collect())) } else if self.admitted { self.step_aside() }
            }
            _ => {}
        }
    }

    /// Someone the host has let in, but whose news hasn't reached us yet.
    fn hold(&mut self, int: u32, from: String, e: Value) {
        if self.early.len() < 300 && self.early.iter().filter(|o| o.from == from).count() < 40 { let at = self.now(); self.early.push(Early { at, int, from, e }) }
    }

    fn on_binary(&mut self, b: &[u8]) {
        let Some((int, rest)) = b.split_first_chunk::<4>() else { return };
        let Some(pid) = self.by_socket(u32::from_be_bytes(*int)) else { return };
        let Some(u) = self.peers[&pid].key.as_ref().and_then(|k| k.open(rest, &format!("{pid}>{}", self.id))) else { return };
        let (Some((kind, u)), Some(cid)) = (u.split_first(), u.get(1..10).and_then(|c| <[u8; 9]>::try_from(c).ok())) else { return };
        let k = (pid.clone(), b64url(&cid));
        if *kind != 0 {
            let Some(r) = self.relays.get(&k).cloned() else { return };
            r.hear(*kind, &u[9..]);
            if !r.open() { self.relays.remove(&k); }
            return;
        }
        if u.len() != 9 || self.relays.contains_key(&k) || self.relays.len() > 200 || self.used.len() > 50_000 || !self.used.insert(k.clone()) { return }
        let Some(way) = self.way(&pid) else { return };
        let r = Relay::from(cid, way);
        self.relays.insert(k, r.clone());
        self.emit(Event::Relay(pid, r));
    }

    // ---- who is here ----

    pub fn people(&self) -> Vec<Someone> {
        self.list.iter().map(|e| Someone { who: e.who.clone(),
            name: e.name.clone(), id: e.id.clone().filter(|id| *id == self.id || self.peers.get(id).is_some_and(|p| p.here)),
            host: e.id.as_ref() == Some(&self.host_id), checked: e.checked, hides: e.hides,
        }).collect()
    }
    fn greeting(&self) -> Value {
        let names: Vec<_> = self.people().iter().map(|p| json!({ "name": p.name, "here": p.id.is_some() })).collect();
        let mut m = json!({ "t": "!names", "ver": VER, "names": names });
        if self.stealth { m["stealth"] = true.into() }
        if self.closed_to_new { m["closed"] = true.into() }
        m
    }
    pub fn name_of(&self, id: &str) -> String { self.list.iter().find(|e| e.id.as_deref() == Some(id)).map_or(String::new(), |e| e.name.clone()) }
    fn find(&self, name: &str) -> Option<usize> { let n = fold(name); self.list.iter().position(|e| fold(&e.name) == n) }
    fn at(&self, uid: u64) -> Option<usize> { self.list.iter().position(|e| e.uid == uid) }
    fn is_me(&self, at: usize) -> bool { self.list[at].id.as_ref() == Some(&self.id) }
    pub fn host_gone(&self) -> bool { !self.host && !self.peers.get(&self.host_id).is_some_and(|p| p.here) }
    /// Nobody connects straight to or from someone who hides.
    pub fn hidden(&self, id: &str) -> bool { self.hides || self.peers.get(id).is_some_and(|p| p.hidden) }
    pub fn any_hides(&self) -> bool { self.list.iter().any(|e| e.id.is_some() && e.hides) }

    fn enlist(&mut self, name: String) -> usize { let uid = self.uid(); self.list.push(Entry { uid, name, ..Default::default() }); self.list.len() - 1 }
    pub fn add_name(&mut self, name: &str) -> bool {
        let name = clean_name(name);
        if self.over || name.is_empty() || self.find(&name).is_some() { return false }
        self.enlist(name);
        self.changed();
        true
    }
    /// Takes the name off the list, and the page with it if there is one.
    pub fn kick(&mut self, name: &str) {
        let Some(at) = self.find(name).filter(|at| !self.is_me(*at)) else { return };
        let e = self.list.remove(at);
        self.tickets.retain(|t| t.e != e.uid);
        if let Some(id) = e.id { self.oust(&id) }
        self.changed();
    }
    /// The host's own name.
    pub fn me(&mut self, name: &str) {
        let name = clean_name(name);
        if name.is_empty() || !self.host || self.over { return }
        for e in &mut self.list { if e.id.as_ref() == Some(&self.id) { e.id = None } }
        let at = match self.find(&name) { Some(at) => at, None => self.enlist(name) };
        if let Some(id) = self.list[at].id.clone() { self.oust(&id) }
        let e = &mut self.list[at];
        e.who = new_id();
        (e.id, e.keys, e.checked, e.hides, e.back) = (Some(self.id.clone()), Public::default(), false, self.hides, None);
        self.name = e.name.clone();
        self.changed();
    }

    /// Tell a page it's no longer in the room, giving the message a moment to leave.
    fn oust(&mut self, id: &str) {
        if !self.peers.contains_key(id) { return }
        self.leaving.insert(id.into(), self.now() + 1500);
        self.order(json!({ "t": "out", "id": id }), &[id.into()]);
    }

    /// The same person under another name. False if the name is in use or empty.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let (name, Some(at)) = (clean_name(to), self.find(from)) else { return false };
        if !self.host || self.over || name.is_empty() || self.find(&name).is_some_and(|o| o != at) { return false }
        self.list[at].name = name.clone();
        let uid = self.list[at].uid;
        if self.is_me(at) { self.name = name.clone() }
        self.changed();
        let mut tell = vec![];
        for (int, w) in &mut self.waiting { if w.e == Some(uid) { w.name = name.clone(); tell.push((*int, w.clone())) } }
        for (int, w) in tell { self.tell_wait(int, &w) }
        true
    }

    /// One person's own link, good for one page. A fresh one kills the old one. Without a name: the general link.
    /// None for the host, for someone not on the list, or while the link isn't open.
    pub fn link_for(&mut self, name: &str, fresh: bool) -> Option<String> {
        if !self.host || self.over || self.portal.state != "open" { return None }
        let door = self.place.door.as_ref().map_or(String::new(), |d| format!("&d={d}"));
        let base = format!("{}#k={}{door}", if self.place.room.is_some() { self.portal.url.clone() } else { format!("{}/", self.portal.url.trim_end_matches('/')) }, b64url(&self.room));
        if name.is_empty() { return Some(format!("{base}&p={}", self.print)) }
        let at = self.find(name).filter(|at| !self.is_me(*at))?;
        let e = self.list[at].uid;
        if fresh { self.tickets.retain(|t| t.e != e) }
        if !self.tickets.iter().any(|t| t.e == e) {
            let uid = self.uid();
            self.tickets.push(Ticket { uid, e, bytes: random(), used: false, was: self.list[at].keys.sign.clone(), knocks: 0, last_knock: 0 });
        }
        let t = self.tickets.iter().rfind(|t| t.e == e)?;
        Some(format!("{base}&t={}&p={}", b64url(&t.bytes), self.print))
    }

    fn tor_only(&self) -> bool { self.place.room.is_some() && self.place.tor.is_some() }
    /// Hide, or hide everyone (stealth). Only while nobody has been let in yet. Says whether it did.
    pub fn cover(&mut self, hides: bool, stealth: bool) -> bool {
        if !self.peers.is_empty() || (!self.host && self.admitted) { return false }
        // Going to a relay through Tor and then straight to the others would give the address away after all.
        self.hides = hides || stealth || self.tor_only(); self.stealth = stealth;
        self.lanes.bar(self.hides);
        for e in &mut self.list { if e.id.as_ref() == Some(&self.id) { e.hides = self.hides } }
        true
    }

    /// The host hides everyone.
    fn hide(&mut self) { if !(self.hides && self.stealth) { self.hides = true; self.stealth = true; self.lanes.bar(true) } }

    fn changed(&mut self) {
        self.sync(false); self.publish();
        // Without checking, someone waiting whose name is now on the list may come in. Never for a name that was already someone's.
        if self.checking || self.closed_to_new { return }
        for (int, w) in self.waiting.clone() {
            if w.name.is_empty() || w.e.is_some() || !w.was.is_empty() { continue }
            if let Some(at) = self.find(&w.name).filter(|at| self.free(*at)) { self.admit(int, w, at, false) }
        }
    }

    /// Once someone has used a name it's theirs, here or away. Anyone else has to be approved.
    fn free(&self, at: usize) -> bool { self.list[at].id.is_none() && self.list[at].keys.sign.is_empty() }

    fn state(&self) -> Value {
        let mut socks = serde_json::Map::new();
        for p in self.list.iter().filter_map(|e| self.peers.get(e.id.as_ref()?)) { if p.sock != 0 && self.there.contains(&p.sock) { socks.insert(p.id.clone(), p.sock.into()); } }
        let list: Vec<_> = self.list.iter().map(|e| json!({ "who": e.who, "name": e.name, "id": e.id, "pub": e.keys.sign, "box": e.keys.seal, "checked": e.checked, "hides": e.hides })).collect();
        json!({ "host": self.id, "keys": { "pub": self.keys.public.sign, "box": self.keys.public.seal }, "list": list, "stealth": self.stealth, "socks": socks })
    }

    /// The host signs what only the host may say, so others can pass it on but not make it up.
    fn order(&mut self, mut o: Value, to: &[String]) {
        self.v += 1;
        o["v"] = self.v.into();
        let d = o.to_string();
        let m = json!({ "t": "!host", "s": self.keys.sign("order", &d), "d": d });
        for p in to { self.say(p, &m) }
    }
    fn publish(&mut self) {
        if !self.host || self.over { return }
        let mut o = self.state();
        o["t"] = "list".into();
        let to: Vec<_> = self.ids().into_iter().filter(|p| !self.leaving.contains_key(p)).collect();
        self.order(o, &to)
    }

    fn no(&self, int: u32, id: &str, why: &str) { self.seal(int, id, &json!({ "t": "!no", "why": why })) }

    /// Is this claim well made, signed, and not using anybody else's id or key?
    fn sound(&self, int: u32, id: &str, m: &Value, keys: &Public) -> bool {
        let (Some(door), Some(back)) = (self.doors.get(&int), m.get("back").map_or(Some(""), Value::as_str)) else { return false };
        let hides = m["hides"] == 1;
        if !good_id(id) || !["name", "ticket", "pub", "box", "c"].iter().all(|k| m[*k].is_string()) || !(hides || m.get("hides").is_none()) { return false }
        let signed = claim_text(door, id, text(&m["name"]), text(&m["ticket"]), keys, text(&m["c"]), back, hides);
        Checker::new(&keys.sign).is_some_and(|c| c.ok("claim", &signed, text(&m["s"]))) && good_key(&keys.seal)
            && id != self.id && keys.sign != self.keys.public.sign && self.peers.get(id).is_none_or(|p| p.keys.sign == keys.sign)
            && !self.list.iter().any(|o| o.id.is_some() && (o.id.as_deref() == Some(id)) != (o.keys.sign == keys.sign))
    }

    /// Someone asks to come in. `back`: they said they'd been here before, and this is what came of that:
    /// their place in the list, or the name that word was for, "" if none.
    fn on_claim(&mut self, int: u32, id: String, m: Value, back: Option<Result<usize, String>>) {
        if !self.there.contains(&int) { return }
        let (keys, hides, mut name) = (keys_of(&m), m["hides"] == 1, text(&m["name"]).to_string());
        if back.is_none() {
            if m["ver"] != VER { return self.no(int, &id, OTHER) }
            if !self.sound(int, &id, &m, &keys) { return self.no(int, &id, BAD) }
            if self.stealth && !hides { return self.no(int, &id, "This room hides addresses. Open the link again.") }
        }
        let known = back.as_ref().map_or_else(|| self.list.iter().position(|o| o.keys.sign == keys.sign), |b| b.as_ref().ok().copied());
        if let Some(at) = known { // the same page back again, or the same person on a new one
            let checked = self.list[at].checked;
            return self.admit(int, Waiting { proved: true, id, keys, hides, ..Default::default() }, at, checked);
        }
        match back {
            Some(Err(was)) if was.is_empty() => return self.no(int, &id, "This page can’t come back by itself. Open your link again."),
            Some(Err(was)) => name = was,
            _ => {
                let word = text(&m["back"]).to_string();
                if !word.is_empty() {
                    if self.claims.len() < 100 && !self.claims.iter().any(|c| c.int == int) { let until = self.now() + BACK; self.claims.push(Claim { int, id, back: word, m, until }) }
                    return self.come_back();
                }
            }
        }
        if self.closed_to_new { return self.no(int, &id, "The room isn’t taking anyone new.") }
        let mut t = None;
        if !text(&m["ticket"]).is_empty() {
            let given = unb64(text(&m["ticket"])).unwrap_or_default();
            // Every ticket is looked at in full, so the time taken tells nothing.
            for (k, x) in self.tickets.iter().enumerate() { if same(&given, &x.bytes) { t = Some(k) } }
            if t.is_none() { return self.no(int, &id, "This link doesn’t work any more. Ask for a new one.") }
        }
        let e = match t { Some(k) => self.at(self.tickets[k].e), None => self.find(&name) };
        let name = e.map_or_else(|| clean_name(&name), |at| self.list[at].name.clone());
        if name.is_empty() { return self.no(int, &id, "Pick a name first.") }
        if e.is_some_and(|at| self.is_me(at)) { return self.no(int, &id, "That’s the person who opened this room. Pick another name.") }
        // Expected: on the list, and nobody has had that name since the list or the ticket was made.
        let was = e.map_or(String::new(), |at| self.list[at].keys.sign.clone());
        let here = e.and_then(|at| self.list[at].id.as_ref()).and_then(|id| self.peers.get(id)).is_some_and(|p| p.here);
        let expected = e.is_some_and(|at| match t { Some(k) => !self.tickets[k].used && was == self.tickets[k].was && !here, None => self.free(at) });
        let knocks = self.waiting.get(&int).map_or(0, |w| w.knocks) + 1;
        let w = Waiting { key: 0, proved: false, c: text(&m["c"]).into(), r: nonce(), n: String::new(), id, name, keys, hides, e: e.map(|at| self.list[at].uid), t: t.map(|k| self.tickets[k].uid), was, expected, knocks };
        if let (true, false, Some(at)) = (expected, self.checking, e) { return self.admit(int, w, at, false) }
        if knocks > 10 { return self.no(int, &w.id, "That’s enough tries for now.") }
        let now = self.now();
        if let Some(k) = t {
            let tk = &mut self.tickets[k];
            if tk.knocks >= 5 { return self.no(int, &w.id, "That’s enough tries for now.") }
            if tk.last_knock != 0 && now.saturating_sub(tk.last_knock) < 1000 { return self.no(int, &w.id, "Wait a moment before trying again.") }
            tk.knocks += 1;
            tk.last_knock = now;
        }
        while self.door_knocks.front().is_some_and(|&ts| now.saturating_sub(ts) >= 10_000) { self.door_knocks.pop_front(); }
        if self.door_knocks.len() >= 20 { return self.no(int, &w.id, "Too many people knocking at once. Wait a moment.") }
        self.door_knocks.push_back(now);
        self.ask(int, w)
    }

    /// Those who were in here before, on a new page, once their old one has gone.
    fn come_back(&mut self) {
        let now = self.now();
        for c in std::mem::take(&mut self.claims) {
            let word = unb64(&c.back).unwrap_or_default();
            let mut found = None;
            for (at, e) in self.list.iter().enumerate() { if e.back.is_some_and(|b| same(&b, &word)) { found = Some(at) } }
            let Some(at) = found else { self.on_claim(c.int, c.id, c.m, Some(Err(String::new()))); continue };
            let old = self.list[at].id.clone();
            if !old.is_some_and(|id| self.route(&id, false).is_some()) { self.on_claim(c.int, c.id, c.m, Some(Ok(at))) }
            else if now > c.until { let name = self.list[at].name.clone(); self.on_claim(c.int, c.id, c.m, Some(Err(name))) }
            else { self.claims.push(c) }
        }
    }

    /// Someone waits outside until the host decides.
    fn ask(&mut self, int: u32, mut w: Waiting) {
        self.not_waiting(int);
        if w.n.is_empty() { self.tell_wait(int, &w); self.waiting.insert(int, w); return }
        w.key = self.uid();
        let code = check_code(&self.keys.public.sign, &w.keys.sign, &self.id, &w.id, &w.r, &w.n);
        self.emit(Event::Door { key: w.key, name: w.name.clone(), code, expected: w.expected, taken: !w.was.is_empty() });
        self.waiting.insert(int, w);
    }
    fn tell_wait(&self, int: u32, w: &Waiting) { self.seal(int, &w.id, &json!({ "t": "!wait", "name": w.name, "host": self.id, "pub": self.keys.public.sign, "r": w.r, "c": w.c })) }

    /// They show the number they promised. Only now is there a code, and only now is the host asked.
    fn on_open(&mut self, int: u32, id: &str, n: &str) {
        let Some(w) = self.waiting.get(&int).filter(|w| !w.c.is_empty() && w.n.is_empty() && w.id == id) else { return };
        if n.is_empty() || n.len() > 100 || promise(n, &w.keys.sign, &w.id) != w.c { return }
        let mut w = w.clone();
        w.n = n.into();
        self.ask(int, w)
    }

    fn at_door(&self, key: u64) -> Option<(u32, Waiting)> { self.waiting.iter().find(|(_, w)| w.key == key && key != 0).map(|(i, w)| (*i, w.clone())) }

    pub fn allow(&mut self, key: u64) {
        let Some((int, mut w)) = self.at_door(key) else { return };
        let at = w.e.and_then(|e| self.at(e)).or_else(|| self.find(&w.name));
        if at.is_some_and(|at| self.is_me(at)) { self.not_waiting(int); return self.no(int, &w.id, NOT_IN) }
        let now = at.map_or(String::new(), |at| self.list[at].keys.sign.clone());
        // Someone else got the name since. That's a different question, so ask it.
        if now != w.was { w.e = at.map(|at| self.list[at].uid); w.was = now; w.expected = false; return self.ask(int, w) }
        let at = match at { Some(at) => at, None => self.enlist(w.name.clone()) };
        self.admit(int, w, at, self.checking);
    }

    pub fn deny(&mut self, key: u64) {
        let Some((int, w)) = self.at_door(key) else { return };
        self.tickets.retain(|t| Some(t.uid) != w.t);
        self.not_waiting(int);
        self.no(int, &w.id, NOT_IN);
        self.waiting.insert(int, Waiting { id: w.id, knocks: w.knocks, ..Default::default() });
    }

    fn admit(&mut self, int: u32, w: Waiting, at: usize, checked: bool) {
        if !self.there.contains(&int) { return }
        if let Some(old) = self.list[at].id.clone().filter(|o| *o != w.id) { self.oust(&old) }
        for t in &mut self.tickets { if Some(t.uid) == w.t { t.used = true } }
        let back = random(); // a fresh way back every time
        let e = &mut self.list[at];
        if !w.proved || e.who.is_empty() { e.who = new_id() }
        (e.id, e.keys, e.checked, e.hides, e.back) = (Some(w.id.clone()), w.keys, checked, w.hides, Some(back));
        let name = e.name.clone();
        self.leaving.remove(&w.id);
        self.not_waiting(int);
        self.sync(true);
        if let Some(q) = self.by_socket(int).filter(|q| *q != w.id).and_then(|q| self.peers.get_mut(&q)) { q.sock = 0 }
        let Some(p) = self.peers.get_mut(&w.id) else { return };
        p.sock = int; p.left = false;
        self.let_past(int, &w.id);
        let mut m = self.state();
        (m["name"], m["back"], m["v"]) = (name.into(), b64url(&back).into(), self.v.into());
        // Signed for this page at this door, by the key that the code and the link vouch for.
        let d = m.to_string();
        let s = self.keys.sign("in", &[self.doors.get(&int).map_or("", |d| d), &w.id, &d].join("|"));
        self.seal(int, &w.id, &json!({ "t": "!in", "d": d, "s": s }));
        self.publish();
        self.look();
    }

    /// Guest: ask to be let in. With a ticket the host knows the name, so it may be empty. Ends in LetIn or Refused.
    /// Which host the link was from, if it says. Anyone else is turned away.
    pub fn expect(&mut self, print: &str) { if !self.host { self.print = print.into() } }

    pub fn claim(&mut self, name: &str, ticket: &str) {
        if self.over || self.host { return }
        self.wish = Some(Wish { name: clean_name(name), ticket: ticket.into(), until: self.now() + if self.at_the_hosts() { 60_000 } else { 8000 }, asked: 0, n: String::new(), c: String::new(), pin: None });
        self.send_claim();
    }

    fn let_in(&mut self, m: &Value) {
        let (d, s) = (text(&m["d"]), text(&m["s"]));
        let Ok(m) = serde_json::from_str::<Value>(d) else { return };
        let m = &m;
        let (host, public) = (text(&m["host"]), text(&m["keys"]["pub"]));
        if host.is_empty() || !m["list"].is_array() || !Checker::new(public).is_some_and(|c| c.ok("in", &[self.door.as_str(), &self.id, d].join("|"), s)) { return }
        // Whoever says we're in has to be who the link is from, and who we compared the code with.
        let pin = self.wish.as_ref().and_then(|w| w.pin.as_ref());
        if (!self.print.is_empty() && print_of(public) != self.print) || pin.is_some_and(|p| p[0] != host || p[1] != public) {
            if self.wish.take().is_some() { self.emit(Event::Refused(IMPOSTOR.into())) }
            return
        }
        if pin.is_some() { self.print = print_of(public) }
        let first = !self.admitted;
        self.admitted = true; self.name = clean_name(text(&m["name"])); self.v = whole(&m["v"]).unwrap_or(0);
        if m["host"] != self.host_id.as_str() { self.host_since = self.now() }
        self.wish = None;
        self.adopt(m);
        if first && !self.over { self.emit(Event::LetIn) }
    }

    fn adopt(&mut self, m: &Value) {
        let mut list = vec![];
        for e in m["list"].as_array().into_iter().flatten().take(500) {
            let uid = self.uid();
            list.push(Entry { uid, who: text(&e["who"]).chars().take(40).collect(), name: clean_name(text(&e["name"])), id: e["id"].as_str().filter(|i| good_id(i)).map(String::from), keys: keys_of(e), checked: e["checked"] == true, hides: e["hides"] == true, back: None });
        }
        if m["stealth"] == true { self.hide() }
        // A new host page learns who is here one by one. Don't drop the others meanwhile.
        if self.now() - self.host_since < 15_000 {
            for e in list.iter_mut().filter(|e| e.id.is_none() && e.keys.sign.is_empty()) {
                let Some(o) = self.find(&e.name).map(|at| &self.list[at]) else { continue };
                if o.id.as_ref().is_some_and(|id| *id != self.host_id && self.peers.get(id).is_some_and(|p| p.here)) { *e = o.clone() }
            }
        }
        self.list = list; self.host_id = text(&m["host"]).into(); self.host_keys = keys_of(&m["keys"]);
        let name = self.name_of(&self.id);
        if !name.is_empty() { self.name = name }
        self.sync(true);
        for (id, s) in m["socks"].as_object().into_iter().flatten() { if let (Some(p), Some(s)) = (self.peers.get_mut(id), small(s)) { p.sock = s } }
        if self.host_int != 0 { if let Some(h) = self.peers.get_mut(&self.host_id) { h.sock = self.host_int } }
        let now = self.now();
        for e in std::mem::take(&mut self.early) {
            if !self.peers.contains_key(&e.from) { if now - e.at < 10_000 { self.early.push(e) } }
            else if e.int != 0 { let o = json!({ "from": e.from, "to": self.id, "m": e.e }); self.on_sealed(e.int, &o, 0) }
            else { self.on_passed(&e.e) }
            if self.over { return }
        }
        self.look()
    }

    /// Keep one entry per other page in the room.
    fn sync(&mut self, still: bool) {
        if self.over || !self.admitted { return }
        let mut want: BTreeMap<String, Public> = BTreeMap::new();
        if !self.host { want.insert(self.host_id.clone(), self.host_keys.clone()); }
        for e in &self.list { if let Some(id) = e.id.as_ref().filter(|id| **id != self.id) { want.entry(id.clone()).or_insert_with(|| e.keys.clone()); } }
        for id in self.leaving.keys() { if let Some(p) = self.peers.get(id) { want.entry(id.clone()).or_insert_with(|| p.keys.clone()); } }
        for id in self.ids() { if want.get(&id) != Some(&self.peers[&id].keys) { self.drop_peer(&id) } }
        let now = self.now();
        for (id, keys) in want {
            if self.peers.contains_key(&id) { continue }
            let p = Peer {
                vk: Checker::new(&keys.sign), key: self.keys.pair(&keys.seal, &self.room, [&self.id, &id]).map(Arc::new), keys,
                sock: 0, here: false, at: 0, left: false, hidden: false, sees: HashSet::new(),
                lane: None, ch: None, g: String::new(), tag: 0, down: false, trying: false, linked: false, tries: 0, next: if self.id < id { 0 } else { now + 3000 }, held: VecDeque::new(),
                run: new_id(), seq: 0, q: VecDeque::new(), sent: 0, part: 0, via: None, heard: 0,
                in_run: String::new(), want: 1, parts: HashMap::new(), kept: 0, count: 0, id: id.clone(),
            };
            self.peers.insert(id, p);
        }
        for p in self.peers.values_mut() { p.hidden |= self.hides || self.list.iter().any(|e| e.hides && e.id.as_ref() == Some(&p.id)) }
        if !still { self.look() }
    }

    fn end_relays(&mut self, pid: &str) { self.relays.retain(|(p, _), r| { if p == pid { r.end() } p != pid }) }
    fn drop_peer(&mut self, id: &str) {
        self.unplug(id);
        self.end_relays(id);
        if self.peers.remove(id).is_some_and(|p| p.linked) { self.emit(Event::Link) }
    }

    /// Work out afresh who is reachable, and tell whoever needs to know. What it does may call for another look.
    fn look(&mut self) {
        self.relook = true;
        if self.looking { return }
        self.looking = true;
        for _ in 0..20 { if !self.relook || self.over { break } self.relook = false; self.look_once() }
        self.looking = false;
    }
    fn look_once(&mut self) {
        let (now, mut seen, mut here) = (self.now(), vec![], vec![]);
        for id in self.ids() {
            let (direct, near, route) = (self.is_direct(&id), self.near(&id).is_some(), self.route(&id, false).is_some());
            let Some(p) = self.peers.get_mut(&id) else { continue };
            let link = direct != p.linked;
            p.linked = direct;
            if route { p.at = now; p.here = true } else if p.here && (p.left || now - p.at > GRACE) { p.here = false }
            if p.here { here.push(id.clone()) }
            if near { seen.push(id) }
            if link { self.emit(Event::Link) }
        }
        let tell = (seen, here);
        if tell != self.told_seen { for p in &tell.1 { self.say(p, &json!({ "t": "!seen", "ids": tell.0 })) } self.told_seen = tell }
        let people = self.people();
        if people != self.told_people {
            self.told_people = people;
            if self.host { let g = self.greeting(); for (int, w) in &self.waiting { self.seal(*int, &w.id, &g) } }
            self.emit(Event::People);
        }
        if self.closing.as_ref().is_some_and(|c| now - c.1 > 20_000) { self.closing = None }
        if self.host_gone() { if let Some((by, _)) = self.closing.take() { return self.finish(by) } }
        for id in self.ids() { self.mend(&id); self.pump(&id) }
    }

    /// Everything that waits for time to pass. Every 50 ms or so while `busy`, else a few times a second.
    pub fn tick(&mut self) {
        if self.over { return }
        let now = self.now();
        if self.again.is_some_and(|t| t <= now) { self.connect() }
        if self.wish.as_ref().is_some_and(|w| w.until <= now) && self.host_int == 0 {
            self.wish = None;
            self.emit(Event::Refused(if self.on { "The person who opened this room isn’t here right now. Try again in a moment." } else { "Couldn’t reach the room. Ask for a new link." }.into()));
        }
        if !self.claims.is_empty() { self.come_back() }
        let n = self.leaving.len();
        let gone: Vec<_> = self.leaving.iter().filter(|(_, t)| **t <= now).map(|(id, _)| id.clone()).collect();
        self.leaving.retain(|_, t| *t > now);
        if self.leaving.len() != n { self.sync(false) }
        for id in gone { if let Some(p) = self.passes.remove(&id) { self.cmd(json!({ "cmd": "drop", "pass": p })) } }
        self.relays.retain(|_, r| { r.tick(); r.open() });
        for id in self.ids() {
            if self.peers.get(&id).is_some_and(|p| p.trying && now > p.next) { self.fallen(&id) }
            // Over anything but a direct connection, messages can get lost on the way.
            let direct = self.is_direct(&id);
            let Some(p) = self.peers.get_mut(&id) else { continue };
            if !p.q.is_empty() && p.sent > 0 && !direct && now - p.heard > 8000 { p.sent = 0; p.part = 0; p.heard = now }
        }
        self.shutting_step(now);
        self.look()
    }
    pub fn busy(&self) -> bool { self.shutting.is_some() || !self.relays.is_empty() || !self.claims.is_empty() || self.peers.values().any(|p| p.sent < p.q.len() && p.here) }

    // ---- ways to reach a page ----

    fn is_direct(&self, id: &str) -> bool { self.peers.get(id).is_some_and(|p| !p.left && !p.down && p.ch.as_ref().is_some_and(|c| c.open())) }
    pub fn direct(&self, id: &str) -> bool { self.is_direct(id) }
    /// False while nobody else is here.
    pub fn all_direct(&self) -> bool {
        let mut o = self.peers.values().filter(|p| p.here && !self.leaving.contains_key(&p.id)).peekable();
        o.peek().is_some() && o.all(|p| self.is_direct(&p.id))
    }

    fn near(&self, id: &str) -> Option<Step> {
        let p = self.peers.get(id).filter(|p| !p.left && !self.over)?;
        if self.is_direct(id) { return Some(Step::Direct(p.tag)) }
        (self.on && p.sock != 0 && self.there.contains(&p.sock)).then_some(Step::Socket(self.int, p.sock))
    }
    fn route(&self, id: &str, any: bool) -> Option<Path> {
        if let Some(s) = self.near(id) { return Some(Path::Near(s)) }
        if self.peers.get(id)?.left { return None }
        let helpers: Vec<_> = self.peers.values().filter(|h| h.id != id && h.sees.contains(id)).filter_map(|h| Some((h.id.clone(), self.near(&h.id)?))).collect();
        let k = if any && helpers.len() > 1 { u32::from_ne_bytes(random()) as usize % helpers.len() } else { 0 };
        helpers.into_iter().nth(k).map(|(h, s)| Path::Via(h, s))
    }
    fn load(&self, id: &str, path: &Path) -> usize {
        let (id, step) = match path { Path::Near(s) => (id, s), Path::Via(h, s) => (h.as_str(), s) };
        match step { Step::Direct(_) => self.peers.get(id).and_then(|p| p.ch.as_ref()).map_or(0, |c| c.queued()), Step::Socket(..) => self.ws.as_ref().map_or(0, |w| w.queued()) }
    }
    fn send_near(&mut self, id: &str, o: &Value) -> bool {
        match self.near(id) {
            Some(Step::Direct(_)) => self.peers[id].ch.as_ref().is_some_and(|c| c.send(o.to_string().as_bytes())),
            Some(Step::Socket(_, to)) => { let Some(e) = self.wrap("!w", id, o) else { return false }; self.seal(to, id, &e); true }
            None => false,
        }
    }
    fn send_by(&mut self, id: &str, path: &Path, o: &Value) -> bool {
        let Path::Via(h, _) = path else { return self.send_near(id, o) };
        let Some(e) = self.wrap("!p", id, o) else { return false };
        self.send_near(h, &json!({ "t": "!pass", "e": e }))
    }
    /// One small message, no promises made. Signalling uses this.
    fn raw(&mut self, id: &str, m: &Value) { if let Some(p) = self.route(id, true) { self.send_by(id, &p, m); } }

    /// Hand it on once, for the page it came from and no one else.
    fn on_pass(&mut self, from: &str, m: &Value) {
        let e = &m["e"];
        if e["t"] != "!p" { return }
        if e["to"] == self.id.as_str() { return self.on_passed(e) }
        let to = text(&e["to"]);
        if m.get("hop").is_none_or(|h| h == 0) && e["from"] == from && self.peers.contains_key(to) { self.send_near(to, &json!({ "t": "!pass", "hop": 1, "e": e })); }
    }
    fn on_passed(&mut self, e: &Value) {
        let from = text(&e["from"]).to_string();
        if !self.peers.contains_key(&from) { if e["m"].as_str().is_some_and(|m| m.len() < 100_000) { self.hold(0, from, e.clone()) } return }
        if let Some(o) = self.unwrap("!p", &from, e).filter(|o| o["t"] != "!pass") { self.hear(&from, o) }
    }

    fn hear(&mut self, id: &str, m: Value) {
        let now = self.now();
        let direct = self.is_direct(id);
        let Some(p) = self.peers.get_mut(id) else { return };
        let t = text(&m["t"]);
        if self.over || p.left || (p.hidden && matches!(t, "!sig" | "!dial")) { return }
        match t {
            "!d" => self.on_data(id, &m),
            "!a" => {
                let Some(s) = whole(&m["s"]).filter(|_| m["r"] == p.run.as_str()) else { return };
                p.heard = now;
                while p.q.front().is_some_and(|i| i.s <= s) { p.q.pop_front(); if p.sent > 0 { p.sent -= 1 } else { p.part = 0 } }
            }
            "!pass" => self.on_pass(id, &m),
            "!sig" => self.on_sig(id, &m),
            "!dial" => {
                // They ask because theirs broke, or because our last offer never got there.
                let ours = m["g"] == p.g.as_str();
                let lost = p.trying && !ours && now + TRY > p.next + 2500;
                if self.id.as_str() < id && (lost || !p.trying) && (ours || !direct) { p.trying = false; p.down = true; p.next = 0; self.look() }
            }
            "!left" => {
                p.left = true;
                self.unplug(id);
                let name = self.name_of(id);
                self.emit(Event::Left { name, bye: m["bye"] == 1 });
                let e = self.list.iter_mut().find(|e| e.id.as_deref() == Some(id)).filter(|_| self.host);
                if let Some(e) = e { e.id = None; self.changed() } else { self.look() } // the name stays theirs
            }
            _ => {}
        }
    }

    // ---- messages that must arrive, once and in order, whatever way they go ----

    fn say(&mut self, id: &str, m: &Value) {
        let parts = slices(m.to_string());
        if parts.len() as u64 > PARTS { return } // they'd drop it, and wait for it for ever: `fits` is asked before it gets this far
        let Some(p) = self.peers.get_mut(id) else { return };
        p.seq += 1;
        p.q.push_back(Item { s: p.seq, parts });
        self.pump(id)
    }
    /// To one member by page id. Kept and repeated until they have it, or are gone.
    pub fn send(&mut self, id: &str, m: &Value) { if !self.over { self.say(id, m) } }

    fn pump(&mut self, id: &str) {
        while !self.over {
            if self.peers.get(id).is_none_or(|p| p.q.is_empty()) { return }
            let Some(path) = self.route(id, false) else { return };
            let Some(p) = self.peers.get_mut(id) else { return };
            if p.via.as_ref() != Some(&path) { p.via = Some(path.clone()); p.sent = 0; p.part = 0 } // a new way: repeat what wasn't confirmed
            let p = &self.peers[id];
            let Some(it) = p.q.get(p.sent) else { return };
            if self.load(id, &path) > FULL { return } // carries on when some has left, or at the next tick
            let m = json!({ "t": "!d", "r": p.run, "b": p.q[0].s, "s": it.s, "i": p.part, "n": it.parts.len(), "d": it.parts[p.part] });
            let last = p.part + 1 == it.parts.len();
            if !self.send_by(id, &path, &m) { return }
            let now = self.now();
            let Some(p) = self.peers.get_mut(id) else { return };
            p.heard = now;
            if last { p.sent += 1; p.part = 0 } else { p.part += 1 }
        }
    }

    fn on_data(&mut self, id: &str, m: &Value) {
        let (Some(s), Some(i), Some(n), Some(b), Some(d), Some(r)) = (whole(&m["s"]), whole(&m["i"]), whole(&m["n"]), whole(&m["b"]), m["d"].as_str(), m["r"].as_str()) else { return };
        // Half a character is as long as a whole one here, so a little more than PART can be fine.
        if i >= n || n > PARTS || b < 1 || b > s || d.len() > PART || r.len() > 100 { return }
        let Some(p) = self.peers.get_mut(id) else { return };
        if r != p.in_run { p.in_run = r.into(); p.want = b; p.parts.clear(); p.kept = 0 }
        let (mut seen, mut ready) = (s < p.want, vec![]);
        let cost = |d: &str| d.len() + 200;
        if !seen {
            if p.parts.get(&s).is_some_and(|x| x.0 != n) || p.kept + cost(d) > MOST { return }
            let x = p.parts.entry(s).or_insert_with(|| (n, HashMap::new()));
            if let std::collections::hash_map::Entry::Vacant(v) = x.1.entry(i) { v.insert(d.into()); p.kept += cost(d) }
            while p.parts.get(&p.want).is_some_and(|x| x.1.len() as u64 == x.0) {
                let Some((n, d)) = p.parts.remove(&p.want) else { break };
                p.want += 1; seen = true;
                p.kept -= d.values().map(|d| cost(d)).sum::<usize>();
                ready.push((0..n).filter_map(|i| d.get(&i).map(String::as_str)).collect::<String>());
            }
        }
        p.count += 1;
        let (ack, want) = (seen || p.count.is_multiple_of(32), p.want);
        if ack { self.raw(id, &json!({ "t": "!a", "r": r, "s": want - 1 })) }
        for t in ready { if let Some(o) = parse(&t) { self.deliver(id, o) } }
    }

    fn deliver(&mut self, id: &str, m: Value) {
        if self.over { return }
        let Some(t) = m["t"].as_str() else { return };
        if !t.starts_with('!') { return self.emit(Event::Msg(id.into(), m)) }
        match t {
            "!seen" => { if let Some(p) = self.peers.get_mut(id) { p.sees = m["ids"].as_array().into_iter().flatten().take(100).filter_map(|i| i.as_str().map(String::from)).collect() } self.look() }
            "!sock" => { if let Some(n) = small(&m["n"]).filter(|n| self.by_socket(*n).is_none()) { if let Some(p) = self.peers.get_mut(id) { p.sock = n } } self.look() }
            "!host" if !self.host => self.on_order(&m),
            // Only counts once the host's page is gone. We may notice that a little later than they did.
            "!closed" if !self.host => { self.closing = Some((self.name_of(id), self.now())); self.look() }
            _ => {}
        }
    }

    fn on_order(&mut self, m: &Value) {
        let d = text(&m["d"]);
        if !self.peers.get(&self.host_id).and_then(|h| h.vk.as_ref()).is_some_and(|k| k.ok("order", d, text(&m["s"]))) { return }
        let Some(o) = parse(d) else { return };
        let Some(v) = whole(&o["v"]).filter(|v| *v > self.v) else { return };
        self.v = v;
        match text(&o["t"]) {
            "list" => self.adopt(&o),
            "out" if o["id"] == self.id.as_str() => self.step_aside(),
            "closed" => self.finish(clean_name(text(&o["by"]))),
            _ => {}
        }
    }

    // ---- direct connections ----

    /// Called often. Starts or asks for a new attempt when one is due.
    fn mend(&mut self, id: &str) {
        let now = self.now();
        let Some(p) = self.peers.get(id) else { return };
        if p.hidden || p.left || p.trying || now < p.next || self.leaving.contains_key(id) || self.is_direct(id) || self.route(id, false).is_none() { return }
        if self.id.as_str() < id { return self.plug(id, new_id(), true) }
        let Some(p) = self.peers.get_mut(id) else { return };
        p.next = now + 2000 + WAITS[p.tries.min(WAITS.len() - 1)];
        p.tries += 1;
        let m = json!({ "t": "!dial", "g": p.g });
        self.raw(id, &m);
    }

    fn plug(&mut self, id: &str, g: String, offer: bool) {
        self.unplug(id);
        if self.hidden(id) { return }
        let (tag, now) = (self.uid(), self.now());
        let on = Arc::new(OnMesh { pid: id.into(), tag, post: self.post.clone() });
        let Some(p) = self.peers.get_mut(id) else { return };
        (p.g, p.tag, p.down, p.trying, p.next) = (g, tag, false, true, now + TRY);
        p.lane = Some(self.lanes.open(Kind::Mesh, offer, on));
    }

    fn unplug(&mut self, id: &str) {
        let Some(p) = self.peers.get_mut(id) else { return };
        p.ch = None; p.trying = false; p.tag = 0;
        if let Some(l) = p.lane.take() { self.lanes.close(l) }
    }

    fn fallen(&mut self, id: &str) {
        let now = self.now();
        let Some(p) = self.peers.get_mut(id).filter(|p| !p.down || p.trying) else { return };
        p.down = true; p.trying = false;
        p.next = now + WAITS[p.tries.min(WAITS.len() - 1)];
        p.tries += 1;
        self.look()
    }

    fn on_lane(&mut self, id: &str, tag: u64, m: OnLane) {
        let Some(p) = self.peers.get_mut(id).filter(|p| p.tag == tag && tag != 0) else { return };
        match m {
            OnLane::Signal(mut s) => { s["t"] = "!sig".into(); s["g"] = p.g.clone().into(); self.raw(id, &s) }
            OnLane::Open(c) => { (p.ch, p.trying, p.down, p.tries, p.next) = (Some(c), false, false, 0, 0); self.look() }
            OnLane::Data(d) => { if let Some(m) = std::str::from_utf8(&d).ok().and_then(parse).filter(|m| m["t"].is_string()) { self.hear(id, m) } }
            OnLane::Drained => self.pump(id),
            OnLane::Closed => { p.ch = None; p.lane = None; self.fallen(id) }
        }
    }

    fn on_sig(&mut self, id: &str, m: &Value) {
        let Some(g) = m["g"].as_str().filter(|g| g.len() <= 40) else { return };
        let Some(p) = self.peers.get_mut(id) else { return };
        if let Some(c) = m.get("c") {
            if let Some(l) = p.lane.filter(|_| p.g == g) { return self.lanes.signal(l, json!({ "c": c })) }
            if !p.held.iter().any(|h| h.0 == g) { if p.held.len() > 3 { p.held.pop_front(); } p.held.push_back((g.into(), vec![])) }
            if let Some(h) = p.held.iter_mut().find(|h| h.0 == g && h.1.len() < 64) { h.1.push(json!({ "c": c })) }
            return;
        }
        match text(&m["s"]["type"]) {
            "offer" if id < self.id.as_str() && (p.g != g || p.lane.is_none()) => self.plug(id, g.into(), false),
            "answer" if p.g == g && p.trying => {}
            _ => return,
        }
        let Some(p) = self.peers.get_mut(id).filter(|p| p.g == g) else { return };
        let held = p.held.iter().position(|h| h.0 == g).and_then(|k| p.held.remove(k)).map_or(vec![], |h| h.1);
        let Some(l) = p.lane else { return };
        self.lanes.signal(l, json!({ "s": m["s"] }));
        for c in held { self.lanes.signal(l, c) }
    }

    // ---- channels for files over the program's socket ----

    fn way(&self, id: &str) -> Option<Way> {
        let p = self.peers.get(id).filter(|p| !p.left && !self.over && self.on && self.there.contains(&p.sock))?;
        Some(Way { socket: self.ws.clone()?, to: p.sock, key: p.key.clone()?, aad: format!("{}>{id}", self.id) })
    }
    /// Gives a channel of ours its way there, or ends it if there isn't one.
    pub fn start_relay(&mut self, id: &str, r: Arc<Relay>) {
        let Some(w) = self.way(id) else { return r.end() };
        self.relays.insert((id.into(), r.name()), r.clone());
        r.start(w);
    }

    // ---- host only ----

    fn cmd(&self, o: Value) { if let Some(w) = self.ws.as_ref().filter(|_| self.host && self.on) { w.text(o.to_string()) } }
    pub fn open_link(&mut self, open: bool) { self.open = open; self.cmd(json!({ "cmd": "portal", "open": open })) }
    /// The room is in the program of the person who opened it, so it can't outlive them for long.
    pub fn at_the_hosts(&self) -> bool { self.place.door.is_some() }
    /// The others can do without the host for a while. With the Go program they can't: it goes when we do.
    pub fn can_slip(&self) -> bool { self.place.room.is_some() }

    // ---- endings ----

    /// Ends the room for everyone: the host may, or anyone once the host is gone. Closed follows. False if we may not.
    pub fn close_all(&mut self) -> bool {
        if self.over || !self.admitted || !(self.host || self.host_gone()) { return false }
        self.shut_room(1500, self.host);
        true
    }
    fn shut_room(&mut self, ms: u64, quit: bool) {
        if self.shutting.is_some() || self.over { return }
        let now = self.now();
        self.shutting = Some(Shutting { until: now + ms, half: now + ms / 2, told: false, quit });
        // Those reached through someone else go first, while that someone is still here.
        self.tell_end(false);
        self.shutting_step(now)
    }
    fn tell_end(&mut self, direct: bool) {
        let to: Vec<_> = self.peers.values().filter(|p| p.here && self.is_direct(&p.id) == direct).map(|p| p.id.clone()).collect();
        if to.is_empty() { return }
        if self.host { self.order(json!({ "t": "closed", "by": self.name }), &to) } else { for p in to { self.say(&p, &json!({ "t": "!closed" })) } }
    }
    fn shutting_step(&mut self, now: u64) {
        let Some(s) = &self.shutting else { return };
        if !s.told {
            if now < s.half && self.peers.values().any(|p| p.here && !self.is_direct(&p.id) && !p.q.is_empty()) { return }
            if let Some(s) = &mut self.shutting { s.told = true }
            self.tell_end(true);
            return self.shutting_step(now);
        }
        // Wait for everyone to confirm, within reason.
        if now < s.until && self.peers.values().any(|p| p.here && !p.q.is_empty()) { return }
        if s.quit { self.cmd(json!({ "cmd": "quit" })) }
        self.finish(self.name.clone())
    }

    /// bye: the person chose to go. The others carry on.
    pub fn leave(&mut self, bye: bool) {
        if self.over { return }
        let m = if bye { json!({ "t": "!left", "bye": 1 }) } else { json!({ "t": "!left" }) };
        for p in self.ids() { self.send_near(&p, &m); }
        self.end()
    }
    fn step_aside(&mut self) { if !self.over { self.leave(false); self.emit(Event::Aside) } }
    fn finish(&mut self, by: String) { if !self.over { self.end(); self.emit(Event::Closed(by)) } }

    /// Forget everything now. The lines themselves stay until `hang_up`, so what was said last can still leave.
    fn end(&mut self) {
        self.over = true;
        self.used.clear();
        for r in std::mem::take(&mut self.relays).into_values() { r.end() }
        for t in &mut self.tickets { t.bytes.zeroize() }
        self.room.zeroize(); self.token.zeroize(); self.pass.zeroize(); self.passes.clear();
        self.peers.clear(); self.list.clear(); self.tickets.clear(); self.door_knocks.clear(); self.waiting.clear(); self.doors.clear(); self.claims.clear(); self.early.clear(); self.replay.clear();
        self.leaving.clear(); self.told_people.clear(); self.told_seen = Default::default(); self.wish = None; self.closing = None; self.shutting = None;
        for s in [&mut self.name, &mut self.id, &mut self.host_id, &mut self.door, &mut self.print] { s.clear() }
        self.portal = Portal::default();
    }

    /// Once it's over: gives the last words a moment, then cuts every line. Blocks for up to `ms`.
    pub fn hang_up(&mut self, ms: u64) {
        let (t, ms, step) = (Instant::now(), Duration::from_millis(ms), Duration::from_millis(10));
        std::thread::sleep(ms.min(Duration::from_millis(150)));
        while t.elapsed() < ms && self.ws.as_ref().is_some_and(|w| w.queued() > 0) { std::thread::sleep(step) }
        self.lanes.shut();
        let Some(w) = self.ws.take() else { return };
        w.close();
        while !w.done() && t.elapsed() < ms { std::thread::sleep(step) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_are_never_too_long() {
        assert_eq!(slices("llama".into()), ["llama"]);
        let s = "é🦙".repeat(30_000);
        let p = slices(s.clone());
        assert!(p.len() == 3 && p.iter().all(|p| p.len() <= PART));
        assert_eq!(p.concat(), s);
        assert!(fits(&json!("x".repeat(1_000_000))) && !fits(&json!("x".repeat(40_000_000))));
    }

    #[test]
    fn claims_are_signed_over_the_same_text() {
        let k = Public { sign: "PUB".into(), seal: "BOX".into() };
        assert_eq!(claim_text("door", "id", "", "TICKET", &k, "C", "", false), r#"["door","id","","TICKET","PUB","BOX","C"]"#);
        assert_eq!(claim_text("door", "id", "", "", &k, "C", "WORD", true), r#"["door","id","","","PUB","BOX","C","back:WORD",1]"#);
    }
}
