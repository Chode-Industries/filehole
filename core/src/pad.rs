//! Hides how big a transfer really is by rounding it up to one of a few sizes (Padmé: at most about 12% more, 3% here).

/// Everything smaller looks like this much.
pub const LEAST: u64 = 1 << 18;

/// The next size up with few enough significant bits.
pub fn padme(len: u64) -> u64 {
    if len < 2 { return len }
    let e = 63 - len.leading_zeros() as u64;
    let s = e.checked_ilog2().unwrap_or(0) as u64 + 1;
    let mask = (1u64 << e.saturating_sub(s)) - 1;
    len.checked_add(mask).map_or(u64::MAX, |v| v & !mask)
}

/// How many zero bytes to send after `total` real ones.
pub fn pad_for(total: u64) -> u64 { padme(total.max(LEAST)) - total }

/// Is this a pad an honest sender could ask for?
pub fn pad_ok(total: u64, pad: u64) -> bool { pad <= LEAST.max((total / 8).saturating_add(LEAST)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps() {
        // By hand: 9 = 0b1001, E=3, S=2, one bit is rounded away.
        assert_eq!(padme(9), 10);
        assert_eq!(padme(8), 8);
        assert_eq!(padme(LEAST), LEAST);
        // E=18, S=5, z=13: steps of 8 KB from 256 KB up to 512 KB.
        assert_eq!(padme(LEAST + 1), LEAST + 8192);
        assert_eq!(padme(LEAST + 8192), LEAST + 8192);
        assert_eq!(padme(LEAST + 8193), LEAST + 16384);
        assert_eq!(padme((1 << 19) - 1), 1 << 19);
        // E=32, S=6, z=26: past 32 bits, steps of 64 MB.
        assert_eq!(padme((1 << 32) + 1), (1 << 32) + (1 << 26));
    }

    #[test]
    fn never_smaller_always_a_step_and_little_waste() {
        let mut len = 2u64;
        while len < 1 << 45 {
            for l in [len - 1, len, len + 1, len + len / 3, len + len / 7] {
                let p = padme(l);
                assert!(p >= l && padme(p) == p);
                assert!((p - l) as f64 <= l as f64 * 0.12, "{l} {p}");
                if l >= LEAST { assert!((p - l) as f64 <= l as f64 * 0.032, "{l} {p}") }
            }
            len += len / 5 + 1;
        }
    }

    #[test]
    fn what_we_pad_is_what_we_accept() {
        for total in [1, 5, LEAST - 1, LEAST, LEAST + 1, 1 << 30, 100_000_000_001, 20_000_000_000_000] {
            let pad = pad_for(total);
            assert!(pad_ok(total, pad), "{total}");
            assert!(total + pad >= LEAST && padme(total + pad) == total + pad);
        }
        assert!(!pad_ok(1, LEAST + 1) && !pad_ok(1 << 30, (1 << 27) + LEAST + 1) && !pad_ok(u64::MAX, u64::MAX));
    }

    /// The page's JS checks itself against the same file.
    #[test]
    fn same_as_the_page() {
        let v: Vec<(u64, u64)> = serde_json::from_str(include_str!("../tests/padme.json")).unwrap();
        assert!(v.len() > 100);
        for (len, padded) in v { assert_eq!(padme(len), padded, "{len}") }
    }
}
