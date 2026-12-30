//! The engine end to end, over a network that lives in memory: slow, out of order, dying, lying. Seeded, so a failure repeats.
use hole_core::disk::*;
use hole_core::engine::*;
use hole_core::fetch::*;
use hole_core::pipe::*;
use hole_core::serve::*;
use serde_json::json;
use std::collections::{BinaryHeap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

const MB: u64 = 1 << 20;

// ---------- numbers that look random ----------
#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15); let mut z = self.0; z = (z ^ z >> 30).wrapping_mul(0xbf58476d1ce4e5b9); z = (z ^ z >> 27).wrapping_mul(0x94d049bb133111eb); z ^ z >> 31 }
    fn below(&mut self, n: u64) -> u64 { self.next() % n.max(1) }
    fn chance(&mut self, p: f64) -> bool { (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p && p > 0.0 }
    fn bytes(&mut self, n: usize) -> Vec<u8> { let mut v = Vec::with_capacity(n + 8); while v.len() < n { v.extend_from_slice(&self.next().to_le_bytes()) } v.truncate(n); v }
}

// ---------- the network ----------
#[derive(Clone)]
struct Weather { delay: Duration, jitter: Duration, /// Bytes a second that one member can send in all.
    up: f64, /// Chances, for each frame.
    die: f64, junk: f64, /// Direct lanes never open.
    blocked: bool }
impl Default for Weather { fn default() -> Self { Weather { delay: Duration::ZERO, jitter: Duration::ZERO, up: f64::INFINITY, die: 0.0, junk: 0.0, blocked: false } } }

type Event = Box<dyn FnOnce() + Send>;
struct Item(Instant, u64, Event);
impl PartialEq for Item { fn eq(&self, o: &Self) -> bool { self.1 == o.1 } }
impl Eq for Item {}
impl PartialOrd for Item { fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } }
impl Ord for Item { fn cmp(&self, o: &Self) -> std::cmp::Ordering { (o.0, o.1).cmp(&(self.0, self.1)) } }

struct Air { heap: BinaryHeap<Item>, n: u64, rng: Rng, over: bool }
struct Net { w: Mutex<Weather>, air: Mutex<Air>, bell: Condvar, ends: Mutex<HashMap<u64, Weak<End>>>, ids: AtomicU64, made: AtomicUsize }

impl Net {
    fn new(seed: u64, w: Weather) -> Arc<Net> {
        let net = Arc::new(Net { w: Mutex::new(w), air: Mutex::new(Air { heap: BinaryHeap::new(), n: 0, rng: Rng(seed), over: false }), bell: Condvar::new(), ends: Mutex::default(), ids: AtomicU64::new(1), made: AtomicUsize::new(0) });
        let n = net.clone();
        std::thread::spawn(move || loop {
            let ev = {
                let mut a = n.air.lock().unwrap();
                loop {
                    if a.over { return }
                    let now = Instant::now();
                    match a.heap.peek().map(|i| i.0) {
                        None => a = n.bell.wait(a).unwrap(),
                        Some(t) if t > now => a = n.bell.wait_timeout(a, t - now).unwrap().0,
                        _ => break a.heap.pop().unwrap().2,
                    }
                }
            };
            ev();
        });
        net
    }
    fn at(&self, t: Instant, f: impl FnOnce() + Send + 'static) { let mut a = self.air.lock().unwrap(); a.n += 1; let n = a.n; a.heap.push(Item(t, n, Box::new(f))); drop(a); self.bell.notify_one() }
    fn travel(&self) -> Duration { let w = self.w.lock().unwrap().clone(); w.delay + Duration::from_nanos(self.air.lock().unwrap().rng.below(w.jitter.as_nanos() as u64)) }
    fn end(self: &Arc<Net>, cb: Arc<dyn LaneEvents>, up: &Arc<Mutex<Instant>>) -> Arc<End> {
        let id = self.ids.fetch_add(1, SeqCst);
        let e = Arc::new_cyclic(|me| End { me: me.clone(), id, net: self.clone(), cb: Mutex::new(Some(cb)), far: Mutex::default(), up: up.clone(), queued: AtomicUsize::new(0), dead: AtomicBool::new(false), open: AtomicBool::new(false) });
        self.ends.lock().unwrap().insert(id, Arc::downgrade(&e));
        e
    }
    /// Joins two ends; both hear `open` after a while.
    fn join(&self, a: &Arc<End>, b: &Arc<End>) {
        *a.far.lock().unwrap() = Some(Arc::downgrade(b)); *b.far.lock().unwrap() = Some(Arc::downgrade(a));
        self.made.fetch_add(1, SeqCst);
        for e in [a, b] { let e = e.clone(); self.at(Instant::now() + self.travel() * 2, move || { if !e.dead.load(SeqCst) { e.open.store(true, SeqCst); let cb = e.cb.lock().unwrap().clone(); if let Some(cb) = cb { cb.open(e.id, e.clone()) } } }) }
    }
    fn kill_all(&self) { let all: Vec<_> = self.ends.lock().unwrap().values().filter_map(|w| w.upgrade()).collect(); for e in all { e.die(true) } }
}

struct End { me: Weak<End>, id: u64, net: Arc<Net>, cb: Mutex<Option<Arc<dyn LaneEvents>>>, far: Mutex<Option<Weak<End>>>, up: Arc<Mutex<Instant>>, queued: AtomicUsize, dead: AtomicBool, open: AtomicBool }
impl End {
    fn die(&self, tell: bool) {
        if self.dead.swap(true, SeqCst) { return }
        self.net.ends.lock().unwrap().remove(&self.id);
        let cb = self.cb.lock().unwrap().take();
        if let (Some(cb), true) = (cb, tell) { let id = self.id; self.net.at(Instant::now(), move || cb.closed(id)) }
        let far = self.far.lock().unwrap().take().and_then(|f| f.upgrade());
        if let Some(f) = far { self.net.at(Instant::now() + self.net.travel(), move || f.die(true)) }
    }
}
impl Pipe for End {
    fn send(&self, frame: &[u8]) -> bool {
        if self.dead.load(SeqCst) { return false }
        let Some(far) = self.far.lock().unwrap().as_ref().and_then(|f| f.upgrade()) else { return false };
        let w = self.net.w.lock().unwrap().clone();
        let frame = frame.to_vec();
        let (die, junk) = { let mut a = self.net.air.lock().unwrap(); (a.rng.chance(w.die), if a.rng.chance(w.junk) { let n = a.rng.below(300) as usize; let mut b = a.rng.bytes(n); if a.rng.chance(0.5) && frame.len() >= 8 && n >= 8 { b[..8].copy_from_slice(&frame[..8]) } Some(b) } else { None }) };
        if die { self.die(true); return false }
        if let Some(j) = junk { let f = far.clone(); self.net.at(Instant::now(), move || if let Some(cb) = f_cb(&f) { cb.data(f.id, j) }) }
        let n = frame.len();
        self.queued.fetch_add(n, SeqCst);
        let left = { let now = Instant::now(); let mut t = self.up.lock().unwrap(); if w.up.is_finite() { *t = (*t).max(now) + Duration::from_secs_f64(n as f64 / w.up); *t } else { now } };
        let me = self.me.upgrade().unwrap();
        self.net.at(left, move || { let was = me.queued.fetch_sub(n, SeqCst); if was > 256 << 10 && was - n <= 256 << 10 { let cb = me.cb.lock().unwrap().clone(); if let Some(cb) = cb { cb.drained(me.id) } } });
        self.net.at(left + self.net.travel(), move || { let cb = f_cb(&far); if let Some(cb) = cb { cb.data(far.id, frame) } });
        true
    }
    fn queued(&self) -> usize { self.queued.load(SeqCst) }
    fn open(&self) -> bool { self.open.load(SeqCst) && !self.dead.load(SeqCst) }
    fn close(&self) { self.die(false) }
}
fn f_cb(f: &End) -> Option<Arc<dyn LaneEvents>> { if f.dead.load(SeqCst) { None } else { f.cb.lock().unwrap().clone() } }

/// One member's lanes.
struct Lanes { net: Arc<Net>, mine: Mutex<HashMap<u64, Arc<End>>>, up: Arc<Mutex<Instant>> }
impl LaneMaker for Lanes {
    fn offer(&self, _: u32, cb: Arc<dyn LaneEvents>) -> LaneId {
        let e = self.net.end(cb.clone(), &self.up);
        let id = e.id;
        self.mine.lock().unwrap().insert(id, e);
        self.net.at(Instant::now(), move || cb.signal(id, json!({"s": {"type": "offer", "sdp": id.to_string()}})));
        id
    }
    fn accept(&self, cb: Arc<dyn LaneEvents>) -> LaneId { let e = self.net.end(cb, &self.up); let id = e.id; self.mine.lock().unwrap().insert(id, e); id }
    fn signal(&self, id: LaneId, s: Json) {
        if self.net.w.lock().unwrap().blocked { return }
        let Some(e) = self.mine.lock().unwrap().get(&id).cloned() else { return };
        if s["s"]["type"] != "offer" { return }
        let far = s["s"]["sdp"].as_str().and_then(|s| s.parse().ok()).and_then(|n: u64| self.net.ends.lock().unwrap().get(&n).and_then(|w| w.upgrade()));
        if let Some(far) = far { self.net.join(&e, &far) }
    }
    fn close(&self, id: LaneId) { let e = self.mine.lock().unwrap().remove(&id); if let Some(e) = e { e.die(false) } }
}

// ---------- members ----------
struct Member { engine: Arc<Engine>, up: Arc<Mutex<Instant>>, net: Arc<Net> }
impl Member { fn new(net: &Arc<Net>) -> Member { let up = Arc::new(Mutex::new(Instant::now())); Member { engine: Engine::new(Arc::new(Lanes { net: net.clone(), mine: Mutex::default(), up: up.clone() }), [7; 32]), up, net: net.clone() } } }

/// Hands a relay's frames to whoever turns up later.
#[derive(Default)]
struct Later { to: Mutex<Option<Arc<dyn LaneEvents>>>, early: Mutex<Vec<Vec<u8>>> }
impl Later { fn set(&self, cb: Arc<dyn LaneEvents>) { *self.to.lock().unwrap() = Some(cb.clone()); for f in std::mem::take(&mut *self.early.lock().unwrap()) { cb.data(0, f) } } }
impl LaneEvents for Later {
    fn signal(&self, _: LaneId, _: Json) {}
    fn open(&self, _: LaneId, _: PipeRef) {}
    fn data(&self, _: LaneId, f: Vec<u8>) { let cb = self.to.lock().unwrap().clone(); match cb { Some(cb) => cb.data(0, f), None => self.early.lock().unwrap().push(f) } }
    fn drained(&self, _: LaneId) { let cb = self.to.lock().unwrap().clone(); if let Some(cb) = cb { cb.drained(0) } }
    fn closed(&self, _: LaneId) { let cb = self.to.lock().unwrap().clone(); if let Some(cb) = cb { cb.closed(0) } }
}

/// Something one member gives to one other.
struct Gives { serving: Arc<Serving>, shelf: Arc<dyn Shelf>, engine: Arc<Engine>, up: Arc<Mutex<Instant>> }
struct Back { me: String, to: Mutex<Weak<Getter>>, trouble: Mutex<Vec<Trouble>> }
impl ServeOut for Back {
    fn signal(&self, s: Sig) { if let Some(f) = self.to.lock().unwrap().upgrade().and_then(|g| g.fetching()) { f.got(&self.me, s) } }
    fn trouble(&self, t: Trouble) { self.trouble.lock().unwrap().push(t) }
}

/// Someone receiving.
struct Getter { net: Arc<Net>, up: Arc<Mutex<Instant>>, f: Mutex<Option<Arc<Fetching>>>, from: Mutex<HashMap<String, Arc<Gives>>>, origin: Mutex<String>, relay: Mutex<Option<(Arc<End>, Arc<Later>)>>, done: AtomicBool, others: AtomicBool, trouble: Mutex<Vec<Trouble>>, ring: Mutex<()>, bell: Condvar, on_news: Mutex<Option<Box<dyn Fn(Vec<u32>) + Send>>>, relays: AtomicUsize, tried: AtomicUsize, mute: AtomicUsize }
impl Getter {
    fn new(m: &Member) -> Arc<Getter> { Arc::new(Getter { net: m.net.clone(), up: m.up.clone(), f: Mutex::default(), from: Mutex::default(), origin: Mutex::default(), relay: Mutex::default(), done: AtomicBool::new(false), others: AtomicBool::new(false), trouble: Mutex::default(), ring: Mutex::default(), bell: Condvar::new(), on_news: Mutex::default(), relays: AtomicUsize::new(0), tried: AtomicUsize::new(0), mute: AtomicUsize::new(0) }) }
    fn fetching(&self) -> Option<Arc<Fetching>> { self.f.lock().unwrap().clone() }
    fn gives(&self, pid: &str) -> Option<Arc<Gives>> { self.from.lock().unwrap().get(pid).cloned() }
    fn wait(&self, secs: u64, what: impl Fn() -> bool) -> bool { let t = Instant::now(); while !what() { if t.elapsed().as_secs() >= secs { return false } drop(self.bell.wait_timeout(self.ring.lock().unwrap(), Duration::from_millis(10)).unwrap()) } true }
    fn finished(&self, secs: u64) { assert!(self.wait(secs, || self.done.load(SeqCst)), "not done in time: {} bytes, waiting {}, trouble {:?}", self.fetching().unwrap().done_bytes(), self.fetching().unwrap().waiting(), self.trouble.lock().unwrap()) }
}
impl FetchOut for Getter {
    fn ask(&self, pid: &str, a: Ask) {
        let Some(g) = self.gives(pid) else { return };
        match a {
            Ask::Lanes { g: n, lanes } => { self.tried.fetch_add(1, SeqCst); g.serving.open(n, lanes) }
            Ask::Relay { g: n } => if let Some((pipe, later)) = self.relay.lock().unwrap().take() { if let Some(cb) = g.serving.open_relay(n, pipe) { later.set(cb) } },
        }
    }
    fn signal(&self, pid: &str, s: Sig) { if let Some(g) = self.gives(pid) { g.serving.got(s) } }
    fn relay(&self, pid: &str, cb: Arc<dyn LaneEvents>) -> Option<PipeRef> {
        self.relays.fetch_add(1, SeqCst);
        let g = self.gives(pid)?;
        struct Quiet(Arc<dyn LaneEvents>);
        impl LaneEvents for Quiet { fn signal(&self, _: LaneId, _: Json) {} fn open(&self, _: LaneId, _: PipeRef) {} fn data(&self, i: LaneId, f: Vec<u8>) { self.0.data(i, f) } fn drained(&self, i: LaneId) { self.0.drained(i) } fn closed(&self, i: LaneId) { self.0.closed(i) } }
        let later = Arc::new(Later::default());
        let (a, b) = (self.net.end(Arc::new(Quiet(cb)), &self.up), self.net.end(later.clone(), &g.up));
        *a.far.lock().unwrap() = Some(Arc::downgrade(&b)); *b.far.lock().unwrap() = Some(Arc::downgrade(&a));
        a.open.store(true, SeqCst); b.open.store(true, SeqCst);
        *self.relay.lock().unwrap() = Some((b, later));
        Some(a)
    }
    fn news(&self) { let n = self.fetching().map(|f| f.take_news()).unwrap_or_default(); if let Some(f) = &*self.on_news.lock().unwrap() { f(n) } self.bell.notify_all() }
    fn sums(&self, q: u32, list: Vec<u32>) {
        let pid = self.origin.lock().unwrap().clone();
        if self.mute.load(SeqCst) > 0 { let f = self.fetching().unwrap(); std::thread::spawn(move || f.sums(q, vec![])); return }
        if let (Some(g), Some(f)) = (self.gives(&pid), self.fetching()) { let f = Arc::downgrade(&f); sums_of(&g.engine, g.shelf.clone(), list, move |s| if let Some(f) = f.upgrade() { f.sums(q, s) }) }
    }
    fn done(&self) { assert!(!self.done.swap(true, SeqCst), "done twice"); self.bell.notify_all() }
    fn trouble(&self, t: Trouble) { self.trouble.lock().unwrap().push(t); self.bell.notify_all() }
    fn others(&self) { self.others.store(true, SeqCst); self.bell.notify_all() }
}

fn gives(m: &Member, name: &str, shelf: Arc<dyn Shelf>, to: &Arc<Getter>, limiter: Arc<Limiter>) -> (Arc<Gives>, Arc<Back>) {
    let back = Arc::new(Back { me: name.into(), to: Mutex::new(Arc::downgrade(to)), trouble: Mutex::default() });
    let g = Arc::new(Gives { serving: Serving::new(&m.engine, shelf.clone(), limiter, back.clone()), shelf, engine: m.engine.clone(), up: m.up.clone() });
    to.from.lock().unwrap().insert(name.into(), g.clone());
    (g, back)
}

// ---------- files ----------
struct Dir(PathBuf);
impl Dir { fn new(name: &str) -> Dir { static N: AtomicU64 = AtomicU64::new(0); let p = std::env::temp_dir().join(format!("hole-test-{}-{}-{name}", std::process::id(), N.fetch_add(1, SeqCst))); fs::create_dir_all(&p).unwrap(); Dir(p) } }
impl Drop for Dir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

/// Every file under a folder and what's in it.
fn tree(p: &Path) -> Vec<(String, Vec<u8>)> {
    let (mut out, mut todo) = (Vec::new(), vec![p.to_path_buf()]);
    while let Some(d) = todo.pop() { for e in fs::read_dir(d).unwrap() { let e = e.unwrap().path(); if e.is_dir() { todo.push(e) } else { out.push((e.strip_prefix(p).unwrap().to_string_lossy().into_owned(), fs::read(&e).unwrap())) } } }
    out.sort();
    out
}
fn make(p: &Path, rng: &mut Rng, sizes: &[u64]) { for (k, &n) in sizes.iter().enumerate() { let d = p.join(["", "a", "a/b", "c"][k % 4]); fs::create_dir_all(&d).unwrap(); fs::write(d.join(format!("file {k}.bin")), rng.bytes(n as usize)).unwrap() } }
fn sizes(rng: &mut Rng, files: usize, most: u64) -> Vec<u64> { (0..files).map(|_| match rng.below(6) { 0 => 0, 1 => rng.below(100), 2 => PIECE as u64 * (1 + rng.below(3)), _ => rng.below(most) }).collect() }
fn wanted(s: &Source) -> Vec<(Vec<String>, u64)> { s.files.iter().map(|f| (f.path.clone(), f.size)).collect() }

fn fetch(m: &Member, g: &Arc<Getter>, s: &Source, sink: Arc<dyn Sink>) -> Arc<Fetching> { let f = Fetching::new(&m.engine, s.total, s.pad, sink, g.clone()); *g.f.lock().unwrap() = Some(f.clone()); f }

/// One sender, one receiver, ready to go.
struct Pair { net: Arc<Net>, from: Dir, to: Dir, src: Arc<Source>, a: Member, b: Member, g: Arc<Getter>, sink: Arc<DiskSink>, f: Arc<Fetching>, back: Arc<Back>, limiter: Arc<Limiter> }
impl Pair {
    fn new(seed: u64, w: Weather, sizes: &[u64], pad: bool, hidden: bool) -> Pair { Pair::saving(seed, w, sizes, pad, hidden, false) }
    fn saving(seed: u64, w: Weather, sizes: &[u64], pad: bool, hidden: bool, straight: bool) -> Pair {
        let (from, to, net) = (Dir::new("from"), Dir::new("to"), Net::new(seed, w));
        let top = from.0.join("stuff"); fs::create_dir(&top).unwrap();
        make(&top, &mut Rng(seed ^ 7), sizes);
        let mut src = Source::gather(&[top]).unwrap(); src.set_pad(pad);
        let (src, a, b) = (Arc::new(src), Member::new(&net), Member::new(&net));
        let g = Getter::new(&b);
        *g.origin.lock().unwrap() = "a".into();
        let sink = DiskSink::new(&to.0, &src.name, src.one, &wanted(&src), straight);
        let f = fetch(&b, &g, &src, sink.clone());
        let limiter = Limiter::new();
        let (_, back) = gives(&a, "a", src.clone(), &g, limiter.clone());
        f.source("a", true, hidden); f.hears_all("a");
        Pair { net, from, to, src, a, b, g, sink, f, back, limiter }
    }
    fn same(&self) { let (a, b) = (tree(&self.from.0.join("stuff")), tree(&self.to.0.join("stuff"))); assert_eq!(a.iter().map(|x| &x.0).collect::<Vec<_>>(), b.iter().map(|x| &x.0).collect::<Vec<_>>()); assert!(a == b, "contents differ") }
}

// ---------- one to one ----------
#[test]
fn whatever_the_files_and_the_weather() {
    for seed in 0..12 {
        let mut rng = Rng(seed);
        let n = 1 + rng.below(40) as usize;
        let mut s = sizes(&mut rng, n, 3 * MB); s.push(1);
        let w = Weather { delay: Duration::from_millis(rng.below(20)), jitter: Duration::from_millis(1 + rng.below(30)), ..Default::default() };
        let p = Pair::new(seed, w, &s, seed % 2 == 0, seed % 5 == 4);
        p.f.check_and_begin(None);
        p.g.finished(60);
        p.same();
        assert_eq!(p.f.done_bytes(), p.src.total);
        assert_eq!(p.sink.renamed(), 0);
        assert!(p.back.trouble.lock().unwrap().is_empty());
        assert!(p.f.peak() <= 80, "{}", p.f.peak());
    }
}

#[test]
fn lanes_that_die_and_frames_of_junk() {
    for seed in 100..106 {
        let w = Weather { delay: Duration::from_millis(5), jitter: Duration::from_millis(20), die: if seed % 2 == 0 { 0.004 } else { 0.0 }, junk: 0.004, ..Default::default() };
        let p = Pair::new(seed, w, &[9 * MB, 100, 5 * MB + 3, 0, 7 * MB], true, false);
        p.f.check_and_begin(None);
        p.g.finished(120);
        p.same();
    }
}

#[test]
fn everything_drops_at_once_and_comes_back() {
    let p = Pair::new(5, Weather { up: 20e6, delay: Duration::from_millis(10), ..Default::default() }, &[30 * MB], false, false);
    p.f.check_and_begin(None);
    for _ in 0..3 { let was = p.f.done_bytes(); assert!(p.g.wait(20, || p.f.done_bytes() > was + 3 * MB)); p.net.kill_all() }
    p.g.finished(60);
    p.same();
    assert!(p.f.bytes() < 45 * MB, "{} came twice", p.f.bytes() - 30 * MB);
}

#[test]
fn through_the_server_when_nothing_direct_opens() {
    let p = Pair::new(6, Weather { blocked: true, ..Default::default() }, &[3 * MB], false, false);
    p.f.check_and_begin(None);
    p.g.finished(60);
    p.same();
    // How often each is tried depends on how busy the computer is.
    let (tried, relays) = (p.g.tried.load(SeqCst), p.g.relays.load(SeqCst));
    assert!(tried >= 1 && (1..=3).contains(&relays), "tried {tried} times, {relays} relays");
}

#[test]
fn someone_who_hides_is_never_dialled() {
    let p = Pair::new(7, Weather { die: 0.002, ..Default::default() }, &[20 * MB], true, true);
    p.f.check_and_begin(None);
    p.g.finished(60);
    p.same();
    assert_eq!((p.g.tried.load(SeqCst), p.net.made.load(SeqCst)), (0, 0));
}

#[test]
fn pause_resume_stop() {
    let p = Pair::new(8, Weather { up: 30e6, ..Default::default() }, &[2 * MB, 40 * MB, 50], false, false);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 5 * MB));
    p.f.pause();
    std::thread::sleep(Duration::from_millis(300));
    let at = p.f.done_bytes();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(at, p.f.done_bytes());
    p.f.resume();
    assert!(p.g.wait(20, || p.f.done_bytes() > at + 5 * MB));
    p.f.close(); p.sink.stop();
    let left = tree(&p.to.0);
    assert!(left.iter().all(|f| !f.0.ends_with(".part")), "unfinished files stayed");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(left.len(), tree(&p.to.0).len());
}

#[test]
fn keeps_to_the_limit() {
    let p = Pair::new(9, Weather::default(), &[4 * MB], false, false);
    p.limiter.set_theirs(Some(2.0 * MB as f64));
    let t = Instant::now();
    p.f.check_and_begin(None);
    p.g.finished(30);
    let s = t.elapsed().as_secs_f64();
    assert!((1.6..4.0).contains(&s), "{s}");
}

// ---------- trouble ----------
#[test]
fn a_file_that_changes_while_it_is_sent() {
    let p = Pair::new(10, Weather { up: 20e6, ..Default::default() }, &[20 * MB], false, false);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 2 * MB));
    let f = p.from.0.join("stuff/file 0.bin");
    fs::write(&f, Rng(1).bytes(20 << 20)).unwrap();
    assert!(p.g.wait(20, || !p.back.trouble.lock().unwrap().is_empty()));
    assert_eq!(p.back.trouble.lock().unwrap()[0], Trouble::at(Kind::Changed, 0));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!p.g.done.load(SeqCst));
}

/// A disk that fills up, until there's room again.
struct Fills { inner: Arc<DiskSink>, left: AtomicUsize, full: AtomicBool }
impl Sink for Fills {
    fn prepare(&self) -> Result<bool, Trouble> { self.inner.prepare() }
    fn old(&self, i: u32) -> Option<Vec<u8>> { self.inner.old(i) }
    fn begin(&self, h: &[u64], t: u64) -> Result<(), Trouble> { self.inner.begin(h, t) }
    fn write(&self, i: u32, b: &[u8]) -> Result<(), Trouble> { if self.full.load(SeqCst) && self.left.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_err() { return Err(Trouble::at(Kind::Full, 0)) } self.inner.write(i, b) }
}

#[test]
fn a_full_disk_waits_for_room() {
    let p = Pair::new(11, Weather::default(), &[12 * MB, 3 * MB], true, false);
    let sink = Arc::new(Fills { inner: p.sink.clone(), left: AtomicUsize::new(5), full: AtomicBool::new(true) });
    let f = fetch(&p.b, &p.g, &p.src, sink.clone());
    f.source("a", true, false); f.hears_all("a");
    f.check_and_begin(None);
    assert!(p.g.wait(20, || !p.g.trouble.lock().unwrap().is_empty()));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(*p.g.trouble.lock().unwrap(), [Trouble::at(Kind::Full, 0)], "told once");
    sink.full.store(false, SeqCst);
    f.resume();
    p.g.finished(30);
    p.same();
}

// ---------- coming back ----------
#[test]
fn carries_on_from_what_is_on_disk() {
    let p = Pair::saving(12, Weather { up: 60e6, ..Default::default() }, &[MB, 30 * MB, 700, 0, 5], false, false, true);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 15 * MB));
    p.f.pause();
    std::thread::sleep(Duration::from_millis(300));
    // The program is killed: what's on disk stays as it is.
    let had = p.f.done_bytes();
    let copy = Dir::new("copy");
    fs::create_dir_all(copy.0.join("stuff")).unwrap();
    for (name, data) in tree(&p.to.0.join("stuff")) { let q = copy.0.join("stuff").join(name); fs::create_dir_all(q.parent().unwrap()).unwrap(); fs::write(q, data).unwrap() }
    let sink = DiskSink::new(&copy.0, &p.src.name, false, &wanted(&p.src), true);
    let f = fetch(&p.b, &p.g, &p.src, sink.clone());
    f.source("a", true, false); f.hears_all("a");
    f.check_and_begin(None);
    p.g.finished(30);
    assert!(f.bytes() <= p.src.total - had + MB, "fetched {} with {had} there", f.bytes());
    assert_eq!(tree(&copy.0.join("stuff")), tree(&p.from.0.join("stuff")));
    assert_eq!(sink.renamed(), 0);
}

#[test]
fn a_sender_who_comes_back_with_another_pad() {
    for (seed, small) in [(13, false), (14, true)] {
        let list: Vec<u64> = if small { (0..300).map(|k| k * 131).collect() } else { vec![100, 20 * MB + 77, 9, 0, 3000] };
        let p = Pair::new(seed, Weather { up: 30e6, ..Default::default() }, &list, false, false);
        p.f.check_and_begin(None);
        assert!(p.g.wait(20, || p.f.done_bytes() > p.src.total / 2));
        p.f.drop_source("a");
        // Pieces that had arrived are still being written for a moment, longer on a slow disk.
        assert!(p.g.wait(10, || p.f.waiting()));
        let had = p.f.done_bytes();
        let mut again = Source::gather(&[p.from.0.join("stuff")]).unwrap(); again.set_pad(true);
        assert!(again.pad > 0);
        let pad = again.pad;
        *p.g.origin.lock().unwrap() = "a2".into();
        let _g = gives(&p.a, "a2", Arc::new(again), &p.g, Limiter::new());
        p.f.again(pad);
        let was = p.f.bytes();
        p.f.source("a2", true, false); p.f.hears_all("a2");
        p.g.finished(30);
        p.same();
        assert_eq!(p.sink.renamed(), 0);
        assert!(p.f.bytes() - was < p.src.total - had + 2 * MB);
    }
}

/// What the sender offers now differs from before in one byte: early, late in the last short piece, or in a file smaller than a piece.
/// Whatever happens, no file may end up with some of each.
#[test]
fn never_some_of_each() {
    for (seed, sizes, file, at) in [(31u64, vec![9 * MB + 5000], 0usize, 9 * MB + 4999), (32, vec![9 * MB + 5000], 0, 0), (33, vec![2000, 9 * MB], 0, 1999), (36, vec![2 * MB, 9 * MB], 0, MB), (34, vec![700, 9 * MB, 41], 2, 40)] {
        for part in [3, 9] {
            let p = Pair::new(seed, Weather { up: 40e6, ..Default::default() }, &sizes, false, false);
            let old = tree(&p.from.0.join("stuff"));
            p.f.check_and_begin(None);
            assert!(p.g.wait(20, || p.f.done_bytes() > part * MB - 300_000 * (part / 9)));
            p.f.drop_source("a");
            let name = p.from.0.join("stuff").join(["", "a", "a/b"][file]).join(format!("file {file}.bin"));
            let mut b = fs::read(&name).unwrap(); b[at as usize] ^= 1; fs::write(&name, b).unwrap();
            let new = tree(&p.from.0.join("stuff"));
            *p.g.origin.lock().unwrap() = "a2".into();
            let _g = gives(&p.a, "a2", Arc::new(Source::gather(&[p.from.0.join("stuff")]).unwrap()), &p.g, Limiter::new());
            if p.g.done.load(SeqCst) { continue }
            p.f.again(0);
            p.f.source("a2", true, false); p.f.hears_all("a2");
            assert!(p.g.wait(30, || p.g.others.load(SeqCst) || p.g.done.load(SeqCst)), "{seed} {part}: neither");
            std::thread::sleep(Duration::from_millis(100));
            p.sink.stop();
            if p.to.0.join("stuff").exists() { for f in tree(&p.to.0.join("stuff")) { assert!(old.iter().chain(&new).any(|o| o.1 == f.1), "{seed} {part}: {:?} is neither the old one nor the new one", f.0) } }
        }
    }
}

/// A sender who won't say what the pieces should be gets nowhere: they're all fetched again.
#[test]
fn no_answer_is_not_a_yes() {
    let p = Pair::new(35, Weather { up: 60e6, ..Default::default() }, &[12 * MB], false, false);
    p.g.mute.store(1, SeqCst);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 6 * MB));
    let was = p.f.bytes();
    p.f.again(0);
    p.f.source("a", true, false); p.f.hears_all("a");
    p.g.finished(30);
    p.same();
    assert!(p.f.bytes() - was >= 12 * MB);
}

/// A replacement identity under the same display name who omits sums (or mismatches) is rejected with `Others`.
#[test]
fn strict_identity_change_rejects_missing_sums() {
    let p = Pair::new(37, Weather { up: 60e6, ..Default::default() }, &[12 * MB], false, false);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 6 * MB));
    p.f.drop_source("a");
    p.g.mute.store(1, SeqCst);
    p.f.again_strict(0, true);
    p.f.source("a", true, false); p.f.hears_all("a");
    assert!(p.g.wait(20, || p.g.others.load(SeqCst)));
    assert!(!p.g.done.load(SeqCst));
}

#[test]
fn other_files_under_the_same_names() {
    let p = Pair::new(15, Weather { up: 30e6, ..Default::default() }, &[20 * MB], false, false);
    p.f.check_and_begin(None);
    assert!(p.g.wait(20, || p.f.done_bytes() > 8 * MB));
    p.f.drop_source("a");
    fs::write(p.from.0.join("stuff/file 0.bin"), Rng(99).bytes(20 << 20)).unwrap();
    *p.g.origin.lock().unwrap() = "a2".into();
    let _g = gives(&p.a, "a2", Arc::new(Source::gather(&[p.from.0.join("stuff")]).unwrap()), &p.g, Limiter::new());
    p.f.again(0);
    p.f.source("a2", true, false); p.f.hears_all("a2");
    assert!(p.g.wait(20, || p.g.others.load(SeqCst)));
    assert!(!p.g.done.load(SeqCst));
}

// ---------- several receivers ----------
struct Lies(Arc<DiskSink>);
impl Shelf for Lies { fn count(&self) -> u32 { self.0.count() } fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble> { Ok(self.0.load(i)?.map(|mut b| { b[0] ^= 1; b })) } }

/// n people get the same thing and pass it on to each other. Returns how much the sender sent.
fn swarm(seed: u64, n: usize, size: u64, liar: bool, leaves: bool) -> (u64, Duration) {
    let (from, net) = (Dir::new("from"), Net::new(seed, Weather { up: 25e6, delay: Duration::from_millis(10), jitter: Duration::from_millis(5), ..Default::default() }));
    make(&from.0.join("stuff"), &mut Rng(seed), &[size, 1000, size / 7]);
    let src = Arc::new(Source::gather(&[from.0.join("stuff")]).unwrap());
    let a = Member::new(&net);
    let to: Vec<_> = (0..n).map(|_| Dir::new("to")).collect();
    let people: Vec<_> = to.iter().map(|d| { let m = Member::new(&net); let g = Getter::new(&m); *g.origin.lock().unwrap() = "a".into(); let sink = DiskSink::new(&d.0, &src.name, false, &wanted(&src), false); let f = fetch(&m, &g, &src, sink.clone()); f.set_many(true); (m, g, sink, f) }).collect();
    let mut sent = Vec::new();
    for (k, (_, g, _, f)) in people.iter().enumerate() {
        sent.push(gives(&a, "a", src.clone(), g, Limiter::new()).0);
        for (j, (m, _, sink, _)) in people.iter().enumerate() { if j != k { let shelf: Arc<dyn Shelf> = if liar && j == 0 { Arc::new(Lies(sink.clone())) } else { sink.clone() }; gives(m, &format!("p{j}"), shelf, g, Limiter::new()); f.source(&format!("p{j}"), false, false) } }
        f.source("a", true, false); f.hears_all("a");
    }
    for (k, (_, g, _, _)) in people.iter().enumerate() {
        let rest: Vec<_> = people.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, p)| p.3.clone()).collect();
        *g.on_news.lock().unwrap() = Some(Box::new(move |n| for f in &rest { f.hears(&format!("p{k}"), &n) }));
    }
    let all: Vec<_> = people.iter().map(|p| p.3.clone()).collect();
    let run = hash_all(&a.engine, src.clone(), move |at, b| for f in &all { f.hashes(at, &b) });
    let t = Instant::now();
    for p in &people { p.3.check_and_begin(None) }
    if leaves {
        // Gone as soon as everything is out there once.
        let have = || { let h: Vec<_> = people.iter().map(|p| p.3.have()).collect(); (0..h[0].len()).all(|i| h.iter().any(|h| h[i])) };
        assert!(people[0].1.wait(60, have));
        assert_eq!(run.so_far().iter().map(|b| b.1.len()).sum::<usize>(), src.count() as usize * 32);
        for (p, s) in people.iter().zip(&sent) { p.3.drop_source("a"); s.serving.close() }
    }
    for p in &people { p.1.finished(90) }
    let took = t.elapsed();
    for d in &to { assert!(tree(&d.0.join("stuff")) == tree(&from.0.join("stuff"))) }
    for p in &people { *p.1.on_news.lock().unwrap() = None; p.3.close() }
    (sent.iter().map(|s| s.serving.bytes()).sum(), took)
}

#[test]
fn several_receivers_help_each_other() {
    let size = 24 * MB;
    let (sent, took) = swarm(20, 3, size, false, false);
    let once = size + size / 7;
    println!("3 receivers: the sender sent {:.2} times the size, in {:.1} s", sent as f64 / once as f64, took.as_secs_f64());
    assert!(sent < once * 5 / 2, "sent {sent} of {once}"); // 3 without help; about 1.5 for something big
}
#[test]
#[ignore]
fn several_receivers_and_a_big_file() { for n in [2, 3, 5] { let size = 200 * MB; let (sent, took) = swarm(23, n, size, false, false); println!("{n} receivers: sent {:.2} times the size in {:.1} s, one alone would take {:.1} s", sent as f64 / (size + size / 7) as f64, took.as_secs_f64(), (size + size / 7) as f64 / 25e6) } }
#[test]
fn a_liar_among_them_is_left_out() { swarm(21, 3, 12 * MB, true, false); }
#[test]
fn the_sender_leaves_once_it_is_all_out_there() { swarm(22, 3, 16 * MB, false, true); }

// ---------- strangers ----------
#[test]
fn nonsense_from_every_side() {
    let p = Pair::new(30, Weather { up: 20e6, ..Default::default() }, &[6 * MB], true, false);
    let mut rng = Rng(31);
    p.f.check_and_begin(None);
    let s = p.g.gives("a").unwrap().serving.clone();
    for _ in 0..3000 {
        let (g, n) = (rng.next() >> 11, rng.below(40) as u32);
        let d = [json!({}), json!({"s": 5}), json!({"c": null}), json!({"s": {"type": "offer", "sdp": "x"}})][rng.below(4) as usize].clone();
        s.got(Sig::Lane { g, n, d: d.clone() }); p.f.got("a", Sig::Lane { g, n, d }); p.f.got("nobody", Sig::End { g });
        let list: Vec<u32> = (0..rng.below(9)).map(|_| rng.next() as u32).collect();
        p.f.hears("a", &list); p.f.hears("b", &list); p.f.sums(rng.next() as u32, vec![None, Some([0; 32])]);
        let junk = rng.below(70) as usize; let junk = rng.bytes(junk);
        p.f.hashes(p.src.count() + rng.next() as u32 / 2, &junk);
        p.f.drop_source("nobody");
    }
    // Asked for more lanes than there are, and again and again.
    for g in 0..100 { s.open(g, u32::MAX) }
    p.g.finished(60);
    p.same();
}

/// Asks for everything on one lane and never reads: what's kept for them has a bound.
#[test]
fn someone_who_asks_and_never_takes() {
    struct Huge(AtomicUsize);
    impl Shelf for Huge { fn count(&self) -> u32 { 1 << 20 } fn load(&self, _: u32) -> Result<Option<Vec<u8>>, Trouble> { self.0.fetch_add(1, SeqCst); Ok(Some(vec![7; PIECE])) } }
    struct Stuck(Mutex<Vec<usize>>, AtomicUsize);
    impl Pipe for Stuck { fn send(&self, f: &[u8]) -> bool { self.0.lock().unwrap().push(f.len()); self.1.fetch_add(f.len(), SeqCst); true } fn queued(&self) -> usize { self.1.load(SeqCst) } fn open(&self) -> bool { true } fn close(&self) {} }
    let net = Net::new(1, Weather::default());
    let (m, shelf, pipe) = (Member::new(&net), Arc::new(Huge(AtomicUsize::new(0))), Arc::new(Stuck(Mutex::default(), AtomicUsize::new(0))));
    let s = Serving::new(&m.engine, shelf.clone(), Limiter::new(), Arc::new(Back { me: "a".into(), to: Mutex::default(), trouble: Mutex::default() }));
    let cb = s.open_relay(5, pipe.clone()).unwrap();
    for k in 0..1000u32 { cb.data(0, (0..64).flat_map(|i| (k * 64 + i).to_le_bytes()).collect()) }
    std::thread::sleep(Duration::from_millis(1500));
    assert!(pipe.queued() <= (1 << 20) + 65536, "{}", pipe.queued());
    assert!(shelf.0.load(SeqCst) <= 8, "{} pieces read", shelf.0.load(SeqCst));
}

// ---------- by hand ----------
/// How fast, with nothing in the way: `cargo test --release --test moving speed -- --ignored --nocapture`
#[test]
#[ignore]
fn speed() {
    let p = Pair::new(40, Weather::default(), &[1 << 30], false, false);
    let t = Instant::now();
    p.f.check_and_begin(None);
    p.g.finished(120);
    println!("1 GB, disk to disk: {:.0} MB/s", 1024.0 / t.elapsed().as_secs_f64());
}

#[test]
#[ignore]
fn three_hundred_thousand_files() {
    let (from, to) = (Dir::new("from"), Dir::new("to"));
    for k in 0..300 { let d = from.0.join(format!("stuff/{k}")); fs::create_dir_all(&d).unwrap(); for j in 0..1000 { fs::write(d.join(format!("{j}.txt")), format!("{k} {j}")).unwrap() } }
    let t = Instant::now();
    let src = Arc::new(Source::gather(&[from.0.join("stuff")]).unwrap());
    println!("gathered in {:.1} s", t.elapsed().as_secs_f64());
    let net = Net::new(1, Weather::default());
    let (a, b) = (Member::new(&net), Member::new(&net));
    let g = Getter::new(&b);
    let t = Instant::now();
    let sink = DiskSink::new(&to.0, "stuff", false, &wanted(&src), false);
    let f = fetch(&b, &g, &src, sink.clone());
    println!("names made safe in {:.1} s", t.elapsed().as_secs_f64());
    gives(&a, "a", src.clone(), &g, Limiter::new());
    f.source("a", true, false); f.hears_all("a");
    let t = Instant::now();
    f.check_and_begin(None);
    g.finished(300);
    println!("300,000 files moved in {:.1} s", t.elapsed().as_secs_f64());
    assert_eq!(fs::read_to_string(to.0.join("stuff/299/999.txt")).unwrap(), "299 999");
    assert_eq!((0..300).map(|k| fs::read_dir(to.0.join(format!("stuff/{k}"))).unwrap().count()).sum::<usize>(), 300_000);
}

/// 100 GB that is never on a disk, to see that memory stays flat.
#[test]
#[ignore]
fn a_hundred_gigabytes() {
    struct Made(u32);
    impl Shelf for Made { fn count(&self) -> u32 { self.0 } fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble> { Ok(Some(vec![i as u8; PIECE])) } }
    struct Gone;
    impl Sink for Gone { fn prepare(&self) -> Result<bool, Trouble> { Ok(false) } fn old(&self, _: u32) -> Option<Vec<u8>> { None } fn begin(&self, _: &[u64], _: u64) -> Result<(), Trouble> { Ok(()) } fn write(&self, i: u32, b: &[u8]) -> Result<(), Trouble> { assert!(b[77] == i as u8); Ok(()) } }
    let total = std::env::var("HOLE_GB").ok().and_then(|s| s.parse().ok()).unwrap_or(100u64) << 30;
    let net = Net::new(1, Weather::default());
    let (a, b) = (Member::new(&net), Member::new(&net));
    let g = Getter::new(&b);
    let f = Fetching::new(&b.engine, total, 0, Arc::new(Gone), g.clone()); *g.f.lock().unwrap() = Some(f.clone());
    gives(&a, "a", Arc::new(Made((total / PIECE as u64) as u32)), &g, Limiter::new());
    f.source("a", true, false); f.hears_all("a");
    let rss = || fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmRSS")).unwrap().split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024;
    let t = Instant::now();
    f.check_and_begin(None);
    let mut most = 0;
    while !g.wait(5, || g.done.load(SeqCst)) { most = most.max(rss()); assert!(t.elapsed().as_secs() < 1500) }
    println!("{} GB in {:.0} s ({:.0} MB/s), most memory {most} MB, both ends together, peak {} pieces", total >> 30, t.elapsed().as_secs_f64(), (total >> 20) as f64 / t.elapsed().as_secs_f64(), f.peak());
}
