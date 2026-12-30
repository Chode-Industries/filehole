//! Chat text: what may be said, how often, and how it's cleaned. The same rules as web/chat.js. Never saved anywhere.
use crate::json::units;
use crate::names::{clean, space};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const LONGEST: usize = 2000;
const LINES: usize = 20;
const RATE: usize = 10;
pub const KEPT: usize = 500;

/// The text as everyone shows it, or None when it isn't fit to show.
pub fn clean_chat(text: &str) -> Option<String> {
    if units(text) > 4 * LONGEST { return None }
    let text = text.replace("\r\n", "\n").replace(['\r', '\u{2028}', '\u{2029}'], "\n").replace('\t', " ");
    let mut lines: Vec<String> = text.split('\n').map(clean).collect();
    // More line breaks than allowed: the rest runs on in the last line.
    if lines.len() > LINES { let rest = lines.split_off(LINES).join(" "); lines.push(rest) }
    let out = lines.join("\n");
    let out = out.trim_matches(space);
    (!out.is_empty() && out.chars().count() <= LONGEST).then(|| out.into())
}

/// At most ten a second from one person. Says whether this one is still allowed.
#[derive(Default)]
pub struct Pace(VecDeque<Instant>);
impl Pace {
    pub fn ok(&mut self, now: Instant) -> bool {
        while self.0.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) { self.0.pop_front(); }
        let fine = self.0.len() < RATE;
        if fine { self.0.push_back(now) }
        fine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaned_like_the_page_does() {
        // Made by web/chat.js itself (tests/vectors.mjs).
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/chat.json")).unwrap();
        for c in v.as_array().unwrap() { assert_eq!(clean_chat(c[0].as_str().unwrap()).unwrap_or_default(), c[1].as_str().unwrap(), "{:?}", c[0]) }
    }

    #[test]
    fn ten_a_second() {
        let (mut p, t) = (Pace::default(), Instant::now());
        assert_eq!((0..15).filter(|i| p.ok(t + Duration::from_millis(i * 10))).count(), 10);
        assert!(!p.ok(t + Duration::from_millis(999)) && p.ok(t + Duration::from_millis(1000)));
    }
}
