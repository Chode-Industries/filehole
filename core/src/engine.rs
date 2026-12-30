//! What sending and receiving share: threads for reading, hashing and saving, a clock, speed limits and the small messages about lanes.
use crate::pipe::{Json, LaneMaker};
use std::collections::{BinaryHeap, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Bytes in a piece, the unit that is asked for, checked and passed on.
/// Every 16 KB of it can be proven right by itself (bao.rs).
pub const PIECE: usize = crate::bao::PIECE_SIZE;
/// Connections to one person for files. One is enough: QUIC carries many messages at once without any holding up the rest.
pub const LANES: usize = 1;
/// In a frame, instead of a place: I don't have it. As a request: never mind that piece.
pub(crate) const NONE: u32 = 0xffff_fffe;
pub(crate) const READY: u32 = 0xffff_ffff;
pub(crate) const DROP: u32 = 0x8000_0000;

pub type Sum = [u8; 32];
/// Pieces in a transfer of `total` bytes (padding included).
pub fn piece_count(total: u64) -> u32 { total.div_ceil(PIECE as u64).min((DROP - 1) as u64) as u32 }
pub(crate) fn piece_size(total: u64, i: u32) -> usize { total.saturating_sub(i as u64 * PIECE as u64).min(PIECE as u64) as usize }
/// Nothing here leaves half-done state behind, so a lock from a thread that panicked is still good.
pub(crate) fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

// ---------- what can go wrong ----------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Nothing, TooMany, CantRead, Changed, CantWrite, Full, Damaged, Stopped, /// A file that was already there changed while we were relying on it. Never shown: everything is looked at again.
    Moved }

/// `file` is its place in the list of files. The text never names it, so it's safe anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trouble { pub kind: Kind, pub file: Option<usize> }

impl Trouble {
    pub fn new(kind: Kind) -> Self { Trouble { kind, file: None } }
    pub fn at(kind: Kind, file: usize) -> Self { Trouble { kind, file: Some(file) } }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            Kind::Nothing => "There’s nothing in there to send",
            Kind::TooMany => "That’s too many files for one go",
            Kind::CantRead => "A file couldn’t be read. It may have moved or be open in another program",
            Kind::Moved => "A file in the folder changed meanwhile",
            Kind::Changed => "A file changed since it was offered. Send it again",
            Kind::CantWrite => "A file couldn’t be saved there",
            Kind::Full => "There isn’t enough free space there",
            Kind::Damaged => "Pieces keep arriving damaged",
            Kind::Stopped => "It was stopped",
        })
    }
}
impl std::error::Error for Trouble {}

// ---------- messages about lanes ----------
#[derive(Clone, Debug, PartialEq)]
pub enum Sig { Lane { g: u64, n: u32, d: Json }, End { g: u64 } }

impl Sig {
    /// From a `sigS` or `sigD` message; whatever else is in it is left alone.
    pub fn from_json(m: &Json) -> Option<Sig> {
        let g = m.get("g")?.as_u64().filter(|g| *g < 1 << 53)?;
        if m.get("x").is_some_and(|x| x.as_u64().unwrap_or(0) != 0 || x.as_bool() == Some(true)) { return Some(Sig::End { g }) }
        let n = m.get("n")?.as_u64().filter(|n| *n < LANES as u64)? as u32;
        Some(Sig::Lane { g, n, d: m.get("d").filter(|d| d.is_object())?.clone() })
    }

    /// Adds its fields to a message.
    pub fn put(self, m: &mut serde_json::Map<String, Json>) {
        match self {
            Sig::Lane { g, n, d } => { m.insert("g".into(), g.into()); m.insert("n".into(), n.into()); m.insert("d".into(), d); }
            Sig::End { g } => { m.insert("g".into(), g.into()); m.insert("x".into(), 1.into()); }
        }
    }
}

/// The body of a `fetch` message: open this many lanes, or answer on the channel that goes through the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask { Lanes { g: u64, lanes: u32 }, Relay { g: u64 } }

// ---------- threads ----------
pub(crate) type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue { soon: VecDeque<Job>, later: VecDeque<Job>, over: bool }
#[derive(Default)]
struct Pool { q: Mutex<Queue>, bell: Condvar }

impl Pool {
    fn run(&self) {
        loop {
            let job = {
                let mut q = hold(&self.q);
                loop {
                    if q.over { return }
                    if let Some(j) = q.soon.pop_front() { break j }
                    if let Some(j) = q.later.pop_front() { break j }
                    q = self.bell.wait(q).unwrap_or_else(|e| e.into_inner());
                }
            };
            job();
        }
    }

    fn push(&self, job: Job, soon: bool) {
        let mut q = hold(&self.q);
        if q.over { return }
        if soon { q.soon.push_back(job) } else { q.later.push_back(job) }
        drop(q);
        self.bell.notify_one();
    }

    fn end(&self) {
        let left = { let mut q = hold(&self.q); q.over = true; (std::mem::take(&mut q.soon), std::mem::take(&mut q.later)) };
        self.bell.notify_all();
        drop(left); // outside the lock: a job may hold the last reference to something with a Drop of its own
    }
}

struct Due { at: Instant, n: u64, job: Job }
impl PartialEq for Due { fn eq(&self, o: &Self) -> bool { self.n == o.n } }
impl Eq for Due {}
impl PartialOrd for Due { fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } }
impl Ord for Due { fn cmp(&self, o: &Self) -> std::cmp::Ordering { (o.at, o.n).cmp(&(self.at, self.n)) } } // earliest on top

#[derive(Default)]
struct Times { heap: BinaryHeap<Due>, n: u64, over: bool }
#[derive(Default)]
struct Clock { t: Mutex<Times>, bell: Condvar }

impl Clock {
    fn run(&self) {
        let mut t = hold(&self.t);
        loop {
            if t.over { return }
            let now = Instant::now();
            match t.heap.peek().map(|d| d.at) {
                None => t = self.bell.wait(t).unwrap_or_else(|e| e.into_inner()),
                Some(at) if at > now => t = self.bell.wait_timeout(t, at - now).unwrap_or_else(|e| e.into_inner()).0,
                Some(_) => { let d = t.heap.pop(); drop(t); if let Some(d) = d { (d.job)() } t = hold(&self.t) }
            }
        }
    }
}

/// One per room. Its threads end when the last reference goes.
pub struct Engine { /// Goes into every hash, so they mean nothing outside this room.
    pub(crate) key: [u8; 32], pub(crate) lanes: Arc<dyn LaneMaker>, pool: Arc<Pool>, mouth: Arc<Pool>, clock: Arc<Clock> }

impl Engine {
    pub fn new(lanes: Arc<dyn LaneMaker>, key: [u8; 32]) -> Arc<Engine> {
        let (pool, mouth, clock) = (Arc::new(Pool::default()), Arc::new(Pool::default()), Arc::new(Clock::default()));
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let spawn = |f: Job| { let _ = std::thread::Builder::new().name("hole".into()).spawn(f); };
        for _ in 0..cores.clamp(2, 6) { let p = pool.clone(); spawn(Box::new(move || p.run())) }
        // One thread makes every call back to the room, in order and never from inside one of the room's own calls.
        let m = mouth.clone(); spawn(Box::new(move || m.run()));
        let c = clock.clone(); spawn(Box::new(move || c.run()));
        Arc::new(Engine { key, lanes, pool, mouth, clock })
    }

    pub(crate) fn tree(&self, b: &[u8]) -> Option<crate::bao::PieceOutboard> { crate::bao::compute_piece_outboard(&self.key, b).ok() }
    /// The hash of a piece. All zeros for something that can't be one.
    pub(crate) fn digest(&self, b: &[u8]) -> Sum { self.tree(b).map_or([0; 32], |t| t.root.0) }

    /// Reading, hashing, saving. `soon` goes before background work.
    pub(crate) fn work(&self, soon: bool, job: impl FnOnce() + Send + 'static) { self.pool.push(Box::new(job), soon) }
    pub(crate) fn say(&self, job: impl FnOnce() + Send + 'static) { self.mouth.push(Box::new(job), true) }
    /// Runs on the clock's thread, so `job` has to be quick.
    pub(crate) fn at(&self, at: Instant, job: impl FnOnce() + Send + 'static) {
        let mut t = hold(&self.clock.t);
        if t.over { return }
        t.n += 1;
        let n = t.n;
        t.heap.push(Due { at, n, job: Box::new(job) });
        drop(t);
        self.clock.bell.notify_one();
    }
    pub(crate) fn after(&self, d: Duration, job: impl FnOnce() + Send + 'static) { self.at(Instant::now() + d, job) }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.pool.end(); self.mouth.end();
        let left = { let mut t = hold(&self.clock.t); t.over = true; std::mem::take(&mut t.heap) };
        self.clock.bell.notify_all();
        drop(left);
    }
}

// ---------- speed limits ----------
/// One per person we send to: what I allow and what they allow, in bytes a second. The lower counts.
pub struct Limiter(Mutex<Limits>);
struct Limits { mine: f64, theirs: f64, at: Instant }

impl Limiter {
    pub fn new() -> Arc<Limiter> { Arc::new(Limiter(Mutex::new(Limits { mine: f64::INFINITY, theirs: f64::INFINITY, at: Instant::now() }))) }
    fn clean(r: Option<f64>) -> f64 { r.filter(|r| r.is_finite() && *r > 0.0).map_or(f64::INFINITY, |r| r.max(1024.0)) }
    pub fn set_mine(&self, r: Option<f64>) { let mut l = hold(&self.0); l.mine = Self::clean(r); l.at = l.at.min(Instant::now()) }
    pub fn set_theirs(&self, r: Option<f64>) { let mut l = hold(&self.0); l.theirs = Self::clean(r); l.at = l.at.min(Instant::now()) }
    pub fn rate(&self) -> Option<f64> { let l = hold(&self.0); Some(l.mine.min(l.theirs)).filter(|r| r.is_finite()) }

    /// Books `n` bytes. Some(when) if it's too early to send them now.
    pub(crate) fn take(&self, n: usize) -> Option<Instant> {
        let mut l = hold(&self.0);
        let rate = l.mine.min(l.theirs);
        if !rate.is_finite() { return None }
        let now = Instant::now();
        // Up to a quarter second of catching up, for timers that run late.
        let from = now.checked_sub(Duration::from_millis(250)).map_or(l.at, |b| l.at.max(b));
        l.at = from + Duration::from_secs_f64(n as f64 / rate);
        (l.at > now + Duration::from_millis(4)).then_some(l.at)
    }
}

// ---------- a set of pieces ----------
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bits { w: Vec<u64>, n: u32 }

impl Bits {
    pub fn new(n: u32) -> Self { Bits { w: vec![0; (n as usize).div_ceil(64)], n } }
    pub fn get(&self, i: u32) -> bool { i < self.n && self.w[i as usize / 64] >> (i % 64) & 1 == 1 }
    /// True if that changed anything.
    pub fn set(&mut self, i: u32) -> bool { let was = self.get(i); if i < self.n { self.w[i as usize / 64] |= 1 << (i % 64) } i < self.n && !was }
    pub fn words(&self) -> &[u64] { &self.w }
    /// Everything set, as a mask for word `k`.
    pub fn full(&self, k: usize) -> u64 { let left = self.n as usize - k * 64; if left >= 64 { !0 } else { (1 << left) - 1 } }
    /// Lowest bit first, as in a `haves` message.
    pub fn bytes(&self) -> Vec<u8> { self.w.iter().flat_map(|w| w.to_le_bytes()).take((self.n as usize).div_ceil(8)).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signals_from_strangers() {
        assert_eq!(Sig::from_json(&json!({"g": 5, "x": 1})), Some(Sig::End { g: 5 }));
        let lane = Sig::Lane { g: 1759000000000123, n: 0, d: json!({"c": {}}) };
        let mut m = serde_json::Map::new(); lane.clone().put(&mut m);
        assert_eq!(Sig::from_json(&Json::Object(m)), Some(lane));
        for bad in [json!(null), json!([]), json!({"g": -1, "x": 1}), json!({"g": 1.5, "x": 1}), json!({"g": 1, "n": 1, "d": {}}), json!({"g": 1, "n": 0, "d": 7}), json!({"g": 1, "n": "0", "d": {}}), json!({"g": 1u64 << 60, "x": 1}), json!({"g": 1})] {
            assert_eq!(Sig::from_json(&bad), None, "{bad}");
        }
    }

    #[test]
    fn limiter_books_time() {
        let l = Limiter::new();
        assert!(l.take(1 << 30).is_none());
        l.set_mine(Some(1e6)); l.set_theirs(Some(1e5));
        assert_eq!(l.rate(), Some(1e5));
        let t = Instant::now();
        let mut last = t;
        for _ in 0..10 { if let Some(a) = l.take(100_000) { last = a } }
        let d = (last - t).as_secs_f64();
        assert!((9.7..10.1).contains(&d), "{d}");
        l.set_theirs(None); l.set_mine(Some(f64::NAN));
        assert!(l.take(1 << 30).is_none());
    }

    #[test]
    fn bits() {
        let mut b = Bits::new(70);
        assert!(b.set(69) && !b.set(69) && !b.set(70) && b.get(69) && !b.get(70));
        assert_eq!((b.full(0), b.full(1), b.bytes().len()), (!0, 63, 9));
    }
}
