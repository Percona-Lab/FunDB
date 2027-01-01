//! Memory stays the same from round to round, both that of the allocator and, as the C library has its
//! own, the resident memory. ROUNDS makes a longer run.

mod common;
#[path = "common/counting.rs"]
mod counting;

use std::{sync::Arc, sync::atomic::Ordering::Relaxed, time::Duration};

use common::{clean, database, end, join, space};
use counting::{ALL_BYTES, Counting, LIVE, LIVE_BYTES, resident};
use fundb_fdb::{Database, Error, Meter, RangeOptions};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

async fn fill(d: &Database, p: &[u8], rows: usize, size: usize) {
    for from in (0..rows).step_by(1000) {
        let t = d.begin().unwrap();
        for i in from..rows.min(from + 1000) {
            t.set(&key(p, i), &vec![i as u8; size]);
        }
        t.commit().await.unwrap();
    }
}

fn key(p: &[u8], i: usize) -> Vec<u8> {
    join(p, format!("{i:07}").as_bytes())
}

/// One task of a round.
async fn work(d: Database, p: Vec<u8>, task: usize) {
    for i in 0..150_usize {
        let wait = Duration::from_micros((i * 7 % 400) as u64);
        let k = |n: usize| key(&p, (i * 31 + n * 17 + task * 101) % 5000);
        // Reads and a commit
        let t = d.begin().unwrap();
        let reads: Vec<_> = (0..10).map(|n| t.get(&k(n))).collect();
        for r in reads {
            r.await.unwrap().unwrap();
        }
        t.set(&k(1), &[1; 400]);
        t.set(&k(2), &[2; 400]);
        if let Err(e) = t.commit().await {
            t.on_error(&e).await.unwrap(); // conflicts are fine
        }
        // Ranges, to the end and not
        let t = d.begin().unwrap();
        let view = t.snapshot().once();
        let mut all = view.get_range(&p, &end(&p), RangeOptions::all());
        let mut n = 0;
        while let Some(b) = all.next_batch().await.unwrap() {
            n += b.len();
            if i % 3 == 0 {
                break;
            }
        }
        assert!((5000..=5008).contains(&n) || i % 3 == 0); // with those of the watches
        let mut some = t.get_range(&p, &end(&p), RangeOptions::default());
        _ = tokio::time::timeout(wait, some.next()).await;
        // Futures that are dropped, also those of commits
        let t = d.begin().unwrap();
        let mut reads: Vec<_> = (0..10).map(|n| t.get(&k(n))).collect();
        _ = tokio::time::timeout(wait, &mut reads[3]).await;
        drop(reads);
        t.set(&k(5), &[5; 400]);
        _ = tokio::time::timeout(wait, t.commit()).await;
        // Transactions that end with reads under way
        let t = d.begin().unwrap();
        let (u, x) = (t.clone(), k(6));
        let other = tokio::spawn(async move { _ = u.get(&x).await });
        let ready = t.get(&k(7));
        _ = tokio::time::timeout(wait, t.read_version()).await;
        t.cancel();
        other.await.unwrap();
        common::cancelled(ready.await);
        // Failed ones
        let t = d.begin().unwrap();
        t.set(&k(8), &vec![0; 100_001]);
        let e = t.commit().await.unwrap_err();
        assert!(e.is(Error::VALUE_TOO_LARGE));
        assert!(t.on_error(&e).await.is_err());
        // Watches: one that is dropped, and one that sees a change
        let t = d.begin().unwrap();
        let own = join(&p, format!("zz{task}").as_bytes());
        drop(t.watch(&own));
        let w = t.watch(&own);
        t.commit().await.unwrap();
        if i % 2 == 0 {
            let t = d.begin().unwrap();
            t.set(&own, &i.to_le_bytes());
            t.commit().await.unwrap();
            w.await.unwrap();
        }
        let t = d.begin().unwrap();
        t.clear(&own);
        t.commit().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn flat_and_limited() {
    let (d, p) = (database(), space("memory"));
    fill(&d, &p, 5000, 400).await;
    let rounds: usize = std::env::var("ROUNDS").map_or(12, |r| r.parse().unwrap());
    let mut seen = Vec::new();
    for round in 0..rounds {
        let all = ALL_BYTES.load(Relaxed);
        let tasks: Vec<_> = (0..8)
            .map(|n| tokio::spawn(work(d.clone(), p.clone(), n)))
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        // The C library still tells about requests that were given up.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            (d.meter().results(), d.meter().kept()),
            (0, 0),
            "bytes that are still counted"
        );
        seen.push((LIVE.load(Relaxed), LIVE_BYTES.load(Relaxed), resident()));
        let (n, bytes, resident) = seen[round];
        println!(
            "round {round:2}: {n} allocations of {bytes} bytes live, {:.1} MB allocated, {:.1} MB resident",
            (ALL_BYTES.load(Relaxed) - all) as f64 / 1e6,
            resident as f64 / 1e6
        );
    }
    println!(
        "at most {} bytes of results, {} kept",
        d.meter().most_results(),
        d.meter().most_kept()
    );
    let warm = &seen[rounds / 3..];
    let (least, most) = (
        warm.iter().map(|s| s.1).min().unwrap(),
        warm.iter().map(|s| s.1).max().unwrap(),
    );
    assert!(
        most - least < 64 << 10,
        "live memory goes from {least} to {most}"
    );
    let middle = warm[..warm.len() / 2].iter().map(|s| s.2).max().unwrap();
    let late = warm[warm.len() / 2..].iter().map(|s| s.2).max().unwrap();
    assert!(
        late - middle < 4 << 20,
        "resident memory grows from {middle} to {late}"
    );

    limited(&d, &p).await;
    clean(&d, &p).await;
}

/// Limits hold however much is read.
async fn limited(d: &Database, p: &[u8]) {
    const MB: i64 = 1 << 20;
    let big = join(p, b"big/");
    fill(d, &big, 40_000, 1000).await;
    let to = end(&big);
    let meter = Arc::new(Meter::within(d.meter().clone(), MB, i64::MAX));
    let t = d.metered(meter.clone()).begin().unwrap();
    let view = t.snapshot().once();

    // All of it is too much, and batch after batch is not.
    let e = view
        .get_range(&big, &to, RangeOptions::all())
        .collect()
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Memory(MB)), "{e}");
    assert_eq!(meter.results(), 0);
    let (mut n, mut r) = (0, view.get_range(&big, &to, RangeOptions::all()));
    while let Some(b) = r.next_batch().await.unwrap() {
        n += b.len();
    }
    assert_eq!(n, 40_000);
    // Somebody keeps batches until there is no room to read ahead any more.
    let (mut r, mut held) = (view.get_range(&big, &to, RangeOptions::all()), Vec::new());
    let e = loop {
        match r.next_batch().await {
            Ok(b) => held.push(b.unwrap()),
            Err(e) => break e,
        }
    };
    assert!(matches!(e, Error::Memory(_)) && meter.results() > MB / 2);
    drop((r, held));
    // Many reads at once
    let reads: Vec<_> = (0..40_000).map(|i| view.get(&key(&big, i))).collect();
    assert!(meter.results() <= MB);
    let (mut good, mut bad) = (0, 0);
    for r in reads {
        match r.await {
            Ok(v) => good += usize::from(v.is_some()),
            Err(Error::Memory(_)) => bad += 1,
            Err(e) => panic!("{e}"),
        }
    }
    assert!(good == 1024 && bad == 40_000 - 1024, "{good} {bad}");
    assert!(meter.most_results() <= MB, "{}", meter.most_results());

    // What the C library keeps
    let meter = Arc::new(Meter::within(d.meter().clone(), i64::MAX, 2 * MB));
    let t = d.metered(meter.clone()).begin().unwrap();
    for _ in 0..3 {
        let mut r = t.snapshot().get_range(&big, &to, RangeOptions::all());
        while r.next_batch().await.unwrap().is_some() {}
    }
    // One that keeps, one that reads apart, and a retired one
    assert!(meter.most_kept() < 12 * MB, "{}", meter.most_kept());
    let mut r = t.get_range(&big, &to, RangeOptions::all());
    let e = loop {
        match r.next_batch().await {
            Ok(b) => assert!(b.is_some()),
            Err(e) => break e,
        }
    };
    assert!(matches!(e, Error::Memory(_)), "{e}");
    t.cancel();
    drop((t, r));
    assert_eq!((meter.results(), meter.kept()), (0, 0));
    // A meter of a query counts for that of the server.
    assert!(d.meter().most_kept() >= meter.most_kept());
}
