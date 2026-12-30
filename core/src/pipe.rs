//! The line between the network (rtc.rs, socket.rs) and the engine that moves pieces: channels that carry whole frames, in any order.
use std::sync::Arc;

pub type Json = serde_json::Value;

pub trait Pipe: Send + Sync {
    /// Queues one frame, whole. Never blocks. False: closed, nothing was queued.
    fn send(&self, frame: &[u8]) -> bool;
    /// Bytes taken by `send` that haven't left yet.
    fn queued(&self) -> usize;
    fn open(&self) -> bool;
    fn close(&self);
}

pub type PipeRef = Arc<dyn Pipe>;
pub type LaneId = u64;

/// Called from the network threads: do little here and never block. Never called with a lock held that `LaneMaker` or `Pipe` need.
pub trait LaneEvents: Send + Sync {
    /// Something for the far end's `signal`: `{s:{type,sdp}}` or `{c:candidate}`, as a browser writes them.
    fn signal(&self, id: LaneId, s: Json);
    fn open(&self, id: LaneId, p: PipeRef);
    fn data(&self, id: LaneId, frame: Vec<u8>);
    /// What was queued fell to about 256 KB after being above it.
    fn drained(&self, id: LaneId);
    fn closed(&self, id: LaneId);
}

/// What the engine needs from rtc.rs. Tests use one that lives in memory.
pub trait LaneMaker: Send + Sync {
    /// Makes the offer. `n` is only a label.
    fn offer(&self, n: u32, cb: Arc<dyn LaneEvents>) -> LaneId;
    /// Waits for the far end's offer, given through `signal`.
    fn accept(&self, cb: Arc<dyn LaneEvents>) -> LaneId;
    fn signal(&self, id: LaneId, s: Json);
    fn close(&self, id: LaneId);
}
