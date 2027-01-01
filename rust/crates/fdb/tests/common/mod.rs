#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    sync::OnceLock,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
};

use fundb_fdb::{Connect, Database, Error, RangeOptions, Result, Rows, Snapshot, Transaction};

static DATABASES: OnceLock<Vec<Database>> = OnceLock::new();

/// Returns a connection to the cluster of FDB_CLUSTER_FILE. FDB_THREADS is how many threads the C library
/// has, which makes another way through it if there are several.
pub fn database() -> Database {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let all = DATABASES.get_or_init(|| {
        let threads = std::env::var("FDB_THREADS").map_or(1, |n| n.parse().unwrap());
        let library = std::env::var("FDB_LIB_DIR")
            .ok()
            .map(|d| format!("{d}/libfdb_c.so").into());
        let all = Connect {
            threads,
            library,
            ..Default::default()
        }
        .connect()
        .unwrap();
        // Another thread, as this one belongs to the runtime of a test.
        let reach = async |all: &[Database]| {
            for d in all {
                d.reach().await.unwrap();
            }
        };
        let run = || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(reach(&all))
        };
        std::thread::scope(|s| s.spawn(run).join().unwrap());
        all
    });
    all[NEXT.fetch_add(1, Relaxed) % all.len()].clone()
}

/// Returns a prefix that nobody else uses.
pub fn space(name: &str) -> Vec<u8> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "rust/{}/{}/{name}/",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed)
    )
    .into_bytes()
}

pub fn join(a: &[u8], b: &[u8]) -> Vec<u8> {
    [a, b].concat()
}

/// Returns the end of a prefix that does not end with the last byte.
pub fn end(prefix: &[u8]) -> Vec<u8> {
    let mut e = prefix.to_vec();
    *e.last_mut().unwrap() += 1;
    e
}

pub async fn clean(d: &Database, prefix: &[u8]) {
    let t = d.begin().unwrap();
    loop {
        t.clear_range(prefix, &end(prefix));
        match t.commit().await {
            Ok(()) => return,
            Err(e) => t.on_error(&e).await.unwrap(),
        }
    }
}

/// Runs f and commits until that succeeds.
pub async fn run<T>(d: &Database, mut f: impl AsyncFnMut(&Transaction) -> Result<T>) -> T {
    let t = d.begin().unwrap();
    loop {
        let r = match f(&t).await {
            Ok(v) => t.commit().await.map(|()| v),
            Err(e) => Err(e),
        };
        match r {
            Ok(v) => return v,
            Err(e) => t.on_error(&e).await.unwrap(),
        }
    }
}

#[track_caller]
pub fn cancelled<T: std::fmt::Debug>(r: Result<T>) {
    match r {
        Err(e) if e.code() == Some(Error::CANCELLED) => {}
        r => panic!("not cancelled: {r:?}"),
    }
}

/// Is for random numbers that are the same each time. SEED changes them.
pub struct Random(u64);

impl Random {
    pub fn new(n: u64) -> Random {
        let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
        Random(((seed << 20) | (n + 1)).wrapping_mul(0x9E3779B97F4A7C15))
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 33) as usize % n
    }

    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// Returns one of a few hundred keys, some of which have zeros and are prefixes of others.
    pub fn key(&mut self) -> Vec<u8> {
        let mut k = vec![b'a' + self.below(12) as u8];
        for _ in 0..self.below(3) {
            k.push([0, 1, 0xff, b'x'][self.below(4)]);
        }
        k
    }

    pub fn value(&mut self) -> Vec<u8> {
        let n = [0, 1, 10, 100, 2000][self.below(5)];
        let first = self.below(3) as u8; // often a zero
        (0..n)
            .map(|i| if i == 0 { first } else { self.below(256) as u8 })
            .collect()
    }

    pub fn options(&mut self) -> RangeOptions {
        use fundb_fdb::Mode::*;
        let limit = [0, 0, 1, 3, 20, 1000][self.below(6)];
        let mode = if limit > 0 {
            [Iterator, WantAll, Exact][self.below(3)]
        } else {
            [Iterator, WantAll][self.below(2)]
        };
        RangeOptions {
            limit,
            mode,
            reverse: self.one_in(2),
        }
    }
}

pub type Model = BTreeMap<Vec<u8>, Vec<u8>>;

/// Reads the rows in one of several ways.
pub async fn rows(mut r: Rows, how: usize, limit: usize) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut all = Vec::new();
    match how {
        0 => {
            while let Some(r) = r.next().await? {
                all.push((r.key.to_vec(), r.value.to_vec()));
            }
        }
        1 => {
            while let Some(b) = r.next_batch().await? {
                assert!(!b.is_empty());
                all.extend(b.iter().map(|r| (r.key.to_vec(), r.value.to_vec())));
            }
        }
        2 => {
            // both, and futures that are dropped
            loop {
                let waited = tokio::time::timeout(std::time::Duration::ZERO, r.next()).await;
                if let Ok(r) = waited {
                    match r? {
                        Some(r) => all.push((r.key.to_vec(), r.value.to_vec())),
                        None => break,
                    }
                }
                if let Ok(Some(b)) =
                    tokio::time::timeout(std::time::Duration::from_micros(50), r.next_batch())
                        .await
                        .unwrap_or(Ok(None))
                {
                    all.extend(b.iter().map(|r| (r.key.to_vec(), r.value.to_vec())));
                }
                assert!(limit == 0 || all.len() <= limit);
            }
        }
        _ => all.extend(
            r.collect()
                .await?
                .iter()
                .map(|r| (r.key.to_vec(), r.value.to_vec())),
        ),
    }
    Ok(all)
}

/// Compares a random read with the model, whose keys have no prefix.
pub async fn compare(
    r: &mut Random,
    t: &Transaction,
    prefix: &[u8],
    model: &Model,
    what: &str,
) -> Result<()> {
    let view: Option<Snapshot> = match r.below(3) {
        0 => None,
        1 => Some(t.snapshot()),
        _ => Some(t.snapshot().once()),
    };
    if r.one_in(2) {
        let keys: Vec<_> = (0..r.below(20) + 1).map(|_| r.key()).collect();
        let reads: Vec<_> = keys
            .iter()
            .map(|k| {
                let k = join(prefix, k);
                view.as_ref().map_or_else(|| t.get(&k), |v| v.get(&k))
            })
            .collect();
        for (k, v) in keys.iter().zip(reads) {
            if r.one_in(10) {
                continue; // drops it
            }
            assert_eq!(
                v.await?.as_deref(),
                model.get(k).map(|v| &v[..]),
                "{what}: key {}",
                k.escape_ascii()
            );
        }
        return Ok(());
    }
    let (mut from, mut to) = (r.key(), r.key());
    if from > to {
        std::mem::swap(&mut from, &mut to);
    }
    if r.one_in(3) {
        (from, to) = (Vec::new(), b"z".to_vec());
    }
    let o = r.options();
    let (begin, mut end) = (join(prefix, &from), join(prefix, &to));
    if from.is_empty() && r.one_in(2) {
        end = self::end(prefix); // which does not begin with the prefix
        to = vec![0xff; 4];
    }
    let read = view.map_or_else(
        || t.get_range(&begin, &end, o),
        |v| v.get_range(&begin, &end, o),
    );
    let got = rows(read, r.below(4), o.limit).await?;
    let all = model
        .range(from.clone()..to.clone())
        .map(|(k, v)| (join(prefix, k), v.clone()));
    let mut want: Vec<_> = if o.reverse {
        all.rev().collect()
    } else {
        all.collect()
    };
    if o.limit > 0 {
        want.truncate(o.limit);
    }
    if got != want {
        let show = |l: &[(Vec<u8>, Vec<u8>)]| {
            l.iter()
                .map(|(k, v)| format!("{}={}", k[prefix.len()..].escape_ascii(), v.len()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        panic!(
            "{what}: {}..{} {o:?}\n got {}\nwant {}",
            from.escape_ascii(),
            to.escape_ascii(),
            show(&got),
            show(&want)
        );
    }
    Ok(())
}
