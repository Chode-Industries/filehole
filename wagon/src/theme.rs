//! Colours. The look's own palette first, then the ones shared with other programs, then the person's own .ini files.
use crate::cells::{mix, Rgb};
use std::io::Read;
use std::path::{Path, PathBuf};

/// `flow` is progress and nothing else, `need` is what needs you and nothing else, `other` tells two things apart.
#[derive(Clone, PartialEq, Debug)]
pub struct Pal { pub bg: Rgb, pub ink: Rgb, pub soft: Rgb, pub faint: Rgb, pub flow: Rgb, pub need: Rgb, pub other: Rgb, pub sel: Rgb, pub lift: Rgb, pub card: Rgb, pub bar: Rgb, pub edge: Rgb, pub people: [Rgb; 12] }

#[derive(Clone, Debug)]
pub struct Theme { pub id: String, pub name: String, pub quiet: Pal, pub wagon: Pal, raw: [Rgb; 16] }

pub const PEOPLE: [Rgb; 12] = [[255, 146, 92], [146, 212, 104], [186, 148, 255], [106, 218, 207], [255, 142, 178], [238, 212, 104], [120, 178, 255], [222, 158, 118], [96, 200, 150], [226, 132, 226], [176, 204, 214], [206, 226, 120]];

/// The colour names File Hole uses out of the shared format. The rest are for other programs and skipped.
const KEYS: [&str; 16] = ["bg", "card", "row_sel", "border", "text", "text2", "cpu", "ram", "gpu", "vram", "warn", "info", "claude", "vibe", "local_ai", "other_ai"];

/// The shared presets, in the shared order and with KEYS' colours only.
const SHARED: [(&str, &str, &str); 7] = [
    ("midnight", "midnight", "0D0F13 171B22 222937 232832 E7EAF0 A3ABBA 38BDF8 A78BFA 34D399 FBBF24 F59E0B 60A5FA E08A5E FF8A3D 5EEAD4 E879F9"),
    ("oled", "oled", "000000 050608 10151F 161A22 9AA3B2 6E7787 367AA8 6E5DA0 288262 9B7424 9E6C1C 4472A8 9A6042 A65D2C 3D9688 9852A6"),
    ("nord", "nord", "242933 2E3440 3D4657 434C5E ECEFF4 D8DEE9 88C0D0 B48EAD A3BE8C EBCB8B D08770 81A1C1 D08770 EBCB8B 8FBCBB B48EAD"),
    ("gruvbox", "gruvbox", "1D2021 282828 3C3836 45403D EBDBB2 BDAE93 83A598 D3869B B8BB26 FABD2F FE8019 83A598 FE8019 FABD2F 8EC07C D3869B"),
    ("tokyo-night", "tokyo night", "16161E 1F2335 2C324C 313752 C0CAF5 9AA5CE 7AA2F7 BB9AF7 9ECE6A E0AF68 FF9E64 7DCFFF FF9E64 E0AF68 73DACA BB9AF7"),
    ("catppuccin", "catppuccin", "181825 242538 34364B 3B3D52 CDD6F4 A6ADC8 89B4FA CBA6F7 A6E3A1 F9E2AF FAB387 74C7EC FAB387 F9E2AF 94E2D5 F5C2E7"),
    ("daylight", "daylight", "F2F4F8 FFFFFF DCEBFD D0D7DE 1F2328 4E5762 0969DA 8250DF 1A7F37 9A6700 9A5700 0969DA BC4C00 B35900 0F766E 8250DF"),
];

fn hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) { return None }
    let n = u32::from_str_radix(s, 16).ok()?;
    match s.len() { 6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]), 3 => Some([(n >> 8 & 15) as u8 * 17, (n >> 4 & 15) as u8 * 17, (n & 15) as u8 * 17]), _ => None }
}

/// How well text reads on a ground, by the usual web formula.
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let l = |c: Rgb| { let f = c.map(|v| { let v = v as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }); 0.2126 * f[0] + 0.7152 * f[1] + 0.0722 * f[2] };
    let (a, b) = (l(a) + 0.05, l(b) + 0.05);
    a.max(b) / a.min(b)
}

impl Theme {
    fn swamp() -> Theme {
        let quiet = Pal { bg: [12, 20, 19], ink: [230, 236, 228], soft: [135, 149, 143], faint: [34, 49, 46], flow: [166, 214, 114], need: [255, 190, 107], other: [106, 218, 207], sel: [20, 32, 30], lift: [34, 34, 26], card: [12, 20, 19], bar: [12, 20, 19], edge: [34, 49, 46], people: PEOPLE };
        let wagon = Pal { bg: [9, 17, 18], card: [13, 26, 25], bar: [6, 12, 13], edge: [44, 70, 64], faint: [30, 48, 45], sel: [24, 43, 40], soft: [142, 162, 153], ..quiet.clone() };
        let q = &quiet;
        let raw = [q.bg, [17, 28, 26], q.sel, q.faint, q.ink, q.soft, q.other, [186, 148, 255], q.flow, [255, 142, 178], q.need, [120, 178, 255], PEOPLE[0], PEOPLE[7], PEOPLE[8], PEOPLE[9]];
        Theme { id: "swamp".into(), name: "swamp".into(), quiet, wagon, raw }
    }

    fn of(id: &str, name: &str, raw: [Rgb; 16]) -> Theme {
        let [bg, card, sel, border, ink, soft, cpu, ram, gpu, vram, warn, info, a, b, c, d] = raw;
        // A few themes keep their quietest text darker than small print can be.
        let mut soft = soft;
        for _ in 0..12 { if contrast(soft, bg) >= 4.0 { break } soft = mix(soft, ink, 0.15) }
        let faint = if contrast(border, bg) < 1.25 { mix(border, ink, 0.12) } else { border };
        let quiet = Pal { bg, ink, soft, faint, flow: gpu, need: warn, other: cpu, sel, lift: mix(bg, warn, 0.10), card: bg, bar: bg, edge: faint, people: [a, gpu, ram, cpu, vram, warn, info, b, c, d, soft, mix(gpu, warn, 0.5)] };
        let wagon = Pal { card, bar: mix(bg, [0; 3], 0.3), edge: mix(border, ink, 0.12), ..quiet.clone() };
        Theme { id: id.into(), name: name.into(), quiet, wagon, raw }
    }

    /// One theme file: `key = value` lines, colours as #RRGGBB. Anything it doesn't know or can't read is skipped.
    fn read(id: &str, text: &str, others: &[Theme], find: &dyn Fn(&str) -> Option<String>, depth: usize) -> Theme {
        let pairs: Vec<(&str, &str)> = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.starts_with(['#', ';', '['])).filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
        let get = |k: &str| pairs.iter().rev().find(|p| p.0.eq_ignore_ascii_case(k)).map(|p| p.1);
        let base = get("extends").map(|b| b.to_ascii_lowercase()).filter(|b| b != id);
        let mut raw = base.and_then(|b| others.iter().find(|t| t.id == b).map(|t| t.raw).or_else(|| (depth < 4).then(|| find(&b)).flatten().map(|t| Theme::read(&b, &t, others, find, depth + 1).raw))).unwrap_or_else(|| Theme::swamp().raw);
        for (spot, k) in raw.iter_mut().zip(KEYS) { if let Some(c) = get(k).and_then(hex) { *spot = c } }
        let name = crate::text::clip(&crate::text::tidy(get("name").unwrap_or(id)), 24);
        Theme::of(id, if name.is_empty() { id } else { &name }, raw)
    }
}

fn good_id(id: &str) -> bool { (1..=48).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') }

fn read_small(p: &Path) -> Option<String> {
    if !p.metadata().ok()?.is_file() { return None }
    let mut s = String::new();
    std::fs::File::open(p).ok()?.take(64 * 1024).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Where the person's own themes are.
pub fn folder() -> Option<PathBuf> {
    if cfg!(windows) { return Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Chode Industries").join("themes")) }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(config.join("file-hole").join("themes"))
}

/// Everything there is to choose from. `mine` is a file or a name from the command line; its place in the list comes back too.
pub fn load(dir: Option<&Path>, mine: Option<&str>) -> Result<(Vec<Theme>, usize), String> {
    let mut all = vec![Theme::swamp()];
    all.extend(SHARED.iter().map(|(id, name, c)| { let mut raw = [[0; 3]; 16]; for (r, h) in raw.iter_mut().zip(c.split(' ')) { *r = hex(h).unwrap_or_default() } Theme::of(id, name, raw) }));
    let find = |id: &str| if good_id(id) { read_small(&dir?.join(format!("{id}.ini"))) } else { None };
    let mut ids: Vec<String> = dir.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().take(500).filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".ini")?.to_string())).filter(|i| good_id(i)).collect();
    ids.sort();
    for id in ids.iter().take(64) {
        let Some(text) = find(id) else { continue };
        let low = id.to_ascii_lowercase();
        let t = Theme::read(&low, &text, &all, &find, 0);
        match all.iter_mut().find(|t| t.id == low) { Some(old) => *old = t, None => all.push(t) }
    }
    let Some(mine) = mine else { return Ok((all, 0)) };
    if let Some(i) = all.iter().position(|t| t.id == mine.to_ascii_lowercase()) { return Ok((all, i)) }
    let text = read_small(Path::new(mine)).ok_or_else(|| format!("No theme called that, and no such file. There are: {}.", all.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", ")))?;
    let id = Path::new(mine).file_stem().and_then(|s| s.to_str()).unwrap_or("mine").to_ascii_lowercase();
    all.push(Theme::read(&id, &text, &all, &find, 0));
    let at = all.len() - 1;
    Ok((all, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_reads_well() {
        for t in load(None, None).unwrap().0 { for p in [&t.quiet, &t.wagon] { for (what, c, least) in [("ink", p.ink, 6.0), ("soft", p.soft, 3.9), ("flow", p.flow, 3.0), ("need", p.need, 3.0)] { for ground in [p.bg, p.card] { assert!(contrast(c, ground) >= least, "{} {what} {:.2}", t.id, contrast(c, ground)) } } } }
    }

    #[test]
    fn files_inherit_and_bad_lines_are_skipped() {
        let all = load(None, None).unwrap().0;
        let find = |id: &str| (id == "loop").then(|| "extends = loop2".to_string()).or_else(|| (id == "loop2").then(|| "extends = loop".to_string()));
        let t = Theme::read("marsh", "; note\nname = Marsh\x1b[2J\nextends = nord\ngpu = #A7D991\nwarn = nonsense\nnew_key = 1\n[x]\n", &all, &find, 0);
        assert_eq!((t.name.as_str(), t.quiet.flow, t.quiet.bg), ("Marsh[2J", [0xa7, 0xd9, 0x91], all.iter().find(|t| t.id == "nord").unwrap().quiet.bg));
        assert_eq!(Theme::read("a", "extends = loop", &all, &find, 0).quiet.bg, all[0].quiet.bg, "circles end");
    }
}
