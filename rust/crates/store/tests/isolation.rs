//! What transactions see of others that run at the same time.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::{Database, LockMode};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::time::timeout;

/// The isolation levels, and the one of transactions that are pinned to their snapshot.
const LEVELS: [&str; 5] = [
    "READ UNCOMMITTED",
    "READ COMMITTED",
    "REPEATABLE READ",
    "SERIALIZABLE",
    "snapshot",
];

const MODES: [LockMode; 3] = [LockMode::Local, LockMode::Optimistic, LockMode::Pessimistic];

fn session(db: &Database, level: &str, mode: LockMode) -> Session {
    let mut s = Session::new(db).with_mode(mode);
    s.settings.pinned = level == "snapshot";
    let level = if level == "snapshot" {
        "REPEATABLE READ"
    } else {
        level
    };
    s.level = common::sql::level(level);
    s
}

/// Something that cannot happen if transactions run one after another.
struct Anomaly {
    name: &'static str,
    steps: &'static [(usize, &'static str)],
    /// Looks at the answers of the steps, which are empty for those of failed transactions, and
    /// at the final rows.
    happened: fn(&[String], &str) -> bool,
    /// How many transactions have to succeed for that.
    needed: usize,
    /// At how many of the levels from the first on MySQL lets it happen, and whether MariaDB does
    /// with a snapshot.
    allowed: (usize, bool),
}

const ANOMALIES: [Anomaly; 12] = [
    Anomaly {
        name: "dirty write",
        steps: &[
            (0, "UPDATE t SET v=11 WHERE id=1"),
            (1, "UPDATE t SET v=12 WHERE id=1"),
            (1, "UPDATE t SET v=22 WHERE id=2"),
            (0, "UPDATE t SET v=21 WHERE id=2"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |_, last| last != "1 11; 2 21" && last != "1 12; 2 22",
        needed: 2,
        allowed: (0, false),
    },
    Anomaly {
        name: "dirty read",
        steps: &[
            (0, "UPDATE t SET v=101 WHERE id=1"),
            (1, "SELECT v FROM t WHERE id=1"),
            (0, "ROLLBACK"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[1] == "101",
        needed: 0,
        allowed: (0, false),
    },
    Anomaly {
        name: "intermediate read",
        steps: &[
            (0, "UPDATE t SET v=101 WHERE id=1"),
            (1, "SELECT v FROM t WHERE id=1"),
            (0, "UPDATE t SET v=11 WHERE id=1"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[1] == "101",
        needed: 0,
        allowed: (0, false),
    },
    Anomaly {
        name: "circular reads",
        steps: &[
            (0, "UPDATE t SET v=11 WHERE id=1"),
            (1, "UPDATE t SET v=22 WHERE id=2"),
            (0, "SELECT v FROM t WHERE id=2"),
            (1, "SELECT v FROM t WHERE id=1"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[2] == "22" && r[3] == "11",
        needed: 2,
        allowed: (0, false),
    },
    Anomaly {
        name: "non-repeatable read",
        steps: &[
            (0, "SELECT v FROM t WHERE id=1"),
            (1, "UPDATE t SET v=11 WHERE id=1"),
            (1, "COMMIT"),
            (0, "SELECT v FROM t WHERE id=1"),
            (0, "COMMIT"),
        ],
        happened: |r, _| r[0] != r[3],
        needed: 2,
        allowed: (2, false),
    },
    Anomaly {
        name: "phantom",
        steps: &[
            (0, "SELECT v FROM t WHERE v>=20"),
            (1, "INSERT INTO t VALUES (3,30)"),
            (1, "COMMIT"),
            (0, "SELECT v FROM t WHERE v>=20"),
            (0, "COMMIT"),
        ],
        happened: |r, _| r[0] != r[3],
        needed: 2,
        allowed: (2, false),
    },
    Anomaly {
        name: "read skew",
        steps: &[
            (0, "SELECT v FROM t WHERE id=1"),
            (1, "UPDATE t SET v=12 WHERE id=1"),
            (1, "UPDATE t SET v=18 WHERE id=2"),
            (1, "COMMIT"),
            (0, "SELECT v FROM t WHERE id=2"),
            (0, "COMMIT"),
        ],
        happened: |r, _| r[0] == "10" && r[4] == "18",
        needed: 2,
        allowed: (2, false),
    },
    Anomaly {
        name: "lost update",
        steps: &[
            (0, "SELECT v FROM t WHERE id=1"),
            (1, "SELECT v FROM t WHERE id=1"),
            (0, "UPDATE t SET v=11 WHERE id=1"),
            (1, "UPDATE t SET v=12 WHERE id=1"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[0] == "10" && r[1] == "10",
        needed: 2,
        allowed: (3, false),
    },
    Anomaly {
        name: "write skew",
        steps: &[
            (0, "SELECT v FROM t WHERE id<3"),
            (1, "SELECT v FROM t WHERE id<3"),
            (0, "UPDATE t SET v=11 WHERE id=1"),
            (1, "UPDATE t SET v=21 WHERE id=2"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[0] == "10; 20" && r[1] == "10; 20",
        needed: 2,
        allowed: (3, true),
    },
    Anomaly {
        name: "write skew by a phantom",
        steps: &[
            (0, "SELECT v FROM t WHERE v>=30"),
            (1, "SELECT v FROM t WHERE v>=30"),
            (0, "INSERT INTO t VALUES (3,30)"),
            (1, "INSERT INTO t VALUES (4,40)"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[0].is_empty() && r[1].is_empty(),
        needed: 2,
        allowed: (3, true),
    },
    Anomaly {
        name: "the same, reading FOR UPDATE",
        steps: &[
            (0, "SELECT v FROM t WHERE v>=30 FOR UPDATE"),
            (1, "SELECT v FROM t WHERE v>=30 FOR UPDATE"),
            (0, "INSERT INTO t VALUES (3,30)"),
            (1, "INSERT INTO t VALUES (4,40)"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[0].is_empty() && r[1].is_empty(),
        needed: 2,
        allowed: (2, false),
    },
    Anomaly {
        name: "both in spite of a locked row",
        steps: &[
            (0, "SELECT v FROM t WHERE id=1 FOR UPDATE"),
            (1, "SELECT v FROM t WHERE id=1 FOR UPDATE"),
            (0, "SELECT v FROM t WHERE v>=30"),
            (1, "SELECT v FROM t WHERE v>=30"),
            (0, "INSERT INTO t VALUES (3,30)"),
            (1, "INSERT INTO t VALUES (4,40)"),
            (0, "COMMIT"),
            (1, "COMMIT"),
        ],
        happened: |r, _| r[2].is_empty() && r[3].is_empty(),
        needed: 2,
        allowed: (0, false),
    },
];

/// Runs the steps and tells whether it has happened. A statement that waits does so while others
/// go on, and a transaction that fails is over.
async fn provoke(x: &'static Anomaly, servers: Vec<Database>, level: &str, mode: LockMode) -> bool {
    let mut first = Session::new(&servers[0]);
    first
        .ok("CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
        .await;
    first.ok("INSERT INTO t VALUES (1,10),(2,20)").await;
    let answers = Arc::new(Mutex::new(vec!["failed".to_string(); x.steps.len()]));
    let (mut todo, mut tasks) = (vec![], vec![]);
    for i in 0..2 {
        let (tell, mut next) =
            tokio::sync::mpsc::unbounded_channel::<(usize, tokio::sync::oneshot::Sender<()>)>();
        let mut s = session(&servers[i % servers.len()], level, mode);
        s.autocommit = false;
        let answers = answers.clone();
        todo.push(tell);
        tasks.push(tokio::spawn(async move {
            let mut over = false;
            while let Some((n, done)) = next.recv().await {
                if !over {
                    match s.run(x.steps[n].1).await {
                        Ok(Answer::Rows(r)) => answers.lock().unwrap()[n] = show_rows(&r),
                        Ok(_) => answers.lock().unwrap()[n].clear(),
                        Err(e) => {
                            let e = error_text(&e);
                            assert!(e == "1213" || e == "1020", "{}: {e}", x.name);
                            over = true;
                            s.rollback();
                        }
                    }
                }
                _ = done.send(());
            }
            over
        }));
    }
    for (n, (who, _)) in x.steps.iter().enumerate() {
        let (tell, done) = tokio::sync::oneshot::channel();
        todo[*who].send((n, tell)).unwrap();
        _ = timeout(Duration::from_millis(120), done).await; // or it waits for a lock
    }
    drop(todo);
    let mut succeeded = 0;
    for t in tasks {
        succeeded += !t.await.unwrap() as usize;
    }
    let last = show_rows(&first.rows("SELECT id, v FROM t ORDER BY id").await);
    check(&servers[0], "t").await;
    let answers = answers.lock().unwrap();
    succeeded >= x.needed && (x.happened)(&answers, &last)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn anomalies() {
    let mut tasks = vec![];
    for x in &ANOMALIES {
        for (i, level) in LEVELS.into_iter().enumerate() {
            for mode in MODES {
                for n in 1..=2 {
                    let servers = servers("anomaly", n);
                    tasks.push(tokio::spawn(async move {
                        let allowed = if i == 4 { x.allowed.1 } else { i < x.allowed.0 };
                        let happened = provoke(x, servers, level, mode).await;
                        (
                            happened,
                            allowed,
                            format!("{} at {level}, {mode:?}, {n} servers", x.name),
                        )
                    }));
                }
            }
        }
    }
    let (mut wrong, mut seen) = (vec![], 0);
    for t in tasks {
        let (happened, allowed, what) = t.await.unwrap();
        seen += happened as usize;
        if happened && !allowed {
            wrong.push(what);
        }
    }
    println!("{seen} that are allowed have happened");
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(seen > 30);
}

// The rest checks random transactions that run at the same time, in the way of Elle: each key has
// a list to which transactions append numbers that are used only once. So whatever a transaction
// reads tells which others it comes after, and which it comes before. Circles of these are what
// isolation levels forbid.

/// Something that a transaction has done with a key.
#[derive(Debug)]
struct Event {
    key: usize,
    /// The number that it has appended, or 0 for a read.
    append: usize,
    saw: Vec<usize>,
    /// The read was FOR UPDATE.
    locking: bool,
}

#[derive(Debug, Default)]
struct History {
    /// Of the transaction, as the session saw it.
    begin: Duration,
    end: Duration,
    events: Vec<Event>,
    committed: bool,
    #[allow(dead_code)] // failures show it
    server: usize,
}

fn numbers(text: &str) -> Vec<usize> {
    let all = text.split(',').filter(|s| !s.is_empty());
    all.map(|n| n.parse().unwrap()).collect()
}

const KEYS: usize = 4;
const PER_KEY: usize = 25;

/// Reads the lists of some keys.
async fn read(
    s: &mut Session,
    h: &mut History,
    (from, to): (usize, usize),
    locking: bool,
) -> Result<(), fundb_store::Failure> {
    let how = if locking { " FOR UPDATE" } else { "" };
    let q = format!("SELECT k, v FROM h WHERE k BETWEEN {from} AND {to}{how}");
    let Answer::Rows(rows) = s.run(&q).await? else {
        panic!()
    };
    for key in from..=to {
        let row = rows.iter().find(|r| r[0].n == key as u64);
        let saw = row.map_or(vec![], |r| numbers(&show(&r[1])));
        h.events.push(Event {
            key,
            append: 0,
            saw,
            locking,
        });
    }
    Ok(())
}

async fn transaction(
    s: &mut Session,
    h: &mut History,
    r: &mut Random,
    next: &AtomicUsize,
) -> Result<(), fundb_store::Failure> {
    s.begin().await?;
    for _ in 0..1 + r.below(5) {
        let n = next.fetch_add(1, Relaxed);
        let first = n / (KEYS * PER_KEY) * KEYS; // the keys in use change
        let k = first + r.below(KEYS);
        let append = |h: &mut History| {
            h.events.push(Event {
                key: k,
                append: n,
                saw: vec![],
                locking: false,
            })
        };
        match r.below(8) {
            0 | 1 => read(s, h, (k, k), false).await?,
            2 => read(s, h, (first, first + KEYS - 1), false).await?,
            3 => read(s, h, (k, k), true).await?,
            4 => read(s, h, (first, first + 1), true).await?,
            5 | 6 => {
                append(h);
                let q = format!(
                    "INSERT INTO h VALUES ({k}, '{n}', 1) ON DUPLICATE KEY UPDATE v=CONCAT(v, ',{n}'), n=n+1"
                );
                s.run(&q).await?;
            }
            _ => {
                // A program that writes what it has read.
                read(s, h, (k, k), true).await?;
                let mut saw = h.events.last().unwrap().saw.clone();
                saw.push(n);
                let list: Vec<String> = saw.iter().map(usize::to_string).collect();
                append(h);
                let q = format!(
                    "REPLACE INTO h VALUES ({k}, '{}', {})",
                    list.join(","),
                    saw.len()
                );
                s.run(&q).await?;
            }
        }
    }
    if r.below(12) == 0 {
        s.rollback();
        return Ok(());
    }
    s.commit().await?;
    h.committed = true;
    Ok(())
}

/// Runs random transactions for a while. It returns what they did and the lists at the end.
async fn histories(
    servers: &[Database],
    level: &'static str,
    modes: &'static [LockMode],
    long: bool,
) -> (Vec<History>, HashMap<usize, Vec<usize>>) {
    let mut first = Session::new(&servers[0]);
    first
        .ok("CREATE TABLE h (k INT PRIMARY KEY, v TEXT, n INT NOT NULL, KEY (n))")
        .await;
    let (next, begin) = (Arc::new(AtomicUsize::new(1)), Instant::now());
    let mut tasks = vec![];
    for i in 0..9 {
        let server = i % servers.len();
        let mut s = session(&servers[server], level, LockMode::Local);
        s.settings.long = long;
        let next = next.clone();
        tasks.push(tokio::spawn(async move {
            let mut r = Random::new(i as u64);
            let mut all = vec![];
            while begin.elapsed() < Duration::from_secs(1) {
                s.settings.lock_mode = modes[r.below(modes.len())];
                let mut h = History {
                    begin: begin.elapsed(),
                    server,
                    ..History::default()
                };
                let pinned = s.settings.pinned;
                if let Err(e) = transaction(&mut s, &mut h, &mut r, &next).await {
                    let text = error_text(&e);
                    assert!(text == "1213" || text == "1020", "{text}");
                    s.rollback();
                }
                s.settings.pinned = pinned;
                h.end = begin.elapsed();
                all.push(h);
            }
            all
        }));
    }
    let mut all = vec![];
    for t in tasks {
        all.extend(t.await.unwrap());
    }
    let rows = first.rows("SELECT k, v FROM h").await;
    let lists = rows
        .iter()
        .map(|r| (r[0].n as usize, numbers(&show(&r[1]))));
    let lists = lists.collect();
    check(&servers[0], "h").await;
    (all, lists)
}

/// Kinds of dependencies. The second transaction has overwritten what the first has written, has
/// read it, or has overwritten what the first has read.
const WW: u8 = 1;
const WR: u8 = 2;
/// Read without a lock.
const RW: u8 = 4;
const RW_LOCKED: u8 = 8;
/// It began after the first had ended.
const LATER: u8 = 16;

#[derive(Default)]
struct Graph(Vec<HashMap<usize, u8>>);

impl Graph {
    fn add(&mut self, from: usize, to: usize, kind: u8) {
        if from != to {
            *self.0[from].entry(to).or_default() |= kind;
        }
    }

    /// Finds a way from `a` to `b` over edges of some kinds.
    fn path(&self, a: usize, b: usize, kinds: u8) -> Option<Vec<usize>> {
        let mut before = HashMap::from([(a, a)]);
        let mut queue = VecDeque::from([a]);
        while let Some(at) = queue.pop_front() {
            for (&to, &kind) in &self.0[at] {
                if kind & kinds == 0 || before.contains_key(&to) {
                    continue;
                }
                before.insert(to, at);
                if to == b {
                    let mut list = vec![b];
                    while list[list.len() - 1] != a {
                        list.push(before[&list[list.len() - 1]]);
                    }
                    list.reverse();
                    return Some(list);
                }
                queue.push_back(to);
            }
        }
        None
    }

    /// Returns the nodes that are left after all without a way in have been removed, again and
    /// again. There is a circle if there are any.
    fn circular(&self, kinds: u8) -> HashSet<usize> {
        let mut ways_in = vec![0; self.0.len()];
        for edges in &self.0 {
            for (&to, &kind) in edges {
                ways_in[to] += (kind & kinds != 0) as usize;
            }
        }
        let mut left: HashSet<usize> = (0..self.0.len()).collect();
        let mut queue: Vec<usize> = left.iter().copied().filter(|&i| ways_in[i] == 0).collect();
        while let Some(i) = queue.pop() {
            left.remove(&i);
            for (&to, &kind) in &self.0[i] {
                if kind & kinds != 0 {
                    ways_in[to] -= 1;
                    if ways_in[to] == 0 {
                        queue.push(to);
                    }
                }
            }
        }
        left
    }

    fn circle(&self, kinds: u8) -> Option<Vec<usize>> {
        let left = self.circular(kinds);
        left.iter().find_map(|&a| {
            let next = self.0[a].iter().filter(|(_, k)| **k & kinds != 0);
            next.into_iter()
                .filter(|(b, _)| left.contains(b))
                .find_map(|(&b, _)| self.path(b, a, kinds))
        })
    }
}

/// Looks for what isolation levels forbid and returns examples by kind.
fn judge(all: &[History], last: &HashMap<usize, Vec<usize>>) -> HashMap<&'static str, Vec<String>> {
    let mut found: HashMap<&str, Vec<String>> = HashMap::new();
    let mut g = Graph::default();
    g.0.resize_with(all.len(), HashMap::new);
    let show = |list: &[usize]| -> String {
        let lines = list.iter().filter(|i| **i < all.len());
        lines.map(|&i| format!("\n   {:?}", all[i])).collect()
    };
    let (mut writer, mut final_of) = (HashMap::new(), HashMap::new());
    for (i, h) in all.iter().enumerate() {
        for e in h.events.iter().filter(|e| e.append != 0) {
            writer.insert(e.append, i);
            final_of.insert((i, e.key), e.append);
        }
    }
    let mut times: HashMap<usize, usize> = HashMap::new();
    for (k, list) in last {
        for (i, n) in list.iter().enumerate() {
            *times.entry(*n).or_default() += 1;
            let w = writer[n];
            if !all[w].committed {
                let text = format!("key {k} has {n} of an aborted transaction");
                found.entry("aborted write").or_default().push(text);
            }
            if i > 0 {
                g.add(writer[&list[i - 1]], w, WW);
            }
        }
    }
    // From whose write a read saw something, and whose it did not see.
    let mut plain: Vec<Vec<(Option<usize>, Option<usize>)>> = vec![vec![]; all.len()];
    for (i, h) in all.iter().enumerate() {
        let mut wrote = HashSet::new();
        for e in &h.events {
            if e.append != 0 {
                if h.committed && times.get(&e.append) != Some(&1) {
                    let text = format!("{} of key {}{}", e.append, e.key, show(&[i]));
                    found.entry("lost write").or_default().push(text);
                }
                wrote.insert(e.key);
                continue;
            }
            let others = |l: &[usize]| -> Vec<usize> {
                l.iter().copied().filter(|n| writer[n] != i).collect()
            };
            let none = vec![];
            let saw = others(&e.saw);
            let list = others(last.get(&e.key).unwrap_or(&none));
            if !list.starts_with(&saw) {
                let text = format!("key {} is {list:?} at last{}", e.key, show(&[i]));
                found.entry("dirty read").or_default().push(text);
                continue;
            }
            if !h.committed {
                continue;
            }
            let from = saw.last().map(|n| {
                let w = writer[n];
                if final_of[&(w, e.key)] != *n {
                    let text = format!("{n} of key {}{}", e.key, show(&[i, w]));
                    found.entry("intermediate read").or_default().push(text);
                }
                g.add(w, i, WR);
                w
            });
            let to = list.get(saw.len()).map(|n| writer[n]);
            if let Some(to) = to {
                if e.locking {
                    g.add(i, to, RW_LOCKED);
                } else if !wrote.contains(&e.key) {
                    g.add(i, to, RW);
                }
            }
            if !e.locking && !wrote.contains(&e.key) {
                plain[i].push((from, to));
            }
        }
    }
    // Real time has one node for each end, so that there are few edges.
    let mut order: Vec<usize> = (0..all.len()).filter(|&i| all[i].committed).collect();
    order.sort_by_key(|&i| all[i].end);
    let base = all.len();
    g.0.resize_with(base + order.len(), HashMap::new);
    for (n, &i) in order.iter().enumerate() {
        g.add(i, base + n, LATER);
        if n > 0 {
            g.add(base + n - 1, base + n, LATER);
        }
    }
    for (i, h) in all.iter().enumerate().filter(|(_, h)| h.committed) {
        let n = order.partition_point(|&o| all[o].end < h.begin);
        if n > 0 {
            g.add(base + n - 1, i, LATER);
        }
    }
    for (kind, kinds) in [
        ("circular writes and reads", WW | WR | LATER),
        ("changed in spite of a lock", WW | WR | RW_LOCKED | LATER),
        ("not serializable", WW | WR | RW | RW_LOCKED | LATER),
    ] {
        if let Some(way) = g.circle(kinds) {
            found.entry(kind).or_default().push(show(&way));
        }
    }
    for i in 0..all.len() {
        for (&to, &kind) in &g.0[i] {
            if kind & RW != 0
                && let Some(way) = g.path(to, i, WW | WR | LATER)
            {
                found.entry("not a snapshot").or_default().push(show(&way));
            }
        }
        for (_, to) in &plain[i] {
            let Some(to) = to.filter(|&to| to != i) else {
                continue;
            };
            for (from, _) in &plain[i] {
                if let Some(from) = from.filter(|&f| f != i)
                    && (from == to || g.path(to, from, WW | WR).is_some())
                {
                    let text = show(&[i, to, from]);
                    found
                        .entry("reads of different times")
                        .or_default()
                        .push(text);
                }
            }
            if all[to].committed && all[to].end < all[i].begin {
                found.entry("old data").or_default().push(show(&[i, to]));
            }
        }
    }
    found
}

/// What must not happen at a level.
fn forbidden(level: &str) -> Vec<&'static str> {
    let mut list = vec!["aborted write", "lost write"];
    if level != "READ UNCOMMITTED" {
        list.extend([
            "dirty read",
            "intermediate read",
            "circular writes and reads",
            "old data",
        ]);
        if level != "READ COMMITTED" {
            list.extend(["reads of different times", "changed in spite of a lock"]);
        }
    }
    if matches!(level, "snapshot" | "SERIALIZABLE") {
        list.push("not a snapshot");
    }
    if level == "SERIALIZABLE" {
        list.push("not serializable");
    }
    list
}

async fn judged(servers: &[Database], level: &'static str, modes: &'static [LockMode], long: bool) {
    let (all, last) = histories(servers, level, modes, long).await;
    let found = judge(&all, &last);
    let counts: HashMap<_, _> = found.iter().map(|(k, v)| (k, v.len())).collect();
    let committed = all.iter().filter(|h| h.committed).count();
    println!(
        "{level} {modes:?}: {committed} of {} committed; {counts:?}",
        all.len()
    );
    assert!(committed > if early() { 10 } else { 50 });
    for kind in forbidden(level) {
        if let Some(list) = found.get(kind) {
            panic!(
                "{level} {modes:?}: {kind}, {} times: {}",
                list.len(),
                list[0]
            );
        }
    }
    // The checker has to see what weaker levels let happen.
    if level == "READ COMMITTED" {
        assert!(found.contains_key("not serializable"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_histories() {
    for level in LEVELS {
        for modes in [&MODES[..1], &MODES[1..2], &MODES[2..], &MODES[..]] {
            judged(&servers("history", 3), level, modes, false).await;
        }
    }
}

/// A session tells another one that it has committed, which then has to see that. No measured time
/// may matter for it, nor whether transactions share their versions.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn first_statement_sees_what_is_committed() {
    let db = database("told");
    let mut b = Session::new(&db);
    b.ok("CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL)")
        .await;
    b.ok("INSERT INTO t VALUES (1,0),(2,0)").await;
    // From the ninth transaction on, all of them are many at a time.
    db.assume_time_for_versions(Duration::from_secs(3600));
    let levels = ["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"];
    for i in 0..30 {
        let mut a = Session::new(&db);
        a.level = level(levels[i % 3]);
        for again in 0..2 {
            a.ok("START TRANSACTION").await;
            b.ok("UPDATE t SET v=v+1 WHERE id=1").await;
            let want = vec![vec![int((2 * i + again + 1) as i64)]];
            assert_eq!(a.rows("SELECT v FROM t WHERE id=1").await, want, "{i}");
            a.ok("UPDATE t SET v=v+1 WHERE id=2").await;
            a.ok("COMMIT").await;
        }
    }
    let mut a = Session::new(&db);
    a.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
    b.ok("UPDATE t SET v=0 WHERE id=1").await;
    assert_eq!(a.rows("SELECT v FROM t").await, [[int(60)], [int(60)]]);
}

/// The same with many sessions at a time, of which some are given up at any point, also while they
/// ask for the version of all the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn shared_versions_are_new_enough() {
    let db = database("crowd");
    let mut s = Session::new(&db);
    s.ok("CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL)")
        .await;
    db.assume_time_for_versions(Duration::from_secs(3600));
    let mut tasks = vec![];
    for id in 0..24 {
        s.ok(&format!("INSERT INTO t VALUES ({id},0)")).await;
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            let (mut a, mut b) = (Session::new(&db), Session::new(&db));
            let mut random = Random::new(id);
            for i in 1..60 {
                a.ok("START TRANSACTION").await;
                b.ok(&format!("UPDATE t SET v={i} WHERE id={id}")).await;
                let sql = format!("SELECT v FROM t WHERE id={id}");
                assert_eq!(a.rows(&sql).await, [[int(i)]]);
                a.ok("COMMIT").await;
                let short = Duration::from_micros(random.below(1500) as u64);
                _ = tokio::time::timeout(short, a.run(&sql)).await;
                a = Session::new(&db);
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
}

/// A value of a unique index goes from one row to another one. A snapshot that is not that of the
/// changes has to follow.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn snapshot_follows_unique_values() {
    let db = database("moved");
    let (mut a, mut b) = (Session::new(&db), Session::new(&db));
    a.ok("CREATE TABLE t (id INT PRIMARY KEY, u INT, UNIQUE KEY (u))")
        .await;
    a.ok("INSERT INTO t VALUES (1,10),(2,20),(3,30),(4,40)")
        .await;
    for first in [
        "SELECT id FROM t WHERE id=4",
        "SELECT id FROM t WHERE id=4 FOR UPDATE",
    ] {
        a.ok("START TRANSACTION").await;
        a.ok(first).await;
        b.ok("UPDATE t SET u=u+1 WHERE id=3").await;
        a.ok("UPDATE t SET u=u+100 WHERE id=3").await;
        a.ok("UPDATE t SET u=NULL WHERE id=2").await;
        a.ok("UPDATE t SET u=20 WHERE id=1").await;
        let all = a.rows("SELECT id, u FROM t WHERE u>0").await;
        let want = match first.ends_with("UPDATE") {
            true => "1 20; 4 40; 3 132",
            false => "1 20; 4 40; 3 131",
        };
        assert_eq!(show_rows(&all), want, "{first}");
        a.ok("ROLLBACK").await;
    }
}
