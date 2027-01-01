//! Errors that the C library makes up at random, among them commits of which nobody knows whether they have
//! happened. These need their own process, as the setting is that of the network.

mod common;

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use common::{clean, end, join, space};
use fundb_fdb::{Connect, Error, RangeOptions, Result, Transaction};

fn number(v: Option<&[u8]>) -> u64 {
    v.map_or(0, |v| u64::from_le_bytes(v.try_into().unwrap()))
}

/// Adds one to a counter, and tells whether it was done before. `mark` says so.
async fn add(t: &Transaction, counter: &[u8], mark: &[u8]) -> Result<bool> {
    let (n, done) = (t.get(counter), t.get(mark));
    if done.await?.is_some() {
        return Ok(true);
    }
    t.set(counter, &(number(n.await?.as_deref()) + 1).to_le_bytes());
    t.set(mark, b"");
    Ok(false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exactly_once() {
    let d = Connect {
        faults: true,
        ..Default::default()
    }
    .connect()
    .unwrap()
    .remove(0);
    let p = space("faults");
    let mut tasks = Vec::new();
    for task in 0..16_u64 {
        let (d, p) = (d.clone(), p.clone());
        tasks.push(tokio::spawn(async move {
            let mut seen = BTreeMap::<Option<i32>, u32>::new();
            let mut by_then = 0;
            for i in 0..150 {
                let t = d.begin().unwrap();
                let counter = join(&p, &[b'c', (i % 4) as u8]);
                let mark = join(&p, format!("m{task}/{i}").as_bytes());
                let mut unknown = false;
                loop {
                    let r = match add(&t, &counter, &mark).await {
                        Ok(true) => {
                            assert!(unknown, "done without an unknown result");
                            by_then += 1;
                            break;
                        }
                        Ok(false) => t.commit().await,
                        Err(e) => Err(e),
                    };
                    let Err(e) = r else { break };
                    *seen.entry(e.code()).or_default() += 1;
                    unknown |= e.is_maybe_committed();
                    t.on_error(&e).await.unwrap(); // only those after which one can try again
                }
            }
            (seen, by_then)
        }));
    }
    let (mut seen, mut by_then) = (BTreeMap::new(), 0);
    for t in tasks {
        let (s, n) = t.await.unwrap();
        by_then += n;
        for (code, n) in s {
            *seen.entry(code).or_insert(0) += n;
        }
    }
    println!("errors {seen:?}, {by_then} commits had happened in spite of one");
    assert!(seen.contains_key(&Some(Error::COMMIT_UNKNOWN_RESULT)) && seen.len() > 2);
    let (sum, marks) = common::run(&d, async |t| {
        let counters = t
            .get_range(&join(&p, b"c"), &join(&p, b"d"), RangeOptions::all())
            .collect()
            .await?;
        let marks = t
            .get_range(&join(&p, b"m"), &join(&p, b"n"), RangeOptions::all())
            .collect()
            .await?;
        Ok((
            counters.iter().map(|r| number(Some(r.value))).sum::<u64>(),
            marks.len(),
        ))
    })
    .await;
    assert_eq!((sum, marks), (16 * 150, 16 * 150));

    // A limit for the time
    d.set_transaction_timeout(200).unwrap();
    let (t, begun) = (d.begin().unwrap(), Instant::now());
    let e = loop {
        match t.get(&p).await {
            Err(e) if e.is(Error::TIMED_OUT) => break e,
            _ => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    };
    assert!(begun.elapsed() < Duration::from_secs(2) && t.on_error(&e).await.is_err());
    assert!(
        t.get_range(&p, &end(&p), RangeOptions::all())
            .next()
            .await
            .unwrap_err()
            .is(Error::TIMED_OUT)
    );
    drop(t);
    d.set_transaction_timeout(0).unwrap();
    clean(&d, &p).await;
    assert_eq!((d.meter().results(), d.meter().kept()), (0, 0));
}
