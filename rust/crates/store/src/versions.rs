//! Read versions that transactions share.
//!
//! A transaction that is alone asks for its version together with the first row it reads, which is
//! the fastest. But each such request costs FoundationDB's client, of which there is often only
//! one thread, as much as reading a row. So if there are many transactions at a time, those that
//! begin while an answer is under way share the next one. None gets a version that was asked for
//! before it began, so each still sees everything committed until then.

use crate::database::Database;
use crate::failure::Result;
use crate::schemas::Stamp;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

/// How many transactions have to begin within the time that it takes to get a version for the
/// next ones to share one. Waiting for the turn delays a transaction, which is worth it only if
/// several requests are spared.
const CROWD: u64 = 8;
/// How many beginnings are noted.
const NOTED: usize = 64;
/// How often it is measured how long a version takes.
const MEASURED: i64 = 1_000_000_000;

type Shared = Arc<OnceCell<(i64, Stamp)>>;

pub(crate) struct Versions {
    since: Instant,
    count: AtomicU64,
    /// When the last transactions began, in nanoseconds.
    begun: [AtomicI64; NOTED],
    /// How long a version took, and when that was measured.
    took: AtomicI64,
    measured: AtomicI64,
    /// A version that nobody has asked for yet.
    next: Mutex<Option<Shared>>,
    /// Whoever asks.
    turn: tokio::sync::Mutex<()>,
}

impl Default for Versions {
    fn default() -> Versions {
        Versions {
            since: Instant::now(),
            count: AtomicU64::new(0),
            begun: std::array::from_fn(|_| AtomicI64::new(0)),
            took: AtomicI64::new(0),
            measured: AtomicI64::new(-MEASURED),
            next: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
        }
    }
}

impl Versions {
    fn now(&self) -> i64 {
        self.since.elapsed().as_nanos() as i64
    }

    /// Notes that a transaction begins and tells whether it is one of many.
    pub fn crowded(&self, db: &Database) -> bool {
        let now = self.now();
        let took = self.took(db, now);
        let i = self.count.fetch_add(1, Relaxed) + CROWD;
        self.begun[i as usize % NOTED].store(now, Relaxed);
        let before = self.begun[(i - CROWD) as usize % NOTED].load(Relaxed);
        i >= 2 * CROWD && now - before < took
    }

    /// Has it go by a time that was not measured, for tests.
    pub fn assume(&self, time: Duration) {
        self.measured.store(i64::MAX, Relaxed);
        self.took.store(time.as_nanos() as i64, Relaxed);
    }

    /// How long it takes to get a version, as measured within the last second or before the last
    /// call. This decides only whether transactions share versions, and never what they see.
    fn took(&self, db: &Database, now: i64) -> i64 {
        let last = self.measured.load(Relaxed);
        if now.saturating_sub(last) > MEASURED
            && self
                .measured
                .compare_exchange(last, now, Relaxed, Relaxed)
                .is_ok()
        {
            let db = db.clone();
            tokio::spawn(async move {
                let begin = Instant::now();
                if db.version(0).await.is_ok() {
                    let took = begin.elapsed().as_nanos() as i64;
                    db.0.versions.took.store(took, Relaxed);
                }
            });
        }
        self.took.load(Relaxed)
    }

    /// Returns a version at least as new as the call.
    pub async fn get(&self, db: &Database, handle: usize) -> Result<(i64, Stamp)> {
        let lock = || self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = lock().get_or_insert_default().clone();
        let ask = async || {
            let _turn = self.turn.lock().await;
            // Whoever comes from now on needs a later one.
            lock().take_if(|n| Arc::ptr_eq(n, &shared));
            db.version(handle).await
        };
        shared.get_or_try_init(ask).await.copied()
    }
}
