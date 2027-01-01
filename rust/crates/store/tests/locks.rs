//! Transactions that want the same rows: who waits for whom, and what they see then.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::locks::{Hold, Holder, LockMode, Locks, Stop, lock_name};
use fundb_store::{Database, Failure, Level};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};

const FILL: [&str; 2] = [
    "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, w INT, KEY (v), KEY (w, v))",
    "INSERT INTO t VALUES (1,10,1),(2,20,2),(3,30,2),(4,40,3)",
];

/// A session in a task of its own.
struct Actor {
    todo: mpsc::UnboundedSender<String>,
    done: mpsc::UnboundedReceiver<String>,
}

fn actor(mut s: Session) -> Actor {
    let (todo, mut next) = mpsc::unbounded_channel::<String>();
    let (tell, done) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(sql) = next.recv().await {
            let answer = match s.run(&sql).await {
                Ok(Answer::Rows(r)) => show_rows(&r),
                Ok(Answer::Changed(n)) => n.to_string(),
                Err(Failure::NoIndex) => "Error 1305".into(),
                Err(e) => format!("Error {}", error_text(&e)),
            };
            if tell.send(answer).is_err() {
                break;
            }
        }
    });
    Actor { todo, done }
}

/// Servers, and the locks that they share.
type Servers = (Vec<Database>, Option<Arc<Together>>);

fn one_server() -> Servers {
    (vec![database("scenario")], None)
}

fn two_servers() -> Servers {
    let (all, locks) = servers_and_locks("scenario", 2);
    (all, Some(locks))
}

/// Plays a scenario, whose lines are: session, statement, answer. It returns what was different.
async fn play(at: &Servers, name: &str, lines: &[&str]) -> Vec<String> {
    let (servers, together) = at;
    let (locks, mode) = match together {
        Some(t) => (&t.locks, LockMode::Pessimistic),
        None => (servers[0].locks(), LockMode::Local),
    };
    let mut first = Session::new(&servers[0]);
    for sql in FILL {
        first.ok(sql).await;
    }
    let mut actors: HashMap<&str, Actor> = HashMap::new();
    let mut wrong = vec![];
    for line in lines {
        let mut words = line.splitn(3, '|');
        let (who, what, want) = (
            words.next().unwrap(),
            words.next().unwrap(),
            words.next().unwrap(),
        );
        let a = actors.entry(who).or_insert_with(|| {
            let db = &servers[(who.as_bytes()[0] - b'a') as usize % servers.len()];
            let mut s = Session::new(db).with_mode(mode);
            s.autocommit = false;
            s.settings.pinned = name.starts_with("snapshot: ");
            actor(s)
        });
        if what == "waits" {
            let before = locks.waits().len();
            a.todo.send(want.into()).unwrap();
            let waits = async {
                while locks.waits().len() == before {
                    sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::select! {
                _ = waits => continue,
                r = a.done.recv() => {
                    wrong.push(format!("{name}: {want} did not wait: {r:?}"));
                    return wrong;
                }
            }
        }
        if what != "done" {
            a.todo.send(what.into()).unwrap();
        }
        let got = timeout(Duration::from_secs(20), a.done.recv()).await;
        let got = got.map_or("hangs".into(), |r| r.unwrap_or("died".into()));
        if got != want {
            let waits = locks.waits();
            wrong.push(format!("{name}: {line}\n    got {got} {waits:?}"));
        }
        if got == "hangs" || got == "died" {
            break;
        }
    }
    drop(actors);
    wrong
}

/// One file has what the Go version answers, except that new rows in a range that a transaction
/// wants to change are noticed at once if it is pinned to its snapshot, as MariaDB does. The other
/// one has answers of MySQL 9.7, about locks that are shared, rows that appear, and rows that
/// serve as a mutex for others.
async fn scenarios(servers: impl Fn() -> Servers) {
    let all = concat!(
        include_str!("../testdata/scenarios.txt"),
        include_str!("../testdata/mysql.txt")
    );
    let mut tasks = vec![];
    for s in all.split("# ").filter(|s| !s.is_empty()) {
        let servers = servers();
        tasks.push(tokio::spawn(async move {
            let mut lines = s.lines();
            let name = lines.next().unwrap();
            play(&servers, name, &lines.collect::<Vec<_>>()).await
        }));
    }
    let mut wrong = vec![];
    let n = tasks.len();
    for t in tasks {
        wrong.extend(t.await.unwrap());
    }
    assert!(n > 100, "{n}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn scenarios_on_one_server() {
    scenarios(one_server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn scenarios_on_two_servers() {
    scenarios(two_servers).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn deadlocks_and_phantoms() {
    let lines = [
        "a|UPDATE t SET v=v+1 WHERE id=1|1",
        "b|UPDATE t SET v=v+1 WHERE id=2|1",
        "a|waits|UPDATE t SET v=v+1 WHERE id=2",
        "b|UPDATE t SET v=v+1 WHERE id=1|Error 1213",
        "a|done|1",
        "a|COMMIT|0",
        "a|SELECT v FROM t ORDER BY id|11; 21; 30; 40",
        "a|COMMIT|0",
        // What was read with a lock must not change, not even by rows appearing.
        "a|SELECT v FROM t FOR UPDATE|11; 21; 30; 40",
        "a|UPDATE t SET v=1 WHERE id=1|1",
        "b|INSERT INTO t VALUES (8,8,8)|1",
        "b|COMMIT|0",
        "a|COMMIT|Error 1213",
        // Three in a circle.
        "a|UPDATE t SET v=v+1 WHERE id=1|1",
        "b|UPDATE t SET v=v+1 WHERE id=2|1",
        "c|UPDATE t SET v=v+1 WHERE id=3|1",
        "a|waits|UPDATE t SET v=v+1 WHERE id=2",
        "b|waits|UPDATE t SET v=v+1 WHERE id=3",
        "c|UPDATE t SET v=v+1 WHERE id=1|Error 1213",
        "b|done|1",
        "b|COMMIT|0",
        "a|done|1",
        "a|COMMIT|0",
    ];
    for at in [one_server(), two_servers()] {
        let wrong = play(&at, "deadlock", &lines).await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        check(&at.0[0], "t").await;
        assert!(at.0[0].locks().is_empty());
        assert!(at.1.is_none_or(|t| t.locks.is_empty()));
    }
}

/// Moves money between a few accounts in many sessions. Every snapshot has to show the same
/// total.
async fn transfers(servers: &[Database], mode: LockMode) -> usize {
    const ACCOUNTS: usize = 6;
    const TOTAL: i64 = 6000;
    let mut s = Session::new(&servers[0]);
    s.ok("CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
        .await;
    for i in 0..ACCOUNTS {
        s.ok(&format!(
            "INSERT INTO t VALUES ({i}, {})",
            TOTAL / ACCOUNTS as i64
        ))
        .await;
    }
    s.ok("CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
        .await;
    async fn total(s: &mut Session, r: &mut Random) -> Result<(), Failure> {
        let q = ["SELECT v FROM t", "SELECT v FROM t WHERE v > -1000000"][r.below(2)];
        let Answer::Rows(rows) = s.run(q).await? else {
            panic!()
        };
        let sum: i64 = rows.iter().map(|r| r[0].n as i64).sum();
        assert_eq!((sum, rows.len()), (TOTAL, ACCOUNTS));
        Ok(())
    }
    async fn transfer(s: &mut Session, r: &mut Random) -> Result<(), Failure> {
        s.begin().await?;
        let early = r.below(2) == 0;
        if early {
            total(s, r).await?;
        }
        let a = r.below(ACCOUNTS);
        let mut ids = [a, (a + 1 + r.below(ACCOUNTS - 1)) % ACCOUNTS];
        if r.below(4) > 0 {
            ids.sort(); // no deadlocks
        }
        let (a, b, amount) = (ids[0], ids[1], r.below(50) as i64);
        if r.below(2) == 0 {
            let q = format!("SELECT v FROM t WHERE id={a} FOR UPDATE");
            let Answer::Rows(rows) = s.run(&q).await? else {
                panic!()
            };
            let left = rows[0][0].n as i64 - amount;
            s.run(&format!("UPDATE t SET v={left} WHERE id={a}"))
                .await?;
        } else {
            s.run(&format!("UPDATE t SET v=v-{amount} WHERE id={a}"))
                .await?;
        }
        s.run(&format!("UPDATE t SET v=v+{amount} WHERE id={b}"))
            .await?;
        // With an earlier snapshot, only the rows changed here are current.
        if !early {
            total(s, r).await?;
        }
        s.run("INSERT INTO log (v) VALUES (1)").await?;
        s.commit().await
    }
    let again = Arc::new(AtomicUsize::new(0));
    let mut tasks = vec![];
    for i in 0..12 {
        let mut s = Session::new(&servers[i % servers.len()]).with_mode(mode);
        let again = again.clone();
        tasks.push(tokio::spawn(async move {
            let mut r = Random::new(i as u64);
            for _ in 0..40 {
                while let Err(e) = transfer(&mut s, &mut r).await {
                    assert_eq!(error_text(&e), "1213");
                    s.rollback();
                    again.fetch_add(1, Relaxed);
                }
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    total(&mut s, &mut Random::new(0)).await.unwrap();
    assert_eq!(s.rows("SELECT id FROM log").await.len(), 480);
    for name in ["t", "log"] {
        check(&servers[0], name).await;
    }
    again.load(Relaxed)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn money_stays_the_same() {
    let one = || vec![database("transfers")];
    let local = transfers(&one(), LockMode::Local).await;
    let optimistic = transfers(&one(), LockMode::Optimistic).await;
    let shared = transfers(&servers("transfers", 2), LockMode::Pessimistic).await;
    let separate = {
        let d = database("transfers");
        transfers(&[d.beside(None), d], LockMode::Local).await
    };
    println!("again: {local} local, {shared} shared, {separate} separate, {optimistic} optimistic");
    assert!(local < 480 && shared < 480);
}

/// Tasks protect rows by a lock of another row, which nobody changes. Some have it alone and count
/// with a plain read, others share it.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_row_as_a_mutex() {
    for at in [one_server(), two_servers()] {
        let (servers, together) = at;
        let mode = match together {
            Some(_) => LockMode::Pessimistic,
            None => LockMode::Local,
        };
        let mut first = Session::new(&servers[0]);
        for sql in FILL {
            first.ok(sql).await;
        }
        let committed = Arc::new(AtomicUsize::new(0));
        let mut tasks = vec![];
        for i in 0..6 {
            let mut s = Session::new(&servers[i / 2 % servers.len()]).with_mode(mode);
            let committed = committed.clone();
            tasks.push(tokio::spawn(async move {
                for _ in 0..40 {
                    s.begin().await.unwrap();
                    if i % 2 == 0 {
                        s.rows("SELECT v FROM t WHERE id=1 FOR SHARE").await;
                        s.ok("UPDATE t SET v=v+1 WHERE id=2").await;
                        s.commit().await.unwrap();
                        committed.fetch_add(1, Relaxed);
                        continue;
                    }
                    s.rows("SELECT v FROM t WHERE id=1 FOR UPDATE").await;
                    let least = 20 + committed.load(Relaxed) as i128;
                    let found = s.rows("SELECT v FROM t WHERE id IN (2,3)").await;
                    assert!(found[0][0].n as i128 >= least, "{found:?} {least}");
                    let next = found[1][0].n + 1;
                    s.ok(&format!("UPDATE t SET v={next} WHERE id=3")).await;
                    s.commit().await.unwrap();
                }
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        let found = first.rows("SELECT v FROM t").await;
        assert_eq!(show_rows(&found), "10; 140; 150; 40");
    }
}

/// What holds for a mutex if servers do not know of each other's locks, or nobody uses any.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_row_as_a_mutex_without_waiting() {
    for mode in [LockMode::Local, LockMode::Optimistic] {
        // How the other one locks, whether it commits first, whether this one changes anything,
        // and the answers to both commits.
        for (how, first, changes, other, own) in [
            ("UPDATE", true, true, "", "1213"),
            ("UPDATE", false, true, "1213", ""),
            ("SHARE", true, true, "", ""),
            ("SHARE", false, true, "1213", ""),
            ("UPDATE", true, false, "", ""),
        ] {
            let db = database("mutex");
            let mut a = Session::new(&db.beside(None)).with_mode(mode);
            let mut b = Session::new(&db).with_mode(mode);
            for sql in FILL {
                b.ok(sql).await;
            }
            a.begin().await.unwrap();
            b.begin().await.unwrap();
            b.rows(&format!("SELECT v FROM t WHERE id=1 FOR {how}"))
                .await;
            b.ok("UPDATE t SET v=21 WHERE id=2").await;
            a.rows("SELECT v FROM t WHERE id=1 FOR UPDATE").await;
            if changes {
                a.ok("UPDATE t SET v=31 WHERE id=3").await;
            }
            let text = |r: Result<(), Failure>| r.map_or_else(|e| error_text(&e), |_| "".into());
            let (x, y) = if first {
                let x = text(b.commit().await);
                let seen = a.rows("SELECT v FROM t WHERE id=2").await;
                assert_eq!(show_rows(&seen), "20");
                (x, text(a.commit().await))
            } else {
                let y = text(a.commit().await);
                (text(b.commit().await), y)
            };
            assert_eq!((&x[..], &y[..]), (other, own), "{mode:?} {how} {first}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn each_job_is_done_once() {
    let db = database("jobs");
    let mut s = Session::new(&db);
    s.ok("CREATE TABLE jobs (id INT PRIMARY KEY, state INT NOT NULL, KEY (state))")
        .await;
    s.ok("CREATE TABLE finished (id INT PRIMARY KEY, worker INT)")
        .await;
    const JOBS: usize = 120;
    for i in 0..JOBS {
        s.ok(&format!("INSERT INTO jobs VALUES ({i}, 0)")).await;
    }
    let mut tasks = vec![];
    for w in 0..6 {
        let mut s = Session::new(&db);
        tasks.push(tokio::spawn(async move {
            loop {
                s.begin().await.unwrap();
                let q =
                    "SELECT id FROM jobs WHERE state=0 ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED";
                let found = s.rows(q).await;
                let Some(id) = found.first().map(|r| r[0].n) else {
                    return;
                };
                s.ok(&format!("UPDATE jobs SET state=1 WHERE id={id}"))
                    .await;
                s.ok(&format!("INSERT INTO finished VALUES ({id}, {w})"))
                    .await;
                s.commit().await.unwrap();
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(s.rows("SELECT id FROM finished").await.len(), JOBS);
    assert_eq!(s.rows("SELECT id FROM jobs WHERE state=0").await.len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn waits_end() {
    let db = database("waits");
    let mut a = Session::new(&db);
    for sql in FILL {
        a.ok(sql).await;
    }
    a.begin().await.unwrap();
    a.ok("UPDATE t SET v=1 WHERE id=1").await;
    // By the time limit.
    let mut b = Session::new(&db);
    b.settings.lock_wait = Duration::from_millis(100);
    b.begin().await.unwrap();
    b.ok("UPDATE t SET v=2 WHERE id=2").await;
    let since = Instant::now();
    let e = b.run("UPDATE t SET v=2 WHERE id=1").await.unwrap_err();
    assert!(matches!(e, Failure::LockTimeout), "{e:?}");
    assert!(since.elapsed() >= Duration::from_millis(100));
    assert!(since.elapsed() < Duration::from_secs(5));
    // Only the statement has failed.
    b.ok("UPDATE t SET v=v+1 WHERE id=2").await;
    b.commit().await.unwrap();
    // By somebody who stops it, before or while it waits.
    let mut c = Session::new(&db);
    c.settings.session = 77;
    let stop = c.settings.stop.clone();
    for early in [true, false] {
        stop.reset();
        if early {
            stop.stop();
        }
        let (stop, db) = (stop.clone(), db.clone());
        let other = tokio::spawn(async move {
            while !early && db.locks().waits().is_empty() {
                sleep(Duration::from_millis(1)).await;
            }
            let waits = db.locks().waits();
            stop.stop();
            waits
        });
        let e = c.run("UPDATE t SET v=3 WHERE id=1").await.unwrap_err();
        assert!(matches!(e, Failure::Interrupted), "{e:?}");
        let waits = other.await.unwrap();
        assert!(early || waits[0].waiting == 77);
    }
    // By dropping the statement.
    c.settings.stop.reset();
    let dropped = timeout(
        Duration::from_millis(50),
        c.run("UPDATE t SET v=3 WHERE id=1"),
    );
    assert!(dropped.await.is_err());
    assert!(db.locks().waits().is_empty());
    a.commit().await.unwrap();
    let mut d = Session::new(&db);
    assert_eq!(
        show_rows(&d.rows("SELECT v FROM t ORDER BY id").await),
        "1; 3; 30; 40"
    );
    drop((a, b, c));
    assert!(db.locks().is_empty());
}

/// The first one that waits gets a lock first, and nobody is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn locks_are_given_in_order() {
    let locks = Arc::new(Locks::new(128));
    let name = lock_name(b"a");
    let mut first = Holder::new(1000);
    assert!(locks.take(&mut first, name, Hold::Alone));
    let order = Arc::new(Mutex::new(vec![]));
    let mut tasks = vec![];
    for i in 1..21 {
        let (own, order) = (locks.clone(), order.clone());
        tasks.push(tokio::spawn(async move {
            let mut h = Holder::new(i);
            let until = Instant::now() + Duration::from_secs(10);
            own.wait(&mut h, b"a", name, Hold::Alone, until, &Stop::default())
                .await
                .unwrap();
            order.lock().unwrap().push(i);
            own.release(&mut h, i as i64);
        }));
        while locks.waits().len() < i as usize {
            sleep(Duration::from_millis(1)).await;
        }
    }
    locks.release(&mut first, 5);
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), (1..21).collect::<Vec<_>>());
    assert_eq!(locks.latest(name, Hold::Alone), 20);
    assert!(locks.is_empty());
    // More than there may be are not kept, and nobody fails because of that.
    let mut h = Holder::new(1);
    for i in 0..200u64 {
        assert!(locks.take(&mut h, lock_name(&i.to_be_bytes()), Hold::Alone));
    }
    assert!(locks.len() <= 128);
    locks.release(&mut h, 0);
    assert!(locks.is_empty());
}

/// Many tasks want a few locks in both ways and give up at any point. Nobody who has one alone is
/// beside others, and nobody is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn locks_that_are_shared() {
    const NAMES: usize = 5;
    /// Who has a lock: 1 for each who shares it, `ALONE` for one who does not.
    const ALONE: usize = 1 << 32;
    let locks = Arc::new(Locks::new(1 << 20));
    let had: Arc<[AtomicUsize; NAMES]> = Arc::default();
    let seen: Arc<[AtomicUsize; 4]> = Arc::default();
    let mut tasks = vec![];
    for id in 1..=16 {
        let (locks, had, seen) = (locks.clone(), had.clone(), seen.clone());
        tasks.push(tokio::spawn(async move {
            let mut r = Random::new(id);
            for _ in 0..1500 {
                let mut h = Holder::new(id);
                let mut own = [0; NAMES];
                for _ in 0..1 + r.below(3) {
                    let i = r.below(NAMES);
                    let (name, how) = match r.below(3) {
                        0 => (i as u64, Hold::Alone),
                        _ => (i as u64, Hold::Shared),
                    };
                    if !locks.take(&mut h, name, how) {
                        let short = r.below(8) == 0;
                        let long = Duration::from_micros(if short { 50 } else { 20_000_000 });
                        let (until, stop) = (Instant::now() + long, Stop::default());
                        match locks.wait(&mut h, b"", name, how, until, &stop).await {
                            Err(Failure::LockTimeout) if short => {
                                seen[1].fetch_add(1, Relaxed);
                                break;
                            }
                            Err(Failure::Deadlock) => {
                                seen[2].fetch_add(1, Relaxed);
                                break;
                            }
                            r => _ = r.unwrap(),
                        }
                        seen[0].fetch_add(1, Relaxed);
                    }
                    let now = match how {
                        Hold::Alone => ALONE,
                        Hold::Shared => own[i].max(1),
                    };
                    let before = had[i].fetch_add(now - own[i], Relaxed);
                    assert_eq!(before / ALONE, own[i] / ALONE);
                    assert!(now < ALONE || before == own[i], "{before} {}", own[i]);
                    seen[3].fetch_max(before, Relaxed);
                    own[i] = now;
                    if r.below(2) == 0 {
                        tokio::task::yield_now().await;
                    }
                }
                for i in 0..NAMES {
                    had[i].fetch_sub(own[i], Relaxed);
                }
                locks.release(&mut h, 1);
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert!(locks.is_empty() && locks.waits().is_empty());
    let seen: Vec<usize> = seen.iter().map(|n| n.load(Relaxed)).collect();
    println!("waited, too long, circles, most beside: {seen:?}");
    assert!(seen.iter().all(|&n| n > 0));
}

/// Readers who came after a writer go on once it does not want the lock any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_writer_gives_up_waiting() {
    let locks = Arc::new(Locks::new(1000));
    let mut first = Holder::new(1);
    assert!(locks.take(&mut first, 7, Hold::Shared));
    let wait = |id, how, millis| {
        let locks = locks.clone();
        tokio::spawn(async move {
            let mut h = Holder::new(id);
            let until = Instant::now() + Duration::from_millis(millis);
            let stop = Stop::default();
            let r = locks.wait(&mut h, b"", 7, how, until, &stop).await;
            let r = r.map(|_| ());
            (h, r)
        })
    };
    let writer = wait(2, Hold::Alone, 300);
    while locks.waits().is_empty() {
        sleep(Duration::from_millis(1)).await;
    }
    let readers = [3, 4].map(|id| wait(id, Hold::Shared, 20_000));
    let (_, r) = writer.await.unwrap();
    assert!(matches!(r, Err(Failure::LockTimeout)));
    let mut all = vec![];
    for t in readers {
        let (h, r) = t.await.unwrap();
        r.unwrap();
        all.push(h);
    }
    assert_eq!(locks.len(), 3);
    for mut h in all {
        locks.release(&mut h, 0);
    }
    // The only one left can have it alone.
    assert!(locks.take(&mut first, 7, Hold::Alone));
    locks.release(&mut first, 9);
    assert_eq!(locks.latest(7, Hold::Alone), 9);
    assert!(locks.take(&mut first, 7, Hold::Shared));
    locks.release(&mut first, 11);
    assert_eq!(locks.latest(7, Hold::Alone), 9);
    assert_eq!(locks.latest(7, Hold::Shared), 11);
    assert!(locks.is_empty());
}

/// Counts with a read and a write for each step at SERIALIZABLE, while others only read.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn serializable_counter() {
    for shared in [false, true] {
        let all = match shared {
            true => servers("serial", 2),
            false => vec![database("serial")],
        };
        let mut s = Session::new(&all[0]);
        s.ok("CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL)")
            .await;
        s.ok("INSERT INTO t VALUES (1,0),(2,0)").await;
        let mut tasks = vec![];
        for i in 0..6 {
            let mode = [LockMode::Local, LockMode::Pessimistic][shared as usize];
            let mut s = Session::new(&all[i % all.len()]).with_mode(mode);
            s.level = Level::Serializable;
            tasks.push(tokio::spawn(async move {
                let mut again = 0;
                for _ in 0..20 {
                    loop {
                        let done: Result<(), Failure> = async {
                            s.begin().await?;
                            let q = "SELECT v FROM t WHERE id IN (1,2)";
                            let Answer::Rows(r) = s.run(q).await? else {
                                panic!()
                            };
                            assert_eq!(r[0], r[1]);
                            if i < 4 {
                                let v = r[0][0].n + 1;
                                s.run(&format!("UPDATE t SET v={v} WHERE id=1")).await?;
                                s.run(&format!("UPDATE t SET v={v} WHERE id=2")).await?;
                            }
                            s.commit().await
                        }
                        .await;
                        match done {
                            Ok(()) => break,
                            Err(e) => assert_eq!(error_text(&e), "1213"),
                        }
                        s.rollback();
                        again += 1;
                    }
                }
                again
            }));
        }
        let mut again = 0;
        for t in tasks {
            again += t.await.unwrap();
        }
        println!("again: {again}");
        assert_eq!(show_rows(&s.rows("SELECT v FROM t").await), "80; 80");
        assert!(all[0].locks().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn levels_of_single_statements() {
    // A statement alone never fails because of others, in any mode.
    for mode in [LockMode::Local, LockMode::Optimistic] {
        let db = database("counter");
        let mut s = Session::new(&db);
        s.ok("CREATE TABLE t (id INT PRIMARY KEY, v INT)").await;
        s.ok("INSERT INTO t VALUES (1, 0)").await;
        let mut tasks = vec![];
        // Commits take longer with the history in use from the start, and 30 tries are soon over.
        let many = match mode {
            LockMode::Optimistic if common::sql::early() => 3,
            _ => 8,
        };
        for i in 0..many {
            let mut s = Session::new(&db).with_mode(mode);
            s.level = [Level::RepeatableRead, Level::ReadCommitted][i % 2];
            tasks.push(tokio::spawn(async move {
                for _ in 0..25 {
                    s.ok("UPDATE t SET v=v+1 WHERE id=1").await;
                }
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(
            show_rows(&s.rows("SELECT v FROM t").await),
            (25 * many).to_string()
        );
    }
}
