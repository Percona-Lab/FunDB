//! Transactions that last for longer than FoundationDB keeps old versions.

#[path = "common/sql.rs"]
mod sql;

use fundb_fdb as fdb;
use fundb_store::catalog::{self, IndexState, Schema};
use fundb_store::{Database, Failure, Level, LockMode};
use sql::{Random, Session, check, definition, error_text, servers, show_rows};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;
use tokio::time::sleep;

/// When FoundationDB has forgotten a version.
const TOO_LATE: Duration = Duration::from_secs(6);

/// Two servers of an instance in which transactions can be long.
async fn long_servers(name: &str) -> Vec<Database> {
    // Parts of two seconds instead of a minute, so that tests see several of them.
    fdb::PAST_BITS.store(21, Relaxed);
    fundb_store::long::KEPT_PAST.store(5_000_000, Relaxed);
    let all = servers(name, 2);
    all[0].create_schema("s", &Schema::default()).await.unwrap();
    all[0].change_long(|l| l.on = true).await.unwrap();
    sleep(TOO_LATE).await;
    all
}

fn session(db: &Database) -> Session {
    let mut s = Session::new(db);
    s.settings.long = true;
    s
}

async fn table(db: &Database, name: &str, sql: &str) {
    db.create_table(("s", name), &definition(sql), 1, false)
        .await
        .unwrap();
}

const ROWS: usize = 2000;

/// Moves amounts about in `a` until `stop` is set. The sum stays the same.
async fn mover(mut s: Session, n: u64, stop: Arc<AtomicBool>, done: Arc<AtomicUsize>) {
    let mut r = Random::new(n);
    let mut i = 0;
    while !stop.load(Relaxed) {
        i += 1;
        let (a, b) = (r.below(ROWS) * 10, r.below(ROWS) * 10);
        let all = match r.below(4) {
            0 => vec![
                format!(
                    "UPDATE a SET amount=amount-7, k={} WHERE id={a}",
                    r.below(50)
                ),
                format!("UPDATE a SET amount=amount+7 WHERE id={a}"),
            ],
            1 if a != b => vec![
                format!("SELECT * FROM a WHERE id={a} FOR UPDATE"),
                format!("UPDATE a SET amount=amount-3 WHERE id={a}"),
                format!("UPDATE a SET amount=amount+3 WHERE id={b}"),
            ],
            2 => vec![format!(
                "REPLACE INTO a VALUES ({}, {}, 0, 'x{n}-{i}', '{}')",
                b + 1,
                r.below(50),
                "y".repeat(r.below(20_000))
            )],
            _ => vec![format!(
                "UPDATE a SET note=CONCAT('m', id, '-{n}-{i}') WHERE id BETWEEN {a} AND {}",
                a + 50
            )],
        };
        s.ok("START TRANSACTION").await;
        let mut good = true;
        for q in &all {
            good = good && s.run(q).await.is_ok();
        }
        if !good {
            s.rollback();
        } else if s.commit().await.is_ok() {
            done.fetch_add(1, Relaxed);
        }
    }
}

const READS: [&str; 10] = [
    "SELECT * FROM a ORDER BY id",
    "SELECT * FROM a ORDER BY id DESC",
    "SELECT * FROM a ORDER BY id DESC LIMIT 17",
    "SELECT * FROM a ORDER BY id LIMIT 13",
    "SELECT id, k FROM a WHERE k>=0 ORDER BY k",
    "SELECT id, k FROM a WHERE k<=30 ORDER BY k DESC LIMIT 100",
    "SELECT * FROM a WHERE k=7 ORDER BY id",
    "SELECT * FROM a WHERE id IN (0, 10, 500, 777, 1001, 19990)",
    "SELECT * FROM a WHERE note='n12'",
    "SELECT id FROM a WHERE k IN (3, 4, 5) ORDER BY id",
];

/// What somebody else does while a transaction waits, and how it ends.
struct Case {
    level: Level,
    before: &'static str,
    other: &'static [&'static str],
    after: &'static str,
    /// The rows at the end, or those of the other one if the transaction fails.
    fails: bool,
    rows: &'static str,
}

const fn case(
    level: Level,
    before: &'static str,
    other: &'static [&'static str],
    after: &'static str,
    fails: bool,
    rows: &'static str,
) -> Case {
    Case {
        level,
        before,
        other,
        after,
        fails,
        rows,
    }
}

const CASES: [Case; 8] = [
    // Somebody changes another row.
    case(
        Level::RepeatableRead,
        "UPDATE t SET v=v+100 WHERE id=1",
        &["UPDATE t SET v=5 WHERE id=20"],
        "UPDATE t SET v=v+100 WHERE id=2",
        false,
        "1 101; 2 102; 3 3; 10 10; 20 5",
    ),
    // The row that the transaction has changed.
    case(
        Level::RepeatableRead,
        "UPDATE t SET v=v+100 WHERE id=1",
        &["UPDATE t SET v=50 WHERE id=1"],
        "UPDATE t SET v=v+100 WHERE id=2",
        true,
        "1 50; 2 2; 3 3; 10 10; 20 20",
    ),
    // One that it has locked.
    case(
        Level::RepeatableRead,
        "SELECT * FROM t WHERE id=1 FOR UPDATE",
        &["UPDATE t SET v=50 WHERE id=1"],
        "UPDATE t SET v=v+100 WHERE id=2",
        true,
        "1 50; 2 2; 3 3; 10 10; 20 20",
    ),
    // A row in a range that it relies on, and one beside it.
    case(
        Level::Serializable,
        "SELECT * FROM t WHERE v BETWEEN 1 AND 15",
        &["INSERT INTO t VALUES (12, 12)"],
        "UPDATE t SET v=v+100 WHERE id=2",
        true,
        "1 1; 2 2; 3 3; 10 10; 12 12; 20 20",
    ),
    case(
        Level::Serializable,
        "SELECT * FROM t WHERE v BETWEEN 1 AND 15",
        &["INSERT INTO t VALUES (16, 16)"],
        "UPDATE t SET v=v+100 WHERE id=2",
        false,
        "1 1; 2 102; 3 3; 10 10; 16 16; 20 20",
    ),
    // One that both have only locked stands for another.
    case(
        Level::RepeatableRead,
        "SELECT * FROM t WHERE id=1 FOR UPDATE",
        &[
            "START TRANSACTION",
            "SELECT * FROM t WHERE id=1 FOR UPDATE",
            "UPDATE t SET v=77 WHERE id=3",
            "COMMIT",
        ],
        "UPDATE t SET v=v+100 WHERE id=2",
        true,
        "1 1; 2 2; 3 77; 10 10; 20 20",
    ),
    // Writes see what is there now.
    case(
        Level::RepeatableRead,
        "SELECT * FROM t WHERE id=1",
        &["UPDATE t SET v=50 WHERE id=1"],
        "UPDATE t SET v=v+100 WHERE id=1",
        false,
        "1 150; 2 2; 3 3; 10 10; 20 20",
    ),
    case(
        Level::ReadCommitted,
        "SELECT * FROM t WHERE id=1",
        &["UPDATE t SET v=50 WHERE id=1"],
        "UPDATE t SET v=v+100 WHERE id=1",
        false,
        "1 150; 2 2; 3 3; 10 10; 20 20",
    ),
];

async fn conflicts(all: &[Database], i: usize) {
    let c = &CASES[i];
    let name = format!("t{i}");
    let of = |q: &str| {
        q.replace("FROM t ", &format!("FROM {name} "))
            .replace("UPDATE t ", &format!("UPDATE {name} "))
            .replace("INTO t ", &format!("INTO {name} "))
    };
    table(
        &all[0],
        &name,
        "(id INT PRIMARY KEY, v INT NOT NULL, KEY (v))",
    )
    .await;
    // Without locks between servers, as after the loss of one: others are not held up.
    let alone = all[0].beside(None);
    let (mut s, mut o) = (
        session(&all[0]).with_mode(LockMode::Optimistic),
        session(&alone).with_mode(LockMode::Optimistic),
    );
    s.ok(&of(
        "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3), (10, 10), (20, 20)",
    ))
    .await;
    s.level = c.level;
    s.ok("START TRANSACTION").await;
    s.ok(&of(c.before)).await;
    sleep(TOO_LATE).await;
    for q in c.other {
        o.ok(&of(q)).await;
    }
    let mut done = s.run(&of(c.after)).await.map(|_| ());
    if done.is_ok() {
        done = s.commit().await;
    }
    match (done, c.fails) {
        (Ok(()), false) => {}
        (Err(e), true) => assert_eq!(error_text(&e), "1213", "case {i}"),
        (done, _) => panic!("case {i}: {done:?}"),
    }
    let rows = o.rows(&of("SELECT * FROM t ORDER BY id")).await;
    assert_eq!(show_rows(&rows), c.rows, "case {i}");
    check(&all[0], &name).await;
}

/// Snapshots stay as they are while others write for a long time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_transactions() {
    let all = long_servers("long").await;
    table(
        &all[0],
        "a",
        "(id INT PRIMARY KEY, k INT NOT NULL, amount INT NOT NULL, note VARCHAR(100), body TEXT, KEY (k), UNIQUE KEY (note))",
    )
    .await;
    let mut s = session(&all[0]);
    for from in (0..ROWS).step_by(500) {
        let rows: Vec<String> = (from..from + 500)
            .map(|i| format!("({}, {}, 100, 'n{i}', 'word{i}')", i * 10, i % 50))
            .collect();
        s.ok(&format!("INSERT INTO a VALUES {}", rows.join(",")))
            .await;
    }
    let (stop, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut tasks = vec![];
    for i in 0..4 {
        let s = session(&all[i % 2]);
        tasks.push(tokio::spawn(mover(s, i as u64, stop.clone(), done.clone())));
    }
    let mut cases = vec![];
    for i in 0..CASES.len() {
        let all = all.clone();
        cases.push(tokio::spawn(async move { conflicts(&all, i).await }));
    }
    sleep(Duration::from_millis(500)).await;
    let mut readers = vec![];
    for db in &all {
        let mut s = session(db);
        readers.push(tokio::spawn(async move {
            s.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
            let mut want = vec![];
            for q in READS {
                want.push(s.rows(q).await);
            }
            let amount = |r: &sql::Row| r[2].n as i64;
            let sum: i64 = want[0].iter().map(amount).sum();
            assert_eq!(sum, 100 * ROWS as i64);
            sleep(TOO_LATE).await;
            for round in 0..3 {
                for (q, want) in READS.iter().zip(&want) {
                    let got = s.rows(q).await;
                    assert!(got == *want, "round {round}, {q}: {} rows", got.len());
                }
                sleep(Duration::from_secs(1)).await;
            }
            // With changes of its own, which others see at the end.
            s.ok("SAVEPOINT before").await;
            s.ok("INSERT INTO a VALUES (-5, 7, 0, 'own', 'word')").await;
            s.ok("UPDATE a SET k=8 WHERE id=-5").await;
            let got = s.rows(READS[0]).await;
            assert_eq!(show_rows(&got[..1]), "-5 8 0 own word");
            assert!(got[1..] == want[0]);
            let got = s.rows("SELECT id, k FROM a WHERE k=8 AND id<0").await;
            assert_eq!(show_rows(&got), "-5 8");
            s.ok("ROLLBACK TO before").await;
            assert!(s.rows(READS[0]).await == want[0]);
            s.ok("COMMIT").await;
        }));
    }
    for r in readers.into_iter().chain(cases) {
        r.await.unwrap();
    }
    stop.store(true, Relaxed);
    for t in tasks {
        t.await.unwrap();
    }
    println!("{} transactions beside them", done.load(Relaxed));
    assert!(done.load(Relaxed) > 500);
    check(&all[1], "a").await;
    for db in &all {
        assert_eq!(db.noted(), 0);
        assert!(db.locks().is_empty());
    }
}

/// Tables change while transactions read them as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn definitions_of_the_past() {
    let all = long_servers("past").await;
    let names = ["dropped", "indexed", "unindexed", "truncated", "same"];
    for n in names {
        table(&all[0], n, "(id INT PRIMARY KEY, v INT, KEY (v))").await;
    }
    let (mut used, mut fresh, mut o) = (session(&all[0]), session(&all[0]), session(&all[1]));
    for n in names {
        o.ok(&format!("INSERT INTO {n} VALUES (1, 10), (2, 20)"))
            .await;
    }
    for s in [&mut used, &mut fresh] {
        s.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
    }
    for n in names {
        used.ok(&format!("SELECT * FROM {n}")).await;
    }
    let t = |n| ("s", n);
    let other = &all[1];
    other.drop_tables(&[t("dropped")], false).await.unwrap();
    other.truncate_table(t("truncated")).await.unwrap();
    other.drop_index(t("unindexed"), "v").await.unwrap();
    let w = |_: &catalog::Table| {
        Ok(catalog::Index {
            name: "w".into(),
            columns: vec![1],
            prefixes: vec![0],
            state: IndexState::Public,
            ..Default::default()
        })
    };
    other.create_index(t("indexed"), w).await.unwrap();
    o.ok("UPDATE same SET v=v+1").await;
    table(other, "added", "(id INT PRIMARY KEY)").await;
    sleep(TOO_LATE).await;
    for s in [&mut used, &mut fresh] {
        let rows = s.rows("SELECT id, v FROM same WHERE v>0 ORDER BY v").await;
        assert_eq!(show_rows(&rows), "1 10; 2 20");
        for n in names {
            // Either as it was or not at all.
            for q in ["SELECT * FROM N", "SELECT id, v FROM N WHERE v>0"] {
                match s.run(&q.replace('N', n)).await {
                    Ok(sql::Answer::Rows(r)) => assert_eq!(show_rows(&r), "1 10; 2 20", "{n}"),
                    Ok(a) => panic!("{a:?}"),
                    Err(e) => assert_eq!(error_text(&e), "1412", "{n}"),
                }
            }
        }
        let added = s.run("SELECT * FROM added").await;
        assert!(matches!(added, Err(Failure::NoTable)), "{added:?}");
        s.ok("COMMIT").await;
    }
    assert_eq!(
        show_rows(&used.rows("SELECT * FROM same").await),
        "1 11; 2 21"
    );
}

/// A statement that is alone begins again with the new definition. `indexes_while_others_write`
/// found this with FUNDB_TEST_LONG.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indexes_change_during_a_statement() {
    let all = long_servers("during").await;
    table(&all[0], "t", "(id INT PRIMARY KEY, v INT, KEY (v))").await;
    let mut s = session(&all[0]);
    s.ok("INSERT INTO t VALUES (1, 10), (2, 20)").await;
    s.slow = TOO_LATE;
    let other = async {
        sleep(TOO_LATE / 2).await;
        all[1].drop_index(("s", "t"), "v").await.unwrap();
    };
    let (done, ()) = tokio::join!(s.run("UPDATE t SET v=v+1 WHERE v>0"), other);
    done.unwrap();
    assert!(s.again > 0);
    let rows = s.rows("SELECT * FROM t ORDER BY id").await;
    assert_eq!(show_rows(&rows), "1 11; 2 21");
}

/// The option is turned off and on, and what is too old is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_ends() {
    let all = long_servers("ends").await;
    let (db, other) = (&all[0], &all[1]);
    table(db, "a", "(id INT PRIMARY KEY, v VARCHAR(1000))").await;
    let (mut s, mut o) = (session(db), session(other));
    o.ok("INSERT INTO a VALUES (1, 'old'), (2, 'old')").await;
    assert!(db.past_entries().await.unwrap() > 0);
    s.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
    o.ok("UPDATE a SET v='new'").await;
    // The server keeps what the transaction needs, the caretakers remove the rest.
    sleep(3 * TOO_LATE).await;
    other.trim_past().await.unwrap();
    assert_eq!(show_rows(&s.rows("SELECT * FROM a").await), "1 old; 2 old");
    let l = db.long_state().await.unwrap();
    assert!(
        l.setting.on && l.oldest >= 2 * TOO_LATE && l.reach >= l.oldest,
        "{l:?}"
    );
    s.ok("COMMIT").await;
    sleep(3 * TOO_LATE).await;
    db.trim_past().await.unwrap();
    assert_eq!(db.past_entries().await.unwrap(), 0);

    // Too much of it.
    db.change_long(|l| l.max_history = 1 << 20).await.unwrap();
    s.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
    let rows: Vec<String> = (10..900).map(|i| format!("({i}, 'x')")).collect();
    o.ok(&format!("INSERT INTO a VALUES {}", rows.join(",")))
        .await;
    for c in "abcdefghij".chars() {
        o.ok(&format!(
            "UPDATE a SET v='{}'",
            String::from(c).repeat(1000)
        ))
        .await;
    }
    // What it read while it was young could still come from the client's memory.
    sleep(TOO_LATE).await;
    let mut rounds = 0;
    let e = loop {
        other.trim_past().await.unwrap();
        if let Err(e) = s.run("SELECT * FROM a").await {
            break e;
        }
        rounds += 1;
        println!(
            "{:?} {}",
            db.long_state().await.unwrap(),
            db.past_entries().await.unwrap()
        );
        assert!(rounds < 30, "the limit of the history does not count");
        sleep(Duration::from_secs(1)).await;
    };
    assert!(matches!(e, Failure::HistoryLost), "{e:?}");

    s.ok("START TRANSACTION WITH CONSISTENT SNAPSHOT").await;
    db.change_long(|l| l.on = false).await.unwrap();
    assert_eq!(db.long_state().await.unwrap().setting.max_history, 1 << 20);
    sleep(TOO_LATE).await;
    let e = s.run("SELECT * FROM a").await.unwrap_err();
    assert_eq!(e.code(), Some(fdb::Error::TOO_OLD), "{e:?}");
    db.trim_past().await.unwrap();
    assert_eq!(db.past_entries().await.unwrap(), 0);
}
