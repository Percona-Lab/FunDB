//! Transactions that want the same rows: who waits for whom, and what they see then.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::locks::{Holder, LockMode, Locks, Stop, lock_name};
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

/// Plays a scenario, whose lines are: session, statement, answer. It returns what was different.
async fn play(servers: &[Database], name: &str, lines: &[&str], mode: LockMode) -> Vec<String> {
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
            a.todo.send(want.into()).unwrap();
            if let Ok(r) = timeout(Duration::from_millis(150), a.done.recv()).await {
                wrong.push(format!("{name}: {want} did not wait: {r:?}"));
                return wrong;
            }
            continue;
        }
        if what != "done" {
            a.todo.send(what.into()).unwrap();
        }
        let got = timeout(Duration::from_secs(20), a.done.recv()).await;
        let got = got.map_or("hangs".into(), |r| r.unwrap_or("died".into()));
        if got != want {
            wrong.push(format!("{name}: {line}\n    got {got}"));
        }
        if got == "hangs" || got == "died" {
            break;
        }
    }
    drop(actors);
    wrong
}

/// The file has what the Go version answers.
async fn scenarios(servers: impl Fn() -> Vec<Database>, mode: LockMode) {
    let all = include_str!("../testdata/scenarios.txt");
    let mut tasks = vec![];
    // A transaction that is old already looks at its snapshot before it writes, and fails earlier.
    let other = |s: &str| common::sql::early() && s.starts_with("snapshot: new row in the range");
    for s in all.split("# ").filter(|s| !s.is_empty() && !other(s)) {
        let servers = servers();
        tasks.push(tokio::spawn(async move {
            let mut lines = s.lines();
            let name = lines.next().unwrap();
            play(&servers, name, &lines.collect::<Vec<_>>(), mode).await
        }));
    }
    let mut wrong = vec![];
    let n = tasks.len();
    for t in tasks {
        wrong.extend(t.await.unwrap());
    }
    assert!(n > 49);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn scenarios_on_one_server() {
    scenarios(|| vec![database("scenario")], LockMode::Local).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn scenarios_on_two_servers() {
    scenarios(|| servers("scenario", 2), LockMode::Pessimistic).await;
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
    for (servers, mode) in [
        (vec![database("deadlock")], LockMode::Local),
        (servers("deadlock", 2), LockMode::Pessimistic),
    ] {
        let wrong = play(&servers, "deadlock", &lines, mode).await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        check(&servers[0], "t").await;
        assert!(servers[0].locks().is_empty());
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
    assert!(locks.take(&mut first, name));
    let order = Arc::new(Mutex::new(vec![]));
    let mut tasks = vec![];
    for i in 0..20 {
        let (own, order) = (locks.clone(), order.clone());
        tasks.push(tokio::spawn(async move {
            let mut h = Holder::new(i);
            let until = Instant::now() + Duration::from_secs(10);
            own.wait(&mut h, b"a", name, until, &Stop::default())
                .await
                .unwrap();
            order.lock().unwrap().push(i);
            own.release(&mut h, i as i64);
        }));
        while locks.waits().len() <= i as usize {
            sleep(Duration::from_millis(1)).await;
        }
    }
    locks.release(&mut first, 5);
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), (0..20).collect::<Vec<_>>());
    assert_eq!(locks.changed(name), 19);
    assert!(locks.is_empty());
    // More than there may be are not kept, and nobody fails because of that.
    let mut h = Holder::new(1);
    for i in 0..200u64 {
        assert!(locks.take(&mut h, lock_name(&i.to_be_bytes())));
    }
    assert!(locks.len() <= 128);
    locks.release(&mut h, 0);
    assert!(locks.is_empty());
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
