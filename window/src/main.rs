//! File Hole in a window. Everything that matters happens in hole-core; this only shows it and passes on what people press.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod demo;
mod hum;
mod look;
mod scene;
mod skin;

const HELP: &str = "\
File Hole: a momentary room for passing files straight between computers. By Chode Industries.

  file-hole                  open the window (paste a room link inside)
  --link-stdin               read a room link from standard input instead of command-line arguments
  --demo SCREEN              invented people and files: start, names, room, door, offer, alone or skins
  -h, --help   -V, --version

Nothing is ever written to disk except the files you receive, and skins you put on or star, as 1.skin to 50.skin.

Use it at your own risk. It comes as it is, with no warranty, and nobody who made it is responsible for what
you send or receive with it, or for any loss or damage. Only take files from people you trust.
";

fn read_link_stdin() -> Option<String> {
    use std::io::Read;
    let mut s = String::new();
    let _ = std::io::stdin().take(4096).read_to_string(&mut s);
    let found = app::find_link(&s);
    hole_core::wipe_str(&mut s);
    found
}

fn main() -> eframe::Result {
    let (mut link, mut demo, mut v) = (None, None, std::env::args().skip(1));
    while let Some(a) = v.next() {
        match a.as_str() {
            "-h" | "--help" => { print!("{HELP}"); return Ok(()) }
            "-V" | "--version" => { println!("File Hole {}", env!("CARGO_PKG_VERSION")); return Ok(()) }
            "--demo" => demo = Some(v.next().unwrap_or("room".into())),
            "--link-stdin" => link = read_link_stdin(),
            _ if a.contains("#k=") || app::find_link(&a).is_some() => {
                eprintln!("Refusing room link on command-line arguments (other processes and shell history can read it). Paste the link inside the window or pass --link-stdin.");
                std::process::exit(2);
            }
            _ => {}
        }
    }
    let mut view = eframe::egui::ViewportBuilder::default().with_title("File Hole").with_inner_size([1120.0, 800.0]).with_min_inner_size([420.0, 480.0]).with_app_id("file-hole").with_drag_and_drop(true);
    if let Some(i) = look::icon() { view = view.with_icon(i) }
    let options = eframe::NativeOptions { viewport: view, centered: true, ..Default::default() };
    let quiet = demo.is_some();
    let end = eframe::run_native("File Hole", options, Box::new(move |c| { look::fonts(&c.egui_ctx); look::dress(&c.egui_ctx, look::OURS); Ok(Box::new(app::App::new(link, demo))) }));
    // Without a terminal nobody would see why nothing opened.
    if let (Err(e), false) = (&end, quiet) {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("File Hole").set_description(format!("The window can’t open on this computer: {e}\n\nPump Wagon, the terminal version, does the same things without a graphics driver.")).show();
    }
    end
}
