//! A whole member of a room without a screen, for tests/room.mjs: `Do`s come in as JSON lines; events, and the room when asked, go out.
//! `room join LINK [hide]`, `room host HELPER-OR-RELAY NAME OTHERS...`, STEALTH=1 for a stealth room.
use hole_core::*;
use serde_json::{json, Value};
use std::io::Write;

fn show(h: &Handle) -> Value {
    let r = h.room.lock().unwrap().clone();
    let stage = match &r.stage { Stage::Connecting => json!("connecting"), Stage::PickName(n) => json!({ "names": n }), Stage::AtTheDoor { name, code } => json!({ "name": name, "code": code }), Stage::Inside => json!("inside"), Stage::Over(w) => json!({ "over": w }) };
    json!({ "e": "room", "stage": stage, "me": r.me, "host": r.host, "link": format!("{:?}", r.link), "linkError": r.link_error, "stealth": r.stealth, "hiding": r.hiding, "padding": r.padding, "closing": r.closing, "allDirect": r.all_direct, "notice": r.notice.map(|n| n.1), "up": r.up, "down": r.down,
        "people": r.people.iter().map(|p| json!({ "name": p.name, "here": p.id.is_some(), "id": p.id, "me": p.me, "host": p.host, "checked": p.checked, "direct": p.direct, "hides": p.hides, "up": p.up, "down": p.down, "route": format!("{:?}", p.route) })).collect::<Vec<_>>(),
        "loads": r.loads.iter().map(|l| json!({ "id": l.id, "incoming": l.incoming, "name": l.name, "from": l.from, "size": l.size, "done": l.done, "speed": l.speed, "left": l.left, "state": format!("{:?}", l.state), "padded": l.padded, "note": l.note, "place": l.place, "trouble": l.trouble, "files": l.files, "count": l.count, "to": l.to.iter().map(|t| json!([t.name, format!("{:?}", t.state), t.done])).collect::<Vec<_>>() })).collect::<Vec<_>>(),
        "chat": r.chat.iter().map(|l| json!([l.who, l.me, l.text])).collect::<Vec<_>>(), "knocks": r.knocks.iter().map(|k| json!({ "key": k.key, "name": k.name, "codes": k.codes, "listed": k.listed, "taken": k.taken })).collect::<Vec<_>>(),
        "asks": r.asks.iter().map(|a| json!({ "id": a.id, "who": a.who, "note": a.note, "mine": a.mine, "refused": a.refused })).collect::<Vec<_>>() })
}

fn say(v: Value) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let how = if a[0] == "join" { Start::Join { link: a[1].clone(), hiding: a.get(2).is_some_and(|h| h == "hide"), tor: std::env::var("TOR").is_ok() } } else {
        Start::Host { me: a[2].clone(), people: a[3..].to_vec(), hiding: std::env::var("HIDING").is_ok(), stealth: std::env::var("STEALTH").is_ok(), tor: std::env::var("TOR").is_ok(), through: if a[1] == "here" { Through::Here } else if a[1].starts_with("http") { Through::Relay(a[1].clone()) } else { Through::Helper(Helper { exe: a[1].clone().into(), args: vec!["serve-for-wagon".into()], env: vec![("FILEHOLE_LOCAL".into(), "1".into())] }) } }
    };
    let h = match start(how) { Ok(h) => h, Err(e) => { say(json!({ "e": "failed", "why": e })); return } };
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || for l in std::io::stdin().lines() { let _ = tx.send(serde_json::from_str(&l.unwrap()).unwrap()); });
    loop {
        std::thread::sleep(std::time::Duration::from_millis(5));
        loop {
            match h.events.try_recv() {
                Ok(e) => say(json!({ "e": "event", "event": format!("{e:?}") })),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => { say(show(&h)); return }
            }
        }
        while let Ok(c) = rx.try_recv() {
            let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
            let list = |k: &str| c[k].as_array().map_or(vec![], |l| l.iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>());
            let on = c["on"] == true;
            let d = match c["c"].as_str().unwrap() {
                "room" => { say(show(&h)); continue }
                "link" => { say(json!({ "e": "link", "link": personal_link(&h, &s("name")) })); continue }
                "pick" => Do::PickName(s("name")), "send" => Do::Send { paths: list("paths").into_iter().map(Into::into).collect(), to: list("to"), note: s("note") }, "accept" => Do::Accept { id: s("id"), folder: s("folder").into(), straight: c["straight"] == true }, "refuse" => Do::Refuse(s("id")),
                "pause" => Do::Pause(s("id"), on), "stop" => Do::Stop(s("id")), "ask" => Do::AskFor { from: s("from"), note: s("note") }, "refuseask" => Do::RefuseAsk(s("id")), "say" => Do::Say(s("text")), "limit" => Do::Limit(c["n"].as_u64()), "padding" => Do::Padding(on),
                "hiding" => Do::Hiding(on), "stealth" => Do::Stealth(on), "open" => Do::OpenLink, "shut" => Do::ShutLink, "letin" => Do::LetIn(c["key"].as_u64().unwrap(), c["code"].as_str().unwrap_or("").into()), "turnaway" => Do::TurnAway(c["key"].as_u64().unwrap()), "add" => Do::AddPerson(s("name")), "rename" => Do::Rename(s("name"), s("to")),
                "remove" => Do::Remove(s("name")), "checking" => Do::Checking(on), "whendone" => Do::WhenDone(on), "newlink" => Do::NewLinkFor(s("name")), "end" => Do::EndForEveryone, "leave" => Do::Leave,
                x => panic!("what is {x}?"),
            };
            let _ = h.act.send(d);
        }
    }
}
