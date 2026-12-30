//! Giving pieces to one person: opens lanes when asked, answers requests, keeps to the speed limit. The far end may be a browser (web/direct.js).
//! Memory: at most two pieces read ahead and 1 MB queued for each lane, so about 50 MB for someone who asks for everything and takes nothing;
//! an honest receiver never has more than 64 pieces (16 MB) on their way.
use crate::disk::Shelf;
use crate::bao::{pack, PieceOutboard, GROUP_SIZE};
use crate::engine::*;
use crate::pipe::{Json, LaneEvents, LaneId, PipeRef};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Biggest frame browsers are sure to take, less our 8 bytes.
const FRAME: usize = 4 * GROUP_SIZE;
/// Stop queueing on a lane above this.
const HIGH: usize = 1 << 20;
/// Requests waiting on one lane. Nobody honest has more.
const JOBS: usize = 40;

/// Called on a thread of its own, in order, never from inside a call to `Serving`.
pub trait ServeOut: Send + Sync {
    /// Goes to the receiver as `sigS`.
    fn signal(&self, s: Sig);
    fn trouble(&self, t: Trouble);
}

struct Group { g: u64, relay: bool, want: usize, lanes: Vec<Arc<Lane>> }

#[derive(Default)]
struct Groups { list: Vec<Group>, seen: Vec<(u64, Instant)>, closed: bool, told: Option<Instant> }

/// One per thing being given and per person getting it.
pub struct Serving { me: Weak<Serving>, engine: Arc<Engine>, shelf: Arc<dyn Shelf>, limiter: Arc<Limiter>, up: Arc<dyn ServeOut>, st: Mutex<Groups>, bytes: AtomicU64 }

struct Ready { buf: Vec<u8>, tree: PieceOutboard }
/// `got`: None while it's being read, Some(None) if it isn't here.
struct Want { i: u32, off: bool, asked: bool, got: Option<Option<Arc<Ready>>> }
#[derive(Default)]
struct LaneState {
    pipe: Option<PipeRef>, dead: bool, jobs: VecDeque<Want>, pumping: bool, again: bool,
    /// How much of the first job has been sent.
    at: usize,
    /// Bytes already booked with the limiter, and when they may go.
    paid: usize, until: Option<Instant>,
    checking: bool,
}
struct Lane { of: Weak<Serving>, g: u64, n: u32, relay: bool, id: OnceLock<LaneId>, st: Mutex<LaneState> }

impl Serving {
    pub fn new(engine: &Arc<Engine>, shelf: Arc<dyn Shelf>, limiter: Arc<Limiter>, up: Arc<dyn ServeOut>) -> Arc<Serving> {
        Arc::new_cyclic(|me| Serving { me: me.clone(), engine: engine.clone(), shelf, limiter, up, st: Mutex::default(), bytes: AtomicU64::new(0) })
    }

    /// Bytes of pieces sent so far.
    pub fn bytes(&self) -> u64 { self.bytes.load(Relaxed) }

    /// Is this a new, sensible request? Nobody gets new lanes without end.
    fn fresh(st: &mut Groups, g: u64) -> bool {
        let now = Instant::now();
        st.seen.retain(|s| now - s.1 < Duration::from_secs(60));
        if st.closed || st.list.iter().any(|o| o.g == g) || st.seen.iter().any(|s| s.0 == g) || st.seen.iter().filter(|s| now - s.1 < Duration::from_secs(10)).count() >= 20 { return false }
        st.seen.push((g, now));
        true
    }

    /// Answers `fetch {g, lanes}`.
    pub fn open(&self, g: u64, lanes: u32) {
        if lanes == 0 { return }
        let want = (lanes as usize).min(LANES);
        let mut gone = Vec::new();
        {
            let mut st = hold(&self.st);
            if !Self::fresh(&mut st, g) { return }
            let mut total = want;
            for k in (0..st.list.len()).rev() { // the oldest make room
                let o = &st.list[k];
                let dead = o.lanes.iter().filter(|l| hold(&l.st).dead).count();
                let live = if dead < o.lanes.len() || o.lanes.len() < o.want { o.want - dead } else { 0 };
                total += live;
                if live == 0 || total > LANES { gone.push(st.list.remove(k)) }
            }
            st.list.push(Group { g, relay: false, want, lanes: Vec::new() });
        }
        for o in gone { Self::end(o) }
        self.more(g);
    }

    fn more(&self, g: u64) {
        let (new, rest) = {
            let mut st = hold(&self.st);
            let Some(group) = st.list.iter_mut().find(|o| o.g == g) else { return };
            let from = group.lanes.len();
            let new: Vec<Arc<Lane>> = (from..group.want.min(from + LANES)).map(|n| Arc::new(Lane::new(&self.me, g, n as u32, false))).collect();
            group.lanes.extend(new.iter().cloned());
            (new, group.lanes.len() < group.want)
        };
        let me = self.me.clone();
        if rest { self.engine.after(Duration::from_millis(700), move || if let Some(s) = me.upgrade() { s.more(g) }) }
        for l in &new {
            let id = self.engine.lanes.offer(l.n, l.clone());
            let _ = l.id.set(id);
            if hold(&l.st).dead { self.engine.lanes.close(id) }
        }
        self.engine.after(Duration::from_secs(20), move || for l in new { if !hold(&l.st).pipe.as_ref().is_some_and(|p| p.open()) { l.close() } });
    }

    /// Answers `fetch {g, relay}`: the slow way, through the server. Whatever the channel brings goes into what this returns, with any id.
    pub fn open_relay(&self, g: u64, pipe: PipeRef) -> Option<Arc<dyn LaneEvents>> {
        let l = Arc::new(Lane::new(&self.me, g, 0, true));
        let mut gone = Vec::new();
        {
            let mut st = hold(&self.st);
            if !Self::fresh(&mut st, g) { return None }
            while let Some(k) = st.list.iter().position(|o| o.relay) { gone.push(st.list.remove(k)) }
            hold(&l.st).pipe = Some(pipe.clone());
            st.list.push(Group { g, relay: true, want: 1, lanes: vec![l.clone()] });
        }
        for o in gone { Self::end(o) }
        pipe.send(&frame(READY, NONE, &[]));
        Some(l)
    }

    /// A `sigD` from the receiver.
    pub fn got(&self, s: Sig) {
        match s {
            Sig::End { g } => { let o = { let mut st = hold(&self.st); st.list.iter().position(|o| o.g == g).map(|k| st.list.remove(k)) }; if let Some(o) = o { Self::end(o) } }
            Sig::Lane { g, n, d } => {
                let l = hold(&self.st).list.iter().find(|o| o.g == g && !o.relay).and_then(|o| o.lanes.get(n as usize).cloned());
                if let Some(id) = l.and_then(|l| l.id.get().copied()) { self.engine.lanes.signal(id, d) }
            }
        }
    }

    fn end(o: Group) { for l in o.lanes { l.close() } }

    pub fn close(&self) {
        let list = { let mut st = hold(&self.st); st.closed = true; std::mem::take(&mut st.list) };
        for o in list { Self::end(o) }
    }

    fn trouble(&self, t: Trouble) {
        { let mut st = hold(&self.st); if st.closed || st.told.is_some_and(|a| a.elapsed() < Duration::from_secs(10)) { return } st.told = Some(Instant::now()) }
        let up = self.up.clone();
        self.engine.say(move || up.trouble(t));
    }
}

impl Drop for Serving { fn drop(&mut self) { self.close() } }

fn frame(i: u32, off: u32, part: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(8 + part.len());
    f.extend_from_slice(&i.to_be_bytes()); f.extend_from_slice(&off.to_be_bytes()); f.extend_from_slice(part);
    f
}

impl Lane {
    fn new(of: &Weak<Serving>, g: u64, n: u32, relay: bool) -> Lane { Lane { of: of.clone(), g, n, relay, id: OnceLock::new(), st: Mutex::default() } }

    fn close(&self) {
        let pipe = { let mut st = hold(&self.st); if st.dead { return } st.dead = true; st.jobs.clear(); st.pipe.take() };
        if self.relay { if let Some(p) = pipe { p.close() } } else if let (Some(&id), Some(s)) = (self.id.get(), self.of.upgrade()) { s.engine.lanes.close(id) }
    }

    /// Reads the next few pieces asked for, if that isn't under way.
    fn load(self: &Arc<Self>, s: &Arc<Serving>) {
        let todo: Vec<u32> = hold(&self.st).jobs.iter_mut().take(4).filter(|j| !j.asked && !j.off).map(|j| { j.asked = true; j.i }).collect();
        for i in todo {
            let (l, w) = (self.clone(), Arc::downgrade(s));
            s.engine.work(true, move || {
                let Some(s) = w.upgrade() else { return };
                if !hold(&l.st).jobs.iter().any(|j| j.i == i && !j.off) { return l.pump() }
                let r = match s.shelf.load(i) { Ok(b) => b.and_then(|buf| Some(Arc::new(Ready { tree: s.engine.tree(&buf)?, buf }))), Err(t) => { s.trouble(t); None } };
                if let Some(j) = hold(&l.st).jobs.iter_mut().find(|j| j.i == i && j.asked && j.got.is_none()) { j.got = Some(r) }
                l.pump();
            });
        }
    }

    /// Sends what's ready until the lane is full, the limit says wait, or there's nothing more. One thread at a time.
    fn pump(self: &Arc<Self>) {
        let Some(s) = self.of.upgrade() else { return };
        { let mut st = hold(&self.st); if st.pumping { st.again = true; return } st.pumping = true }
        loop {
            while self.step(&s) {}
            let mut st = hold(&self.st);
            if !st.again { st.pumping = false; break }
            st.again = false;
        }
        self.load(&s);
    }

    /// One frame. False: nothing to do now; whatever changes that calls `pump` again.
    fn step(self: &Arc<Self>, s: &Arc<Serving>) -> bool {
        let (pipe, i, ready, at, paid) = {
            let mut st = hold(&self.st);
            let Some(pipe) = st.pipe.clone().filter(|_| !st.dead) else { return false };
            let (i, off, got) = match st.jobs.front() { Some(j) => (j.i, j.off, j.got.clone()), None => return false };
            if off { drop(st); self.next(s); return true }
            if st.until.is_some_and(|t| t > Instant::now()) { return false }
            let Some(ready) = got else { return false };
            (pipe, i, ready, st.at, std::mem::take(&mut st.paid))
        };
        if !pipe.open() { if !self.relay { self.close() } return false }
        let Some(r) = ready else { pipe.send(&frame(i, NONE, &[])); self.next(s); return true };
        if pipe.queued() > HIGH {
            // `drained` wakes us. The timer is in case it was missed.
            let go = { let mut st = hold(&self.st); st.paid = paid; !std::mem::replace(&mut st.checking, true) };
            if go { let l = Arc::downgrade(self); s.engine.after(Duration::from_secs(1), move || if let Some(l) = l.upgrade() { hold(&l.st).checking = false; l.pump() }) }
            return false;
        }
        // Smaller bites when there's a low limit, so the other end sees it moving. Whole groups, since each comes with its proof.
        let step = s.limiter.rate().map_or(FRAME, |r| ((r / 4.0) as usize / GROUP_SIZE * GROUP_SIZE).clamp(GROUP_SIZE, FRAME));
        let n = if paid > 0 { paid } else { step.min(r.buf.len() - at) };
        if paid == 0 {
            if let Some(t) = s.limiter.take(n + 8) {
                { let mut st = hold(&self.st); st.until = Some(t); st.paid = n }
                let l = Arc::downgrade(self);
                s.engine.at(t, move || if let Some(l) = l.upgrade() { l.pump() });
                return false;
            }
        }
        // The hash of the whole piece goes in front. Only the original sender is believed about that.
        let (first, count) = ((at / GROUP_SIZE) as u16, n.div_ceil(GROUP_SIZE) as u16);
        if !pipe.send(&frame(i, first as u32, &[&r.tree.root.0[..], &pack(&r.buf, &r.tree, first, count)].concat())) { self.close(); return false }
        s.bytes.fetch_add(n as u64, Relaxed);
        if at + n >= r.buf.len() { self.next(s) } else { hold(&self.st).at = at + n }
        true
    }

    fn next(self: &Arc<Self>, s: &Arc<Serving>) { { let mut st = hold(&self.st); st.jobs.pop_front(); st.at = 0 } self.load(s) }

    /// From a network thread: the work itself happens elsewhere.
    fn wake(&self, s: &Arc<Serving>) {
        let l = hold(&s.st).list.iter().find(|o| o.g == self.g).and_then(|o| o.lanes.get(self.n as usize).cloned());
        if let Some(l) = l { s.engine.work(true, move || l.pump()) }
    }
}

impl LaneEvents for Lane {
    fn signal(&self, _: LaneId, d: Json) {
        let Some(s) = self.of.upgrade() else { return };
        if hold(&self.st).dead { return }
        let (up, g, n) = (s.up.clone(), self.g, self.n);
        s.engine.say(move || up.signal(Sig::Lane { g, n, d }));
    }

    fn open(&self, _: LaneId, p: PipeRef) {
        { let mut st = hold(&self.st); if st.dead { return } st.pipe = Some(p) }
        // The far end may have seen it open first, and asked already.
        if let Some(s) = self.of.upgrade() { self.wake(&s) }
    }

    fn data(&self, _: LaneId, frame: Vec<u8>) {
        let Some(s) = self.of.upgrade() else { return };
        let count = s.shelf.count();
        {
            let mut st = hold(&self.st);
            if st.dead { return }
            for v in frame.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)) {
                if v >= DROP { for j in st.jobs.iter_mut().filter(|j| j.i == v - DROP) { j.off = true; j.got = None } continue } // got it elsewhere
                if v >= count { continue }
                if st.jobs.len() >= JOBS { break }
                st.jobs.push_back(Want { i: v, off: false, asked: false, got: None });
            }
        }
        self.wake(&s);
    }

    fn drained(&self, _: LaneId) { if let Some(s) = self.of.upgrade() { self.wake(&s) } }
    fn closed(&self, _: LaneId) { let mut st = hold(&self.st); st.dead = true; st.jobs.clear(); st.pipe = None }
}

// ---------- hashes ----------
/// Pieces in one block, and pieces read at once.
const BLOCK: usize = 256;
const AHEAD: u32 = 2;
type OnBlock = Box<dyn FnMut(u32, Vec<u8>) + Send>;

/// Hashes of every piece, worked out in the background, in order.
pub struct HashRun { st: Mutex<Hashing> }
struct Hashing { sums: Vec<u8>, next: u32, ready: std::collections::BTreeMap<u32, Sum>, told: usize, last: Instant, over: bool, on: Option<OnBlock> }

impl HashRun {
    pub fn stop(&self) { let on = { let mut st = hold(&self.st); st.over = true; st.on.take() }; drop(on) }
    /// What has been handed out so far, for someone who says yes later: (first piece, 32 bytes each).
    pub fn so_far(&self) -> Vec<(u32, Vec<u8>)> { let st = hold(&self.st); st.sums[..st.told].chunks(BLOCK * 32).enumerate().map(|(k, c)| ((k * BLOCK) as u32, c.to_vec())).collect() }

    fn step(self: &Arc<Self>, engine: &Arc<Engine>, shelf: &Arc<dyn Shelf>, i: u32) {
        if hold(&self.st).over { return }
        // A piece that can't be read shows up when it's sent. No more hashes then.
        let Ok(Some(b)) = shelf.load(i) else { return self.stop() };
        let sum = engine.digest(&b);
        drop(b);
        let next = {
            let mut st = hold(&self.st);
            if st.over { return }
            st.ready.insert(i, sum);
            loop { let at = (st.sums.len() / 32) as u32; let Some(s) = st.ready.remove(&at) else { break }; st.sums.extend_from_slice(&s) }
            let all = st.sums.len() / 32 == shelf.count() as usize;
            let new = st.sums.len() - st.told;
            if new > 0 && (all || new >= BLOCK * 32 || st.last.elapsed() > Duration::from_millis(200)) {
                let (at, block) = ((st.told / 32) as u32, st.sums[st.told..].to_vec());
                st.told = st.sums.len(); st.last = Instant::now();
                let me = self.clone();
                engine.say(move || { let on = hold(&me.st).on.take(); if let Some(mut on) = on { on(at, block); let mut st = hold(&me.st); if !st.over { st.on = Some(on) } } });
            }
            st.next += 1;
            st.next - 1
        };
        if next < shelf.count() { self.queue(engine, shelf, next) }
    }

    fn queue(self: &Arc<Self>, engine: &Arc<Engine>, shelf: &Arc<dyn Shelf>, i: u32) {
        let (me, e, s) = (self.clone(), Arc::downgrade(engine), shelf.clone());
        engine.work(false, move || if let Some(e) = e.upgrade() { me.step(&e, &s, i) });
    }
}

/// Receivers need these before they can take pieces from each other, so start as early as possible. 32 bytes of memory a piece.
pub fn hash_all(engine: &Arc<Engine>, shelf: Arc<dyn Shelf>, on: impl FnMut(u32, Vec<u8>) + Send + 'static) -> Arc<HashRun> {
    let n = shelf.count().min(AHEAD);
    let run = Arc::new(HashRun { st: Mutex::new(Hashing { sums: Vec::new(), next: n, ready: Default::default(), told: 0, last: Instant::now(), over: false, on: Some(Box::new(on)) }) });
    for i in 0..n { run.queue(engine, &shelf, i) }
    run
}

/// Answers a `sum` message: at most 64 pieces, None for one that isn't there. `done` is called on a worker thread.
pub fn sums_of(engine: &Arc<Engine>, shelf: Arc<dyn Shelf>, list: Vec<u32>, done: impl FnOnce(Vec<Option<Sum>>) + Send + 'static) {
    let e = Arc::downgrade(engine);
    engine.work(true, move || if let Some(e) = e.upgrade() { done(list.into_iter().take(64).map(|i| shelf.load(i).ok().flatten().map(|b| e.digest(&b))).collect()) });
}
