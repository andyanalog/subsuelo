//! One time base for the whole app, so the audio callback and the MIDI thread agree on "now".

use std::sync::OnceLock;
use std::time::Instant;

static BASE: OnceLock<Instant> = OnceLock::new();

/// Nanoseconds since the app's time base was first read. Lock-free after the first call.
pub fn now_nanos() -> u64 {
    BASE.get_or_init(Instant::now).elapsed().as_nanos() as u64
}
