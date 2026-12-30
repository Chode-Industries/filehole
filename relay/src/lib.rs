//! Where rooms meet: PROTOCOL.md says what goes over the line.
//!
//! What it sees: which addresses are in a room together, when, and how much passes. What it can't see: names, files, chat, or
//! who is who, because everything is sealed with keys it never gets. It keeps nothing on disk and writes no logs.
//!
//! One thread and no async runtime. Someone who hasn't been let in by the host can only talk to the host, and only a little, so
//! a stranger with a link can't push anyone out of a room (issue #4).
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hmac::{Hmac, KeyInit, Mac};
use mio::net::{TcpListener, TcpStream, UdpSocket};
use mio::{Events, Interest, Poll, Token};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{NoCallback, ServerHandshake};
use tungstenite::handshake::MidHandshake;
use tungstenite::protocol::frame::{coding::CloseCode, CloseFrame};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{HandshakeError, Message, WebSocket};

/// The link was shut, and they had no pass.
pub const SHUT: u16 = 4000;
pub const NEWER: u16 = 4001;
pub const OVER: u16 = 4002;
pub const WRONG: u16 = 4003;
/// Too far behind, or too much at once.
pub const SLOW: u16 = 4008;

const HEAD: usize = 8 << 10; // the longest request
const PROOF: usize = 16 << 10; // the longest first message
const LARGEST: usize = 2 << 20;
const PASSES: usize = 512;
const STRANGER: usize = 64 << 10; // the longest message from someone who isn't in yet
const PAGE: &str = include_str!("page.html");

#[derive(Clone)]
pub struct Limits {
    /// To prove themselves.
    pub patience: Duration,
    pub pings: Duration,
    pub quiet: Duration,
    /// How long a room waits for a host who dropped out, with others still in it.
    pub host_gone: Duration,
    pub rooms: usize,
    /// From one address (or one IPv6 home): connections, of those not proven yet, and rooms.
    pub each: usize,
    pub each_new: usize,
    pub each_rooms: usize,
    pub new: usize,
    /// In one room: people let in, and people at the door.
    pub people: usize,
    pub door: usize,
    pub door_each: usize,
    /// What someone at the door may send in all, and how many messages.
    pub stranger_bytes: usize,
    pub stranger_messages: usize,
    /// Waiting for one person, from everyone and from any one of the others.
    pub queue: usize,
    pub queue_each: usize,
    /// Bytes a second through one room. 0: no limit.
    pub speed: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        let s = Duration::from_secs;
        Limits { patience: s(10), pings: s(25), quiet: s(70), host_gone: s(600), rooms: 20_000, each: 64, each_new: 16, each_rooms: 16, new: 2000, people: 256, door: 64, door_each: 8, stranger_bytes: 512 << 10, stranger_messages: 100, queue: 64 << 20, queue_each: 16 << 20, speed: 0 }
    }
}

pub struct Setup {
    pub listen: SocketAddr,
    /// There's just this one room, whatever name anyone asks for: the relay is inside the program of the person who opened it.
    pub only: Option<String>,
    /// Counts the bytes of files that pass through, for someone who wants to know whether they're still needed.
    pub carried: Option<Arc<AtomicU64>>,
    /// The program in front of us, which does TLS, says in X-Forwarded-For who is asking.
    pub behind_proxy: bool,
    /// Tells people what their address looks like from outside.
    pub stun: Option<SocketAddr>,
    pub limits: Limits,
}

// ---------- one connection ----------

/// What was read to find the end of the request goes to the WebSocket first.
struct Line { tcp: TcpStream, first: Vec<u8>, at: usize }
impl Read for Line {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.first.len() { return self.tcp.read(b) }
        let n = b.len().min(self.first.len() - self.at);
        b[..n].copy_from_slice(&self.first[self.at..self.at + n]);
        self.at += n;
        if self.at == self.first.len() { (self.first, self.at) = (vec![], 0) }
        Ok(n)
    }
}
impl Write for Line {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> { self.tcp.write(b) }
    fn flush(&mut self) -> io::Result<()> { self.tcp.flush() }
}

/// Which room they ask for, and who the proxy in front of us says they are. None: not a room, so they get the page.
fn asked(head: &[u8]) -> (Option<String>, Option<IpAddr>) {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.split("\r\n");
    let path = lines.next().and_then(|l| l.strip_prefix("GET ")).and_then(|l| l.split(' ').next()).unwrap_or("");
    let (mut from, mut ws) = (None, false);
    for (k, v) in lines.filter_map(|l| l.split_once(':')) {
        if k.eq_ignore_ascii_case("upgrade") { ws = v.trim().eq_ignore_ascii_case("websocket") }
        // Only the last one is the proxy's own word. The ones before it are whatever the visitor claimed.
        if k.eq_ignore_ascii_case("x-forwarded-for") { from = v.rsplit(',').next().and_then(|v| v.trim().parse().ok()) }
    }
    (path.strip_prefix("/r/").and_then(|p| p.strip_suffix("/ws")).filter(|r| ws && B64.decode(r).is_ok_and(|b| b.len() == 16)).map(String::from), from)
}

type Mid = MidHandshake<ServerHandshake<Line, NoCallback>>;
enum Ws { Reading(TcpStream, Vec<u8>), Shaking(Box<Mid>), Open(Box<WebSocket<Line>>), Gone }

#[derive(PartialEq, Clone, Copy)]
enum Is { New, Stranger, In, Host }

struct Conn {
    ws: Ws,
    from: IpAddr,
    is: Is,
    room: String,
    id: u32,
    n: String,
    until: Option<Instant>, // to prove themselves
    heard: Instant,
    pinged: Instant,
    q: VecDeque<(Message, u32)>, // and who it's from
    queued: usize,
    by: HashMap<u32, usize>, // of that, from whom
    sent: (usize, usize), // a stranger's bytes and messages
    readable: bool,
    stuck: bool,
    held: bool, // not read before then: the room is over its speed
    leaving: Option<Instant>,
    pass: String,
}

struct Room { door: [u8; 32], token: [u8; 32], maker: IpAddr, host: Option<usize>, alone: Option<Instant>, open: bool, here: BTreeMap<u32, usize>, last: u32, passes: HashSet<String>, spent: f64, at: Instant }

struct Relay { only: Option<String>, carried: Option<Arc<AtomicU64>>, conns: HashMap<usize, Conn>, rooms: HashMap<String, Room>, next: usize, how: Limits, proxy: bool, stun: Option<u16>, from: HashMap<IpAddr, (usize, usize, usize)>, new: usize, dirty: HashSet<usize>, held: BTreeSet<(Instant, usize)> }

fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; getrandom::fill(&mut b).expect("the system gives random numbers"); b }
fn proves(key: &[u8; 32], text: &str, proof: Option<&str>) -> bool {
    let Some(p) = proof.and_then(|p| B64.decode(p).ok()) else { return false };
    let mut h = Hmac::<Sha256>::new_from_slice(key).expect("any length will do");
    h.update(text.as_bytes());
    h.verify_slice(&p).is_ok()
}
/// One home has a whole /64 of IPv6 addresses.
fn home(ip: IpAddr) -> IpAddr {
    match ip { IpAddr::V6(v) => match v.to_ipv4_mapped() { Some(v) => IpAddr::V4(v), None => { let mut o = v.octets(); o[8..].fill(0); IpAddr::V6(o.into()) } }, v => v }
}
/// The name of a room, from its host's key. Knowing the name doesn't let anyone else have it.
pub fn room_id(token: &[u8]) -> String { B64.encode(&Sha256::new().chain_update(b"file hole room|").chain_update(token).finalize()[..16]) }
fn pass(v: &Value) -> Option<String> { v.as_str().filter(|p| (16..=40).contains(&p.len())).map(String::from) }
fn passes(make: &Value) -> HashSet<String> { make["passes"].as_array().into_iter().flatten().filter_map(pass).take(PASSES).collect() }
fn waits(e: &tungstenite::Error) -> bool { matches!(e, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock) }

impl Relay {
    fn accept(&mut self, tcp: TcpStream, from: IpAddr, t: usize) {
        let from = home(from);
        // Behind a proxy everyone comes from the same place, until the request says otherwise.
        let n = self.from.get(&from).copied().unwrap_or_default();
        if self.new >= self.how.new || (!self.proxy && (n.0 >= self.how.each || n.1 >= self.how.each_new)) { return }
        self.count(from, |n| (n.0, n.1) = (n.0 + 1, n.1 + 1));
        self.new += 1;
        let _ = tcp.set_nodelay(true);
        let now = Instant::now();
        self.conns.insert(t, Conn { ws: Ws::Reading(tcp, vec![]), from, is: Is::New, room: String::new(), id: 0, n: String::new(), until: Some(now + self.how.patience), heard: now, pinged: now, q: VecDeque::new(), queued: 0, by: HashMap::new(), sent: (0, 0), readable: true, stuck: false, held: false, leaving: None, pass: String::new() });
        self.dirty.insert(t);
    }

    /// Reads the request. False: that was all they wanted, or it's no good.
    fn head(&mut self, t: usize) -> bool {
        let Some(Conn { ws: Ws::Reading(tcp, head), readable, .. }) = self.conns.get_mut(&t) else { return false };
        let mut b = [0; 2048];
        let end = loop {
            match tcp.read(&mut b) {
                Ok(0) => return false,
                Ok(n) => head.extend(&b[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => { *readable = false; return true }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
            if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") { break end }
            if head.len() > HEAD { return false }
        };
        let (room, says) = asked(&head[..end]);
        let Some(room) = room else {
            // Someone opened the link in a browser. What comes after the # never reaches us.
            let _ = write!(tcp, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{PAGE}", PAGE.len());
            return false;
        };
        let Some(c) = self.conns.get_mut(&t) else { return false };
        c.room = self.only.clone().unwrap_or(room);
        let (old, ip) = (c.from, says.filter(|_| self.proxy).map_or(c.from, home));
        c.from = ip;
        self.count(old, |n| (n.0, n.1) = (n.0 - 1, n.1 - 1));
        self.count(ip, |n| (n.0, n.1) = (n.0 + 1, n.1 + 1));
        if self.proxy && ip != old && self.from.get(&ip).is_some_and(|n| n.0 > self.how.each || n.1 > self.how.each_new) { return false }
        let Some(c) = self.conns.get_mut(&t) else { return false };
        if let Ws::Reading(tcp, first) = std::mem::replace(&mut c.ws, Ws::Gone) { c.shake(ServerHandshake::start(Line { tcp, first, at: 0 }, NoCallback, Some(WebSocketConfig::default().max_message_size(Some(LARGEST)).max_frame_size(Some(LARGEST))))) }
        true
    }

    /// Moves one connection along. False: it's over.
    fn work(&mut self, t: usize) -> bool {
        let now = Instant::now();
        if matches!(self.conns.get(&t), Some(Conn { ws: Ws::Reading(..), .. })) && !self.head(t) { return false }
        let stun = self.stun;
        let Some(c) = self.conns.get_mut(&t) else { return true };
        if let Ws::Shaking(_) = c.ws { if let Ws::Shaking(m) = std::mem::replace(&mut c.ws, Ws::Gone) { c.shake(*m) } }
        if let (Ws::Open(_), true) = (&c.ws, c.n.is_empty()) {
            c.n = B64.encode(random::<18>());
            let mut first = json!({ "n": c.n, "relay": 1 });
            if let Some(p) = stun { first["stun"] = p.into() }
            c.push(Message::text(first.to_string()), 0);
        }
        for _ in 0..32 {
            let Some(c) = self.conns.get_mut(&t) else { return true };
            let Ws::Open(ws) = &mut c.ws else { return !matches!(c.ws, Ws::Gone) };
            if !c.readable || c.held { break }
            match ws.read() {
                Ok(Message::Close(_)) if c.leaving.is_none() => return false,
                Ok(_) if c.leaving.is_some() => {} // too late
                Ok(m) => {
                    c.heard = now;
                    let fine = match m { Message::Text(m) => self.text(t, m.as_str()), Message::Binary(m) => { self.binary(t, m.into()); true } _ => true };
                    if !fine { return false }
                }
                Err(e) if waits(&e) => c.readable = false,
                Err(_) => return false,
            }
        }
        let Some(c) = self.conns.get_mut(&t) else { return true };
        if !c.write() { return false }
        if c.readable && !c.held { self.dirty.insert(t); }
        true
    }

    fn count(&mut self, ip: IpAddr, f: impl FnOnce(&mut (usize, usize, usize))) { let n = self.from.entry(ip).or_default(); f(n); if *n == (0, 0, 0) { self.from.remove(&ip); } }

    /// Last words, then goodbye.
    fn dismiss(&mut self, t: usize, code: u16, v: Option<Value>) {
        let Some(c) = self.conns.get_mut(&t).filter(|c| c.leaving.is_none()) else { return };
        c.q.clear(); c.by.clear(); c.queued = 0;
        if let Some(v) = v { c.push(Message::text(v.to_string()), 0) }
        c.push(Message::Close(Some(CloseFrame { code: CloseCode::from(code), reason: "".into() })), 0);
        c.leaving = Some(Instant::now());
        self.dirty.insert(t);
    }

    fn tell(&mut self, t: usize, v: &Value) { self.put(t, Message::text(v.to_string()), 0); }

    /// Puts a message in someone's line. Whoever fills it up is the one who goes, not the one it's for.
    fn put(&mut self, t: usize, m: Message, from: u32) {
        let (all, each) = (self.how.queue, self.how.queue_each);
        let Some(c) = self.conns.get_mut(&t).filter(|c| c.leaving.is_none()) else { return };
        let n = m.len();
        if from != 0 && c.by.get(&from).copied().unwrap_or(0) + n > each {
            let who = self.rooms.get(&c.room).and_then(|r| r.here.get(&from)).copied();
            if let Some(w) = who { self.dismiss(w, SLOW, None) }
            return;
        }
        if c.queued + n > all { return self.dismiss(t, SLOW, None) }
        c.push(m, from);
        self.dirty.insert(t);
    }

    fn text(&mut self, t: usize, m: &str) -> bool {
        let Some(c) = self.conns.get(&t) else { return false };
        if c.is == Is::New { return self.prove(t, m) }
        let (is, id, room) = (c.is, c.id, c.room.clone());
        if is == Is::Stranger && !self.afford(t, m.len()) { return true }
        let Ok(v) = serde_json::from_str::<Value>(m) else { return true };
        if let Some(cmd) = v["cmd"].as_str() { if is == Is::Host { self.command(&room, cmd, &v) } return true }
        let (Some(to), Some(d)) = (v["to"].as_u64().and_then(|n| u32::try_from(n).ok()), v["d"].as_str()) else { return true };
        let out = json!({ "from": id, "d": d }).to_string();
        let Some(r) = self.rooms.get(&room) else { return true };
        let ok = |k: &u32, o: &usize| *k != id && match self.conns.get(o).map(|c| c.is) {
            Some(Is::Host) => to == 0 && is != Is::Stranger || to == *k,
            Some(Is::In) => is != Is::Stranger && (to == 0 || to == *k),
            Some(Is::Stranger) => is == Is::Host && to == *k,
            _ => false,
        };
        let list: Vec<usize> = r.here.iter().filter(|(k, o)| ok(k, o)).map(|(_, o)| *o).collect();
        for o in list { self.put(o, Message::text(out.clone()), id) }
        true
    }

    fn afford(&mut self, t: usize, n: usize) -> bool {
        let (bytes, messages) = (self.how.stranger_bytes, self.how.stranger_messages);
        let Some(c) = self.conns.get_mut(&t) else { return false };
        c.sent = (c.sent.0 + n, c.sent.1 + 1);
        if n <= STRANGER && c.sent.0 <= bytes && c.sent.1 <= messages { return true }
        self.dismiss(t, SLOW, None);
        false
    }

    fn binary(&mut self, t: usize, mut b: Vec<u8>) {
        let Some(c) = self.conns.get(&t).filter(|c| matches!(c.is, Is::In | Is::Host)) else { return };
        let (Some(to), id) = (b.first_chunk::<4>().map(|t| u32::from_be_bytes(*t)), c.id) else { return };
        let Some(r) = self.rooms.get_mut(&c.room) else { return };
        if self.how.speed > 0 {
            // A second's worth at once is fine. After that, whoever sends isn't read until it's been paid for.
            let now = Instant::now();
            let rate = self.how.speed as f64;
            r.spent = (r.spent - (now - r.at).as_secs_f64() * rate).max(0.0) + b.len() as f64;
            r.at = now;
            if r.spent > rate { let over = Duration::from_secs_f64((r.spent - rate) / rate); if let Some(c) = self.conns.get_mut(&t) { c.held = true; self.held.insert((now + over, t)); } }
        }
        let Some(&o) = r.here.get(&to).filter(|_| to != id) else { return };
        if !self.conns.get(&o).is_some_and(|c| matches!(c.is, Is::In | Is::Host)) { return }
        b[..4].copy_from_slice(&id.to_be_bytes());
        if let Some(c) = &self.carried { c.fetch_add(b.len() as u64, SeqCst); }
        self.put(o, Message::binary(b), id);
    }

    /// The first thing anyone says: proof that they have the link, and for the host, that it's the host.
    fn prove(&mut self, t: usize, m: &str) -> bool {
        let Some(c) = self.conns.get(&t) else { return false };
        let (name, n, from) = (c.room.clone(), c.n.clone(), c.from);
        let v = if m.len() <= PROOF { serde_json::from_str::<Value>(m).unwrap_or(Value::Null) } else { Value::Null };
        let make = &v["make"];
        let key = |k: &str| make[k].as_str().and_then(|k| B64.decode(k).ok()).and_then(|k| <[u8; 32]>::try_from(k).ok());
        let wants = v["h"].is_string();
        if !self.rooms.contains_key(&name) {
            // Nobody has this room, or we were restarted. Only its host can make it: the name in the link is made from the host's key.
            let (true, Some(door), Some(token)) = (wants, key("door"), key("token").filter(|t| room_id(t) == name)) else { self.dismiss(t, if wants { WRONG } else { SHUT }, None); return true };
            if !proves(&token, &format!("host|{n}"), v["h"].as_str()) || !proves(&door, &format!("door|{n}"), v["a"].as_str()) { self.dismiss(t, WRONG, None); return true }
            if self.rooms.len() >= self.how.rooms || self.from.get(&from).is_some_and(|n| n.2 >= self.how.each_rooms) { self.dismiss(t, SLOW, None); return true }
            self.rooms.insert(name.clone(), Room { door, token, maker: from, host: None, alone: None, open: false, here: BTreeMap::new(), last: 0, passes: HashSet::new(), spent: 0.0, at: Instant::now() });
            self.count(from, |n| n.2 += 1);
        }
        let Some(r) = self.rooms.get_mut(&name) else { return false };
        let host = wants && proves(&r.token, &format!("host|{n}"), v["h"].as_str());
        if !proves(&r.door, &format!("door|{n}"), v["a"].as_str()) || (wants && !host) {
            self.dismiss(t, WRONG, None); return true
        }
        let pass = v["pass"].as_str().unwrap_or("");
        let known = !host && r.passes.contains(pass);
        if !host && !known {
            let door: Vec<IpAddr> = r.here.values().filter_map(|o| self.conns.get(o)).filter(|c| c.is == Is::Stranger).map(|c| c.from).collect();
            if !r.open || door.len() >= self.how.door || door.iter().filter(|f| **f == from).count() >= self.how.door_each { let code = if r.open { SLOW } else { SHUT }; self.dismiss(t, code, None); return true }
        }
        r.last += 1;
        let (id, old) = (r.last, r.host.filter(|_| host));
        let mut out = vec![];
        if host {
            // What the host says now is what counts: it may have let someone in or put someone out while it had no line to us.
            (r.host, r.alone, r.open, r.passes) = (Some(t), None, make["open"] == true, passes(make));
            out = r.here.values().copied().filter(|o| self.conns.get(o).is_some_and(|c| (c.is == Is::In && !r.passes.contains(&c.pass)) || (c.is == Is::Stranger && !r.open))).collect();
        }
        if let Some(c) = self.conns.get_mut(&t) { (c.is, c.id, c.until) = (if host { Is::Host } else if known { Is::In } else { Is::Stranger }, id, None); if known { c.pass = pass.into() } }
        self.new -= 1;
        self.count(from, |n| n.1 -= 1);
        if let Some(o) = old { self.leave(o); self.dismiss(o, NEWER, None) }
        for o in out { let code = if self.conns.get(&o).is_some_and(|c| c.is == Is::In) { WRONG } else { SHUT }; self.leave(o); self.dismiss(o, code, None) }
        let Some(r) = self.rooms.get_mut(&name) else { return false };
        r.here.insert(id, t);
        let hostid = r.host.and_then(|h| self.conns.get(&h)).map_or(0, |c| c.id);
        // Someone at the door hears of nobody but the host, and nobody but the host hears of them.
        let all: Vec<(u32, usize, Is)> = r.here.iter().filter(|(k, _)| **k != id).filter_map(|(k, o)| Some((*k, *o, self.conns.get(o)?.is))).collect();
        let open = r.open;
        let peers: Vec<u32> = all.iter().filter(|(k, _, is)| if known { *is != Is::Stranger } else { host || *k == hostid }).map(|(k, _, _)| *k).collect();
        self.tell(t, &json!({ "id": id, "peers": peers, "host": hostid }));
        for (_, o, is) in all {
            if host { self.tell(o, &json!({ "host": id })) }
            if (is != Is::Stranger && (host || known)) || is == Is::Host { self.tell(o, &json!({ "came": id })) }
        }
        if host { self.tell(t, &json!({ "portal": if open { "open" } else { "shut" } })) }
        true
    }

    fn command(&mut self, room: &str, cmd: &str, v: &Value) {
        let Some(r) = self.rooms.get_mut(room) else { return };
        match cmd {
            "portal" => {
                r.open = v["open"] == true;
                let (open, host) = (r.open, r.host);
                if !open { for o in r.here.values().copied().collect::<Vec<_>>() { if self.conns.get(&o).is_some_and(|c| c.is == Is::Stranger) { self.dismiss(o, SHUT, None) } } }
                if let Some(h) = host { self.tell(h, &json!({ "portal": if open { "open" } else { "shut" } })) }
            }
            "let" => {
                let Some(new) = pass(&v["pass"]) else { return };
                let Some((id, o)) = v["id"].as_u64().and_then(|n| u32::try_from(n).ok()).and_then(|n| Some((n, *r.here.get(&n)?))) else { return };
                let is = |o: &usize| self.conns.get(o).map(|c| c.is);
                let was = is(&o);
                if was == Some(Is::Host) || r.passes.len() >= PASSES || r.here.values().filter(|o| is(o) == Some(Is::In)).count() >= self.how.people { return }
                r.passes.insert(new.clone());
                let others: Vec<(u32, usize)> = r.here.iter().filter(|(k, o)| **k != id && is(o) == Some(Is::In)).map(|(k, o)| (*k, *o)).collect();
                if let Some(c) = self.conns.get_mut(&o) { (c.is, c.pass) = (Is::In, new.clone()) }
                self.tell(o, &json!({ "pass": new }));
                if was == Some(Is::In) { return }
                for (k, p) in others { self.tell(o, &json!({ "came": k })); self.tell(p, &json!({ "came": id })) }
            }
            "drop" => {
                let Some(p) = pass(&v["pass"]).filter(|p| r.passes.remove(p)) else { return };
                for o in r.here.values().copied().collect::<Vec<_>>() { if self.conns.get(&o).is_some_and(|c| c.pass == p) { self.dismiss(o, WRONG, None) } }
            }
            "quit" => self.end(room, OVER),
            _ => {}
        }
    }

    /// Forgets the room.
    fn end(&mut self, room: &str, code: u16) {
        let Some(r) = self.rooms.remove(room) else { return };
        self.count(r.maker, |n| n.2 -= 1);
        for o in r.here.into_values() { self.dismiss(o, code, (code == OVER).then(|| json!({ "over": true }))) }
    }

    /// Takes someone out of their room, and says so to those who knew.
    fn leave(&mut self, t: usize) {
        let Some(c) = self.conns.get_mut(&t) else { return };
        let (id, is, room) = (c.id, c.is, c.room.clone());
        if id == 0 { return }
        (c.id, c.is) = (0, Is::Stranger);
        let Some(r) = self.rooms.get_mut(&room) else { return };
        if r.here.get(&id) != Some(&t) { return }
        r.here.remove(&id);
        let was = r.host == Some(t);
        if was { (r.host, r.alone) = (None, Some(Instant::now())) }
        for o in r.here.values().copied().collect::<Vec<_>>() {
            let to = self.conns.get(&o).map(|c| c.is);
            if to == Some(Is::Host) || (is != Is::Stranger && to == Some(Is::In)) || was { self.tell(o, &json!({ "gone": id })) }
            if was { self.tell(o, &json!({ "host": 0 })) }
        }
    }

    fn drop_conn(&mut self, t: usize, poll: &Poll) {
        self.leave(t);
        let Some(mut c) = self.conns.remove(&t) else { return };
        if c.until.is_some() { self.new -= 1; self.count(c.from, |n| n.1 -= 1) }
        self.count(c.from, |n| n.0 -= 1);
        if let Some(s) = c.socket() { let _ = poll.registry().deregister(s); }
    }

    fn tidy(&mut self) {
        let now = Instant::now();
        let mut late = vec![];
        for (t, c) in &mut self.conns {
            if c.until.is_some_and(|u| u < now) || now - c.heard > self.how.quiet || c.leaving.is_some_and(|l| now - l > Duration::from_secs(3)) { late.push(*t); continue }
            if c.until.is_none() && now - c.pinged > self.how.pings { c.pinged = now; c.q.push_front((Message::Ping(vec![].into()), 0)); self.dirty.insert(*t); }
        }
        for t in late { if let Some(c) = self.conns.get_mut(&t) { c.ws = Ws::Gone } self.dirty.insert(t); }
        // Nobody said it's over, so those still connected directly carry on, and a host who comes back makes it again.
        let over: Vec<String> = self.rooms.iter().filter(|(_, r)| r.alone.is_some_and(|a| r.here.is_empty() || now - a > self.how.host_gone)).map(|(k, _)| k.clone()).collect();
        for r in over { self.end(&r, SHUT) }
    }
}

impl Conn {
    fn shake(&mut self, m: Mid) {
        self.ws = match m.handshake() { Ok(ws) => Ws::Open(Box::new(ws)), Err(HandshakeError::Interrupted(m)) => Ws::Shaking(Box::new(m)), Err(_) => Ws::Gone };
    }
    fn push(&mut self, m: Message, from: u32) {
        self.queued += m.len();
        if from != 0 { *self.by.entry(from).or_default() += m.len() }
        self.q.push_back((m, from));
    }
    fn write(&mut self) -> bool {
        let Ws::Open(ws) = &mut self.ws else { return true };
        while !self.stuck {
            match ws.flush() { Ok(()) => {} Err(e) if waits(&e) => { self.stuck = true; break } Err(_) => return false }
            let Some((m, from)) = self.q.pop_front() else { return true };
            let n = m.len();
            self.queued = self.queued.saturating_sub(n);
            if let Some(b) = self.by.get_mut(&from) { *b -= n.min(*b); if *b == 0 { self.by.remove(&from); } }
            match ws.write(m) { Ok(()) => {} Err(e) if waits(&e) => self.stuck = true, Err(_) => return false }
        }
        true
    }
    fn socket(&mut self) -> Option<&mut TcpStream> {
        match &mut self.ws { Ws::Open(w) => Some(&mut w.get_mut().tcp), Ws::Shaking(m) => Some(&mut m.get_mut().get_mut().tcp), Ws::Reading(t, _) => Some(t), Ws::Gone => None }
    }
}

// ---------- how someone looks from outside ----------

/// Answers a STUN question with the address it came from.
pub fn stun(q: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
    let ip = home_v4(from.ip());
    let bad_ip = ip.is_unspecified() || ip.is_multicast() || matches!(ip, IpAddr::V4(v) if v.is_broadcast());
    if from.port() == 0 || bad_ip || q.len() < 20 || q[..2] != [0, 1] || q[4..8] != [0x21, 0x12, 0xa4, 0x42] || q.len() != 20 + u16::from_be_bytes([q[2], q[3]]) as usize { return None }
    let from = SocketAddr::new(ip, from.port());
    let mask = &q[4..20];
    let mut a = vec![0, if from.is_ipv4() { 1 } else { 2 }];
    a.extend((from.port() ^ 0x2112).to_be_bytes());
    let ip = match from.ip() { IpAddr::V4(v) => v.octets().to_vec(), IpAddr::V6(v) => v.octets().to_vec() };
    a.extend(ip.iter().zip(mask).map(|(a, b)| a ^ b));
    let mut out = vec![1, 1];
    out.extend((a.len() as u16 + 4).to_be_bytes());
    out.extend(mask);
    out.extend([0, 0x20]);
    out.extend((a.len() as u16).to_be_bytes());
    out.extend(a);
    Some(out)
}
fn home_v4(ip: IpAddr) -> IpAddr { match ip { IpAddr::V6(v) => v.to_ipv4_mapped().map_or(ip, IpAddr::V4), v => v } }

// ---------- everything ----------

/// Runs until `stop`. `ready` hears the address once it's listening, and the one for STUN.
pub fn run(s: Setup, stop: &AtomicBool, ready: impl FnOnce(SocketAddr, Option<SocketAddr>)) -> io::Result<()> {
    let (door, udp) = (Token(0), Token(1));
    let mut poll = Poll::new()?;
    let mut l = TcpListener::bind(s.listen)?;
    poll.registry().register(&mut l, door, Interest::READABLE)?;
    let u = match s.stun { Some(a) => { let mut u = UdpSocket::bind(a)?; poll.registry().register(&mut u, udp, Interest::READABLE)?; Some(u) } None => None };
    ready(l.local_addr()?, u.as_ref().and_then(|u| u.local_addr().ok()));
    let mut r = Relay { only: s.only, carried: s.carried, conns: HashMap::new(), rooms: HashMap::new(), next: 2, how: s.limits, proxy: s.behind_proxy, stun: u.as_ref().and_then(|u| u.local_addr().ok()).map(|a| a.port()), from: HashMap::new(), new: 0, dirty: HashSet::new(), held: BTreeSet::new() };
    let mut events = Events::with_capacity(1024);
    let (mut tidied, mut knocking, mut asked) = (Instant::now(), false, false);
    while !stop.load(SeqCst) {
        let half = Duration::from_millis(500);
        let wait = if asked || !r.dirty.is_empty() { Duration::ZERO } else { r.held.first().map_or(half, |h| (h.0.saturating_duration_since(Instant::now()) + Duration::from_millis(1)).min(half)) };
        if let Err(e) = poll.poll(&mut events, Some(wait)) { if e.kind() != ErrorKind::Interrupted { return Err(e) } }
        for e in &events {
            if e.token() == door { knocking = true
            } else if e.token() == udp { asked = true
            } else if let Some(c) = r.conns.get_mut(&e.token().0) {
                if e.is_readable() { c.readable = true }
                if e.is_writable() { c.stuck = false }
                r.dirty.insert(e.token().0);
            }
        }
        // Some at a time, so a flood of STUN questions can never starve the rooms. The rest wait for the next round.
        for _ in 0..if asked { 64 } else { 0 } {
            let mut b = [0; 600];
            let Some((n, from)) = u.as_ref().and_then(|u| u.recv_from(&mut b).ok()) else { asked = false; break };
            if let (Some(a), Some(u)) = (stun(&b[..n], from), &u) { let _ = u.send_to(&a, from); }
        }
        while knocking {
            match l.accept() {
                Ok((mut tcp, from)) => {
                    let t = r.next;
                    r.next += 1;
                    if poll.registry().register(&mut tcp, Token(t), Interest::READABLE | Interest::WRITABLE).is_ok() { r.accept(tcp, from.ip(), t) }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => knocking = false,
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionAborted | ErrorKind::Interrupted) => {}
                Err(_) => { std::thread::sleep(Duration::from_millis(5)); break } // out of file handles: try again once some have closed
            }
        }
        while r.held.first().is_some_and(|h| h.0 <= Instant::now()) { if let Some((_, t)) = r.held.pop_first() { if let Some(c) = r.conns.get_mut(&t) { c.held = false; r.dirty.insert(t); } } }
        if tidied.elapsed() > Duration::from_millis(500) { r.tidy(); tidied = Instant::now() }
        for t in std::mem::take(&mut r.dirty) { if !r.work(t) { r.drop_conn(t, &poll) } }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stun_rejects_port_zero_and_non_unicast() {
        let mut req = [0u8; 20];
        req[1] = 1;
        req[4..8].copy_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
        assert!(stun(&req, "203.0.113.5:40000".parse().unwrap()).is_some());
        for bad in ["203.0.113.5:0", "0.0.0.0:40000", "255.255.255.255:40000", "224.0.0.1:40000", "[::]:40000", "[ff02::1]:40000"] {
            assert!(stun(&req, bad.parse().unwrap()).is_none(), "{bad}");
        }
    }
}
