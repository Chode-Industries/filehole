//! A real relay on this computer's own address, and people who speak to it by hand, some of them badly.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hmac::{Hmac, KeyInit, Mac};
use hole_relay::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{mpsc::channel, Arc};
use std::time::{Duration, Instant};
use tungstenite::{client::IntoClientRequest, Message, WebSocket};

struct Up { at: SocketAddr, stun: Option<SocketAddr>, stop: Arc<AtomicBool>, t: Option<std::thread::JoinHandle<()>> }
impl Up {
    fn new(f: impl FnOnce(&mut Setup)) -> Up {
        let mut s = Setup { listen: "127.0.0.1:0".parse().unwrap(), only: None, carried: None, behind_proxy: false, stun: None, limits: Limits::default() };
        f(&mut s);
        let (stop, (tx, rx)) = (Arc::new(AtomicBool::new(false)), channel());
        let st = stop.clone();
        let t = std::thread::spawn(move || run(s, &st, |a, u| tx.send((a, u)).unwrap()).unwrap());
        let (at, stun) = rx.recv().unwrap();
        Up { at, stun, stop, t: Some(t) }
    }
}
impl Drop for Up { fn drop(&mut self) { self.stop.store(true, SeqCst); let _ = self.t.take().unwrap().join(); } }

fn mac(key: &[u8], text: String) -> String { let mut h = Hmac::<sha2::Sha256>::new_from_slice(key).unwrap(); h.update(text.as_bytes()); B64.encode(h.finalize().into_bytes()) }
const DOOR: [u8; 32] = [7; 32];
const TOKEN: [u8; 32] = [9; 32];
fn pass(n: u8) -> String { format!("{n:0>24}") }

struct Who { ws: WebSocket<TcpStream>, id: u32, first: Value }
impl Who {
    fn dial(up: &Up, room: &str, headers: &[(&'static str, &str)]) -> Option<(WebSocket<TcpStream>, String)> {
        let tcp = TcpStream::connect(up.at).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut q = format!("ws://{}/r/{room}/ws", up.at).into_client_request().unwrap();
        for (k, v) in headers { q.headers_mut().append(*k, v.parse().unwrap()); }
        let (mut ws, _) = tungstenite::client(q, tcp).ok()?;
        let n = serde_json::from_str::<Value>(ws.read().unwrap().to_text().unwrap()).unwrap()["n"].as_str().unwrap().to_string();
        Some((ws, n))
    }
    fn with(up: &Up, f: impl FnOnce(&str) -> Value) -> Result<Who, u16> {
        let (mut ws, n) = Who::dial(up, &room_id(&TOKEN), &[]).unwrap();
        ws.send(Message::text(f(&n).to_string())).unwrap();
        let mut w = Who { ws, id: 0, first: Value::Null };
        w.first = w.next()?;
        w.id = w.first["id"].as_u64().unwrap() as u32;
        Ok(w)
    }
    fn host(up: &Up, open: bool, passes: &[String]) -> Result<Who, u16> {
        let mut w = Who::with(up, |n| json!({ "a": mac(&DOOR, format!("door|{n}")), "h": mac(&TOKEN, format!("host|{n}")), "make": { "door": B64.encode(DOOR), "token": B64.encode(TOKEN), "open": open, "passes": passes } }))?;
        assert_eq!(w.next()?, json!({ "portal": if open { "open" } else { "shut" } }));
        Ok(w)
    }
    fn guest(up: &Up, pass: &str) -> Result<Who, u16> { Who::with(up, |n| json!({ "a": mac(&DOOR, format!("door|{n}")), "pass": pass })) }
    /// The next thing said, or how it ended.
    fn next(&mut self) -> Result<Value, u16> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => return Ok(serde_json::from_str(&t).unwrap()),
                Ok(Message::Binary(b)) => return Ok(json!({ "bytes": b.len(), "from": u32::from_be_bytes(b[..4].try_into().unwrap()) })),
                Ok(Message::Close(c)) => return Err(c.map_or(1005, |c| c.code.into())),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err(0),
                Err(_) => return Err(1006),
            }
        }
    }
    fn say(&mut self, v: Value) { let _ = self.ws.send(Message::text(v.to_string())); }
    fn to(&mut self, id: u32, d: &str) { self.say(json!({ "to": id, "d": d })) }
    fn bytes(&mut self, id: u32, n: usize) -> bool { let mut b = id.to_be_bytes().to_vec(); b.resize(n + 4, 5); self.ws.send(Message::binary(b)).is_ok() }
    /// Nothing for them, for a moment.
    fn quiet(&mut self) { self.ws.get_ref().set_read_timeout(Some(Duration::from_millis(250))).unwrap(); assert_eq!(self.next(), Err(0)); self.ws.get_ref().set_read_timeout(Some(Duration::from_secs(5))).unwrap(); }
    fn let_in(&mut self, g: &mut Who, p: &str) { self.say(json!({ "cmd": "let", "id": g.id, "pass": p })); assert_eq!(g.next().unwrap(), json!({ "pass": p })) }
}

#[test]
fn a_room_from_start_to_end() {
    let up = Up::new(|_| {});
    assert_eq!(Who::guest(&up, "").err(), Some(SHUT), "no room yet");
    let mut h = Who::host(&up, false, &[]).unwrap();
    assert_eq!(Who::guest(&up, "").err(), Some(SHUT), "its link isn't open");
    h.say(json!({ "cmd": "portal", "open": true }));
    assert_eq!(h.next().unwrap(), json!({ "portal": "open" }));
    let mut a = Who::guest(&up, "").unwrap();
    assert_eq!(a.first, json!({ "id": a.id, "peers": [h.id], "host": h.id }));
    assert_eq!(h.next().unwrap(), json!({ "came": a.id }));
    h.let_in(&mut a, &pass(1));
    let mut b = Who::guest(&up, "").unwrap();
    assert_eq!(h.next().unwrap(), json!({ "came": b.id }));
    a.quiet();
    h.let_in(&mut b, &pass(2));
    assert_eq!(b.next().unwrap(), json!({ "came": a.id }));
    assert_eq!(a.next().unwrap(), json!({ "came": b.id }));
    a.to(b.id, "psst"); assert_eq!(b.next().unwrap(), json!({ "from": a.id, "d": "psst" }));
    a.to(0, "all"); for w in [&mut h, &mut b] { assert_eq!(w.next().unwrap(), json!({ "from": a.id, "d": "all" })) }
    b.bytes(a.id, 100_000); assert_eq!(a.next().unwrap(), json!({ "bytes": 100_004, "from": b.id }));
    // Shutting the link keeps those who are in, and they can come back.
    h.say(json!({ "cmd": "portal", "open": false }));
    assert_eq!(h.next().unwrap(), json!({ "portal": "shut" }));
    assert_eq!(Who::guest(&up, "").err(), Some(SHUT));
    let was = b.id; drop(b);
    for w in [&mut h, &mut a] { assert_eq!(w.next().unwrap(), json!({ "gone": was })) }
    let mut b = Who::guest(&up, &pass(2)).unwrap();
    assert_eq!(b.first["peers"], json!([h.id, a.id]));
    for w in [&mut h, &mut a] { assert_eq!(w.next().unwrap(), json!({ "came": b.id })) }
    // Put out for good.
    h.say(json!({ "cmd": "drop", "pass": pass(2) }));
    assert_eq!(b.next(), Err(WRONG));
    assert_eq!(Who::guest(&up, &pass(2)).err(), Some(SHUT));
    h.say(json!({ "cmd": "quit" }));
    for _ in 0..2 { if a.next().unwrap() == json!({ "over": true }) { break } }
    assert_eq!(a.next(), Err(OVER));
    assert_eq!(Who::guest(&up, &pass(1)).err(), Some(SHUT));
}

#[test]
fn a_stranger_reaches_nobody_but_the_host_and_only_a_little() {
    let up = Up::new(|_| {});
    let mut h = Who::host(&up, true, &[]).unwrap();
    let mut a = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut a, &pass(1));
    let mut s = Who::guest(&up, "").unwrap(); h.next().unwrap();
    let mut s2 = Who::guest(&up, "").unwrap(); h.next().unwrap();
    assert_eq!(s2.first["peers"], json!([h.id]), "knows of nobody else");
    // To the others, to everyone, bytes, and the host's commands: nothing comes of any of it.
    s.to(a.id, "x"); s.to(0, "x"); s.to(s2.id, "x"); s.bytes(a.id, 10); s.bytes(h.id, 10);
    s.say(json!({ "cmd": "let", "id": s.id, "pass": pass(3) })); s.say(json!({ "cmd": "quit" })); s.say(json!({ "cmd": "portal", "open": false }));
    s.to(h.id, "knock"); assert_eq!(h.next().unwrap(), json!({ "from": s.id, "d": "knock" }));
    a.quiet(); s2.quiet();
    // The host answers them, and nobody else can.
    a.to(s.id, "x"); s.quiet();
    h.to(s.id, "who?"); assert_eq!(s.next().unwrap(), json!({ "from": h.id, "d": "who?" }));
    // Too much, and they're gone. The host and the others don't notice more than that.
    let d = "y".repeat(50_000);
    for _ in 0..40 { s.to(h.id, &d) }
    let mut n = 0;
    let gone = loop { let v = h.next().unwrap(); if v.get("gone").is_some() { break v } n += 1; };
    assert_eq!(gone, json!({ "gone": s.id }));
    assert!(n <= 10, "{n} got through");
    for _ in 0..200 { s2.to(h.id, "z") }
    n = 0; while h.next().unwrap().get("gone").is_none() { n += 1 }
    assert!(n <= 100);
    a.to(h.id, "still here"); assert_eq!(h.next().unwrap()["d"], "still here");
    a.quiet();
}

#[test]
fn nobody_else_can_be_the_host_or_have_the_rooms_name() {
    let up = Up::new(|_| {});
    let name = room_id(&TOKEN);
    let try_it = |token: [u8; 32], door: [u8; 32], proof: [u8; 32]| {
        let (mut ws, n) = Who::dial(&up, &name, &[]).unwrap();
        ws.send(Message::text(json!({ "a": mac(&door, format!("door|{n}")), "h": mac(&proof, format!("host|{n}")), "make": { "door": B64.encode(door), "token": B64.encode(token), "open": true } }).to_string())).unwrap();
        Who { ws, id: 0, first: Value::Null }.next()
    };
    assert_eq!(try_it([1; 32], DOOR, [1; 32]), Err(WRONG), "the name isn't made from their key");
    assert_eq!(try_it(TOKEN, DOOR, [1; 32]), Err(WRONG), "they can't prove it");
    let mut h = Who::host(&up, true, &[]).unwrap();
    assert_eq!(try_it([1; 32], DOOR, [1; 32]), Err(WRONG));
    assert_eq!(try_it(TOKEN, [1; 32], TOKEN), Err(WRONG), "another room's key");
    assert_eq!(Who::with(&up, |_| json!({ "a": mac(&DOOR, "door|old".into()) })).err(), Some(WRONG), "a proof from before");
    for bad in [json!(null), json!([]), json!({ "a": 5 }), json!({ "a": "x".repeat(20_000) })] { assert_eq!(Who::with(&up, |_| bad).err(), Some(WRONG)) }
    h.quiet();
    // The host again, from somewhere else: the newest counts.
    let mut h2 = Who::host(&up, true, &[]).unwrap();
    assert_eq!(h.next(), Err(NEWER));
    h2.quiet();
}

#[test]
fn a_restart_costs_nobody_their_place() {
    let mut up = Up::new(|_| {});
    let at = up.at;
    let mut h = Who::host(&up, true, &[]).unwrap();
    let mut a = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut a, &pass(1));
    up.stop.store(true, SeqCst); let _ = up.t.take().unwrap().join();
    assert!(a.next().is_err());
    let mut again = None;
    for _ in 0..50 { if std::net::TcpListener::bind(at).is_ok() { again = Some(Up::new(|s| s.listen = at)); break } std::thread::sleep(Duration::from_millis(100)) }
    let up2 = again.expect("the address is free again");
    assert_eq!(Who::guest(&up2, &pass(1)).err(), Some(SHUT), "the host isn't back yet: try again");
    let mut h = Who::host(&up2, false, &[pass(1)]).unwrap();
    let mut a = Who::guest(&up2, &pass(1)).unwrap();
    assert_eq!(h.next().unwrap(), json!({ "came": a.id }));
    a.to(0, "back"); assert_eq!(h.next().unwrap()["d"], "back");
    // What a returning host says replaces what the relay remembered.
    let mut h = Who::host(&up2, false, &[]).unwrap();
    let end = loop { if let Err(e) = a.next() { break e } };
    assert_eq!(end, WRONG);
    h.quiet();
    up.t = Some(std::thread::spawn(|| {}));
}

#[test]
fn someone_slow_is_let_go_and_the_rest_carry_on() {
    let up = Up::new(|s| (s.limits.queue, s.limits.queue_each) = (20 << 20, 40 << 20));
    let mut h = Who::host(&up, true, &[]).unwrap();
    let mut a = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut a, &pass(1));
    let slow = { let mut s = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut s, &pass(2)); s };
    a.next().unwrap();
    for _ in 0..80 { assert!(h.bytes(slow.id, 1 << 20)) }
    assert_eq!(a.next().unwrap(), json!({ "gone": slow.id }));
    h.to(a.id, "fine"); assert_eq!(a.next().unwrap()["d"], "fine");
}

#[test]
fn whoever_fills_someone_elses_queue_is_the_one_who_goes() {
    let up = Up::new(|s| (s.limits.queue, s.limits.queue_each) = (64 << 20, 4 << 20));
    let mut h = Who::host(&up, true, &[]).unwrap();
    let mut a = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut a, &pass(1));
    let mut bad = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut bad, &pass(2));
    a.next().unwrap();
    for _ in 0..60 { if !bad.bytes(a.id, 1 << 20) { break } }
    assert_eq!(h.next().unwrap(), json!({ "gone": bad.id }));
    h.to(a.id, "still?");
    loop { let v = a.next().unwrap(); if v["d"] == "still?" { break } }
}

#[test]
fn the_speed_limit_holds() {
    let up = Up::new(|s| s.limits.speed = 10_000_000);
    let mut h = Who::host(&up, true, &[]).unwrap();
    let mut a = Who::guest(&up, "").unwrap(); h.next().unwrap(); h.let_in(&mut a, &pass(1));
    let (t, id) = (Instant::now(), a.id);
    let s = std::thread::spawn(move || { for _ in 0..30 { h.bytes(id, 1_000_000); } h });
    for _ in 0..30 { assert_eq!(a.next().unwrap()["bytes"], 1_000_004) }
    let took = t.elapsed().as_secs_f64();
    assert!((1.7..4.0).contains(&took), "30 MB at 10 MB/s, with the first second free, took {took:.1} s");
    drop(s.join().unwrap());
}

#[test]
fn one_place_cannot_take_every_seat() {
    let up = Up::new(|s| (s.limits.each_new, s.limits.each_rooms, s.limits.patience) = (3, 1, Duration::from_secs(1)));
    let idle: Vec<_> = (0..3).map(|_| TcpStream::connect(up.at).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(100));
    assert!(Who::dial(&up, &room_id(&TOKEN), &[]).is_none(), "a fourth who has proved nothing");
    std::thread::sleep(Duration::from_millis(1800));
    // Those who said nothing have been dropped, so there's room again.
    let _h = Who::host(&up, true, &[]).unwrap();
    let (mut ws, n) = Who::dial(&up, &room_id(&[1; 32]), &[]).unwrap();
    ws.send(Message::text(json!({ "a": mac(&DOOR, format!("door|{n}")), "h": mac(&[1; 32], format!("host|{n}")), "make": { "door": B64.encode(DOOR), "token": B64.encode([1u8; 32]) } }).to_string())).unwrap();
    assert_eq!(Who { ws, id: 0, first: Value::Null }.next(), Err(SLOW), "a second room");
    drop(idle);
}

#[test]
fn behind_a_proxy_only_its_own_word_counts() {
    let up = Up::new(|s| (s.behind_proxy, s.limits.each_new) = (true, 2));
    let name = room_id(&TOKEN);
    // They claim a new address each time, and the proxy adds the real one at the end.
    let mut kept = vec![];
    for i in 0..2 { kept.push(Who::dial(&up, &name, &[("x-forwarded-for", &format!("10.0.0.{i}, 203.0.113.9"))]).unwrap()) }
    let tcp = TcpStream::connect(up.at).unwrap(); tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut q = format!("ws://{}/r/{name}/ws", up.at).into_client_request().unwrap();
    q.headers_mut().append("x-forwarded-for", "10.0.0.7, 203.0.113.9".parse().unwrap());
    assert!(tungstenite::client(q, tcp).is_err(), "a third from the same place");
    assert!(Who::dial(&up, &name, &[("x-forwarded-for", "203.0.113.10")]).is_some(), "somewhere else");
    // A whole /64 is one home.
    for i in 0..2 { kept.push(Who::dial(&up, &name, &[("x-forwarded-for", &format!("2001:db8::{i}"))]).unwrap()) }
    let tcp = TcpStream::connect(up.at).unwrap();
    let mut q = format!("ws://{}/r/{name}/ws", up.at).into_client_request().unwrap();
    q.headers_mut().append("x-forwarded-for", "2001:db8::77".parse().unwrap());
    assert!(tungstenite::client(q, tcp).is_err());
}

#[test]
fn browsers_get_a_page_and_nonsense_gets_nothing() {
    let up = Up::new(|_| {});
    let ask = |what: &[u8]| { let mut s = TcpStream::connect(up.at).unwrap(); s.set_read_timeout(Some(Duration::from_secs(5))).unwrap(); let _ = s.write_all(what); let mut v = vec![]; let _ = s.read_to_end(&mut v); String::from_utf8_lossy(&v).into_owned() };
    let page = ask(format!("GET /r/{} HTTP/1.1\r\nHost: x\r\n\r\n", room_id(&TOKEN)).as_bytes());
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("Join with a link") && page.contains("no-store"), "{page}");
    assert!(!page.contains(&room_id(&TOKEN)));
    assert_eq!(ask(&[b'x'; 9000]), "");
    assert_eq!(ask(&[0x16, 3, 1, 0, 0, b'\r', b'\n', b'\r', b'\n']).split(' ').nth(1), Some("200"));
    let mut x = 5u64;
    for _ in 0..200 { let v: Vec<u8> = (0..x % 300).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect(); let mut s = TcpStream::connect(up.at).unwrap(); let _ = s.write_all(&v); x = x.wrapping_add(1); drop(s) }
    // Once it has noticed that they're gone, there's room again.
    let t = Instant::now();
    while Who::dial(&up, &room_id(&TOKEN), &[]).is_none() { assert!(t.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(20)) }
    Who::host(&up, true, &[]).unwrap();
}

/// cargo test --release -p hole-relay -- --ignored --nocapture
#[test]
#[ignore]
fn many_rooms_at_once() {
    let n: usize = std::env::var("ROOMS").ok().and_then(|n| n.parse().ok()).unwrap_or(1000);
    let up = Up::new(|s| (s.limits.each, s.limits.each_new, s.limits.each_rooms) = (usize::MAX, usize::MAX, usize::MAX));
    let t = Instant::now();
    let mut all: Vec<_> = (0..n).map(|i| {
        let token = <[u8; 32]>::from(<sha2::Sha256 as sha2::Digest>::digest(i.to_be_bytes()));
        let join = |host: bool| {
            let (mut ws, n) = Who::dial(&up, &room_id(&token), &[]).unwrap();
            let mut m = json!({ "a": mac(&DOOR, format!("door|{n}")), "make": { "door": B64.encode(DOOR), "token": B64.encode(token), "open": true, "passes": [pass(1)] }, "pass": pass(1) });
            if host { m["h"] = mac(&token, format!("host|{n}")).into() }
            ws.send(Message::text(m.to_string())).unwrap();
            let mut w = Who { ws, id: 0, first: Value::Null };
            w.first = w.next().unwrap(); w.id = w.first["id"].as_u64().unwrap() as u32;
            if host { w.next().unwrap(); }
            w
        };
        let mut h = join(true); let g = join(false); h.next().unwrap(); (h, g)
    }).collect();
    println!("{n} rooms of two in {:.1} s", t.elapsed().as_secs_f64());
    let t = Instant::now();
    for (h, g) in &mut all { h.to(g.id, "hello"); }
    for (_, g) in &mut all { assert_eq!(g.next().unwrap()["d"], "hello") }
    println!("a word through each in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
}

#[test]
fn says_how_someone_looks_from_outside() {
    let up = Up::new(|s| s.stun = Some("127.0.0.1:0".parse().unwrap()));
    let u = UdpSocket::bind("127.0.0.1:0").unwrap();
    u.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut q = vec![0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]; q.extend([3; 12]);
    u.send_to(&q[..19], up.stun.unwrap()).unwrap();
    u.send_to(&q, up.stun.unwrap()).unwrap();
    let mut b = [0; 100];
    let (n, _) = u.recv_from(&mut b).unwrap();
    let port = u16::from_be_bytes([b[26], b[27]]) ^ 0x2112;
    let ip: Vec<u8> = b[28..32].iter().zip([0x21, 0x12, 0xa4, 0x42]).map(|(a, b)| a ^ b).collect();
    assert_eq!((n, &b[..2], &b[8..20], port, ip), (32, &[1, 1][..], &[3; 12][..], u.local_addr().unwrap().port(), vec![127, 0, 0, 1]));
}
