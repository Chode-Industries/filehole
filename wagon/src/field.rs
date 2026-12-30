//! A line of text you can edit. The cursor moves over whole characters, accents and joined emoji included.
use crate::cells::{Grid, Rgb};
use crate::keys::Key;
use crate::text::{gone, width};

#[derive(Clone, Default)]
pub struct Field { bits: Vec<String>, at: usize, max: usize, lines: bool }

/// Splits text into what a person would call characters.
fn split(s: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut join = false;
    for c in s.chars() {
        let sticks = c != '\n' && !c.is_ascii() && (c == '\u{200d}' || width(c.encode_utf8(&mut [0; 4])) == 0 || matches!(c, '\u{1f3fb}'..='\u{1f3ff}'));
        match v.last_mut() { Some(l) if (sticks || join) && l != "\n" => l.push(c), _ => v.push(c.into()) }
        join = c == '\u{200d}';
    }
    v
}

impl Field {
    /// `max` is in characters. `lines`: new lines are allowed.
    pub fn new(s: &str, max: usize, lines: bool) -> Self { let bits = split(s); Field { at: bits.len(), bits, max, lines } }
    pub fn text(&self) -> String { self.bits.concat() }
    pub fn empty(&self) -> bool { self.bits.is_empty() }
    pub fn clear(&mut self) { for b in &mut self.bits { hole_core::wipe_str(b) } self.bits.clear(); self.at = 0 }

    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter_map(|c| match c { '\n' if self.lines => Some('\n'), '\n' | '\t' => Some(' '), '\u{200d}' | '\u{fe0f}' => Some(c), c => (!gone(c)).then_some(c) }).collect();
        let s = if self.lines { s } else { s.trim_matches(|c| c == ' ' && s.len() > 1).into() };
        let left = self.max.saturating_sub(self.text().chars().count());
        let head: String = self.bits[..self.at].concat() + &s.chars().take(left).collect::<String>();
        let tail: String = self.bits[self.at..].concat();
        self.bits = split(&head); self.at = self.bits.len();
        self.bits.extend(split(&tail));
    }

    /// True if the key was for the field.
    pub fn key(&mut self, k: Key) -> bool {
        let (at, n) = (self.at, self.bits.len());
        match k {
            Key::Char(c) => { let mut b = [0; 4]; self.insert_one(c.encode_utf8(&mut b)) }
            Key::AltEnter if self.lines => self.insert("\n"),
            Key::Back => if at > 0 { self.bits.remove(at - 1); self.at -= 1 },
            Key::Delete => if at < n { self.bits.remove(at); },
            Key::Left | Key::Ctrl('b') => self.at = at.saturating_sub(1),
            Key::Right | Key::Ctrl('f') => self.at = (at + 1).min(n),
            Key::Home | Key::Ctrl('a') => self.at = 0,
            Key::End | Key::Ctrl('e') => self.at = n,
            Key::WordLeft => self.at = self.word(),
            Key::WordRight => { while self.at < n && self.bits[self.at] == " " { self.at += 1 } while self.at < n && self.bits[self.at] != " " { self.at += 1 } }
            Key::Ctrl('w') => { let w = self.word(); self.bits.drain(w..at); self.at = w }
            Key::Ctrl('u') => { self.bits.drain(..at); self.at = 0 }
            Key::Ctrl('k') => self.bits.truncate(at),
            _ => return false,
        }
        true
    }

    fn insert_one(&mut self, s: &str) { if s == " " { if self.text().chars().count() < self.max { self.bits.insert(self.at, " ".into()); self.at += 1 } } else { self.insert(s) } }

    fn word(&self) -> usize { let mut i = self.at; while i > 0 && self.bits[i - 1] == " " { i -= 1 } while i > 0 && self.bits[i - 1] != " " { i -= 1 } i }

    /// Draws the part around the cursor. `hint` is shown while it's empty.
    pub fn draw(&self, g: &mut Grid, x: usize, y: usize, w: usize, hint: &str, live: bool, ink: Rgb, soft: Rgb, mark: Rgb) {
        if w < 2 { return }
        let look = |b: &String| if b == "\n" { "↵".to_string() } else { b.clone() };
        let wide = |b: &String| width(&look(b)).max(1);
        // Keep the cursor in view, with the text's start preferred.
        let mut from = 0;
        while self.bits[from..self.at].iter().map(wide).sum::<usize>() + 1 > w { from += 1 }
        let mut at = x;
        if self.bits.is_empty() { if live { g.put(at, y, '▏', mark, None, true); at += 1 } g.text(at, y, w - 1, hint, soft, false); return }
        for (i, b) in self.bits.iter().enumerate().skip(from) {
            if at + wide(b) > x + w { return }
            g.text(at, y, 2, &look(b), if b == "\n" { soft } else { ink }, false);
            if live && i == self.at { g.caret(at, y, wide(b), mark) }
            at += wide(b);
        }
        if live && self.at == self.bits.len() { g.put(at.min(x + w - 1), y, '▏', mark, None, true) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing() {
        let mut f = Field::new("", 20, false);
        for c in "one two".chars() { f.key(Key::Char(c)); }
        f.key(Key::Ctrl('w')); f.insert("e\u{301}👨\u{200d}👩\u{200d}👧!\x1b[2J\n");
        assert_eq!(f.text(), "one e\u{301}👨\u{200d}👩\u{200d}👧![2J");
        for _ in 0..4 { f.key(Key::Back); } f.key(Key::Back); assert_eq!(f.text(), "one e\u{301}", "a family goes in one press");
        f.key(Key::Home); f.key(Key::Delete); f.key(Key::Char('x')); assert_eq!(f.text(), "xne e\u{301}");
        f.insert(&"y".repeat(99)); assert_eq!(f.text().chars().count(), 20);
    }

    #[test]
    fn the_cursor_stays_in_view() {
        let mut f = Field::new(&"日本語 text ".repeat(9), 500, false);
        for _ in 0..200 { f.key(Key::Left); let mut g = Grid::new(20, 1, [0; 3]); f.draw(&mut g, 3, 0, 12, "", true, [9; 3], [9; 3], [9; 3]); assert!(g.plain().contains('▏') || g.cells.iter().any(|c| c.flip), "{}", g.plain()); assert_eq!(g.cells[0].ch, ' '); assert_eq!(g.cells[16].ch, ' ') }
    }
}
