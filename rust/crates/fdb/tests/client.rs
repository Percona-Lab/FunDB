//! Checks the client against a cluster, like test/client_test.go.

mod common;

use std::time::Duration;

use common::{cancelled, clean, database, end, join, space};
use fundb_fdb::{Batch, Database, Error, Mode, RangeOptions, Reply, Value};

const N: usize = 3000;

fn key(p: &[u8], i: usize) -> Vec<u8> {
    join(p, format!("{i:05}").as_bytes())
}

fn value(i: usize) -> Vec<u8> {
    vec![i as u8; [0, 1, 511, 512, 513, 20000][i % 6]]
}

async fn fill(d: &Database, p: &[u8]) {
    for from in (0..N).step_by(500) {
        let w = d.begin().unwrap();
        for i in from..from + 500 {
            w.set(&key(p, i), &value(i));
        }
        w.commit().await.unwrap();
        assert!(w.committed_version().unwrap() > 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client() {
    let (d, p) = (database(), space("client"));
    fill(&d, &p).await;
    let t = d.begin().unwrap();
    let reads: Vec<_> = (0..N).map(|i| (i, t.get(&key(&p, i)))).collect();
    let mut first = None;
    for (i, r) in reads {
        let v = r.await.unwrap().expect("no value");
        assert!(v == value(i), "key {i}");
        if i == 1 {
            first = Some(v);
        }
    }
    assert_eq!(t.get(&join(&p, b"none")).await.unwrap(), None);
    for o in [
        RangeOptions::default(),
        RangeOptions::default().reversed(),
        RangeOptions::first(1),
        RangeOptions::first(1234),
        RangeOptions::first(1234).reversed(),
        RangeOptions::first(N + 1),
    ] {
        let mut want: Vec<usize> = (0..N).collect();
        if o.reverse {
            want.reverse();
        }
        if o.limit > 0 {
            want.truncate(o.limit);
        }
        for how in 0..4 {
            for mode in [Mode::WantAll, Mode::Iterator] {
                let o = RangeOptions { mode, ..o };
                let r = if how == 0 {
                    t.get_range(&p, &end(&p), o)
                } else {
                    t.snapshot().get_range(&p, &end(&p), o)
                };
                let got = common::rows(r, how, o.limit).await.unwrap();
                assert_eq!(got.len(), want.len(), "{how} {o:?}");
                for ((k, v), i) in got.iter().zip(&want) {
                    assert!(*k == key(&p, *i) && *v == value(*i), "{how} {o:?}: row {i}");
                }
            }
        }
    }
    let keys = t
        .snapshot()
        .split_points(&p, &end(&p), 1_000_000)
        .await
        .unwrap();
    assert!(keys.len() >= 2 && keys[0] == p && *keys.last().unwrap() == end(&p));
    t.snapshot().estimated_size(&p, &end(&p)).await.unwrap();

    // The end of a transaction ends reads under way, those that are ready, and all later ones.
    let ready = t.get(&key(&p, 1));
    t.read_version().await.unwrap();
    t.cancel();
    t.cancel();
    cancelled(ready.await);
    cancelled(t.get(&key(&p, 1)).await);
    cancelled(
        t.get_range(&p, &end(&p), RangeOptions::default())
            .collect()
            .await,
    );
    cancelled(
        t.get_range(&p, &end(&p), RangeOptions::default())
            .next_batch()
            .await,
    );
    cancelled(t.commit().await);
    cancelled(t.add_read_conflict_key(&p));
    cancelled(t.watch(&p).await);
    cancelled(t.committed_version());
    assert!(first.unwrap() == value(1), "a result does not stay");
    clean(&d, &p).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_during_reads() {
    let (d, p) = (database(), space("cancel"));
    fill(&d, &p).await;
    for round in 0..200_u64 {
        let t = d.begin().unwrap();
        let mut tasks = Vec::new();
        for i in 0..10 {
            let (t, k) = (t.clone(), key(&p, i));
            let p = p.clone();
            tasks.push(tokio::spawn(async move {
                match t.get(&k).await {
                    Ok(v) => assert!(v.unwrap() == value(i)),
                    e => cancelled(e),
                }
                match t
                    .get_range(&p, &end(&p), RangeOptions::first(100))
                    .collect()
                    .await
                {
                    Ok(c) => assert_eq!(c.len(), 100),
                    e => cancelled(e),
                }
                let view = t.snapshot().once();
                match view
                    .get_range(&p, &end(&p), RangeOptions::default())
                    .collect()
                    .await
                {
                    Ok(c) => assert_eq!(c.len(), N),
                    e => cancelled(e),
                }
            }));
        }
        if round % 4 > 0 {
            tokio::time::sleep(Duration::from_micros(round * 20)).await;
        }
        t.cancel();
        for t in tasks {
            tokio::time::timeout(Duration::from_secs(10), t)
                .await
                .expect("a read hangs")
                .unwrap();
        }
    }
    clean(&d, &p).await;
}

/// A read that waits ends when the transaction does.
#[tokio::test]
async fn cancel_wakes() {
    let (d, p) = (database(), space("wakes"));
    for _ in 0..50 {
        let t = d.begin().unwrap();
        // It waits for the transaction's version, for which the cluster needs a while.
        let (a, b) = (t.clone(), p.clone());
        let task = tokio::spawn(async move { a.get(&b).await.map(|_| ()) });
        tokio::task::yield_now().await;
        t.cancel();
        let r = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("nobody wakes it")
            .unwrap();
        if r.is_err() {
            cancelled(r);
        }
    }
}

#[tokio::test]
async fn conflicts_and_retries() {
    let (d, p) = (database(), space("conflicts"));
    let (k, x) = (join(&p, b"k"), join(&p, b"x"));
    let (a, b) = (d.begin().unwrap(), d.begin().unwrap());
    a.get(&k).await.unwrap();
    b.set(&k, b"b");
    b.add(&x, &[5, 0]);
    b.add(&x, &[255, 0]);
    b.commit().await.unwrap();
    a.set(&join(&p, b"other"), b"");
    let e = a.commit().await.unwrap_err();
    assert!(e.is(Error::NOT_COMMITTED) && e.is_retryable() && !e.is_maybe_committed());
    assert!(
        e.to_string().starts_with("FoundationDB error code 1020 (")
            && e.to_string().contains("conflict"),
        "{e}"
    );
    a.on_error(&e).await.unwrap();
    assert_eq!(a.kept(), 0);
    assert_eq!(a.get(&x).await.unwrap().unwrap(), &[4, 1]);
    // What was written before the error is gone.
    assert_eq!(a.get(&join(&p, b"other")).await.unwrap(), None);
    assert!(
        a.on_error(&Error::Code(Error::TOO_LARGE))
            .await
            .unwrap_err()
            .is(Error::TOO_LARGE)
    );
    let other = Error::other(std::io::Error::other("mine"));
    assert_eq!(
        d.begin()
            .unwrap()
            .on_error(&other)
            .await
            .unwrap_err()
            .to_string(),
        "mine"
    );

    // Nobody knows about a commit that was given up. The same transaction can go on after that.
    let unknown = Error::Code(Error::COMMIT_UNKNOWN_RESULT);
    assert!(unknown.is_maybe_committed() && unknown.is_retryable());
    let t = d.begin().unwrap();
    t.on_error(&unknown).await.unwrap();
    t.set(&k, b"again");
    t.commit().await.unwrap();

    // Reads without conflicts, and conflicts that were asked for.
    for (how, conflict) in [
        (0, true),
        (1, false),
        (2, false),
        (3, true),
        (4, true),
        (5, false),
    ] {
        let (a, b) = (d.begin().unwrap(), d.begin().unwrap());
        a.read_version().await.unwrap();
        match how {
            0 => {
                _ = a
                    .get_range(&p, &end(&p), RangeOptions::all())
                    .collect()
                    .await
                    .unwrap()
            }
            1 => _ = a.snapshot().get(&k).await.unwrap(),
            2 => {
                _ = a
                    .snapshot()
                    .get_range(&p, &end(&p), RangeOptions::all())
                    .collect()
                    .await
                    .unwrap()
            }
            3 => a.add_read_conflict_key(&k).unwrap(),
            4 => a.add_read_conflict_range(&p, &end(&p)).unwrap(),
            _ => a.add_read_conflict_range(&k[..k.len() - 1], &k).unwrap(),
        }
        a.set(&x, b"a");
        match how {
            3 => b.add_write_conflict_key(&k).unwrap(),
            _ => b.set(&k, b"b"),
        }
        b.commit().await.unwrap();
        assert_eq!(a.commit().await.is_err(), conflict, "{how}");
    }
    // A quiet write is no conflict.
    let (a, b) = (d.begin().unwrap(), d.begin().unwrap());
    a.get(&k).await.unwrap();
    a.set(&x, b"a");
    b.set_quietly(&k, b"c");
    b.commit().await.unwrap();
    a.commit().await.unwrap();
    clean(&d, &p).await;
}

#[tokio::test]
async fn operations() {
    let (d, p) = (database(), space("operations"));
    let k = |s: &str| join(&p, s.as_bytes());
    let t = d.begin().unwrap();
    t.set(&k("a"), b"1");
    t.put(&k("b")[..].into(), Some(&b"2"[..].into()));
    t.put(&k("a")[..].into(), None);
    t.max(&k("m"), &[7, 0]);
    t.max(&k("m"), &[3, 0]);
    t.set(&k("c"), b"x");
    t.set(&k("e"), b"x");
    let mut key = k("s");
    let at = key.len() as u32;
    key.extend([0; 10]);
    key.extend(at.to_le_bytes());
    t.set_versionstamped_key(&key, b"s");
    let mut value = vec![0; 14];
    value[10..].copy_from_slice(&0_u32.to_le_bytes());
    t.set_versionstamped_value(&k("v"), &value);
    t.commit().await.unwrap();
    let version = t.committed_version().unwrap();
    let t = d.begin().unwrap();
    t.compare_and_clear(&k("c"), b"x");
    t.compare_and_clear(&k("e"), b"y");
    t.clear_quietly(&k("b"));
    let got = t
        .get_range(&p, &end(&p), RangeOptions::all())
        .collect()
        .await
        .unwrap();
    let keys: Vec<_> = got.iter().map(|r| r.key[p.len()..][0]).collect();
    assert_eq!(keys, b"emsv");
    assert_eq!(got.iter().nth(1).unwrap().value, [7, 0]);
    assert_eq!(
        got.iter().nth(2).unwrap().key[at as usize..][..8],
        version.to_be_bytes()
    );
    assert_eq!(got.iter().nth(3).unwrap().value[..8], version.to_be_bytes());
    // Another one with the same version
    let u = d.begin().unwrap();
    u.set_read_version(t.read_version().await.unwrap());
    assert_eq!(
        u.read_version().await.unwrap(),
        t.read_version().await.unwrap()
    );
    clean(&d, &p).await;
}

#[tokio::test]
async fn limits() {
    let (d, p) = (database(), space("limits"));
    let t = d.begin().unwrap();
    assert_eq!(t.get(&vec![b'k'; 40_000]).await.unwrap(), None); // there cannot be one
    t.set(&vec![b'k'; 20_000], b"");
    assert!(t.commit().await.unwrap_err().is(Error::KEY_TOO_LARGE));
    let t = d.begin().unwrap();
    t.set(&p, &vec![0; 100_001]);
    assert!(t.commit().await.unwrap_err().is(Error::VALUE_TOO_LARGE));
    let t = d.begin().unwrap();
    for i in 0..110 {
        t.set(&key(&p, i), &vec![1; 100_000]);
    }
    assert!(t.kept() > 11_000_000);
    let e = t.commit().await.unwrap_err();
    assert!(e.is(Error::TOO_LARGE) && !e.is_retryable());
    let t = d.begin().unwrap();
    let inverted = t
        .get_range(b"b", b"a", RangeOptions::default())
        .collect()
        .await;
    assert!(inverted.unwrap().is_empty());
    // The largest value, and the end of the keys
    let t = d.begin().unwrap();
    t.set(&p, &vec![7; 100_000]);
    t.commit().await.unwrap();
    assert!(d.begin().unwrap().get(&p).await.unwrap().unwrap() == vec![7; 100_000]);
    assert_eq!(
        d.begin().unwrap().get(b"\xff/x").await.unwrap_err().code(),
        Some(2004)
    );
    clean(&d, &p).await;
}

#[tokio::test]
async fn too_old() {
    let (d, p) = (database(), space("old"));
    let t = d.begin().unwrap();
    t.get(&p).await.unwrap();
    tokio::time::sleep(Duration::from_secs(7)).await;
    let e = t.get(&join(&p, b"x")).await.unwrap_err();
    assert!(e.is(Error::TOO_OLD) && e.is_retryable(), "{e}");
    t.on_error(&e).await.unwrap();
    t.get(&join(&p, b"x")).await.unwrap();
}

#[tokio::test]
async fn watches() {
    let (d, p) = (database(), space("watches"));
    let change = async |v: &[u8]| {
        let t = d.begin().unwrap();
        t.set(&p, v);
        t.commit().await.unwrap();
    };
    change(b"1").await;
    for commits in [true, false] {
        let t = d.begin().unwrap();
        t.get(&p).await.unwrap();
        let mut w = t.watch(&p);
        let dropped = t.watch(&p);
        if !commits {
            t.cancel();
            cancelled(w.await);
            cancelled(dropped.await);
            continue;
        }
        t.commit().await.unwrap();
        t.cancel(); // does not matter any more
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut w)
                .await
                .is_err()
        );
        drop(dropped);
        change(b"2").await;
        tokio::time::timeout(Duration::from_secs(10), &mut w)
            .await
            .expect("no change")
            .unwrap();
        cancelled(w.await); // only once
    }
}

fn is_send<T: Send>(t: T) -> T {
    t
}

/// Futures that are dropped at any time, by this task or another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped() {
    let (d, p) = (database(), space("dropped"));
    fill(&d, &p).await;
    for round in 0..3000_u64 {
        let t = d.begin().unwrap();
        let wait = Duration::from_nanos(round * 300);
        let mut reads: Vec<Reply<Option<Value>>> = (0..5).map(|i| t.get(&key(&p, i))).collect();
        let mut rows = t
            .snapshot()
            .get_range(&p, &end(&p), RangeOptions::default());
        for r in &mut reads[..3] {
            _ = tokio::time::timeout(Duration::ZERO, r).await; // polls once
        }
        _ = tokio::time::timeout(wait, rows.next_batch()).await;
        match round % 5 {
            0 => drop(t),
            1 => t.cancel(),
            2 => drop(tokio::spawn(async move { drop((reads, rows)) })),
            3 => {
                let task = tokio::spawn(is_send(async move {
                    for r in reads {
                        _ = r.await;
                    }
                }));
                task.abort();
            }
            _ => {
                t.set(&key(&p, 99_999), b"");
                _ = tokio::time::timeout(wait, t.commit()).await;
            }
        }
    }
    // All of these did no harm.
    let t = d.begin().unwrap();
    assert!(t.get(&key(&p, 1)).await.unwrap().unwrap() == value(1));
    clean(&d, &p).await;
}

/// A batch stays although all else is gone.
#[tokio::test]
async fn results_stay() {
    let (d, p) = (database(), space("stay"));
    fill(&d, &p).await;
    let batch: Batch = {
        let t = d.begin().unwrap();
        let mut r = t.get_range(&p, &end(&p), RangeOptions::all());
        let b = r.next_batch().await.unwrap().unwrap();
        t.cancel();
        b
    };
    let batch = tokio::spawn(async move { batch }).await.unwrap();
    for (i, r) in batch.iter().enumerate() {
        assert!(r.key == key(&p, i) && r.value == value(i));
    }
    clean(&d, &p).await;
}
