//! Direct connections between two programs: one QUIC connection each, found through both sides' routers.
//!
//! How it goes: each side opens a few UDP sockets, asks a STUN server how the outside sees them, and sends those addresses
//! through the room, which seals them. Both then try every address of the other with small signed questions, which also opens
//! the way through their routers. The side that made the offer picks the way that answered quickest and starts QUIC on it.
//!
//! Who is who: each program makes a new certificate for each room. Its fingerprint goes through the room with the offer, and
//! nothing else is accepted, on either side. The keys come from X25519 and ML-KEM-768 together, or there is no connection.
use zeroize::Zeroize;
use crate::pipe::{Json, LaneEvents, LaneId, LaneMaker, Pipe, PipeRef};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use bytes::{Bytes, BytesMut};
use hmac::{Hmac, KeyInit, Mac};
use mio::{net::UdpSocket, Events, Interest, Poll, Token, Waker};
use quinn_proto as quic;
use quinn_udp::{RecvMeta, UdpSockRef, UdpSocketState, BATCH_SIZE};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{client::danger as client, server::danger as server, CertificateError, DigitallySignedStruct, DistinguishedName, SignatureScheme};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const LOW: usize = 256 << 10; // `drained` is called when the queue falls to this
const MAX_MESSAGE: usize = 256 << 10;
const TO_OPEN: Duration = Duration::from_secs(20);
const CHECK: Duration = Duration::from_millis(1500); // how often a quiet connection is tried, so silence means something
const SILENCE: u32 = 6000; // ms with nothing at all: the far end is gone
const FLIGHT: u32 = 32 << 20; // sent and not confirmed yet, at most
const STREAMS: u32 = 256; // messages under way at once, at most
const SOCKET_BUFFER: usize = 4 << 20;
const MOST_ADDRESSES: usize = 6;
const MOST_FAR: usize = 24; // addresses of the other side that are tried
/// Who tells us what our address looks like from outside. They see that some address asked, and nothing about the room. The first is run by
/// Nextcloud, for calls in its free software; the others are only asked if it doesn't answer.
pub(crate) const STUN: [&str; 4] = ["stun.nextcloud.com:443", "stun.sipgate.net:3478", "stun.cloudflare.com:3478", "stun.l.google.com:19302"];
const STUN_TRIES: u32 = 6;
const FAR: Duration = Duration::from_secs(3600);
const TURN: usize = 64; // sends in a row before others get a turn
const PROBE: usize = 26;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Pieces of files: order doesn't matter, so each message is a stream of its own and a lost packet holds up only that one.
    Files,
    /// Messages between two members: in order, on one stream.
    Mesh,
}

/// Every direct connection of one room. Nothing is started, and nothing touches the network, before the first.
/// Dropping it closes them all, and so does `shut`.
#[derive(Default)]
pub struct Lanes { on: Mutex<Option<Arc<On>>>, near: Mutex<Option<String>>, barred: AtomicBool, next: AtomicU64 }

struct On { shards: Vec<Arc<Shard>>, threads: Mutex<Vec<JoinHandle<()>>> }
struct Shard { tx: Mutex<Sender<Cmd>>, waker: Waker }

impl Shard {
    fn tell(&self, c: Cmd) {
        if let Ok(tx) = self.tx.lock() { let _ = tx.send(c); }
        let _ = self.waker.wake();
    }
}

enum Cmd { New { id: LaneId, kind: Kind, offer: bool, cb: Arc<dyn LaneEvents> }, Signal(LaneId, Json), Close(LaneId), Kick(LaneId), Stun(Vec<SocketAddr>), Stop }

impl On {
    fn start(near: Option<String>) -> Option<On> {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
        let me = Arc::new(Me::new(0)?);
        let mut on = On { shards: vec![], threads: Mutex::default() };
        for _ in 0..n {
            let poll = Poll::new().ok()?;
            let waker = Waker::new(poll.registry(), Token(0)).ok()?;
            let (tx, rx) = channel();
            let shard = Arc::new(Shard { tx: Mutex::new(tx), waker });
            let net = Net { poll, rx, shard: Arc::downgrade(&shard), lanes: HashMap::new(), tokens: HashMap::new(), next_token: 1, stun: vec![], near: near.clone(), asked: None, me: me.clone() };
            on.shards.push(shard);
            let t = std::thread::Builder::new().name("lanes".into()).spawn(move || net.run()).ok()?;
            if let Ok(mut l) = on.threads.lock() { l.push(t) }
        }
        Some(on)
    }
    fn shard(&self, id: LaneId) -> &Arc<Shard> { &self.shards[id as usize % self.shards.len()] }
}

impl Drop for On {
    /// Waits the moment it takes to say goodbye on every one.
    fn drop(&mut self) {
        for s in &self.shards { s.tell(Cmd::Stop) }
        let Ok(mut l) = self.threads.lock() else { return };
        for t in l.drain(..) { if t.thread().id() != std::thread::current().id() { let _ = t.join(); } }
    }
}

impl Lanes {
    pub fn new() -> Lanes { Lanes::default() }

    /// Someone nearer to ask how we look from outside, before the usual ones.
    pub fn near(&self, host: &str, port: u16) { if let Ok(mut n) = self.near.lock() { *n = Some(format!("{host}:{port}")) } }

    /// Lane 0 is one that will never open.
    pub fn open(&self, kind: Kind, offer: bool, cb: Arc<dyn LaneEvents>) -> LaneId {
        let on = {
            let Ok(mut l) = self.on.lock() else { return 0 };
            if self.barred.load(SeqCst) { return 0 }
            if l.is_none() { *l = On::start(self.near.lock().ok().and_then(|n| n.clone())).map(Arc::new) }
            let Some(on) = l.clone() else { return 0 };
            on
        };
        let id = self.next.fetch_add(1, Relaxed) + 1;
        on.shard(id).tell(Cmd::New { id, kind, offer, cb });
        id
    }

    /// For someone who hides: no connection, no socket, no STUN, whoever asks for one.
    pub fn bar(&self, yes: bool) { self.barred.store(yes, SeqCst); if yes { self.end() } }
    /// Closes everything, for good.
    pub fn shut(&self) { self.bar(true) }
    fn end(&self) { let on = self.on.lock().ok().and_then(|mut l| l.take()); drop(on) }
    fn tell(&self, id: LaneId, c: Cmd) { let on = self.on.lock().ok().and_then(|l| l.clone()); if let Some(on) = on.filter(|_| id != 0) { on.shard(id).tell(c) } }
}

impl LaneMaker for Lanes {
    fn offer(&self, _n: u32, cb: Arc<dyn LaneEvents>) -> LaneId { self.open(Kind::Files, true, cb) }
    fn accept(&self, cb: Arc<dyn LaneEvents>) -> LaneId { self.open(Kind::Files, false, cb) }
    fn signal(&self, id: LaneId, s: Json) { self.tell(id, Cmd::Signal(id, s)) }
    fn close(&self, id: LaneId) { self.tell(id, Cmd::Close(id)) }
}

/// The sending end of a lane, for any thread.
struct LanePipe { id: LaneId, shard: Arc<Shard>, q: Mutex<VecDeque<Vec<u8>>>, queued: AtomicUsize, open: AtomicBool, kicked: AtomicBool, high: AtomicBool }

impl Pipe for LanePipe {
    fn send(&self, frame: &[u8]) -> bool {
        if frame.len() > MAX_MESSAGE { return false }
        let Ok(mut q) = self.q.lock() else { return false };
        if !self.open.load(SeqCst) { return false } // looked at under the lock, so nothing is left behind by shut()
        q.push_back(frame.to_vec());
        if self.queued.fetch_add(frame.len(), SeqCst) + frame.len() > LOW { self.high.store(true, SeqCst) }
        drop(q);
        if !self.kicked.swap(true, SeqCst) { self.shard.tell(Cmd::Kick(self.id)) }
        true
    }
    fn queued(&self) -> usize { self.queued.load(SeqCst) }
    fn open(&self) -> bool { self.open.load(SeqCst) }
    fn close(&self) { if self.open.swap(false, SeqCst) { self.shard.tell(Cmd::Close(self.id)) } }
}

impl LanePipe {
    fn shut(&self) {
        if let Ok(mut q) = self.q.lock() { self.open.store(false, SeqCst); q.clear(); self.queued.store(0, SeqCst) }
    }
}

// ---------- who we are, and who we let in ----------

/// This program's certificate for one room, and how it wants its connections.
pub(crate) struct Me { crypto: Arc<rustls::crypto::CryptoProvider>, cert: CertificateDer<'static>, key: Vec<u8>, pub(crate) print: [u8; 32], transport: Arc<quic::TransportConfig>, pub(crate) endpoint: Arc<quic::EndpointConfig> }

impl Drop for Me { fn drop(&mut self) { self.key.zeroize(); } }

/// Only TLS 1.3, and only with keys from X25519 and ML-KEM-768 together.
fn crypto() -> rustls::crypto::CryptoProvider {
    let mut c = rustls::crypto::aws_lc_rs::default_provider();
    c.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    c.cipher_suites.retain(|s| s.tls13().is_some());
    c
}

impl Me {
    /// `both`: how many streams that go both ways the far end may have. Only the door has any.
    pub(crate) fn new(both: u32) -> Option<Me> {
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).ok()?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).ok()?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        let cert = params.self_signed(&pair).ok()?.der().clone();
        let print = Sha256::digest(&cert).into();
        let mut t = quic::TransportConfig::default();
        t.max_idle_timeout(Some(quic::VarInt::from_u32(SILENCE).into())).keep_alive_interval(Some(CHECK))
            .max_concurrent_bidi_streams(both.into()).max_concurrent_uni_streams(STREAMS.into())
            .congestion_controller_factory(Arc::new(crate::steady::Steady)).datagram_receive_buffer_size(None).allow_spin(false).send_fairness(false)
            .stream_receive_window(if both > 0 { 8 << 20 } else { MAX_MESSAGE as u32 * 4 }.into()).receive_window(FLIGHT.into()).send_window(FLIGHT as u64);
        let mut e = quic::EndpointConfig::default();
        e.grease_quic_bit(false); // that bit tells QUIC from our own questions
        Some(Me { crypto: Arc::new(crypto()), cert, key: pair.serialize_der(), print, transport: Arc::new(t), endpoint: Arc::new(e) })
    }

    pub(crate) fn client(&self, far: [u8; 32]) -> Option<quic::ClientConfig> {
        let mut c = rustls::ClientConfig::builder_with_provider(self.crypto.clone()).with_protocol_versions(&[&rustls::version::TLS13]).ok()?
            .dangerous().with_custom_certificate_verifier(Arc::new(Only { print: far, crypto: self.crypto.clone() }))
            .with_client_auth_cert(vec![self.cert.clone()], PrivatePkcs8KeyDer::from(self.key.clone()).into()).ok()?;
        c.enable_sni = false;
        c.resumption = rustls::client::Resumption::disabled();
        let mut c = quic::ClientConfig::new(Arc::new(quic::crypto::rustls::QuicClientConfig::try_from(c).ok()?));
        c.transport_config(self.transport.clone());
        Some(c)
    }

    fn server(&self, far: [u8; 32]) -> Option<quic::ServerConfig> { self.serve(Some(far)) }
    /// For a door: whoever comes. They prove themselves to the relay behind it.
    pub(crate) fn anyone(&self) -> Option<quic::ServerConfig> { self.serve(None) }
    fn serve(&self, far: Option<[u8; 32]>) -> Option<quic::ServerConfig> {
        let c = rustls::ServerConfig::builder_with_provider(self.crypto.clone()).with_protocol_versions(&[&rustls::version::TLS13]).ok()?;
        let mut c = match far { Some(print) => c.with_client_cert_verifier(Arc::new(Only { print, crypto: self.crypto.clone() })), None => c.with_no_client_auth() }
            .with_single_cert(vec![self.cert.clone()], PrivatePkcs8KeyDer::from(self.key.clone()).into()).ok()?;
        c.send_tls13_tickets = 0;
        c.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        let mut c = quic::ServerConfig::with_crypto(Arc::new(quic::crypto::rustls::QuicServerConfig::try_from(c).ok()?));
        c.transport_config(self.transport.clone());
        Some(c)
    }
}

/// Accepts one certificate, the one whose fingerprint came through the room, and checks that the far end holds its key.
#[derive(Debug)]
struct Only { print: [u8; 32], crypto: Arc<rustls::crypto::CryptoProvider> }

impl Only {
    fn cert(&self, cert: &CertificateDer<'_>, more: &[CertificateDer<'_>]) -> Result<(), rustls::Error> {
        let print: [u8; 32] = Sha256::digest(cert).into();
        if print == self.print && more.is_empty() { Ok(()) } else { Err(CertificateError::ApplicationVerificationFailure.into()) }
    }
    fn signed(&self, m: &[u8], cert: &CertificateDer<'_>, s: &DigitallySignedStruct) -> Result<client::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, cert, s, &self.crypto.signature_verification_algorithms)
    }
}
const OLD: rustls::Error = rustls::Error::PeerIncompatible(rustls::PeerIncompatible::Tls13RequiredForQuic);

impl client::ServerCertVerifier for Only {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, more: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<client::ServerCertVerified, rustls::Error> {
        self.cert(cert, more).map(|_| client::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<client::HandshakeSignatureValid, rustls::Error> { Err(OLD) }
    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer<'_>, s: &DigitallySignedStruct) -> Result<client::HandshakeSignatureValid, rustls::Error> { self.signed(m, cert, s) }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { vec![SignatureScheme::ED25519] }
}
impl server::ClientCertVerifier for Only {
    fn root_hint_subjects(&self) -> &[DistinguishedName] { &[] }
    fn verify_client_cert(&self, cert: &CertificateDer<'_>, more: &[CertificateDer<'_>], _: UnixTime) -> Result<server::ClientCertVerified, rustls::Error> {
        self.cert(cert, more).map(|_| server::ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<client::HandshakeSignatureValid, rustls::Error> { Err(OLD) }
    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer<'_>, s: &DigitallySignedStruct) -> Result<client::HandshakeSignatureValid, rustls::Error> { self.signed(m, cert, s) }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { vec![SignatureScheme::ED25519] }
}

// ---------- one connection ----------

/// One of a lane's sockets.
pub(crate) struct Sock {
    pub(crate) udp: UdpSocket,
    pub(crate) how: UdpSocketState,
    pub(crate) token: Token,
    pub(crate) here: SocketAddr,
    pub(crate) full: bool, // the system wouldn't take more; wait until it says so
    pub(crate) ask: [u8; 12], // our STUN question
    pub(crate) tries: u32,
    pub(crate) next: Option<Instant>,
    pub(crate) seen: Option<SocketAddr>, // how the outside sees this socket
    pub(crate) again: bool, // ask although we know, in case it changed
}

/// What the other side told us about itself.
struct Other { print: [u8; 32], key: [u8; 32] }

/// Looking for a way there. Every question and answer is signed with a key only the two of them have.
#[derive(Default)]
struct Search { far: Vec<SocketAddr>, asked: HashMap<[u8; 8], (usize, SocketAddr, Instant)>, good: Vec<(Duration, usize, SocketAddr)>, round: u32, next: Option<Instant>, pick: Option<Instant>, known: HashSet<(usize, SocketAddr)> }

struct Live { h: quic::ConnectionHandle, c: quic::Connection, sock: usize }

struct Lane {
    kind: Kind,
    offer: bool,
    cb: Arc<dyn LaneEvents>,
    socks: Vec<Sock>,
    word: [u8; 32], // our half of the key for the questions
    told: bool,
    other: Option<Other>,
    way: Search,
    end: quic::Endpoint,
    live: Option<Live>,
    pipe: Option<Arc<LanePipe>>,
    // Under way in each direction.
    out: Option<(quic::StreamId, Bytes, usize)>, // where to, what's left of it, and how long it was
    line: Option<quic::StreamId>, // the one stream of a Mesh lane
    taking: HashMap<quic::StreamId, Vec<u8>>,
    unsent: Option<(quic::Transmit, Vec<u8>)>,
    due: Option<Instant>,
    until: Option<Instant>, // give up then
    dead: bool,
}

struct Net {
    poll: Poll,
    rx: Receiver<Cmd>,
    shard: Weak<Shard>,
    lanes: HashMap<LaneId, Lane>,
    tokens: HashMap<Token, (LaneId, usize)>,
    next_token: usize,
    stun: Vec<SocketAddr>,
    near: Option<String>,
    asked: Option<Instant>, // when we last looked up the STUN servers
    me: Arc<Me>,
}

/// Room for one read from a socket: several packets, each maybe many joined together.
struct Room { bufs: Vec<Vec<u8>>, out: Vec<u8> }

impl Net {
    fn run(mut self) {
        let mut events = Events::with_capacity(256);
        let mut ready: HashSet<Token> = HashSet::new(); // sockets that may have more to read
        let mut dirty: HashSet<LaneId> = HashSet::new();
        let mut again: HashSet<LaneId> = HashSet::new();
        let mut room = Room { bufs: vec![vec![0; 65536]; BATCH_SIZE], out: Vec::with_capacity(1 << 17) };
        loop {
            let now = Instant::now();
            let due = self.lanes.values().filter_map(Lane::next).min();
            let wait = if ready.is_empty() && again.is_empty() { due.map(|d| d.saturating_duration_since(now)) } else { Some(Duration::ZERO) };
            // Rounded up, or the last millisecond would be spent spinning.
            let wait = wait.map(|w| if w.is_zero() { w } else { w + Duration::from_micros(500) });
            if let Err(e) = self.poll.poll(&mut events, wait) { if e.kind() != ErrorKind::Interrupted { return } }
            dirty.extend(again.drain());
            for e in &events {
                if e.token() == Token(0) { continue }
                if e.is_readable() { ready.insert(e.token()); }
                if e.is_writable() { if let Some((id, k)) = self.tokens.get(&e.token()) { if let Some(l) = self.lanes.get_mut(id) { l.socks[*k].full = false; dirty.insert(*id); } } }
            }
            while let Ok(c) = self.rx.try_recv() {
                match c {
                    Cmd::New { id, kind, offer, cb } => { self.add(id, kind, offer, cb); dirty.insert(id); }
                    Cmd::Signal(id, s) => { if let Some(l) = self.lanes.get_mut(&id) { l.signal(id, s, &self.me); dirty.insert(id); } }
                    Cmd::Close(id) => self.remove(id, false),
                    Cmd::Kick(id) => { dirty.insert(id); }
                    Cmd::Stun(list) => {
                        self.stun = list;
                        for s in self.lanes.values_mut().flat_map(|l| &mut l.socks) { if s.seen.is_none() { s.next = Some(now) } }
                    }
                    Cmd::Stop => { for id in self.lanes.keys().copied().collect::<Vec<_>>() { self.remove(id, false) } return }
                }
            }
            ready.retain(|t| {
                let Some((id, k)) = self.tokens.get(t) else { return false };
                let Some(l) = self.lanes.get_mut(id) else { return false };
                dirty.insert(*id);
                l.read(*id, *k, &mut room)
            });
            let now = Instant::now();
            for (id, l) in &mut self.lanes {
                if l.due.is_some_and(|t| t <= now) { l.due = None; if let Some(v) = &mut l.live { v.c.handle_timeout(now) } dirty.insert(*id); }
                if l.until.is_some_and(|t| t <= now) { l.dead = true; dirty.insert(*id); }
                for s in &mut l.socks { if s.next.is_some_and(|t| t <= now) { s.ask_stun(&self.stun, now) } }
                if l.way.next.is_some_and(|t| t <= now) { l.look(now) }
                if l.way.pick.is_some_and(|t| t <= now) { l.connect(now, &self.me); dirty.insert(*id); }
            }
            for id in dirty.drain() {
                let Some(l) = self.lanes.get_mut(&id) else { continue };
                if l.work(id, &self.shard, &mut room.out) { again.insert(id); }
                if l.dead { self.remove(id, true) }
            }
        }
    }

    fn add(&mut self, id: LaneId, kind: Kind, offer: bool, cb: Arc<dyn LaneEvents>) {
        let now = Instant::now();
        let mut word = [0; 32];
        let sure = getrandom::fill(&mut word).is_ok();
        let mut l = Lane { kind, offer, cb, socks: vec![], word, told: false, other: None, way: Search::default(), end: quic::Endpoint::new(self.me.endpoint.clone(), None, false, None), live: None, pipe: None, out: None, line: None, taking: HashMap::new(), unsent: None, due: None, until: Some(now + TO_OPEN), dead: !sure };
        let mut whole = true;
        for ip in addresses() {
            let Some((mut udp, here)) = bind(ip) else { continue };
            let Ok(how) = UdpSocketState::new(UdpSockRef::from(&udp)) else { continue };
            let token = Token(self.next_token);
            if self.poll.registry().register(&mut udp, token, Interest::READABLE | Interest::WRITABLE).is_err() { continue }
            whole &= !how.may_fragment();
            self.next_token += 1;
            self.tokens.insert(token, (id, l.socks.len()));
            let mut ask = [0; 12];
            let _ = getrandom::fill(&mut ask);
            l.socks.push(Sock { udp, how, token, here, full: false, ask, tries: 0, next: (!self.stun.is_empty()).then_some(now), seen: None, again: false });
        }
        l.end = quic::Endpoint::new(self.me.endpoint.clone(), None, whole, None);
        if l.socks.is_empty() { l.dead = true }
        if offer && !l.dead { l.tell(id, "offer", &self.me) }
        self.lanes.insert(id, l);
        self.look_up(now);
    }

    /// Asking for the STUN servers' addresses can take a while, so not on this thread.
    fn look_up(&mut self, now: Instant) {
        let again = if self.stun.is_empty() { Duration::from_secs(10) } else { FAR };
        if self.asked.is_some_and(|t| now - t < again) { return }
        self.asked = Some(now);
        let (shard, near) = (self.shard.clone(), self.near.clone());
        let _ = std::thread::Builder::new().name("names".into()).spawn(move || {
            let list: Vec<_> = near.iter().map(String::as_str).chain(STUN).flat_map(crate::outside::find_at).collect();
            if let (false, Some(s)) = (list.is_empty(), shard.upgrade()) { s.tell(Cmd::Stun(list)) }
        });
    }

    fn remove(&mut self, id: LaneId, tell: bool) {
        let Some(mut l) = self.lanes.remove(&id) else { return };
        if let Some(p) = &l.pipe { p.shut() }
        // Say goodbye, so the far end knows at once.
        if let Some(mut v) = l.live.take() {
            let now = Instant::now();
            v.c.close(now, 0u32.into(), Bytes::new());
            let mut out = Vec::new();
            for _ in 0..4 { let Some(t) = v.c.poll_transmit(now, 1, &mut out) else { break }; l.socks[v.sock].send(&t, &out); out.clear() }
        }
        for s in &mut l.socks { self.tokens.remove(&s.token); let _ = self.poll.registry().deregister(&mut s.udp); }
        l.word.zeroize();
        if tell { l.cb.closed(id) }
    }
}

impl Lane {
    /// When something has to be looked at again.
    fn next(&self) -> Option<Instant> {
        self.socks.iter().filter_map(|s| s.next).chain(self.until).chain(self.due).chain(self.way.next).chain(self.way.pick).min()
    }

    fn tell(&mut self, id: LaneId, what: &str, me: &Me) {
        self.told = true;
        self.cb.signal(id, json!({ "s": { "type": what, "print": B64.encode(me.print), "word": B64.encode(self.word) } }));
        for a in self.socks.iter().flat_map(|s| std::iter::once(s.here).chain(s.seen)).collect::<Vec<_>>() { self.cb.signal(id, json!({ "c": a.to_string() })) }
    }

    /// Something from the far end. Whatever doesn't make sense is ignored.
    fn signal(&mut self, id: LaneId, s: Json, me: &Me) {
        if let Some(c) = s.get("c") {
            if let Some(a) = c.as_str().and_then(|c| c.parse().ok()) { self.far(a) }
            return;
        }
        let Some(s) = s.get("s") else { return };
        let bytes = |k: &str| s[k].as_str().filter(|b| b.len() == 43).and_then(|b| B64.decode(b).ok()).and_then(|b| <[u8; 32]>::try_from(b).ok());
        let (Some(print), Some(word)) = (bytes("print"), bytes("word")) else { return };
        if self.other.is_some() || s["type"] != if self.offer { "answer" } else { "offer" } { return }
        let mut h = Sha256::new();
        h.update(b"File Hole way 1");
        for w in if self.offer { [&self.word, &word] } else { [&word, &self.word] } { h.update(w) }
        self.other = Some(Other { print, key: h.finalize().into() });
        if !self.offer {
            let Some(c) = me.server(print) else { self.dead = true; return };
            self.end.set_server_config(Some(Arc::new(c)));
            self.tell(id, "answer", me);
        }
        self.way.next = Some(Instant::now());
    }

    /// Another address where the far end may be.
    fn far(&mut self, a: SocketAddr) {
        let ip = a.ip();
        let bad = ip.is_unspecified() || ip.is_multicast() || a.port() < 1024 || matches!(ip, IpAddr::V4(v) if v.is_broadcast()) || (ip.is_loopback() && !self.socks.iter().any(|s| s.here.ip().is_loopback()));
        if bad || self.way.far.len() >= MOST_FAR || self.way.far.contains(&a) || self.live.is_some() { return }
        self.way.far.push(a);
        self.way.round = self.way.round.min(8);
        if self.other.is_some() { self.way.next = Some(Instant::now()) }
    }

    /// Asks at every address of the far end, from each of our sockets.
    fn look(&mut self, now: Instant) {
        let Some(o) = &self.other else { self.way.next = None; return };
        if self.live.is_some() { self.way.next = None; return }
        self.way.asked.retain(|_, a| now - a.2 < Duration::from_secs(3));
        for (k, s) in self.socks.iter().enumerate() {
            for &a in self.way.far.iter().filter(|a| a.is_ipv4() == s.here.is_ipv4()) {
                let mut n = [0; 8];
                if getrandom::fill(&mut n).is_err() { return }
                s.say(a, &probe(&o.key, self.offer, false, &n));
                self.way.asked.insert(n, (k, a, now));
            }
        }
        self.way.round += 1;
        self.way.next = Some(now + Duration::from_millis(match self.way.round { 0..=8 => 100, 9..=20 => 250, _ => 1000 }));
    }

    /// A question or an answer from the far end, or something pretending to be one.
    fn probed(&mut self, k: usize, from: SocketAddr, d: &[u8]) {
        let Some(o) = &self.other else { return };
        let Some((answer, n)) = read_probe(&o.key, !self.offer, d) else { return };
        let now = Instant::now();
        if !answer {
            self.socks[k].say(from, &probe(&o.key, self.offer, true, &n));
            if self.way.known.len() < 256 { self.way.known.insert((k, from)); }
            return self.far(from); // it may be somewhere it doesn't know about itself
        }
        let Some((k2, to, at)) = self.way.asked.remove(&n) else { return };
        if k2 != k || to != from || !self.offer || self.live.is_some() { return }
        if !self.way.good.iter().any(|g| (g.1, g.2) == (k, to)) { self.way.good.push((now - at, k, to)) }
        // The first may not be the best: wait about as long again for others, but not long.
        if self.way.pick.is_none() { self.way.pick = Some(now + (now - at).min(Duration::from_millis(60))) }
    }

    fn connect(&mut self, now: Instant, me: &Me) {
        self.way.pick = None;
        let (Some(o), Some(&(_, sock, to)), None) = (&self.other, self.way.good.iter().min_by_key(|g| g.0), &self.live) else { return };
        let Some((h, c)) = me.client(o.print).and_then(|c| self.end.connect(now, c, to, "hole").ok()) else { self.dead = true; return };
        self.live = Some(Live { h, c, sock });
    }

    /// Takes a share of what's waiting on a socket. True if there may be more.
    fn read(&mut self, id: LaneId, k: usize, room: &mut Room) -> bool {
        let mut meta = [RecvMeta::default(); BATCH_SIZE];
        for _ in 0..16 {
            let got = {
                let s = &self.socks[k];
                let mut bufs: Vec<IoSliceMut> = room.bufs.iter_mut().map(|b| IoSliceMut::new(b)).collect();
                s.udp.try_io(|| s.how.recv(UdpSockRef::from(&s.udp), &mut bufs, &mut meta))
            };
            let n = match got {
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return false,
                // Windows reports a far port that's closed this way. It says nothing about the next packet.
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused | ErrorKind::Interrupted) => continue,
                Err(_) => return false,
            };
            let now = Instant::now();
            for (m, b) in meta.iter().zip(&room.bufs).take(n) {
                for d in b[..m.len].chunks(m.stride.max(1)) { self.packet(id, k, now, m, d) }
                if self.dead { return false }
            }
        }
        true
    }

    fn packet(&mut self, id: LaneId, k: usize, now: Instant, m: &RecvMeta, d: &[u8]) {
        let Some(&first) = d.first() else { return };
        if first & 0x40 == 0 && first & 0x80 == 0 {
            if first == 0x10 { return self.probed(k, m.addr, d) }
            let here = self.socks[k].here;
            if let Some(out) = self.socks[k].stun_answer(d) { if out != here && out.is_ipv4() == here.is_ipv4() && self.told { self.cb.signal(id, json!({ "c": out.to_string() })) } }
            return;
        }
        // Nobody gets as far as a handshake without having shown they have the key. The way there may change later on.
        if self.live.is_none() && !self.way.known.contains(&(k, m.addr)) { return }
        let ecn = m.ecn.and_then(|e| quic::EcnCodepoint::from_bits(e as u8));
        let mut out = Vec::new();
        match self.end.handle(now, m.addr, None, ecn, BytesMut::from(d), &mut out) {
            Some(quic::DatagramEvent::ConnectionEvent(h, e)) => if let Some(v) = self.live.as_mut().filter(|v| v.h == h) { v.sock = k; v.c.handle_event(e) },
            Some(quic::DatagramEvent::NewConnection(i)) => {
                if self.offer || self.live.is_some() { return self.end.ignore(i) }
                match self.end.accept(i, now, &mut out, None) {
                    Ok((h, c)) => { self.live = Some(Live { h, c, sock: k }); self.way.next = None }
                    Err(e) => if let Some(t) = e.response { self.socks[k].send(&t, &out); },
                }
            }
            Some(quic::DatagramEvent::Response(t)) => { self.socks[k].send(&t, &out); }
            None => {}
        }
    }

    /// Moves everything along. True if it stopped only to give others a turn.
    fn work(&mut self, id: LaneId, shard: &Weak<Shard>, buf: &mut Vec<u8>) -> bool {
        let now = Instant::now();
        let mut turns = 0;
        loop {
            self.events(id, shard);
            let took = self.fill(id);
            if self.dead { return false }
            let Some(v) = &mut self.live else { return false };
            while let Some(e) = v.c.poll_endpoint_events() { if let Some(e) = self.end.handle_event(v.h, e) { v.c.handle_event(e) } }
            let s = &mut self.socks[v.sock];
            if let Some((t, b)) = self.unsent.take() { if !s.full && !s.send(&t, &b) || s.full { self.unsent = Some((t, b)) } }
            let mut sent = false;
            while !s.full && self.unsent.is_none() && turns < TURN {
                buf.clear();
                let Some(t) = v.c.poll_transmit(now, s.how.max_gso_segments().min(32), buf) else { break };
                if !s.send(&t, &buf[..t.size]) { self.unsent = Some((t, buf.clone())) }
                (sent, turns) = (true, turns + 1);
            }
            self.due = v.c.poll_timeout();
            if turns >= TURN { return true }
            if !took && !sent { return false }
        }
    }

    fn events(&mut self, id: LaneId, shard: &Weak<Shard>) {
        while let Some(e) = self.live.as_mut().and_then(|v| v.c.poll()) {
            match e {
                quic::Event::Connected => {
                    let Some(shard) = shard.upgrade() else { return };
                    self.until = None;
                    let p = Arc::new(LanePipe { id, shard, q: Mutex::default(), queued: AtomicUsize::new(0), open: AtomicBool::new(true), kicked: AtomicBool::new(false), high: AtomicBool::new(false) });
                    self.pipe = Some(p.clone());
                    self.way = Search::default();
                    for s in &mut self.socks { s.next = None }
                    self.cb.open(id, p as PipeRef);
                }
                quic::Event::ConnectionLost { .. } => self.dead = true,
                quic::Event::Stream(quic::StreamEvent::Opened { .. }) => {
                    while let Some(s) = self.live.as_mut().and_then(|v| v.c.streams().accept(quic::Dir::Uni)) {
                        if self.kind == Kind::Mesh && !self.taking.is_empty() { self.dead = true; return } // one is all there is
                        self.taking.insert(s, vec![]);
                        self.take(id, s);
                    }
                }
                quic::Event::Stream(quic::StreamEvent::Readable { id: s }) => self.take(id, s),
                _ => {}
            }
            if self.dead { return }
        }
    }

    /// Reads what has come on one stream, and hands over whole messages.
    fn take(&mut self, id: LaneId, s: quic::StreamId) {
        let (Some(v), Some(have)) = (&mut self.live, self.taking.get_mut(&s)) else { return };
        let mut done = false;
        {
            let mut r = v.c.recv_stream(s);
            let Ok(mut parts) = r.read(true) else { return };
            loop {
                match parts.next(usize::MAX) {
                    Ok(Some(p)) => {
                        have.extend_from_slice(&p.bytes);
                        if self.kind == Kind::Files { if have.len() > MAX_MESSAGE { self.dead = true; break } continue }
                        let mut at = 0;
                        while let Some(n) = have.get(at..at + 4).map(|n| u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize) {
                            if n > MAX_MESSAGE { self.dead = true; break }
                            let Some(m) = have.get(at + 4..at + 4 + n) else { break };
                            self.cb.data(id, m.to_vec());
                            at += 4 + n;
                        }
                        have.drain(..at);
                        if self.dead { break }
                    }
                    Ok(None) => { done = true; break }
                    Err(quic::ReadError::Blocked) => break,
                    Err(quic::ReadError::Reset(_)) => { have.clear(); done = true; break }
                }
            }
            let _ = parts.finalize();
        }
        if !done { return }
        let all = self.taking.remove(&s).unwrap_or_default();
        match self.kind { Kind::Files => if !all.is_empty() { self.cb.data(id, all) }, Kind::Mesh => self.dead = true }
    }

    /// Hands queued messages to QUIC while it takes them. True if it took any.
    fn fill(&mut self, id: LaneId) -> bool {
        let (Some(p), Some(v)) = (self.pipe.clone(), &mut self.live) else { return false };
        p.kicked.store(false, SeqCst);
        let mut took = false;
        loop {
            if self.out.is_none() {
                if p.q.lock().map_or(true, |q| q.is_empty()) { break }
                let s = match (self.kind, self.line) {
                    (Kind::Mesh, Some(s)) => s,
                    _ => { let Some(s) = v.c.streams().open(quic::Dir::Uni) else { break }; s }
                };
                if self.kind == Kind::Mesh { self.line = Some(s) }
                let Some(f) = p.q.lock().ok().and_then(|mut q| q.pop_front()) else { break };
                let size = f.len();
                let b = if self.kind == Kind::Mesh { let mut b = Vec::with_capacity(f.len() + 4); b.extend((f.len() as u32).to_be_bytes()); b.extend(&f); b } else { f };
                self.out = Some((s, b.into(), size));
            }
            let Some((s, b, _)) = &mut self.out else { break };
            let s = *s;
            match v.c.send_stream(s).write_chunks(std::slice::from_mut(b)) {
                Ok(_) => took = true,
                Err(quic::WriteError::Blocked) => break,
                Err(_) => { self.dead = true; break }
            }
            if !b.is_empty() { continue }
            if self.kind == Kind::Files { let _ = v.c.send_stream(s).finish(); }
            p.queued.fetch_sub(self.out.take().map_or(0, |o| o.2), SeqCst);
        }
        if p.queued() <= LOW && p.high.swap(false, SeqCst) { self.cb.drained(id) }
        took
    }
}

impl Sock {
    /// False: the system wouldn't take it now. Anything else that goes wrong counts as lost on the way, which QUIC expects.
    pub(crate) fn send(&mut self, t: &quic::Transmit, data: &[u8]) -> bool {
        let ecn = t.ecn.and_then(|e| quinn_udp::EcnCodepoint::from_bits(e as u8));
        let t = quinn_udp::Transmit { destination: t.destination, ecn, contents: &data[..t.size], segment_size: t.segment_size, src_ip: None };
        let r = self.udp.try_io(|| self.how.try_send(UdpSockRef::from(&self.udp), &t));
        self.full = matches!(r, Err(e) if e.kind() == ErrorKind::WouldBlock);
        !self.full
    }

    pub(crate) fn say(&self, to: SocketAddr, data: &[u8]) { let _ = self.udp.send_to(data, to); }

    /// Asks one STUN server, then the other, how it sees this socket.
    pub(crate) fn ask_stun(&mut self, servers: &[SocketAddr], now: Instant) {
        let v4 = self.here.is_ipv4();
        let mine: Vec<_> = servers.iter().filter(|s| s.is_ipv4() == v4).collect();
        if (self.seen.is_some() && !self.again) || mine.is_empty() || self.tries >= STUN_TRIES || self.here.ip().is_loopback() { self.next = None; return }
        let to = *mine[self.tries as usize % mine.len()];
        self.say(to, &stun_question(&self.ask));
        self.next = Some(now + Duration::from_millis([400, 400, 600, 600, 1600, 3200][self.tries.min(5) as usize]));
        self.tries += 1;
    }

    pub(crate) fn stun_answer(&mut self, data: &[u8]) -> Option<SocketAddr> {
        if (self.seen.is_some() && !self.again) || self.tries == 0 { return None }
        let a = stun_address(data, &self.ask)?;
        // A server behind its own router, or in a container, can see some inside address of its own instead of ours. Ask the next one.
        if matches!(a.ip(), std::net::IpAddr::V4(v) if v.is_private() || v.is_loopback() || v.is_link_local()) { return None }
        (self.seen, self.next, self.again) = (Some(a), None, false);
        Some(a)
    }
}

/// 0x10, question or answer, eight random bytes, and a signature that says which side it's from.
pub(crate) fn probe(key: &[u8; 32], offer: bool, answer: bool, n: &[u8; 8]) -> [u8; PROBE] {
    let mut m = [0; PROBE];
    (m[0], m[1]) = (0x10, answer as u8);
    m[2..10].copy_from_slice(n);
    let tag = signer(key, offer, &m[..10]).finalize().into_bytes();
    m[10..].copy_from_slice(&tag[..16]);
    m
}
pub(crate) fn read_probe(key: &[u8; 32], offer: bool, m: &[u8]) -> Option<(bool, [u8; 8])> {
    if m.len() != PROBE || m[0] != 0x10 || m[1] > 1 { return None }
    signer(key, offer, &m[..10]).verify_truncated_left(&m[10..]).ok()?;
    Some((m[1] == 1, m[2..10].try_into().ok()?))
}
fn signer(key: &[u8; 32], offer: bool, m: &[u8]) -> Hmac<Sha256> {
    let mut h = Hmac::<Sha256>::new_from_slice(key).expect("any length will do");
    h.update(&[offer as u8]);
    h.update(m);
    h
}

const COOKIE: u32 = 0x2112_a442;

fn stun_question(id: &[u8; 12]) -> [u8; 20] {
    let mut m = [0; 20];
    m[1] = 1; // binding request, nothing else in it
    m[4..8].copy_from_slice(&COOKIE.to_be_bytes());
    m[8..].copy_from_slice(id);
    m
}

/// The address in a STUN server's answer to our question, or None if it's anything else.
fn stun_address(m: &[u8], id: &[u8; 12]) -> Option<SocketAddr> {
    if m.len() < 20 || m[..2] != [1, 1] || m[4..8] != COOKIE.to_be_bytes() || m[8..20] != id[..] { return None }
    let (mut at, mut plain) = (20, None);
    while let Some(h) = m.get(at..at + 4) {
        let (kind, n) = (u16::from_be_bytes([h[0], h[1]]), u16::from_be_bytes([h[2], h[3]]) as usize);
        let v = m.get(at + 4..at + 4 + n)?;
        if matches!(kind, 1 | 0x20) && n >= 8 {
            let x = kind == 0x20; // mixed with the cookie, so routers don't rewrite it
            let port = u16::from_be_bytes([v[2], v[3]]) ^ if x { (COOKIE >> 16) as u16 } else { 0 };
            let ip: Option<IpAddr> = match (v[1], n) {
                (1, 8) => { let mut b: [u8; 4] = v[4..8].try_into().ok()?; if x { b.iter_mut().zip(&m[4..8]).for_each(|(b, k)| *b ^= k) } Some(b.into()) }
                (2, 20) => { let mut b: [u8; 16] = v[4..20].try_into().ok()?; if x { b.iter_mut().zip(&m[4..20]).for_each(|(b, k)| *b ^= k) } Some(b.into()) }
                _ => None,
            };
            if let Some(ip) = ip { let a = SocketAddr::new(ip, port); if x { return Some(a) } plain = Some(a) }
        }
        at += 4 + n.next_multiple_of(4);
    }
    plain
}

/// This computer's own addresses, the ones others may be able to reach. Loopback only when there's nothing else.
pub(crate) fn addresses() -> Vec<IpAddr> {
    let mut all: Vec<IpAddr> = crate::outside::here().unwrap_or_else(|| if_addrs::get_if_addrs().unwrap_or_default().into_iter().map(|i| i.ip()).collect()).into_iter().filter(|ip| match ip {
        IpAddr::V4(a) => !a.is_loopback() && !a.is_link_local() && !a.is_unspecified(),
        IpAddr::V6(a) => a.segments()[0] & 0xe000 == 0x2000 || a.segments()[0] & 0xfe00 == 0xfc00, // global, or private
    }).collect();
    all.sort();
    all.dedup();
    let (four, six): (Vec<_>, Vec<_>) = all.into_iter().partition(|ip| ip.is_ipv4());
    let n6 = six.len().min(2);
    let mut out: Vec<_> = four.into_iter().take(MOST_ADDRESSES - n6).chain(six.into_iter().take(n6)).collect();
    if out.is_empty() { out.push(Ipv4Addr::LOCALHOST.into()) }
    out
}

pub(crate) fn bind(ip: IpAddr) -> Option<(UdpSocket, SocketAddr)> {
    let s = socket2::Socket::new(socket2::Domain::for_address(SocketAddr::new(ip, 0)), socket2::Type::DGRAM, None).ok()?;
    let _ = s.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = s.set_send_buffer_size(SOCKET_BUFFER);
    s.set_nonblocking(true).ok()?;
    s.bind(&SocketAddr::new(ip, 0).into()).ok()?;
    let s = std::net::UdpSocket::from(s);
    let here = s.local_addr().ok()?;
    Some((UdpSocket::from_std(s), here))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lanes in one program, joined by handing signals across.
    #[derive(Default)]
    struct End { far: Mutex<Option<(Weak<Lanes>, LaneId)>>, held: Mutex<Vec<Json>>, pipe: Mutex<Option<PipeRef>>, got: AtomicUsize, sum: AtomicU64, closed: AtomicBool, list: Mutex<Vec<Vec<u8>>> }
    impl LaneEvents for End {
        fn signal(&self, _: LaneId, s: Json) {
            match &*self.far.lock().unwrap() { Some((l, id)) => l.upgrade().unwrap().signal(*id, s), None => self.held.lock().unwrap().push(s) }
        }
        fn open(&self, _: LaneId, p: PipeRef) { *self.pipe.lock().unwrap() = Some(p) }
        fn data(&self, _: LaneId, f: Vec<u8>) { self.sum.fetch_add(f.iter().map(|b| *b as u64).sum::<u64>(), SeqCst); self.got.fetch_add(f.len(), SeqCst); if self.list.lock().unwrap().len() < 400 { self.list.lock().unwrap().push(f) } }
        fn drained(&self, _: LaneId) {}
        fn closed(&self, _: LaneId) { self.closed.store(true, SeqCst) }
    }
    fn until(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() { assert!(t.elapsed() < Duration::from_secs(20), "never: {what}"); std::thread::sleep(Duration::from_millis(2)) }
    }
    fn pair(l: &Arc<Lanes>, kind: Kind) -> (Arc<End>, LaneId, Arc<End>, LaneId) {
        let (a, b) = (Arc::new(End::default()), Arc::new(End::default()));
        let ib = l.open(kind, false, b.clone());
        *a.far.lock().unwrap() = Some((Arc::downgrade(l), ib));
        let ia = l.open(kind, true, a.clone());
        let mut far = b.far.lock().unwrap();
        *far = Some((Arc::downgrade(l), ia));
        for s in b.held.lock().unwrap().drain(..) { l.signal(ia, s) }
        drop(far);
        until("open", || a.pipe.lock().unwrap().is_some() && b.pipe.lock().unwrap().is_some());
        (a, ia, b, ib)
    }

    #[test]
    fn two_lanes_carry_and_close() {
        let l = Arc::new(Lanes::new());
        let (a, ia, b, _) = pair(&l, Kind::Files);
        let p = a.pipe.lock().unwrap().clone().unwrap();
        let frame = vec![7u8; 65536];
        let n = 400;
        let t = Instant::now();
        for _ in 0..n { until("room", || p.queued() < 4 << 20); assert!(p.send(&frame)) }
        until("all of it", || b.got.load(SeqCst) == n * frame.len());
        assert_eq!(b.sum.load(SeqCst), (n * frame.len()) as u64 * 7);
        eprintln!("{:.0} MB/s", (n * frame.len()) as f64 / 1e6 / t.elapsed().as_secs_f64());
        l.close(ia);
        until("closed", || b.closed.load(SeqCst));
        until("shut", || !p.open());
        assert!(!p.send(b"x") && !a.closed.load(SeqCst));
    }

    #[test]
    fn stun_answers() {
        let id = [9; 12];
        let mut m = vec![1, 1, 0, 12];
        m.extend(COOKIE.to_be_bytes()); m.extend(id);
        m.extend([0, 0x20, 0, 8, 0, 1]); m.extend((40000u16 ^ 0x2112).to_be_bytes()); m.extend([203 ^ 0x21, 0x12, 113 ^ 0xa4, 5 ^ 0x42]);
        assert_eq!(stun_address(&m, &id), Some("203.0.113.5:40000".parse().unwrap()));
        assert_eq!(stun_address(&m, &[8; 12]), None);
        for cut in 0..m.len() { let _ = stun_address(&m[..cut], &id); }
        // Broken answers of every kind: no panic is all that's asked.
        let mut x = 1u32;
        for _ in 0..200_000 {
            let mut m = m.clone();
            for _ in 0..3 { x = x.wrapping_mul(1664525).wrapping_add(1013904223); let k = 20 + (x >> 8) as usize % (m.len() - 20); m[k] = x as u8 }
            let _ = stun_address(&m, &id);
        }
    }

    /// Passes signals on, but swaps one side's fingerprint, as someone in between would have to.
    #[test]
    fn the_wrong_certificate_gets_nowhere() {
        for swap in ["offer", "answer"] {
            struct Meddler { far: Mutex<Option<(Weak<Lanes>, LaneId)>>, held: Mutex<Vec<Json>>, swap: &'static str, opened: AtomicBool, closed: AtomicBool }
            impl LaneEvents for Meddler {
                fn signal(&self, _: LaneId, mut s: Json) {
                    if s["s"]["type"] == self.swap { s["s"]["print"] = B64.encode([3u8; 32]).into() }
                    match &*self.far.lock().unwrap() { Some((l, id)) => l.upgrade().unwrap().signal(*id, s), None => self.held.lock().unwrap().push(s) }
                }
                fn open(&self, _: LaneId, _: PipeRef) { self.opened.store(true, SeqCst) }
                fn data(&self, _: LaneId, _: Vec<u8>) { panic!("something got through") }
                fn drained(&self, _: LaneId) {}
                fn closed(&self, _: LaneId) { self.closed.store(true, SeqCst) }
            }
            let l = Arc::new(Lanes::new());
            let new = || Arc::new(Meddler { far: Mutex::default(), held: Mutex::default(), swap, opened: AtomicBool::new(false), closed: AtomicBool::new(false) });
            let (a, b) = (new(), new());
            let ib = l.open(Kind::Files, false, b.clone());
            *a.far.lock().unwrap() = Some((Arc::downgrade(&l), ib));
            let ia = l.open(Kind::Files, true, a.clone());
            { let mut far = b.far.lock().unwrap(); *far = Some((Arc::downgrade(&l), ia)); for s in b.held.lock().unwrap().drain(..) { l.signal(ia, s) } }
            // The one who was told the wrong fingerprint never opens. The other may think it's open until it hears it was refused.
            until("refused", || a.closed.load(SeqCst) && b.closed.load(SeqCst));
            assert!(!if swap == "answer" { a.opened.load(SeqCst) } else { b.opened.load(SeqCst) });
        }
    }

    #[test]
    fn mesh_messages_keep_their_order_and_edges() {
        let l = Arc::new(Lanes::new());
        let (a, _, b, _) = pair(&l, Kind::Mesh);
        let p = a.pipe.lock().unwrap().clone().unwrap();
        for k in 0..300usize { assert!(p.send(&vec![(k % 251) as u8; k * 37 % 5000])) }
        assert!(p.send(&vec![1; MAX_MESSAGE]) && !p.send(&vec![1; MAX_MESSAGE + 1]));
        let want: Vec<Vec<u8>> = (0..300usize).map(|k| vec![(k % 251) as u8; k * 37 % 5000]).chain([vec![1; MAX_MESSAGE]]).collect();
        until("all of it", || b.list.lock().unwrap().len() == 301);
        assert!(*b.list.lock().unwrap() == want);
        until("nothing left", || p.queued() == 0);
    }

    #[test]
    fn questions_are_signed() {
        let (k, n) = ([5; 32], [6; 8]);
        let m = probe(&k, true, false, &n);
        assert_eq!(read_probe(&k, true, &m), Some((false, n)));
        assert_eq!(read_probe(&k, false, &m), None); // sent back to where it came from
        assert_eq!(read_probe(&[4; 32], true, &m), None);
        for i in 0..PROBE { let mut m = m; m[i] ^= 1; assert_eq!(read_probe(&k, true, &m), None) }
        for i in 0..PROBE { assert_eq!(read_probe(&k, true, &m[..i]), None) }
    }
}
