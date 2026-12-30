//! The line to the program's address: a WebSocket, looked after by one thread. Sending never blocks.
use mio::{Events, Interest, Poll, Token, Waker};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{client::IntoClientRequest, Message};

const PATIENCE: Duration = Duration::from_secs(10); // for each step of connecting
const QUIET: Duration = Duration::from_secs(75); // the program pings every 25 seconds
const LARGEST: usize = 17 << 20;

/// Where a room is met. With `room` it's one of many on a relay, without it a program that has just this one.
#[derive(Clone, PartialEq, Eq)]
pub struct Place { pub tls: bool, pub host: String, pub port: u16, pub room: Option<String>,
    /// The room runs in the program of whoever opened it, and this is the fingerprint of the door to it. We only see our own end of the line.
    pub door: Option<String>,
    /// Go there through Tor, which is listening here on this computer. It finds the address too, so nobody nearby sees the name.
    pub tor: Option<SocketAddr> }

impl Place {
    /// From the part of a link before the #. Only an address, and /r/ with the room's name if it's on a relay: no user name, nothing else.
    pub fn parse(url: &str) -> Option<Place> {
        let (tls, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else { (false, url.strip_prefix("http://")?) };
        let (rest, room) = match rest.split_once("/r/") {
            Some((h, r)) => { let r = r.strip_suffix('/').unwrap_or(r); (h, Some(r).filter(|r| r.len() == 22 && r.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')).map(|r| Some(r.to_string()))?) }
            None => (rest.strip_suffix('/').unwrap_or(rest), None),
        };
        let (host, port) = match rest.rsplit_once(':') { Some((h, p)) => (h, p.parse().ok()?), None => (rest, if tls { 443 } else { 80 }) };
        let fine = !host.is_empty() && host.len() <= 253 && host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-');
        fine.then(|| Place { tls, host: host.to_ascii_lowercase(), port, room, door: None, tor: None })
    }
    /// The part of a link before the #.
    pub fn url(&self) -> String { if self.door.is_some() { return "filehole:".into() } format!("http{}://{}/{}", if self.tls { "s" } else { "" }, self.authority(), self.room.as_ref().map_or(String::new(), |r| format!("r/{r}"))) }
    /// Safe to use: over the internet only with TLS.
    pub fn fine(&self) -> bool { self.tls || self.host == "localhost" || self.host == "127.0.0.1" }
    fn authority(&self) -> String { if self.port == if self.tls { 443 } else { 80 } { self.host.clone() } else { format!("{}:{}", self.host, self.port) } }
}

pub enum In {
    Text(String),
    Binary(Vec<u8>),
    /// The last thing said. 1006 when the line just broke.
    Closed(u16),
}

pub struct Socket { shared: Arc<Shared> }
struct Shared { q: Mutex<VecDeque<Message>>, bytes: AtomicUsize, open: AtomicBool, done: AtomicBool, waker: OnceLock<Waker> }

impl Socket {
    /// Comes back at once. `on` hears everything from one thread, and Closed exactly once, unless we close it ourselves.
    pub fn connect(place: Place, on: impl FnMut(In) + Send + 'static) -> Arc<Socket> {
        let path = place.room.as_ref().map_or(String::from("ws"), |r| format!("r/{r}/ws"));
        Socket::dial(place, path, on)
    }
    pub fn dial(place: Place, path: String, on: impl FnMut(In) + Send + 'static) -> Arc<Socket> {
        let shared = Arc::new(Shared { q: Mutex::default(), bytes: AtomicUsize::new(0), open: AtomicBool::new(true), done: AtomicBool::new(false), waker: OnceLock::new() });
        let s = shared.clone();
        let mut on = on;
        let started = std::thread::Builder::new().name("socket".into()).spawn(move || {
            let code = run(&place, &path, &s, &mut on).unwrap_or(1006);
            let ours = !s.open.swap(false, SeqCst);
            if let Ok(mut q) = s.q.lock() { q.clear(); s.bytes.store(0, SeqCst) }
            s.done.store(true, SeqCst);
            if !ours { on(In::Closed(code)) }
        });
        if started.is_err() { shared.open.store(false, SeqCst); shared.done.store(true, SeqCst) }
        Arc::new(Socket { shared })
    }

    fn put(&self, m: Message) {
        let s = &self.shared;
        if !s.open.load(SeqCst) { return }
        s.bytes.fetch_add(m.len(), SeqCst);
        if let Ok(mut q) = s.q.lock() { q.push_back(m) }
        if let Some(w) = s.waker.get() { let _ = w.wake(); }
    }
    pub fn text(&self, t: String) { self.put(Message::text(t)) }
    pub fn binary(&self, b: Vec<u8>) { self.put(Message::binary(b)) }
    /// Bytes that haven't left yet.
    pub fn queued(&self) -> usize { self.shared.bytes.load(SeqCst) }
    /// Sends what's queued, then hangs up.
    pub fn close(&self) { self.shared.open.store(false, SeqCst); if let Some(w) = self.shared.waker.get() { let _ = w.wake(); } }
    /// Has the thread ended?
    pub fn done(&self) -> bool { self.shared.done.load(SeqCst) }
}
impl Drop for Socket { fn drop(&mut self) { self.close() } }

/// The same TCP connection, first for blocking calls while it's being set up, then for mio.
enum Tcp { Std(TcpStream), Mio(mio::net::TcpStream) }
impl Read for Tcp { fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { match self { Tcp::Std(s) => s.read(b), Tcp::Mio(s) => s.read(b) } } }
impl Write for Tcp {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> { match self { Tcp::Std(s) => s.write(b), Tcp::Mio(s) => s.write(b) } }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
enum Line { Plain(Tcp), Tls(Box<StreamOwned<ClientConnection, Tcp>>) }
impl Line { fn tcp(&mut self) -> &mut Tcp { match self { Line::Plain(t) => t, Line::Tls(s) => &mut s.sock } } }
impl Read for Line { fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { match self { Line::Plain(t) => t.read(b), Line::Tls(s) => s.read(b) } } }
impl Write for Line {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> { match self { Line::Plain(t) => t.write(b), Line::Tls(s) => s.write(b) } }
    fn flush(&mut self) -> io::Result<()> { match self { Line::Plain(t) => t.flush(), Line::Tls(s) => s.flush() } }
}

/// Where Tor is listening on this computer: by itself, or as part of an open Tor Browser. FILEHOLE_TOR=address names another place.
pub fn find_tor() -> Option<SocketAddr> {
    let list = match std::env::var("FILEHOLE_TOR") { Ok(t) => t.parse().into_iter().collect(), Err(_) => [9050, 9150].map(|p| SocketAddr::from((Ipv4Addr::LOCALHOST, p))).to_vec() };
    list.into_iter().find(|a| {
        let Ok(mut s) = TcpStream::connect_timeout(a, Duration::from_millis(500)) else { return false };
        let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
        let mut b = [0; 2];
        s.write_all(&[5, 1, 2]).is_ok() && s.read_exact(&mut b).is_ok() && b == [5, 2]
    })
}

/// A line through Tor. Every one gets a name and password of its own, which makes Tor take another way for each.
fn through_tor(tor: SocketAddr, place: &Place) -> Option<TcpStream> {
    let mut s = TcpStream::connect_timeout(&tor, PATIENCE / 2).ok()?;
    s.set_read_timeout(Some(PATIENCE * 3)).ok()?; // finding a way can take a while
    s.set_write_timeout(Some(PATIENCE)).ok()?;
    let _ = s.set_nodelay(true);
    let (mut two, name) = ([0; 2], crate::crypto::new_id());
    s.write_all(&[5, 1, 2]).ok()?;
    s.read_exact(&mut two).ok()?;
    if two != [5, 2] { return None }
    let n = name.len() as u8;
    s.write_all(&[&[1, n], name.as_bytes(), &[n], name.as_bytes()].concat()).ok()?;
    s.read_exact(&mut two).ok()?;
    if two[1] != 0 { return None }
    s.write_all(&[&[5, 1, 0, 3, u8::try_from(place.host.len()).ok()?], place.host.as_bytes(), &place.port.to_be_bytes()].concat()).ok()?;
    let mut head = [0; 5];
    s.read_exact(&mut head).ok()?;
    if head[1] != 0 { return None }
    let rest = match head[3] { 1 => 5, 3 => head[4] as usize + 2, 4 => 17, _ => return None };
    s.read_exact(&mut vec![0; rest]).ok()?;
    s.set_read_timeout(Some(PATIENCE)).ok()?;
    Some(s)
}

fn connect(place: &Place) -> Option<TcpStream> {
    if let Some(t) = place.tor { return through_tor(t, place) } // never any other way
    let proxy = if place.tls { proxy(&place.host) } else { None };
    let (host, port) = proxy.as_ref().map_or((place.host.as_str(), place.port), |p| (p.0.as_str(), p.1));
    let tcp = crate::outside::find(host, port).into_iter().find_map(|a| TcpStream::connect_timeout(&a, PATIENCE / 2).ok())?;
    tcp.set_read_timeout(Some(PATIENCE)).ok()?;
    tcp.set_write_timeout(Some(PATIENCE)).ok()?;
    let _ = tcp.set_nodelay(true);
    if let Some((_, _, login)) = proxy {
        let auth = login.map_or(String::new(), |l| format!("Proxy-Authorization: Basic {}\r\n", crate::crypto::b64(l.as_bytes())));
        write!(&tcp, "CONNECT {0}:{1} HTTP/1.1\r\nHost: {0}:{1}\r\n{auth}\r\n", place.host, place.port).ok()?;
        // One byte at a time, so nothing that follows the answer is lost.
        let (mut head, mut b) = (vec![], [0]);
        while !head.ends_with(b"\r\n\r\n") { if head.len() > 8192 || (&tcp).read(&mut b).ok()? == 0 { return None } head.push(b[0]) }
        if !head.starts_with(b"HTTP/1.") || head.get(9..12) != Some(b"200") { return None }
    }
    Some(tcp)
}

/// HTTPS_PROXY, if it's set and NO_PROXY doesn't rule it out: host, port, login.
fn proxy(host: &str) -> Option<(String, u16, Option<String>)> {
    let var = |a: &str, b: &str| std::env::var(a).or_else(|_| std::env::var(b)).ok().filter(|v| !v.is_empty());
    let not = var("NO_PROXY", "no_proxy").unwrap_or_default();
    if not.split(',').map(|n| n.trim().trim_start_matches("*.").trim_start_matches('.')).any(|n| !n.is_empty() && (n == host || host.ends_with(&format!(".{n}")))) { return None }
    let p = var("HTTPS_PROXY", "https_proxy")?;
    let p = p.strip_prefix("http://").unwrap_or(&p).trim_end_matches('/');
    let (login, at) = match p.rsplit_once('@') { Some((l, a)) => (Some(l.to_string()), a), None => (None, p) };
    let (h, port) = at.rsplit_once(':')?;
    Some((h.into(), port.parse().ok()?, login))
}

fn tls() -> Arc<ClientConfig> {
    static ONCE: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    ONCE.get_or_init(|| {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        #[allow(deprecated)] // the one that builds everywhere without extra tools; the only complaint is no post-quantum keys
        let ring = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut c = ClientConfig::builder_with_provider(ring).with_safe_default_protocol_versions().expect("built in").with_root_certificates(roots).with_no_client_auth();
        c.resumption = rustls::client::Resumption::disabled(); // nothing kept about where we've been
        Arc::new(c)
    }).clone()
}

fn run(place: &Place, path: &str, s: &Shared, on: &mut dyn FnMut(In)) -> Option<u16> {
    let mut poll = Poll::new().ok()?;
    let _ = s.waker.set(Waker::new(poll.registry(), Token(0)).ok()?);
    let tcp = Tcp::Std(connect(place)?);
    let line = if place.tls {
        Line::Tls(Box::new(StreamOwned::new(ClientConnection::new(tls(), ServerName::try_from(place.host.clone()).ok()?).ok()?, tcp)))
    } else { Line::Plain(tcp) };
    let (a, tls) = (place.authority(), if place.tls { "s" } else { "" });
    let mut ask = format!("ws{tls}://{a}/{path}").into_client_request().ok()?;
    ask.headers_mut().insert("Origin", format!("http{tls}://{a}").parse().ok()?);
    let config = WebSocketConfig::default().max_message_size(Some(LARGEST)).max_frame_size(Some(LARGEST));
    let (mut ws, _) = tungstenite::client::client_with_config(ask, line, Some(config)).ok()?;

    let t = ws.get_mut().tcp();
    let Tcp::Std(std) = t else { return None };
    std.set_nonblocking(true).ok()?;
    let mut m = mio::net::TcpStream::from_std(std.try_clone().ok()?);
    poll.registry().register(&mut m, Token(1), Interest::READABLE | Interest::WRITABLE).ok()?;
    *t = Tcp::Mio(m);

    let mut events = Events::with_capacity(8);
    let (mut more, mut stuck, mut heard) = (true, false, Instant::now());
    let mut leaving: Option<Instant> = None;
    loop {
        if poll.poll(&mut events, Some(if more { Duration::ZERO } else { Duration::from_secs(5) })).is_err_and(|e| e.kind() != ErrorKind::Interrupted) { return None }
        for e in &events { if e.token() == Token(1) { more = true; if e.is_writable() { stuck = false } } }
        // A fair share of reading, then writing.
        for _ in 0..64 {
            if !more { break }
            match ws.read() {
                Ok(m) => {
                    heard = Instant::now();
                    match m {
                        Message::Text(t) => on(In::Text(t.as_str().to_owned())),
                        Message::Binary(b) => on(In::Binary(b.into())),
                        Message::Close(c) => { let _ = ws.flush(); return Some(c.map_or(1005, |c| c.code.into())) }
                        _ => {}
                    }
                }
                Err(e) if waits(&e) => more = false,
                Err(_) => return None,
            }
        }
        while !stuck {
            // Pongs and whatever is left from before go first.
            match ws.flush() { Ok(()) => {} Err(e) if waits(&e) => { stuck = true; break } Err(_) => return None }
            let Some(m) = s.q.lock().ok().and_then(|mut q| q.pop_front()) else {
                if !s.open.load(SeqCst) && leaving.is_none() { leaving = Some(Instant::now()); let _ = ws.close(None); continue }
                break;
            };
            let n = m.len();
            match ws.write(m) { Ok(()) => {} Err(e) if waits(&e) => stuck = true, Err(_) => return None }
            s.bytes.fetch_sub(n, SeqCst);
        }
        if leaving.is_some_and(|t| !stuck || t.elapsed() > Duration::from_secs(2)) || heard.elapsed() > QUIET { return None }
    }
}

fn waits(e: &tungstenite::Error) -> bool { matches!(e, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let p = |s| Place::parse(s).map(|p| (p.tls, p.authority(), p.port));
        assert_eq!(p("https://Soggy-llama.trycloudflare.com/"), Some((true, "soggy-llama.trycloudflare.com".into(), 443)));
        assert_eq!(p("http://127.0.0.1:47613"), Some((false, "127.0.0.1:47613".into(), 47613)));
        for bad in ["", "ftp://a", "https://", "https://a/b", "https://u@a", "http://a:x", "https://a b", "https://a\r\nX: y"] { assert_eq!(p(bad), None, "{bad}") }
    }
}
