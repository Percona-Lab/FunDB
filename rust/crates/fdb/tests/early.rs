//! Transactions that read by means of the history at once, with changes that are aside. They go from stage to
//! stage all the time.

mod common;
#[path = "common/world.rs"]
mod world;

use std::{sync::atomic::Ordering::Relaxed, time::Duration};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn model() {
    fundb_fdb::PAST_BITS.store(20, Relaxed);
    fundb_fdb::EARLY_PAST.store(true, Relaxed);
    fundb_fdb::STAGE_MILLIS.store(4, Relaxed);
    world::World::new("moved").moved_meanwhile(false).await;
    world::World::new("moved").moved_meanwhile(true).await;
    let long = |n| (true, Duration::from_millis(100 + 1000 * (n % 7)));
    world::World::new("early")
        .run(12, long, Duration::from_secs(10))
        .await;
}
