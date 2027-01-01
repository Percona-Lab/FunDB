//! Where the time of statements goes.
//!
//! Whatever a statement waits for tells so before it waits, see `fundb_store::waits`. `caught` in
//! `session` looks at the clock when a statement begins to wait and when it goes on. What is left
//! is work of this server.

use super::Stats;
use fundb_store::measures::Sizes;
use fundb_store::waits::Wait;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// The names of each `Wait`, and that of the rest.
pub const PARTS: [&str; 9] = [
    "version", "read", "commit", "lock", "retry", "client", "turn", "other", "work",
];
pub const WORK: usize = PARTS.len() - 1;
/// Nanoseconds for each of `PARTS`.
pub type Parts = [u64; PARTS.len()];

/// Each wait for one of the first so many of `PARTS` is counted by its time.
pub const TIMED: usize = 4;
/// From `SHORTEST` up to 4 seconds.
pub type Times = Sizes<18>;
pub const SHORTEST: Duration = Duration::from_micros(64);

/// What the present statement of a session has waited for.
pub struct Waited {
    stats: Arc<Stats>,
    /// Only the session itself changes them.
    nanos: [AtomicU64; WORK],
}

impl Waited {
    pub fn new(stats: Arc<Stats>) -> Waited {
        Waited {
            stats,
            nanos: Default::default(),
        }
    }

    pub fn add(&self, w: Wait, time: Duration) {
        let (i, time) = (w as usize, time.as_nanos() as u64);
        let n = &self.nanos[i];
        n.store(n.load(Relaxed) + time, Relaxed);
        if i < TIMED {
            self.stats.waited(i, time);
        }
    }

    /// Returns what there is and starts anew.
    pub fn take(&self) -> Parts {
        let mut all = [0; PARTS.len()];
        for (to, n) in all.iter_mut().zip(&self.nanos) {
            *to = n.load(Relaxed);
            n.store(0, Relaxed);
        }
        all
    }
}
