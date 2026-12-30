#![deny(unsafe_code)]
//! Pump Wagon: File Hole in a terminal. A full member of the same rooms as the browser pages.
mod app; mod big; mod cells; mod demo; mod field; mod keys; mod paint; mod picker; mod quiet; mod scene; mod sys; #[cfg(test)] mod tests; mod text; mod theme; mod view; mod wagon; mod widths;
use app::{App, Effect, Look, Screen};
use hole_core::{Helper, Through};
use cells::{Colours, Grid};
use keys::Input;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "\
Pump Wagon: File Hole in a terminal, by Chode Industries

  pump-wagon                 open a room, or join one (paste links inside)
  --link-stdin               read a room link from standard input instead of command-line arguments

  --look quiet|wagon         how it looks. g switches while it runs
  --theme NAME or FILE       a theme by name, or an .ini file. p steps through them
  --list-themes              what there is to choose from
  --colours true|256|16|none if the guess is wrong. NO_COLOR works too
  --relay ADDRESS            open rooms on this relay instead of on this computer, such as
                             https://relay.example.com (or set FILE_HOLE_RELAY). Joining needs nothing
  --tor                      find each other through Tor, which is built in (slower to start)
@TEMPORARY@  --quiet-bell               no sound when someone's at the door
  --demo                     a room full of invented people
  --tui-shot PATH            write one picture as text and stop
  --tui-size WxH             its size (default 140x42)
  --ansi                     with colours
  --screen NAME              which screen (see --list-screens). With --demo: room-crowd, room-odd or room-empty
  -h, --help   -V, --version

Nothing is ever written to disk except the files you receive.

Use it at your own risk. It comes as it is, with no warranty, and nobody who made it is responsible for what
you send or receive with it, or for any loss or damage. Only take files from people you trust.
";

/// Words that mean this process is the Go part, not the screen.
#[cfg(go_inside)]
const GO: [&str; 2] = ["serve-for-wagon", "run-temporary-address"];

struct Args { look: Look, theme: Option<String>, colours: Option<Colours>, bell: bool, demo: bool, shot: Option<PathBuf>, size: (usize, usize), ansi: bool, screen: String, link: Option<String>, list: bool, bench: bool, relay: Option<String>, temporary: bool, tor: bool }

fn args() -> Result<Args, String> {
    let mut a = Args { look: Look::Quiet, theme: None, colours: None, bell: true, demo: false, shot: None, size: (140, 42), ansi: false, screen: "room".into(), link: None, list: false, bench: false, relay: None, temporary: false, tor: false };
    let mut v = std::env::args_os().skip(1).map(|s| s.to_string_lossy().into_owned());
    while let Some(s) = v.next() {
        let mut next = || v.next().ok_or(format!("{s} needs something after it. See --help."));
        match s.as_str() {
            "-h" | "--help" => { say(&HELP.replace("@TEMPORARY@", if away().is_some() { "  --temporary-address        open rooms at a temporary Cloudflare address\n" } else { "" })); std::process::exit(0) }
            "-V" | "--version" => { say(concat!("Pump Wagon ", env!("CARGO_PKG_VERSION"), "\n")); std::process::exit(0) }
            "--list-screens" => { say(&(shots::NAMES.join("\n") + "\n")); std::process::exit(0) }
            "--look" => a.look = match next()?.as_str() { "quiet" => Look::Quiet, "wagon" => Look::Wagon, _ => return Err("--look takes quiet or wagon.".into()) },
            "--theme" => a.theme = Some(next()?),
            "--colours" | "--colors" => a.colours = Some(match next()?.as_str() { "true" => Colours::True, "256" => Colours::Many, "16" => Colours::Few, "none" => Colours::None, _ => return Err("--colours takes true, 256, 16 or none.".into()) }),
            "--quiet-bell" => a.bell = false,
            "--relay" => a.relay = Some(next()?),
            "--tor" => a.tor = true,
            "--temporary-address" => a.temporary = true,
            "--link-stdin" => {
                use std::io::Read;
                let mut buf = String::new();
                let _ = std::io::stdin().take(4096).read_to_string(&mut buf);
                let found = app::find_link(&buf);
                hole_core::wipe_str(&mut buf);
                a.link = Some(found.ok_or("No valid room link found on standard input.")?);
            }
            "--demo" => a.demo = true,
            "--tui-shot" => a.shot = Some(PathBuf::from(next()?)),
            "--tui-size" => a.size = next()?.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).filter(|(w, h)| (20..=500).contains(w) && (8..=200).contains(h)).ok_or("--tui-size takes a size like 140x42.")?,
            "--ansi" => a.ansi = true,
            "--screen" => a.screen = next()?,
            "--list-themes" => a.list = true,
            "--bench" => a.bench = true,
            _ if s.starts_with('-') => return Err("There’s no such option. See --help.".into()),
            _ if s.contains("#k=") || app::find_link(&s).is_some() => return Err("For safety, room links with #k= aren’t accepted on the command line (other processes and shell history can read them). Start pump-wagon and paste the link inside, or pass --link-stdin.".into()),
            _ => return Err("There’s no such option. See --help.".into()),
        }
    }
    Ok(a)
}

/// Prints, and doesn't mind if whoever was reading has stopped.
fn say(s: &str) { use std::io::Write; let _ = std::io::stdout().write_all(s.as_bytes()); }

/// What the terminal can show. Asking it would be better, but not every terminal answers.
fn guess() -> Colours {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let term = var("TERM");
    if !var("NO_COLOR").is_empty() || term == "dumb" { return Colours::None }
    if cfg!(windows) || matches!(var("COLORTERM").as_str(), "truecolor" | "24bit") || term.contains("direct") || term.contains("kitty") || term.contains("ghostty") || term.contains("alacritty") { return Colours::True }
    if term.contains("256") { return Colours::Many }
    Colours::Few
}

/// Where people meet us when we open a room: right here, unless a relay or a temporary address was asked for.
fn through(relay: Option<String>, temporary: bool) -> Result<Through, String> {
    if temporary { return away().ok_or("This copy of Pump Wagon can’t make a temporary address: the part for that isn’t in it.".into()) }
    Ok(relay.or_else(|| std::env::var("FILE_HOLE_RELAY").ok()).filter(|r| !r.trim().is_empty()).map_or(Through::Here, Through::Relay))
}
/// A temporary address, made by the Go part if there is one: inside this program, or a test build named by HOLE_HELPER.
fn away() -> Option<Through> { helper().map(|(exe, args)| Through::Helper(Helper { exe, args, env: Vec::new() })) }
fn helper() -> Option<(PathBuf, Vec<String>)> {
    let args = vec!["serve-for-wagon".to_string()];
    if cfg!(go_inside) { return Some((std::env::current_exe().ok()?, args)) }
    std::env::var_os("HOLE_HELPER").map(PathBuf::from).filter(|p| p.is_file()).map(|p| (p, args))
}

pub fn draw(a: &App, w: usize, h: usize) -> Grid {
    // Under this there's no room for a sentence, only for saying so.
    if w < 60 || h < 16 {
        let p = a.pal(Look::Quiet);
        let mut g = Grid::new(w, h, p.bg);
        if !a.hidden { for (i, l) in text::wrap("Please make this window bigger: 80 by 24 or more.", w.saturating_sub(2)).iter().enumerate() { g.text(1, i, w, l, p.ink, false); } }
        return g;
    }
    if shown_look(a, w, h) == Look::Wagon { wagon::frame(a, w, h) } else { quiet::frame(a, w, h) }
}
fn shown_look(a: &App, w: usize, h: usize) -> Look { if a.look == Look::Wagon && a.pictures && w >= wagon::LEAST.0 && h >= wagon::LEAST.1 { Look::Wagon } else { Look::Quiet } }

fn main() -> ExitCode {
    #[cfg(go_inside)]
    if std::env::args_os().nth(1).is_some_and(|a| GO.iter().any(|g| a == *g)) { return ExitCode::from(sys::go_main() as u8) }
    match run() { Ok(()) => ExitCode::SUCCESS, Err(e) => { eprintln!("{e}"); ExitCode::FAILURE } }
}

fn run() -> Result<(), String> {
    let a = args()?;
    let picture = a.shot.is_some() || a.bench;
    // Pictures come out the same everywhere, so they don't read the themes folder unless one is named.
    let dir = if picture && a.theme.is_none() { None } else { theme::folder() };
    let (themes, theme) = theme::load(dir.as_deref(), a.theme.as_deref())?;
    if a.list { say(&themes.iter().map(|t| format!("{:<16} {}\n", t.id, t.name)).collect::<String>()); return Ok(()) }
    let mut app = App::new(themes, theme, a.look);
    if let Some(path) = &a.shot {
        shots::set(&mut app, &a.screen)?;
        let g = draw(&app, a.size.0, a.size.1);
        let mut s = String::new();
        if a.ansi { g.ansi(None, false, a.colours.unwrap_or(Colours::True), &mut s) } else { s = g.plain() }
        return std::fs::write(path, s).map_err(|_| "The picture couldn’t be written there.".into());
    }
    if a.bench { return bench(app, &a) }
    let colours = a.colours.unwrap_or_else(guess);
    app.pictures = matches!(colours, Colours::True | Colours::Many);
    (app.bell, app.demo, app.through, app.away, app.tor) = (a.bell, a.demo, Some(through(a.relay, a.temporary)?), away(), a.tor);
    if let Some(d) = sys::downloads() { app.folder = d }
    if a.demo { app.attach(match a.screen.as_str() { "room-crowd" => demo::Sim::crowd(12, 50), "room-odd" => demo::Sim::odd(), "room-empty" => demo::Sim::alone(), _ => demo::Sim::busy() }.run()) }
    if let Some(l) = a.link { app.link = field::Field::new(&l, 600, false); app.join() }
    live(app, colours)
}

fn live(mut app: App, colours: Colours) -> Result<(), String> {
    let mut term = sys::Terminal::enter()?;
    // For check/terminal.py: does the terminal come back after a panic? The message mustn't show what's in it.
    #[cfg(debug_assertions)]
    if std::env::var_os("PUMP_WAGON_PANIC").is_some() { app.tick(0.5); panic!("Comrade Turnip") }
    let t0 = Instant::now();
    let (mut old, mut title): (Option<Grid>, &str) = (None, "");
    let mut input = Vec::new();
    let (mut fresh, mut drawn) = (true, Instant::now());
    let mut out = String::new();
    // How long the last frame took to go out: a slow line gets fewer of them.
    let mut slow = Duration::ZERO;
    let mut copied_link = false;
    loop {
        fresh |= app.tick(t0.elapsed().as_secs_f32());
        let (w, h) = term.size();
        let look = shown_look(&app, w, h);
        // The picture breathes a little even when nothing moves.
        if look == Look::Wagon && !app.hidden && drawn.elapsed() > Duration::from_millis(500) { fresh = true }
        let rest = Duration::from_millis(app.rest(look) as u64).max(slow * 2);
        let ready = drawn.elapsed() + Duration::from_millis(4) >= rest || !input.is_empty();
        input.clear();
        out.clear();
        let want = if app.is_stealth() { "Untitled" } else { "Pump Wagon" };
        if want != title { title = want; out.push_str(&format!("\x1b]0;{want}\x07")) }
        for e in app.effects.drain(..).collect::<Vec<_>>() {
            match e {
                Effect::Bell => out.push('\x07'),
                Effect::Copy(s) => { copied_link = true; let sure = sys::copy(&s); if !sure { out.push_str(&format!("\x1b]52;c;{}\x07", base64(s.as_bytes()))) } app.say(if sure { "Copied." } else { "Copied, if your terminal allows it. If not, select the link with the mouse." }); fresh = true }
                Effect::ClearClipboard => if copied_link { copied_link = false; sys::clear_clipboard() }
            }
        }
        if fresh && ready {
            let g = draw(&app, w, h);
            let from = out.len();
            g.ansi(old.as_ref(), true, colours, &mut out);
            if out.len() > from { out.insert_str(from, "\x1b[?2026h"); out.push_str("\x1b[?2026l") }
            (old, fresh, drawn) = (Some(g), false, Instant::now());
        }
        if !out.is_empty() { let t = Instant::now(); term.write(&out); slow = t.elapsed() }
        if app.quit || app.closing.is_some_and(|t| app.now >= t || matches!(app.top(), Screen::Over { .. })) { break }
        let wait = if fresh { rest.saturating_sub(drawn.elapsed()).as_millis() as u32 } else { app.rest(look) };
        term.wait(wait.clamp(1, 120), &mut input);
        if !input.is_empty() { fresh = true }
        for i in input.iter().cloned() { if i == Input::Resize { old = None; } app.input(i) }
    }
    if copied_link { sys::clear_clipboard() }
    drop(app);
    drop(term);
    hole_core::finish();
    sys::closing_done();
    Ok(())
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3).flat_map(|c| { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32; (0..4).map(move |i| if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }) }).collect()
}

/// How long a frame takes to draw and how much it sends.
fn bench(mut app: App, a: &Args) -> Result<(), String> {
    shots::set(&mut app, &a.screen)?;
    let (mut old, mut bytes, mut o) = (draw(&app, a.size.0, a.size.1), 0, String::new());
    let t = Instant::now();
    for i in 1..=300 {
        app.now = 6.0 + i as f32 / 30.0;
        for f in app.motion.flow.values_mut() { *f += 0.06 }
        let g = draw(&app, a.size.0, a.size.1);
        o.clear(); g.ansi(Some(&old), true, Colours::True, &mut o);
        bytes += o.len(); old = g;
    }
    println!("{:.2} ms a frame, {:.1} KB a frame", t.elapsed().as_secs_f32() * 1000.0 / 300.0, bytes as f32 / 300e3);
    Ok(())
}

/// Every screen, set up with invented data, for pictures and for the tests.
mod shots {
    use super::*;
    use crate::app::{Act, Llama, SendTo};
    use crate::demo::Sim;
    use crate::field::Field;
    use crate::keys::Key;
    use crate::picker::{Item, Picker};
    use hole_core::api::*;

    pub const NAMES: [&str; 34] = ["start", "join", "stealth", "names", "names-edit", "opening", "connecting", "pick", "pick-own", "door", "room", "room-alone", "room-empty", "room-crowd", "room-full", "room-odd", "room-guest", "chat", "typing", "files", "folder", "send", "take", "ask", "invite", "invite-shut", "add", "people", "detail", "options", "sure", "keys", "over", "hidden"];

    /// Gives back what the screen will send, for the tests.
    pub fn set(a: &mut App, name: &str) -> Result<std::sync::mpsc::Receiver<Do>, String> {
        let (act, sent) = std::sync::mpsc::channel();
        a.demo = true;
        a.folder = PathBuf::from(if cfg!(windows) { "C:\\Users\\you\\Downloads" } else { "/home/you/Downloads" });
        let live = |a: &mut App, s: Sim| {
            let (_, events) = std::sync::mpsc::channel();
            let r = s.still();
            a.attach(Handle { room: std::sync::Arc::new(std::sync::Mutex::new(r)), act: act.clone(), events });
            a.tick(5.0); a.tick(6.0);
            past(a);
        };
        match name {
            "start" | "join" | "stealth" => { let at = ["start", "join", "", "stealth"].iter().position(|n| *n == name).unwrap_or(0); a.stealth = at == 3; a.screens = vec![Screen::Start { at }] }
            "names" | "names-edit" => { a.names = vec!["Comrade Cabbage-Soup".into(), "Comrade Turnip".into(), "Comrade Radish".into(), "Comrade Zeppelin".into()]; a.screens.push(if name == "names" { Screen::Names { at: 6, edit: None } } else { Screen::Names { at: 1, edit: Some(Field::new("Baron von Toa", 40, false)) } }) }
            "over" => a.screens = vec![Screen::Over { why: "The host closed the room.".into() }],
            "opening" => a.screens = vec![Screen::Opening],
            "connecting" => live(a, Sim::with(Stage::Connecting)),
            "pick" | "pick-own" => { live(a, Sim::with(Stage::PickName(vec![("Comrade Cabbage-Soup".into(), true), ("Comrade Turnip".into(), false), ("Comrade Radish".into(), false), ("Comrade Zeppelin".into(), true)]))); a.pick = if name == "pick" { 1 } else { 4 }; a.own = Field::new("Comrade Teapot", 40, false) }
            "door" => live(a, Sim::with(Stage::AtTheDoor { name: "Comrade Radish".into(), code: "copper pancake 42".into() })),
            "room-alone" => { let mut s = Sim::alone(); s.room.people.truncate(1); live(a, s) }
            "room-empty" => live(a, Sim::alone()),
            "room-crowd" => live(a, Sim::crowd(12, 50)),
            "room-full" => live(a, Sim::crowd(12, 5)),
            "room-odd" => live(a, Sim::odd()),
            "room-guest" => { let mut s = Sim::busy(); s.room.host = false; s.room.knocks.clear(); s.room.people[0].host = false; s.room.people[1].host = true; let me = s.room.me.clone(); let mut l = s.room.loads[1].clone(); l.id = "o".into(); l.name = "marigold_mix_final.flac".into(); l.from = "Comrade Radish".into(); l.state = State::Offered; l.done = 0; l.to = vec![LoadTo { name: me, state: State::Offered, done: 0, speed: 0.0 }]; s.room.loads.push(l); live(a, s) }
            _ => {
                live(a, Sim::busy());
                let item = |n: &str, s: u64, folder| Item { path: PathBuf::from(n), name: n.into(), folder, size: s };
                match name {
                    "room" => {}
                    "typing" => { a.typing = true; a.chat = Field::new("the goat is not in the footage, the goat is the footage", 2000, true) }
                    "chat" => a.screens.push(Screen::Chat),
                    "files" | "folder" => { let mut p = Picker::made(PathBuf::from("/home/you/Videos"), vec![item("Lake 2026", 0, true), item("Unfinished", 0, true), item("Dave falls in.mov", 512_000_000, false), item("Dave falls in again.mov", 400_000_000, false), item("Goat, both takes.mov", 1_220_000_000, false), item("notes.txt", 1200, false), item("夏休みの動画.mov", 810_000_000, false)], name == "folder"); if name == "files" { for _ in 0..2 { p.key(Key::Down, 9); } p.key(Key::Char(' '), 9); p.key(Key::Char(' '), 9); a.screens.push(Screen::Files { p, to: None }) } else { a.screens.push(Screen::Folder { p }) } }
                    "send" => a.screens.push(Screen::Send(SendTo { items: vec![item("Dave falls in.mov", 512_000_000, false), item("Dave falls in again.mov", 400_000_000, false)], to: vec![("Comrade Turnip".into(), true), ("Comrade Radish".into(), false), ("Comrade Zeppelin".into(), true)], at: 0, note: Field::new("in this order please", 200, false) })),
                    "take" => { let l = &mut a.room.loads[1]; l.state = State::Offered; l.done = 0; l.note = "both takes, the second one is better".into(); let id = l.id.clone(); a.screens.push(Screen::Take { id }) }
                    "ask" => a.screens.push(Screen::Ask { at: 1, f: Field::new("", 200, false) }),
                    "invite" => { let r = a.live.as_ref().map(|h| h.room.clone()); if let Some(mut r) = r.as_ref().and_then(|r| r.lock().ok()) { r.link = Link::Open; let n = r.people.len() - 1; r.people[n].id = None } a.screens.push(Screen::Invite { at: 2 }) }
                    "invite-shut" => a.screens.push(Screen::Invite { at: 0 }),
                    "add" => a.screens.push(Screen::Add { f: Field::new("Comrade Teapot", 40, false) }),
                    "people" => a.screens.push(Screen::People { at: 1, edit: None }),
                    "detail" => { let id = a.room.loads[0].id.clone(); a.screens.push(Screen::Detail { id, top: 0 }) }
                    "options" => { a.room.limit = Some(20_000_000); a.screens.push(Screen::Options { at: 0, edit: None }) }
                    "sure" => a.ask(Act::End),
                    "keys" => a.screens.push(Screen::Keys { top: 0 }),
                    "hidden" => a.hidden = true,
                    _ => return Err("There’s no such screen. See --list-screens.".into()),
                }
            }
        }
        a.tick(6.0);
        if a.motion.llama != Llama::Gone { a.motion.llama = Llama::Waiting; a.motion.llama_x = scene::DOOR }
        Ok(sent)
    }

    /// A past to draw: speeds for the last 80 seconds.
    fn past(a: &mut App) {
        let r = &a.room;
        let now: Vec<(String, f32)> = r.people.iter().filter(|p| !p.me).map(|p| (p.name.clone(), ((p.up + p.down) / 1e6) as f32)).collect();
        let wave = |i: usize, k: usize| { let t = k as f32 * 0.5; 1.0 + 0.16 * (t * 0.35 + i as f32 * 2.0).sin() + 0.08 * (t * 0.9 + i as f32).sin() + 0.04 * (t * 2.3 + i as f32 * 3.0).sin() };
        for (i, (n, v)) in now.iter().enumerate() { a.motion.by.insert(n.clone(), (0..app::HISTORY).map(|k| v * wave(i, k)).collect()); a.motion.flow.insert(n.clone(), 1.3 + i as f32 * 0.4); }
        a.motion.hist = (0..app::HISTORY).map(|k| now.iter().enumerate().map(|(i, (_, v))| v * wave(i, k)).sum()).collect();
    }
}
