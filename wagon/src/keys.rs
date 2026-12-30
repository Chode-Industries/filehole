//! From the bytes a terminal sends to keys and pastes. No terminal needed, so all of it is tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Char(char), Ctrl(char), Alt(char), Enter, AltEnter, Esc, Tab, BackTab, Back, Delete, Up, Down, Left, Right, WordLeft, WordRight, Home, End, PageUp, PageDown, F(u8) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input { Key(Key), Paste(String), Resize, /// Someone wants the program gone: a signal, a closed window, a lost line.
    Close }

/// Longest paste taken. The rest is dropped.
const LONGEST: usize = 256 * 1024;

#[derive(Default)]
pub struct Parser { bytes: Vec<u8>, paste: Option<Vec<u8>> }

impl Parser {
    pub fn waiting(&self) -> bool { !self.bytes.is_empty() }

    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Input>) {
        // Terminals that don't mark pastes still send them in one go. Typing, even with a key held down, doesn't look like this.
        if self.bytes.is_empty() && self.paste.is_none() && bytes.len() >= 12 && !bytes.contains(&27) && bytes.iter().any(|b| *b != bytes[0]) {
            if let Ok(s) = std::str::from_utf8(bytes) { out.push(Input::Paste(newlines(s))); return }
        }
        self.bytes.extend_from_slice(bytes);
        self.take(false, out);
    }

    /// Nothing more came for a moment, so a lone Esc is the Esc key.
    pub fn settle(&mut self, out: &mut Vec<Input>) { self.take(true, out) }

    fn take(&mut self, last: bool, out: &mut Vec<Input>) {
        const END: &[u8] = b"\x1b[201~";
        let mut from = 0;
        while from < self.bytes.len() {
            let rest = &self.bytes[from..];
            if let Some(held) = &mut self.paste {
                let end = rest.windows(END.len()).position(|w| w == END);
                // Keep back what may be the start of the end mark.
                let n = end.unwrap_or_else(|| rest.len() - (1..END.len()).rev().find(|&k| rest.ends_with(&END[..k])).unwrap_or(0));
                held.extend(rest[..n].iter().take(LONGEST.saturating_sub(held.len())));
                from += n;
                if end.is_none() { break }
                from += END.len();
                let text = self.paste.take().unwrap_or_default();
                out.push(Input::Paste(newlines(&String::from_utf8_lossy(&text))));
                continue;
            }
            if rest.starts_with(b"\x1b[200~") { self.paste = Some(Vec::new()); from += 6; continue }
            match one(rest) {
                Some((n, key)) => { from += n; out.extend(key.map(Input::Key)) }
                None if last => { if rest[0] == 27 && rest.len() <= 2 { out.push(Input::Key(Key::Esc)) } from = self.bytes.len() }
                None => break,
            }
        }
        self.bytes.drain(..from);
    }
}

fn newlines(s: &str) -> String { s.replace("\r\n", "\n").replace('\r', "\n") }

/// The next key and how many bytes it took, or None when some are still to come.
fn one(b: &[u8]) -> Option<(usize, Option<Key>)> {
    Some(match b[0] {
        27 => match *b.get(1)? {
            b'[' => {
                let end = match b[2..].iter().position(|c| !(0x20..=0x3f).contains(c)) { Some(i) => i + 2, None if b.len() > 64 => return Some((b.len(), None)), None => return None };
                // A broken sequence: drop it, but keep the Esc that cut it short.
                if !(0x40..=0x7e).contains(&b[end]) { return Some((end, None)) }
                // Mouse reports in the old form carry three more bytes.
                if b[end] == b'M' && end == 2 { return (b.len() >= 6).then_some((6, None)) }
                (end + 1, csi(&b[2..end], b[end]))
            }
            b'O' => (3, csi(b"", *b.get(2)?)),
            // Answers to questions nobody asked: read to their end and drop them.
            b']' | b'P' | b'_' | b'^' => match (2..b.len()).find(|&i| b[i] == 7 || (b[i] == b'\\' && b[i - 1] == 27)) { Some(i) => (i + 1, None), None if b.len() > 4096 => (b.len(), None), None => return None },
            27 => (1, Some(Key::Esc)),
            b'\r' | b'\n' => (2, Some(Key::AltEnter)),
            8 | 127 => (2, Some(Key::Ctrl('w'))),
            _ => { let (n, k) = one(&b[1..])?; (n + 1, match k { Some(Key::Char('b')) => Some(Key::WordLeft), Some(Key::Char('f')) => Some(Key::WordRight), Some(Key::Char(c)) => Some(Key::Alt(c)), other => other }) }
        },
        b'\r' => (1, Some(Key::Enter)),
        // Ctrl+J, and Shift+Enter in some terminals: a new line in the text.
        b'\n' => (1, Some(Key::AltEnter)),
        b'\t' => (1, Some(Key::Tab)),
        8 | 127 => (1, Some(Key::Back)),
        c @ 1..=26 => (1, Some(Key::Ctrl((b'a' + c - 1) as char))),
        28 => (1, Some(Key::Ctrl('\\'))),
        c @ 32..=126 => (1, Some(Key::Char(c as char))),
        c @ 0xc2..=0xf4 => {
            let n = if c < 0xe0 { 2 } else if c < 0xf0 { 3 } else { 4 };
            let have = &b[..b.len().min(n)];
            if have[1..].iter().any(|c| c & 0xc0 != 0x80) { return Some((1, None)) }
            if have.len() < n { return None }
            (n, std::str::from_utf8(have).ok().and_then(|s| s.chars().next()).filter(|c| !crate::text::gone(*c) || *c == '\u{200d}').map(Key::Char))
        }
        _ => (1, None),
    })
}

fn csi(args: &[u8], end: u8) -> Option<Key> {
    let mut nums = args.split(|c| *c == b';').map(|p| std::str::from_utf8(p.split(|c| *c == b':').next()?).ok()?.parse::<u32>().ok());
    let (first, held) = (nums.next().flatten(), nums.next().flatten().unwrap_or(1).saturating_sub(1));
    let (alt, ctrl) = (held & 2 != 0, held & 4 != 0);
    Some(match end {
        b'A' => Key::Up, b'B' => Key::Down,
        b'C' => if ctrl || alt { Key::WordRight } else { Key::Right }, b'D' => if ctrl || alt { Key::WordLeft } else { Key::Left },
        b'H' => Key::Home, b'F' => Key::End, b'Z' => Key::BackTab, b'M' if args.is_empty() => Key::Enter,
        b'P' => Key::F(1), b'Q' => Key::F(2), b'R' => Key::F(3), b'S' => Key::F(4),
        b'~' => match first? { 1 | 7 => Key::Home, 4 | 8 => Key::End, 3 => Key::Delete, 5 => Key::PageUp, 6 => Key::PageDown, n @ 11..=15 => Key::F(n as u8 - 10), n @ 17..=21 => Key::F(n as u8 - 11), n @ 23..=24 => Key::F(n as u8 - 12), _ => return None },
        // Keys spelled out as numbers, from terminals that do that for the odd ones.
        b'u' => match first? {
            13 if held > 0 => Key::AltEnter, 13 => Key::Enter, 27 => Key::Esc, 9 if held & 1 != 0 => Key::BackTab, 9 => Key::Tab, 127 => Key::Back,
            n => { let c = char::from_u32(n).filter(|c| !crate::text::gone(*c))?; if ctrl { Key::Ctrl(c.to_ascii_lowercase()) } else if alt { Key::Alt(c) } else { Key::Char(c) } }
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &mut Parser, b: &[u8]) -> Vec<Input> { let mut v = Vec::new(); p.feed(b, &mut v); v }
    fn keys(b: &[u8]) -> Vec<Key> { let mut p = Parser::default(); let mut v = all(&mut p, b); p.settle(&mut v); v.into_iter().filter_map(|i| if let Input::Key(k) = i { Some(k) } else { None }).collect() }

    #[test]
    fn known_keys() {
        for (b, k) in [(b"a".as_slice(), Key::Char('a')), (b"\r", Key::Enter), (b"\x1b", Key::Esc), (b"\x1b[A", Key::Up), (b"\x1bOB", Key::Down), (b"\x1b[1;5C", Key::WordRight), (b"\x1b[3~", Key::Delete), (b"\x1b[15~", Key::F(5)), (b"\x1b[24~", Key::F(12)), (b"\x1bOP", Key::F(1)),
            (b"\x1b[Z", Key::BackTab), (b"\x03", Key::Ctrl('c')), (b"\x1bx", Key::Alt('x')), (b"\x1b\r", Key::AltEnter), (b"\x1b[46;5u", Key::Ctrl('.')), ("é".as_bytes(), Key::Char('é')), ("🎉".as_bytes(), Key::Char('🎉')), (b"\x7f", Key::Back)] { assert_eq!(keys(b), [k], "{b:?}") }
        assert_eq!(keys(b"\x1b\x1b"), [Key::Esc, Key::Esc]);
        assert_eq!(keys(b"\x1b[<64;3;4Mq"), [Key::Char('q')]);
        assert_eq!(keys(b"\x1b]11;rgb:0/0/0\x07q"), [Key::Char('q')]);
        assert_eq!(keys(b"\x1b[1\x1b[A"), [Key::Up]);
    }

    #[test]
    fn a_slow_line_can_cut_anything_anywhere() {
        let whole = "aé\x1b[A\x1b[200~x\x1b[2y\nz\x1b[201~\x1b[1;5Db".as_bytes();
        let mut p = Parser::default(); let want = all(&mut p, whole);
        assert_eq!(want.len(), 6);
        for cut in 1..whole.len() { let mut p = Parser::default(); let mut v = all(&mut p, &whole[..cut]); v.extend(all(&mut p, &whole[cut..])); assert_eq!(v, want, "cut at {cut}") }
        let mut p = Parser::default(); let v: Vec<Input> = whole.iter().flat_map(|b| all(&mut p, &[*b])).collect(); assert_eq!(v, want);
    }

    #[test]
    fn unmarked_pastes() {
        let mut p = Parser::default();
        assert_eq!(all(&mut p, b"https://a.example/#k=1"), [Input::Paste("https://a.example/#k=1".into())]);
        assert_eq!(all(&mut p, b"jjjjjjjjjjjjjjjjjj").len(), 18, "a held key is not a paste");
    }

    #[test]
    fn rubbish_never_hangs_or_panics() {
        let mut x = 7u32; let mut p = Parser::default();
        for _ in 0..20_000 { let b: Vec<u8> = (0..x % 9 + 1).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); if x >> 29 == 0 { 27 } else if x >> 30 == 1 { b'[' } else { (x >> 16) as u8 } }).collect(); let mut v = all(&mut p, &b); if x & 7 == 0 { p.settle(&mut v) } assert!(p.bytes.len() < 5000) }
    }
}
