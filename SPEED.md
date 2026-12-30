# Speed

Both ends and a simulated line on one small 2-core machine. Good for comparing, not for promising. MB/s once going, Dec 29 2026.

| Line | 32 WebRTC lanes, as in a browser | File Hole |
|---|---|---|
| Same machine | 28 | 411 |
| 40 ms | 24 | 28 |
| 40 ms, 100 Mbit | 5 | 13 |
| 40 ms, 0.1% lost | 10 | 31 |
| 80 ms | 14 | 29 |
| 80 ms, 100 Mbit | 4 | 13 |
| 80 ms, 0.1% lost | 11 | 34 |

QUIC's usual pacing (CUBIC) fell to 1 MB/s with 0.1% lost. BBR was quicker, but threw away 40% of what it sent on the 100 Mbit line. `core/src/steady.rs` is CUBIC that ignores the odd lost packet unless the line also looks full. Two at once share a 100 Mbit line evenly: 6 and 6.

Wi-Fi, made up of a near line that loses a few packets and holds everything up for a random few milliseconds, all the time. Alpha 1 took every hold-up for a full line. Dec 30 2026.

| Line | Alpha 1 | Now |
|---|---|---|
| 400 Mbit, up to 15 ms, 0.05% lost | 4 | 21 |
| 400 Mbit, up to 15 ms, 0.2% lost | 2 | 16 |
| 400 Mbit, up to 30 ms, 0.2% lost | not measured | 23 |
| 150 Mbit, up to 30 ms, 0.2% lost | not measured | 14 |

    cargo test --release -p hole-core --test distance far -- --ignored --nocapture --test-threads=1
    cargo test --release -p hole-core --test distance wifi -- --ignored --nocapture
