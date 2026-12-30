//! A torrent tracker for tests, just enough of one: passes offers to others under the same number, and answers back.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::{mpsc::{channel, Sender}, Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

fn main() {
    let l = TcpListener::bind(std::env::args().nth(1).unwrap_or("127.0.0.1:0".into())).unwrap();
    println!("ws://{}/", l.local_addr().unwrap());
    type Rooms = HashMap<String, HashMap<String, Sender<String>>>;
    let rooms: Arc<Mutex<Rooms>> = Arc::default();
    for s in l.incoming().flatten() {
        let rooms = rooms.clone();
        std::thread::spawn(move || {
            let Ok(mut ws) = tungstenite::accept(s) else { return };
            let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(10)));
            let (tx, rx) = channel();
            let mut me = (String::new(), String::new());
            loop {
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        me = (v["info_hash"].as_str().unwrap().into(), v["peer_id"].as_str().unwrap().into());
                        assert!(me.0.len() == 20 && me.1.len() == 20);
                        let mut all = rooms.lock().unwrap();
                        let room = all.entry(me.0.clone()).or_default();
                        if let Some(to) = v["to_peer_id"].as_str() { if let Some(o) = room.get(to) { let _ = o.send(json!({ "action": "announce", "info_hash": me.0, "peer_id": me.1, "offer_id": v["offer_id"], "answer": v["answer"] }).to_string()); } continue }
                        if v["event"] == "stopped" { room.remove(&me.1); continue }
                        room.insert(me.1.clone(), tx.clone());
                        let _ = tx.send(json!({ "action": "announce", "info_hash": me.0, "interval": 120, "complete": 0, "incomplete": room.len() }).to_string());
                        for (o, (_, to)) in v["offers"].as_array().into_iter().flatten().zip(room.iter().filter(|r| *r.0 != me.1)) { let _ = to.send(json!({ "action": "announce", "info_hash": me.0, "peer_id": me.1, "offer_id": o["offer_id"], "offer": o["offer"] }).to_string()); }
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
                while let Ok(m) = rx.try_recv() { let _ = ws.send(Message::text(m)); }
            }
            if let Some(r) = rooms.lock().unwrap().get_mut(&me.0) { r.remove(&me.1); }
        });
    }
}
