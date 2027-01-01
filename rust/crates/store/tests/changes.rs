//! Random changes of a table while many write it: they succeed, fail, are stopped, or their server
//! goes away. After each one all rows and indexes are compared with what the writers know.
//!
//! Variables of the environment:
//!
//! - `SEED` changes what it does, `FUNDB_TEST_SECONDS` is how long it runs.
//! - `FUNDB_TEST_LOAD` is a number of threads that keep processors busy.
//! - `FUNDB_TEST_KILLS` is the directory of a cluster of FoundationDB. While a table changes, its
//!   processes are killed and started again, one after the other.
//!
//! The part `random` of test/regression runs it for longer, in all these ways.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::alter::{Alteration, Convert};
use fundb_store::catalog::{self, ColumnType};
use fundb_store::ddl::Requester;
use fundb_store::house::Housekeeper;
use fundb_store::table::Table;
use fundb_store::{Arena, Catalog, Database, Failure, Stop, Value};
use sql::{Load, Random, Session, check, create, database, database_at, error_text, show_rows};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

const T: (&str, &str) = ("s", "t");
const WRITERS: usize = 8;
const ROWS: usize = 12_000;
/// Rows that all writers change, from this id on. They keep their w, so no index on it is unique.
const SHARED: usize = 100_000_000;
const SHARED_ROWS: usize = 16;
const PARTITIONS: usize = 3;

/// What is in a row behind its id.
type Values = (i64, usize, String);

/// What the writers know of the table.
struct World {
    /// The rows of each writer.
    own: Vec<Mutex<BTreeMap<usize, Values>>>,
    shared: Vec<AtomicI64>,
    /// Transactions hold it to read, so that whoever has it to write sees a table at rest.
    rest: RwLock<()>,
    over: AtomicBool,
    /// Processes of FoundationDB are killed now and then. Transactions count in the table
    /// `done` then, as there are commits whose end nobody knows.
    kills: bool,
    /// Transactions that were committed, rolled back, given up, and statements with duplicates.
    counts: [AtomicU64; 4],
    /// The last transactions, to explain differences.
    log: Mutex<VecDeque<String>>,
}

impl World {
    fn note(&self, what: String) {
        let mut log = self.log.lock().unwrap();
        log.push_back(what);
        if log.len() > 20_000 {
            log.pop_front();
        }
    }

    /// Lists what has happened to some rows, and all changes of the table.
    fn explain(&self, ids: &[usize]) {
        for l in self.log.lock().unwrap().iter() {
            let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).collect();
            if l.starts_with('#') || ids.iter().any(|id| words.contains(&&id.to_string()[..])) {
                println!("{}", l.replace("longlong", "").replace("xxxxxxxxxx", ""));
            }
        }
    }
}

fn pad(n: usize) -> String {
    format!("{}{}", n * 7919 % 100_003, "x".repeat(150))
}

async fn fill(db: &Database, partitions: &str) -> Arc<World> {
    let columns = "(id INT PRIMARY KEY, v INT, u INT NOT NULL, w VARCHAR(8000), UNIQUE KEY (u))";
    create(db, "t", &format!("{columns}{partitions}"))
        .await
        .unwrap();
    let mut s = Session::new(db);
    let mut own = vec![BTreeMap::new(); WRITERS];
    let ids: Vec<usize> = (0..ROWS)
        .chain((0..SHARED_ROWS).map(|i| SHARED + i))
        .collect();
    for ids in ids.chunks(1000) {
        let mut list = vec![];
        for &id in ids {
            let (v, u) = (0, 2 * id);
            let w = if id < SHARED { pad(id) } else { "same".into() };
            list.push(format!("({id}, {v}, {u}, '{w}')"));
            if id < SHARED {
                own[id % WRITERS].insert(id, (v, u, w));
            }
        }
        s.ok(&format!("INSERT INTO t VALUES {}", list.join(",")))
            .await;
    }
    Arc::new(World {
        own: own.into_iter().map(Mutex::new).collect(),
        shared: (0..SHARED_ROWS).map(|_| AtomicI64::new(0)).collect(),
        rest: RwLock::new(()),
        over: AtomicBool::new(false),
        kills: false,
        counts: Default::default(),
        log: Mutex::default(),
    })
}

/// Waits until FoundationDB has got over what the test before has done to it. Until then nobody
/// knows of some commits whether they have succeeded.
async fn settled(db: &Database) {
    let mut since = Instant::now();
    while since.elapsed() < Duration::from_secs(3) {
        if db.change_settings(&[("none", None)]).await.is_err() {
            since = Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// One statement, and what it does to rows of the writer and to shared ones.
struct Step {
    sql: String,
    rows: Vec<(usize, Option<Values>)>,
    shared: Option<(usize, i64)>,
}

fn fresh(next: &mut usize) -> usize {
    *next += WRITERS;
    *next - WRITERS
}

/// Makes a statement. `next` is an id and, doubled, a unique key that nobody has used.
fn step(r: &mut Random, own: &BTreeMap<usize, Values>, next: &mut usize) -> Step {
    let mut some = || {
        let from = r.below(*next);
        let found = own.range(from..).next().or(own.iter().next());
        let (id, row) = found.unwrap();
        (*id, row.clone())
    };
    let ((a, x), (b, y)) = (some(), some());
    let n = r.below(1000);
    let mut shared = None;
    let (sql, rows) = match r.below(14) {
        0 | 1 => {
            let id = fresh(next);
            let w = if n < 500 { "new".into() } else { pad(n) };
            let sql = format!("INSERT INTO t VALUES ({id}, {n}, {}, '{w}')", 2 * id);
            (sql, vec![(id, Some((n as i64, 2 * id, w)))])
        }
        2 => (format!("DELETE FROM t WHERE id={a}"), vec![(a, None)]),
        3 => {
            let w = "long".repeat(1900);
            let sql = format!("UPDATE t SET w='{w}' WHERE id={a}");
            (sql, vec![(a, Some((x.0, x.1, w)))])
        }
        // Its primary key changes.
        4 | 5 => {
            let mut id = fresh(next);
            while id % PARTITIONS != a % PARTITIONS {
                id = fresh(next);
            }
            let sql = format!("UPDATE t SET id={id} WHERE id={a}");
            (sql, vec![(a, None), (id, Some(x))])
        }
        // A unique key that others in the partition want too.
        6 | 7 => {
            let u = 2 * (PARTITIONS * r.below(17) + a % PARTITIONS) + 1;
            let sql = format!("UPDATE t SET u={u} WHERE id={a}");
            (sql, vec![(a, Some((x.0, u, x.2)))])
        }
        8 => {
            let u = 2 * fresh(next);
            let sql = format!("UPDATE t SET u={u} WHERE id={a}");
            (sql, vec![(a, Some((x.0, u, x.2)))])
        }
        // A new row takes the place of another in the partition with the same unique key.
        9 if *next % PARTITIONS == b % PARTITIONS => {
            let id = fresh(next);
            let sql = format!("REPLACE INTO t VALUES ({id}, {n}, {}, 'both')", y.1);
            (
                sql,
                vec![(b, None), (id, Some((n as i64, y.1, "both".into())))],
            )
        }
        10 | 11 => {
            let (i, d) = (r.below(SHARED_ROWS), 1 + n as i64 % 5);
            shared = Some((i, d));
            let sql = format!("UPDATE t SET v=v+{d} WHERE id={}", SHARED + i);
            (sql, vec![])
        }
        _ => {
            let sql = format!("UPDATE t SET v={n} WHERE id={a}");
            (sql, vec![(a, Some((n as i64, x.1, x.2)))])
        }
    };
    Step { sql, rows, shared }
}

async fn write(db: Database, me: usize, world: Arc<World>) {
    let mut r = Random::new(me as u64 + 100);
    let mut s = Session::new(&db);
    let mut next = ROWS / WRITERS * WRITERS + WRITERS + me;
    let mut number = 0;
    while !world.over.load(Relaxed) {
        let _busy = world.rest.read().await;
        let before = world.own[me].lock().unwrap().clone();
        let (mut own, mut shared) = (before, vec![]);
        let several = r.below(3) > 0 || world.kills;
        let steps = if several { 1 + r.below(6) } else { 1 };
        let slow = r.below(100) == 0;
        let mut failed = None;
        let mut told = format!("{me} ");
        if several {
            s.ok("START TRANSACTION").await;
        }
        for _ in 0..steps {
            let step = step(&mut r, &own, &mut next);
            told += &step.sql;
            match s.run(&step.sql).await {
                Ok(_) => {
                    told += "; ";
                    for (id, row) in step.rows {
                        match row {
                            Some(row) => own.insert(id, row),
                            None => own.remove(&id),
                        };
                    }
                    shared.extend(step.shared);
                }
                Err(Failure::Duplicate(d)) => {
                    let u = d.index.map(|i| &d.table.def.indexes[i].name[..]);
                    let wanted = step.sql.contains("SET u=");
                    assert!(u == Some("u") && wanted, "{}: {u:?}", step.sql);
                    told += " duplicate; ";
                    world.counts[3].fetch_add(1, Relaxed);
                }
                Err(e) => {
                    failed = Some((step.sql, e));
                    break;
                }
            }
            // What the transaction sees by an index is what it has written.
            if r.below(4) == 0 {
                let (id, row) = own.range(r.below(next)..).next().unwrap_or((&0, &DEFAULT));
                let sql = format!("SELECT id, v, w FROM t WHERE u={}", row.1);
                match s.run(&sql).await {
                    Ok(sql::Answer::Rows(found)) if !row.2.is_empty() => {
                        assert_eq!(show_rows(&found), format!("{id} {} {}", row.0, row.2));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        failed = Some((sql, e));
                        break;
                    }
                }
            }
            if slow {
                tokio::time::sleep(Duration::from_millis(r.below(400) as u64)).await;
            }
        }
        let mut count = 0;
        if several && failed.is_none() {
            if r.below(4) == 0 {
                s.rollback();
                count = 1;
            } else if let Err((sql, e)) = commit(&mut s, me, &mut number, world.kills).await {
                failed = Some((sql, e));
            }
        }
        if let Some((sql, e)) = failed {
            let known = ["1205", "1213", "1412"];
            let known = known.contains(&&error_text(&e)[..]);
            // On a slow machine some last longer than FoundationDB allows.
            let old = several && e.code() == Some(TOO_OLD);
            let known = known || old || world.kills && is_passing(&e);
            assert!(known, "{sql}: {e:?}");
            s.rollback();
            count = 2;
            told += &format!(" {}", error_text(&e));
        }
        world.note(format!(
            "{told} {}",
            ["done", "rolled back", "failed"][count]
        ));
        world.counts[count].fetch_add(1, Relaxed);
        if count == 0 {
            *world.own[me].lock().unwrap() = own;
            for (i, d) in shared {
                world.shared[i].fetch_add(d, Relaxed);
            }
        }
    }
}

/// Whether it is a failure of FoundationDB, which ends by itself.
fn is_passing(e: &Failure) -> bool {
    e.code().is_some()
}

async fn commit(
    s: &mut Session,
    me: usize,
    number: &mut usize,
    kills: bool,
) -> Result<(), (String, Failure)> {
    if kills {
        *number += 1;
        let sql = format!("UPDATE done SET n={number} WHERE id={me}");
        if let Err(e) = s.run(&sql).await {
            return Err((sql, e));
        }
    }
    let Err(e) = s.run("COMMIT").await else {
        return Ok(());
    };
    if kills && e.code() == Some(UNKNOWN) {
        s.rollback();
        loop {
            match s.run(&format!("SELECT n FROM done WHERE id={me}")).await {
                Ok(sql::Answer::Rows(n)) if show_rows(&n) == number.to_string() => return Ok(()),
                Ok(_) => break,
                Err(e) => assert!(is_passing(&e), "{e:?}"),
            }
        }
    }
    Err(("COMMIT".into(), e))
}

/// `commit_unknown_result` and `transaction_too_old`
const UNKNOWN: i32 = 1021;
const TOO_OLD: i32 = 1007;

static DEFAULT: Values = (0, 0, String::new());

struct Same;

impl Convert for Same {
    fn convert<'a>(
        &'a self,
        old: &[Value<'a>],
        _: &'a Arena,
        new: &mut [Value<'a>],
    ) -> Result<bool, Failure> {
        new.copy_from_slice(old);
        Ok(true)
    }
}

/// How the table is to change.
#[derive(Clone, Debug)]
struct Plan {
    /// Indexes that it gets unless it has them, or that go.
    add: Vec<usize>,
    drop: Vec<usize>,
    /// All rows are written again, with another primary key if true.
    rewrite: Option<bool>,
}

/// The name of an index, its columns, and whether it is unique. Many rows have the same w.
const INDEXES: [(&str, &[usize], bool); 6] = [
    ("v", &[1], false),
    ("vw", &[1, 3], false),
    ("w", &[3], false),
    ("uw", &[2, 3], true),
    ("vid", &[1, 0], true),
    ("wrong", &[3], true),
];
const WRONG: usize = 5;

impl Plan {
    fn random(r: &mut Random) -> Plan {
        let mut plan = Plan {
            add: vec![],
            drop: vec![],
            rewrite: None,
        };
        for _ in 0..1 + r.below(2) {
            plan.add.push(r.below(WRONG));
        }
        match r.below(10) {
            0 | 1 => plan.drop = std::mem::take(&mut plan.add),
            2 => plan.add.push(WRONG),
            3..=6 => plan.rewrite = Some(r.below(2) == 0),
            _ => plan.drop.push(r.below(WRONG)),
        }
        plan
    }

    fn apply(&self, old: &catalog::Table) -> Alteration {
        let mut def = old.clone();
        let name = |i: usize| INDEXES[i].0;
        def.indexes
            .retain(|ix| !self.drop.iter().any(|&i| name(i) == &ix.name[..]));
        for &i in &self.add {
            let (name, columns, unique) = INDEXES[i];
            if !def.indexes.iter().any(|ix| ix.name == name) {
                def.indexes.push(catalog::Index {
                    name: name.into(),
                    unique,
                    columns: columns.into(),
                    prefixes: vec![0; columns.len()],
                    ..Default::default()
                });
            }
        }
        let mut convert: Option<Arc<dyn Convert>> = None;
        if let Some(keys) = self.rewrite {
            convert = Some(Arc::new(Same));
            def.columns[1].id = 1 + def.columns.iter().map(|c| c.id).max().unwrap();
            def.columns[1].kind = match def.columns[1].kind {
                ColumnType::Int => ColumnType::BigInt,
                _ => ColumnType::Int,
            };
            if keys {
                def.primary_key = match def.primary_key.len() {
                    1 => vec![0, 2],
                    _ => vec![0],
                };
            }
            if let Some(p) = &mut def.partitioning {
                p.anew();
            }
        }
        Alteration {
            convert,
            ..Alteration::new(def)
        }
    }

    async fn run(self, db: Database) -> Result<(), Failure> {
        let plan = |_: &Catalog, old: &Arc<Table>| Ok(self.apply(&old.def));
        db.change_table(T, plan).await.map(|_| ())
    }

    /// As words for another process, and back.
    fn words(&self) -> String {
        let list = |l: &[usize]| l.iter().map(|i| format!("{i},")).collect::<String>();
        let rewrite = self
            .rewrite
            .map_or("no", |keys| ["yes", "keys"][keys as usize]);
        format!("{};{};{rewrite}", list(&self.add), list(&self.drop))
    }

    fn parse(words: &str) -> Plan {
        let parts: Vec<&str> = words.split(';').collect();
        let list = |s: &str| {
            let all = s.split_terminator(',');
            all.map(|i| i.parse().unwrap()).collect()
        };
        Plan {
            add: list(parts[0]),
            drop: list(parts[1]),
            rewrite: match parts[2] {
                "no" => None,
                keys => Some(keys == "keys"),
            },
        }
    }
}

async fn is_busy(db: &Database) -> bool {
    let c = db.catalog().await.unwrap();
    c.table("s", "t").unwrap().def.is_busy()
}

/// Has another process begin with a plan, which is killed after a while.
async fn kill_a_server(db: &Database, plan: &Plan, after: Duration) {
    let mut server = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_server_of_its_own", "--exact", "--nocapture"])
        .env("FUNDB_TEST_PLAN", plan.words())
        .env("FUNDB_TEST_KEYSPACE", db.keyspace().name())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(server.stdout.take().unwrap());
    let begun = move || out.lines().map_while(Result::ok).any(|l| l.contains(BEGUN));
    assert!(tokio::task::spawn_blocking(begun).await.unwrap());
    tokio::time::sleep(after).await;
    server.kill().unwrap();
    server.wait().unwrap();
}

const BEGUN: &str = "it begins";

/// What that process does. It is no test by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_of_its_own() {
    let var = |name| std::env::var(name).ok();
    let (Some(plan), Some(ks)) = (var("FUNDB_TEST_PLAN"), var("FUNDB_TEST_KEYSPACE")) else {
        return;
    };
    let db = database_at(&ks);
    db.catalog().await.unwrap();
    db.set_slowdown(10);
    println!("{BEGUN}");
    let _ = Plan::parse(&plan).run(db).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
}

/// Kills processes of FoundationDB and starts them again, while `on`, until it is dropped.
struct Killer {
    on: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<usize>>,
}

impl Killer {
    fn new(dir: String) -> Killer {
        let (on, over) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (a, b): (_, Arc<AtomicBool>) = (on.clone(), Arc::clone(&over));
        let run = move || {
            let mut r = Random::new(77);
            let mut kills = 0;
            while !b.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(1000 + r.below(1500) as u64));
                if a.load(Relaxed) {
                    kills += kill_one(&dir, &mut r) as usize;
                }
            }
            kills
        };
        let thread = Some(std::thread::spawn(run));
        Killer { on, over, thread }
    }
}

impl Drop for Killer {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
        if let Some(Ok(kills)) = self.thread.take().map(|t| t.join()) {
            println!("{kills} processes of FoundationDB were killed");
        }
    }
}

fn kill_one(dir: &str, r: &mut Random) -> bool {
    use std::process::{Command, Stdio};
    let pattern = format!("^[^ ]*fdbserver .*{dir}/");
    let found = Command::new("pgrep").args(["-f", &pattern]).output();
    let found = String::from_utf8(found.unwrap().stdout).unwrap();
    let all: Vec<&str> = found.split_whitespace().collect();
    if all.is_empty() {
        return false;
    }
    let victim = all[r.below(all.len())];
    let Ok(line) = std::fs::read(format!("/proc/{victim}/cmdline")) else {
        return false;
    };
    let line = String::from_utf8(line).unwrap();
    let words: Vec<&str> = line.trim_end_matches('\0').split('\0').collect();
    let killed = Command::new("kill").args(["-9", victim]).status();
    // On a busy machine it takes a while until its port is free.
    while std::path::Path::new(&format!("/proc/{victim}")).exists() {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(200));
    // `setsid` has it live longer than this process.
    let started = Command::new("setsid")
        .args(["--fork"])
        .args(&words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    killed.unwrap().success() && started.unwrap().success()
}

/// Changes the table once. It returns how that ended, with no work left.
async fn change(db: &Database, r: &mut Random, world: &World) -> &'static str {
    let plan = Plan::random(r);
    let after = Duration::from_millis(r.below(900) as u64);
    let may_fail = plan.add.contains(&WRONG);
    let server = db.beside(None);
    server.set_slowdown([-1, 10][r.below(2)]);
    let fine = |done: Result<(), Failure>, other: &str| match done {
        Ok(()) => true,
        Err(Failure::Duplicate(_)) if may_fail => false,
        Err(e) if error_text(&e) == other => false,
        Err(e) if world.kills && is_passing(&e) => false,
        Err(e) => panic!("{plan:?}: {e:?}"),
    };
    world.note(format!("# {plan:?}"));
    let what = match r.below(10) {
        0 | 1 => {
            let stop = Stop::default();
            let own = server.for_session(Requester {
                patience: Duration::from_secs(30),
                stop: stop.clone(),
                ..Default::default()
            });
            let task = tokio::spawn(plan.clone().run(own));
            tokio::time::sleep(after).await;
            stop.stop();
            match fine(task.await.unwrap(), "1317") {
                true => "done",
                false => "stopped",
            }
        }
        2 | 3 => {
            match tokio::time::timeout(after, plan.clone().run(server)).await {
                Ok(done) => fine(done, ""),
                Err(_) => false,
            };
            "dropped"
        }
        4..=6 => {
            kill_a_server(db, &plan, after).await;
            let busy = is_busy(db).await;
            let mut keepers = [0, 1].map(|_| {
                Housekeeper::new(&db.beside(None)).with_silence(Duration::from_millis(1500))
            });
            let begin = Instant::now();
            while is_busy(db).await {
                let [a, b] = &mut keepers;
                let (a, b) = tokio::join!(a.look(), b.look());
                let done = a.and(b);
                assert!(done.is_ok() || world.kills, "{done:?}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                assert!(begin.elapsed() < Duration::from_secs(120), "{plan:?}");
            }
            if busy { "taken over" } else { "gone" }
        }
        // Somebody else wants to change it too.
        7 => {
            let other = Plan {
                add: vec![r.below(WRONG)],
                drop: vec![],
                rewrite: None,
            };
            let other = tokio::spawn(other.run(db.beside(None)));
            fine(plan.clone().run(server).await, "");
            fine(other.await.unwrap(), "");
            "two"
        }
        _ => match fine(plan.clone().run(server).await, "") {
            true => "done",
            false => "failed",
        },
    };
    // This waits until somebody who stopped has undone all.
    while let Err(e) = db.alter_table(T, |_| Ok(())).await {
        assert!(world.kills && is_passing(&e), "{e:?}");
    }
    what
}

/// Compares all there is, while nobody writes.
async fn compare(db: &Database, world: &World) {
    let _rest = world.rest.write().await;
    check(db, "t").await;
    let mut all = BTreeMap::new();
    for own in &world.own {
        all.extend(own.lock().unwrap().clone());
    }
    for (i, v) in world.shared.iter().enumerate() {
        let id = SHARED + i;
        all.insert(id, (v.load(Relaxed), 2 * id, "same".into()));
    }
    let mut s = Session::new(db);
    let mut found = vec![];
    loop {
        let from = found.last().map_or(0, |row: &sql::Row| row[0].get().n + 1);
        let sql = format!("SELECT * FROM t WHERE id>={from} ORDER BY id LIMIT 3000");
        match s.run(&sql).await {
            Ok(sql::Answer::Rows(some)) if some.is_empty() => break,
            Ok(sql::Answer::Rows(some)) => found.extend(some),
            Ok(_) => unreachable!(),
            Err(e) => assert!(is_passing(&e), "{e:?}"),
        }
    }
    let count = found.len();
    let found: BTreeMap<usize, String> = (found.iter())
        .map(|row| {
            (
                row[0].get().n as usize,
                show_rows(std::slice::from_ref(row)),
            )
        })
        .collect();
    let all: BTreeMap<usize, String> = (all.iter())
        .map(|(id, (v, u, w))| (*id, format!("{id} {v} {u} {w}")))
        .collect();
    let wrong = |id: &&usize| found.get(id) != all.get(id);
    let mut wrong: Vec<usize> = found
        .keys()
        .chain(all.keys())
        .filter(wrong)
        .copied()
        .collect();
    if !wrong.is_empty() {
        wrong.sort();
        wrong.dedup();
        world.explain(&wrong[..wrong.len().min(5)]);
        for id in &wrong {
            let short =
                |m: &BTreeMap<usize, String>| m.get(id).map(|s| s[..s.len().min(40)].to_string());
            println!("found {:?} instead of {:?}", short(&found), short(&all));
        }
        panic!("{} rows are wrong", wrong.len());
    }
    assert_eq!(count, all.len());
}

async fn random_changes(partitions: &str, seed: u64) {
    let var = |name| std::env::var(name).ok();
    let number = |name, other| var(name).map_or(other, |s| s.parse().unwrap());
    let seconds = number("FUNDB_TEST_SECONDS", 5);
    println!("SEED={}", number("SEED", 1));
    let _load = Load::new(number("FUNDB_TEST_LOAD", 0) as usize);
    let killer = var("FUNDB_TEST_KILLS").map(Killer::new);
    let db = database("changes");
    if killer.is_some() {
        settled(&db).await;
    }
    let mut world = fill(&db, partitions).await;
    if killer.is_some() {
        Arc::get_mut(&mut world).unwrap().kills = true;
        create(&db, "done", "(id INT PRIMARY KEY, n INT)")
            .await
            .unwrap();
        let rows: Vec<String> = (0..WRITERS).map(|i| format!("({i}, 0)")).collect();
        let sql = format!("INSERT INTO done VALUES {}", rows.join(","));
        Session::new(&db).ok(&sql).await;
    }
    let kill = |on| {
        if let Some(k) = &killer {
            k.on.store(on, Relaxed);
        }
    };
    let other = db.beside(None);
    let writers: Vec<_> = (0..WRITERS)
        .map(|me| {
            let db = [&db, &other][me % 2].clone();
            tokio::spawn(write(db, me, world.clone()))
        })
        .collect();
    let mut r = Random::new(seed);
    let mut ends: BTreeMap<&str, usize> = BTreeMap::new();
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(seconds) {
        kill(true);
        let how = tokio::time::timeout(Duration::from_secs(180), change(&db, &mut r, &world));
        let Ok(how) = how.await else {
            world.explain(&[]);
            let c = db.catalog().await.unwrap();
            let t = c.table("s", "t").unwrap();
            println!("{:?} {:?}", t.def.rewrite, t.def.indexes);
            panic!("a change does not end");
        };
        kill(false);
        world.note(format!("# {how}"));
        *ends.entry(how).or_default() += 1;
        compare(&db, &world).await;
        assert!(!writers.iter().any(|w| w.is_finished()), "a writer failed");
    }
    world.over.store(true, Relaxed);
    for w in writers {
        w.await.unwrap();
    }
    compare(&db, &world).await;
    println!("changes: {ends:?}, transactions: {:?}", world.counts);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_a_table() {
    random_changes("", 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_a_table_with_partitions() {
    random_changes(" PARTITION BY HASH (id) PARTITIONS 3", 2).await;
}
