//! How fast to send. CUBIC, the usual careful way, sees every lost packet as a full line and slows down by a third.
//! Between homes, a few packets in a thousand are lost to Wi-Fi and bad cables, on a line that's far from full, and one
//! connection then crawls. So here a loss only counts when something else says the line is full too: packets take longer
//! than they did, or more than a few in a hundred are lost. A line that is full does both, so others on it still get their share.
//! "Longer" means that even the quickest of the last moments was slow: that's a queue that never empties. On Wi-Fi the usual packet
//! is held up all the time while somebody else has the air, but in between some still get straight through. How much later counts as
//! slow depends on how much the trips jump about anyway: a queue is slow and steady, bad Wi-Fi is all over the place.
use quinn_proto::congestion::{Controller, ControllerFactory, ControllerMetrics, CubicConfig};
use quinn_proto::RttEstimator;
use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOO_MANY: f64 = 0.02; // of what's sent, lost
const ENOUGH: u64 = 200; // packets to look at before believing a share
const START: u64 = 32 * 1200;
const MOMENT: Duration = Duration::from_millis(100); // the quickest of this one and the one before are what counts as now
const MOST: Duration = Duration::from_millis(45); // later than this is slow, however much it jumps about
const MEMORY: Duration = Duration::from_secs(10); // for how long the quickest trip counts, in case the way has changed

#[derive(Default)]
pub struct Steady;

impl ControllerFactory for Steady {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        let mut c = CubicConfig::default();
        c.initial_window(START);
        Box::new(Now { cubic: Arc::new(c).build(now, mtu), mtu: mtu as u64, came: 0, lost: 0, quick: [None; 2], since: now, lately: [None; 2], moment: now, trip: Duration::ZERO, slowest: Duration::ZERO, jumps: Duration::ZERO })
    }
}

struct Now {
    cubic: Box<dyn Controller>,
    mtu: u64,
    came: u64, // bytes, lately
    lost: u64,
    quick: [Option<Duration>; 2], // the quickest trip in the last few seconds, and in those before
    since: Instant,
    lately: [Option<Duration>; 2], // the same, for the last moments
    moment: Instant,
    trip: Duration,
    slowest: Duration, // in this moment
    jumps: Duration, // from the quickest to the slowest of a moment, usually
}

impl Now {
    fn full(&self) -> bool {
        let quick = self.quick.iter().flatten().min().copied().unwrap_or(self.trip);
        let now = self.lately.iter().flatten().min().copied().unwrap_or(self.trip);
        let slow = now > quick + (quick / 4).max(Duration::from_millis(4)).max(self.jumps.min(MOST));
        let all = self.came + self.lost;
        slow || (all > ENOUGH * self.mtu && self.lost as f64 > all as f64 * TOO_MANY)
    }
}

impl Controller for Now {
    fn on_sent(&mut self, now: Instant, bytes: u64, n: u64) { self.cubic.on_sent(now, bytes, n) }

    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, waiting: bool, rtt: &RttEstimator) {
        self.came += bytes;
        // Older news counts for less and less.
        if self.came > self.cubic.window().max(2 * ENOUGH * self.mtu) { self.came /= 2; self.lost /= 2 }
        self.trip = rtt.get();
        if now - self.since > MEMORY { self.quick = [None, self.quick[0]]; self.since = now }
        let t = now.saturating_duration_since(sent);
        if now - self.moment > MOMENT.max(self.trip * 2) {
            if let Some(q) = self.lately[0] { let j = self.slowest.saturating_sub(q); self.jumps = if self.jumps.is_zero() { j } else { (self.jumps * 3 + j) / 4 } }
            self.slowest = Duration::ZERO; self.lately = [None, self.lately[0]]; self.moment = now;
        }
        self.slowest = self.slowest.max(t);
        self.lately[0] = Some(self.lately[0].map_or(t, |q| q.min(t)));
        self.quick[0] = Some(self.quick[0].map_or(t, |q| q.min(t)));
        self.cubic.on_ack(now, sent, bytes, waiting, rtt)
    }

    fn on_end_acks(&mut self, now: Instant, flying: u64, waiting: bool, last: Option<u64>) { self.cubic.on_end_acks(now, flying, waiting, last) }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, lost: u64) {
        self.lost += lost;
        // Routers that say so (0 bytes lost) and long silences are always believed.
        if persistent || lost == 0 || self.full() { self.cubic.on_congestion_event(now, sent, persistent, lost) }
    }

    fn on_mtu_update(&mut self, mtu: u16) { self.mtu = mtu as u64; self.cubic.on_mtu_update(mtu) }
    fn window(&self) -> u64 { self.cubic.window() }
    fn metrics(&self) -> ControllerMetrics { self.cubic.metrics() }
    fn clone_box(&self) -> Box<dyn Controller> { Box::new(Now { cubic: self.cubic.clone_box(), ..*self }) }
    fn initial_window(&self) -> u64 { START }
    fn into_any(self: Box<Self>) -> Box<dyn Any> { self }
}
