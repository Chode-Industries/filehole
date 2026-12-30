//! File Hole's engine for the Android app. The app starts it as a program of its own, tells it what people press as lines
//! of JSON, and shows what comes back. When the app is gone, its line closes, and the room is over.
//! Like the rest it writes nothing to disk but received files, and says nothing except to the app.
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "x86_64")))]
mod calm;

use hole_core::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::net::IpAddr;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(50);
const FRESH: Duration = Duration::from_millis(250); // how often numbers change on the screen
const LONGEST: usize = 4 << 20;

fn say(v: &Value) { let mut o = std::io::stdout().lock(); if writeln!(o, "{v}").and_then(|()| o.flush()).is_err() { hole_core::finish(); std::process::exit(0) } }

/// Questions about names that the app is looking up.
static ASKED: LazyLock<Mutex<(u64, HashMap<u64, Sender<Vec<IpAddr>>>)>> = LazyLock::new(Default::default);
fn find(name: &str) -> Vec<IpAddr> {
    let (tx, rx) = channel();
    let Ok(n) = ASKED.lock().map(|mut a| { a.0 += 1; let n = a.0; a.1.insert(n, tx); n }) else { return vec![] };
    say(&json!({ "e": "find", "n": n, "name": name }));
    let l = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
    if let Ok(mut a) = ASKED.lock() { a.1.remove(&n); }
    l
}

fn text(c: &Value, k: &str) -> String { c[k].as_str().unwrap_or("").to_string() }
fn list(c: &Value, k: &str) -> Vec<String> { c[k].as_array().map_or(vec![], |l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()) }
fn ips(c: &Value) -> Vec<IpAddr> { list(c, "list").iter().filter_map(|s| s.parse().ok()).collect() }

fn show(r: &Room) -> Value {
    let stage = match &r.stage {
        Stage::Connecting => json!({ "at": "connecting" }), Stage::PickName(n) => json!({ "at": "names", "names": n }), Stage::AtTheDoor { name, code } => json!({ "at": "door", "name": name, "code": code }),
        Stage::Inside => json!({ "at": "inside" }), Stage::Over(why) => json!({ "at": "over", "why": why }),
    };
    let l = |l: &Load| json!({ "id": l.id, "in": l.incoming, "name": l.name, "from": l.from, "size": l.size, "done": l.done, "speed": l.speed as u64, "left": l.left.map(|s| s as u64), "state": format!("{:?}", l.state), "note": l.note, "trouble": l.trouble, "count": l.count,
        "files": l.files.iter().take(50).collect::<Vec<_>>(), "to": l.to.iter().map(|t| json!({ "name": t.name, "state": format!("{:?}", t.state), "done": t.done })).collect::<Vec<_>>() });
    json!({ "e": "room", "stage": stage, "me": r.me, "host": r.host, "link": format!("{:?}", r.link), "linkError": r.link_error, "checking": r.checking, "whenDone": r.when_done, "closing": r.closing, "allDirect": r.all_direct, "notice": r.notice,
        "people": r.people.iter().map(|p| json!({ "name": p.name, "here": p.id.is_some(), "me": p.me, "host": p.host, "direct": p.direct })).collect::<Vec<_>>(), "loads": r.loads.iter().map(l).collect::<Vec<_>>(),
        "chat": r.chat.iter().map(|l| json!([l.who, l.me, l.text])).collect::<Vec<_>>(), "knocks": r.knocks.iter().map(|k| json!({ "key": k.key.to_string(), "name": k.name, "codes": k.codes })).collect::<Vec<_>>(),
        "asks": r.asks.iter().map(|a| json!({ "id": a.id, "who": a.who, "note": a.note, "mine": a.mine, "refused": a.refused })).collect::<Vec<_>>() })
}

fn how(c: &Value) -> Start {
    let (on, tor, link) = (c["hide"] == true, c["tor"] == true, text(c, "link"));
    if !link.is_empty() { return Start::Join { link, hiding: on, tor } }
    let relay = text(c, "relay");
    Start::Host { me: text(c, "me"), people: list(c, "others"), hiding: on, stealth: false, through: if relay.is_empty() { Through::Here } else { Through::Relay(relay) }, tor }
}

/// What a line asks of the room. None: not one of these.
fn act(c: &Value) -> Option<Do> {
    let (s, on) = (|k: &str| text(c, k), c["on"] == true);
    let key = || c["key"].as_str()?.parse::<u64>().ok();
    Some(match c["c"].as_str()? {
        "pick" => Do::PickName(s("name")), "send" => Do::Send { paths: list(c, "paths").into_iter().map(Into::into).collect(), to: list(c, "to"), note: s("note") },
        "accept" => Do::Accept { id: s("id"), folder: s("folder").into(), straight: false }, "refuse" => Do::Refuse(s("id")), "pause" => Do::Pause(s("id"), on), "stop" => Do::Stop(s("id")),
        "ask" => Do::AskFor { from: s("from"), note: s("note") }, "refuseask" => Do::RefuseAsk(s("id")), "say" => Do::Say(s("text")), "open" => Do::OpenLink, "shut" => Do::ShutLink,
        "letin" => Do::LetIn(key()?, s("code")), "turnaway" => Do::TurnAway(key()?), "add" => Do::AddPerson(s("name")), "remove" => Do::Remove(s("name")), "newlink" => Do::NewLinkFor(s("name")),
        "limit" => Do::Limit(c["n"].as_u64()), "checking" => Do::Checking(on), "whendone" => Do::WhenDone(on), "end" => Do::EndForEveryone, "leave" => Do::Leave,
        _ => return None,
    })
}

/// Lines from the app. Ends when the app does.
fn listen() -> Receiver<Value> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut i = std::io::stdin().lock();
        let mut l = String::new();
        loop {
            l.clear();
            let n = match (&mut i).take(LONGEST as u64 + 1).read_line(&mut l) { Ok(n) if n > 0 => n, _ => break };
            if n > LONGEST {
                // Drain the rest of the overlong line without buffering it in memory.
                let mut byte = [0u8; 1];
                while !l.ends_with('\n') && matches!(i.read(&mut byte), Ok(1)) { if byte[0] == b'\n' { break } }
                continue;
            }
            let Ok(c) = serde_json::from_str::<Value>(&l) else { continue };
            match c["c"].as_str() {
                Some("found") => if let Some(t) = c["n"].as_u64().and_then(|n| ASKED.lock().ok()?.1.remove(&n)) { let _ = t.send(ips(&c)); },
                Some("here") => outside::we_are_at(ips(&c)),
                _ => if tx.send(c).is_err() { break },
            }
        }
    });
    rx
}

fn main() {
    room();
    hole_core::finish();
}

fn room() {
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "x86_64")))]
    calm::down();
    outside::told_by_app(find);
    let from_app = listen();
    // Before there's a room it only makes up names.
    let h = loop {
        let Ok(c) = from_app.recv() else { return };
        match c["c"].as_str() {
            Some("name") => say(&json!({ "e": "name", "n": c["n"], "name": random_name(&list(&c, "taken")) })),
            Some("start") => match start(how(&c)) { Ok(h) => { if c["link"].as_str().is_none_or(str::is_empty) { let _ = h.act.send(Do::OpenLink); } break h } Err(why) => say(&json!({ "e": "failed", "why": why })) },
            _ => {}
        }
    };
    let (mut last, mut shown, mut gone) = (Value::Null, Instant::now() - FRESH, None);
    loop {
        match from_app.recv_timeout(TICK) {
            Ok(c) if c["c"] == "link" => { let name = text(&c, "name"); say(&json!({ "e": "link", "link": personal_link(&h, &name), "name": name, "share": c["share"] })) }
            Ok(c) => { if let Some(d) = act(&c) { let _ = h.act.send(d); shown = Instant::now() - FRESH + TICK } }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => { // the app is gone: say goodbye, but not for long
                std::thread::sleep(TICK);
                let since = *gone.get_or_insert_with(|| { let host = h.room.lock().is_ok_and(|r| r.host); let _ = h.act.send(if host { Do::EndForEveryone } else { Do::Leave }); Instant::now() });
                if since.elapsed() > Duration::from_secs(3) { return }
            }
        }
        let mut news = false;
        let over = loop {
            match h.events.try_recv() {
                Ok(e) => { news = true; say(&match e {
                    Event::SomeoneAtTheDoor => json!({ "e": "knock" }), Event::Offered(id) => json!({ "e": "offered", "id": id }), Event::Arrived(id) => json!({ "e": "arrived", "id": id }), Event::Said => json!({ "e": "said" }),
                    Event::CameIn(n) => json!({ "e": "came", "name": n }), Event::Left(n) => json!({ "e": "left", "name": n }), Event::Fell(n) => json!({ "e": "fell", "name": n }), Event::AllDone => json!({ "e": "alldone" }), Event::Trouble(why) => json!({ "e": "trouble", "why": why }),
                }) }
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if news || over || shown.elapsed() >= FRESH {
            shown = Instant::now();
            let now = h.room.lock().map(|r| show(&r)).unwrap_or(Value::Null);
            if now != last { say(&now); last = now }
        }
        if over { return }
    }
}
