//! Classic Winamp skins (.wsz) for whoever misses them. The skin's own pictures are drawn as one small picture, and its buttons
//! drive the room. A skin may come from anybody, so `wsz` and `policy` read it with limits on everything, and only from memory.
//! Where each sprite sits is Winamp's own layout.
mod policy;
mod wsz;

use std::path::PathBuf;
pub const W: usize = 275;
pub const H: usize = 116;
pub const MOST: usize = 49; // favourites, as 2.skin to 50.skin. 1.skin is the one that's on
const BIGGEST: u64 = 16 << 20;

pub struct Skin { sheets: std::collections::BTreeMap<String, wsz::DecodedBmp>, vis: Vec<[u8; 3]>, /// For the page around it: what there's most of in its picture, and what its playlist writes with.
    pub colours: [[u8; 3]; 3] }

/// What the player shows.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode { #[default] Stop, Play, Pause }
#[derive(Clone, Default)]
pub struct Show { pub mode: Mode, pub title: String, pub part: f32, pub speed: f64, pub left: Option<f64>, pub linked: bool, pub volume: f32, pub tick: usize, pub speeds: Vec<f32>, pub pressed: Option<Hot> }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hot { Menu, Off, Before, Play, Pause, Stop, After, Eject, Any, Volume }
/// Where the buttons are: what, its words, x, y, width, height.
pub const HOT: [(Hot, &str, usize, usize, usize, usize); 10] = [
    (Hot::Menu, "Skins", 6, 3, 9, 9), (Hot::Off, "Take the skin off", 264, 3, 9, 9), (Hot::Before, "The skin before", 16, 88, 23, 18), (Hot::Play, "Send files, or carry on", 39, 88, 23, 18), (Hot::Pause, "Pause", 62, 88, 23, 18),
    (Hot::Stop, "Stop", 85, 88, 23, 18), (Hot::After, "The next skin", 108, 88, 22, 18), (Hot::Eject, "Send files", 136, 89, 22, 16), (Hot::Any, "Any skin", 164, 89, 47, 15), (Hot::Volume, "Speed limit", 107, 57, 68, 13)];

/// 50 KB/s up to 20 MB/s, and all the way up is no limit.
pub fn limit(volume: f32) -> Option<u64> { (volume < 0.99).then(|| (50_000.0 * 400f64.powf(f64::from(volume.max(0.0)))) as u64) }

pub fn read(bytes: &[u8]) -> Option<Skin> {
    let s = wsz::parse_wsz_bytes(bytes).ok()?;
    s.bitmaps.get("main.bmp")?;
    let vis = s.text_sheets.get("viscolor.txt").map_or(vec![], |t| t.lines().filter_map(|l| { let mut n = l.split(',').map(|p| p.trim().split(|c: char| !c.is_ascii_digit()).next().unwrap_or("").parse::<u8>()); Some([n.next()?.ok()?, n.next()?.ok()?, n.next()?.ok()?]) }).take(24).collect());
    let list = |k: &str, or: [u8; 3]| s.text_sheets.get("pledit.txt").and_then(|t| t.lines().find_map(|l| { let (a, b) = l.split_once('=')?; if !a.trim().eq_ignore_ascii_case(k) { return None } let h = b.trim().trim_matches('"').trim_start_matches('#').get(..6)?; Some([0, 2, 4].map(|i| u8::from_str_radix(h.get(i..i + 2).unwrap_or(""), 16).unwrap_or(0))) })).unwrap_or(or);
    let colours = [most(&s.bitmaps["main.bmp"].rgba), list("Normal", [0, 255, 0]), list("Current", [255, 255, 255])];
    Some(Skin { colours, sheets: s.bitmaps, vis: if vis.len() >= 18 { vis } else { (0..24u8).map(|k| [80 + k * 7, 230 - k * 6, 40]).collect() } })
}

/// The colour there's most of, with the bright ones counting for a little more.
fn most(rgba: &[u8]) -> [u8; 3] {
    let mut bins = std::collections::HashMap::<[u8; 3], [f32; 4]>::new();
    for p in rgba.chunks_exact(4) { let b = bins.entry([p[0] >> 5, p[1] >> 5, p[2] >> 5]).or_default(); for k in 0..3 { b[k] += f32::from(p[k]) } b[3] += 1.0 }
    bins.values().map(|b| { let m = [b[0] / b[3], b[1] / b[3], b[2] / b[3]]; (b[3] * (1.0 + (m.iter().copied().fold(0.0, f32::max) - m.iter().copied().fold(255.0, f32::min)) / 90.0), m) }).max_by(|a, b| a.0.total_cmp(&b.0)).map_or([0; 3], |(_, m)| m.map(|v| v.round() as u8))
}

struct Face<'a> { skin: &'a Skin, px: Vec<u8> }
impl Face<'_> {
    /// A piece of a sheet. Whatever lies outside the sheet or the face is left out.
    fn put(&mut self, sheet: &str, (sx, sy): (usize, usize), (w, h): (usize, usize), (dx, dy): (usize, usize)) {
        let Some(s) = self.skin.sheets.get(sheet).or_else(|| if sheet == "balance.bmp" { self.skin.sheets.get("volume.bmp") } else { None }) else { return };
        let (sw, sh) = (s.info.width as usize, s.info.height as usize);
        for y in 0..h {
            for x in 0..w {
                if sx + x >= sw || sy + y >= sh || dx + x >= W || dy + y >= H { continue }
                let (a, b) = (((sy + y) * sw + sx + x) * 4, ((dy + y) * W + dx + x) * 4);
                if let (Some(from), Some(to)) = (s.rgba.get(a..a + 3), self.px.get_mut(b..b + 3)) { to.copy_from_slice(from) }
            }
        }
    }
    fn write(&mut self, t: &str, (mut x, y): (usize, usize), end: usize) {
        for c in t.chars() {
            if x + 5 > end { return }
            let (k, row) = letter(c);
            self.put("text.bmp", (k * 5, row * 6), (5, 6), (x, y));
            x += 5;
        }
    }
}
fn letter(c: char) -> (usize, usize) {
    const ROWS: [&str; 3] = ["abcdefghijklmnopqrstuvwxyz\"@", "0123456789….:()-'!_+\\/[]^&%,=$#", "åöä?*"];
    let c = match c { '<' | '{' => '[', '>' | '}' => ']', '’' | '‘' => '\'', '“' | '”' => '"', '–' | '—' => '-', c => c.to_lowercase().next().unwrap_or(c) };
    if c.is_whitespace() { return (30, 0) }
    let find = |c: char| ROWS.iter().enumerate().find_map(|(r, s)| s.chars().position(|x| x == c).map(|k| (k, r)));
    let bare = match c { 'é' | 'è' | 'ê' | 'ë' => 'e', 'á' | 'à' | 'â' | 'ã' => 'a', 'í' | 'ì' | 'î' | 'ï' => 'i', 'ó' | 'ò' | 'ô' | 'õ' | 'ø' => 'o', 'ú' | 'ù' | 'û' | 'ü' => 'u', 'ç' => 'c', 'ñ' => 'n', c => c };
    find(c).or_else(|| find(bare)).unwrap_or((3, 2))
}

/// The player as it looks now, W by H, RGBA.
pub fn draw(skin: &Skin, s: &Show) -> Vec<u8> {
    let mut f = Face { skin, px: [0, 0, 0, 255].repeat(W * H) };
    let (busy, on) = (s.mode != Mode::Stop, |h: Hot| usize::from(s.pressed == Some(h)));
    f.put("main.bmp", (0, 0), (W, H), (0, 0));
    f.put("titlebar.bmp", (27, 0), (W, 14), (0, 0));
    f.put("titlebar.bmp", (0, on(Hot::Menu) * 9), (9, 9), (6, 3));
    f.put("titlebar.bmp", (9, 0), (9, 9), (244, 3)); f.put("titlebar.bmp", (0, 18), (9, 9), (254, 3));
    f.put("titlebar.bmp", (18, on(Hot::Off) * 9), (9, 9), (264, 3));
    f.put("titlebar.bmp", (304, 0), (8, 43), (10, 22));
    f.put("playpaus.bmp", (match s.mode { Mode::Play => 0, Mode::Pause => 9, Mode::Stop => 18 }, 0), (9, 9), (26, 28));
    if s.mode == Mode::Play { f.put("playpaus.bmp", (39, 0), (3, 9), (24, 28)) }
    if let (true, Some(left)) = (busy && !(s.mode == Mode::Pause && s.tick % 16 < 8), s.left) {
        let n = left.clamp(0.0, 359_999.0) as usize;
        let (a, b) = if n < 6000 { (n / 60, n % 60) } else { ((n / 3600).min(99), n % 3600 / 60) };
        let sheet = if skin.sheets.contains_key("nums_ex.bmp") { "nums_ex.bmp" } else { "numbers.bmp" };
        for (d, x) in [a / 10, a % 10, b / 10, b % 10].into_iter().zip([48, 60, 78, 90]) { f.put(sheet, (d * 9, 0), (9, 13), (x, 26)) }
    }
    if busy { // the last 19 speeds
        let most = s.speeds.iter().copied().fold(1.0, f32::max);
        for (k, v) in s.speeds.iter().rev().take(19).rev().enumerate() {
            for y in 0..(v / most * 15.0).round() as usize { let c = skin.vis[17 - y.min(15)]; for x in 0..3 { let at = ((57 - y) * W + 24 + k * 4 + x) * 4; f.px[at..at + 3].copy_from_slice(&c) } }
        }
    }
    let title: Vec<char> = (if busy { format!("{} ({}%)", s.title, (s.part * 100.0) as u32) } else { s.title.clone() }).chars().take(200).collect();
    if title.len() <= 30 { f.write(&title.iter().collect::<String>(), (111, 27), 265) } else {
        let round: Vec<char> = title.into_iter().chain("  ***  ".chars()).collect();
        f.write(&round.iter().cycle().skip(s.tick / 2 % round.len()).take(31).collect::<String>(), (111, 27), 265);
    }
    if busy { let n = (s.speed / 125.0).round() as u64; f.write(&format!("{:>3}", if n < 1000 { n.to_string() } else { format!("{}k", (n / 1000).min(99)) }), (111, 43), 126) }
    f.put("monoster.bmp", (29, if s.linked { 12 } else { 0 }), (27, 12), (212, 41));
    f.put("monoster.bmp", (0, if s.linked { 0 } else { 12 }), (29, 12), (239, 41));
    let v = s.volume.clamp(0.0, 1.0);
    f.put("volume.bmp", (0, ((v * 28.0).round() as usize).saturating_sub(1) * 15), (68, 13), (107, 57));
    f.put("volume.bmp", (15 - on(Hot::Volume) * 15, 422), (14, 11), (107 + (v * 51.0).round() as usize, 58));
    f.put("balance.bmp", (9, 0), (38, 13), (177, 57)); f.put("balance.bmp", (15, 422), (14, 11), (189, 58));
    f.put("shufrep.bmp", (0, 61), (23, 12), (219, 58)); f.put("shufrep.bmp", (23, 61), (23, 12), (242, 58));
    f.put("posbar.bmp", (0, 0), (248, 10), (16, 72));
    if busy || s.part >= 1.0 { f.put("posbar.bmp", (248, 0), (29, 10), (16 + (s.part.clamp(0.0, 1.0) * 219.0).round() as usize, 72)) }
    for (k, h) in [Hot::Before, Hot::Play, Hot::Pause, Hot::Stop, Hot::After].into_iter().enumerate() { f.put("cbuttons.bmp", (k * 23, on(h) * 18), (if k == 4 { 22 } else { 23 }, 18), (16 + k * 23, 88)) }
    f.put("cbuttons.bmp", (114, on(Hot::Eject) * 16), (22, 16), (136, 89));
    f.put("shufrep.bmp", (28, on(Hot::Any) * 15), (47, 15), (164, 89)); f.put("shufrep.bmp", (0, 0), (28, 15), (210, 89));
    f.px
}

// ---------- the shelf ----------
// Kept as numbers and nothing else: no skin's name, no person, no room. 1.skin is the one that's on, the rest are favourites.

fn shelf() -> Option<PathBuf> {
    let var = |v: &str| std::env::var_os(v).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) { var("APPDATA").map(|d| d.join("Chode Industries").join("File Hole")) }
    else if cfg!(target_os = "macos") { var("HOME").map(|d| d.join("Library/Application Support/File Hole")) }
    else { var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config"))).map(|d| d.join("file-hole")) }
}
fn place(n: usize) -> Option<PathBuf> { Some(shelf()?.join(format!("{n}.skin"))) }
pub fn open(p: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(p).ok()?;
    if !f.metadata().ok()?.is_file() { return None }
    let mut out = Vec::new();
    f.take(BIGGEST + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= BIGGEST).then_some(out)
}
/// The one that was on last time.
pub fn last() -> Option<Vec<u8>> { open(&place(1)?) }
pub fn favourites() -> Vec<Vec<u8>> { (2..=MOST + 1).filter_map(|n| open(&place(n)?)).collect() }
/// Remembers what's on, or that nothing is.
pub fn wear(bytes: Option<&[u8]>) {
    let Some(p) = place(1) else { return };
    match bytes { Some(b) => { if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); } let _ = std::fs::write(p, b); } None => { let _ = std::fs::remove_file(p); } }
}
/// The favourites as they should be from now on.
pub fn keep(all: &[Vec<u8>]) {
    if let Some(d) = shelf() { if !all.is_empty() { let _ = std::fs::create_dir_all(d); } }
    for n in 2..=MOST + 1 {
        let Some(p) = place(n) else { return };
        match all.get(n - 2) { Some(b) => if open(&p).as_ref() != Some(b) { let _ = std::fs::write(p, b); }, None => { let _ = std::fs::remove_file(p); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_whatever_it_gets() {
        // A skin with a tiny main sheet and nothing else: the rest stays black, and nothing reaches outside.
        let info = policy::BmpInfo { width: 2, height: 1, bpp: 24, data_offset: 54, top_down: false };
        let s = Skin { sheets: [("main.bmp".to_string(), wsz::DecodedBmp { info, rgba: vec![9; 8] })].into(), vis: vec![[1, 2, 3]; 24], colours: [[0; 3]; 3] };
        for mode in [Mode::Stop, Mode::Play, Mode::Pause] {
            let px = draw(&s, &Show { mode, title: "é…日本 ".repeat(90), part: 7.0, speed: 1e12, left: Some(1e12), volume: 9.0, tick: usize::MAX / 2, speeds: vec![5.0; 40], ..Default::default() });
            assert_eq!((px.len(), &px[..3]), (W * H * 4, &[9u8, 9, 9][..]));
        }
        assert!(read(b"PK").is_none() && read(&[]).is_none());
    }

    /// SKINS=folder looks at real ones, and SHOTS=folder keeps their pictures.
    #[test]
    #[ignore]
    fn real_skins() {
        for f in std::fs::read_dir(std::env::var("SKINS").unwrap()).unwrap() {
            let f = f.unwrap().path();
            let s = read(&open(&f).unwrap()).unwrap_or_else(|| panic!("{f:?}: {:?}", wsz::parse_wsz_bytes(&open(&f).unwrap()).err()));
            println!("{:?}: {:?}", f.file_name().unwrap(), s.sheets.keys().collect::<Vec<_>>());
        }
    }

    #[test]
    fn letters() { assert_eq!((letter('A'), letter('0'), letter(' '), letter('é'), letter('日')), ((0, 0), (0, 1), (30, 0), (4, 0), (3, 2))) }

    #[test]
    fn the_limit() { assert_eq!((limit(1.0), limit(0.0)), (None, Some(50_000))); assert!(limit(0.98).unwrap() < 20_000_000) }
}
