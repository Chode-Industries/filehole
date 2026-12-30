//! Looks like a lane, runs over the program's socket, for when two members can't or won't connect directly.
//! The far side confirms what arrived, so there's never more than a window's worth on the way.
use crate::crypto::{b64url, random, Sealer};
use crate::pipe::{LaneEvents, Pipe};
use crate::socket::Socket;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const WINDOW: u64 = 4 << 20; // unconfirmed bytes on one relay channel
const LOW: usize = 256 << 10;
const CONFIRM: u64 = 1 << 18;

/// Where a channel goes. Made by the mesh, which knows who is on the socket.
pub struct Way { pub socket: Arc<Socket>, pub to: u32, pub key: Arc<Sealer>, pub aad: String }

pub struct Relay { pub cid: [u8; 9], inner: Mutex<Inner> }

struct Inner { way: Option<Way>, on: Option<Arc<dyn LaneEvents>>, open: bool, wait: VecDeque<Vec<u8>>, waiting: usize, high: bool, sent: u64, acked: u64, got: u64, told: u64, /// numbers of the next one out and the next one in: each is good once, and only in its turn
    out: u64, next: u64, early: Vec<Vec<u8>>, held: usize }

impl Inner {
    fn put(&mut self, cid: &[u8; 9], kind: u8, body: &[u8]) {
        let Some(w) = &self.way else { return };
        let mut text = Vec::with_capacity(18 + body.len());
        text.push(kind); text.extend(cid);
        if kind != 0 { text.extend(self.out.to_be_bytes()); self.out += 1 }
        text.extend(body);
        let mut out = w.to.to_be_bytes().to_vec();
        out.extend(w.key.seal(&text, &w.aad));
        w.socket.binary(out);
    }
    fn flush(&mut self, cid: &[u8; 9]) {
        while self.way.is_some() && self.sent - self.acked < WINDOW {
            let Some(f) = self.wait.pop_front() else { break };
            self.waiting -= f.len(); self.sent += f.len() as u64;
            self.put(cid, 1, &f);
        }
    }
    fn tell(&mut self, cid: &[u8; 9]) {
        if self.told != self.got { self.told = self.got; self.put(cid, 2, &(self.got as f64).to_be_bytes()) }
    }
}

impl Relay {
    /// One we open. It has no way to go until the mesh gives it one; until then what's sent just waits.
    pub fn new(on: Arc<dyn LaneEvents>) -> Arc<Relay> { Relay::make(random(), None, Some(on)) }
    /// One the far side opened. What it says is kept until `listen`.
    pub fn from(cid: [u8; 9], way: Way) -> Arc<Relay> { Relay::make(cid, Some(way), None) }
    fn make(cid: [u8; 9], way: Option<Way>, on: Option<Arc<dyn LaneEvents>>) -> Arc<Relay> {
        Arc::new(Relay { cid, inner: Mutex::new(Inner { way, on, open: true, wait: VecDeque::new(), waiting: 0, high: false, sent: 0, acked: 0, got: 0, told: 0, out: 0, next: 0, early: vec![], held: 0 }) })
    }
    pub fn name(&self) -> String { b64url(&self.cid) }

    pub fn start(&self, way: Way) {
        let Ok(mut s) = self.inner.lock() else { return };
        if !s.open { return }
        s.way = Some(way);
        s.put(&self.cid, 0, &[]);
        s.flush(&self.cid);
    }

    pub fn listen(&self, on: Arc<dyn LaneEvents>) {
        let Ok(mut s) = self.inner.lock() else { return };
        s.on = Some(on.clone());
        let early = std::mem::take(&mut s.early);
        s.got += early.iter().map(|f| f.len() as u64).sum::<u64>();
        s.held = 0;
        s.tell(&self.cid);
        let open = s.open;
        drop(s);
        for f in early { on.data(0, f) }
        if !open { on.closed(0) }
    }

    /// Something from the far side, already opened and checked.
    pub fn hear(&self, kind: u8, body: &[u8]) {
        let Some((n, body)) = body.split_first_chunk::<8>() else { return };
        let n = u64::from_be_bytes(*n);
        let Ok(mut s) = self.inner.lock() else { return };
        if !s.open || n < s.next { return } // said before: someone is repeating it
        if n > s.next || kind == 3 { drop(s); return self.end() } // over, or something is missing
        s.next += 1;
        if kind == 2 {
            let Some(n) = body.first_chunk::<8>().map(|b| f64::from_be_bytes(*b)).filter(|n| *n >= 0.0) else { return };
            s.acked = s.acked.max((n as u64).min(s.sent));
            s.flush(&self.cid);
            let low = s.high && s.waiting <= LOW;
            if low { s.high = false }
            let on = s.on.clone().filter(|_| low);
            drop(s);
            if let Some(on) = on { on.drained(0) }
        } else if kind == 1 {
            let Some(on) = s.on.clone() else {
                s.held += body.len();
                if s.held as u64 > 2 * WINDOW { drop(s); return self.close() }
                return s.early.push(body.to_vec());
            };
            s.got += body.len() as u64;
            if s.got - s.told >= CONFIRM { s.tell(&self.cid) }
            drop(s);
            on.data(0, body.to_vec());
        }
    }

    /// Confirms the last bit too. Called every so often.
    pub fn tick(&self) { if let Ok(mut s) = self.inner.lock() { if s.open { s.tell(&self.cid) } } }

    /// It's over, and the far side knows or can't be told.
    pub fn end(&self) {
        let Ok(mut s) = self.inner.lock() else { return };
        if !s.open { return }
        s.open = false;
        let on = s.on.take();
        (s.way, s.waiting) = (None, 0);
        s.wait.clear();
        drop(s);
        if let Some(on) = on { on.closed(0) }
    }
}

impl Pipe for Relay {
    fn send(&self, frame: &[u8]) -> bool {
        let Ok(mut s) = self.inner.lock() else { return false };
        if !s.open { return false }
        s.wait.push_back(frame.to_vec()); s.waiting += frame.len();
        s.flush(&self.cid);
        if s.waiting > LOW { s.high = true }
        true
    }
    fn queued(&self) -> usize { self.inner.lock().map_or(0, |s| s.waiting) }
    fn open(&self) -> bool { self.inner.lock().is_ok_and(|s| s.open) }
    fn close(&self) {
        if let Ok(mut s) = self.inner.lock() { if s.open { s.put(&self.cid, 3, &[]) } }
        self.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe::{Json, LaneId, PipeRef};
    #[derive(Default)]
    struct Heard { got: Mutex<Vec<Vec<u8>>>, over: Mutex<bool> }
    impl LaneEvents for Heard {
        fn signal(&self, _: LaneId, _: Json) {}
        fn open(&self, _: LaneId, _: PipeRef) {}
        fn data(&self, _: LaneId, f: Vec<u8>) { self.got.lock().unwrap().push(f) }
        fn drained(&self, _: LaneId) {}
        fn closed(&self, _: LaneId) { *self.over.lock().unwrap() = true }
    }
    fn said(n: u64, b: &[u8]) -> Vec<u8> { [&n.to_be_bytes()[..], b].concat() }

    #[test]
    fn each_message_counts_once_and_in_turn() {
        let h = Arc::new(Heard::default());
        let r = Relay::new(h.clone());
        r.hear(1, &said(0, b"one"));
        r.hear(1, &said(0, b"one")); // repeated by someone in between
        r.hear(1, &said(1, b"two"));
        r.hear(3, &said(0, b"")); // an old goodbye
        r.hear(1, b"short");
        assert!(*h.got.lock().unwrap() == [b"one".to_vec(), b"two".to_vec()] && r.open());
        r.hear(1, &said(3, b"four")); // three went missing: better to start again than to go on with a hole in it
        assert!(!r.open() && *h.over.lock().unwrap() && h.got.lock().unwrap().len() == 2);
    }
}
