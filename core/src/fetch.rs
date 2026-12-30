//! Getting pieces from everyone who has them: one connection to each source, every piece checked against the original sender's hash.
//! Memory: 24 pieces on their way and 8 being saved (32 MB), about 33 bytes a piece, and a bit a piece for each source.
use crate::api::Route;
use crate::disk::Sink;
use crate::bao::{unpack, GROUP_SIZE};
use crate::engine::*;
use crate::pipe::{Json, LaneEvents, LaneId, PipeRef};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Pieces asked for on one connection, on a relay, in all, and waiting for the disk.
const WINDOW: usize = FLYING;
const RELAYED: usize = 3;
const FLYING: usize = 24;
/// With others to help, the original sender is asked for no more than this many pieces they could bring.
const SPARED: usize = 2;
const SAVING: usize = 8;
/// With many receivers, pick within this many pieces, so what one gets is still in the others' memory.
const SPREAD: u32 = 256;
/// Pieces in one `sum` request, and requests at once (a page answers 64 and 4).
const SUMS: usize = 64;
const ASKING: usize = 3;
const fn secs(n: u64) -> Duration { Duration::from_secs(n) }

/// Called on a thread of its own, in order, never from inside a call to `Fetching`.
pub trait FetchOut: Send + Sync {
    /// Send `fetch`. For a relay, add the `cid` of the channel made just before.
    fn ask(&self, pid: &str, a: Ask);
    /// Goes to the source as `sigD`.
    fn signal(&self, pid: &str, s: Sig);
    /// Open a channel through the server, if both are on it. What it brings goes into `cb`, with any id.
    fn relay(&self, pid: &str, cb: Arc<dyn LaneEvents>) -> Option<PipeRef>;
    /// There's something in `take_news`. At most ten times a second.
    fn news(&self);
    /// Ask the original sender for these hashes (`sum`); the answer goes into `Fetching::sums`.
    fn sums(&self, q: u32, list: Vec<u32>);
    /// Everything is in, checked, and under its own name.
    fn done(&self);
    /// It has paused itself. `resume` tries again.
    fn trouble(&self, t: Trouble);
    /// The sender came back with other files under the same names. Nothing more is fetched.
    fn others(&self);
}

/// `got`: a bit for each 16 KB that's in and proven.
struct Part { buf: Vec<u8>, n: usize, got: u64, sum: Option<Sum>, at: Instant, dup: bool }

/// A connection we ask for pieces on. `id` is known once it's made.
struct Line { src: u32, g: u64, n: u32, relay: bool, id: Option<LaneId>, early: Vec<Json>, pipe: Option<PipeRef>, open: bool, retired: bool, window: usize, out: Vec<(u32, Part)>, due: Instant }

struct Group { g: u64, left: u32, asked: u32, lanes: HashMap<u32, u64>, gone: HashSet<u32>, opened: bool, due: Instant, checked: bool }

#[derive(Clone, Copy, PartialEq)]
enum Relayed { No, Setting, Line(u64) }

struct Source {
    id: u32, pid: Arc<str>, origin: bool, hidden: bool, all: bool, has: Bits,
    /// Pieces it said it doesn't have after all: how often, and when to ask again.
    missed: HashMap<u32, (u32, Option<Instant>)>,
    /// How many pieces it could still bring.
    useful: u32,
    /// What it got most recently, newest last.
    fresh: Vec<u32>,
    speed: f64, was: u64, came: u64, lanes: Vec<u64>, groups: Vec<Group>, flying: usize, heard: Instant, fails: u32, wait: Duration, next: Option<Instant>, relayed: Relayed, soon: bool,
}

impl Source {
    fn has(&self, i: u32) -> bool { (self.all || self.has.get(i)) && !self.missed.get(&i).is_some_and(|m| m.1.is_some()) }
    /// Only the original sender is believed about what a piece should be. Anyone else is asked only for pieces whose hash the sender gave.
    fn can(&self, known: &Bits, i: u32) -> bool { self.has(i) && (self.origin || known.get(i)) }
    /// Everything it can bring, 64 pieces at a time.
    fn word(&self, have: &Bits, known: &Bits, k: usize) -> u64 { have.full(k) & !have.words()[k] & if self.all { !0 } else { self.has.words()[k] } & if self.origin { !0 } else { known.words()[k] } }
    fn recount(&mut self, have: &Bits, known: &Bits) {
        let n: u32 = (0..have.words().len()).map(|k| self.word(have, known, k).count_ones()).sum();
        let out = self.missed.iter().filter(|(&i, m)| m.1.is_some() && self.word(have, known, i as usize / 64) >> (i % 64) & 1 == 1).count() as u32;
        self.useful = n - out;
    }
}

/// 32 bytes a piece, a block at a time as they come.
#[derive(Default)]
struct Sums(HashMap<u32, Box<[Sum; 256]>>);
impl Sums {
    fn get(&self, i: u32) -> Sum { self.0.get(&(i / 256)).map_or([0; 32], |b| b[i as usize % 256]) }
    fn set(&mut self, i: u32, s: Sum) { self.0.entry(i / 256).or_insert_with(|| Box::new([[0; 32]; 256]))[i as usize % 256] = s }
}

/// Settling: waiting for the last writes, then telling the disk what's there.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase { New, Checking, Settling, Going }

/// Looking through what's on disk from an earlier time.
/// `sure`: pieces before this one held the sender's bytes when they came. If they don't any more, these are other files.
/// `strict`: sender identity changed under the same display name; require cryptographic proof of retained bytes (missing/null sums reject).
struct Check { next: u32, only: Option<Vec<bool>>, sure: u32, strict: bool, matched: u32, slots: usize, asked: HashMap<u32, Vec<(u32, Sum)>> }
impl Check { fn new(only: Option<Vec<bool>>) -> Self { Check { next: 0, only, sure: 0, strict: false, matched: 0, slots: 0, asked: HashMap::new() } } }

struct State {
    real: u64, total: u64, count: u32, left: u32, have: Bits, known: Bits, sums: Sums, busy: HashMap<u32, u32>, saving: HashSet<u32>, avail: Vec<u16>,
    sources: Vec<Source>, ids: u32, liars: HashSet<Arc<str>>, lanes: HashMap<u64, Line>, keys: u64, g: u64, q: u32,
    phase: Phase, begun: bool, paused: bool, troubled: bool, closed: bool, over: bool, many: bool, ticking: bool, telling: bool,
    flying: usize, writing: usize, part: u64, bad: u32, low: u32, at: Option<u32>, fresh: Vec<u32>, spare: Vec<Vec<u8>>, peak: usize,
    check: Option<Check>,
    /// Goes up whenever everything has to be checked again. Whatever was under way before that counts for nothing.
    round: u32,
}

/// Every part of it has been proven to belong to `sum`.
struct Save { i: u32, buf: Vec<u8>, sum: Sum, dup: bool, round: u32 }

/// Things to do once the lock is let go.
enum Act {
    Send(u64, PipeRef, u32), Shut(LaneId), Hang(PipeRef), Accept(u64, Json), Give(LaneId, Json), Ask(Arc<str>, Ask), Signal(Arc<str>, Sig), Relay(u32, u64), Save(Save), News, Soon(u32), Tick,
    Look, CheckSlot, Settle, Sums(u32, Vec<u32>), Done, Trouble(Trouble), Others,
}
type Acts = Vec<Act>;

/// One per thing being received.
pub struct Fetching { me: Weak<Fetching>, engine: Arc<Engine>, sink: Arc<dyn Sink>, up: Arc<dyn FetchOut>, bytes: AtomicU64, st: Mutex<State> }

impl Fetching {
    /// `real` bytes of files, then `pad` bytes of padding.
    pub fn new(engine: &Arc<Engine>, real: u64, pad: u64, sink: Arc<dyn Sink>, up: Arc<dyn FetchOut>) -> Arc<Fetching> {
        let total = real.saturating_add(pad);
        let count = piece_count(total);
        // Never repeats a number an earlier try used, in this program or a page.
        let us = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
        let st = State {
            real, total, count, left: count, have: Bits::new(count), known: Bits::new(count), sums: Sums::default(), busy: HashMap::new(), saving: HashSet::new(), avail: Vec::new(),
            sources: Vec::new(), ids: 0, liars: HashSet::new(), lanes: HashMap::new(), keys: 0, g: us, q: 0,
            phase: Phase::New, begun: false, paused: false, troubled: false, closed: false, over: false, many: false, ticking: false, telling: false,
            flying: 0, writing: 0, part: 0, bad: 0, low: 0, at: None, fresh: Vec::new(), spare: Vec::new(), peak: 0, check: None, round: 0,
        };
        Arc::new_cyclic(|me| Fetching { me: me.clone(), engine: engine.clone(), sink, up, bytes: AtomicU64::new(0), st: Mutex::new(st) })
    }

    /// Changes things under the lock, then does what follows from it without.
    fn run<T>(&self, f: impl FnOnce(&mut State, &mut Acts) -> T) -> T {
        let mut acts = Vec::new();
        let r = f(&mut hold(&self.st), &mut acts);
        for a in acts { self.act(a) }
        r
    }

    fn act(&self, a: Act) {
        let (up, me) = (self.up.clone(), self.me.clone());
        match a {
            Act::Send(key, p, v) => if !p.send(&v.to_le_bytes()) { self.lost(key) },
            Act::Shut(id) => self.engine.lanes.close(id),
            Act::Hang(p) => p.close(),
            Act::Give(id, d) => self.engine.lanes.signal(id, d),
            Act::Accept(key, d) => {
                let id = self.engine.lanes.accept(Arc::new(Far { of: me, key }));
                let early = hold(&self.st).lanes.get_mut(&key).map(|l| { l.id = Some(id); std::mem::take(&mut l.early) });
                match early { None => self.engine.lanes.close(id), Some(early) => for d in std::iter::once(d).chain(early) { self.engine.lanes.signal(id, d) } }
            }
            Act::Ask(pid, a) => self.engine.say(move || up.ask(&pid, a)),
            Act::Signal(pid, s) => self.engine.say(move || up.signal(&pid, s)),
            Act::Relay(src, key) => self.engine.say(move || if let Some(me) = me.upgrade() { me.relay(src, key) }),
            Act::Save(s) => if let Some(me) = me.upgrade() { self.engine.work(true, move || me.save(s)) },
            Act::News => self.engine.after(Duration::from_millis(100), move || {
                let Some(me) = me.upgrade() else { return };
                let go = { let mut st = hold(&me.st); st.telling = false; !st.closed && !st.fresh.is_empty() };
                if go { me.engine.say(move || up.news()) }
            }),
            Act::Soon(src) => self.engine.after(Duration::from_millis(300), move || if let Some(me) = me.upgrade() { me.run(|st, a| if let Some(k) = st.src(src) { st.sources[k].soon = false; st.tend(src, a) }) }),
            Act::Tick => self.engine.after(secs(1), move || if let Some(me) = me.upgrade() { me.run(|st, a| st.tick(a)) }),
            Act::Look => self.engine.work(true, move || if let Some(me) = me.upgrade() { me.look() }),
            Act::CheckSlot => self.engine.work(true, move || if let Some(me) = me.upgrade() { me.check_slot() }),
            Act::Settle => self.engine.work(true, move || if let Some(me) = me.upgrade() { me.settle() }),
            Act::Sums(q, list) => {
                let l = list.clone();
                self.engine.say(move || up.sums(q, l));
                self.engine.after(secs(8), move || if let Some(me) = me.upgrade() { me.run(|st, a| if st.waits_for(q) { a.push(Act::Sums(q, list)) }) });
            }
            Act::Done => self.engine.say(move || up.done()),
            Act::Trouble(t) => self.engine.say(move || up.trouble(t)),
            Act::Others => self.engine.say(move || up.others()),
        }
    }

    // ----- what the room asks and tells -----
    /// Someone to fetch from. `origin`: the original sender. `hidden`: one of us hides, so never a direct lane.
    pub fn source(&self, pid: &str, origin: bool, hidden: bool) {
        self.run(|st, a| {
            if st.closed || st.liars.contains(pid) { return }
            let k = st.find(pid).unwrap_or_else(|| st.add(pid));
            let id = st.sources[k].id;
            if hidden && !st.sources[k].hidden { st.shut(id, a) }
            let s = &mut st.sources[k];
            s.hidden = hidden;
            if s.origin != origin { s.origin = origin; s.recount(&st.have, &st.known) }
            st.tend(id, a); st.fill(a);
        })
    }

    /// `pid` has everything.
    pub fn hears_all(&self, pid: &str) {
        self.run(|st, a| {
            let Some(k) = st.find(pid) else { return };
            st.uncount(k);
            let s = &mut st.sources[k];
            s.all = true; s.has = Bits::default(); s.fresh.clear(); s.missed.clear(); s.recount(&st.have, &st.known);
            let id = s.id;
            st.tend(id, a); st.fill(a);
        })
    }

    /// `pid` has these too.
    pub fn hears(&self, pid: &str, list: &[u32]) {
        self.run(|st, a| {
            let Some(k) = st.find(pid) else { return };
            if !st.sources[k].all {
                if st.avail.is_empty() { st.avail = vec![0; st.count as usize] }
                for &i in list {
                    let s = &mut st.sources[k];
                    if i >= st.count || !s.has.set(i) { continue }
                    st.avail[i as usize] = st.avail[i as usize].saturating_add(1);
                    if st.have.get(i) { continue }
                    if s.can(&st.known, i) { s.useful += 1 }
                    s.fresh.push(i);
                    if st.busy.contains_key(&i) { st.at = None } // we're both working through the same stretch: move elsewhere
                }
            }
            let id = st.sources[k].id;
            st.tend(id, a); st.fill(a);
        })
    }

    /// A `sigS` from a source.
    pub fn got(&self, pid: &str, s: Sig) {
        self.run(|st, a| {
            let Some(k) = st.find(pid).filter(|_| st.running()) else { return };
            match s {
                Sig::End { g } => {
                    if let Relayed::Line(key) = st.sources[k].relayed { if st.lanes.get(&key).is_some_and(|l| l.g == g) { return st.lose(key, a) } }
                    if st.sources[k].groups.iter().any(|o| o.g == g) { let id = st.sources[k].id; st.end(id, g, a); st.soon(id, a); st.fill(a) }
                }
                Sig::Lane { g, n, d } => {
                    let src = st.sources[k].id;
                    let Some(group) = st.sources[k].groups.iter_mut().find(|o| o.g == g).filter(|o| n < o.asked && !o.gone.contains(&n)) else { return };
                    if let Some(l) = group.lanes.get(&n).and_then(|key| st.lanes.get_mut(key)) {
                        match l.id { Some(id) => a.push(Act::Give(id, d)), None => if l.early.len() < 64 { l.early.push(d) } }
                        return;
                    }
                    st.keys += 1;
                    group.lanes.insert(n, st.keys);
                    st.sources[k].lanes.push(st.keys);
                    st.lanes.insert(st.keys, Line { src, g, n, relay: false, id: None, early: Vec::new(), pipe: None, open: false, retired: false, window: WINDOW, out: Vec::new(), due: Instant::now() + secs(12) });
                    a.push(Act::Accept(st.keys, d));
                }
            }
        })
    }

    /// Someone left. Whatever they were bringing is asked of the others.
    pub fn drop_source(&self, pid: &str) {
        self.run(|st, a| {
            let Some(k) = st.find(pid) else { return };
            st.forget(k, a);
            for id in st.everyone() { st.tend(id, a) }
            st.fill(a);
        })
    }

    /// Hashes from the original sender, 32 bytes a piece from piece `at` on. The caller makes sure who sent them.
    pub fn hashes(&self, at: u32, b: &[u8]) {
        self.run(|st, a| {
            let (sums, rest) = b.as_chunks::<32>();
            if st.closed || !rest.is_empty() || at as usize + sums.len() > st.count as usize { return }
            for (k, s) in sums.iter().enumerate() { st.know(at + k as u32, *s) }
            for id in st.everyone() { st.tend(id, a) }
            st.fill(a);
        })
    }

    /// The answer to `FetchOut::sums`, from the original sender only.
    pub fn sums(&self, q: u32, sums: Vec<Option<Sum>>) {
        self.run(|st, a| {
            if let Some(mine) = st.check.as_mut().and_then(|c| c.asked.remove(&q)) {
                let (sure, strict) = st.check.as_ref().map_or((0, false), |c| (c.sure, c.strict));
                // No answer for a piece is not a yes: then it's fetched again (or rejected outright under strict identity change).
                for (k, (i, sum)) in mine.into_iter().enumerate() {
                    match sums.get(k).copied().flatten() {
                        Some(s) if s == sum => {
                            if let Some(c) = st.check.as_mut() { c.matched += 1 }
                            st.know(i, sum); st.mark(i, a);
                        }
                        Some(_) if i < sure => { st.paused = true; st.over_again(None, false, a); return a.push(Act::Others) }
                        None if strict && i < sure => { st.paused = true; st.over_again(None, false, a); return a.push(Act::Others) }
                        _ => {}
                    }
                }
                a.push(Act::CheckSlot);
            }
        })
    }

    /// More than one receiver: rarest first, and leave to the others what they can bring.
    pub fn set_many(&self, on: bool) { hold(&self.st).many = on }

    /// Looks at what's on disk already, then starts. `only`: pieces worth looking at, if that's known.
    pub fn check_and_begin(&self, only: Option<Vec<bool>>) {
        self.run(|st, a| {
            if st.begun || st.closed { return }
            st.begun = true; st.phase = Phase::Checking; st.check = Some(Check::new(only)); a.push(Act::Look);
        })
    }

    pub fn pause(&self) { self.run(|st, a| if !st.paused && !st.over { st.paused = true; st.shut_all(a) }) }
    /// Also after trouble.
    pub fn resume(&self) {
        self.run(|st, a| {
            if !st.paused || st.closed || st.over { return }
            st.paused = false; st.troubled = false;
            match st.phase {
                Phase::Going => st.start(a),
                Phase::Settling => if st.writing == 0 { a.push(Act::Settle) },
                Phase::New if st.begun => { st.phase = Phase::Checking; st.check = Some(Check::new(None)); a.push(Act::Look) }
                _ => {}
            }
        })
    }

    /// The sender is back and says these are the same files, maybe padded differently. That's not taken on trust: everything on disk is
    /// read again and compared with what they have now, the last piece too, before anything new is asked for.
    /// All sources are forgotten: say again who has what.
    pub fn again(&self, pad: u64) { self.again_strict(pad, false) }

    /// Same as `again`, but when `strict` is true (a replacement member under the same display name), missing/`None` sums or zero
    /// matching pieces fail closed with `FetchOut::others` instead of silently refetching from the newcomer.
    pub fn again_strict(&self, pad: u64, strict: bool) {
        self.run(|st, a| {
            if st.closed || st.over { return }
            st.shut_all(a);
            while !st.sources.is_empty() { st.forget(0, a) }
            let (total, before) = (st.real.saturating_add(pad), st.total);
            (st.total, st.count) = (total, piece_count(total));
            if st.phase == Phase::New && !st.begun { return st.empty() }
            // Pieces with padding in them change when the padding does.
            let sure = if total == before { st.count } else { (st.real / PIECE as u64) as u32 };
            st.over_again(Some(sure), strict, a)
        })
    }

    /// Ends everything. The files are the sink's business.
    pub fn close(&self) {
        self.run(|st, a| {
            if st.closed { return }
            st.shut_all(a);
            st.closed = true; st.sources.clear(); st.liars.clear(); st.check = None;
            st.fresh.clear(); st.spare.clear(); st.sums = Sums::default(); st.known = Bits::new(st.count); st.avail = Vec::new();
        })
    }

    // ----- what the room shows -----
    /// Pieces that arrived since the last call.
    pub fn take_news(&self) -> Vec<u32> { std::mem::take(&mut hold(&self.st).fresh) }
    /// For `haves`: lowest bit first.
    pub fn have_bits(&self) -> Vec<u8> { hold(&self.st).have.bytes() }
    pub fn have(&self) -> Vec<bool> { let st = hold(&self.st); (0..st.count).map(|i| st.have.get(i)).collect() }
    /// True once at least one piece has been verified and saved.
    pub fn has_any(&self) -> bool { let st = hold(&self.st); st.count > st.left }
    /// Of the real size, including pieces that are partly in.
    pub fn done_bytes(&self) -> u64 { let st = hold(&self.st); st.moved().min(st.real) }
    /// The same with padding, for `have.n`.
    pub fn stream_bytes(&self) -> u64 { hold(&self.st).moved() }
    /// Everything that came in, for the speed.
    pub fn bytes(&self) -> u64 { self.bytes.load(Relaxed) }
    /// The same from one source, since it was added.
    pub fn came(&self, pid: &str) -> u64 { let st = hold(&self.st); st.find(pid).map_or(0, |k| st.sources[k].came) }
    pub fn checking(&self) -> bool { hold(&self.st).phase == Phase::Checking }
    /// Nobody here has what's still missing.
    pub fn waiting(&self) -> bool { let st = hold(&self.st); st.phase == Phase::Going && !st.over && st.left > 0 && st.busy.is_empty() && st.sources.iter().all(|s| s.useful == 0) }
    pub fn route(&self) -> Route {
        let st = hold(&self.st);
        let (mut direct, mut carried, mut shared) = (false, false, false);
        for l in st.lanes.values().filter(|l| l.open) {
            if !st.src(l.src).is_some_and(|k| st.sources[k].origin) { shared = true } else if l.relay { carried = true } else { direct = true }
        }
        match (direct, carried, shared) { (true, _, true) => Route::DirectAndShared, (_, _, true) => Route::Shared, (true, _, _) => Route::Direct, (_, true, _) => Route::Carried, _ => Route::None }
    }
    /// Most pieces that were ever in memory at once.
    pub fn peak(&self) -> usize { hold(&self.st).peak }

    // ----- on worker threads -----
    fn fail(&self, t: Trouble) {
        self.run(|st, a| {
            if st.closed || st.over { return }
            if st.phase == Phase::Checking { st.phase = Phase::New; st.check = None }
            if std::mem::replace(&mut st.troubled, true) { return } // several writes tend to fail together
            st.paused = true; st.shut_all(a); a.push(Act::Trouble(t));
        })
    }

    fn look(&self) {
        match self.sink.prepare() {
            Err(t) => self.fail(t),
            Ok(old) => self.run(|st, a| {
                if st.writing > 0 { return } // the last write looks again
                let Some(c) = st.check.as_mut().filter(|c| c.slots == 0 && c.next == 0) else { return };
                if old { c.slots = ASKING; for _ in 0..ASKING { a.push(Act::CheckSlot) } }
                else if c.strict { st.paused = true; st.over_again(None, false, a); a.push(Act::Others) }
                else { st.check = None; st.phase = Phase::Settling; a.push(Act::Settle) }
            }),
        }
    }

    /// Reads up to 64 pieces that are there, then asks what they should be. The answer calls this again.
    fn check_slot(&self) {
        let round = hold(&self.st).round;
        let mut mine: Vec<(u32, Sum)> = Vec::new();
        while mine.len() < SUMS {
            let i = {
                let mut st = hold(&self.st);
                if st.closed || st.round != round { return }
                let count = st.count;
                let Some(c) = st.check.as_mut() else { return };
                while c.next < count && c.only.as_ref().is_some_and(|o| !o.get(c.next as usize).copied().unwrap_or(false)) { c.next += 1 }
                if c.next >= count { break }
                c.next += 1;
                c.next - 1
            };
            if let Some(b) = self.sink.old(i) { mine.push((i, self.engine.digest(&b))) }
        }
        self.run(|st, a| {
            if st.round != round || st.closed { return }
            st.q += 1;
            let q = st.q;
            let Some(c) = st.check.as_mut() else { return };
            if mine.is_empty() {
                c.slots = c.slots.saturating_sub(1);
                if c.slots == 0 {
                    let failed_strict = c.strict && c.matched == 0;
                    if failed_strict { st.paused = true; st.over_again(None, false, a); a.push(Act::Others) }
                    else { st.check = None; st.phase = Phase::Settling; a.push(Act::Settle) }
                }
            } else { a.push(Act::Sums(q, mine.iter().map(|m| m.0).collect())); c.asked.insert(q, mine); }
        });
    }

    /// Tells the disk what's there, then starts asking for the rest.
    fn settle(&self) {
        let (have, total, round) = { let st = hold(&self.st); if st.closed || st.phase != Phase::Settling || st.writing > 0 { return } (st.have.words().to_vec(), st.total, st.round) };
        match self.sink.begin(&have, total) {
            Err(t) if t.kind == Kind::Moved => self.run(|st, a| if !st.closed && st.round == round { st.over_again(Some(0), false, a) }),
            Err(t) => self.fail(t),
            Ok(()) => self.run(|st, a| {
                if st.closed || st.phase != Phase::Settling { return }
                if st.round != round { return a.push(Act::Settle) }
                st.phase = Phase::Going;
                if !st.paused { st.start(a) }
            }),
        }
    }

    fn save(&self, s: Save) {
        let wrote = self.sink.write(s.i, &s.buf);
        let trouble = self.run(|st, a| {
            let i = s.i;
            st.writing -= 1; st.saving.remove(&i); st.unbusy(i);
            if !s.dup { st.part = st.part.saturating_sub(s.buf.len() as u64) }
            if st.closed { return None }
            if st.spare.len() < 8 { st.spare.push(s.buf) }
            let mut trouble = wrote.err();
            if s.round == st.round && trouble.is_none() {
                st.know(i, s.sum); st.mark(i, a); st.cancel(i, a)
            }
            if !st.have.get(i) { st.low = st.low.min(i) }
            if st.phase == Phase::Settling && st.writing == 0 && !st.paused { a.push(Act::Settle) }
            if st.phase == Phase::Checking && st.writing == 0 { a.push(Act::Look) }
            if trouble.is_none() { st.fill(a); st.maybe_done(a) }
            // A file we were relying on changed under us: look at everything again.
            if trouble.as_ref().is_some_and(|t| t.kind == Kind::Moved) { trouble = None; if st.round == s.round { st.shut_all(a); st.over_again(Some(0), false, a) } }
            trouble
        });
        if let Some(t) = trouble { self.fail(t) }
    }

    /// On the thread that calls the room: get a channel through the server.
    fn relay(&self, src: u32, key: u64) {
        let pid = { let st = hold(&self.st); st.src(src).filter(|&k| st.running() && st.sources[k].relayed == Relayed::Setting).map(|k| st.sources[k].pid.clone()) };
        let Some(pid) = pid else { return };
        let pipe = self.up.relay(&pid, Arc::new(Far { of: self.me.clone(), key }));
        self.run(|st, a| {
            let k = st.src(src).filter(|&k| st.sources[k].relayed == Relayed::Setting);
            if let Some(k) = k { st.sources[k].relayed = Relayed::No }
            let Some(pipe) = pipe else { return };
            let Some(k) = k.filter(|&k| st.running() && !st.sources[k].lanes.iter().any(|l| st.lanes.get(l).is_some_and(|l| l.open))) else { return a.push(Act::Hang(pipe)) };
            st.g += 1;
            let (g, now) = (st.g, Instant::now());
            let s = &mut st.sources[k];
            s.relayed = Relayed::Line(key); s.lanes.push(key);
            if !s.hidden { s.next = Some(now + secs(60)) }
            if pipe.open() { a.push(Act::Send(key, pipe.clone(), DROP - 1)) } // opens the channel; no piece has that number
            st.lanes.insert(key, Line { src, g, n: 0, relay: true, id: None, early: Vec::new(), pipe: Some(pipe), open: false, retired: false, window: RELAYED, out: Vec::new(), due: now + secs(12) });
            a.push(Act::Ask(s.pid.clone(), Ask::Relay { g }));
        })
    }

    fn lost(&self, key: u64) { self.run(|st, a| st.lose(key, a)) }
}

impl Drop for Fetching { fn drop(&mut self) { self.close() } }

/// One lane's end here.
struct Far { of: Weak<Fetching>, key: u64 }

impl LaneEvents for Far {
    fn signal(&self, _: LaneId, d: Json) {
        let Some(f) = self.of.upgrade() else { return };
        f.run(|st, a| if let Some(l) = st.lanes.get(&self.key) { if let Some(k) = st.src(l.src) { a.push(Act::Signal(st.sources[k].pid.clone(), Sig::Lane { g: l.g, n: l.n, d })) } })
    }
    fn open(&self, _: LaneId, p: PipeRef) { if let Some(f) = self.of.upgrade() { f.run(|st, a| st.opened(self.key, Some(p), a)) } }
    fn data(&self, _: LaneId, frame: Vec<u8>) {
        let Some(f) = self.of.upgrade() else { return };
        // What it should be is looked up first, so the proving itself holds nobody up.
        let what = hold(&f.st).expects(self.key, &frame);
        let good = what.map(|(sum, size)| (sum, unpack(&f.engine.key, &sum, size, u32::from_be_bytes([frame[4], frame[5], frame[6], frame[7]]) as u16, &frame[40..])));
        let (n, over) = f.run(|st, a| {
            let n = st.frame(self.key, &frame, good, a);
            (n, st.bad > 20 && std::mem::take(&mut st.bad) > 0)
        });
        f.bytes.fetch_add(n as u64, Relaxed);
        if over { f.fail(Trouble::new(Kind::Damaged)) }
    }
    fn drained(&self, _: LaneId) {}
    fn closed(&self, _: LaneId) { if let Some(f) = self.of.upgrade() { f.lost(self.key) } }
}

impl State {
    fn running(&self) -> bool { self.phase == Phase::Going && !self.paused && !self.closed && !self.over }
    fn find(&self, pid: &str) -> Option<usize> { self.sources.iter().position(|s| &*s.pid == pid) }
    fn src(&self, id: u32) -> Option<usize> { self.sources.iter().position(|s| s.id == id) }
    fn everyone(&self) -> Vec<u32> { self.sources.iter().map(|s| s.id).collect() }
    fn moved(&self) -> u64 {
        let last = if self.count > 0 && self.have.get(self.count - 1) { PIECE - piece_size(self.total, self.count - 1) } else { 0 };
        ((self.count - self.left) as u64 * PIECE as u64 - last as u64 + self.part).min(self.total)
    }
    fn waits_for(&self, q: u32) -> bool { !self.closed && (self.check.as_ref().is_some_and(|c| c.asked.contains_key(&q))) }

    fn add(&mut self, pid: &str) -> usize {
        self.ids += 1;
        self.sources.push(Source {
            id: self.ids, pid: pid.into(), origin: false, hidden: false, all: false, has: Bits::new(self.count), missed: HashMap::new(), useful: 0, fresh: Vec::new(), speed: 0.0, was: 0, came: 0,
            lanes: Vec::new(), groups: Vec::new(), flying: 0, heard: Instant::now(), fails: 0, wait: Duration::ZERO, next: None, relayed: Relayed::No, soon: false,
        });
        self.sources.len() - 1
    }
    /// Takes what this source has out of the count of who has what.
    fn uncount(&mut self, k: usize) {
        if self.avail.is_empty() { return }
        for (w, &bits) in self.sources[k].has.words().iter().enumerate() {
            let mut b = bits;
            while b != 0 { let i = w * 64 + b.trailing_zeros() as usize; self.avail[i] = self.avail[i].saturating_sub(1); b &= b - 1 }
        }
    }
    fn forget(&mut self, k: usize, a: &mut Acts) { let id = self.sources[k].id; self.shut(id, a); self.uncount(k); self.sources.remove(k); }

    fn mark(&mut self, i: u32, a: &mut Acts) {
        if self.have.get(i) || i >= self.count { return }
        for s in &mut self.sources { if s.can(&self.known, i) { s.useful = s.useful.saturating_sub(1) } }
        self.have.set(i); self.left -= 1; self.fresh.push(i);
        if !self.telling { self.telling = true; a.push(Act::News) }
    }

    fn know(&mut self, i: u32, sum: Sum) {
        if !self.known.set(i) { return }
        self.sums.set(i, sum);
        if self.have.get(i) { return }
        for s in &mut self.sources { if !s.origin && s.has(i) { s.useful += 1; if !s.all { s.fresh.push(i) } } }
    }

    /// It passed on something that isn't what the sender has. Never ask it again in this transfer.
    fn liar(&mut self, id: u32, a: &mut Acts) { if let Some(k) = self.src(id) { self.liars.insert(self.sources[k].pid.clone()); self.forget(k, a) } }

    fn empty(&mut self) {
        (self.have, self.known, self.sums, self.avail) = (Bits::new(self.count), Bits::new(self.count), Sums::default(), Vec::new());
        (self.left, self.low, self.at) = (self.count, 0, None);
        self.fresh.clear();
    }

    /// Nothing counts until it has been read from disk and compared again. `sure`: what we had before this piece should still match.
    fn over_again(&mut self, sure: Option<u32>, strict: bool, a: &mut Acts) {
        // If we were in the middle of looking, what's left to look at is the same as when that began.
        let was = self.check.take();
        let mut check = Check::new(None);
        if let Some(sure) = sure {
            let looking = self.phase == Phase::Checking;
            let had: Vec<bool> = (0..self.count).map(|i| self.have.get(i)).collect();
            (check.only, check.sure, check.strict) = match was {
                Some(c) if looking => (c.only, c.sure.min(sure), strict || c.strict),
                _ => (Some(had), sure, strict),
            };
        }
        self.empty();
        self.round += 1;
        self.phase = if sure.is_some() { Phase::Checking } else { Phase::New };
        if sure.is_some() { self.check = Some(check); a.push(Act::Look) }
    }

    // ----- starting and stopping -----
    fn start(&mut self, a: &mut Acts) {
        for s in &mut self.sources { s.fails = 0; s.wait = Duration::ZERO; s.next = None }
        if !self.ticking { self.ticking = true; a.push(Act::Tick) }
        for id in self.everyone() { self.tend(id, a) }
        self.maybe_done(a);
    }

    fn maybe_done(&mut self, a: &mut Acts) {
        if self.left > 0 || self.writing > 0 || !self.running() { return }
        self.over = true; self.shut_all(a); a.push(Act::Done);
    }

    fn shut_all(&mut self, a: &mut Acts) { for id in self.everyone() { self.shut(id, a) } }
    fn shut(&mut self, id: u32, a: &mut Acts) {
        let Some(k) = self.src(id) else { return };
        for g in self.sources[k].groups.iter().map(|g| g.g).collect::<Vec<_>>() { self.end(id, g, a) }
        if let Relayed::Line(key) = self.sources[k].relayed { self.lose_quietly(key, a) }
        self.sources[k].relayed = Relayed::No;
    }
    fn end(&mut self, id: u32, g: u64, a: &mut Acts) {
        let Some(k) = self.src(id) else { return };
        let s = &mut self.sources[k];
        let Some(at) = s.groups.iter().position(|o| o.g == g) else { return };
        let group = s.groups.remove(at);
        a.push(Act::Signal(s.pid.clone(), Sig::End { g }));
        for key in group.lanes.into_values() { self.lose_quietly(key, a) }
    }

    // ----- lanes -----
    /// Keep enough lanes open to everyone who has something still missing here.
    fn tend(&mut self, id: u32, a: &mut Acts) {
        let Some(k) = self.src(id).filter(|_| self.running()) else { return };
        let now = Instant::now();
        let s = &mut self.sources[k];
        if s.useful == 0 || s.next.is_some_and(|t| now < t) { return }
        if s.hidden {
            if s.relayed == Relayed::No { s.wait = (s.wait * 2).clamp(secs(1), secs(15)); s.next = Some(now + s.wait); self.use_relay(k, a) }
            return;
        }
        let have: u32 = s.groups.iter().map(|g| g.left).sum();
        if have as usize >= LANES { return }
        let short = LANES as u32 - have;
        self.g += 1;
        s.groups.push(Group { g: self.g, left: short, asked: short, lanes: HashMap::new(), gone: HashSet::new(), opened: false, due: now + secs(12), checked: false });
        s.wait = (s.wait * 2).clamp(secs(1), secs(30));
        s.next = Some(now + if s.relayed == Relayed::No { s.wait } else { secs(60) });
        a.push(Act::Ask(s.pid.clone(), Ask::Lanes { g: self.g, lanes: short }));
    }

    fn use_relay(&mut self, k: usize, a: &mut Acts) { self.keys += 1; self.sources[k].relayed = Relayed::Setting; a.push(Act::Relay(self.sources[k].id, self.keys)) }

    /// Lanes tend to go together, so wait a moment and replace them all at once.
    fn soon(&mut self, id: u32, a: &mut Acts) { if let Some(k) = self.src(id).filter(|_| self.running()) { if !std::mem::replace(&mut self.sources[k].soon, true) { a.push(Act::Soon(id)) } } }

    fn opened(&mut self, key: u64, pipe: Option<PipeRef>, a: &mut Acts) {
        let Some(l) = self.lanes.get_mut(&key) else { return };
        if l.open { return }
        l.open = true;
        if pipe.is_some() { l.pipe = pipe }
        let (src, g, relay) = (l.src, l.g, l.relay);
        if let Some(k) = self.src(src) {
            let s = &mut self.sources[k];
            s.wait = Duration::ZERO; s.fails = 0;
            if !relay {
                s.next = None;
                if let Some(o) = s.groups.iter_mut().find(|o| o.g == g) { o.opened = true }
                // No need for the slow way any more, once what's on it is in.
                if let Relayed::Line(r) = s.relayed { if let Some(l) = self.lanes.get_mut(&r) { l.retired = true } self.retire(r, a) }
            }
        }
        self.fill(a);
    }

    /// A lane is gone. Hands back whatever it was bringing, and sees to a replacement.
    fn lose(&mut self, key: u64, a: &mut Acts) {
        let Some(l) = self.lanes.get(&key) else { return };
        let (src, g, relay) = (l.src, l.g, l.relay);
        self.lose_quietly(key, a);
        let Some(k) = self.src(src) else { return };
        if relay {
            let (s, t) = (&mut self.sources[k], Instant::now() + secs(1));
            if !s.hidden { s.next = Some(s.next.map_or(t, |n| n.min(t))) }
        } else if self.sources[k].groups.iter().any(|o| o.g == g && o.left == 0) { self.gone(src, g, a) }
        self.soon(src, a); self.fill(a);
    }

    fn lose_quietly(&mut self, key: u64, a: &mut Acts) {
        let Some(mut l) = self.lanes.remove(&key) else { return };
        for (i, p) in std::mem::take(&mut l.out) { self.let_go(l.src, i, p) }
        if let Some(k) = self.src(l.src) {
            let s = &mut self.sources[k];
            s.lanes.retain(|&x| x != key);
            if l.relay { if s.relayed == Relayed::Line(key) { s.relayed = Relayed::No } a.push(Act::Signal(s.pid.clone(), Sig::End { g: l.g })) }
            else if let Some(o) = s.groups.iter_mut().find(|o| o.g == l.g) { o.lanes.remove(&l.n); o.gone.insert(l.n); o.left = o.left.saturating_sub(1) }
        }
        if l.relay { if let Some(p) = l.pipe { a.push(Act::Hang(p)) } } else if let Some(id) = l.id { a.push(Act::Shut(id)) }
    }

    /// No lane of this try is left, or none opened in time.
    fn gone(&mut self, id: u32, g: u64, a: &mut Acts) {
        let Some(k) = self.src(id) else { return };
        let opened = self.sources[k].groups.iter().any(|o| o.g == g && o.opened);
        self.end(id, g, a);
        if !self.running() { return }
        let s = &mut self.sources[k];
        if !opened && !s.lanes.iter().any(|l| self.lanes.get(l).is_some_and(|l| l.open && !l.relay)) {
            s.fails += 1;
            if s.fails >= 2 && s.relayed == Relayed::No { self.use_relay(k, a) }
        }
        self.tend(id, a);
    }

    fn tick(&mut self, a: &mut Acts) {
        if !self.running() { self.ticking = false; return }
        a.push(Act::Tick);
        let now = Instant::now();
        for id in self.everyone() {
            let Some(k) = self.src(id) else { continue };
            let late: Vec<u64> = self.sources[k].groups.iter_mut().filter(|o| now >= o.due && !o.checked).map(|o| { o.checked = true; o.g }).collect();
            for g in late {
                let shut: Vec<u64> = self.sources[k].groups.iter().find(|o| o.g == g).map_or(Vec::new(), |o| o.lanes.values().copied().filter(|l| !self.lanes.get(l).is_some_and(|l| l.open)).collect());
                for l in shut { self.lose_quietly(l, a) }
                let Some(o) = self.sources[k].groups.iter_mut().find(|o| o.g == g) else { continue };
                o.left = o.lanes.len() as u32; // those that were never offered won't come
                if o.left == 0 { self.gone(id, g, a) }
            }
            let s = &mut self.sources[k];
            if cfg!(debug_assertions) { let n = s.useful; s.recount(&self.have, &self.known); assert_eq!(n, s.useful, "lost count") }
            s.speed = s.speed * 0.5 + (s.came - s.was) as f64 * 0.5; s.was = s.came;
            // Pieces it didn't have the last time.
            let back: Vec<u32> = s.missed.iter_mut().filter(|(_, m)| m.1.is_some_and(|t| now > t)).map(|(&i, m)| { m.1 = None; i }).collect();
            for i in back { if !self.have.get(i) && s.can(&self.known, i) { s.useful += 1 } }
            if s.flying > 0 && now - s.heard > secs(30) { self.shut(id, a) }
            if let Relayed::Line(key) = self.sources[k].relayed {
                if self.lanes.get(&key).is_some_and(|l| (!l.open && now > l.due) || !l.pipe.as_ref().is_some_and(|p| p.open())) { self.lose(key, a) }
            }
            self.tend(id, a);
        }
        self.fill(a);
    }

    // ----- pieces -----
    fn unbusy(&mut self, i: u32) { if let Some(n) = self.busy.get_mut(&i) { *n -= 1; if *n == 0 { self.busy.remove(&i); } } }

    /// Which piece to ask source k for next.
    fn take(&mut self, k: usize) -> Option<u32> {
        let State { sources, lanes, have, known, busy, avail, low, at, count, many, .. } = self;
        let want = |s: &Source, i: u32| !have.get(i) && !busy.contains_key(&i) && s.can(known, i);
        if sources[k].useful == 0 { return None }
        // From someone still receiving, the newest first: those are still in their memory.
        if !sources[k].all { while let Some(i) = sources[k].fresh.pop() { if want(&sources[k], i) { return Some(i) } } }
        while *low < *count && (have.get(*low) || busy.contains_key(low)) { *low += 1 }
        let s = &sources[k];
        if *many && *low < *count { // the rarest first, each receiver starting at a random place, so they have different pieces to swap
            let span = (*count - *low).min(SPREAD);
            let start = at.map_or_else(random, |a| a.saturating_sub(*low)) % span;
            let rare = |i: u32| avail.get(i as usize).copied().unwrap_or(0);
            let mut best: Option<u32> = None;
            for n in 0..span {
                let i = *low + (start + n) % span;
                if want(s, i) && best.is_none_or(|b| rare(i) < rare(b)) { best = Some(i); if rare(i) == 0 { break } }
            }
            if let Some(b) = best {
                // What others can bring is mostly left to them, to spare the sender.
                let helped = || sources.iter().enumerate().any(|(j, o)| j != k && o.can(known, b) && o.lanes.iter().any(|l| lanes.get(l).is_some_and(|l| l.open)));
                if s.origin && s.flying >= SPARED && rare(b) > 0 && helped() { return None }
                *at = Some(b + 1);
                return Some(b);
            }
        }
        let first = *low as usize / 64;
        for w in first..have.words().len() {
            let mut bits = s.word(have, known, w);
            if w == first { bits &= !0 << (*low % 64) }
            while bits != 0 { let i = w as u32 * 64 + bits.trailing_zeros(); if want(s, i) { return Some(i) } bits &= bits - 1 }
        }
        None
    }

    /// Nothing new to ask for: help with a piece that's slow to come, from someone else or on another lane.
    fn slow(&self, k: usize, key: u64) -> Option<u32> {
        let (now, s) = (Instant::now(), &self.sources[k]);
        self.lanes.iter().filter(|(&o, _)| o != key).flat_map(|(_, l)| l.out.iter().map(move |(i, p)| (l.src, *i, p.at)))
            .find(|&(src, i, at)| now - at > secs(if src == s.id { 10 } else { 5 }) && s.can(&self.known, i) && self.busy.get(&i) == Some(&1) && !self.saving.contains(&i)).map(|x| x.1)
    }

    /// Share pieces out evenly over people, then lanes.
    fn fill(&mut self, a: &mut Acts) {
        if !self.running() || self.flying >= FLYING || self.writing >= SAVING { return }
        let from: Vec<u32> = self.sources.iter().filter(|s| s.useful > 0 && s.lanes.iter().any(|l| self.lanes.get(l).is_some_and(|l| l.open && !l.retired))).map(|s| s.id).collect();
        if from.is_empty() { return }
        let each = (FLYING / from.len()).max(1);
        let mut empty = HashSet::new();
        for w in 1..=WINDOW {
            for &id in &from {
                let Some(k) = self.src(id) else { continue };
                for key in self.sources[k].lanes.clone() {
                    let s = &self.sources[k];
                    // With many receivers, about a second's worth at a time: what's on its way to two of them is sent twice.
                    let most = if self.many && s.origin { each.min(SPARED + (s.speed * 1.5 / PIECE as f64).ceil() as usize) } else { each };
                    if empty.contains(&id) || s.flying >= most { break }
                    if self.flying >= FLYING || self.writing >= SAVING { return }
                    let Some(pipe) = self.lanes.get(&key).filter(|l| l.open && !l.retired && l.out.len() < w.min(l.window)).and_then(|l| l.pipe.clone()) else { continue };
                    let (i, dup) = match self.take(k) { Some(i) => (i, false), None => match self.slow(k, key) { Some(i) => (i, true), None => { empty.insert(id); break } } };
                    let now = Instant::now();
                    let s = &mut self.sources[k];
                    if s.flying == 0 { s.heard = now }
                    s.flying += 1; self.flying += 1; *self.busy.entry(i).or_insert(0) += 1;
                    self.peak = self.peak.max(self.flying + self.writing);
                    if let Some(l) = self.lanes.get_mut(&key) { l.out.push((i, Part { buf: Vec::new(), n: 0, got: 0, sum: None, at: now, dup })) }
                    a.push(Act::Send(key, pipe, i));
                }
            }
        }
    }

    /// A piece won't come from there after all.
    fn let_go(&mut self, src: u32, i: u32, p: Part) {
        self.flying -= 1; self.unbusy(i);
        if let Some(k) = self.src(src) { self.sources[k].flying -= 1 }
        if !p.dup { self.part = self.part.saturating_sub(p.n as u64) }
        if self.spare.len() < 8 && !p.buf.is_empty() { self.spare.push(p.buf) }
        if !self.have.get(i) { self.low = self.low.min(i) }
    }

    /// The hash that what's in this frame has to belong to, and the size of the piece. None if it isn't something we asked this one for.
    fn expects(&self, key: u64, u: &[u8]) -> Option<(Sum, u32)> {
        let (i, first) = (u32::from_be_bytes(*u.first_chunk()?), u32::from_be_bytes(*u.get(4..)?.first_chunk()?));
        let said: Sum = *u.get(8..)?.first_chunk()?;
        let l = self.lanes.get(&key)?;
        let (_, p) = l.out.iter().find(|o| o.0 == i)?;
        if first >= 64 { return None }
        // The original sender says what it is, once. Anyone else has to match what the sender said.
        let sum = if self.known.get(i) { self.sums.get(i) } else { if !self.sources[self.src(l.src)?].origin { return None } p.sum.unwrap_or(said) };
        Some((sum, piece_size(self.total, i) as u32))
    }

    /// Something arrived on a lane. `good`: what it had to match, and what's in it if every bit of that was proven.
    /// Returns how many bytes of a piece it was.
    fn frame(&mut self, key: u64, u: &[u8], good: Option<(Sum, Option<Vec<(u16, &[u8])>>)>, a: &mut Acts) -> usize {
        if u.len() < 8 { return 0 }
        let Some(l) = self.lanes.get_mut(&key) else { return 0 };
        let (i, off) = (u32::from_be_bytes([u[0], u[1], u[2], u[3]]), u32::from_be_bytes([u[4], u[5], u[6], u[7]]));
        let (src, relay) = (l.src, l.relay);
        let at = l.out.iter().position(|o| o.0 == i);
        let Some(k) = self.sources.iter().position(|s| s.id == src) else { return 0 };
        self.sources[k].heard = Instant::now();
        if off == NONE {
            if i == READY && relay { self.opened(key, None, a); return 0 }
            let Some(at) = at else { return 0 };
            let (_, p) = l.out.swap_remove(at);
            self.let_go(src, i, p);
            // Ask again later: the file it's in may be finished by then.
            let s = &mut self.sources[k];
            if !self.have.get(i) && s.can(&self.known, i) { s.useful = s.useful.saturating_sub(1) }
            let m = s.missed.entry(i).or_insert((0, None));
            m.1 = Some(Instant::now() + Duration::from_millis(2000 << m.0.min(5)).min(secs(60)));
            m.0 += 1;
            self.retire(key, a); self.fill(a);
            return 0;
        }
        let Some(at) = at else { return 0 };
        let size = piece_size(self.total, i);
        let Some((sum, Some(list))) = good else {
            // Not what the sender has. From anyone else, that's the last we take from them. The sender gets a few tries: disks and memory do go wrong.
            if !self.sources[k].origin { self.liar(src, a); return 0 }
            self.bad += 1;
            let (_, p) = l.out.swap_remove(at);
            self.let_go(src, i, p); self.retire(key, a); self.fill(a);
            return 0;
        };
        let p = &mut l.out[at].1;
        if p.sum.is_some_and(|s| s != sum) { return 0 } // it became known meanwhile, and was something else
        p.sum = Some(sum);
        if p.buf.len() != size { let mut b = self.spare.pop().unwrap_or_default(); b.resize(size, 0); p.buf = b }
        let mut got = 0;
        for (g, b) in list {
            if p.got >> g & 1 == 1 { continue }
            let from = g as usize * GROUP_SIZE;
            p.buf[from..from + b.len()].copy_from_slice(b);
            p.got |= 1 << g;
            got += b.len();
        }
        p.n += got;
        self.sources[k].came += got as u64;
        if !p.dup { self.part += got as u64 }
        if p.n < size { return got }
        let (_, p) = l.out.swap_remove(at);
        if self.have.get(i) || self.saving.contains(&i) { self.let_go(src, i, p); self.retire(key, a); self.fill(a); return got }
        // It stays marked busy until it's saved.
        self.flying -= 1; self.sources[k].flying -= 1; self.writing += 1; self.saving.insert(i);
        a.push(Act::Save(Save { i, buf: p.buf, sum, dup: p.dup, round: self.round }));
        self.retire(key, a); self.fill(a);
        got
    }

    fn retire(&mut self, key: u64, a: &mut Acts) { if self.lanes.get(&key).is_some_and(|l| l.retired && l.out.is_empty()) { self.lose(key, a) } }

    /// It came from someone else first.
    fn cancel(&mut self, i: u32, a: &mut Acts) {
        if !self.busy.contains_key(&i) { return }
        let hits: Vec<u64> = self.lanes.iter().filter(|(_, l)| l.out.iter().any(|o| o.0 == i)).map(|(&k, _)| k).collect();
        for key in hits {
            let Some(l) = self.lanes.get_mut(&key) else { continue };
            let Some(at) = l.out.iter().position(|o| o.0 == i) else { continue };
            let (src, pipe, (_, p)) = (l.src, l.pipe.clone(), l.out.swap_remove(at));
            if let Some(q) = pipe { a.push(Act::Send(key, q, i + DROP)) }
            self.let_go(src, i, p); self.retire(key, a);
        }
    }
}

fn random() -> u32 { let mut b = [0; 4]; let _ = getrandom::fill(&mut b); u32::from_le_bytes(b) }
