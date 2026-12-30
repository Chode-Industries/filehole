//! Reading what others send.
use serde_json::Value;

/// None unless it's JSON, not too deep, and nothing follows it.
pub fn parse(text: &str) -> Option<Value> { serde_json::from_str(text).ok() }

/// A whole number that every program reads the same.
pub fn whole(v: &Value) -> Option<u64> { v.as_u64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64)).filter(|n| *n < 1 << 53) }

/// Length as text boxes count it.
pub fn units(s: &str) -> usize { s.chars().map(char::len_utf16).sum() }
