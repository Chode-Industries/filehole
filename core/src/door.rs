//! Meeting without anyone's server: the room runs on the computer of the person who opened it, and ends with them.
//!
//! How it goes: both programs go to a few public torrent trackers under a number that only those with the link can work out. The guest
//! leaves a sealed note there with its addresses, the tracker passes it to the host, and the host's answer comes back the same way. Then
//! both ask at each other's addresses with small signed questions, which opens the way through their routers, and the guest starts QUIC.
//! From there on the tracker is out of it.
//!
//! What comes through is plain bytes for the relay inside the host's program (see `relay/`), which treats everyone as a stranger until the
//! host lets them in. The guest accepts only the certificate whose fingerprint is in its link, so nobody else can pose as the host.
//!
//! A tracker sees both internet addresses and a random number. It can't read the notes, and it forgets the number when the host goes.
//! Whoever goes to it through Tor doesn't show it their address either. The two of them see each other's, as they connect directly.
use crate::crypto::{b64url, hmac, random, sha256, unb64, Sealer};
use crate::quic::{addresses, bind, probe, read_probe, Me, Sock, STUN};
use crate::socket::{In, Place, Socket};
use bytes::{Bytes, BytesMut};
use mio::net::{TcpListener, TcpStream};
use mio::{Events, Interest, Poll, Token, Waker};
use quinn_proto as quic;
use quinn_udp::{RecvMeta, UdpSockRef, UdpSocketState, BATCH_SIZE};
use serde_json::{json, Value};
use crate::tor::Tor;
use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, IoSliceMut, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Free, open to anyone, and run by different people. Each one we go to learns our address, so only the first `FIRST` are used while either
/// of them answers. The last two are behind Cloudflare, which sees what they see.
const TRACKERS: [&str; 4] = ["wss://tracker.webtorrent.dev/", "wss://open.ftorrent.com/", "wss://tracker.openwebtorrent.com/", "wss://webtorrent.opentrackr.com/announce"];
const FIRST: usize = 2;
const PATIENCE: Duration = Duration::from_secs(8); // before the others are tried
const NOTE: usize = 700; // every note is this long, so its length says nothing
const MOST_ADDRESSES: usize = 16;
const SEEK: Duration = Duration::from_secs(40); // how long someone's addresses are tried
const STUCK: Duration = Duration::from_secs(6); // before the router is asked for help
const CHUNK: usize = 64 << 10;
const MOST_LINES: usize = 64;
const LINES_EACH: usize = 4; // from one address
const MAX_SEEK: usize = 64;
const NOTES_EACH: u32 = 6; // from one person in two seconds
const MAX_PROBES_PER_TICK: usize = 32;
const STREAMS: u32 = 8;
const IDLE: Duration = Duration::from_secs(20); // a line with nothing on it
const FRESH: Duration = Duration::from_secs(20); // how often we look at our own address again
/// The name of the one room behind a door. Its relay has only that one.
pub const ONLY: &str = "AAAAAAAAAAAAAAAAAAAAAA";

/// Where to meet. FILEHOLE_TRACKERS=ws://... names others, for tests or for people who run their own; both sides need the same.
pub(crate) fn trackers() -> Vec<String> {
    match std::env::var("FILEHOLE_TRACKERS") { Ok(t) if !t.trim().is_empty() => t.split(',').map(|t| t.trim().to_string()).collect(), _ => TRACKERS.map(String::from).to_vec() }
}

enum Msg { Opened(Option<crate::router::Opening>), Tracker(usize, u64, In), Stun(Vec<SocketAddr>), Stop }

/// Dropping it closes everything, and the trackers forget the room.
pub struct Door { tx: Mutex<Sender<Msg>>, waker: Arc<Waker>, t: Option<JoinHandle<()>>, up: Arc<AtomicUsize>, /// The fingerprint for the link.
    pub print: String, /// Guest: where the room is on this computer.
    pub port: u16, carried: Arc<AtomicU64>, relay: Option<(Arc<AtomicBool>, JoinHandle<()>)> }

enum Role { Host(SocketAddr), Guest(TcpListener, String) }

const FAILED: &str = "Couldn’t start.";

impl Door {
    /// Starts the room's relay in this program and a door to it. Returns the port the host itself uses.
    pub fn host(room: &[u8], token: &[u8], tor: Option<Tor>) -> Result<Door, String> {
        let (stop, (tx, rx)) = (Arc::new(AtomicBool::new(false)), channel());
        let carried = Arc::new(AtomicU64::new(0));
        let mut l = hole_relay::Limits::default();
        // Everyone seems to come from this computer. How many come from one address is counted at the door.
        (l.rooms, l.each, l.each_new, l.new, l.each_rooms, l.door_each) = (1, 1000, 64, 64, 1, l.door);
        let setup = hole_relay::Setup { listen: (Ipv4Addr::LOCALHOST, 0).into(), behind_proxy: false, stun: None, only: Some(crate::crypto::room_id(token)), carried: Some(carried.clone()), limits: l };
        let s = stop.clone();
        let t = std::thread::Builder::new().name("relay".into()).spawn(move || { let _ = hole_relay::run(setup, &s, |a, _| { let _ = tx.send(a); }); }).map_err(|_| FAILED)?;
        let at = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| FAILED)?;
        let mut d = Door::start(room, Role::Host(at), tor).ok_or(FAILED)?;
        (d.port, d.relay, d.carried) = (at.port(), Some((stop, t)), carried);
        Ok(d)
    }

    /// `print`: the fingerprint in the link.
    pub fn guest(room: &[u8], print: &str, tor: Option<Tor>) -> Result<Door, String> {
        let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| FAILED)?;
        l.set_nonblocking(true).map_err(|_| FAILED)?;
        let port = l.local_addr().map_err(|_| FAILED)?.port();
        let mut d = Door::start(room, Role::Guest(TcpListener::from_std(l), print.into()), tor).ok_or(FAILED)?;
        d.port = port;
        Ok(d)
    }

    fn start(room: &[u8], mut role: Role, tor: Option<Tor>) -> Option<Door> {
        let me = Me::new(STREAMS)?;
        let poll = Poll::new().ok()?;
        let waker = Arc::new(Waker::new(poll.registry(), Token(0)).ok()?);
        if let Role::Guest(l, _) = &mut role { poll.registry().register(l, Token(1), Interest::READABLE).ok()?; }
        let (tx, rx) = channel();
        let (up, print) = (Arc::new(AtomicUsize::new(0)), b64url(&me.print[..16]));
        let host = matches!(role, Role::Host(_));
        let server = if host { Some(Arc::new(me.anyone()?)) } else { None };
        let word = random::<16>();
        let w = Work {
            poll, rx, tx: tx.clone(), waker: waker.clone(), role, end: quic::Endpoint::new(me.endpoint.clone(), server, true, None), me,
            ask: hmac(room, "door question"), seal: Sealer::new(room, b"", "door note"), hash: name(&hmac(room, "tracker number")), peer: name(&hmac(&word, "peer")),
            trackers: trackers().into_iter().map(|url| Tracker { url, socket: None, line: 0, up: false, tries: 0, next: Some(Instant::now()) }).collect(), up: up.clone(),
            tor, socks: vec![], next_token: 2, seek: HashMap::new(), peer_seen: HashMap::new(), known: HashMap::new(), asked: HashMap::new(), lines: HashMap::new(), tubes: HashMap::new(), waiting: vec![], going: None, far: None,
            stuck: None, asked_router: false, opening: None, stun: vec![], without: Some(Instant::now()), looked: None, fresh: Instant::now(), beat: Instant::now(),
        };
        let t = std::thread::Builder::new().name("door".into()).spawn(move || w.run()).ok()?;
        Some(Door { tx: Mutex::new(tx), waker, t: Some(t), up, print, port: 0, carried: Arc::default(), relay: None })
    }

    /// Bytes that people who can't connect directly have sent each other through us.
    pub fn carried(&self) -> u64 { self.carried.load(SeqCst) }
    /// How many trackers know about us now.
    pub fn trackers(&self) -> usize { self.up.load(SeqCst) }
}

impl Drop for Door {
    fn drop(&mut self) {
        if let Ok(tx) = self.tx.lock() { let _ = tx.send(Msg::Stop); }
        let _ = self.waker.wake();
        if let Some(t) = self.t.take() { let _ = t.join(); }
        if let Some((stop, t)) = self.relay.take() { stop.store(true, SeqCst); let _ = t.join(); }
    }
}

/// Twenty letters, as trackers want them.
fn name(b: &[u8; 32]) -> String { b[..20].iter().map(|b| b"abcdefghijklmnopqrstuvwxyzABCDEF"[*b as usize % 32] as char).collect() }

struct Tracker { url: String, socket: Option<Arc<Socket>>, line: u64, up: bool, tries: u32, next: Option<Instant> }

/// One QUIC connection.
struct Far { c: quic::Connection, sock: usize, from: IpAddr, up: bool, unsent: Option<(quic::Transmit, Vec<u8>)>, due: Option<Instant>, empty: Option<Instant> }

/// One stream, joined to one connection on this computer.
struct Tube { tcp: TcpStream, token: Token, out: Bytes, back: Bytes, /// It may have something, and it may take something.
    reads: bool, writes: bool, /// Nothing more in that direction.
    out_over: bool, back_over: bool }

type Way = (quic::ConnectionHandle, quic::StreamId);

struct Work {
    poll: Poll, rx: Receiver<Msg>, tx: Sender<Msg>, waker: Arc<Waker>, role: Role, end: quic::Endpoint, me: Me,
    ask: [u8; 32], seal: Sealer, hash: String, peer: String, trackers: Vec<Tracker>, up: Arc<AtomicUsize>,
    /// The trackers are reached through this, or not at all.
    tor: Option<Tor>,
    socks: Vec<Sock>, next_token: usize,
    /// Addresses being tried: until when, when next, and how often so far.
    seek: HashMap<SocketAddr, (Instant, Instant, u32)>,
    /// How many notes someone has sent lately, so a leaked link cannot flood outbound probes. A few in a row are normal: one comes by
    /// each tracker, and the first can be from before they knew their address from outside.
    peer_seen: HashMap<String, (Instant, u32)>,
    /// Who has shown that they have the link, from which address, on which socket.
    known: HashMap<(usize, SocketAddr), Instant>,
    asked: HashMap<[u8; 8], (usize, SocketAddr, Instant)>,
    lines: HashMap<quic::ConnectionHandle, Far>, tubes: HashMap<Way, Tube>,
    /// Guest: connections of our own program that wait for the line, the line itself or the one being tried, and the host's fingerprint.
    waiting: Vec<TcpStream>, going: Option<(quic::ConnectionHandle, Instant)>, far: Option<[u8; 32]>,
    /// Since when someone who came hasn't got through. Then the router is asked to let them in, once.
    stuck: Option<Instant>, asked_router: bool, opening: Option<crate::router::Opening>,
    stun: Vec<SocketAddr>, /// Since when none of the first trackers has answered.
    without: Option<Instant>, looked: Option<Instant>, fresh: Instant, beat: Instant,
}

impl Work {
    fn host(&self) -> bool { matches!(self.role, Role::Host(_)) }

    fn run(mut self) {
        let mut events = Events::with_capacity(256);
        let mut bufs = vec![vec![0u8; 65536]; BATCH_SIZE];
        let mut ready: HashSet<Token> = HashSet::new();
        self.sockets();
        self.look_up();
        loop {
            let now = Instant::now();
            let due = self.lines.values().filter_map(|l| l.due).chain(self.seek.values().map(|s| s.1)).chain(self.trackers.iter().filter_map(|t| t.next)).chain(self.socks.iter().filter_map(|s| s.next)).min();
            let wait = if ready.is_empty() { due.map_or(Duration::from_secs(1), |d| d.saturating_duration_since(now).min(Duration::from_secs(1))) } else { Duration::ZERO };
            if let Err(e) = self.poll.poll(&mut events, Some(wait)) { if e.kind() != ErrorKind::Interrupted { return } }
            for e in &events {
                let t = e.token();
                if t == Token(0) { continue }
                if let Some(s) = self.socks.iter_mut().find(|s| s.token == t) { if e.is_readable() { ready.insert(t); } if e.is_writable() { s.full = false } continue }
                if let Some(b) = self.tubes.values_mut().find(|b| b.token == t) { b.reads |= e.is_readable(); b.writes |= e.is_writable() }
            }
            while let Ok(m) = self.rx.try_recv() {
                match m {
                    Msg::Tracker(k, line, m) => self.tracker(k, line, m),
                    Msg::Stun(l) => { self.stun = l; for s in &mut self.socks { if s.seen.is_none() { s.next = Some(now) } } }
                    Msg::Opened(o) => self.opening = o,
                    Msg::Stop => return self.stop(),
                }
            }
            self.accept();
            ready.retain(|t| match self.socks.iter().position(|s| s.token == *t) { Some(k) => self.read(k, &mut bufs), None => false });
            self.clock();
            self.work();
        }
    }

    fn stop(mut self) {
        // The relay's last words may still be on their way out.
        let t = Instant::now();
        let mut events = Events::with_capacity(64);
        let mut bufs = vec![vec![0u8; 65536]; BATCH_SIZE];
        while !self.tubes.is_empty() && t.elapsed() < Duration::from_millis(500) {
            let _ = self.poll.poll(&mut events, Some(Duration::from_millis(10)));
            for s in &mut self.socks { s.full = false }
            for b in self.tubes.values_mut() { (b.reads, b.writes) = (true, true) }
            for k in 0..self.socks.len() { self.read(k, &mut bufs); }
            self.work();
        }
        for t in &self.trackers { if let Some(s) = t.socket.as_ref().filter(|_| t.up) { s.text(json!({ "action": "announce", "info_hash": self.hash, "peer_id": self.peer, "event": "stopped", "uploaded": 0, "downloaded": 0, "left": 1 }).to_string()) } }
        let now = Instant::now();
        for l in self.lines.values_mut() { l.c.close(now, 0u32.into(), Bytes::new()); let mut b = vec![]; while let Some(t) = l.c.poll_transmit(now, 1, &mut b) { self.socks[l.sock].send(&t, &b); b.clear() } }
        for t in &self.trackers { if let Some(s) = &t.socket { s.close() } }
        for t in &self.trackers { if let Some(s) = &t.socket { let w = Instant::now(); while t.up && !s.done() && w.elapsed() < Duration::from_millis(300) { std::thread::sleep(Duration::from_millis(5)) } } }
        self.up.store(0, SeqCst);
    }

    // ---------- our own addresses ----------

    /// One socket for each address this computer has now. Those of addresses that are gone stay until the end; they do no harm.
    fn sockets(&mut self) {
        for ip in addresses() {
            if self.socks.iter().any(|s| s.here.ip() == ip) || self.socks.len() >= 32 { continue }
            let Some((mut udp, here)) = bind(ip) else { continue };
            let Ok(how) = UdpSocketState::new(UdpSockRef::from(&udp)) else { continue };
            let token = Token(self.next_token);
            if self.poll.registry().register(&mut udp, token, Interest::READABLE | Interest::WRITABLE).is_err() { continue }
            self.next_token += 1;
            self.socks.push(Sock { udp, how, token, here, full: false, ask: random(), tries: 0, next: (!self.stun.is_empty()).then(Instant::now), seen: None, again: false });
        }
    }

    /// The STUN servers' names, not on this thread.
    fn look_up(&mut self) {
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(if self.stun.is_empty() { 10 } else { 3600 })) || self.socks.iter().all(|s| s.here.ip().is_loopback()) { return }
        self.looked = Some(Instant::now());
        let (tx, w) = (self.tx.clone(), self.waker.clone());
        let _ = std::thread::Builder::new().name("names".into()).spawn(move || {
            let l: Vec<_> = STUN.iter().flat_map(|s| crate::outside::find_at(s)).collect();
            if !l.is_empty() { let _ = tx.send(Msg::Stun(l)); let _ = w.wake(); }
        });
    }

    fn note(&self) -> String {
        let mut all: Vec<String> = self.opening.iter().map(|o| SocketAddr::from(o.outside)).chain(self.socks.iter().flat_map(|s| s.seen.into_iter().chain(Some(s.here)))).map(|a| a.to_string()).collect();
        all.dedup();
        all.truncate(MOST_ADDRESSES);
        let mut v = json!({ "a": all });
        if self.host() { v["p"] = b64url(&self.me.print).into() }
        let mut s = v.to_string();
        while s.len() < NOTE { s.push(' ') }
        b64url(&self.seal.seal(s.as_bytes(), if self.host() { "host" } else { "guest" }))
    }

    // ---------- trackers ----------

    fn dial(&mut self, k: usize) {
        let t = &mut self.trackers[k];
        t.next = None;
        let (tls, rest) = match t.url.strip_prefix("wss://") { Some(r) => (true, r), None => (false, t.url.strip_prefix("ws://").unwrap_or("")) };
        let (at, path) = rest.split_once('/').unwrap_or((rest, ""));
        let Some(place) = Place::parse(&format!("http{}://{at}", if tls { "s" } else { "" })).filter(Place::fine) else { return };
        let place = Place { tor: self.tor.clone(), ..place };
        t.line += 1;
        let (line, tx, w) = (t.line, self.tx.clone(), self.waker.clone());
        t.socket = Some(Socket::dial(place, path.into(), move |m| { let _ = tx.send(Msg::Tracker(k, line, m)); let _ = w.wake(); }));
        // It goes out as soon as the line is there.
        self.announce(k, true);
    }

    fn announce(&mut self, k: usize, first: bool) {
        let guest = !self.host();
        let mut m = json!({ "action": "announce", "info_hash": self.hash, "peer_id": self.peer, "uploaded": 0, "downloaded": 0, "left": 1, "numwant": 0, "offers": [] });
        if guest {
            // Each goes to another one in the room, and other guests don't answer. So enough to reach the host.
            let note = self.note();
            m["offers"] = (0..8).map(|_| json!({ "offer_id": name(&sha256(&random::<16>())), "offer": { "type": "offer", "sdp": note } })).collect::<Vec<_>>().into();
            m["numwant"] = 8.into();
        }
        if first { m["event"] = "started".into() }
        let t = &mut self.trackers[k];
        if let Some(s) = &t.socket { s.text(m.to_string()) }
        t.next = Some(Instant::now() + if guest { Duration::from_secs(if t.tries < 4 { 4 } else { 15 }) } else { Duration::from_secs(45) });
        if guest { t.tries += 1 }
    }

    fn tracker(&mut self, k: usize, line: u64, m: In) {
        if self.trackers[k].line != line { return }
        match m {
            In::Closed(_) => {
                let t = &mut self.trackers[k];
                let wait = if t.up { 2 } else { 5u64 << t.tries.min(4) };
                (t.socket, t.up, t.tries, t.next) = (None, false, t.tries + 1, Some(Instant::now() + Duration::from_secs(wait)));
                self.count();
            }
            In::Binary(_) => {}
            In::Text(t) => {
                if t.len() > 20_000 { return }
                let Ok(v) = serde_json::from_str::<Value>(&t) else { return };
                if v["info_hash"].as_str() != Some(&self.hash) { return }
                if !self.trackers[k].up { (self.trackers[k].up, self.trackers[k].tries) = (true, 0); self.count() }
                if v["peer_id"].as_str() == Some(&self.peer) { return }
                let (what, from) = if self.host() { ("offer", "guest") } else { ("answer", "host") };
                let Some(o) = v[what]["sdp"].as_str().and_then(unb64).and_then(|u| self.seal.open(&u, from)).and_then(|u| serde_json::from_slice::<Value>(&u).ok()) else { return };
                if let Role::Guest(_, print) = &self.role {
                    // Someone else with the link can answer too. Only the host's fingerprint is the one in the link.
                    let Some(p) = o["p"].as_str().and_then(unb64).and_then(|p| <[u8; 32]>::try_from(p).ok()).filter(|p| b64url(&p[..16]) == *print) else { return };
                    self.far = Some(p);
                }
                let now = Instant::now();
                if let Some(pid) = v["peer_id"].as_str() {
                    if self.peer_seen.len() >= 256 { self.peer_seen.retain(|_, s| now.saturating_duration_since(s.0) < Duration::from_secs(30)); }
                    if self.peer_seen.len() < 256 || self.peer_seen.contains_key(pid) {
                        let s = self.peer_seen.entry(pid.to_string()).or_insert((now, 0));
                        if now.saturating_duration_since(s.0) >= Duration::from_secs(2) { *s = (now, 0) }
                        s.1 += 1;
                        if s.1 > NOTES_EACH { return }
                    }
                }
                self.stuck.get_or_insert(now);
                for a in o["a"].as_array().into_iter().flatten().take(MOST_ADDRESSES).filter_map(|a| a.as_str()?.parse::<SocketAddr>().ok()) { self.try_at(a, now) }
                if self.host() {
                    let m = json!({ "action": "announce", "info_hash": self.hash, "peer_id": self.peer, "to_peer_id": v["peer_id"], "offer_id": v["offer_id"], "answer": { "type": "answer", "sdp": self.note() } });
                    if let Some(s) = &self.trackers[k].socket { s.text(m.to_string()) }
                }
            }
        }
    }
    fn count(&self) { self.up.store(self.trackers.iter().filter(|t| t.up).count(), SeqCst) }

    fn try_at(&mut self, a: SocketAddr, now: Instant) {
        let ip = a.ip();
        let here = self.socks.iter().any(|s| s.here.ip().is_loopback());
        if ip.is_unspecified() || ip.is_multicast() || a.port() < 1024 || matches!(ip, IpAddr::V4(v) if v.is_broadcast()) || (ip.is_loopback() && !here) || self.socks.iter().any(|s| s.here == a) { return }
        if self.seek.len() >= MAX_SEEK && !self.seek.contains_key(&a) { return }
        self.seek.entry(a).and_modify(|s| s.0 = now + SEEK).or_insert((now + SEEK, now, 0));
    }

    // ---------- time passing ----------

    fn clock(&mut self) {
        let now = Instant::now();
        // Once the guest has its line it needs no tracker, and nobody needs to hear of it.
        let there = !self.host() && self.line().is_some();
        if self.trackers.iter().take(FIRST).any(|t| t.up) { self.without = None } else if self.without.is_none() { self.without = Some(now) }
        let others = self.without.is_some_and(|t| now - t > if self.tor.is_some() { PATIENCE * 3 } else { PATIENCE });
        if there { self.without = Some(now) }
        for k in 0..self.trackers.len() {
            // Once one of the others is being used it stays, for those who found us there.
            if k >= FIRST && !others && self.trackers[k].socket.is_none() { self.trackers[k].next = None; continue }
            if there { if let Some(s) = self.trackers[k].socket.take() { s.text(json!({ "action": "announce", "info_hash": self.hash, "peer_id": self.peer, "event": "stopped", "uploaded": 0, "downloaded": 0, "left": 0 }).to_string()); s.close() } let t = &mut self.trackers[k]; (t.up, t.next, t.tries, t.line) = (false, None, 0, t.line + 1); continue }
            if self.trackers[k].socket.is_none() && self.trackers[k].next.is_none() { self.trackers[k].next = Some(now) }
            if self.trackers[k].next.is_some_and(|t| t <= now) { if self.trackers[k].socket.is_some() { self.announce(k, false) } else { self.dial(k) } }
        }
        for s in &mut self.socks { if s.next.is_some_and(|t| t <= now) { s.ask_stun(&self.stun, now) } }
        if now - self.fresh > FRESH && !there {
            // Routers forget, and people walk from one network to another.
            self.fresh = now;
            self.sockets();
            for s in &mut self.socks { (s.ask, s.tries, s.next, s.again) = (random(), 0, Some(now), true) }
            self.look_up();
        }
        if self.seek.is_empty() { self.stuck = None }
        if self.tor.is_none() && self.stuck.is_some_and(|t| now - t > STUCK) && !self.asked_router {
            self.asked_router = true;
            if let Some(SocketAddr::V4(here)) = self.socks.iter().map(|s| s.here).find(|h| matches!(h, SocketAddr::V4(v) if v.ip().is_private())) {
                let (tx, w) = (self.tx.clone(), self.waker.clone());
                // If the door has closed meanwhile, the opening is dropped right there, which closes it.
                let _ = std::thread::Builder::new().name("router".into()).spawn(move || { let _ = tx.send(Msg::Opened(crate::router::open(here))); let _ = w.wake(); });
            }
        }
        if self.opening.as_ref().is_some_and(|o| o.renew <= now) {
            if let Some(mut o) = self.opening.take() {
                let (tx, w) = (self.tx.clone(), self.waker.clone());
                let _ = std::thread::Builder::new().name("router".into()).spawn(move || { let fine = o.keep().is_ok(); let _ = tx.send(Msg::Opened(fine.then_some(o))); let _ = w.wake(); });
            }
        }
        self.seek.retain(|_, s| s.0 > now);
        let going = self.going.is_some();
        let mut sent_probes = 0usize;
        for (a, s) in self.seek.iter_mut().filter(|s| s.1.1 <= now) {
            if !going && sent_probes >= MAX_PROBES_PER_TICK { break }
            (s.1, s.2) = (now + Duration::from_millis(match s.2 { 0..=10 => 100, 11..=30 => 250, _ => 1000 }), s.2 + 1);
            if going { continue }
            for (k, sock) in self.socks.iter().enumerate().filter(|(_, k)| k.here.is_ipv4() == a.is_ipv4()) {
                if sent_probes >= MAX_PROBES_PER_TICK { break }
                let n = random::<8>();
                sock.say(*a, &probe(&self.ask, matches!(self.role, Role::Guest(..)), false, &n));
                self.asked.insert(n, (k, *a, now));
                sent_probes += 1;
            }
        }
        if now - self.beat > Duration::from_secs(1) {
            self.beat = now;
            self.asked.retain(|_, a| now - a.2 < Duration::from_secs(3));
            let on: HashSet<IpAddr> = self.lines.values().map(|l| l.from).collect();
            self.known.retain(|k, t| now - *t < Duration::from_secs(120) || on.contains(&k.1.ip()));
        }
        if self.going.is_some_and(|(h, t)| now - t > Duration::from_secs(6) && self.lines.get(&h).is_none_or(|l| !l.up)) { if let Some((h, _)) = self.going.take() { self.lose(h) } }
        for (h, l) in &mut self.lines {
            let used = self.tubes.keys().any(|t| t.0 == *h);
            if used || !matches!(self.role, Role::Host(_)) { l.empty = None } else if l.empty.get_or_insert(now).elapsed() > IDLE { l.c.close(now, 0u32.into(), Bytes::new()) }
            if l.due.is_some_and(|t| t <= now) { l.due = None; l.c.handle_timeout(now) }
        }
    }

    fn line(&self) -> Option<quic::ConnectionHandle> { self.going.map(|g| g.0).filter(|h| self.lines.get(h).is_some_and(|l| l.up)) }

    // ---------- packets ----------

    /// True if there may be more.
    fn read(&mut self, k: usize, bufs: &mut [Vec<u8>]) -> bool {
        let mut meta = [RecvMeta::default(); BATCH_SIZE];
        for _ in 0..16 {
            let got = {
                let s = &self.socks[k];
                let mut b: Vec<IoSliceMut> = bufs.iter_mut().map(|b| IoSliceMut::new(b)).collect();
                s.udp.try_io(|| s.how.recv(UdpSockRef::from(&s.udp), &mut b, &mut meta))
            };
            let n = match got {
                Ok(n) => n,
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused | ErrorKind::Interrupted) => continue,
                Err(_) => return false,
            };
            for (m, b) in meta.iter().zip(bufs.iter()).take(n) { for d in b[..m.len].chunks(m.stride.max(1)) { self.packet(k, m, d) } }
        }
        true
    }

    fn packet(&mut self, k: usize, m: &RecvMeta, d: &[u8]) {
        let (Some(&first), now, guest) = (d.first(), Instant::now(), !self.host()) else { return };
        if first & 0xc0 == 0 {
            if first != 0x10 { self.socks[k].stun_answer(d); return }
            let Some((answer, n)) = read_probe(&self.ask, !guest, d) else { return };
            if !answer {
                self.socks[k].say(m.addr, &probe(&self.ask, guest, true, &n));
                if self.known.len() < 4096 || self.known.contains_key(&(k, m.addr)) { self.known.insert((k, m.addr), now); }
                // It may be somewhere it doesn't know about itself.
                if guest && self.line().is_none() { self.try_at(m.addr, now) }
                return;
            }
            let Some((k2, to, _)) = self.asked.remove(&n) else { return };
            if k2 != k || to != m.addr { return }
            if !guest { self.seek.remove(&to); return }
            // The first to answer is the quickest way there.
            if self.going.is_some() { return }
            let Some(c) = self.far.and_then(|p| self.me.client(p)) else { return };
            let Ok((h, c)) = self.end.connect(now, c, to, "hole") else { return };
            self.known.insert((k, to), now);
            self.lines.insert(h, Far { c, sock: k, from: to.ip(), up: false, unsent: None, due: None, empty: None });
            self.going = Some((h, now));
            return;
        }
        if !self.known.contains_key(&(k, m.addr)) { return }
        let ecn = m.ecn.and_then(|e| quic::EcnCodepoint::from_bits(e as u8));
        let mut out = Vec::new();
        match self.end.handle(now, m.addr, None, ecn, BytesMut::from(d), &mut out) {
            Some(quic::DatagramEvent::ConnectionEvent(h, e)) => if let Some(l) = self.lines.get_mut(&h) { l.sock = k; l.c.handle_event(e) },
            Some(quic::DatagramEvent::NewConnection(i)) => {
                if guest || self.lines.len() >= MOST_LINES || self.lines.values().filter(|l| l.from == m.addr.ip()).count() >= LINES_EACH { return self.end.ignore(i) }
                match self.end.accept(i, now, &mut out, None) {
                    Ok((h, c)) => { self.lines.insert(h, Far { c, sock: k, from: m.addr.ip(), up: false, unsent: None, due: None, empty: None }); }
                    Err(e) => if let Some(t) = e.response { self.socks[k].send(&t, &out); },
                }
            }
            Some(quic::DatagramEvent::Response(t)) => { self.socks[k].send(&t, &out); }
            None => {}
        }
    }

    // ---------- bytes ----------

    /// Guest: our own program wants to talk to the room.
    fn accept(&mut self) {
        let Role::Guest(l, _) = &self.role else { return };
        while let Ok((s, _)) = l.accept() { let _ = s.set_nodelay(true); if self.waiting.len() < 4 { self.waiting.push(s) } }
        let Some(h) = self.line() else { return };
        while !self.waiting.is_empty() {
            let Some(s) = self.lines.get_mut(&h).and_then(|l| l.c.streams().open(quic::Dir::Bi)) else { return };
            let tcp = self.waiting.remove(0);
            self.join((h, s), tcp);
        }
    }

    fn join(&mut self, way: Way, mut tcp: TcpStream) {
        let token = Token(self.next_token);
        self.next_token += 1;
        if self.poll.registry().register(&mut tcp, token, Interest::READABLE | Interest::WRITABLE).is_err() { return }
        self.tubes.insert(way, Tube { tcp, token, out: Bytes::new(), back: Bytes::new(), reads: true, writes: true, out_over: false, back_over: false });
    }

    fn lose(&mut self, h: quic::ConnectionHandle) {
        if let Some(mut l) = self.lines.remove(&h) {
            let (now, mut b) = (Instant::now(), vec![]);
            if !l.c.is_closed() { l.c.close(now, 0u32.into(), Bytes::new()) }
            while let Some(t) = l.c.poll_transmit(now, 1, &mut b) { self.socks[l.sock].send(&t, &b); b.clear() }
            self.end.handle_event(h, quic::EndpointEvent::drained());
        }
        self.tubes.retain(|w, b| w.0 != h || { let _ = self.poll.registry().deregister(&mut b.tcp); false });
        if self.going.is_some_and(|g| g.0 == h) { self.going = None; let now = Instant::now(); for s in self.seek.values_mut() { (s.1, s.2) = (now, 0) } }
    }

    fn work(&mut self) {
        for h in self.lines.keys().copied().collect::<Vec<_>>() {
            // A fair share each, then the next.
            for _ in 0..32 { if !self.events(h) { break } if !(self.pump(h) | self.send(h)) { break } }
        }
    }

    /// False: it's gone.
    fn events(&mut self, h: quic::ConnectionHandle) -> bool {
        loop {
            let Some(l) = self.lines.get_mut(&h) else { return false };
            while let Some(e) = l.c.poll_endpoint_events() { if let Some(e) = self.end.handle_event(h, e) { l.c.handle_event(e) } }
            let Some(e) = l.c.poll() else { return true };
            match e {
                quic::Event::Connected => { l.up = true; self.stuck = None }
                quic::Event::ConnectionLost { .. } => { self.lose(h); return false }
                quic::Event::Stream(quic::StreamEvent::Opened { .. }) => {
                    while let Some(s) = self.lines.get_mut(&h).and_then(|l| l.c.streams().accept(quic::Dir::Bi)) {
                        let Role::Host(at) = self.role else { continue };
                        if let Ok(tcp) = TcpStream::connect(at) { let _ = tcp.set_nodelay(true); self.join((h, s), tcp) }
                    }
                }
                _ => {}
            }
        }
    }

    /// Moves bytes between the streams of one line and their connections here. True if any moved.
    fn pump(&mut self, h: quic::ConnectionHandle) -> bool {
        let Some(l) = self.lines.get_mut(&h) else { return false };
        let (mut moved, mut over) = (false, vec![]);
        for (w, b) in self.tubes.iter_mut().filter(|b| b.0.0 == h) {
            // Out: from here into the stream.
            while !b.out_over {
                if b.out.is_empty() {
                    if !b.reads { break }
                    let mut v = vec![0; CHUNK];
                    match b.tcp.read(&mut v) {
                        Ok(0) => { b.out_over = true; let _ = l.c.send_stream(w.1).finish(); moved = true; break }
                        Ok(n) => { v.truncate(n); b.out = v.into() }
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::NotConnected) => { b.reads = false; break }
                        Err(_) => { b.out_over = true; let _ = l.c.send_stream(w.1).finish(); moved = true; break }
                    }
                }
                match l.c.send_stream(w.1).write_chunks(std::slice::from_mut(&mut b.out)) { Ok(_) => moved = true, Err(quic::WriteError::Blocked) => break, Err(_) => b.out_over = true }
            }
            // Back: from the stream to here. What doesn't fit stays in the stream, and the far end notices.
            while !b.back_over {
                if b.back.is_empty() {
                    let mut r = l.c.recv_stream(w.1);
                    let Ok(mut parts) = r.read(true) else { b.back_over = true; break };
                    let got = parts.next(CHUNK);
                    let _ = parts.finalize();
                    match got {
                        Ok(Some(p)) => { b.back = p.bytes; moved = true }
                        Err(quic::ReadError::Blocked) => break,
                        Ok(None) | Err(_) => { b.back_over = true; let _ = b.tcp.shutdown(Shutdown::Write); break }
                    }
                }
                if !b.writes { break }
                match b.tcp.write(&b.back) {
                    Ok(n) => { let _ = b.back.split_to(n); }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::NotConnected) => { b.writes = false; break }
                    Err(_) => { b.back_over = true; b.back = Bytes::new(); let _ = l.c.recv_stream(w.1).stop(0u32.into()); }
                }
            }
            if b.out_over && b.back_over { over.push(*w) }
        }
        for w in over { if let Some(mut b) = self.tubes.remove(&w) { let _ = self.poll.registry().deregister(&mut b.tcp); } }
        moved
    }

    /// True if anything went out.
    fn send(&mut self, h: quic::ConnectionHandle) -> bool {
        let Some(l) = self.lines.get_mut(&h) else { return false };
        let s = &mut self.socks[l.sock];
        if let Some((t, b)) = l.unsent.take() { if s.full || !s.send(&t, &b) { l.unsent = Some((t, b)) } }
        let (now, mut sent, mut b) = (Instant::now(), false, Vec::new());
        for _ in 0..16 {
            if s.full || l.unsent.is_some() { break }
            b.clear();
            let Some(t) = l.c.poll_transmit(now, s.how.max_gso_segments().min(32), &mut b) else { break };
            if !s.send(&t, &b[..t.size]) { l.unsent = Some((t, b.clone())) }
            sent = true;
        }
        l.due = l.c.poll_timeout();
        sent
    }
}
