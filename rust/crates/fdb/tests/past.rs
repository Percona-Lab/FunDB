//! Transactions that last for longer than five seconds, with changes that are aside.

mod common;
#[path = "common/world.rs"]
mod world;

use std::{sync::atomic::Ordering::Relaxed, time::Duration};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn model() {
    fundb_fdb::PAST_BITS.store(20, Relaxed);
    let long = |n| match n % 4 {
        0 => (false, Duration::from_secs(3)),
        1 => (true, Duration::from_secs(6)),
        _ => (true, Duration::from_secs(17)),
    };
    world::World::new("past")
        .run(12, long, Duration::from_secs(18))
        .await;
}

#[tokio::test]
async fn limit_among_removed() {
    world::World::new("limit").limit_among_removed().await;
}
