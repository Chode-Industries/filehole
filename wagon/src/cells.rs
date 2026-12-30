//! A grid of terminal cells, written out as only what changed since the last frame.
use crate::text::{self, clip, glyphs, width, Glyph, NONE};
use std::fmt::Write;

pub type Rgb = [u8; 3];
/// The right half of a two-cell character.
const HALF: char = '\u{1}';

/// `flip` is for screens without colour, where a tinted background would vanish.
#[derive(Clone, Copy, PartialEq)]
pub struct Cell { pub ch: char, pub marks: [char; 2], pub fg: Rgb, pub bg: Rgb, pub bold: bool, pub flip: bool }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Colours { True, Many, Few, None }

/// `runs_on` marks rows that continue the one above, so selecting them with the mouse gives one line.
pub struct Grid { pub w: usize, pub h: usize, pub cells: Vec<Cell>, pub runs_on: Vec<bool> }

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

impl Grid {
    pub fn new(w: usize, h: usize, bg: Rgb) -> Self { Grid { w, h, cells: vec![Cell { ch: ' ', marks: [NONE; 2], fg: bg, bg, bold: false, flip: false }; w * h], runs_on: vec![false; h] } }

    fn set(&mut self, x: usize, y: usize, g: Glyph, fg: Rgb, bg: Option<Rgb>, bold: bool) {
        if y >= self.h || x + g.cells() > self.w { return }
        let i = y * self.w + x;
        let last = i + g.cells() - 1;
        // Never leave half a wide character behind.
        if self.cells[i].ch == HALF && x > 0 { self.cells[i - 1].ch = ' ' }
        if x + g.cells() < self.w && self.cells[last + 1].ch == HALF { self.cells[last + 1].ch = ' ' }
        for k in i..=last {
            let old = self.cells[k];
            self.cells[k] = Cell { ch: if k == i { g.ch } else { HALF }, marks: if k == i { g.marks } else { [NONE; 2] }, fg, bg: bg.unwrap_or(old.bg), bold, flip: old.flip };
        }
    }

    pub fn put(&mut self, x: usize, y: usize, ch: char, fg: Rgb, bg: Option<Rgb>, bold: bool) {
        self.set(x, y, Glyph { ch: if text::gone(ch) { ' ' } else { ch }, marks: [NONE; 2], wide: false }, fg, bg, bold)
    }

    /// Writes text, cut to `max` columns, and returns where it stopped.
    pub fn text(&mut self, x: usize, y: usize, max: usize, s: &str, fg: Rgb, bold: bool) -> usize {
        let max = max.min(self.w.saturating_sub(x));
        let cut; let s = if width(s) > max { cut = clip(s, max); &cut } else { s };
        let mut at = x;
        for g in glyphs(s) { self.set(at, y, g, fg, None, bold); at += g.cells() }
        at
    }

    /// Writes text that ends at column `x`, that one included.
    pub fn right(&mut self, x: usize, y: usize, s: &str, fg: Rgb, bold: bool) { self.text((x + 1).saturating_sub(width(s)), y, x + 1, s, fg, bold); }

    pub fn line(&mut self, x: usize, y: usize, w: usize, fg: Rgb) { for i in x..x + w { self.put(i, y, '─', fg, None, false) } }

    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, bg: Rgb) {
        for j in y..(y + h).min(self.h) { for i in x..(x + w).min(self.w) { self.put(i, j, ' ', bg, Some(bg), false); self.cells[j * self.w + i].flip = false } }
    }

    /// A tinted strip that still stands out without colour.
    pub fn strip(&mut self, x: usize, y: usize, w: usize, bg: Rgb) {
        self.fill(x, y, w, 1, bg);
        if y < self.h { for i in x..(x + w).min(self.w) { self.cells[y * self.w + i].flip = true } }
    }

    /// The cursor on top of a character: its colours swapped.
    pub fn caret(&mut self, x: usize, y: usize, w: usize, mark: Rgb) {
        if y < self.h { for i in x..(x + w).min(self.w) { let c = &mut self.cells[y * self.w + i]; (c.fg, c.bg, c.flip) = (c.bg, mark, true) } }
    }

    /// Everything, for a picture; or only the changes from `old`, for a live screen.
    pub fn ansi(&self, old: Option<&Grid>, live: bool, colours: Colours, o: &mut String) {
        let old = old.filter(|g| g.w == self.w && g.h == self.h);
        if old.is_some_and(|g| g.cells == self.cells && g.runs_on == self.runs_on) { return }
        // A line folded by the terminal itself has to be sent whole.
        let whole = |g: &Grid, y: usize| g.runs_on[y] || g.runs_on.get(y + 1) == Some(&true);
        let mut pen: Option<Cell> = None;
        // Where the cursor surely is. Unknown after anything a terminal might measure differently.
        let mut at: Option<(usize, usize)> = None;
        for y in 0..self.h {
            for x in 0..self.w {
                let i = y * self.w + x;
                let c = self.cells[i];
                if c.ch == HALF || old.is_some_and(|g| g.cells[i] == c && !whole(self, y) && !whole(g, y)) { continue }
                let flows = self.runs_on[y] && x == 0 && y > 0 && at == Some((self.w, y - 1));
                if live && at != Some((x, y)) && !flows { let _ = write!(o, "\x1b[{};{}H", y + 1, x + 1); }
                if pen.is_none_or(|p| (p.fg, p.bg, p.bold, p.flip) != (c.fg, c.bg, c.bold, c.flip)) { style(o, c, pen, colours); pen = Some(c) }
                o.push(c.ch);
                o.extend(c.marks.iter().filter(|m| **m != NONE));
                at = same_everywhere(c).then_some((x + 1, y));
            }
            if !live { o.push_str("\x1b[0m\n"); pen = None }
        }
        if live && pen.is_some() { o.push_str("\x1b[0m") }
    }

    pub fn plain(&self) -> String {
        let mut o = String::new();
        for row in self.cells.chunks(self.w) {
            for c in row { if c.ch != HALF { o.push(c.ch); o.extend(c.marks.iter().filter(|m| **m != NONE)) } }
            o.truncate(o.trim_end_matches(' ').len());
            o.push('\n');
        }
        o
    }
}

fn same_everywhere(c: Cell) -> bool { c.marks[0] == NONE && matches!(c.ch as u32, 32..=126 | 0xa1..=0x17f | 0x2500..=0x259f | 0x2800..=0x28ff) }

/// Sets the pen, writing only what differs from how it was.
fn style(o: &mut String, c: Cell, was: Option<Cell>, colours: Colours) {
    let was = was.filter(|w| (w.bold, w.flip) == (c.bold, c.flip));
    if let (Some(w), Colours::Few | Colours::None) = (was, colours) { if colours == Colours::None || of_16(w.fg) == of_16(c.fg) { return } }
    o.push_str("\x1b[");
    let mut gap = "";
    if was.is_none() { o.push_str(if c.bold { "0;1" } else { "0" }); gap = ";" }
    match colours {
        Colours::True | Colours::Many => for (kind, now, old) in [(38, c.fg, was.map(|w| w.fg)), (48, c.bg, was.map(|w| w.bg))] {
            if old == Some(now) { continue }
            let _ = if colours == Colours::True { write!(o, "{gap}{kind};2;{};{};{}", now[0], now[1], now[2]) } else { write!(o, "{gap}{kind};5;{}", of_256(now)) };
            gap = ";";
        },
        Colours::Few => { let _ = write!(o, "{}{gap}{}", if was.is_none() && c.flip { ";7" } else { "" }, of_16(c.fg)); }
        Colours::None => if c.flip { o.push_str(";7") },
    }
    o.push('m');
}

fn far(a: Rgb, b: Rgb) -> i32 { (0..3).map(|i| (a[i] as i32 - b[i] as i32).pow(2) * [3, 6, 2][i]).sum() }

/// The nearest of the 256 colours every terminal has: a 6x6x6 cube and 24 greys.
fn of_256(c: Rgb) -> u8 {
    const STEP: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6).min_by_key(|&i| (STEP[i] as i32 - v as i32).abs()).unwrap_or(0);
    let k = c.map(near);
    let cube = [STEP[k[0]], STEP[k[1]], STEP[k[2]]];
    let grey = ((c.iter().map(|v| *v as i32).sum::<i32>() / 3 - 8 + 5) / 10).clamp(0, 23);
    let g = (8 + grey * 10) as u8;
    if far([g; 3], c) < far(cube, c) { 232 + grey as u8 } else { (16 + 36 * k[0] + 6 * k[1] + k[2]) as u8 }
}

/// Text only, on the terminal's own background. Faint lines become dark grey, never black on black.
fn of_16(c: Rgb) -> u8 {
    const SET: [(u8, Rgb); 13] = [(90, [90, 100, 96]), (91, [255, 85, 85]), (92, [85, 255, 85]), (93, [255, 255, 85]), (94, [85, 85, 255]), (95, [255, 85, 255]), (96, [85, 255, 255]), (97, [255, 255, 255]), (32, [60, 170, 110]), (33, [190, 150, 40]), (35, [170, 80, 170]), (36, [40, 170, 170]), (37, [170, 175, 172])];
    SET.iter().min_by_key(|(_, k)| far(*k, c)).map_or(37, |s| s.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const K: Rgb = [0; 3];

    #[test]
    fn wide_characters_never_leave_halves() {
        let mut g = Grid::new(6, 1, K);
        g.text(0, 0, 6, "日本語", K, false);
        g.put(1, 0, 'x', K, None, false);
        assert_eq!(g.plain(), " x本語\n");
        g.put(4, 0, 'y', K, None, false);
        assert_eq!(g.plain(), " x本y\n");
        g.text(5, 0, 6, "日", K, false);
        assert!(!g.plain().contains('日'), "half of it wouldn't fit");
    }

    #[test]
    fn only_changes_are_sent() {
        let mut a = Grid::new(20, 3, K); a.text(0, 1, 20, "hello", K, false);
        let mut b = Grid::new(20, 3, K); b.text(0, 1, 20, "hallo", K, false);
        let mut o = String::new(); b.ansi(Some(&a), true, Colours::None, &mut o);
        assert_eq!(o, "\x1b[2;2H\x1b[0ma\x1b[0m");
        o.clear(); b.ansi(Some(&b), true, Colours::True, &mut o); assert_eq!(o, "");
    }

    #[test]
    fn colours_that_have_names() { assert_eq!(of_256([255, 0, 0]), 196); assert_eq!(of_256([18, 18, 18]), 233); assert_eq!(of_16([44, 54, 50]), 90) }
}
