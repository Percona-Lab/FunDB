//! Measures the layer as rust/reference/fdb/main.go does the one in Go. Both print the same lines. SECONDS
//! is for how long each part runs.

#[path = "../tests/common/counting.rs"]
mod counting;

use std::{
    fs,
    future::Future,
    sync::Arc,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::{Duration, Instant},
};

use counting::{ALL, ALL_BYTES, Counting, ON};
use fundb_fdb::{Connect, Database, Mode, RangeOptions, Result};
use smallvec::SmallVec;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROWS: usize = 200_000;
const SIZE: usize = 100;
const TASKS: usize = 64;

/// Returns the CPU time in ns of the C library's threads, and of the others.
fn threads() -> (u64, u64) {
    let (mut network, mut others) = (0, 0);
    for d in fs::read_dir("/proc/self/task").unwrap() {
        let p = d.unwrap().path();
        let Ok(s) = fs::read_to_string(p.join("schedstat")) else {
            continue;
        };
        let n: u64 = s.split(' ').next().unwrap().parse().unwrap();
        if fs::read_to_string(p.join("comm"))
            .unwrap_or_default()
            .starts_with("fdb-network")
        {
            network += n;
        } else {
            others += n;
        }
    }
    (network, others)
}

fn resident() -> f64 {
    counting::resident() as f64 / 1e6
}

fn random(r: &mut u64) -> usize {
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    (*r % ROWS as u64) as usize
}

/// Runs f in n tasks until the time is over. f returns how many things it did.
async fn measure<F, R>(name: &str, n: usize, f: F)
where
    F: Fn(u64) -> R + Send + Sync + Clone + 'static,
    R: Future<Output = Result<usize>> + Send,
{
    let length =
        Duration::from_secs_f64(std::env::var("SECONDS").map_or(4.0, |s| s.parse().unwrap()));
    let mut line = String::new();
    // Counting takes time, so this is another run.
    for counts in [false, true] {
        ON.store(counts, Relaxed);
        let length = if counts { length / 4 } else { length };
        let (allocations, bytes) = (ALL.load(Relaxed), ALL_BYTES.load(Relaxed));
        let (before, begun) = (threads(), Instant::now());
        let tasks: Vec<_> = (0..n)
            .map(|i| {
                let f = f.clone();
                tokio::spawn(async move {
                    let (mut r, mut done) = (i as u64 * 7919 + 1, 0);
                    while begun.elapsed() < length {
                        random(&mut r);
                        done += f(r).await.unwrap();
                    }
                    done
                })
            })
            .collect();
        let mut done = 0.0;
        for t in tasks {
            done += t.await.unwrap() as f64;
        }
        let (took, after) = (begun.elapsed().as_secs_f64(), threads());
        if counts {
            let (a, b) = (
                ALL.load(Relaxed) - allocations,
                ALL_BYTES.load(Relaxed) - bytes,
            );
            line += &format!(
                "  {:7.4} allocations {:8.1} bytes  {:6.1} MB resident",
                a as f64 / done,
                b as f64 / done,
                resident()
            );
        } else {
            let (network, others) = (
                (after.0 - before.0) as f64 / 1e3 / done,
                (after.1 - before.1) as f64 / 1e3 / done,
            );
            line = format!(
                "{name:24} {:10.0}/s  cpu {:7.3} us (network {network:7.3}, others {others:7.3})",
                done / took,
                network + others
            );
        }
    }
    ON.store(false, Relaxed);
    println!("{line}");
}

struct Bench {
    d: Vec<Database>,
    next: AtomicUsize,
    prefix: String,
}

impl Bench {
    fn d(&self) -> &Database {
        &self.d[self.next.fetch_add(1, Relaxed) % self.d.len()]
    }

    fn key(&self, i: usize) -> SmallVec<[u8; 64]> {
        use std::io::Write;
        let mut k = SmallVec::from_slice(self.prefix.as_bytes());
        let mut n = [0; 8];
        write!(&mut n[..], "{i:08}").unwrap();
        k.extend_from_slice(&n);
        k
    }

    fn all(&self) -> (Vec<u8>, Vec<u8>) {
        let p = self.prefix.as_bytes();
        (p.to_vec(), [p, b"\xff"].concat())
    }

    async fn points(&self, n: usize, once: bool, mut r: u64) -> Result<usize> {
        let t = self.d().begin()?;
        let s = t.snapshot().once();
        let mut all = SmallVec::<[_; 100]>::new();
        for _ in 0..n {
            let k = self.key(random(&mut r));
            all.push(if once { s.get(&k) } else { t.get(&k) });
        }
        for v in all {
            assert_eq!(v.await?.unwrap().len(), SIZE);
        }
        Ok(n)
    }

    async fn scan(&self, batches: bool) -> Result<usize> {
        let t = self.d().begin()?;
        let (begin, end) = self.all();
        let o = RangeOptions {
            mode: Mode::WantAll,
            ..Default::default()
        };
        let mut rows = t.snapshot().once().get_range(&begin, &end, o);
        let (mut n, mut bytes) = (0, 0);
        if batches {
            while let Some(b) = rows.next_batch().await? {
                for r in b.iter() {
                    n += 1;
                    bytes += r.key.len() + r.value.len();
                }
            }
        } else {
            while let Some(r) = rows.next().await? {
                n += 1;
                bytes += r.key.len() + r.value.len();
            }
        }
        assert!(n == ROWS && std::hint::black_box(bytes) > n * SIZE);
        Ok(n)
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    ON.store(false, Relaxed);
    let threads = std::env::var("FDB_THREADS").map_or(1, |n| n.parse().unwrap());
    let library = std::env::var("FDB_LIB_DIR")
        .ok()
        .map(|d| format!("{d}/libfdb_c.so").into());
    let d = Connect {
        threads,
        library,
        ..Default::default()
    }
    .connect()
    .unwrap();
    for d in &d {
        d.reach().await.unwrap();
    }
    let b = Arc::new(Bench {
        d,
        next: AtomicUsize::new(0),
        prefix: format!("bench-rs/{}/", std::process::id()),
    });
    for i in (0..ROWS).step_by(2000) {
        let t = b.d().begin().unwrap();
        for j in i..i + 2000 {
            t.set(&b.key(j), &[0; SIZE]);
        }
        t.commit().await.unwrap();
    }
    for (name, n, once) in [
        ("1 read, strict", 1, false),
        ("10 reads, strict", 10, false),
        ("100 reads, strict", 100, false),
        ("100 reads, once", 100, true),
    ] {
        let b = b.clone();
        measure(name, TASKS, move |r| {
            let b = b.clone();
            async move { b.points(n, once, r).await }
        })
        .await;
    }
    for (name, batches) in [("rows in batches", true), ("rows one by one", false)] {
        let b = b.clone();
        measure(name, 4, move |_| {
            let b = b.clone();
            async move { b.scan(batches).await }
        })
        .await;
    }
    let u = b.clone();
    measure("10 rows of a range", TASKS, move |r| {
        let b = u.clone();
        async move {
            let t = b.d().begin()?;
            let at = r as usize % (ROWS - 10);
            let all = t
                .get_range(&b.key(at), &b.key(at + 10), RangeOptions::default())
                .collect()
                .await?;
            assert_eq!(all.len(), 10);
            Ok(1)
        }
    })
    .await;
    let u = b.clone();
    measure("2 changes and a commit", TASKS, move |mut r| {
        let b = u.clone();
        async move {
            let t = b.d().begin()?;
            t.set(&b.key(random(&mut r)), &[0; SIZE]);
            t.set(&b.key(random(&mut r)), &[0; SIZE]);
            t.commit().await?;
            Ok(1)
        }
    })
    .await;
    for n in [0, 1000, 10_000, 10_000] {
        let (mut all, mut r) = (Vec::new(), 5);
        for _ in 0..n {
            let t = b.d().begin().unwrap();
            let reads: SmallVec<[_; 10]> = (0..10).map(|_| t.get(&b.key(random(&mut r)))).collect();
            for v in reads {
                v.await.unwrap();
            }
            all.push(t);
        }
        println!(
            "{n:6} open transactions of 10 reads: {:.1} MB resident",
            resident()
        );
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    println!("after they have ended: {:.1} MB resident", resident());
    let t = b.d().begin().unwrap();
    let (begin, end) = b.all();
    t.clear_range(&begin, &end);
    t.commit().await.unwrap();
    let status = fs::read_to_string("/proc/self/status").unwrap();
    println!(
        "most resident memory: {}",
        status
            .lines()
            .find_map(|l| l.strip_prefix("VmHWM:"))
            .unwrap()
            .trim()
    );
}
