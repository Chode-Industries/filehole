//! File Hole without a browser: the same rooms, the same messages, the same direct connections.
//! Nothing here prints, logs or writes to disk, apart from received files.
#![forbid(unsafe_code)]

pub mod api;
mod bao;
mod chat;
pub mod crypto;
pub mod disk;
pub mod engine;
pub mod fetch;
#[allow(dead_code)]
mod door;
mod guard;
mod helper;
mod json;
mod loads;
pub mod mesh;
pub mod names;
pub mod outside;
pub mod pad;
pub mod pipe;
pub mod relay;
mod room;
mod router;
pub mod quic;
pub mod serve;
pub mod socket;
mod stage;
mod steady;
mod tor;
pub mod words;

pub use api::*;
pub use crypto::wipe_str;
pub use names::random_name;
pub use room::{personal_link, start};
pub use tor::finish;
