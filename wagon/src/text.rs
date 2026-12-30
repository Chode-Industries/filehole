//! Text as the terminal will show it: how wide it is, how to cut and fold it, and what never gets through.
//! Everything drawn goes through `glyphs`, so nothing a stranger types can steer the terminal or hide from view.
use crate::widths::{GONE, MARK, WIDE};

/// One thing that takes up cells: a character with at most two accents.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Glyph { pub ch: char, pub marks: [char; 2], pub wide: bool }
pub const NONE: char = '\0';

impl Glyph { pub fn cells(&self) -> usize { 1 + self.wide as usize } }

fn within(table: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    table.binary_search_by(|&(a, b)| if b < c { std::cmp::Ordering::Less } else if a > c { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }).is_ok()
}

/// Invisible, or able to steer the terminal.
pub fn gone(c: char) -> bool { if c.is_ascii() { c.is_ascii_control() } else { within(&GONE, c) } }

/// Terminals disagree about joined emoji, flags and skin tones, so those are shown in a form that has one width everywhere.
pub fn glyphs(s: &str) -> impl Iterator<Item = Glyph> + '_ {
    let mut chars = s.chars().peekable();
    let mut joined = false;
    std::iter::from_fn(move || loop {
        let c = chars.next()?;
        let c = match c { '\t' | '\n' | '\r' => ' ', '\u{1f1e6}'..='\u{1f1ff}' => (b'A' + (c as u32 - 0x1f1e6) as u8) as char, _ => c };
        if c == '\u{200d}' { joined = true; continue }
        if gone(c) || within(&MARK, c) || matches!(c, '\u{1f3fb}'..='\u{1f3ff}') { continue }
        let wide = !c.is_ascii() && within(&WIDE, c);
        // The rest of a joined emoji: a family becomes its first member.
        if std::mem::take(&mut joined) && wide { continue }
        let mut g = Glyph { ch: c, marks: [NONE; 2], wide };
        while let Some(&m) = chars.peek() {
            if m.is_ascii() || !within(&MARK, m) { break }
            chars.next();
            if let Some(spot) = g.marks.iter_mut().find(|p| **p == NONE) { *spot = m }
        }
        return Some(g);
    })
}

pub fn width(s: &str) -> usize { if s.bytes().all(|b| (32..127).contains(&b)) { s.len() } else { glyphs(s).map(|g| g.cells()).sum() } }

fn push(out: &mut String, g: Glyph) { out.push(g.ch); out.extend(g.marks.iter().filter(|m| **m != NONE)) }

/// As much of the start as fits, with an ellipsis when something is missing.
pub fn clip(s: &str, max: usize) -> String {
    if width(s) <= max { return s.into() }
    let (mut out, mut n) = (String::new(), 0);
    if max == 0 { return out }
    for g in glyphs(s) { if n + g.cells() > max - 1 { break } n += g.cells(); push(&mut out, g) }
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// As much of the end as fits.
pub fn tail(s: &str, max: usize) -> String {
    let all: Vec<Glyph> = glyphs(s).collect();
    let (mut n, mut from) = (0, all.len());
    while from > 0 && n + all[from - 1].cells() <= max { from -= 1; n += all[from].cells() }
    let mut out = String::new();
    for g in &all[from..] { push(&mut out, *g) }
    out
}

/// Cuts a file name in the middle, so its ending (and so its kind) stays readable.
pub fn clip_name(s: &str, max: usize) -> String {
    if width(s) <= max { return s.into() }
    if max < 9 { return clip(s, max) }
    let back = tail(s, (max / 3).min(12));
    let mut front = clip(s, max - width(&back));
    if !front.ends_with('…') { front.push('…') }
    front + &back
}

/// Folds text into lines, at spaces where it can. A newline in the text starts a new line.
pub fn wrap(s: &str, max: usize) -> Vec<String> {
    let max = max.max(2);
    let mut lines = Vec::new();
    for para in s.split('\n') {
        let (mut line, mut n) = (String::new(), 0);
        for word in para.split_inclusive(' ') {
            let w = width(word.trim_end());
            if n > 0 && n + w > max { lines.push(std::mem::take(&mut line)); n = 0 }
            if w <= max { line += word; n += width(word); continue }
            for g in glyphs(word) { if n + g.cells() > max { lines.push(std::mem::take(&mut line)); n = 0 } push(&mut line, g); n += g.cells() }
        }
        lines.push(line);
    }
    for l in &mut lines { l.truncate(l.trim_end().len()) }
    lines
}

/// One line, nothing invisible, no double spaces: for names, notes and paths before they're sent.
pub fn tidy(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !gone(*c) || *c == '\u{200d}').collect();
    s.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        for (s, n) in [("abc", 3), ("héé", 3), ("he\u{301}", 2), ("日本", 4), ("🎉", 2), ("👨\u{200d}👩\u{200d}👧", 2), ("👍🏽", 2), ("🇫🇷", 2), ("❤\u{fe0f}", 1), ("\u{1112}\u{1161}\u{11ab}", 2), ("a\u{202e}b", 2)] { assert_eq!(width(s), n, "{s:?}") }
    }

    #[test]
    fn nothing_steers_the_terminal() {
        let all: String = (0..=0x10ffffu32).filter_map(char::from_u32).collect();
        for g in glyphs(&all) { for c in [g.ch, g.marks[0], g.marks[1]] { assert!(c == NONE || !gone(c), "{c:?}") } }
        assert_eq!(glyphs("\x1b]0;x\x07\u{9b}2J").map(|g| g.ch).collect::<String>(), "]0;x2J");
    }

    #[test]
    fn cutting_and_folding_never_go_over() {
        for s in ["Annual_report_final_FINAL_v7 (2).pptx", "日本語のとても長いファイル名です.mov", "🎉🎉🎉🎉🎉🎉🎉🎉🎉.zip", "a"] {
            for n in 0..40 { assert!(width(&clip(s, n)) <= n, "{s} {n}"); assert!(width(&clip_name(s, n)) <= n, "{s} {n} {}", clip_name(s, n)) }
            for n in 2..40 { for l in wrap(s, n) { assert!(width(&l) <= n) } }
        }
        assert_eq!(clip_name("Annual_report_final.pptx", 15), "Annual_re….pptx");
        assert_eq!(wrap("one two\nthree", 5), ["one", "two", "three"]);
    }
}
