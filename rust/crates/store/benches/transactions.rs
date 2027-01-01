//! Whole statements and transactions beside Go: `rust/reference/store/transactions_test.go` does
//! the same and prints the same lines. It needs a cluster.
//!
//! SECONDS is for how long each part runs, TASKS how many sessions there are, and WORKERS how
//! many threads they have. REPEAT does everything several times, to see whether memory grows.
//! UNLOCKED has reads at SERIALIZABLE go without locks. Arguments choose parts whose names contain one of them.

#[path = "../../fdb/tests/common/counting.rs"]
mod counting;

use counting::{ALL, ALL_BYTES, Counting, ON, resident};
use fundb_fdb as fdb;
use fundb_store::catalog::{self, ColumnType, IndexState};
use fundb_store::keys::Bound;
use fundb_store::{
    Access, Arena, Catalog, Counter, Database, Done, Level, Options, ReadOptions, RowLock,
    StatementKind, Txn, Value,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROWS: u64 = 20_000;
const RANGE: u64 = 100;
const COLUMNS: [usize; 4] = [0, 1, 2, 3];

type Result<T = ()> = fundb_store::failure::Result<T>;

fn number(name: &str, usual: f64) -> f64 {
    std::env::var(name).map_or(usual, |s| s.parse().unwrap())
}

/// CPU time in ns of the C library's threads, and of the others.
fn threads() -> (u64, u64) {
    let (mut network, mut others) = (0, 0);
    for d in std::fs::read_dir("/proc/self/task").unwrap() {
        let p = d.unwrap().path();
        let Ok(s) = std::fs::read_to_string(p.join("schedstat")) else {
            continue;
        };
        let n: u64 = s.split(' ').next().unwrap().parse().unwrap();
        let name = std::fs::read_to_string(p.join("comm")).unwrap_or_default();
        *if name.starts_with("fdb-network") {
            &mut network
        } else {
            &mut others
        } += n;
    }
    (network, others)
}

/// Prints the resident memory of the process, now and at its peak.
fn memory(when: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
    let peak = peak.unwrap().trim().trim_end_matches(" kB");
    let peak = peak.parse::<f64>().unwrap() * 1024.0 / 1e6;
    let now = resident() as f64 / 1e6;
    println!("memory {when}: {now:.1} MB resident, {peak:.1} MB at the peak");
}

fn random(r: &mut u64) -> u64 {
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    *r % ROWS
}

fn digits(r: &mut u64, n: usize) -> Vec<u8> {
    let digit = |i| match i % 12 {
        11 => b'-',
        _ => b'0' + (random(r) % 10) as u8,
    };
    (0..n).map(digit).collect()
}

/// A session, with what it uses again and again.
struct Session {
    db: Database,
    t: Txn,
    arena: Arena,
    /// How it reads rows that it does not change.
    reads: ReadOptions,
    r: u64,
    seen: u64,
}

/// The table as the definitions have it, with the ways to read it that statements need. A server
/// keeps them with its plans.
struct Plans {
    catalog: Arc<Catalog>,
    c: Access,
    k: Access,
    all: Access,
}

impl Plans {
    fn of(catalog: &Arc<Catalog>) -> Plans {
        let table = catalog.table("s", "sbtest").unwrap();
        let of = |wanted: &[usize]| Access::of_rows(table, wanted, &catalog.packing);
        Plans {
            catalog: catalog.clone(),
            c: of(&[2]),
            k: of(&[1]),
            all: of(&COLUMNS),
        }
    }
}

const LOCKS: ReadOptions = ReadOptions {
    locking: true,
    lock: RowLock::Wait,
    guard: false,
    reverse: false,
    limit: 0,
    partial: false,
    once: false,
};

/// Runs a block as a statement, as a server does.
macro_rules! statement {
    ($t:expr, $p:expr, $level:expr, $writes:expr, $body:expr) => {{
        let kind = StatementKind {
            writes: $writes,
            exact: false,
        };
        let mut r = $t.enter($level, kind).await?;
        loop {
            assert!(Arc::ptr_eq(r.catalog(), &$p.catalog));
            let done: Result<Done<()>> = async { $body }.await;
            if $t.leave(&mut r, done).await?.is_some() {
                break;
            }
        }
    }};
}

impl Session {
    async fn new(db: &Database, r: u64) -> Session {
        Session {
            db: db.clone(),
            t: db.begin().await.unwrap(),
            arena: Arena::new(64 << 20),
            reads: ReadOptions::default(),
            r,
            seen: 0,
        }
    }

    async fn point(&mut self, p: &Plans, level: Level) -> Result {
        let id = [Value::int(random(&mut self.r) as i64)];
        let (t, arena) = (&mut self.t, &mut self.arena);
        statement!(t, p, level, false, {
            let read = t.point(&p.c, 0, &id, &self.reads).await?;
            let rows = read.row(t, &p.c).await?;
            arena.reset();
            let mut row = [Value::NULL];
            rows.read(&p.c, 0, arena, &mut row)?;
            self.seen += row[0].s.len() as u64;
            Ok(Done::new(()))
        });
        Ok(())
    }

    async fn range(&mut self, p: &Plans, level: Level, access: &Access) -> Result {
        let id = (random(&mut self.r) % (ROWS - RANGE)) as i64;
        let limit = |n| Bound {
            value: Value::int(n),
            inclusive: true,
            begins: false,
        };
        let (t, arena) = (&mut self.t, &mut self.arena);
        statement!(t, p, level, false, {
            let (low, high) = (limit(id), limit(id + RANGE as i64 - 1));
            let range = access.range(0, &[], Some(&low), Some(&high));
            let mut scan = t.scan(access, [(0, range)], &self.reads).await?;
            let mut n = 0;
            while let Some(rows) = scan.next_batch(t).await? {
                arena.reset();
                let mut row = [Value::NULL];
                for i in 0..rows.len() {
                    rows.read(access, i, arena, &mut row)?;
                    self.seen += row[0].n + row[0].s.len() as u64;
                }
                n += rows.len();
            }
            assert_eq!(n, RANGE as usize);
            Ok(Done::new(()))
        });
        Ok(())
    }

    /// Changes `k`, which has an index, or `c`, or removes the row.
    async fn change(&mut self, p: &Plans, level: Level, id: u64, column: usize) -> Result {
        let text = digits(&mut self.r, if column == 2 { 119 } else { 0 });
        let (t, arena) = (&mut self.t, &mut self.arena);
        statement!(t, p, level, true, {
            let mut batch = t.batch();
            let key = [Value::int(id as i64)];
            let read = t.point(&p.all, 0, &key, &LOCKS).await?;
            let rows = read.row(t, &p.all).await?;
            if rows.is_empty() {
                return Ok(Done::new(())); // somebody has removed it and goes on
            }
            arena.reset();
            let mut old = [Value::NULL; 4];
            rows.read(&p.all, 0, arena, &mut old)?;
            let mut new = old;
            match column {
                0 => batch.delete(t, &p.all.table, &old)?,
                1 => new[1].n += 1,
                _ => new[2].s = &text,
            }
            if column > 0 {
                batch.update(t, &p.all.table, &old, &new).await?;
            }
            Ok(Done::written((), batch))
        });
        Ok(())
    }

    async fn insert(&mut self, p: &Plans, level: Level, id: Option<u64>) -> Result {
        let k = random(&mut self.r);
        let (c, pad) = (digits(&mut self.r, 119), digits(&mut self.r, 59));
        let t = &mut self.t;
        statement!(t, p, level, true, {
            let mut batch = t.batch();
            let id = match id {
                None => self.db.take_numbers(&p.all.table, Counter::Auto, 1).await?,
                Some(id) => id,
            };
            let row = [
                Value::int(id as i64),
                Value::int(k as i64),
                Value::string(&c),
                Value::string(&pad),
            ];
            batch.insert(t, &p.all.table, &row).await?;
            Ok(Done::written((), batch))
        });
        Ok(())
    }

    /// The transaction of sysbench's oltp_read_write.
    async fn sysbench(&mut self, p: &Plans, level: Level) -> Result {
        if level == Level::Serializable {
            let lock = match std::env::var("UNLOCKED") {
                Ok(_) => RowLock::None,
                Err(_) => RowLock::Share,
            };
            self.reads = ReadOptions { lock, ..LOCKS };
        }
        self.t.several();
        for _ in 0..10 {
            self.point(p, level).await?;
        }
        for access in [&p.c, &p.k, &p.c, &p.c] {
            self.range(p, level, access).await?;
        }
        let ids: [u64; 3] = std::array::from_fn(|_| random(&mut self.r));
        self.change(p, level, ids[0], 1).await?;
        self.change(p, level, ids[1], 2).await?;
        self.change(p, level, ids[2], 0).await?;
        self.insert(p, level, Some(ids[2])).await?;
        self.t.commit().await
    }

    async fn mixed(&mut self, p: &Plans) -> Result {
        let level = Level::RepeatableRead;
        self.t.several();
        let ids: [u64; 2] = std::array::from_fn(|_| random(&mut self.r));
        self.change(p, level, ids[0], 2).await?;
        self.point(p, level).await?;
        self.change(p, level, ids[1], 2).await?;
        self.t.commit().await
    }

    /// The least that a point read needs of FoundationDB's client: the versions and the row.
    async fn bare(&mut self, p: &Plans) -> Result {
        let id = random(&mut self.r);
        let mut key = vec![];
        p.all.table.parts[0].row_key(&[Value::int(id as i64)], &mut key);
        let t = self.db.connection().begin()?;
        let view = t.snapshot();
        let (version, row) = (view.get(b"\xff/metadataVersion"), view.get(&key));
        self.seen += version.await?.map_or(0, |v| v.len()) as u64;
        self.seen += row.await?.map_or(0, |v| v.len()) as u64;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Bare,
    Point,
    Range,
    Index,
    Insert,
    Sysbench,
    /// The same with this level.
    Serializable,
    /// A change, a read of another row, and a change.
    Mixed,
}

/// Runs a part with all sessions until the time is over and prints what it takes.
async fn measure(db: &Database, p: &Arc<Plans>, part: Part) {
    let name = format!("{part:?}").to_lowercase();
    let mut chosen = std::env::args().skip(1).filter(|a| !a.starts_with("--"));
    let some = std::env::args().skip(1).any(|a| !a.starts_with("--"));
    if some && !chosen.any(|a| name.contains(&a)) {
        return;
    }
    let length = Duration::from_secs_f64(number("SECONDS", 4.0));
    let tasks = number("TASKS", 16.0) as u64;
    let failed = Arc::new(AtomicU64::new(0));
    let mut line = String::new();
    // Counting takes time, so this is another run.
    for counts in [false, true] {
        ON.store(counts, Relaxed);
        let length = if counts { length / 4 } else { length };
        let (allocations, bytes) = (ALL.load(Relaxed), ALL_BYTES.load(Relaxed));
        let (before, begun) = (threads(), Instant::now());
        let run = |i: u64| {
            let (db, p, failed) = (db.clone(), p.clone(), failed.clone());
            async move {
                let mut s = Session::new(&db, i * 7919 + 1).await;
                let mut done = 0u64;
                while begun.elapsed() < length {
                    if part != Part::Bare {
                        s.t.renew().await.unwrap();
                    }
                    let alone = Level::Alone;
                    let ok = match part {
                        Part::Bare => s.bare(&p).await,
                        Part::Point => s.point(&p, alone).await,
                        Part::Range => s.range(&p, alone, &p.c).await,
                        Part::Index => {
                            let id = random(&mut s.r);
                            s.change(&p, alone, id, 1).await
                        }
                        Part::Insert => s.insert(&p, alone, None).await,
                        Part::Sysbench => s.sysbench(&p, Level::RepeatableRead).await,
                        Part::Serializable => s.sysbench(&p, Level::Serializable).await,
                        Part::Mixed => s.mixed(&p).await,
                    };
                    match ok {
                        Ok(()) => done += 1,
                        Err(e) if e.is_conflict() => {
                            s.t.rollback();
                            failed.fetch_add(1, Relaxed);
                        }
                        Err(e) => panic!("{e:?}"),
                    }
                }
                done
            }
        };
        let all: Vec<_> = (0..tasks).map(|i| tokio::spawn(run(i))).collect();
        let mut done = 0.0;
        for t in all {
            done += t.await.unwrap() as f64;
        }
        let (took, after) = (begun.elapsed().as_secs_f64(), threads());
        if counts {
            line += &format!(
                "  {:7.2} allocations {:8.0} bytes  {:6.1} MB resident  {} conflicts",
                (ALL.load(Relaxed) - allocations) as f64 / done,
                (ALL_BYTES.load(Relaxed) - bytes) as f64 / done,
                resident() as f64 / 1e6,
                failed.load(Relaxed),
            );
        } else {
            let of = |a: u64, b: u64| (a - b) as f64 / 1e3 / done;
            let (network, others) = (of(after.0, before.0), of(after.1, before.1));
            line = format!(
                "{name:9} {:8.0}/s {:7.2} ms  cpu {:7.1} us (network {network:7.1}, others {others:7.1})",
                done / took,
                1e3 * took * tasks as f64 / done,
                network + others
            );
        }
    }
    ON.store(false, Relaxed);
    println!("{line}");
}

fn definition() -> catalog::Table {
    let column = |id, name: &str, kind, length| catalog::Column {
        id,
        name: name.into(),
        kind,
        length,
        not_null: true,
        ..Default::default()
    };
    let mut def = catalog::Table {
        columns: vec![
            column(1, "id", ColumnType::Int, 0),
            column(2, "k", ColumnType::Int, 0),
            column(3, "c", ColumnType::Char, 120),
            column(4, "pad", ColumnType::Char, 60),
        ],
        primary_key: vec![0],
        indexes: vec![catalog::Index {
            name: "k".into(),
            columns: vec![1],
            prefixes: vec![0],
            state: IndexState::Public,
            ..Default::default()
        }],
        ..Default::default()
    };
    def.columns[0].auto_increment = true;
    def
}

async fn fill(db: &Database) -> Arc<Plans> {
    let schema = catalog::Schema::default();
    db.create_schema("s", &schema).await.unwrap();
    let name = ("s", "sbtest");
    db.create_table(name, &definition(), ROWS + 1, false)
        .await
        .unwrap();
    let c = db.catalog().await.unwrap();
    let table = c.table("s", "sbtest").unwrap().clone();
    let mut r = 1;
    for from in (0..ROWS).step_by(1000) {
        let texts: Vec<_> = (0..1000)
            .map(|_| (random(&mut r), digits(&mut r, 119), digits(&mut r, 59)))
            .collect();
        let rows = texts.iter().enumerate().flat_map(|(i, (k, c, pad))| {
            [
                Value::int((from + i as u64) as i64),
                Value::int(*k as i64),
                Value::string(c),
                Value::string(pad),
            ]
        });
        let rows: Vec<Value> = rows.collect();
        let mut t = db.begin().await.unwrap();
        t.catalog().await.unwrap();
        let mut batch = t.batch();
        batch.insert(&mut t, &table, &rows).await.unwrap();
        batch.apply(&mut t).unwrap();
        t.commit().await.unwrap();
    }
    Arc::new(Plans::of(&c))
}

async fn run() {
    let library = std::env::var("FDB_LIB_DIR").ok();
    let o = Options {
        connect: fdb::Connect {
            library: library.map(|d| format!("{d}/libfdb_c.so").into()),
            threads: number("FDB_THREADS", 1.0) as usize,
            ..Default::default()
        },
        keyspace: format!("bench/{}", std::process::id()),
        ..Options::default()
    };
    let db = Database::open(o).await.unwrap();
    memory("at the start");
    let plans = fill(&db).await;
    memory("with the rows written");
    use Part::*;
    for i in 1..=number("REPEAT", 1.0) as usize {
        for part in [
            Bare,
            Point,
            Range,
            Index,
            Insert,
            Sysbench,
            Serializable,
            Mixed,
        ] {
            measure(&db, &plans, part).await;
        }
        memory(&format!("after round {i}"));
    }
}

fn main() {
    ON.store(false, Relaxed);
    let workers = number("WORKERS", 2.0) as usize;
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    let runtime = runtime.worker_threads(workers).enable_all().build();
    runtime.unwrap().block_on(run());
}
