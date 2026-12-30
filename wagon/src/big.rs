//! Large letters made of half blocks, for the code at the door.
use crate::cells::{Grid, Rgb};

/// Five dots wide, seven high, one byte a row. A to Z, then 0 to 9.
const DOTS: [[u8; 7]; 36] = [
    [14, 17, 17, 31, 17, 17, 17], [30, 17, 17, 30, 17, 17, 30], [14, 17, 16, 16, 16, 17, 14], [30, 17, 17, 17, 17, 17, 30], [31, 16, 16, 30, 16, 16, 31], [31, 16, 16, 30, 16, 16, 16],
    [14, 17, 16, 23, 17, 17, 15], [17, 17, 17, 31, 17, 17, 17], [14, 4, 4, 4, 4, 4, 14], [7, 2, 2, 2, 2, 18, 12], [17, 18, 20, 24, 20, 18, 17], [16, 16, 16, 16, 16, 16, 31],
    [17, 27, 21, 21, 17, 17, 17], [17, 17, 25, 21, 19, 17, 17], [14, 17, 17, 17, 17, 17, 14], [30, 17, 17, 30, 16, 16, 16], [14, 17, 17, 17, 21, 18, 13], [30, 17, 17, 30, 20, 18, 17],
    [15, 16, 16, 14, 1, 1, 30], [31, 4, 4, 4, 4, 4, 4], [17, 17, 17, 17, 17, 17, 14], [17, 17, 17, 17, 17, 10, 4], [17, 17, 17, 21, 21, 27, 17], [17, 17, 10, 4, 10, 17, 17],
    [17, 17, 10, 4, 4, 4, 4], [31, 1, 2, 4, 8, 16, 31],
    [14, 17, 19, 21, 25, 17, 14], [4, 12, 4, 4, 4, 4, 14], [14, 17, 1, 2, 4, 8, 31], [31, 2, 4, 2, 1, 17, 14], [2, 6, 10, 18, 31, 2, 2], [31, 16, 30, 1, 1, 17, 14], [6, 8, 16, 30, 17, 17, 14], [31, 1, 2, 4, 8, 8, 8], [14, 17, 17, 14, 17, 17, 14], [14, 17, 17, 15, 1, 2, 12],
];
pub const ROWS: usize = 4;

fn dots(c: char) -> Option<&'static [u8; 7]> { match c.to_ascii_uppercase() { c @ 'A'..='Z' => DOTS.get(c as usize - 65), c @ '0'..='9' => DOTS.get(c as usize - 48 + 26), _ => None } }

/// Columns needed, or None when a character has no large form.
pub fn width(s: &str) -> Option<usize> { let mut n = 0; for c in s.chars() { n += if c == ' ' { 5 } else { dots(c)?; 6 } } Some(usize::saturating_sub(n, 1)) }

pub fn draw(g: &mut Grid, x: usize, y: usize, s: &str, ink: Rgb) {
    let mut at = x;
    for c in s.chars() {
        let Some(d) = dots(c) else { at += 5; continue };
        for row in 0..ROWS { for i in 0..5 {
            let on = |r: usize| d.get(r).is_some_and(|b| b >> (4 - i) & 1 == 1);
            let ch = match (on(row * 2), on(row * 2 + 1)) { (true, true) => '█', (true, false) => '▀', (false, true) => '▄', _ => continue };
            g.put(at + i, y + row, ch, ink, None, false);
        } }
        at += 6;
    }
}
