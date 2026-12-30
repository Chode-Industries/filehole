use crate::skin::{self, Hot, Mode, Show, Skin};
use crate::{demo, hum, look::*, scene::{Dig, Scene}};
use eframe::egui::{self, Align, Color32, Key, Layout, RichText, ScrollArea, TextEdit, Ui};
use hole_core::*;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

pub fn find_link(s: &str) -> Option<String> {
    s.split(|c: char| c.is_whitespace() || "<>\"'“”".contains(c)).find(|w| ["filehole:", "https://", "http://"].iter().any(|p| w.starts_with(p)) && w.contains("#k=")).map(|w| w.trim_end_matches(['.', ',', ')', '!']).to_string())
}

/// What came back from the system's own windows.
enum Picked { Send(Vec<PathBuf>), Folder(PathBuf), Skin(PathBuf) }
struct Sending { paths: Vec<PathBuf>, to: Vec<(String, bool)>, note: String }
#[derive(PartialEq)]
enum Front { Start, Names }

/// The skin that's on, and its picture on the screen.
struct Deck { skin: Skin, bytes: Vec<u8>, picture: Option<egui::TextureHandle> }

pub struct App {
    front: Front, link: String, names: Vec<String>, tor: bool, hide: bool, relay: String,
    live: Option<Handle>, starting: Option<Receiver<Result<Handle, String>>>, room: Room,
    say: Option<(Instant, String)>, noticed: u64,
    draft: String, newcomer: String, sending: Option<Sending>, folder: PathBuf, straight: bool,
    picks: (Sender<Picked>, Receiver<Picked>), picking: bool,
    asked_to_close: bool, leaving: Option<Instant>, finished: bool, demo: bool, copied: Option<String>,
    deck: Option<Deck>, favourites: Vec<Vec<u8>>, covers: Vec<Option<egui::TextureHandle>>, shelf: bool, volume: f32, speeds: Vec<f32>, ticked: Instant, tick: usize, dice: usize,
    stealth: bool, blank: bool, esc: Option<Instant>, asking: bool, to: Vec<String>, note: String, scene: Option<Scene>, badge: Option<egui::TextureHandle>, dug: Option<(String, Instant)>, worn: Paint,
}

impl App {
    pub fn new(link: Option<String>, demo: Option<String>) -> App {
        let mut a = App {
            front: Front::Start, link: link.unwrap_or_default(), names: vec![], tor: false, hide: false, relay: String::new(), live: None, starting: None, room: Room::default(),
            say: None, noticed: 0, draft: String::new(), newcomer: String::new(), sending: None, folder: downloads(), straight: false,
            picks: channel(), picking: false, asked_to_close: false, leaving: None, finished: false, demo: false, copied: None,
            deck: None, favourites: vec![], covers: vec![], shelf: false, volume: 1.0, speeds: vec![], ticked: Instant::now(), tick: 0, dice: std::process::id() as usize, stealth: false, blank: false, esc: None, asking: false, to: vec![], note: String::new(), scene: None, badge: None, dug: None, worn: OURS,
        };
        if demo.is_none() { a.favourites = skin::favourites(); a.covers = vec![None; a.favourites.len()]; if let Some(b) = skin::last() { a.dress(b, false) } }
        if let Some(d) = demo {
            a.demo = true;
            match d.as_str() { "start" => {} "skins" => a.shelf = true, "names" => a.fresh_names(), d => a.room = demo::room(d) }
            a.folder = "/home/you/Downloads".into();
        }
        a
    }

    /// Nothing that makes a sound, a picture or a mark on the disk.
    fn quiet(&self) -> bool { self.stealth || self.room.stealth }
    fn dress(&mut self, bytes: Vec<u8>, remember: bool) {
        match skin::read(&bytes) {
            Some(skin) => { if remember && !self.demo && !self.quiet() { skin::wear(Some(&bytes)) } self.deck = Some(Deck { skin, bytes, picture: None }) }
            None => self.tell("That file isn’t a classic skin, or it breaks a safety rule."),
        }
    }
    fn undress(&mut self) { self.deck = None; if !self.demo && !self.quiet() { skin::wear(None) } }
    fn starred(&self) -> Option<usize> { let d = self.deck.as_ref()?; self.favourites.iter().position(|f| *f == d.bytes) }
    /// The next favourite, `by` further on.
    fn turn(&mut self, by: usize) {
        let n = self.favourites.len();
        if n == 0 { return self.tell("Star a few skins first, and this goes through them.") }
        let at = self.starred().map_or(0, |k| (k + by) % n);
        self.dress(self.favourites[at].clone(), true);
    }

    fn inside(&self) -> bool { self.live.is_some() || (self.demo && self.room.stage_is_inside()) }
    fn act(&self, d: Do) { if let Some(h) = &self.live { let _ = h.act.send(d); } }
    fn tell(&mut self, s: impl Into<String>) { self.say = Some((Instant::now(), s.into())) }
    fn fresh_names(&mut self) { let me = random_name(&[]); let other = random_name(std::slice::from_ref(&me)); self.names = vec![me, other]; self.front = Front::Names }

    fn start(&mut self, how: Start, after: Vec<Do>) {
        let (tx, rx) = channel();
        self.starting = Some(rx);
        std::thread::spawn(move || {
            let r = start(how);
            if let Ok(h) = &r { for d in after { let _ = h.act.send(d); } }
            if let Err(gone) = tx.send(r) { if let Ok(h) = gone.0 { let _ = h.act.send(Do::Leave); } }
        });
    }
    fn join(&mut self) {
        let found = find_link(&self.link);
        match found {
            Some(link) => {
                wipe_str(&mut self.link);
                let after = if self.stealth { vec![Do::Stealth(true), Do::Padding(true)] } else { vec![] };
                self.start(Start::Join { link, hiding: self.hide || self.stealth, tor: self.tor }, after);
            }
            None => self.tell("That isn’t a room link. It starts with filehole: and comes from the person who opened the room."),
        }
    }
    fn open(&mut self) {
        let names: Vec<String> = self.names.iter().map(|n| n.trim().to_string()).collect();
        if names.iter().any(|n| n.is_empty()) { return self.tell("Everyone needs a name. Take the empty ones out, or press the dice.") }
        let mut low: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect(); low.sort(); low.dedup();
        if low.len() < names.len() { return self.tell("Two people have the same name.") }
        let through = if self.hide { if self.relay.trim().is_empty() { return self.tell("To hide your address, the room has to meet somewhere else. Type a relay’s address on the first screen, or turn hiding off.") } Through::Relay(self.relay.trim().into()) } else { Through::Here };
        self.start(Start::Host { me: names[0].clone(), people: names[1..].to_vec(), hiding: self.hide, stealth: self.stealth, through, tor: self.tor }, vec![Do::OpenLink]);
    }

    /// The system's own window for picking files. Not on this thread, which has a picture to draw.
    fn pick(&mut self, ctx: &egui::Context, what: &'static str) {
        if self.picking { return }
        self.picking = true;
        let (tx, ctx, at) = (self.picks.0.clone(), ctx.clone(), self.folder.clone());
        let ask = move || {
            let r = match what {
                "files" => rfd::FileDialog::new().set_title("Send files").pick_files().map(Picked::Send),
                "folder" => rfd::FileDialog::new().set_title("Send a folder").pick_folders().map(Picked::Send),
                "skin" => rfd::FileDialog::new().set_title("Open a skin").add_filter("Classic skins", &["wsz", "zip"]).pick_file().map(Picked::Skin),
                _ => rfd::FileDialog::new().set_title("Save in").set_directory(at).pick_folder().map(Picked::Folder),
            };
            let _ = tx.send(r.unwrap_or(Picked::Send(vec![])));
            ctx.request_repaint();
        };
        if cfg!(target_os = "macos") { ask() } else { std::thread::spawn(ask); }
    }

    fn send(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() { return }
        let others: Vec<&Person> = self.room.people.iter().filter(|p| !p.me).collect();
        if others.is_empty() { return self.tell("There’s nobody to send it to yet. Add someone first.") }
        if !self.to.is_empty() { let (to, note) = (self.to.clone(), std::mem::take(&mut self.note)); return self.act(Do::Send { paths, to, note }) }
        let one = others.len() == 1;
        let to = others.iter().map(|p| (p.name.clone(), one || p.id.is_some())).collect();
        self.sending = Some(Sending { paths, to, note: String::new() });
    }

    fn news(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.starting {
            match rx.try_recv() {
                Ok(Ok(h)) => { self.starting = None; self.live = Some(h); self.room = Room::default() }
                Ok(Err(e)) => { self.starting = None; self.tell(e) }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => { self.starting = None; self.tell("It couldn’t start.") }
                Err(_) => {}
            }
        }
        while let Ok(p) = self.picks.1.try_recv() { self.picking = false; match p { Picked::Send(v) => self.send(v), Picked::Folder(f) => self.folder = f, Picked::Skin(p) => match skin::open(&p) { Some(b) => self.dress(b, true), None => self.tell("That file is too big to be a classic skin.") } } }
        let mut events = vec![];
        if let Some(h) = &self.live {
            while let Ok(e) = h.events.try_recv() { events.push(e) }
            if let Ok(r) = h.room.lock() { self.room = r.clone() }
        }
        if events.iter().any(|e| matches!(e, Event::SomeoneAtTheDoor)) && !self.quiet() { hum::door() }
        for e in events {
            match e {
                Event::SomeoneAtTheDoor | Event::Offered(_) => ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational)),
                Event::Arrived(id) => if let Some(n) = self.room.loads.iter().find(|l| l.id == id).map(|l| l.name.clone()) { self.tell(format!("{} is here, every piece checked.", short(&n, 50))) },
                Event::Trouble(s) => self.tell(s),
                Event::CameIn(n) => self.tell(format!("{n} is in.")),
                Event::Left(n) => self.tell(format!("{n} left.")),
                Event::Fell(n) => self.tell(format!("{n} fell out of window.")),
                Event::AllDone => self.finished = true,
                Event::Said => {}
            }
        }
        if let Some((n, s)) = &self.room.notice { if *n != self.noticed { self.noticed = *n; self.say = Some((Instant::now(), s.clone())) } }
        if let Stage::Over(_) = self.room.stage {
            self.live = None; self.say = None;
            wipe_str(&mut self.link); wipe_str(&mut self.draft);
            self.uncopy();
        }
    }

    /// The window is closing. The others are told first, and what's still moving is asked about.
    fn closing(&mut self, ctx: &egui::Context) {
        let moving = self.room.loads.iter().any(|l| matches!(l.state, State::Moving | State::Checking | State::Saving));
        if ctx.input(|i| i.viewport().close_requested()) && self.live.is_some() && self.leaving.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if moving && !self.asked_to_close { self.asked_to_close = true } else { self.leave() }
        }
        if self.leaving.is_some_and(|t| self.live.is_none() || t.elapsed() > Duration::from_secs(3)) || (self.finished && self.live.is_none()) { ctx.send_viewport_cmd(egui::ViewportCommand::Close) }
        if self.asked_to_close && self.leaving.is_none() {
            egui::Modal::new("closing".into()).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Something is still moving");
                soft(ui, if self.room.host { "You opened this room, so closing ends it for everyone." } else { "What hasn’t arrived yet will be lost." });
                ui.horizontal(|ui| {
                    if main_button(ui, "Keep it open").clicked() { self.asked_to_close = false }
                    if ui.button("Close anyway").clicked() { self.leave() }
                });
                if ui.input(|i| i.key_pressed(Key::Escape)) { self.asked_to_close = false }
            });
        }
    }
    /// Takes the link we copied off the clipboard, unless something else has been copied since: that's theirs.
    fn uncopy(&mut self) {
        let Some(mut l) = self.copied.take() else { return };
        if let Ok(mut c) = arboard::Clipboard::new() { if let Ok(mut now) = c.get_text() { if now == l { let _ = c.clear(); } wipe_str(&mut now) } }
        wipe_str(&mut l);
    }
    fn leave(&mut self) {
        wipe_str(&mut self.link); wipe_str(&mut self.draft);
        self.act(if self.room.host { Do::EndForEveryone } else { Do::Leave });
        self.leaving = Some(Instant::now())
    }

    // ---------- before the room ----------

    fn start_screen(&mut self, ui: &mut Ui) {
        ui.add(egui::Label::new(strong("Open a hole", 34.0)));
        soft(ui, "A room for passing files straight between computers. It exists while it’s open, then it’s gone.");
        ui.add_space(6.0);
        if main_button(ui, "Open a hole").clicked() { self.fresh_names() }
        ui.add_space(14.0);
        title(ui, "Got a link?");
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 180.0).max(120.0);
            let r = ui.add(TextEdit::singleline(&mut self.link).password(true).hint_text(hint("Paste it here")).desired_width(w - 24.0).margin(egui::vec2(14.0, 12.0)));
            let go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            // Only when it's pressed: nobody's clipboard is read behind their back.
            if ui.button("Paste").clicked() { match arboard::Clipboard::new().and_then(|mut c| c.get_text()) { Ok(mut t) => { let l = find_link(&t); wipe_str(&mut t); match l { Some(l) => { wipe_str(&mut self.link); self.link = l } None => self.tell("There’s no room link on the clipboard.") } } Err(_) => self.tell("There’s nothing to paste.") } }
            if ui.add_enabled(!self.link.trim().is_empty(), egui::Button::new("Go in")).clicked() || go { self.join() }
        });
        ui.add_space(8.0);
        egui::CollapsingHeader::new("Privacy").show(ui, |ui| {
            if switch(ui, self.tor, "Find each other through Tor") { self.tor = !self.tor }
            small(ui, "The tracker that introduces you doesn’t see your address. The files still go straight across. Starting takes up to a minute.");
            if switch(ui, self.hide, "Hide my address from the others") { self.hide = !self.hide; if !self.hide { self.stealth = false } }
            small(ui, "Slower. Everything goes through a relay that somebody runs, and it can’t read any of it.");
            if switch(ui, self.stealth, "Stealth") { self.stealth = !self.stealth; if self.stealth { self.hide = true; self.deck = None } }
            small(ui, "Hides your address, uses only made-up names, pads sizes, and has no skins, no sound and an empty window title. Esc twice blanks the window. Your provider can still see that you’re connected to something.");
            if self.hide { ui.add(TextEdit::singleline(&mut self.relay).hint_text(hint("https://relay.example.com, only to open a room")).desired_width(f32::INFINITY).margin(egui::vec2(14.0, 12.0))); }
        });
        ui.add_space(6.0);
        small(ui, "By Chode Industries. Use it at your own risk: it comes as it is, with no warranty, and nobody who made it is responsible for what you send or receive, or for any loss or damage.");
    }

    fn names_screen(&mut self, ui: &mut Ui) {
        ui.add(egui::Label::new(strong("Who’s coming?", 34.0)));
        soft(ui, "The names are made up, so no real one is needed. Change them if you like, and tell each person which is theirs.");
        ui.add_space(6.0);
        let mut gone = None;
        for k in 0..self.names.len() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(48.0, 42.0), Layout::left_to_right(Align::Center), |ui| { ui.set_min_width(48.0); soft(ui, if k == 0 { "You" } else { "Guest" }) });
                let w = (ui.available_width() - if self.names.len() > 2 { 210.0 } else { 110.0 }).max(110.0);
                ui.add(TextEdit::singleline(&mut self.names[k]).char_limit(40).interactive(!self.stealth).desired_width(w - 28.0).margin(egui::vec2(14.0, 11.0)));
                if little(ui, "Reroll").on_hover_text("Another made-up name").clicked() { self.names[k] = random_name(&self.names) }
                if k > 0 && self.names.len() > 2 && little(ui, "Remove").clicked() { gone = Some(k) }
            });
        }
        if let Some(k) = gone { self.names.remove(k); }
        ui.horizontal(|ui| {
            if ui.button("Add someone").clicked() { self.names.push(random_name(&self.names)) }
            if ui.button("Reroll all").clicked() { let n = self.names.len(); self.names.clear(); for _ in 0..n { self.names.push(random_name(&self.names)) } }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| { if main_button(ui, "Open the hole").clicked() { self.open() } if ui.button("Back").clicked() { self.front = Front::Start } });
    }

    fn waiting(&mut self, ui: &mut Ui, head: &str, text: &str) {
        ui.add(egui::Label::new(strong(head, 34.0)));
        ui.horizontal(|ui| { ui.spinner(); soft(ui, text) });
        if ui.button("Never mind").clicked() { if self.live.is_some() { self.act(Do::Leave) } self.starting = None }
    }

    // ---------- in the room ----------

    fn top(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if !self.quiet() { if self.badge.is_none() { if let Some(i) = icon() { self.badge = Some(ui.ctx().load_texture("badge", egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba), egui::TextureOptions::LINEAR)) } } if let Some(t) = &self.badge { ui.add(egui::Image::new((t.id(), egui::vec2(44.0, 44.0)))); } }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(strong("File Hole", 18.0));
                if self.inside() { let some = self.room.people.iter().any(|p| p.id.is_some() && !p.me) && !self.room.all_direct; let room = ui.ctx().content_rect().width() - 330.0; small(ui, short(&format!("You’re {}{}", self.room.me, if some { ", some through the room" } else { "" }), (room / 8.0).max(8.0) as usize)); } else { small(ui, "By Chode Industries"); }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.inside() && matches!(self.room.stage, Stage::Inside) && ui.button(if self.room.host { "Close the hole" } else { "Leave" }).clicked() { self.act(if self.room.host { Do::EndForEveryone } else { Do::Leave }) }
                if !self.quiet() && ui.button("Skins").clicked() { self.shelf = !self.shelf }
            });
        });
    }

    fn needs(&mut self, ui: &mut Ui) {
        if let Some(s) = self.room.closing { asks(ui, |ui| { ui.horizontal(|ui| { title(ui, format!("Everything has arrived. Closing in {s}.")); if ui.button("Stay").clicked() { self.act(Do::WhenDone(false)) } }) }); }
        if let Some(k) = self.room.knocks.first().cloned() {
            let c = paint();
            framed(ui, c.gold, c.gold, |ui| {
                ui.label(strong(format!("Someone is at the door as {}", k.name), 20.0).color(c.on));
                ui.label(RichText::new(if k.taken { "That name was here already, so this may be somebody else. Call them and ask which of these they see." } else { "Call them, or ask some way other than where you sent the link: which of these do they see?" }).color(c.on));
                ui.horizontal_wrapped(|ui| {
                    for code in &k.codes { if ui.add(egui::Button::new(strong(code, 17.0).color(c.gold)).fill(c.on).stroke(egui::Stroke::NONE).min_size(egui::vec2(0.0, 46.0))).clicked() { self.act(Do::LetIn(k.key, code.clone())) } }
                    if ui.add(egui::Button::new(strong("None of these", 15.5).color(c.on)).fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(2.0_f32, c.on)).min_size(egui::vec2(0.0, 46.0))).clicked() { self.act(Do::TurnAway(k.key)) }
                });
            });
        }
        for l in self.room.loads.clone().into_iter().filter(|l| l.incoming && l.state == State::Offered) { ui.push_id(&l.id, |ui| asks(ui, |ui| self.load(ui, &l))); }
        for a in self.room.asks.clone() {
            if a.mine { small(ui, if a.refused { format!("{} said no to “{}”.", a.who, a.note) } else { format!("You asked {} for “{}”.", a.who, a.note) }); continue }
            asks(ui, |ui| {
                title(ui, format!("{} is asking for a file", a.who));
                if !a.note.is_empty() { ui.label(format!("“{}”", a.note)); }
                ui.horizontal(|ui| { if main_button(ui, "Choose files").clicked() { self.to = vec![a.who.clone()]; self.pick(ui.ctx(), "files") } if ui.button("Choose a folder").clicked() { self.to = vec![a.who.clone()]; self.pick(ui.ctx(), "folder") } if ui.button("Not now").clicked() { self.act(Do::RefuseAsk(a.id.clone())) } });
            });
        }
    }

    /// The picture, or the skin's player, and what's going on in words.
    fn stage(&mut self, ui: &mut Ui) {
        let moving = |l: &&Load| matches!(l.state, State::Moving | State::Checking | State::Saving);
        let l = self.room.loads.iter().find(moving).or_else(|| self.room.loads.iter().find(|l| matches!(l.state, State::Paused | State::Waiting))).cloned();
        // For a moment after it's all there, he's standing at the other end.
        if let Some(l) = &l { self.dug = Some((l.id.clone(), Instant::now())) }
        let l = l.or_else(|| { let (id, at) = self.dug.as_ref()?; if at.elapsed() > Duration::from_secs(6) { return None } self.room.loads.iter().find(|l| l.id == *id && l.state == State::Done).cloned() });
        self.deck(ui);
        if self.deck.is_none() && !self.quiet() {
            if self.scene.is_none() { self.scene = Scene::new(ui.ctx()) }
            let far = l.as_ref().map(|l| if l.to.len() > 1 { format!("{} people", l.to.len()) } else { l.to.first().map_or(String::new(), |t| t.name.clone()) }).unwrap_or_default();
            let dig = l.as_ref().map(|l| Dig { part: if l.state == State::Done || l.size == 0 { 1.0 } else { (l.done as f32 / l.size as f32).min(0.999) }, from: if l.incoming { &l.from } else { "You" }, to: if l.incoming { "You" } else { &far }, busy: matches!(l.state, State::Moving | State::Saving | State::Checking) });
            if let Some(s) = &self.scene { s.show(ui, dig) }
        }
        let others: Vec<&Person> = self.room.people.iter().filter(|p| !p.me).collect();
        let away: Vec<&str> = others.iter().filter(|p| p.id.is_none()).map(|p| p.name.as_str()).collect();
        let (head, more) = match &l {
            Some(l) if l.state == State::Done => if l.incoming { (format!("You have {}", l.name), "Every piece was checked as it arrived.".to_string()) } else { (format!("They have {}", l.name), String::new()) },
            Some(l) => (format!("{} {}", if l.incoming { "Getting" } else { "Sending" }, l.name), match l.state { State::Paused => "Paused.".into(), State::Waiting => "Waiting for them to come back.".into(), State::Checking => "Looking at what’s there already.".into(), State::Saving => "Writing it out.".into(), _ => "Keep this open.".into() }),
            None if others.is_empty() => ("The hole is open".into(), "Nobody else is on the list yet.".into()),
            None if away.len() == others.len() => (format!("Waiting for {}", listed(&away)), "Keep this open.".into()),
            None if !away.is_empty() => (format!("{} here", if others.len() - away.len() == 1 { "One is".into() } else { format!("{} are", others.len() - away.len()) }), format!("Still waiting for {}.", listed(&away))),
            None => (if others.len() == 1 { format!("{} is here", others[0].name) } else { "Everyone’s here".into() }, "Send something, or wait for something to drop in.".into()),
        };
        ui.vertical_centered(|ui| {
            ui.add(egui::Label::new(strong(short(&head, 60), 27.0)).wrap());
            if !more.is_empty() { soft(ui, more); }
            if let Some(l) = l.filter(|l| l.state == State::Moving) {
                ui.add_space(6.0);
                let w = 116.0;
                let pad = ((ui.available_width() - 3.0 * w - 20.0) / 2.0).max(0.0);
                ui.horizontal(|ui| { ui.add_space(pad); for (what, n) in [("Done", format!("{}%", 100 * l.done / l.size.max(1))), ("Speed", format!("{}/s", size(l.speed as u64))), ("Time left", l.left.map_or("–".into(), |s| time(s).trim_end_matches(" left").to_string()))] { ui.allocate_ui(egui::vec2(w, 54.0), |ui| ui.vertical_centered(|ui| { ui.set_width(w); ui.spacing_mut().item_spacing.y = 0.0; small(ui, what); ui.label(strong(n, 24.0)) })); } });
            }
        });
    }

    /// The skin's player: its lights show what's moving, its buttons do the same as ours.
    fn deck(&mut self, ui: &mut Ui) {
        if self.quiet() { self.deck = None }
        let Some(mut d) = self.deck.take() else { return };
        if self.ticked.elapsed() > Duration::from_millis(110) { self.ticked = Instant::now(); self.tick = self.tick.wrapping_add(1); if self.tick % 5 == 0 { self.speeds.push((self.room.up + self.room.down) as f32); if self.speeds.len() > 19 { self.speeds.remove(0); } } }
        let l = self.room.loads.iter().find(|l| matches!(l.state, State::Moving | State::Checking | State::Saving)).or_else(|| self.room.loads.iter().find(|l| matches!(l.state, State::Paused | State::Waiting))).or(self.room.loads.first()).cloned();
        let mode = l.as_ref().map_or(Mode::Stop, |l| match l.state { State::Moving | State::Checking | State::Saving => Mode::Play, State::Paused | State::Waiting => Mode::Pause, _ => Mode::Stop });
        let scale = if ui.available_width() >= skin::W as f32 * 2.0 { 2.0 } else { 1.0 };
        let (r, _) = ui.allocate_exact_size(egui::vec2(skin::W as f32, skin::H as f32) * scale, egui::Sense::hover());
        let (mut pressed, mut did) = (None, None);
        for (hot, words, x, y, w, h) in skin::HOT {
            let at = egui::Rect::from_min_size(r.min + egui::vec2(x as f32, y as f32) * scale, egui::vec2(w as f32, h as f32) * scale);
            let b = ui.interact(at, ui.id().with(("deck", x, y)), if hot == Hot::Volume { egui::Sense::click_and_drag() } else { egui::Sense::click() });
            b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words));
            if b.is_pointer_button_down_on() { pressed = Some(hot) }
            if b.has_focus() { ui.painter().rect_stroke(at, 0.0, egui::Stroke::new(2.0_f32, paint().gold), egui::StrokeKind::Outside); }
            if hot == Hot::Volume { if let (true, Some(p)) = (b.is_pointer_button_down_on() || b.clicked(), b.interact_pointer_pos()) { self.volume = ((p.x - at.min.x) / at.width()).clamp(0.0, 1.0); if self.volume > 0.95 { self.volume = 1.0 } self.act(Do::Limit(skin::limit(self.volume))) } }
            else if b.clicked() { did = Some(hot) }
            b.on_hover_text(if hot == Hot::Volume { skin::limit(self.volume).map_or("Speed limit: off".into(), |n| format!("Speed limit: {}/s", size(n))) } else { words.into() });
        }
        let px = skin::draw(&d.skin, &Show { mode, title: l.as_ref().map_or("File Hole".into(), |l| l.name.clone()), part: l.as_ref().map_or(0.0, |l| if l.size == 0 { 1.0 } else { l.done as f32 / l.size as f32 }), speed: self.room.up + self.room.down, left: l.as_ref().and_then(|l| l.left), linked: self.room.people.iter().filter(|p| p.id.is_some()).count() > 1, volume: self.volume, tick: self.tick, speeds: self.speeds.clone(), pressed });
        let image = egui::ColorImage::from_rgba_unmultiplied([skin::W, skin::H], &px);
        match &mut d.picture { Some(t) => t.set(image, egui::TextureOptions::NEAREST), None => d.picture = Some(ui.ctx().load_texture("deck", image, egui::TextureOptions::NEAREST)) }
        if let Some(t) = &d.picture { ui.painter().image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE); }
        self.deck = Some(d);
        let of = |f: fn(&State) -> bool| l.as_ref().filter(|l| f(&l.state)).map(|l| l.id.clone());
        match did {
            Some(Hot::Menu) => self.shelf = true, Some(Hot::Off) => self.undress(),
            Some(Hot::Before) => self.turn(self.favourites.len().saturating_sub(1)), Some(Hot::After) => self.turn(1),
            Some(Hot::Any) => { self.dice = self.dice.wrapping_mul(1_103_515_245).wrapping_add(12345); let n = self.favourites.len().max(1); self.turn(self.dice / 65536 % n) }
            Some(Hot::Play) => match of(|s| *s == State::Paused) { Some(id) => self.act(Do::Pause(id, false)), None => self.pick(ui.ctx(), "files") },
            Some(Hot::Pause) => match (of(|s| *s == State::Moving), of(|s| *s == State::Paused)) { (Some(id), _) => self.act(Do::Pause(id, true)), (_, Some(id)) => self.act(Do::Pause(id, false)), _ => self.tell("Nothing is moving right now.") },
            Some(Hot::Stop) => match of(|s| matches!(s, State::Moving | State::Paused | State::Waiting | State::Checking)) { Some(id) => self.act(Do::Stop(id)), None => self.tell("Nothing is moving right now.") },
            Some(Hot::Eject) => self.pick(ui.ctx(), "files"), _ => {}
        }
    }

    fn shelf(&mut self, ctx: &egui::Context) {
        if !self.shelf || self.quiet() { return }
        let (mut wear, mut shut) = (None, false);
        egui::Modal::new("shelf".into()).frame(egui::Frame::new().fill(paint().pane).corner_radius(18).inner_margin(24)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(strong("Skins", 26.0));
            soft(ui, "Classic player skins (.wsz). Open one or drop it here. Every skin is checked before it’s shown, and nothing in it can run.");
            ui.horizontal_wrapped(|ui| {
                if main_button(ui, "Open a skin").clicked() { self.pick(ui.ctx(), "skin") }
                if ui.button("Find skins online").on_hover_text("Opens a big collection of them in your browser").clicked() { browse("https://skins.webamp.org/") }
                if self.deck.is_some() {
                    let star = self.starred();
                    if ui.button(if star.is_some() { "Take out of favourites" } else { "Add to favourites" }).clicked() {
                        match star { Some(k) => { self.favourites.remove(k); self.covers.remove(k); } None if self.favourites.len() >= skin::MOST => self.tell("That’s the most favourites there’s room for. Take one out first."), None => if let Some(d) = &self.deck { self.favourites.push(d.bytes.clone()); self.covers.push(None) } }
                        if !self.demo { skin::keep(&self.favourites) }
                    }
                    if ui.button("Take it off").clicked() { self.undress() }
                }
            });
            if self.favourites.is_empty() { small(ui, "Your favourites will be here."); }
            ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| ui.horizontal_wrapped(|ui| for (k, f) in self.favourites.iter().enumerate() {
                if self.covers[k].is_none() { let px = skin::read(f).map_or(vec![0; skin::W * skin::H * 4], |s| skin::draw(&s, &Show { title: "File Hole".into(), volume: 1.0, ..Default::default() })); self.covers[k] = Some(ui.ctx().load_texture(format!("cover{k}"), egui::ColorImage::from_rgba_unmultiplied([skin::W, skin::H], &px), egui::TextureOptions::LINEAR)) }
                if let Some(t) = &self.covers[k] { let b = ui.add(egui::Button::image(egui::Image::new((t.id(), egui::vec2(184.0, 78.0))))); b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Favourite {}", k + 1))); if b.clicked() { wear = Some(f.clone()) } }
            }));
            small(ui, "What’s on and your favourites are kept on this computer as numbered files, without names or dates.");
            if ui.button("Done").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) { shut = true }
        });
        if let Some(b) = wear { self.dress(b, true) }
        if shut { self.shelf = false }
    }

    fn portal(&mut self, ui: &mut Ui) {
        pane(ui, |ui| {
            let open = self.room.link == Link::Open;
            if self.room.host {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 26.0), egui::Sense::hover());
                    if open { ui.painter().circle_filled(r.center(), 7.0, paint().gold); } else { ui.painter().circle_stroke(r.center(), 6.0, egui::Stroke::new(2.0_f32, paint().soft)); }
                    ui.label(strong(match self.room.link { Link::Open => "The portal is open", Link::Opening => "Opening the portal", Link::Shut => "The portal is shut", Link::Failed => "The portal didn’t open" }, 21.0));
                });
                soft(ui, match self.room.link { Link::Open => "Send each person their own link. It works once, for them.", Link::Opening => "One moment.", Link::Shut => "Everyone in here stays connected, and nobody new can get in.", Link::Failed => &self.room.link_error });
            } else { title(ui, "Who’s here"); }
            for p in self.room.people.clone() {
                if p.me && self.room.host { continue }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.set_min_height(42.0);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 24.0), egui::Sense::hover());
                    if p.id.is_some() { ui.painter().circle_filled(r.center(), 5.0, paint().ink); } else { ui.painter().circle_stroke(r.center(), 4.0, egui::Stroke::new(2.0_f32, paint().soft)); }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let name = |ui: &mut Ui| { ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(strong(&p.name, 16.5)).truncate())); };
                        if !self.room.host { small(ui, if p.me { "you" } else if p.host { "opened it" } else if p.id.is_some() { "here" } else { "not here" }); return name(ui) }
                        ui.menu_button(strong("More", 14.0), |ui| {
                            if ui.button("New link").on_hover_text("The old one stops working").clicked() { self.act(Do::NewLinkFor(p.name.clone())); ui.close() }
                            if ui.button("Take them off").clicked() { self.act(Do::Remove(p.name.clone())); ui.close() }
                        });
                        if p.id.is_none() && open && little_main(ui, "Copy link").clicked() {
                            match self.live.as_ref().and_then(|h| personal_link(h, &p.name)) { Some(l) => { ui.ctx().copy_text(l.clone()); self.copied = Some(l); self.tell(format!("Link for {} copied. It works once, so send it only to them.", p.name)) } None => self.tell("The link isn’t ready yet. Try again in a moment.") }
                        }
                        name(ui);
                    });
                });
            }
            if self.room.host {
                ui.separator();
                ui.horizontal(|ui| {
                    if open { if ui.button("Shut the portal").clicked() { self.act(Do::ShutLink) } } else if self.room.link != Link::Opening && ui.button("Open it again").clicked() { self.act(Do::OpenLink) }
                });
            }
            egui::CollapsingHeader::new(if self.room.host { "Names, checks and closing" } else { "Speed and closing" }).show(ui, |ui| {
                if self.room.host {
                    ui.horizontal(|ui| {
                        let r = ui.add(TextEdit::singleline(&mut self.newcomer).hint_text(hint("Someone else’s name")).char_limit(40).desired_width(ui.available_width() - 110.0).margin(egui::vec2(12.0, 11.0)));
                        if (ui.button("Add").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))) && !self.room.people.is_empty() {
                            let taken: Vec<String> = self.room.people.iter().map(|p| p.name.clone()).collect();
                            let n = std::mem::take(&mut self.newcomer).trim().to_string();
                            self.act(Do::AddPerson(if n.is_empty() || self.quiet() { random_name(&taken) } else { n }));
                        }
                    });
                    if switch(ui, self.room.checking, "Check people before they come in") { self.act(Do::Checking(!self.room.checking)) }
                }
                if switch(ui, self.room.when_done, "Close when everything has arrived") { let on = !self.room.when_done; if self.demo { self.room.when_done = on } self.act(Do::WhenDone(on)) }
                let was = self.volume;
                ui.horizontal(|ui| { soft(ui, "Speed limit"); ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.0).show_value(false)); soft(ui, skin::limit(self.volume).map_or("off".into(), |n| format!("{}/s", size(n)))); });
                if self.volume != was { self.act(Do::Limit(skin::limit(self.volume))) }
            });
        });
    }

    fn sender(&mut self, ui: &mut Ui) {
        let others: Vec<(String, bool)> = self.room.people.iter().filter(|p| !p.me).map(|p| (p.name.clone(), p.id.is_some())).collect();
        self.to.retain(|t| others.iter().any(|o| o.0 == *t));
        if let ([only], true) = (others.as_slice(), self.to.is_empty()) { self.to = vec![only.0.clone()] }
        pane(ui, |ui| {
            if let Some(k) = ways(ui, &["Send files", "Ask for a file"], usize::from(self.asking)) { self.asking = k == 1 }
            ui.add_space(4.0);
            ui.label(strong(if self.asking { "Ask" } else { "Send to" }, 16.0));
            if others.is_empty() { soft(ui, "Nobody else is on the list yet."); }
            ui.horizontal_wrapped(|ui| for (n, here) in &others {
                let on = self.to.contains(n);
                if chip(ui, n, *here, on) { if self.asking { self.to = vec![n.clone()] } else if on { self.to.retain(|t| t != n) } else { self.to.push(n.clone()) } }
            });
            ui.add_space(4.0);
            ui.label(strong(if self.asking { "What do you need?" } else { "Note, if you want one" }, 16.0));
            ui.add(TextEdit::singleline(&mut self.note).char_limit(300).desired_width(f32::INFINITY).margin(egui::vec2(14.0, 12.0)));
            ui.add_space(2.0);
            if self.asking {
                let who = self.to.first().cloned();
                if ui.add_enabled_ui(who.is_some(), |ui| main_button(ui, &who.as_ref().map_or("Ask".into(), |w| format!("Ask {}", short(w, 24))))).inner.clicked() { if let Some(from) = who { let note = std::mem::take(&mut self.note); self.act(Do::AskFor { from, note }) } }
                return
            }
            ui.horizontal(|ui| { if main_button(ui, "Choose files").clicked() { self.pick(ui.ctx(), "files") } if ui.button("Choose a folder").clicked() { self.pick(ui.ctx(), "folder") } });
            soft(ui, "Or drop them anywhere on this window.");
            if switch(ui, self.room.padding, "Hide its real size from onlookers") { let on = !self.room.padding; self.act(Do::Padding(on)); if self.demo { self.room.padding = on } }
        });
    }

    fn chat(&mut self, ui: &mut Ui) {
        pane(ui, |ui| {
            title(ui, "Chat");
            if self.room.chat.is_empty() { soft(ui, "It’s never saved."); }
            ScrollArea::vertical().id_salt("chat").stick_to_bottom(true).max_height(220.0).auto_shrink([false, true]).show(ui, |ui| for c in &self.room.chat { small(ui, if c.me { "You" } else { &c.who }); ui.label(&c.text); ui.add_space(4.0); });
            let r = ui.add(TextEdit::singleline(&mut self.draft).hint_text(hint("Say something")).desired_width(f32::INFINITY).margin(egui::vec2(14.0, 12.0)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { let t = std::mem::take(&mut self.draft); if !t.trim().is_empty() { self.act(Do::Say(t)) } r.request_focus() }
        });
    }

    fn files(&mut self, ui: &mut Ui) {
        let all: Vec<Load> = self.room.loads.iter().filter(|l| !(l.incoming && l.state == State::Offered)).cloned().collect();
        if all.is_empty() { return }
        ui.add_space(6.0);
        ui.label(strong("Files", 21.0));
        let wide = ui.available_width() >= 720.0;
        if wide { ui.columns(2, |c| for (k, l) in all.iter().enumerate() { let ui = &mut c[k % 2]; ui.push_id(&l.id, |ui| pane(ui, |ui| self.load(ui, l))); }) }
        else { for l in &all { ui.push_id(&l.id, |ui| pane(ui, |ui| self.load(ui, l))); } }
    }

    fn load(&mut self, ui: &mut Ui, l: &Load) {
        let whom = if l.incoming { format!("from {}", l.from) } else { format!("to {}", l.to.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")) };
        ui.horizontal(|ui| {
            ui.label(strong(short(&l.name, (ui.available_width() / 12.0) as usize), 18.0)).on_hover_text(&l.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| soft(ui, size(l.size)));
        });
        soft(ui, if l.count > 1 { format!("{whom}, {} files", l.count) } else { whom });
        if !l.note.is_empty() { ui.label(format!("“{}”", l.note)); }
        let part = if l.size == 0 { 1.0 } else { l.done as f32 / l.size as f32 };
        let id = l.id.clone();
        if l.incoming && l.state == State::Offered {
            ui.horizontal_wrapped(|ui| { ui.label("Save it in"); ui.label(strong(short(&self.folder.display().to_string(), 44), 16.0)); if ui.button("Change").clicked() { self.pick(ui.ctx(), "save") } });
            if switch(ui, !self.straight, "Lock it until it’s all here") { self.straight = !self.straight }
            small(ui, if self.straight { "Goes straight into the folder. Others at this computer can see it arrive, and after a crash it can carry on." } else { "After a crash nobody can read what’s left, and it starts again." });
            ui.horizontal(|ui| {
                if main_button(ui, "Save it").clicked() { self.act(Do::Accept { id: id.clone(), folder: self.folder.clone(), straight: self.straight }) }
                if ui.button("No thanks").clicked() { self.act(Do::Refuse(id.clone())) }
            });
            return
        }
        let (text, colour) = match l.state {
            State::Offered | State::Asked => ("Waiting for an answer".into(), paint().soft), State::Checking => ("Looking at what’s there already".into(), paint().soft),
            State::Moving => (format!("{}%  ·  {}/s{}", (part * 100.0) as u32, size(l.speed as u64), l.left.map_or(String::new(), |s| format!("  ·  {}", time(s)))), paint().ink),
            State::Paused => (format!("Paused at {}%", (part * 100.0) as u32), paint().soft), State::Waiting => ("Waiting for them to come back".into(), paint().bad), State::Saving => ("Writing it out".into(), paint().ink),
            State::Done => (if l.incoming { "Here, every piece checked".into() } else { "They have it".into() }, paint().ink),
            State::Refused => ("They said no thanks".into(), paint().soft), State::Stopped => ("Stopped".into(), paint().soft), State::Failed => (l.trouble.clone(), paint().bad),
        };
        if matches!(l.state, State::Moving | State::Paused | State::Checking | State::Saving | State::Waiting) { bar(ui, part) }
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).color(colour));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match l.state {
                State::Moving | State::Checking | State::Waiting | State::Asked | State::Offered => { if ui.button("Stop").clicked() { self.act(Do::Stop(id.clone())) } if l.state == State::Moving && ui.button("Pause").clicked() { self.act(Do::Pause(id.clone(), true)) } }
                State::Paused => { if ui.button("Stop").clicked() { self.act(Do::Stop(id.clone())) } if ui.button("Carry on").clicked() { self.act(Do::Pause(id.clone(), false)) } }
                State::Failed => { if ui.button("Remove").clicked() { self.act(Do::Stop(id.clone())) } if ui.button("Try again").clicked() { self.act(Do::Pause(id.clone(), false)) } }
                State::Saving => {}
                _ => { if ui.button("Remove").on_hover_text("Off this list. The files stay.").clicked() { self.act(Do::Stop(id.clone())) } if l.state == State::Done && l.incoming && ui.button("Show").clicked() { show(&l.place) } }
            });
        });
        if l.state == State::Done && l.incoming { small(ui, short(&l.place, (ui.available_width() / 7.5) as usize)).on_hover_text(&l.place); }
        if l.to.len() > 1 && !l.incoming { for t in &l.to { small(ui, format!("{}: {}", t.name, match t.state { State::Done => "has it".into(), State::Moving => format!("{}%", 100 * t.done / l.size.max(1)), State::Refused => "said no thanks".into(), State::Waiting => "not here".into(), State::Paused => "paused".into(), _ => "waiting".into() })); } }
    }

    fn choose(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.sending.take() else { return };
        let (mut go, mut never) = (false, false);
        egui::Modal::new("send".into()).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.heading(match s.paths.as_slice() { [p] => format!("Send {}", short(&p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()), 32)), p => format!("Send {} things", p.len()) });
            if s.to.len() > 1 { soft(ui, "Who gets it?"); for (n, on) in &mut s.to { if switch(ui, *on, n) { *on = !*on } } } else { soft(ui, format!("To {}", s.to[0].0)); }
            ui.add(TextEdit::singleline(&mut s.note).hint_text(hint("Anything they should know")).char_limit(300).desired_width(f32::INFINITY).margin(egui::vec2(10.0, 8.0)));
            if switch(ui, self.room.padding, "Hide its real size from onlookers") { let on = !self.room.padding; self.act(Do::Padding(on)); if self.demo { self.room.padding = on } }
            ui.horizontal(|ui| {
                let any = s.to.iter().any(|t| t.1);
                if ui.add_enabled_ui(any, |ui| main_button(ui, "Send it")).inner.clicked() || (any && ui.input(|i| i.key_pressed(Key::Enter))) { go = true }
                if ui.button("Never mind").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) { never = true }
            });
        });
        if go { self.act(Do::Send { paths: s.paths, to: s.to.into_iter().filter(|t| t.1).map(|t| t.0).collect(), note: s.note }) } else if !never { self.sending = Some(s) }
    }

    fn body(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").frame(egui::Frame::new().fill(paint().bg).inner_margin(egui::Margin { left: 28, right: 28, top: 14, bottom: 6 })).show_separator_line(false).show(ctx, |ui| self.top(ui));
        let inside = self.inside() && matches!(self.room.stage, Stage::Inside);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(paint().bg)).show(ctx, |ui| ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 8, bottom: 28 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let full = ui.available_width();
                let w = full.min(1180.0);
                ui.horizontal_top(|ui| { ui.add_space((full - w) / 2.0); ui.vertical(|ui| {
                    ui.set_width(w);
                    if inside { self.needs(ui) }
                    let two = w >= 780.0;
                    if two {
                        let (left, gap) = (w * 0.5, 32.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            ui.vertical(|ui| { ui.set_width(left - gap / 2.0); ui.spacing_mut().item_spacing.x = 10.0; if inside { self.stage(ui); self.files(ui) } else { self.picture(ui) } });
                            ui.vertical(|ui| { ui.set_width(w - left - gap / 2.0); ui.spacing_mut().item_spacing.x = 10.0; if inside { self.panels(ui) } else { self.gate(ui) } });
                        });
                    } else if inside { self.stage(ui); self.panels(ui); self.files(ui) } else { self.picture(ui); self.gate(ui) }
                }) });
            });
        }));
        if !inside { return }
        self.choose(ctx);
        let (over, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()));
        if over { let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, "drop".into())); let r = ctx.content_rect(); p.rect_filled(r, 0.0, Color32::from_black_alpha(190)); p.text(r.center(), egui::Align2::CENTER_CENTER, "Drop it in the hole", egui::FontId::new(34.0, bold()), Color32::WHITE); }
        if !self.shelf { self.send(dropped) }
    }

    fn panels(&mut self, ui: &mut Ui) {
        // Whoever opened it needs the links first. Once everyone's here, sending comes first.
        let waiting = self.room.host && self.room.people.iter().any(|p| p.id.is_none());
        if waiting { self.portal(ui); self.sender(ui) } else { self.sender(ui); self.portal(ui) }
        self.chat(ui);
    }

    /// Him, before and after a room.
    fn picture(&mut self, ui: &mut Ui) {
        if self.stealth { return }
        if self.scene.is_none() { self.scene = Scene::new(ui.ctx()) }
        if let Some(s) = &self.scene { s.show(ui, None) }
    }

    fn gate(&mut self, ui: &mut Ui) {
        match self.room.stage.clone() {
            Stage::Over(why) => { ui.add(egui::Label::new(strong("The hole is closed", 34.0))); soft(ui, why); soft(ui, "The names, the chat and the link are gone. Finished files are where you saved them."); if main_button(ui, "Start again").clicked() { self.room = Room::default(); wipe_str(&mut self.link); wipe_str(&mut self.draft); wipe_str(&mut self.note); self.to.clear(); self.dug = None; self.front = Front::Start } }
            _ if self.starting.is_some() => self.waiting(ui, "Opening", "One moment"),
            Stage::Connecting if self.live.is_some() => self.waiting(ui, "Looking for the hole", "This can take up to a minute"),
            Stage::PickName(names) => {
                ui.add(egui::Label::new(strong("Who are you?", 34.0))); soft(ui, "The person who invited you knows which name is yours.");
                for (n, here) in names { if ui.add_enabled(!here, egui::Button::new(if here { format!("{n} (here already)") } else { n.clone() }).min_size(egui::vec2(280.0, 44.0))).clicked() { self.act(Do::PickName(n)) } }
                ui.horizontal(|ui| { ui.add(TextEdit::singleline(&mut self.newcomer).hint_text(hint("Another name")).char_limit(40).desired_width(200.0).margin(egui::vec2(14.0, 11.0))); if ui.button("Knock").clicked() && !self.newcomer.trim().is_empty() { let n = std::mem::take(&mut self.newcomer); self.act(Do::PickName(n)) } });
            }
            Stage::AtTheDoor { name, code } => {
                ui.add(egui::Label::new(strong("Waiting to be let in", 34.0))); ui.label(strong(format!("You’re {name}"), 18.0));
                framed(ui, paint().well, Color32::TRANSPARENT, |ui| { ui.add(egui::Label::new(strong(code, 40.0)).wrap()); soft(ui, "Read this to the person who invited you. Say it out loud if you can. They pick it out of four."); });
                if ui.button("Leave").clicked() { self.act(Do::Leave) }
            }
            _ => if self.front == Front::Names { self.names_screen(ui) } else { self.start_screen(ui) },
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { paint().bg.to_normalized_gamma_f32() }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.news(ctx);
        // The page wears the skin's colours too.
        let worn = self.deck.as_ref().map_or(OURS, |d| from_skin(d.skin.colours[0], d.skin.colours[1], d.skin.colours[2]));
        if worn != self.worn { self.worn = worn; dress(ctx, worn) }
        // In stealth the title says nothing, and Esc twice blanks the window and brings it back.
        let title = if self.quiet() { " " } else { "File Hole" };
        if ctx.input(|i| i.viewport().title.as_deref() != Some(title)) { ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.into())) }
        if self.quiet() && ctx.input(|i| i.key_pressed(Key::Escape)) { if self.esc.take().is_some_and(|t| t.elapsed() < Duration::from_millis(800)) { self.blank = !self.blank } else { self.esc = Some(Instant::now()) } }
        if self.blank && self.quiet() { egui::CentralPanel::default().frame(egui::Frame::new().fill(paint().bg)).show(ctx, |_| {}); self.closing(ctx); ctx.request_repaint_after(Duration::from_millis(200)); return }
        self.body(ctx);
        self.shelf(ctx);
        // A skin dropped on the shelf, or before there's a room to send it in, is put on.
        if self.shelf || !self.inside() { if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) { if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wsz")) { match skin::open(&p) { Some(b) if !self.quiet() => { self.dress(b, true); self.shelf = true } _ => {} } } } }
        self.closing(ctx);
        if let Some((t, s)) = &self.say {
            let long = Duration::from_secs(5 + s.len() as u64 / 25);
            if t.elapsed() > long { self.say = None } else {
                egui::Area::new("say".into()).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -22.0]).order(egui::Order::Foreground).show(ctx, |ui| { ui.set_max_width(520.0); egui::Frame::new().fill(paint().ink).corner_radius(12).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| ui.label(RichText::new(s).color(paint().bg))) });
            }
        }
        let moving = self.room.loads.iter().any(|l| l.state == State::Moving);
        ctx.request_repaint_after(Duration::from_millis(if moving || self.dug.as_ref().is_some_and(|d| d.1.elapsed() < Duration::from_secs(7)) { 33 } else if self.live.is_some() || self.starting.is_some() { 200 } else { 1000 }));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.uncopy();
        wipe_str(&mut self.note);
        wipe_str(&mut self.link);
        wipe_str(&mut self.draft);
        wipe_str(&mut self.newcomer);
        self.live = None;
        hole_core::finish();
    }
}

trait Inside { fn stage_is_inside(&self) -> bool; }
impl Inside for Room { fn stage_is_inside(&self) -> bool { matches!(self.stage, Stage::Inside) } }

fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(|| ".".into());
    Some(home.join("Downloads")).filter(|d| d.is_dir()).unwrap_or(home)
}

fn browse(url: &str) {
    let mut c = if cfg!(windows) { let mut c = std::process::Command::new("rundll32"); c.arg("url.dll,FileProtocolHandler"); c } else { std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }) };
    let _ = c.arg(url).spawn();
}

/// Opens the folder something was saved in.
fn show(place: &str) {
    let p = PathBuf::from(place);
    let dir = if p.is_dir() { p } else { p.parent().map(PathBuf::from).unwrap_or(p) };
    let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(dir).spawn();
}

/// "A, B and C".
fn listed(l: &[&str]) -> String { match l { [] => String::new(), [a] => a.to_string(), [rest @ .., last] => format!("{} and {last}", rest.join(", ")) } }
