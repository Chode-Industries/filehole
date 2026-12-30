//! A small file browser: type to filter, mark things in as many folders as you like, or paste and drop paths.
use crate::field::Field;
use crate::keys::Key;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub path: PathBuf, pub name: String, pub folder: bool, pub size: u64 }

type Listing = Result<(Vec<Item>, bool), String>;
/// More than anyone scrolls through. The filter searches these.
const MOST: usize = 20_000;

pub struct Picker { pub dir: PathBuf, items: Vec<Item>, pub shown: Vec<usize>, pub cut: bool, pub at: usize, pub filter: Field, pub marked: Vec<Item>, /// Choosing one folder to save in, instead of things to send.
    pub folders: bool, pub error: String, reading: Option<Receiver<Listing>>, came_from: Option<String> }

pub enum Says { Nothing, Back, These(Vec<Item>) }

fn item(path: PathBuf) -> Option<Item> {
    let m = std::fs::metadata(&path).ok()?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    Some(Item { path, name, folder: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() } })
}

fn list(dir: &Path, folders: bool) -> Listing {
    // On Windows, one step above C:\ is the list of drives.
    if dir.as_os_str().is_empty() { return Ok((crate::sys::drives().into_iter().map(|p| Item { name: p.display().to_string(), path: p, folder: true, size: 0 }).collect(), false)) }
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|_| "This folder can’t be opened.".to_string())?.flatten() {
        if v.len() == MOST { return Ok((sorted(v), true)) }
        if let Some(i) = item(e.path()).filter(|i| i.folder || !folders) { v.push(i) }
    }
    Ok((sorted(v), false))
}

fn sorted(mut v: Vec<Item>) -> Vec<Item> { v.sort_by_cached_key(|i| (!i.folder, i.name.to_lowercase())); v }

impl Picker {
    pub fn new(dir: PathBuf, folders: bool) -> Self {
        let mut p = Picker { dir: PathBuf::new(), items: Vec::new(), shown: Vec::new(), cut: false, at: 0, filter: Field::new("", 80, false), marked: Vec::new(), folders, error: String::new(), reading: None, came_from: None };
        p.go(dir);
        p
    }

    /// One with invented contents, for pictures and tests.
    pub fn made(dir: PathBuf, items: Vec<Item>, folders: bool) -> Self {
        let mut p = Picker { dir, items: items.into_iter().filter(|i| i.folder || !folders).collect(), shown: Vec::new(), cut: false, at: 0, filter: Field::new("", 80, false), marked: Vec::new(), folders, error: String::new(), reading: None, came_from: None };
        p.sift();
        p
    }

    /// Reads on a thread of its own, so a slow or dead network drive never freezes the screen.
    fn go(&mut self, dir: PathBuf) {
        let (tx, rx) = channel();
        let (d, f) = (dir.clone(), self.folders);
        (self.dir, self.reading, self.at) = (dir, Some(rx), 0);
        (self.items, self.shown) = (Vec::new(), Vec::new());
        self.filter.clear();
        self.error.clear();
        std::thread::spawn(move || { let _ = tx.send(list(&d, f)); });
    }

    pub fn reading(&self) -> bool { self.reading.is_some() }

    /// True when a listing just came in.
    pub fn tick(&mut self) -> bool {
        let Some(rx) = &self.reading else { return false };
        let got = match rx.try_recv() { Ok(l) => l, Err(TryRecvError::Empty) => return false, Err(_) => Err("This folder can’t be opened.".into()) };
        self.reading = None;
        match got { Ok((v, cut)) => (self.items, self.cut) = (v, cut), Err(e) => self.error = e }
        self.sift();
        if let Some(name) = self.came_from.take() { self.at = self.shown.iter().position(|&i| self.items[i].name == name).unwrap_or(0) }
        true
    }

    fn sift(&mut self) {
        let f = self.filter.text().to_lowercase();
        let hidden = f.starts_with('.');
        self.shown = (0..self.items.len()).filter(|&i| { let n = self.items[i].name.to_lowercase(); n.contains(&f) && (hidden || !n.starts_with('.')) }).collect();
        // What starts with the filter comes first.
        if !f.is_empty() { self.shown.sort_by_key(|&i| !self.items[i].name.to_lowercase().starts_with(&f)) }
        self.at = self.at.min(self.shown.len().saturating_sub(1));
    }

    pub fn row(&self, i: usize) -> &Item { &self.items[self.shown[i]] }
    pub fn is_marked(&self, i: &Item) -> bool { self.marked.iter().any(|m| m.path == i.path) }
    fn here(&self) -> Option<Item> { self.shown.get(self.at).map(|&i| self.items[i].clone()) }

    fn mark(&mut self, i: Item) { match self.marked.iter().position(|m| m.path == i.path) { Some(k) => { self.marked.remove(k); } None => self.marked.push(i) } }

    pub fn up(&mut self) {
        let name = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        let above = match self.dir.parent() { Some(p) if !self.dir.as_os_str().is_empty() => p.to_path_buf(), _ if cfg!(windows) && !self.dir.as_os_str().is_empty() => PathBuf::new(), _ => return };
        self.came_from = name.or_else(|| Some(self.dir.display().to_string()));
        self.go(above);
    }

    pub fn key(&mut self, k: Key, page: usize) -> Says {
        let n = self.shown.len();
        match k {
            Key::Esc if !self.filter.empty() => { self.filter.clear(); self.sift() }
            Key::Esc => return Says::Back,
            Key::Up => self.at = self.at.saturating_sub(1),
            Key::Down => self.at = (self.at + 1).min(n.saturating_sub(1)),
            Key::PageUp => self.at = self.at.saturating_sub(page.max(1)),
            Key::PageDown => self.at = (self.at + page.max(1)).min(n.saturating_sub(1)),
            Key::Home => self.at = 0,
            Key::End => self.at = n.saturating_sub(1),
            Key::Left => self.up(),
            Key::Back if self.filter.empty() => self.up(),
            Key::Right => if let Some(i) = self.here().filter(|i| i.folder) { self.go(i.path) },
            Key::Char(' ') if !self.folders => { if let Some(i) = self.here() { self.mark(i); self.at = (self.at + 1).min(n.saturating_sub(1)) } }
            Key::Ctrl('a') if !self.folders => {
                let all: Vec<Item> = self.shown.iter().map(|&i| self.items[i].clone()).collect();
                if all.iter().all(|i| self.is_marked(i)) { self.marked.retain(|m| !all.contains(m)) } else { for i in all { if !self.is_marked(&i) { self.marked.push(i) } } }
            }
            Key::Tab => return self.done(),
            Key::Enter => match self.here() {
                Some(i) if i.folder => self.go(i.path),
                Some(i) => { if !self.is_marked(&i) { self.marked.push(i) } return self.done() }
                None => if !self.marked.is_empty() { return self.done() },
            },
            k => if self.filter.key(k) { self.at = 0; self.sift() },
        }
        Says::Nothing
    }

    fn done(&mut self) -> Says {
        if self.folders { return if self.dir.as_os_str().is_empty() { Says::Nothing } else { Says::These(item(self.dir.clone()).into_iter().collect()) } }
        if self.marked.is_empty() { Says::Nothing } else { Says::These(std::mem::take(&mut self.marked)) }
    }

    /// Paths pasted or dropped on the window are marked, or opened when a folder is wanted. False: none of it exists.
    pub fn paste(&mut self, s: &str) -> bool {
        let got = existing(s);
        if got.is_empty() { self.filter.insert(s); self.sift(); return false }
        if self.folders { if let Some(i) = got.into_iter().find(|i| i.folder) { self.go(i.path) } return true }
        for i in got { if !self.is_marked(&i) { self.marked.push(i) } }
        true
    }
}

/// The files and folders a piece of pasted text names, whichever way the terminal wrote them down.
pub fn existing(s: &str) -> Vec<Item> {
    if s.len() > 256 * 1024 { return Vec::new() }
    let one = |p: &str| { let p = PathBuf::from(p); if p.is_absolute() { item(p) } else { None } };
    // One plain path a line, spaces and all, or several quoted or escaped ones in a line.
    s.lines().map(str::trim).filter(|l| !l.is_empty()).flat_map(|l| match one(l) { Some(i) => vec![i], None => words(l).iter().filter_map(|w| one(w)).collect() }).take(1000).collect()
}

/// Splits like a shell would, and undoes file:// addresses. On Windows a backslash is just a backslash.
fn words(s: &str) -> Vec<String> {
    let (mut v, mut w, mut quote, mut some) = (Vec::new(), String::new(), None, false);
    let mut c = s.chars();
    while let Some(ch) = c.next() {
        match (quote, ch) {
            (Some(q), ch) if ch == q => quote = None,
            (None, '"' | '\'') => { quote = Some(ch); some = true }
            (None | Some('"'), '\\') if !cfg!(windows) => { w.extend(c.next()); some = true }
            (None, ' ' | '\t') => { if some { v.push(std::mem::take(&mut w)) } some = false }
            _ => { w.push(ch); some = true }
        }
    }
    if some { v.push(w) }
    v.into_iter().map(|w| match w.strip_prefix("file://") {
        Some(p) => { let p = percent(p.strip_prefix("localhost").unwrap_or(p)); if cfg!(windows) { p.trim_start_matches('/').replace('/', "\\") } else { p } }
        None => w,
    }).collect()
}

fn percent(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) { (b'%', Some(v)) => { out.push(v); i += 3 } (c, _) => { out.push(c); i += 1 } }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(p: &mut Picker) { for _ in 0..500 { if p.tick() || !p.reading() { return } std::thread::sleep(std::time::Duration::from_millis(5)) } panic!("never read") }

    #[test]
    fn browsing_marking_and_pasting() {
        let d = std::env::temp_dir().join(format!("pw-picker-{}", std::process::id()));
        std::fs::create_dir_all(d.join("goat photos")).unwrap();
        for n in ["b.txt", "a file.mov", ".secret", "日本 🎉.zip"] { std::fs::write(d.join(n), b"xx").unwrap() }
        std::fs::write(d.join("goat photos/1.jpg"), b"x").unwrap();
        let mut p = Picker::new(d.clone(), false); settle(&mut p);
        assert_eq!((0..p.shown.len()).map(|i| p.row(i).name.clone()).collect::<Vec<_>>(), ["goat photos", "a file.mov", "b.txt", "日本 🎉.zip"]);
        p.key(Key::Enter, 5); settle(&mut p); assert_eq!(p.row(0).name, "1.jpg"); p.key(Key::Char(' '), 5);
        p.key(Key::Left, 5); settle(&mut p); assert_eq!((p.at, p.marked.len()), (0, 1));
        for c in "B.t".chars() { p.key(Key::Char(c), 5); } assert_eq!((p.shown.len(), p.row(0).name.as_str()), (1, "b.txt"));
        let Says::These(v) = p.key(Key::Enter, 5) else { panic!() }; assert_eq!(v.len(), 2);
        let q = d.display();
        for (s, n) in [(format!("{q}/a file.mov"), 1), (format!("'{q}/a file.mov' {q}/b.txt "), 2), (format!("{q}/a\\ file.mov"), 1), (format!("file://{q}/a%20file.mov\r\nfile://{q}/b.txt"), 2), ("hello there".into(), 0), ("b.txt".into(), 0)] { if !cfg!(windows) { assert_eq!(existing(&s).len(), n, "{s}") } }
        std::fs::remove_dir_all(d).unwrap();
    }
}
