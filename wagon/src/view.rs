//! What every screen says. The two looks put a frame around it: rules and space for Quiet, a scene and a box for Wagon.
use crate::app::{crowd, many, moving, part, App, Look, Need, Opt, Row, Screen};
use crate::cells::{mix, Grid, Rgb};
use crate::text::{clip, clip_name, tidy, width, wrap};
use crate::theme::Pal;
use crate::{big, sys};
use hole_core::api::*;

#[derive(Clone, Copy)]
pub struct Area { pub x: usize, pub y: usize, pub w: usize, pub h: usize }
impl Area { pub fn right(&self) -> usize { self.x + self.w - 1 } fn end(&self) -> usize { self.y + self.h } }

// Small words

pub fn size(n: u64) -> String {
    let v = n as f64;
    if v >= 999.5e9 { format!("{:.2} TB", v / 1e12) } else if v >= 999.5e6 { format!("{:.2} GB", v / 1e9) } else if v >= 9.95e6 { format!("{:.0} MB", v / 1e6) } else if v >= 999.5e3 { format!("{:.1} MB", v / 1e6) } else if v >= 1e3 { format!("{:.0} KB", v / 1e3) } else if n == 1 { "1 byte".into() } else { format!("{n} bytes") }
}
pub fn speed(v: f64) -> String { let v = v / 1e6; if v >= 99.95 { format!("{v:.0}") } else if v > 0.0 && v < 0.05 { "<0.1".into() } else { format!("{v:.1}") } }
pub fn left(s: f64) -> String { let s = s.ceil().clamp(0.0, 9e9) as u64; if s >= 172_800 { format!("{} days", s / 86400) } else if s >= 3600 { format!("{}h {:02}m", s / 3600, s / 60 % 60) } else if s >= 60 { format!("{}m {:02}s", s / 60, s % 60) } else { format!("{s}s") } }
/// 100% only when it's really all there.
pub fn percent(f: f32) -> String { format!("{}%", if f >= 1.0 { 100 } else { ((f * 100.0) as u32).min(99) }) }

pub fn state(l: &Load) -> &'static str {
    match (l.state, l.incoming) {
        (State::Offered, true) => "for you", (State::Offered, false) => "no answer yet", (State::Asked, _) => "starting", (State::Checking, _) => "checking", (State::Moving, _) => "", (State::Paused, _) => "paused",
        (State::Waiting, true) => "sender is away", (State::Waiting, false) => "they’re away", (State::Saving, _) => "saving", (State::Done, _) => "checked", (State::Refused, true) => "you said no", (State::Refused, false) => "they said no", (State::Stopped, _) => "stopped", (State::Failed, _) => "failed",
    }
}
pub fn route(r: Route) -> &'static str { match r { Route::None => "", Route::Direct => "direct", Route::Carried => "through the link", Route::Shared => "shared", Route::DirectAndShared => "direct + shared" } }

/// Where someone stands when nothing is moving to or from them.
pub fn standing(p: &Person) -> &'static str { if p.id.is_none() { "not here" } else if p.route != Route::None { route(p.route) } else if p.hides { "address hidden" } else if p.direct { "connected" } else { "connecting" } }

/// Who a load goes to or comes from, as one phrase.
pub fn whom(a: &App, l: &Load, max: usize) -> String {
    if l.incoming { return format!("from {}", l.from) }
    let names: Vec<&str> = l.to.iter().map(|t| t.name.as_str()).collect();
    format!("to {}", crowd(&names, a.others().count(), max))
}

pub fn status(a: &App) -> Vec<(String, bool)> {
    let r = &a.room;
    let here = r.people.iter().filter(|p| p.id.is_some()).count();
    let mut v = vec![(format!("{here} here"), false)];
    v.push(match r.link { Link::Open => ("link open".into(), false), Link::Opening => ("opening the link".into(), false), Link::Shut => ("link shut".into(), false), Link::Failed => ("the link failed".into(), true) });
    if here > 1 { v.push((if r.hiding { "address hidden" } else if r.all_direct { "all direct" } else { "some through the link" }.into(), false)) }
    match r.closing { Some(s) => v.push((format!("closing in {s}, w to stay"), true)), None if r.when_done => v.push(("closes when done".into(), false)), None => {} }
    v
}

// Small pieces

pub fn thin(g: &mut Grid, x: usize, y: usize, w: usize, v: f32, c: Rgb, faint: Rgb) {
    let n = (v.clamp(0.0, 1.0) * w as f32 * 2.0).round() as usize;
    // Something has arrived, or something is still missing: neither gets rounded away.
    let n = if v > 0.0 && n == 0 { 1 } else if v < 1.0 && n == w * 2 { n.saturating_sub(1) } else { n };
    for i in 0..w { let (ch, col) = if i * 2 + 1 < n { ('━', c) } else if i * 2 < n { ('╸', c) } else { ('─', faint) }; g.put(x + i, y, ch, col, None, false) }
}

/// Which part of a long list to show so that `at` is in view.
pub fn window(at: usize, n: usize, rows: usize) -> usize { if n <= rows { 0 } else { at.saturating_sub(rows / 2).min(n - rows) } }

/// "12 more" in the corner under a list that goes on.
pub fn more(g: &mut Grid, x: usize, y: usize, from: usize, rows: usize, n: usize, soft: Rgb) {
    let (up, down) = (from, n.saturating_sub(from + rows));
    let s = match (up, down) { (0, 0) => return, (0, d) => format!("↓ {d} more"), (u, 0) => format!("↑ {u} more"), (u, d) => format!("↑ {u}   ↓ {d} more") };
    g.right(x, y, &s, soft, false);
}

/// Soft text, folded. Returns the row after it.
fn say(g: &mut Grid, x: usize, y: usize, w: usize, end: usize, s: &str, c: Rgb) -> usize { let mut y = y; for l in wrap(s, w) { if y >= end { break } g.text(x, y, w, &l, c, false); y += 1 } y }

fn strip(g: &mut Grid, r: Area, y: usize, p: &Pal) { if y < r.end() { g.strip(r.x.saturating_sub(1), y, r.w + 2, p.sel) } }

/// The keys along the bottom, as many as fit. The last one, usually "all keys", always does.
pub fn keys(g: &mut Grid, a: &App, x: usize, y: usize, w: usize, key: Rgb, soft: Rgb) {
    let all = a.keys();
    let wide = |k: &(&str, &str)| width(k.0) + width(k.1) + 1;
    let Some((last, first)) = all.split_last() else { return };
    let mut at = x;
    let mut put = |k: &(&str, &str)| { let e = g.text(at, y, 12, k.0, key, true); at = g.text(e + 1, y, 40, k.1, soft, false) + 3 };
    let mut room = w.saturating_sub(wide(last));
    // What ends the room is worth more space than what decorates it.
    let mut keep = vec![false; first.len()];
    let weight = |k: &(&str, &str)| match k.0 { "Q" | "q" | "s" | "i" | "c" | "enter" => 0, "g" | "esc" | "y" | "n" => 1, "o" | "p" => 3, _ => 2 };
    for level in 0..4 { for (i, k) in first.iter().enumerate() { if weight(k) == level && wide(k) + 3 <= room { room -= wide(k) + 3; keep[i] = true } } }
    for (i, k) in first.iter().enumerate() { if keep[i] { put(k) } }
    put(last);
}

/// The strip that says someone needs an answer. Returns false when nobody does.
pub fn banner(g: &mut Grid, a: &App, x: usize, y: usize, w: usize, p: &Pal) -> bool {
    let Some((need, _)) = &a.need else { return false };
    let r = &a.room;
    let wide = w >= 104;
    let (who, middle, what, yes, no, warn) = match need {
        Need::Knock(k) => { let Some(k) = r.knocks.iter().find(|n| n.key == *k) else { return false };
            let odd = if k.taken { " Someone with that name is already here." } else if !k.listed { " That name isn’t on your list." } else { "" };
            (k.name.clone(), if wide { "is at the door." } else { "at the door" }, if wide { "Ask for their code.".into() } else { String::new() }, if wide { "they told me the code" } else { "check code" }, if wide { "turn them away" } else { "refuse" }, odd) }
        Need::Offer(id) => { let Some(l) = a.load(id) else { return false }; (l.from.clone(), if wide { "wants to send you" } else { "sends" }, format!("{}, {}", clip_name(&l.name, w / 3), size(l.size)), if wide { "choose where to save it" } else { "take it" }, if wide { "no thanks" } else { "no" }, "") }
        Need::Ask(id) => { let Some(k) = r.asks.iter().find(|k| &k.id == id) else { return false }; (k.who.clone(), if wide { "would like" } else { "wants" }, format!("“{}”", clip(&tidy(&k.note), w / 3)), if wide { "choose files" } else { "send" }, if wide { "say no" } else { "no" }, "") }
    };
    g.strip(x, y, w, p.lift);
    g.put(x, y, '▎', p.need, None, false);
    let busy = !matches!(a.top(), Screen::Room) || a.typing;
    let extra = a.needs().len().saturating_sub(1);
    // The answers on the right come first; the words take what's left.
    let keys: Vec<(&str, &str)> = if busy { vec![("esc", "to answer")] } else { vec![("y", yes), ("n", no)] };
    let mut k: usize = keys.iter().map(|(k, s)| k.len() + width(s) + 4).sum();
    let plus = if extra > 0 { format!("+{extra}") } else { String::new() };
    if extra > 0 { k += plus.len() + 2 }
    let mut at = x + w - k;
    if extra > 0 { at = g.text(at, y, 5, &plus, p.soft, false) + 2 }
    for (key, s) in keys { at = g.text(at, y, 4, key, p.need, true) + 1; at = g.text(at, y, 30, s, p.ink, false) + 3 }
    let room = w.saturating_sub(k + 5);
    let what_w = width(&what);
    let e = g.text(x + 2, y, room.saturating_sub(what_w + width(middle) + 2).max(8), &who, p.ink, true);
    let e = g.text(e + 1, y, room.saturating_sub(e - x - 1), middle, p.soft, false);
    let e = g.text(e + 1, y, room.saturating_sub(e - x - 1), &what, p.need, true);
    if x + 2 + room > e + 12 { g.text(e, y, x + 2 + room - e, warn, p.need, false); }
    true
}

// Screens

pub fn title(a: &App) -> (String, String) {
    let n = |s: &str| (s.to_string(), String::new());
    match a.top() {
        Screen::Start { .. } => n("File Hole by Chode Industries"),
        Screen::Names { .. } => ("Who’s coming?".into(), many(a.names.len(), "person", "people")),
        Screen::Opening => n("Opening the room"),
        Screen::Room => match &a.room.stage { Stage::Connecting => n("Connecting"), Stage::PickName(_) => n("Which one are you?"), Stage::AtTheDoor { .. } => n("Waiting to be let in"), _ => n("") },
        Screen::Files { p, .. } => ("Send files".into(), if p.marked.is_empty() { String::new() } else { format!("{} chosen, {}", p.marked.len(), sum(&p.marked)) }),
        Screen::Folder { .. } => n("Choose a folder"),
        Screen::Send(_) => n("Send to"),
        Screen::Take { .. } => n("Something for you"),
        Screen::Invite { .. } => ("Invite".into(), match a.room.link { Link::Open => "the link is open", Link::Opening => "the link is opening", Link::Shut => "the link is shut", Link::Failed => "the link failed" }.into()),
        Screen::Add { .. } => n("Add someone"),
        Screen::Chat => ("Chat".into(), "never saved".into()),
        Screen::People { .. } => ("People".into(), format!("{} here", a.room.people.iter().filter(|p| p.id.is_some()).count())),
        Screen::Detail { id, .. } => { let l = a.load(id); (l.map(|l| if l.incoming { "Coming in" } else { "Going out" }).unwrap_or("").into(), l.map(|l| if l.count > 1 { format!("{}, {}", many(l.count, "file", "files"), size(l.size)) } else { size(l.size) }).unwrap_or_default()) }
        Screen::Options { .. } => n("Options"),
        Screen::Ask { .. } => n("Ask for a file"),
        Screen::Door { .. } => n("Who’s at the door?"),
        Screen::Sure(s) => (s.title.clone(), String::new()),
        Screen::Keys { .. } => n("All keys"),
        Screen::Over { .. } => n("The room is over"),
    }
}

fn sum(items: &[crate::picker::Item]) -> String {
    let folders = items.iter().filter(|i| i.folder).count();
    let bytes: u64 = items.iter().map(|i| i.size).sum();
    match (items.len() - folders, folders) { (0, f) => many(f, "folder", "folders"), (_, 0) => size(bytes), (_, f) => format!("{} and {}", size(bytes), many(f, "folder", "folders")) }
}

/// Screens that say little sit in the middle of a big window; lists start at the top.
pub fn centred(a: &App) -> bool { matches!(a.top(), Screen::Start { .. } | Screen::Names { .. } | Screen::Opening | Screen::Take { .. } | Screen::Add { .. } | Screen::Door { .. } | Screen::Sure(_) | Screen::Ask { .. } | Screen::Over { .. } | Screen::Send(_)) || matches!((a.top(), &a.room.stage), (Screen::Room, Stage::Connecting | Stage::PickName(_) | Stage::AtTheDoor { .. })) }

/// Rows a screen would like, so a frame can place it.
pub fn wants(a: &App, w: usize) -> usize {
    match a.top() {
        Screen::Start { .. } => 15, Screen::Names { .. } => a.names.len() + 9, Screen::Opening => 2, Screen::Send(s) => s.to.len() + 7 + s.items.len().min(4), Screen::Add { .. } => 4, Screen::Door { .. } => 11, Screen::Ask { .. } => a.others().count() + 6, Screen::Over { .. } => 5,
        Screen::Take { id } => a.load(id).map_or(11, |l| 9 + if l.count > 1 { l.files.len().min(8) + 1 } else { 0 } + if l.note.is_empty() { 0 } else { wrap(&l.note, w).len().min(3) }),
        Screen::Sure(s) => s.lines.iter().map(|l| wrap(l, w).len() + 1).sum::<usize>() + 2,
        Screen::Room => match &a.room.stage { Stage::PickName(n) => n.len() + 6, Stage::AtTheDoor { code, .. } => if big::width(code).is_some_and(|b| b <= w) { 11 } else { 17 }, _ => 2 },
        _ => 999,
    }
}

pub fn body(g: &mut Grid, a: &App, r: Area, p: &Pal) {
    a.page.set(r.h.max(1));
    if r.h == 0 || r.w < 10 { return }
    match a.top() {
        Screen::Start { at } => start(g, a, r, p, *at),
        Screen::Names { at, edit } => names(g, a, r, p, *at, edit.as_ref()),
        Screen::Opening => { say(g, r.x, r.y, r.w, r.end(), "Making a temporary link. This takes a few seconds.", p.soft); }
        Screen::Room => match &a.room.stage {
            Stage::PickName(n) => pick(g, a, r, p, n),
            Stage::AtTheDoor { name, code } => door(g, r, p, name, code),
            _ => { say(g, r.x, r.y, r.w, r.end(), "Knocking on the hole. This takes a few seconds.", p.soft); }
        },
        Screen::Files { p: f, .. } | Screen::Folder { p: f } => files(g, a, r, p, f),
        Screen::Send(s) => send(g, a, r, p, s),
        Screen::Take { id } => take(g, a, r, p, id),
        Screen::Invite { at } => invite(g, a, r, p, *at),
        Screen::Add { f } => { let y = say(g, r.x, r.y, r.w, r.end(), "They get a link of their own. A made-up name is fine; so is any name you type.", p.soft); if a.is_stealth() { g.text(r.x, y + 1, r.w, &f.text(), p.ink, true); } else { f.draw(g, r.x, y + 1, r.w.min(44), "A name", true, p.ink, p.soft, p.flow) } }
        Screen::Chat => chat(g, a, r, p, true),
        Screen::People { at, edit } => people(g, a, r, p, *at, edit.as_ref()),
        Screen::Detail { id, top } => detail(g, a, r, p, id, *top),
        Screen::Options { at, edit } => options(g, a, r, p, *at, edit.as_ref()),
        Screen::Ask { at, f } => {
            let here: Vec<&Person> = a.others().filter(|p| p.id.is_some()).collect();
            let rows = r.h.saturating_sub(4).max(1); let from = window(*at, here.len(), rows);
            for (i, who) in here.iter().enumerate().skip(from).take(rows) { let y = r.y + i - from; if i == *at { strip(g, r, y, p) } g.text(r.x, y, r.w, &who.name, if i == *at { p.ink } else { p.soft }, i == *at); }
            let y = r.y + here.len().min(rows) + 1;
            g.text(r.x, y, r.w, "What would you like?", p.soft, false);
            f.draw(g, r.x, y + 1, r.w, "The photo where Dave falls in", true, p.ink, p.soft, p.flow);
        }
        Screen::Door { key } => {
            let Some(k) = a.room.knocks.iter().find(|k| k.key == *key) else { return };
            let y = say(g, r.x, r.y, r.w, r.end(), &format!("Call {} or ask in person. Which code do they read out?", k.name), p.ink) + 1;
            for (i, c) in k.codes.iter().enumerate() { if y + i < r.end() { let e = g.text(r.x, y + i, 2, ["1", "2", "3", "4"][i], p.need, true); g.text(e + 2, y + i, r.w.saturating_sub(4), c, p.ink, true); } }
            let y = y + 5;
            if y < r.end() { say(g, r.x, y, r.w, r.end(), "Only one of these is on their screen. If it’s none of them, someone is in between: press n.", p.soft); }
        }
        Screen::Sure(s) => {
            let mut y = r.y;
            for l in &s.lines { y = say(g, r.x, y, r.w, r.end(), l, p.ink) + 1 }
            let y = y.min(r.end().saturating_sub(1));
            let e = g.text(r.x, y, 2, "y", p.need, true); let e = g.text(e + 1, y, 40, &s.yes, p.ink, false);
            let e = g.text(e + 4, y, 4, "esc", p.ink, true); g.text(e + 1, y, 20, "never mind", p.soft, false);
        }
        Screen::Keys { top } => all_keys(g, a, r, p, *top),
        Screen::Over { why } => { let y = say(g, r.x, r.y, r.w, r.end(), why, p.ink); say(g, r.x, y + 1, r.w, r.end(), "The names, the chat and the link are gone. The files you saved are where you saved them.", p.soft); }
    }
}

fn start(g: &mut Grid, a: &App, r: Area, p: &Pal, at: usize) {
    let tight = r.h < 13;
    let mut y = r.y;
    if !tight { y = say(g, r.x, y, r.w, r.end(), "A room for passing files to a few friends. It’s gone when you close it.", p.soft) + 1 }
    let col = r.x + 22; let w = r.w.saturating_sub(22);
    let on = |b: bool| if b { "on" } else { "off" };
    for i in 0..5 {
        if y >= r.end() { break }
        if i == at { strip(g, r, y, p) }
        let (label, live) = [("Open a room", a.through.is_some() || a.demo), ("Join with a link", true), ("Hide my address", true), ("Stealth", true), ("Find through Tor", true)][i];
        g.text(r.x, y, 20, label, if live { p.ink } else { p.soft }, i == at);
        match i {
            0 => { let s = if live { "You get a link for each person you invite." } else { "This copy can’t." }; g.text(col, y, w, s, p.soft, false); }
            1 => a.link.draw(g, col, y, w, "Paste it here", at == 1, p.ink, p.soft, p.flow),
            2 => { g.text(col, y, 5, on(a.hiding || a.stealth), if a.hiding || a.stealth { p.flow } else { p.soft }, false); say(g, col + 6, y, w.saturating_sub(6), r.end(), "Others never see your address. Slower, needs a relay.", p.soft); }
            4 => { g.text(col, y, 5, on(a.tor), if a.tor { p.flow } else { p.soft }, false); y = say(g, col + 6, y, w.saturating_sub(6), r.end(), "Trackers don’t see your address. Takes up to a minute to start.", p.soft) - 1; }
            _ => { g.text(col, y, 5, on(a.stealth), if a.stealth { p.flow } else { p.soft }, false);
                let s = if tight { "Hidden address, random names, padded sizes, no sound." } else { "Hidden address, random names, padded sizes, no sound, Esc twice blanks the screen. Your internet provider still sees that something connected." };
                y = say(g, col + 6, y, w.saturating_sub(6), r.end(), s, p.soft) - 1; }
        }
        y += if tight { 1 } else { 2 };
    }
}

fn names(g: &mut Grid, a: &App, r: Area, p: &Pal, at: usize, edit: Option<&crate::field::Field>) {
    let n = a.names.len();
    let mut y = r.y;
    if r.h >= n + 8 { y = say(g, r.x, y, r.w, r.end(), "Everyone gets a made-up name, so no real one is needed. Tell each person which is theirs.", p.soft) + 1 }
    let rows = (r.end() - y).saturating_sub(5).max(1); let from = window(at.min(n.saturating_sub(1)), n, rows);
    for (i, name) in a.names.iter().enumerate().skip(from).take(rows) {
        if i == at { strip(g, r, y, p) }
        match edit { Some(f) if i == at => f.draw(g, r.x, y, r.w.saturating_sub(12).min(44), "A name", true, p.ink, p.soft, p.flow), _ => { g.text(r.x, y, r.w.saturating_sub(12), name, p.ink, i == at); } }
        g.right(r.right(), y, if i == 0 { "you" } else { "" }, p.soft, false);
        y += 1;
    }
    if n > rows { more(g, r.right(), y, from, rows, n, p.soft) }
    if at == n { strip(g, r, y, p) }
    g.text(r.x, y, 30, "+ Add someone", if at == n { p.ink } else { p.soft }, at == n);
    y += if r.end() - y > 4 { 2 } else { 1 };
    if at == n + 1 { strip(g, r, y, p) }
    let e = g.text(r.x, y, r.w, "Check people before they come in", p.ink, at == n + 1); g.text(e + 2, y, 4, if a.check { "on" } else { "off" }, if a.check { p.flow } else { p.soft }, false);
    if r.w > 70 { g.right(r.right(), y, "They read you a code", p.soft, false) }
    y += if r.end() - y > 2 { 2 } else { 1 };
    if at == n + 2 { strip(g, r, y, p) }
    g.text(r.x, y, 30, "Open the room", if at == n + 2 { p.need } else { p.ink }, true);
}

fn pick(g: &mut Grid, a: &App, r: Area, p: &Pal, names: &[(String, bool)]) {
    let at = a.pick.min(names.len());
    let mut y = say(g, r.x, r.y, r.w, r.end(), "Choose the name you were told. Whoever opened the room then lets you in.", p.soft) + 1;
    let rows = (r.end() - y).saturating_sub(3).max(1); let from = window(at.min(names.len().saturating_sub(1)), names.len(), rows);
    for (i, (n, here)) in names.iter().enumerate().skip(from).take(rows) { if i == at { strip(g, r, y, p) } g.text(r.x, y, r.w.saturating_sub(16), n, if *here { p.soft } else { p.ink }, i == at); if *here { g.right(r.right(), y, "already here", p.soft, false) } y += 1 }
    more(g, r.right(), y, from, rows, names.len(), p.soft);
    y += 1;
    let on = at == names.len();
    if on { strip(g, r, y, p) }
    let e = g.text(r.x, y, r.w, "My name isn’t here. Call me", if on { p.ink } else { p.soft }, on);
    if on && !a.is_stealth() { a.own.draw(g, e + 1, y, r.w.saturating_sub(e + 1 - r.x), "a name", true, p.ink, p.soft, p.flow) } else { g.text(e + 1, y, r.w.saturating_sub(e + 1 - r.x), &a.own.text(), if on { p.ink } else { p.soft }, false); }
}

fn door(g: &mut Grid, r: Area, p: &Pal, name: &str, code: &str) {
    let mut y = say(g, r.x, r.y, r.w, r.end(), "Read this to the person who invited you, by phone or chat:", p.ink) + 1;
    if big::width(code).is_some_and(|w| w <= r.w) && r.h >= 9 { big::draw(g, r.x, y, code, p.need); y += big::ROWS + 1 }
    else {
        let words: Vec<&str> = code.split(' ').collect();
        // The first word over the other two, or each on its own when the window is narrow.
        let two = match &words[..] { [a, rest @ ..] => vec![a.to_string(), rest.join(" ")], _ => Vec::new() };
        let lines: Vec<String> = if two.iter().all(|l| big::width(l).is_some_and(|n| n <= r.w)) { two } else { words.iter().map(|w| w.to_string()).collect() };
        if r.h >= lines.len() * (big::ROWS + 1) + 4 && lines.iter().all(|l| big::width(l).is_some_and(|n| n <= r.w)) { for l in &lines { big::draw(g, r.x, y, l, p.need); y += big::ROWS + 1 } }
    }
    g.text(r.x, y, r.w, code, p.need, true);
    say(g, r.x, y + 2, r.w, r.end(), &format!("If they see the same code, it’s really you at the door, and they let you in as {}.", clip(name, 40)), p.soft);
}

fn files(g: &mut Grid, a: &App, r: Area, p: &Pal, f: &crate::picker::Picker) {
    let dir = if f.dir.as_os_str().is_empty() { "This computer".into() } else { f.dir.display().to_string() };
    let over = width(&dir).saturating_sub(r.w);
    let dir = if over > 0 { format!("…{}", crate::text::tail(&dir, r.w - 1)) } else { dir };
    g.text(r.x, r.y, r.w, &dir, p.soft, false);
    f.filter.draw(g, r.x, r.y + 1, r.w.saturating_sub(16), if f.folders { "Type to find a folder" } else { "Type to filter, or paste a path" }, true, p.ink, p.soft, p.flow);
    let y = r.y + 3; let rows = r.end().saturating_sub(y); let n = f.shown.len();
    a.page.set(rows.max(1));
    if !f.error.is_empty() { say(g, r.x, y, r.w, r.end(), &format!("{} Press ← to go back.", f.error), p.need); return }
    if f.reading() { g.text(r.x, y, r.w, "Reading this folder", p.soft, false); return }
    if n == 0 { say(g, r.x, y, r.w, r.end(), if !f.filter.empty() { "Nothing here matches. Esc clears the filter." } else if f.folders { "No folders in here. Press tab to save right here." } else { "This folder is empty. ← goes back up." }, p.soft); return }
    let from = window(f.at, n, rows);
    more(g, r.right(), r.y + 1, from, rows, n, p.soft);
    for i in from..(from + rows).min(n) {
        let (it, y) = (f.row(i), y + i - from);
        if i == f.at { strip(g, r, y, p) }
        let marked = f.is_marked(it);
        if marked { g.put(r.x, y, '●', p.flow, None, false) }
        let x = if f.folders { r.x } else { r.x + 2 };
        let name = if it.folder { format!("{}/", clip_name(&it.name, r.w.saturating_sub(16))) } else { clip_name(&it.name, r.w.saturating_sub(15)) };
        g.text(x, y, r.w, &name, if it.folder { p.soft } else { p.ink }, i == f.at || marked);
        if !it.folder { g.right(r.right(), y, &size(it.size), p.soft, false) }
    }
    if f.cut { g.right(r.right(), r.y, "the first 20,000", p.soft, false) }
}

fn send(g: &mut Grid, a: &App, r: Area, p: &Pal, s: &crate::app::SendTo) {
    let show = s.items.len().min(4).min(r.h.saturating_sub(s.to.len() + 5).max(1));
    let mut y = r.y;
    for (i, it) in s.items.iter().take(show).enumerate() {
        let rest = s.items.len() - show;
        let text = if i + 1 == show && rest > 0 { format!("{} and {}", clip_name(&it.name, r.w.saturating_sub(32)), many(rest, "more", "more")) } else { clip_name(&it.name, r.w.saturating_sub(14)) };
        g.text(r.x, y, r.w, &text, p.ink, false);
        if i == 0 { g.right(r.right(), y, &sum(&s.items), p.soft, false) }
        y += 1;
    }
    y += 1;
    let rows = r.end().saturating_sub(y + 3).max(1); let from = window(s.at.min(s.to.len().saturating_sub(1)), s.to.len(), rows);
    for (i, (n, yes)) in s.to.iter().enumerate().skip(from).take(rows) { if i == s.at { strip(g, r, y, p) } g.put(r.x, y, if *yes { '●' } else { '○' }, if *yes { p.flow } else { p.soft }, None, false); g.text(r.x + 2, y, r.w.saturating_sub(4), n, if *yes { p.ink } else { p.soft }, i == s.at); y += 1 }
    more(g, r.right(), y, from, rows, s.to.len(), p.soft);
    y += 1;
    let on = s.at == s.to.len();
    if on { strip(g, r, y, p) }
    let e = g.text(r.x, y, 8, "Note", p.soft, false);
    s.note.draw(g, e + 2, y, r.w.saturating_sub(e + 2 - r.x), "Anything they should know", on, p.ink, p.soft, p.flow);
    if a.room.padding && y + 2 < r.end() { say(g, r.x, y + 2, r.w, r.end(), "The size is padded, so nobody watching the line learns it.", p.soft); }
}

fn take(g: &mut Grid, a: &App, r: Area, p: &Pal, id: &str) {
    let Some(l) = a.load(id) else { return };
    let e = g.text(r.x, r.y, r.w / 2, &l.from, p.ink, true); g.text(e + 1, r.y, r.w, "wants to send you", p.soft, false);
    g.text(r.x, r.y + 1, r.w.saturating_sub(12), &clip_name(&l.name, r.w.saturating_sub(12)), p.need, true); g.right(r.right(), r.y + 1, &size(l.size), p.ink, false);
    let mut y = r.y + 2;
    if !l.note.is_empty() { y = say(g, r.x, y, r.w, r.end().saturating_sub(4), &format!("“{}”", clip(&tidy(&l.note), r.w * 2)), p.ink) }
    y += 1;
    let show = l.files.len().min(8).min(r.end().saturating_sub(y + 8));
    if l.count > 1 { for (i, f) in l.files.iter().take(show).enumerate() { if i + 1 == show && l.count > show { g.text(r.x, y, r.w, &format!("and {} more", l.count - show + 1), p.soft, false); } else { g.text(r.x, y, r.w, &clip_name(&f.0, r.w.saturating_sub(12)), p.soft, false); g.right(r.right(), y, &size(f.1), p.soft, false) } y += 1 } y += 1 }
    let e = g.text(r.x, y, 12, "Save it in", p.soft, false);
    let dir = a.folder.display().to_string(); let max = r.w.saturating_sub(e + 1 - r.x);
    let dir = if width(&dir) > max { format!("…{}", crate::text::tail(&dir, max.saturating_sub(1))) } else { dir };
    g.text(e + 1, y, max, &dir, p.ink, true);
    let free = if a.demo { Some(48_000_000_000) } else { sys::free_space(&a.folder) };
    if let Some(free) = free { if free < l.size { say(g, r.x, y + 1, r.w, r.end(), &format!("That disk has {} free, which isn’t enough. Press f for another folder.", size(free)), p.need); } else { g.text(r.x, y + 1, r.w, &format!("{} free there", size(free)), p.soft, false); } }
    // What happens to it if the power goes.
    let how = if a.straight { "Straight into the folder. Anyone at this computer can see it arrive, and after a crash it can carry on." } else { "Locked until each file is all here. After a crash nobody can read what’s left, and it starts again." };
    if y + 3 < r.end() { say(g, r.x, y + 3, r.w, r.end(), how, p.soft); }
}

fn invite(g: &mut Grid, a: &App, r: Area, p: &Pal, at: usize) {
    let v = a.invited();
    let at = at.min(v.len() - 1);
    let link = a.link_for(&v[at]);
    // The link itself, in full and from the very edge, so it can be selected with the mouse in one go.
    let w = g.w;
    let tall = link.as_ref().map_or(0, |l| l.len().div_ceil(w)) + 2;
    let mut y = r.y;
    let hint = match a.room.link {
        Link::Open => "Each person has a link of their own. It works once.",
        Link::Opening => "Making the address. This takes a few seconds.",
        Link::Shut => "The link is shut, so nobody new can come in. Press l to open it again.",
        Link::Failed => "The link couldn’t be opened. Press l to try again.",
    };
    y = say(g, r.x, y, r.w, r.end(), hint, if a.room.link == Link::Failed { p.need } else { p.soft });
    if a.room.link == Link::Failed && !a.room.link_error.is_empty() { y = say(g, r.x, y, r.w, r.end(), &a.room.link_error, p.soft) }
    y += 1;
    if v.len() == 1 { y = say(g, r.x, y, r.w, r.end(), "Nobody is on the list yet. Press a to add someone.", p.ink) + 1 }
    let rows = r.end().saturating_sub(y + tall + 1).max(1); let from = window(at, v.len(), rows);
    a.page.set(rows);
    for (i, who) in v.iter().enumerate().skip(from).take(rows) {
        if i == at { strip(g, r, y, p) }
        if who.is_empty() { g.text(r.x, y, r.w, "Anyone else on the list", if i == at { p.ink } else { p.soft }, i == at); if r.w > 66 { g.right(r.right(), y, "one link for everybody, they choose their name", p.soft, false) } y += 1; continue }
        let here = a.room.people.iter().any(|q| &q.name == who && q.id.is_some());
        g.text(r.x, y, r.w.saturating_sub(20), who, if here { p.soft } else { p.ink }, i == at);
        g.right(r.right(), y, if here { "here" } else { "not here yet" }, p.soft, false); y += 1;
    }
    more(g, r.right(), y, from, rows, v.len(), p.soft);
    if let Some(l) = link {
        let top = r.end().saturating_sub(tall - 2);
        g.text(r.x, top - 1, r.w, &if v[at].is_empty() { "For anyone, also after “pump-wagon”:".into() } else { format!("For {}, also after “pump-wagon”:", clip(&v[at], 30)) }, p.soft, false);
        for (i, part) in l.as_bytes().chunks(w).enumerate() { if top + i >= g.h { break } g.fill(0, top + i, w, 1, p.bg); g.text(0, top + i, w, &String::from_utf8_lossy(part), p.other, false); if i > 0 { g.runs_on[top + i] = true } }
    }
}

/// Chat, newest at the bottom, with the field under it.
pub fn chat(g: &mut Grid, a: &App, r: Area, p: &Pal, live: bool) {
    let wagon = p.card != p.bg || a.look == Look::Wagon;
    let end = r.end().saturating_sub(2);
    let mut lines: Vec<(String, Rgb, bool)> = Vec::new();
    let mut last = "";
    // Only as many as could be on screen: fold from the newest back.
    let need = r.h + a.up;
    for l in a.room.chat.iter().rev() {
        if lines.len() > need { break }
        let who = a.room.people.iter().filter(|p| !p.me).position(|p| p.name == l.who);
        let c = match who { Some(i) if wagon => p.people[i % 12], _ if l.me && wagon => p.need, _ => p.soft };
        if !last.is_empty() { lines.push((String::new(), p.soft, false)) }
        for s in wrap(&l.text, r.w).into_iter().rev() { lines.push((s, p.ink, false)) }
        lines.push((if l.me { "you".into() } else { l.who.clone() }, c, wagon)); last = &l.who;
    }
    if lines.is_empty() { say(g, r.x, r.y, r.w, end, if a.others().any(|p| p.id.is_some()) { "Nothing said yet. Press c to say something." } else { "Nobody to talk to yet." }, p.soft); }
    lines.reverse();
    let rows = end.saturating_sub(r.y);
    a.page.set(rows.max(1));
    let up = a.up.min(lines.len().saturating_sub(rows));
    let from = lines.len().saturating_sub(rows + up);
    for (i, (s, c, b)) in lines.iter().skip(from).take(rows).enumerate() { g.text(r.x, r.y + i, r.w, s, *c, *b); }
    g.line(r.x, end, r.w, p.faint);
    if up > 0 { g.right(r.right(), end, " newer below ", p.soft, false) }
    a.chat.draw(g, r.x, end + 1, r.w, "Say something", live, p.ink, p.soft, p.flow);
}

fn people(g: &mut Grid, a: &App, r: Area, p: &Pal, at: usize, edit: Option<&crate::field::Field>) {
    let v: Vec<&Person> = a.others().chain(a.room.people.iter().filter(|p| p.me)).collect();
    let mut y = r.y;
    let gap = if r.h >= v.len() * 2 + 3 { 2 } else { 1 };
    let rows = (r.h.saturating_sub(2) / gap).max(1); let from = window(at, v.len(), rows);
    a.page.set(rows);
    for (i, who) in v.iter().enumerate().skip(from).take(rows) {
        if i == at { strip(g, r, y, p) }
        let mut notes = Vec::new();
        if who.me { notes.push("you") } if who.host { notes.push("opened the room") } if who.checked && !who.me { notes.push("checked") } if who.hides { notes.push("address hidden") }
        let s = standing(who); if !who.me && !notes.contains(&s) { notes.push(s) }
        let notes = notes.join(", "); let nw = r.w.saturating_sub(width(&notes) + 2);
        match edit { Some(f) if i == at => f.draw(g, r.x, y, nw.min(44), "A name", true, p.ink, p.soft, p.flow), _ => { g.text(r.x, y, nw, &who.name, if who.id.is_some() { p.ink } else { p.soft }, i == at); } }
        g.right(r.right(), y, &notes, p.soft, false);
        y += gap;
    }
    more(g, r.right(), y, from, rows, v.len(), p.soft);
    if v.len() == 1 { say(g, r.x, y + 1, r.w, r.end(), if a.room.host { "Nobody else yet. Press esc, then i to invite someone." } else { "Nobody else is here." }, p.soft); }
}

fn detail(g: &mut Grid, a: &App, r: Area, p: &Pal, id: &str, top: usize) {
    let Some(l) = a.load(id) else { return };
    let s = a.shown(l);
    let mut y = say(g, r.x, r.y, r.w, r.end().min(r.y + 3), &l.name, p.ink);
    let (st, bad) = (state(l), l.state == State::Failed);
    let line = if l.state == State::Moving { format!("{} MB/s{}", speed(s.speed), s.left.map(|s| format!(", {} left", left(s))).unwrap_or_default()) } else if l.state == State::Waiting && l.incoming { "Waiting for someone who has the rest. What’s here is kept.".into() } else if l.state == State::Done { "Done, every piece checked.".into() } else if bad { l.trouble.clone() } else { let mut c = st.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() };
    g.text(r.x, y, r.w.saturating_sub(6), &line, if bad { p.need } else { p.soft }, false); g.right(r.right(), y, &percent(s.done), p.ink, true);
    y += 1; thin(g, r.x, y, r.w, s.done, if l.state == State::Done { mix(p.flow, p.bg, 0.55) } else { p.flow }, p.faint); y += 2;
    if !l.note.is_empty() { y = say(g, r.x, y, r.w, r.end(), &format!("“{}”", tidy(&l.note)), p.ink) + 1 }
    // One list: who, then what.
    let mut rows: Vec<(String, String, bool)> = Vec::new();
    if l.incoming { rows.push(("From".into(), l.from.clone(), false)); if !l.place.is_empty() { rows.push(("Saved in".into(), l.place.clone(), false)) } }
    else { for t in &l.to { let f = if l.size == 0 { 1.0 } else { t.done as f32 / l.size as f32 }; rows.push((t.name.clone(), match t.state { State::Moving => format!("{:>4}   {:>5} MB/s", percent(f), speed(t.speed)), State::Offered => "no answer yet".into(), State::Refused => "said no".into(), State::Waiting => "not here".into(), State::Done => "has it all".into(), State::Paused => "paused".into(), State::Stopped => "stopped".into(), State::Failed => "failed".into(), _ => "getting ready".into() }, false)) } }
    if l.padded { rows.push(("Padded".into(), "onlookers can’t learn the size".into(), false)) }
    rows.push((String::new(), String::new(), false));
    rows.extend(l.files.iter().map(|f| (f.0.clone(), size(f.1), true)));
    if l.count > l.files.len() { rows.push((format!("and {} more", l.count - l.files.len()), String::new(), true)) }
    let n = r.end().saturating_sub(y); let from = top.min(rows.len().saturating_sub(n));
    a.page.set(n.max(1));
    for (i, (k, v, file)) in rows.iter().skip(from).take(n).enumerate() { let vw = width(v).min(r.w * 2 / 3); let e = r.w.saturating_sub(vw + 2); g.text(r.x, y + i, e, &if *file { clip_name(k, e) } else { clip(k, e) }, if *file { p.ink } else { p.soft }, false); g.right(r.right(), y + i, &if *file { v.clone() } else { clip_name(v, vw) }, p.soft, false) }
    more(g, r.right(), y - 1, from, n, rows.len(), p.soft);
}

fn options(g: &mut Grid, a: &App, r: Area, p: &Pal, at: usize, edit: Option<&crate::field::Field>) {
    let all = a.options(); let gap = if r.h >= all.len() * 2 { 2 } else { 1 };
    let rows = r.h / gap; let from = window(at, all.len(), rows);
    let col = r.x + 24; let yes = |b: bool| if b { ("on".to_string(), true) } else { ("off".to_string(), false) };
    for (i, o) in all.iter().enumerate().skip(from).take(rows) {
        let y = r.y + (i - from) * gap;
        if i == at { strip(g, r, y, p) }
        let (label, (value, on), more) = match o {
            Opt::Limit => ("Upload limit", a.room.limit.map_or(("none".into(), false), |l| (format!("{} MB/s", l as f64 / 1e6), true)), "for everything you send"),
            Opt::WhenDone => ("Close when done", yes(a.room.when_done), "w does the same"),
            Opt::Padding => ("Pad the size", yes(a.room.padding), "so onlookers can’t learn it"),
            Opt::Check => ("Check people", yes(a.room.checking), "they read you a code first"),
            Opt::Stealth => ("Stealth", yes(a.is_stealth()), "silent, and Esc twice hides the screen"),
            Opt::Look => ("Graphics", (if a.look == Look::Wagon { "wagon" } else { "quiet" }.into(), true), "g does the same"),
            Opt::Theme => ("Theme", (a.themes[a.theme].name.clone(), true), "p does the same"),
            Opt::Bell => ("Bell", yes(a.bell && !a.is_stealth()), "once, when someone’s at the door"),
        };
        g.text(r.x, y, 22, label, p.ink, i == at);
        match edit { Some(f) if i == at => f.draw(g, col, y, r.w.saturating_sub(24), "Megabytes a second, or empty for no limit", true, p.ink, p.soft, p.flow),
            _ => { let e = g.text(col, y, 16, &value, if on { p.ink } else { p.soft }, false); let x = (col + 16).max(e + 2); g.text(x, y, (r.x + r.w).saturating_sub(x), more, p.soft, false); } }
    }
}

fn all_keys(g: &mut Grid, a: &App, r: Area, p: &Pal, top: usize) {
    const ALL: [(&str, &str); 28] = [
        ("", "In the room"), ("s", "send files or folders. Dropping them on the window works too"), ("a", "ask someone for a file"), ("↑ ↓", "choose a row"), ("enter", "take what’s offered, or see all about it"), ("space", "pause, and carry on"), ("d", "stop it"), ("y  n", "answer the strip at the top"),
        ("c", "chat"), ("tab", "people: rename, remove, send to one"), ("i", "invite: a link for each person"), ("l", "shut the link, or open it again"), ("w", "close Pump Wagon by itself once everything has arrived"), ("o", "options: limit, padding, checking, stealth"), ("Q", "end the room for everyone, or leave it"),
        ("", "Anywhere"), ("g", "graphics: Quiet or Wagon"), ("p", "next theme"), ("x", "stealth. When it’s on: hide the screen"), ("esc esc", "in stealth: blank the screen, and bring it back"), ("ctrl+c", "leave. Twice leaves without asking"), ("? F1", "this list"),
        ("", "While typing"), ("ctrl+j", "a new line in chat"), ("ctrl+u", "clear up to the cursor"), ("ctrl+w", "remove a word"), ("", "Good to know"), ("", "Links pasted here stay out of your shell’s history. Links typed after “pump-wagon” don’t."),
    ];
    let mut rows: Vec<(String, String, u8)> = Vec::new();
    for (i, (k, s)) in ALL.iter().enumerate() {
        if k.is_empty() && i != ALL.len() - 1 { if i > 0 { rows.push(Default::default()) } rows.push((String::new(), s.to_string(), 1)); continue }
        let w = r.w.saturating_sub(if k.is_empty() { 0 } else { 11 });
        for (j, l) in wrap(s, w).into_iter().enumerate() { rows.push((if j == 0 { k.to_string() } else { String::new() }, l, if k.is_empty() { 2 } else { 0 })) }
    }
    // Two columns when there's room for them.
    let half = rows.iter().position(|r| r.2 == 1 && r.1 == "Anywhere").unwrap_or(0);
    let mut put = |x: usize, y: usize, (k, s, kind): &(String, String, u8), w: usize| match kind { 1 => { g.text(x, y, w, s, p.ink, true); } 2 => { g.text(x, y, w, s, p.soft, false); } _ => { g.text(x, y, 10, k, p.ink, false); g.text(x + 11, y, w.saturating_sub(11), s, p.soft, false); } };
    if r.w >= 132 { for (i, l) in rows.iter().enumerate() { let (x, y) = if i < half { (r.x, i) } else { (r.x + r.w / 2 + 1, i - half) }; if y < r.h { put(x, r.y + y, l, r.w / 2 - 2) } } return }
    let from = top.min(rows.len().saturating_sub(r.h));
    a.page.set(r.h);
    for (i, l) in rows.iter().skip(from).take(r.h).enumerate() { put(r.x, r.y + i, l, r.w) }
    more(g, r.right(), r.y, from, r.h, rows.len(), p.soft);
}

/// One row of the list of files as words: arrow, name, whom, then what stands where the numbers go.
pub struct Line<'a> { pub arrow: &'static str, pub name: &'a str, pub whom: String, pub size: String, pub state: &'static str, pub hot: bool, pub speed: String, pub left: String, pub done: Option<f32>, pub over: bool, pub padded: bool }

impl Line<'_> {
    /// Says it's padded only when there's room for the whole word.
    pub fn put_whom(&self, g: &mut Grid, x: usize, y: usize, max: usize, c: Rgb) { let e = g.text(x, y, max, &self.whom, c, false); if self.padded && e + 8 <= x + max { g.text(e, y, 8, ", padded", c, false); } }
}

pub fn line<'a>(a: &'a App, r: Row) -> Line<'a> {
    match r {
        Row::Ask(i) => { let k = &a.room.asks[i]; Line { arrow: "?", name: &k.note, whom: if k.mine { format!("asked of {}", k.who) } else { format!("wanted by {}", k.who) }, size: String::new(), state: if k.refused { "they said no" } else if k.mine { "no answer yet" } else { "for you" }, hot: !k.mine, speed: String::new(), left: String::new(), done: None, over: k.refused, padded: false } }
        Row::Load(i) => {
            let l = &a.room.loads[i]; let s = a.shown(l); let live = l.state == State::Moving && l.speed > 0.0;
            let whom = if l.state == State::Failed && !l.trouble.is_empty() { l.trouble.clone() } else { whom(a, l, 30) };
            Line { arrow: if l.incoming { "↓" } else { "↑" }, name: &l.name, whom, size: size(l.size), state: if l.state == State::Moving && !live { "starting" } else { state(l) }, hot: l.state == State::Failed || (l.incoming && l.state == State::Offered), speed: if live { speed(s.speed) } else { String::new() }, left: if live { s.left.map(left).unwrap_or_default() } else { String::new() }, done: (moving(l.state) || part(l) > 0.0).then_some(s.done), over: !moving(l.state) && l.state != State::Offered, padded: l.padded }
        }
    }
}
