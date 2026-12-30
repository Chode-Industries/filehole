//! The engine on real connections between two members in one program, with a little router in between that adds distance, loss and a narrow line.
use hole_core::disk::*;
use hole_core::engine::*;
use hole_core::fetch::*;
use hole_core::pipe::*;
use hole_core::quic::Lanes;
use hole_core::serve::*;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Stands in front of every address: what's sent to a door comes out at the real one, from the sender's own door.
struct Router { doors: Mutex<HashMap<SocketAddr, Arc<UdpSocket>>>, queue: Mutex<VecDeque<(Instant, Arc<UdpSocket>, SocketAddr, Vec<u8>)>>, delay: Duration, loss: u64, rate: f64, wobble: Duration, start: Instant, last: Mutex<Instant>, busy: Mutex<Instant>, packets: AtomicU64, lost: AtomicU64, over: AtomicBool, shared: AtomicBool }

impl Router {
    fn new(delay: Duration, loss: u64, rate: f64) -> Arc<Router> { Router::wobbly(delay, loss, rate, Duration::ZERO) }
    /// Like Wi-Fi: every few milliseconds the air is somebody else's, and everything waits up to `wobble` longer, in order.
    fn wobbly(delay: Duration, loss: u64, rate: f64, wobble: Duration) -> Arc<Router> {
        let r = Arc::new(Router { doors: Mutex::default(), queue: Mutex::default(), delay, loss, rate, wobble, start: Instant::now(), last: Mutex::new(Instant::now()), busy: Mutex::new(Instant::now()), packets: AtomicU64::new(0), lost: AtomicU64::new(0), over: AtomicBool::new(false), shared: AtomicBool::new(false) });
        let me = r.clone();
        std::thread::spawn(move || while !me.over.load(SeqCst) {
            let next = { let mut q = me.queue.lock().unwrap(); if q.front().is_some_and(|p| p.0 <= Instant::now()) { q.pop_front() } else { None } };
            match next { Some((_, from, to, b)) => { let _ = from.send_to(&b, to); } None => std::thread::sleep(Duration::from_micros(300)) }
        });
        r
    }

    fn door(self: &Arc<Self>, real: SocketAddr) -> Arc<UdpSocket> {
        if let Some(s) = self.doors.lock().unwrap().get(&real) { return s.clone() }
        let s = Arc::new(UdpSocket::bind((real.ip(), 0)).unwrap());
        s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        self.doors.lock().unwrap().insert(real, s.clone());
        let (me, sock) = (self.clone(), s.clone());
        std::thread::spawn(move || {
            let mut b = vec![0; 2048];
            while !me.over.load(SeqCst) {
                let Ok((n, from)) = sock.recv_from(&mut b) else { continue };
                let k = me.packets.fetch_add(1, SeqCst);
                if me.loss > 0 && k.wrapping_mul(0x9e3779b97f4a7c15) >> 32 & 0xffff < me.loss * 65536 / 10_000 { me.lost.fetch_add(1, SeqCst); continue }
                let out = me.door(from);
                let now = Instant::now();
                let mut at = now;
                if me.rate.is_finite() { let mut t = me.busy.lock().unwrap(); if *t > now + Duration::from_millis(60) { me.lost.fetch_add(1, SeqCst); continue } *t = (*t).max(now) + Duration::from_secs_f64(n as f64 / me.rate); at = *t }
                let mut at = at + me.delay;
                if !me.wobble.is_zero() {
                    let slot = (now - me.start).as_millis() as u64 / 12;
                    at += me.wobble.mul_f64((slot.wrapping_mul(0x9e3779b97f4a7c15) >> 48) as f64 / 65536.0);
                    let mut l = me.last.lock().unwrap(); at = at.max(*l); *l = at;
                }
                me.queue.lock().unwrap().push_back((at, out, real, b[..n].to_vec()));
            }
        });
        s
    }

    /// Puts doors in place of the addresses in a signal.
    fn shield(self: &Arc<Self>, d: Json) -> Json {
        let mut d = d;
        // Not the address the outside sees, on a machine that has one: nobody can stand in for that here.
        let real: Option<SocketAddr> = d["c"].as_str().and_then(|c| c.parse().ok());
        if let Some(real) = real { d["c"] = if UdpSocket::bind((real.ip(), 0)).is_ok() { self.door(real).local_addr().unwrap().to_string() } else { "nowhere".into() }.into() }
        d
    }
}

struct Joint { router: Option<Arc<Router>>, f: OnceLock<Weak<Fetching>>, s: OnceLock<Weak<Serving>>, done: AtomicBool }
impl Joint {
    fn pass(&self, s: Sig) -> Sig { match (&self.router, s) { (Some(r), Sig::Lane { g, n, d }) => Sig::Lane { g, n, d: r.shield(d) }, (_, s) => s } }
}
struct Up(Arc<Joint>);
impl ServeOut for Up { fn signal(&self, s: Sig) { if let Some(f) = self.0.f.get().and_then(|f| f.upgrade()) { f.got("a", self.0.pass(s)) } } fn trouble(&self, t: Trouble) { panic!("{t}") } }
impl FetchOut for Up {
    fn ask(&self, _: &str, a: Ask) { if let (Some(s), Ask::Lanes { g, lanes }) = (self.0.s.get().and_then(|s| s.upgrade()), a) { s.open(g, lanes) } }
    fn signal(&self, _: &str, s: Sig) { if let Some(o) = self.0.s.get().and_then(|s| s.upgrade()) { o.got(self.0.pass(s)) } }
    fn relay(&self, _: &str, _: Arc<dyn LaneEvents>) -> Option<PipeRef> { None }
    fn news(&self) {}
    fn sums(&self, _: u32, _: Vec<u32>) {}
    fn done(&self) { self.0.done.store(true, SeqCst) }
    fn trouble(&self, t: Trouble) { panic!("{t}") }
    fn others(&self) {}
}

struct Made(u32);
impl Shelf for Made { fn count(&self) -> u32 { self.0 } fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble> { Ok(Some((0..PIECE as u32 / 4).flat_map(|k| (k ^ i.wrapping_mul(0x9e3779b9)).to_le_bytes()).collect())) } }
struct Gone(Made);
impl Sink for Gone { fn prepare(&self) -> Result<bool, Trouble> { Ok(false) } fn old(&self, _: u32) -> Option<Vec<u8>> { None } fn begin(&self, _: &[u64], _: u64) -> Result<(), Trouble> { Ok(()) } fn write(&self, i: u32, b: &[u8]) -> Result<(), Trouble> { assert!(self.0.load(i).unwrap().unwrap() == b); Ok(()) } }

/// Moves this many MB and says how fast it went once it was going.
fn go(mb: u64, router: Option<Arc<Router>>) -> f64 {
    let (a, b) = (Engine::new(Arc::new(Lanes::new()), [7; 32]), Engine::new(Arc::new(Lanes::new()), [7; 32]));
    let j = Arc::new(Joint { router: router.clone(), f: OnceLock::new(), s: OnceLock::new(), done: AtomicBool::new(false) });
    let count = (mb << 20) as u32 / PIECE as u32;
    let up = Arc::new(Up(j.clone()));
    let s = Serving::new(&a, Arc::new(Made(count)), Limiter::new(), up.clone());
    let f = Fetching::new(&b, mb << 20, 0, Arc::new(Gone(Made(count))), up);
    let _ = (j.f.set(Arc::downgrade(&f)), j.s.set(Arc::downgrade(&s)));
    f.source("a", true, false); f.hears_all("a"); f.check_and_begin(None);
    let t = Instant::now();
    let (mut from, mut last) = (None, 0);
    while !j.done.load(SeqCst) {
        assert!(t.elapsed().as_secs() < 200, "stuck at {} MB", f.bytes() >> 20);
        std::thread::sleep(Duration::from_millis(5));
        if from.is_none() && f.bytes() > (mb << 20) / 4 { from = Some((Instant::now(), f.bytes())) }
        last = f.bytes();
    }
    let (at, was) = from.unwrap();
    let speed = (last - was) as f64 / 1e6 / at.elapsed().as_secs_f64();
    println!("{mb} MB in {:.1} s, {speed:.0} MB/s once going{}", t.elapsed().as_secs_f64(), router.map_or(String::new(), |r| { if !r.shared.load(SeqCst) { r.over.store(true, SeqCst) } format!(", {} of {} packets lost", r.lost.load(SeqCst), r.packets.load(SeqCst)) }));
    speed
}

#[test]
fn over_real_lanes() { go(40, None); }

#[test]
fn over_a_line_that_loses_some() { go(10, Some(Router::new(Duration::from_millis(10), 50, 20e6))); }

/// `cargo test --release --test distance far -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore]
fn far() {
    println!("next door:"); go(400, None);
    println!("through the router, no delay:"); go(300, Some(Router::new(Duration::ZERO, 0, f64::INFINITY)));
    for rtt in [40, 80] {
        println!("{rtt} ms there and back:"); go(300, Some(Router::new(Duration::from_millis(rtt / 2), 0, f64::INFINITY)));
        println!("{rtt} ms, 100 Mbit line:"); go(60, Some(Router::new(Duration::from_millis(rtt / 2), 0, 12.5e6)));
        println!("{rtt} ms, 0.1% lost:"); go(150, Some(Router::new(Duration::from_millis(rtt / 2), 10, f64::INFINITY)));
    }
}

/// A home's Wi-Fi: near, quick, never still, and it loses a few.
#[test]
#[ignore]
fn wifi() {
    for (mbit, wobble, loss) in [(400, 0, 0), (400, 15, 0), (400, 15, 5), (400, 15, 20), (400, 30, 20), (150, 15, 10), (150, 30, 20)] {
        println!("{mbit} Mbit, up to {wobble} ms of wobble, {}% lost:", loss as f64 / 100.0);
        go(200, Some(Router::wobbly(Duration::from_micros(1000), loss, mbit as f64 * 125_000.0, Duration::from_millis(wobble))));
    }
}

/// Two at once on one narrow line: neither is starved.
#[test]
#[ignore]
fn far_together() {
    let r = Router::new(Duration::from_millis(20), 0, 12.5e6);
    r.shared.store(true, SeqCst);
    let (a, b) = (r.clone(), r.clone());
    let one = std::thread::spawn(move || go(40, Some(a)));
    let two = go(40, Some(b));
    let one = one.join().unwrap();
    r.over.store(true, SeqCst);
    assert!(one.min(two) > one.max(two) / 4.0);
}
