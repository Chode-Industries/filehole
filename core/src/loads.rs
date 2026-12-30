//! What's being sent and received: offers, answers, who has which pieces, and the engine behind it. The other half of room.rs.
use crate::api::{Event, Load, LoadId, LoadTo, State as Is};
use crate::crypto::{b64, new_id, unb64};
use crate::disk::{DiskSink, Shelf, Source, MOST_BYTES, MOST_FILES};
use crate::engine::{piece_count, Ask, Kind, Sig, Sum, Trouble, PIECE};
use crate::fetch::{FetchOut, Fetching};
use crate::json::whole;
use crate::names::{alike, clean, fold};
use crate::pipe::{Json, LaneEvents, PipeRef};
use crate::relay::Relay;
use crate::room::{Msg, State};
use crate::serve::{hash_all, sums_of, HashRun, ServeOut, Serving};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const SHOWN: usize = 500; // names of files kept for the screen
const OFFERS: usize = 50; // unanswered ones from one person

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum St { Away, Asked, Get, Done, No, Stop }

/// Someone we're sending something to.
pub(crate) struct To { pub name: String, /// who it was offered to; nobody else gets it, whatever they're called
    person: String, /// someone else who turned up under that name
    other: String, pid: Option<String>, st: St, have: u64, paused: bool, serving: Option<Arc<Serving>>, summing: u32, speed: f64, was: u64, seen: u64 }

/// Something we send.
pub(crate) struct Out {
    pub id: String, pub order: u64, pub to: Vec<To>,
    src: Arc<Source>, shown: Vec<(String, u64)>, note: String, want: Option<String>, many: bool, hashes: Option<Arc<HashRun>>, over: bool, err: String, told: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum InSt { Offer, Check, Get, Done, Stopped, Failed, Gone }

/// Something someone sends us. `key` is ours and stays; `id` is the sender's offer, and changes when they come back.
pub(crate) struct Inward {
    pub key: LoadId, pub order: u64, pub who: String, pub person: String, pending_person: Option<String>, pub pid: Option<String>, pub swarm: Vec<String>, pub serving: HashMap<String, Arc<Serving>>,
    id: String, name: String, files: Vec<(Vec<String>, u64)>, shown: Vec<(String, u64)>, total: u64, pad: u64, many: bool, one: bool, note: String, st: InSt,
    eng: Option<Arc<Fetching>>, sink: Option<Arc<DiskSink>>, folder: PathBuf, straight: bool, paused: bool, err: String, pub(crate) speed: f64, was: u64, came: HashMap<String, u64>, told: u64,
}

/// What the engine says about something arriving.
pub(crate) enum Fetched { Ask(String, Json), Signal(String, Sig), News, Sums(u32, Vec<u32>), Done, Trouble(Trouble), Others }

struct OnFetch { key: LoadId, tx: Sender<Msg>, cids: Mutex<HashMap<String, String>> }
impl OnFetch { fn say(&self, f: Fetched) { let _ = self.tx.send(Msg::Fetch(self.key.clone(), f)); } }
impl FetchOut for OnFetch {
    fn ask(&self, pid: &str, a: Ask) {
        let m = match a {
            Ask::Lanes { g, lanes } => json!({ "g": g, "lanes": lanes }),
            Ask::Relay { g } => json!({ "g": g, "relay": true, "cid": self.cids.lock().ok().and_then(|c| c.get(pid).cloned()) }),
        };
        self.say(Fetched::Ask(pid.into(), m))
    }
    fn signal(&self, pid: &str, s: Sig) { self.say(Fetched::Signal(pid.into(), s)) }
    fn relay(&self, pid: &str, cb: Arc<dyn LaneEvents>) -> Option<PipeRef> {
        let r = Relay::new(cb);
        self.cids.lock().ok()?.insert(pid.into(), r.name());
        self.tx.send(Msg::Relay(pid.into(), r.clone())).ok()?;
        Some(r)
    }
    fn news(&self) { self.say(Fetched::News) }
    fn sums(&self, q: u32, list: Vec<u32>) { self.say(Fetched::Sums(q, list)) }
    fn done(&self) { self.say(Fetched::Done) }
    fn trouble(&self, t: Trouble) { self.say(Fetched::Trouble(t)) }
    fn others(&self) { self.say(Fetched::Others) }
}

struct OnServe { id: String, pid: String, ours: bool, tx: Sender<Msg> }
impl ServeOut for OnServe {
    fn signal(&self, s: Sig) { let _ = self.tx.send(Msg::Tell(self.pid.clone(), about("sigS", &self.id, s))); }
    fn trouble(&self, t: Trouble) { if self.ours { let _ = self.tx.send(Msg::Spoiled(self.id.clone(), t)); } }
}

fn about(t: &str, id: &str, s: Sig) -> Json {
    let mut m = Map::new();
    s.put(&mut m);
    m.insert("t".into(), t.into()); m.insert("id".into(), id.into());
    Value::Object(m)
}
/// The words for a problem, with the file it's about.
fn words<'a>(t: &Trouble, name: impl Fn(usize) -> Option<&'a String>) -> String { match t.file.and_then(name) { Some(n) => format!("{t} ({n})"), None => t.to_string() } }
fn ease(speed: &mut f64, was: &mut u64, now: u64, dt: f64, paused: bool) -> f64 {
    let b = now.saturating_sub(*was) as f64 / dt;
    *was = now;
    *speed = if paused { 0.0 } else if *speed > 0.0 { *speed * 0.7 + b * 0.3 } else { b };
    b
}
/// Someone else's list of pieces, from the bits in `haves`.
fn unpack(bits: &str, count: u32) -> Option<Vec<u32>> {
    let u = unb64(bits).filter(|u| u.len() == (count as usize).div_ceil(8))?;
    Some((0..count).filter(|i| u[*i as usize / 8] >> (i % 8) & 1 == 1).collect())
}
fn pieces(v: &Json, count: u32, most: usize) -> Option<Vec<u32>> {
    let l = v.as_array().filter(|l| l.len() <= most)?;
    l.iter().map(|i| whole(i).filter(|i| *i < count as u64).map(|i| i as u32)).collect()
}

impl To { fn ended(&self) -> bool { matches!(self.st, St::Done | St::No | St::Stop) } fn cut(&mut self) { if let Some(s) = self.serving.take() { s.close() } self.seen = 0 } }

impl Out {
    fn moved(&self) -> u64 { self.src.total + self.src.pad }
    fn live(&self) -> bool { !self.over && self.to.iter().any(|p| !p.ended()) }
    pub fn moving(&self) -> bool { !self.over && self.to.iter().any(|p| p.st == St::Get) }
    pub fn serves(&self, pid: &str) -> bool { self.to.iter().any(|p| p.pid.as_deref() == Some(pid) && p.serving.is_some() && p.st == St::Get) }
    fn offer(&self) -> Json {
        let files: Vec<_> = self.src.files.iter().map(|f| json!([f.path, f.size, f.mtime])).collect();
        let mut m = json!({ "t": "offer", "id": self.id, "name": self.src.name, "files": files, "total": self.src.total, "mark": format!("{}.{}", self.src.files.len(), self.src.total), "many": self.many, "one": self.src.one, "note": self.note });
        if let Some(w) = &self.want { m["want"] = w.as_str().into() }
        if self.src.pad > 0 { m["pad"] = self.src.pad.into() }
        m
    }
    pub fn show(&self, me: &str) -> Load {
        let size = self.src.total;
        let to: Vec<_> = self.to.iter().map(|p| LoadTo {
            name: p.name.clone(), done: if p.st == St::Done { size } else { p.have.min(size) }, speed: p.speed,
            state: match p.st { _ if self.over && !p.ended() => Is::Stopped, St::Away => Is::Waiting, St::Asked => Is::Offered, St::Get if p.paused => Is::Paused, St::Get if p.have == 0 => Is::Asked, St::Get => Is::Moving, St::Done => Is::Done, St::No => Is::Refused, St::Stop => Is::Stopped },
        }).collect();
        let is = |s: Is| to.iter().any(|t| t.state == s);
        let state = if self.over { Is::Stopped } else if !self.err.is_empty() && self.moving() { Is::Failed } else {
            [Is::Moving, Is::Asked, Is::Paused, Is::Offered, Is::Waiting, Is::Done, Is::Stopped, Is::Refused].into_iter().find(|s| is(*s)).unwrap_or(Is::Done)
        };
        let on: Vec<_> = self.to.iter().zip(&to).filter(|(p, _)| matches!(p.st, St::Get | St::Done)).collect();
        let left = self.to.iter().filter(|p| p.st == St::Get).map(|p| if p.speed > 1000.0 { Some((self.moved() - p.have.min(self.moved())) as f64 / p.speed) } else { None }).reduce(|a, b| Some(a?.max(b?))).flatten();
        Load {
            id: self.id.clone(), incoming: false, name: self.src.name.clone(), from: me.into(), files: self.shown.clone(), count: self.src.files.len(), size,
            done: if on.is_empty() { 0 } else { on.iter().map(|(_, t)| t.done).sum::<u64>() / on.len() as u64 }, speed: self.to.iter().map(|p| p.speed).sum(), left: left.filter(|_| state == Is::Moving),
            state, padded: self.src.pad > 0, note: self.note.clone(), place: String::new(), trouble: self.err.clone(), to,
        }
    }
}

impl Inward {
    fn moved(&self) -> u64 { self.total + self.pad }
    fn count(&self) -> u32 { piece_count(self.moved()) }
    /// Being fetched, or about to be.
    pub fn busy(&self) -> bool { matches!(self.st, InSt::Check | InSt::Get) }
    fn over(&self) -> bool { matches!(self.st, InSt::Done | InSt::Gone) }
    fn done(&self) -> u64 { if self.st == InSt::Done { self.total } else { self.eng.as_ref().map_or(0, |e| e.done_bytes().min(self.total)) } }
    fn haves(&self, re: bool) -> Option<Json> {
        let mut m = json!({ "t": "haves", "id": self.id });
        if re { m["re"] = 1.into() }
        if self.st == InSt::Done { m["all"] = true.into() } else { m["bits"] = b64(&self.eng.as_ref()?.have_bits()).into() }
        Some(m)
    }
    /// Let go of the engine and, unless it's all there, of what isn't finished.
    fn halt(&mut self) {
        for s in std::mem::take(&mut self.serving).into_values() { s.close() }
        if let Some(e) = self.eng.take() { e.close() }
        if let Some(s) = self.sink.take().filter(|_| self.st != InSt::Done) { s.stop() }
        self.paused = false; self.speed = 0.0;
    }
    fn drop_source(&mut self, pid: &str) { if let Some(e) = &self.eng { e.drop_source(pid) } if let Some(s) = self.serving.remove(pid) { s.close() } }
    pub fn show(&self, me: &str) -> Load {
        let done = self.done();
        let state = match self.st {
            InSt::Offer => Is::Offered, InSt::Check => Is::Checking, InSt::Done => Is::Done, InSt::Stopped | InSt::Gone => Is::Stopped, InSt::Failed => Is::Failed,
            InSt::Get if self.paused => Is::Paused,
            InSt::Get if self.eng.as_ref().is_some_and(|e| e.waiting()) => Is::Waiting,
            InSt::Get if done >= self.total => Is::Saving,
            InSt::Get if done == 0 => Is::Asked,
            InSt::Get => Is::Moving,
        };
        let left = (state == Is::Moving && self.speed > 1000.0).then(|| (self.moved().saturating_sub(done)) as f64 / self.speed);
        Load {
            id: self.key.clone(), incoming: true, name: self.name.clone(), from: self.who.clone(), to: vec![LoadTo { name: me.into(), state, done, speed: self.speed }], files: self.shown.clone(), count: self.files.len(), size: self.total, done,
            speed: self.speed, left, state, padded: self.pad > 0, note: self.note.clone(), place: self.sink.as_ref().map_or(String::new(), |s| s.place()), trouble: self.err.clone(),
        }
    }
}

impl State {
    fn inward(&mut self, key: &str) -> Option<&mut Inward> { self.ins.iter_mut().find(|d| d.key == key) }

    // ---------- sending ----------
    pub fn send(&mut self, paths: Vec<PathBuf>, to: Vec<String>, note: String) {
        let mut fine: Vec<String> = vec![];
        for n in self.mesh.people().into_iter().map(|p| p.name).filter(|n| !alike(n, &self.mesh.name)) { if to.iter().any(|t| fold(t) == fold(&n)) { fine.push(n) } }
        if fine.is_empty() { return self.note("Pick who it’s for first.") }
        let (tx, pad) = (self.tx.clone(), self.padding);
        // Walking through folders can take a while.
        let _ = std::thread::Builder::new().name("gather".into()).spawn(move || {
            let s = Source::gather(&paths).map(|mut s| { s.set_pad(pad); s });
            let _ = tx.send(Msg::Gathered(s, fine, note));
        });
    }

    pub fn gathered(&mut self, s: Result<Source, Trouble>, to: Vec<String>, note: String) {
        if !self.inside() { return }
        let src = match s { Ok(s) => Arc::new(s), Err(t) => { let t = format!("{t}."); self.emit(Event::Trouble(t.clone())); return self.note(t) } };
        if src.skipped > 0 { self.note(format!("Left out {} that couldn’t be read.", if src.skipped == 1 { "one thing".into() } else { format!("{} things", src.skipped) })) }
        if !crate::mesh::fits(&json!(src.files.iter().map(|f| json!([f.path, f.size, f.mtime])).collect::<Vec<_>>())) { let t = format!("{}.", Trouble::new(Kind::TooMany)); self.emit(Event::Trouble(t.clone())); return self.note(t) }
        self.order += 1;
        let shown = src.files.iter().take(SHOWN).map(|f| (f.path.join("/"), f.size)).collect();
        let note = clean(&note).chars().take(300).collect();
        let want = self.answers(&to);
        let to: Vec<To> = to.into_iter().map(|name| To { name, person: String::new(), other: String::new(), pid: None, st: St::Away, have: 0, paused: false, serving: None, summing: 0, speed: 0.0, was: 0, seen: 0 }).collect();
        let mut s = Out { id: new_id(), order: self.order, many: to.len() > 1, to, src, shown, note, want, hashes: None, over: false, err: String::new(), told: vec![] };
        for k in 0..s.to.len() { self.offer(&mut s, k) }
        if s.many {
            // What each piece must be, straight from here, so people can safely take pieces from each other.
            let (tx, id) = (self.tx.clone(), s.id.clone());
            s.hashes = Some(hash_all(&self.engine, s.src.clone(), move |at, b| { let _ = tx.send(Msg::Hashes(id.clone(), at, b)); }));
        }
        self.outs.push(s);
    }

    fn offer(&mut self, s: &mut Out, k: usize) {
        let now = self.person(&s.to[k].name);
        let p = &mut s.to[k];
        p.pid = self.here(&p.name).filter(|_| p.person.is_empty() || p.person == now);
        if p.pid.is_some() { p.person = now }
        p.st = if p.pid.is_some() { St::Asked } else { St::Away };
        p.paused = false;
        if let Some(pid) = p.pid.clone() {
            let mut m = s.offer();
            m["from"] = self.mesh.name.clone().into();
            self.tell(&pid, &m)
        }
    }
    pub fn hashed(&mut self, id: &str, at: u32, b: &[u8]) {
        let Some(s) = self.outs.iter().find(|s| s.id == id && !s.over) else { return };
        let m = json!({ "t": "hashes", "id": id, "at": at, "d": b64(b) });
        for p in s.to.iter().filter(|p| p.st == St::Get).filter_map(|p| p.pid.clone()).collect::<Vec<_>>() { self.tell(&p, &m) }
    }
    /// Tells everyone getting it who else is, whenever that changes.
    fn swarm(&mut self, id: &str) {
        let Some(s) = self.outs.iter_mut().find(|s| s.id == id && s.many && !s.over) else { return };
        let peers: Vec<_> = s.to.iter().filter(|p| matches!(p.st, St::Get | St::Done)).filter_map(|p| p.pid.clone()).collect();
        if peers == s.told { return }
        s.told = peers.clone();
        for p in &peers { self.tell(p, &json!({ "t": "swarm", "id": id, "peers": peers })) }
    }
    pub fn spoiled(&mut self, id: &str, t: &Trouble) {
        let Some(s) = self.outs.iter_mut().find(|s| s.id == id && !s.over) else { return };
        s.err = words(t, |k| s.src.files.get(k).and_then(|f| f.path.last()));
        let m = json!({ "t": "trouble", "id": id, "text": s.err });
        let to: Vec<_> = s.to.iter().filter(|p| p.st == St::Get).filter_map(|p| p.pid.clone()).collect();
        for p in to { self.tell(&p, &m) }
    }
    fn withdraw(&mut self, k: usize) {
        let s = &mut self.outs[k];
        let to: Vec<_> = s.to.iter().filter(|p| !p.ended() || p.st == St::Stop).filter_map(|p| p.pid.clone()).collect();
        for p in &mut s.to { p.cut() }
        if let Some(h) = s.hashes.take() { h.stop() }
        s.over = true;
        let m = json!({ "t": "none", "id": s.id });
        for p in to { self.tell(&p, &m) }
    }
    /// We're leaving. Those who said yes keep what they have and may find the rest elsewhere.
    /// How many have arrived, at us or at someone else.
    pub fn arrived(&self) -> usize { self.ins.iter().filter(|d| d.st == InSt::Done).count() + self.outs.iter().flat_map(|s| &s.to).filter(|p| p.st == St::Done).count() }
    /// Nothing is moving, waiting for an answer, or gone wrong.
    pub fn settled(&self) -> bool { self.ins.iter().all(|d| matches!(d.st, InSt::Done | InSt::Stopped | InSt::Gone)) && self.outs.iter().all(|s| s.over || s.to.iter().all(|p| matches!(p.st, St::Done | St::No | St::Stop))) }

    pub fn last_offers(&mut self) {
        let to: Vec<_> = self.outs.iter().filter(|s| !s.over).flat_map(|s| s.to.iter().filter(|p| p.st == St::Asked).filter_map(|p| Some((p.pid.clone()?, json!({ "t": "none", "id": s.id }))))).collect();
        for (p, m) in to { self.tell(&p, &m) }
    }

    // ---------- receiving ----------
    fn offered(&mut self, from: &str, who: &str, person: &str, id: &str, m: &Json) {
        let short = |t: &Json| t.as_str().filter(|t| t.encode_utf16().count() <= 1000).map(clean);
        let (Some(name), Some(list)) = (short(&m["name"]), m["files"].as_array()) else { return };
        if id.is_empty() || list.is_empty() || list.len() > MOST_FILES || self.outs.iter().any(|s| s.id == id) { return }
        let (mut total, mut files) = (0u64, Vec::with_capacity(list.len()));
        for f in list {
            let (Some(path), Some(size)) = (f[0].as_array().filter(|p| !p.is_empty() && p.len() <= 100), whole(&f[1])) else { return };
            let Some(path) = path.iter().map(short).collect::<Option<Vec<_>>>() else { return };
            total = total.saturating_add(size);
            if total > MOST_BYTES { return }
            files.push((path, size));
        }
        let Some(pad) = m.get("pad").map_or(Some(0), whole).filter(|p| total > 0 && *p <= total / 8 + PIECE as u64) else { return };
        let name = Some(name.trim()).filter(|n| !n.is_empty()).unwrap_or("Files").to_string();
        let many = m["many"] == true;
        self.answered(m["want"].as_str().unwrap_or(""), who, person);
        let same = |d: &Inward| alike(&d.who, who) && d.name == name && d.files == files;
        let same_person = |d: &Inward| !d.person.is_empty() && !person.is_empty() && d.person == person;
        let known = self.ins.iter().position(|d| d.id == id);
        if known.is_some_and(|k| !same(&self.ins[k]) || self.ins[k].pad != pad || !same_person(&self.ins[k])) { return }
        // The same files again, after a dropped connection or a reopened page: carry on.
        // A different identity under the same display name may only resume an active transfer that already has verified bytes on disk to prove possession.
        let can_resume = |d: &Inward| same(d) && !d.over() && (same_person(d) || (d.busy() && d.eng.as_ref().is_some_and(|e| e.has_any())));
        if let Some(k) = known.or_else(|| self.ins.iter().position(can_resume)) { return self.back(k, from, person, id, pad, many) }
        if self.ins.iter().filter(|d| alike(&d.who, who) && d.st == InSt::Offer).count() >= OFFERS { return }
        self.order += 1;
        let shown = files.iter().take(SHOWN).map(|(p, n)| (p.join("/"), *n)).collect();
        let key = new_id();
        self.ins.push(Inward {
            key: key.clone(), order: self.order, id: id.into(), who: who.into(), person: person.into(), pending_person: None, pid: Some(from.into()), name, one: files.len() == 1 && m["one"] == true, files, shown, total, pad, many, note: clean(m["note"].as_str().unwrap_or("")).chars().take(300).collect(), st: InSt::Offer,
            swarm: vec![], serving: HashMap::new(), eng: None, sink: None, folder: PathBuf::new(), straight: false, paused: false, err: String::new(), speed: 0.0, was: 0, came: HashMap::new(), told: u64::MAX,
        });
        self.emit(Event::Offered(key));
    }

    /// The sender is back with something we know.
    fn back(&mut self, k: usize, from: &str, person: &str, id: &str, pad: u64, many: bool) {
        let d = &mut self.ins[k];
        let same_person = !d.person.is_empty() && !person.is_empty() && d.person == person;
        let old = d.pid.replace(from.into());
        if d.st == InSt::Done { let m = json!({ "t": "done", "id": id }); return self.tell(from, &m) }
        d.many = many;
        if d.id != id || !same_person {
            for p in old.into_iter().chain(std::mem::take(&mut d.swarm)) { d.drop_source(&p) }
            d.id = id.into(); d.pad = pad;
            if !same_person { d.pending_person = Some(person.into()) }
            if let Some(e) = d.eng.as_ref().filter(|_| d.busy()) { e.again_strict(pad, !same_person) }
            if d.st == InSt::Get { d.st = InSt::Check } // until what's here has been compared
        }
        if !d.busy() { return }
        let (paused, hidden) = (d.paused, self.mesh.hidden(from));
        self.tell(from, &json!({ "t": "answer", "id": id, "s": "yes" }));
        if paused { self.tell(from, &json!({ "t": "held", "id": id, "on": true })) }
        let d = &self.ins[k];
        let Some(e) = &d.eng else { return };
        e.set_many(many); e.source(from, true, hidden); e.hears_all(from);
        if let Some(m) = d.haves(false).filter(|_| d.st == InSt::Get) { self.tell(from, &m) }
    }

    pub fn accept(&mut self, key: &str, folder: PathBuf, straight: bool) {
        let Some(k) = self.ins.iter().position(|d| d.key == key && !d.busy() && !d.over()) else { return };
        if self.ins[k].st == InSt::Failed && self.ins[k].folder == folder && self.ins[k].straight == straight { return self.pause(key, false) }
        if self.ins[k].pid.is_none() { let t = format!("{} isn’t here any more. It can start when they come back.", self.ins[k].who); return self.note(t) }
        self.ins[k].halt();
        let on = Arc::new(OnFetch { key: key.into(), tx: self.tx.clone(), cids: Mutex::default() });
        let hidden = self.ins[k].pid.as_ref().is_some_and(|p| self.mesh.hidden(p));
        let d = &mut self.ins[k];
        d.err.clear(); d.st = InSt::Check; d.was = 0; d.told = u64::MAX; d.came.clear();
        let sink = DiskSink::new(&folder, &d.name, d.one, &d.files, straight);
        let e = Fetching::new(&self.engine, d.total, d.pad, sink.clone(), on);
        e.set_many(d.many);
        if let Some(p) = &d.pid { e.source(p, true, hidden); e.hears_all(p) }
        e.check_and_begin(None);
        (d.sink, d.eng, d.folder, d.straight) = (Some(sink), Some(e), folder, straight);
        let (pid, m) = (d.pid.clone(), json!({ "t": "answer", "id": d.id, "s": "yes" }));
        if let Some(p) = pid { self.tell(&p, &m) }
    }

    pub fn refuse(&mut self, key: &str) {
        let Some(k) = self.ins.iter().position(|d| d.key == key) else { return };
        if self.ins[k].st == InSt::Done { return self.stop(key) }
        let mut d = self.ins.remove(k);
        d.halt();
        if let Some(p) = &d.pid { self.tell(p, &json!({ "t": "answer", "id": d.id, "s": "no" })) }
    }

    /// Stops what's moving. What has already ended is taken off the list instead.
    pub fn stop(&mut self, key: &str) {
        if let Some(k) = self.outs.iter().position(|s| s.id == key) {
            if self.outs[k].live() { return self.withdraw(k) }
            for p in &mut self.outs[k].to { p.cut() }
            if let Some(h) = self.outs[k].hashes.take() { h.stop() }
            self.outs.remove(k);
        } else if let Some(k) = self.ins.iter().position(|d| d.key == key) {
            match self.ins[k].st {
                InSt::Check | InSt::Get | InSt::Failed => self.halt(k, InSt::Stopped, String::new()),
                InSt::Offer => self.refuse(key),
                _ => { self.ins[k].halt(); self.ins.remove(k); }
            }
        }
    }
    fn halt(&mut self, k: usize, st: InSt, err: String) {
        let d = &mut self.ins[k];
        d.halt();
        d.st = st; d.err = err;
        let (pid, m) = (d.pid.clone(), json!({ "t": "answer", "id": d.id, "s": "stop" }));
        if let Some(p) = pid { self.tell(&p, &m) }
    }

    pub fn pause(&mut self, key: &str, on: bool) {
        if let Some(s) = self.outs.iter().find(|s| s.id == key && !s.over) {
            let m = json!({ "t": "hold", "id": s.id, "on": on });
            let to: Vec<_> = s.to.iter().filter(|p| p.st == St::Get).filter_map(|p| p.pid.clone()).collect();
            for p in to { self.tell(&p, &m) }
            return;
        }
        let Some(d) = self.inward(key) else { return };
        let Some(e) = &d.eng else { return };
        if d.st == InSt::Failed && !on { d.st = InSt::Get; d.err.clear(); d.paused = true }
        if d.paused == on || !d.busy() { return }
        d.paused = on;
        if on { e.pause() } else { e.resume() }
        let (pid, m) = (d.pid.clone(), json!({ "t": "held", "id": d.id, "on": on }));
        if let Some(p) = pid { self.tell(&p, &m) }
    }

    /// What the engine has to say.
    pub fn fetched(&mut self, key: &str, f: Fetched) {
        let Some(k) = self.ins.iter().position(|d| d.key == key && d.eng.is_some()) else { return };
        let (id, origin) = (self.ins[k].id.clone(), self.ins[k].pid.clone());
        match f {
            Fetched::Ask(p, mut m) => { self.share(); m["t"] = "fetch".into(); m["id"] = id.into(); self.tell(&p, &m) }
            Fetched::Signal(p, s) => self.tell(&p, &about("sigD", &id, s)),
            Fetched::News => self.news(k),
            Fetched::Sums(q, list) => if let Some(p) = origin { self.tell(&p, &json!({ "t": "sum", "id": id, "q": q, "i": list })) },
            Fetched::Done => {
                self.news(k);
                let d = &mut self.ins[k];
                d.st = InSt::Done; d.paused = false; d.speed = 0.0; d.err.clear();
                let (haves, swarm) = (d.haves(true), d.swarm.clone());
                if let Some(p) = origin { self.tell(&p, &json!({ "t": "done", "id": id })) }
                if let Some(m) = haves { for p in swarm { self.tell(&p, &m) } }
                self.emit(Event::Arrived(key.into()));
            }
            Fetched::Trouble(t) => {
                let d = &mut self.ins[k];
                let what = words(&t, |k| d.files.get(k).and_then(|f| f.0.last()));
                if t.kind == Kind::Stopped { return }
                d.err = format!("{what}. {}", if t.kind == Kind::Full { "Make room and continue, or choose another place." } else { "Continue to try again, or choose another place." });
                d.st = InSt::Failed; d.speed = 0.0;
                let e = d.err.clone();
                if let Some(p) = origin { self.tell(&p, &json!({ "t": "held", "id": id, "on": true })) }
                self.emit(Event::Trouble(e));
            }
            Fetched::Others => { self.ins[k].pending_person = None; self.halt(k, InSt::Offer, "These aren’t the same files as before, so nothing was mixed up. Finished files were kept.".into()); self.emit(Event::Offered(key.into())) }
        }
    }
    /// Tells the sender how far we are, and the others which pieces we now have.
    fn news(&mut self, k: usize) {
        let d = &mut self.ins[k];
        let Some(e) = &d.eng else { return };
        let (n, i) = (e.done_bytes(), e.take_news());
        if d.told == n && i.is_empty() { return }
        d.told = n;
        let (pid, swarm, m) = (d.pid.clone(), if i.is_empty() { vec![] } else { d.swarm.clone() }, json!({ "t": "have", "id": d.id, "n": n, "i": i }));
        for p in pid.into_iter().chain(swarm) { self.tell(&p, &m) }
    }
    /// Those that are done looking at what was on disk already go on to fetch.
    pub fn settle(&mut self) {
        for k in 0..self.ins.len() {
            let d = &mut self.ins[k];
            if d.st != InSt::Check || d.eng.as_ref().is_none_or(|e| e.checking()) { continue }
            if let Some(p) = d.pending_person.take() { d.person = p }
            d.st = InSt::Get;
            self.dirty = true;
            let d = &self.ins[k];
            if let Some(m) = d.haves(false) { for p in d.pid.iter().chain(&d.swarm).cloned().collect::<Vec<_>>() { self.tell(&p, &m) } }
        }
    }

    // ---------- what other members say about files ----------
    pub fn on_load(&mut self, t: &str, from: &str, who: &str, person: &str, id: &str, m: &Json) {
        if t == "offer" { return self.offered(from, who, person, id, m) }
        if let Some(k) = self.outs.iter().position(|s| s.id == id) {
            if let Some(j) = self.outs[k].to.iter().position(|p| p.pid.as_deref() == Some(from)) { self.on_ours(t, k, j, from, m) }
        } else if let Some(k) = self.ins.iter().position(|d| d.id == id) { self.on_theirs(t, k, from, m) }
    }

    /// About something we send, from someone it's for.
    fn on_ours(&mut self, t: &str, k: usize, j: usize, from: &str, m: &Json) {
        let s = &mut self.outs[k];
        let (id, count, moved, over) = (s.id.clone(), Shelf::count(&*s.src), s.moved(), s.over);
        let p = &mut s.to[j];
        match t {
            "answer" => {
                if over || !matches!(p.st, St::Asked | St::Get | St::Stop) { return }
                match m["s"].as_str() {
                    // Someone who stopped can still change their mind while the offer stands.
                    Some("yes") => {
                        let fresh = p.st != St::Get;
                        p.st = St::Get;
                        if let Some(h) = s.hashes.clone().filter(|_| fresh) { for (at, b) in h.so_far() { self.tell(from, &json!({ "t": "hashes", "id": id, "at": at, "d": b64(&b) })) } }
                    }
                    Some(no @ ("no" | "stop")) => { p.cut(); p.st = if no == "no" { St::No } else { St::Stop }; p.have = 0; p.speed = 0.0 }
                    _ => return,
                }
                self.outs[k].to[j].paused = false;
                self.swarm(&id)
            }
            "haves" if p.st == St::Get => p.have = if m["all"] == true { moved } else { let Some(l) = m["bits"].as_str().and_then(|b| unpack(b, count)) else { return }; moved.min(l.len() as u64 * PIECE as u64) },
            "have" if p.st == St::Get => if let Some(n) = whole(&m["n"]).filter(|n| *n <= moved) { p.have = n },
            "done" if matches!(p.st, St::Asked | St::Get) => { p.cut(); p.st = St::Done; p.have = moved; p.speed = 0.0; self.swarm(&id) }
            "held" if p.st == St::Get => p.paused = m["on"] == true,
            "fetch" => self.fetch(from, m),
            "sigD" => if let (Some(sv), Some(s)) = (&p.serving, Sig::from_json(m)) { sv.got(s) },
            "sum" => {
                let (Some(q), Some(list)) = (whole(&m["q"]), pieces(&m["i"], count, 64)) else { return };
                if over || p.st != St::Get || p.summing >= 4 { return }
                p.summing += 1;
                let (tx, pid) = (self.tx.clone(), from.to_string());
                sums_of(&self.engine, s.src.clone(), list, move |sums| {
                    let sums: Vec<_> = sums.into_iter().map(|s| s.map(|s| s.to_vec())).collect();
                    let _ = tx.send(Msg::Tell(pid.clone(), json!({ "t": "sums", "id": id, "q": q, "s": sums })));
                    let _ = tx.send(Msg::Summed(id, pid));
                });
            }
            _ => {}
        }
    }
    pub fn summed(&mut self, id: &str, pid: &str) {
        if let Some(p) = self.outs.iter_mut().find(|s| s.id == id).and_then(|s| s.to.iter_mut().find(|p| p.pid.as_deref() == Some(pid))) { p.summing = p.summing.saturating_sub(1) }
    }

    /// About something we get, from its sender or from someone else getting it too.
    fn on_theirs(&mut self, t: &str, k: usize, from: &str, m: &Json) {
        let hidden = self.mesh.hidden(from);
        let d = &mut self.ins[k];
        let (sender, other) = (d.pid.as_deref() == Some(from), d.swarm.iter().any(|p| p == from));
        match t {
            "none" if sender => match d.st {
                InSt::Offer | InSt::Stopped => { d.halt(); self.ins.remove(k); }
                InSt::Check | InSt::Get | InSt::Failed => { d.halt(); d.st = InSt::Gone; d.err = format!("{} stopped sending this. Finished files were kept.", d.who) }
                _ => {}
            },
            "hashes" if sender && d.many => if let (Some(e), Some(at), Some(b)) = (&d.eng, whole(&m["at"]).and_then(|a| u32::try_from(a).ok()), m["d"].as_str().filter(|b| b.len() < 2_000_000).and_then(unb64)) { e.hashes(at, &b) },
            "haves" if other && d.many => {
                let (Some(e), Some(list)) = (&d.eng, if m["all"] == true { Some(None) } else { m["bits"].as_str().and_then(|b| unpack(b, d.count())).map(Some) }) else { return };
                if d.st == InSt::Get { e.source(from, false, hidden); match list { None => e.hears_all(from), Some(l) => e.hears(from, &l) } }
                if m.get("re").is_none_or(Value::is_null) && d.st != InSt::Check { if let Some(m) = d.haves(true) { self.tell(from, &m) } }
            }
            "have" if other && d.st == InSt::Get => if let (Some(e), Some(l)) = (&d.eng, pieces(&m["i"], d.count(), d.count() as usize)) { e.hears(from, &l) },
            "swarm" if sender && d.many => {
                let Some(l) = m["peers"].as_array().filter(|l| l.len() <= 200) else { return };
                let here: HashSet<String> = self.mesh.people().into_iter().filter_map(|p| p.id).collect();
                let mut now: Vec<String> = l.iter().filter_map(Value::as_str).filter(|p| *p != self.mesh.id && *p != from && here.contains(*p)).map(String::from).collect();
                now.sort(); now.dedup();
                let d = &mut self.ins[k];
                let old = std::mem::replace(&mut d.swarm, now.clone());
                for p in old.iter().filter(|p| !now.contains(p)) { d.drop_source(p) }
                if d.eng.is_none() || d.st == InSt::Check { return }
                let Some(m) = d.haves(false) else { return };
                for p in now.iter().filter(|p| !old.contains(p)) { self.tell(p, &m) }
            }
            "fetch" if other && d.many => self.fetch(from, m),
            "sigS" if sender || other => if let (Some(e), Some(s)) = (&d.eng, Sig::from_json(m)) { e.got(from, s) },
            "sigD" => if let (Some(sv), Some(s)) = (d.serving.get(from), Sig::from_json(m)) { sv.got(s) },
            "sums" if sender => {
                let (Some(e), Some(q), Some(l)) = (&d.eng, whole(&m["q"]).and_then(|q| u32::try_from(q).ok()), m["s"].as_array().filter(|l| l.len() <= 64)) else { return };
                let sum = |s: &Json| -> Option<Sum> { s.as_array()?.iter().map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect::<Option<Vec<u8>>>()?.try_into().ok() };
                e.sums(q, l.iter().map(sum).collect())
            }
            "hold" if sender => { let key = d.key.clone(); self.pause(&key, m["on"] == true) }
            "trouble" if sender && matches!(d.st, InSt::Check | InSt::Get | InSt::Failed) => {
                let why: String = clean(m["text"].as_str().unwrap_or("")).trim_end_matches('.').chars().take(300).collect();
                let why = if why.is_empty() { "the sender had a problem".into() } else { why };
                self.halt(k, InSt::Stopped, format!("It stopped at {}’s end: {why}. Finished files were kept.", self.ins[k].who));
            }
            _ => {}
        }
    }

    /// Someone wants pieces. Only someone it was offered to, or who the sender says is getting it too. One Serving for each.
    fn fetch(&mut self, from: &str, m: &Json) {
        let (Some(g), Some(id)) = (whole(&m["g"]), m["id"].as_str()) else { return };
        let relay = m["relay"] == true;
        let lanes = whole(&m["lanes"]).filter(|n| (1..=32).contains(n));
        if if relay { !m["cid"].is_string() } else { lanes.is_none() || self.mesh.hidden(from) } { return }
        let limiter = self.limiter(from);
        let up = |ours| Arc::new(OnServe { id: id.into(), pid: from.into(), ours, tx: self.tx.clone() });
        let sv = if let Some(s) = self.outs.iter_mut().find(|s| s.id == id && !s.over) {
            let src = s.src.clone();
            let Some(p) = s.to.iter_mut().find(|p| p.pid.as_deref() == Some(from) && p.st == St::Get) else { return };
            p.serving.get_or_insert_with(|| Serving::new(&self.engine, src, limiter, up(true))).clone()
        } else {
            let Some(d) = self.ins.iter_mut().find(|d| d.id == id && d.many && d.swarm.iter().any(|p| p == from)) else { return };
            let Some(sink) = d.sink.clone() else { return };
            d.serving.entry(from.into()).or_insert_with(|| Serving::new(&self.engine, sink, limiter, up(false))).clone()
        };
        self.share(); // before anything goes
        if let Some(n) = lanes.filter(|_| !relay) { return sv.open(g, n as u32) }
        // The channel and the request that names it can arrive in either order.
        self.wanted.push((from.into(), m.clone(), Instant::now()));
        if self.wanted.len() > 200 { self.wanted.remove(0); }
        self.match_channels();
    }
    pub fn match_channels(&mut self) {
        let mut k = 0;
        while k < self.wanted.len() {
            let (from, m, _) = &self.wanted[k];
            let Some(c) = self.channels.iter().position(|c| c.0 == *from && m["cid"] == c.1.as_str()) else { k += 1; continue };
            let (from, m, _) = self.wanted.remove(k);
            let (_, _, r, _) = self.channels.remove(c);
            let id = m["id"].as_str().unwrap_or("");
            let sv = self.outs.iter().find(|s| s.id == id).and_then(|s| s.to.iter().find(|p| p.pid.as_ref() == Some(&from))?.serving.clone()).or_else(|| self.ins.iter().find(|d| d.id == id)?.serving.get(&from).cloned());
            match sv.and_then(|s| s.open_relay(whole(&m["g"])?, r.clone())) { Some(on) => r.listen(on), None => crate::pipe::Pipe::close(&*r) }
        }
    }

    // ---------- people and time ----------
    pub fn roster_loads(&mut self, here: &HashSet<String>) {
        let mut outs = std::mem::take(&mut self.outs);
        for s in &mut outs {
            for k in 0..s.to.len() {
                let (now, who) = (self.here(&s.to[k].name), self.person(&s.to[k].name));
                let p = &mut s.to[k];
                let stranger = now.is_some() && !p.person.is_empty() && p.person != who;
                if now == p.pid && !stranger || stranger && p.other == who { continue }
                if stranger {
                    p.cut(); (p.speed, p.pid) = (0.0, None);
                    p.other = who;
                    if s.over || p.ended() { continue }
                    p.st = St::Away;
                    let t = format!("Someone new came in as {}. If it’s them, send it again.", p.name);
                    self.note(t);
                    continue
                }
                p.cut(); p.speed = 0.0;
                if s.over || matches!(p.st, St::Done | St::No) { p.pid = None } else if now.is_some() { self.offer(s, k) } else { p.pid = None; p.st = St::Away }
            }
        }
        self.outs = outs;
        for id in self.outs.iter().map(|s| s.id.clone()).collect::<Vec<_>>() { self.swarm(&id) }
        for d in &mut self.ins {
            for p in d.swarm.iter().chain(&d.pid).filter(|p| !here.contains(*p)).cloned().collect::<Vec<_>>() {
                d.drop_source(&p);
                d.swarm.retain(|x| *x != p);
                if d.pid.as_ref() == Some(&p) { d.pid = None }
            }
        }
    }

    /// Twice a second: speeds, and how far we are. Gives bytes a second up and down for each member that moved any.
    pub fn ease(&mut self, dt: f64) -> HashMap<String, (f64, f64)> {
        let mut moved: HashMap<String, (f64, f64)> = HashMap::new();
        for s in self.outs.iter_mut().filter(|s| !s.over) {
            for p in s.to.iter_mut().filter(|p| p.st == St::Get) {
                ease(&mut p.speed, &mut p.was, p.have, dt, p.paused);
                let b = p.serving.as_ref().map_or(0, |s| s.bytes());
                if let Some(pid) = &p.pid { moved.entry(pid.clone()).or_default().0 += b.saturating_sub(p.seen) as f64 / dt }
                p.seen = b;
            }
        }
        for d in &mut self.ins {
            for (p, s) in &d.serving {
                let (b, key) = (s.bytes(), format!("^{p}"));
                let was = d.came.insert(key, b).unwrap_or(0);
                if b > was { moved.entry(p.clone()).or_default().0 += (b - was) as f64 / dt }
            }
            if d.st != InSt::Get { continue }
            let Some(e) = &d.eng else { continue };
            ease(&mut d.speed, &mut d.was, e.bytes(), dt, d.paused);
            for p in d.pid.iter().chain(&d.swarm) {
                let b = e.came(p);
                let was = d.came.insert(p.clone(), b).unwrap_or(0);
                moved.entry(p.clone()).or_default().1 += b.saturating_sub(was) as f64 / dt;
            }
        }
        for k in 0..self.ins.len() { if self.ins[k].st == InSt::Get { self.news(k) } }
        moved
    }

    pub fn drop_loads(&mut self) {
        for s in &mut self.outs { for p in &mut s.to { p.cut() } if let Some(h) = s.hashes.take() { h.stop() } }
        for d in &mut self.ins { d.halt() }
        self.outs.clear(); self.ins.clear(); self.wanted.clear();
    }
}
