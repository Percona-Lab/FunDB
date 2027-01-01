//! Counts, numbers, large values and sizes.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::catalog::{self, Sequence};
use fundb_store::keys::KeyRange;
use fundb_store::table::Table;
use fundb_store::{
    Access, Arena, Counter, Database, Failure, Level, LockMode, ReadOptions, Settings, Txn, Value,
};
use sql::{Session, check, create, database, definition, error_text, rows_of, servers, show_rows};
use std::sync::Arc;

async fn find(t: &mut Txn, name: &str) -> Arc<Table> {
    let c = t.catalog().await.unwrap();
    c.table("s", name).unwrap().clone()
}

async fn count(t: &mut Txn, name: &str) -> Option<i64> {
    let table = find(t, name).await;
    t.count(&table, None).await.unwrap()
}

/// The number of rows belongs to the snapshot of a transaction, with its own changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn counts() {
    if sql::early() {
        return; // the history does not have the numbers
    }
    let db = database("counts");
    create(&db, "t", "(id INT PRIMARY KEY, v INT)")
        .await
        .unwrap();
    let (mut s, mut o) = (Session::new(&db), Session::new(&db));
    o.ok("INSERT INTO t VALUES (1, 0), (2, 0)").await;
    s.ok("START TRANSACTION").await;
    assert_eq!(count(s.txn().await.unwrap(), "t").await, Some(2));
    o.ok("INSERT INTO t VALUES (3, 0), (4, 0)").await;
    assert_eq!(count(s.txn().await.unwrap(), "t").await, Some(2));
    s.ok("INSERT INTO t VALUES (5, 0)").await;
    assert_eq!(count(s.txn().await.unwrap(), "t").await, Some(3));
    s.ok("SAVEPOINT a").await;
    s.ok("DELETE FROM t WHERE id<=2").await;
    s.ok("UPDATE t SET id=9 WHERE id=5").await;
    assert_eq!(count(s.txn().await.unwrap(), "t").await, Some(1));
    s.ok("ROLLBACK TO a").await;
    assert_eq!(count(s.txn().await.unwrap(), "t").await, Some(3));
    // Now it is at a newer version than its snapshot, so that only a scan can tell.
    s.ok("DELETE FROM t WHERE id=3").await;
    let n = count(s.txn().await.unwrap(), "t").await;
    assert!(n.is_none_or(|n| n == 3), "{n:?}");
    assert_eq!(s.rows("SELECT * FROM t").await.len(), 3);
    s.ok("COMMIT").await;
    check(&db, "t").await;
    assert_eq!(o.rows("SELECT * FROM t").await.len(), 4);

    // The sum over partitions, and one alone.
    create(
        &db,
        "p",
        "(id INT PRIMARY KEY, v INT) PARTITION BY HASH (id) PARTITIONS 7",
    )
    .await
    .unwrap();
    for i in 0..30 {
        o.ok(&format!("INSERT INTO p VALUES ({i}, 0)")).await;
    }
    let mut t = db.begin().await.unwrap();
    let p = find(&mut t, "p").await;
    assert_eq!(t.count(&p, None).await.unwrap(), Some(30));
    assert_eq!(t.count(&p, Some(&[1, 6])).await.unwrap(), Some(9));
    o.ok("UPDATE p SET id=id+100 WHERE id<10").await;
    check(&db, "p").await;
}

/// Servers never give a number twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbers() {
    let all = servers("numbers", 3);
    create(
        &all[0],
        "t",
        "(id BIGINT AUTO_INCREMENT PRIMARY KEY, v INT)",
    )
    .await
    .unwrap();
    let mut tasks = vec![];
    for i in 0..9 {
        let db = all[i % 3].clone();
        tasks.push(tokio::spawn(async move {
            let t = find(&mut db.begin().await.unwrap(), "t").await;
            let mut got = vec![];
            for k in 0..200 {
                let n = 1 + (i * k) as u64 % 9;
                let first = db.take_numbers(&t, Counter::Auto, n).await.unwrap();
                got.extend(first..first + n);
            }
            got
        }));
    }
    let mut got = vec![];
    for t in tasks {
        got.extend(t.await.unwrap());
    }
    let n = got.len();
    got.sort();
    got.dedup();
    assert_eq!(got.len(), n);

    let (db, other) = (&all[0], &all[1]);
    let mut t = db.begin().await.unwrap();
    let table = find(&mut t, "t").await;
    // One that somebody gives himself.
    db.note_number(&table, Counter::Auto, 50_000).await.unwrap();
    let next = db.next_number(&mut t, &table, Counter::Auto).await;
    assert_eq!(next.unwrap(), 50_001);
    let took = db.take_numbers(&table, Counter::Auto, 1).await;
    assert_eq!(took.unwrap(), 50_001);
    // A smaller one changes nothing.
    db.note_number(&table, Counter::Auto, 7).await.unwrap();
    let took = db.take_numbers(&table, Counter::Auto, 5000).await;
    assert_eq!(took.unwrap(), 50_002);
    let advance = |db: &Database, to: u64| {
        let (db, table) = (db.clone(), table.clone());
        async move {
            let done = db.advance_numbers(&table, Counter::Auto, to).await;
            done.unwrap()
        }
    };
    assert!(!advance(db, 100).await);
    assert!(advance(db, 90_000).await);
    let took = db.take_numbers(&table, Counter::Auto, 1).await;
    assert_eq!(took.unwrap(), 90_000);
    // Others have to use up what they have first, and never fall behind.
    let took = other.take_numbers(&table, Counter::Auto, 2000).await;
    assert!(took.unwrap() > 90_000);
    let last = u64::MAX - 1;
    db.note_number(&table, Counter::Auto, last).await.unwrap();
    for _ in 0..3 {
        let took = db.take_numbers(&table, Counter::Auto, 1).await;
        assert!(matches!(took, Err(Failure::NoNumbers)), "{took:?}");
    }
}

/// A sequence counts numbers, which stand for values.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequences() {
    let db = database("sequence");
    create(&db, "other", "(id INT PRIMARY KEY)").await.unwrap();
    let seq = Sequence {
        min: 1,
        max: 50,
        origin: 10,
        increment: 15,
        cycle: true,
        cache: 2,
        start: 10,
    };
    let def = catalog::Table {
        sequence: Some(seq.clone()),
        ..definition("(id BIGINT PRIMARY KEY)")
    };
    db.create_table(("s", "q"), &def, 1, false).await.unwrap();
    let t = find(&mut db.begin().await.unwrap(), "q").await;
    let mut got = vec![];
    for _ in 0..9 {
        let n = db.take_numbers(&t, Counter::Auto, 1).await.unwrap();
        got.push(seq.value(n).unwrap());
    }
    assert_eq!(got, [10, 25, 40, 1, 16, 31, 46, 1, 16]);
    assert_eq!(
        (seq.after(25, false), seq.after(26, true)),
        (Some(3), Some(3))
    );
}

/// Large values are read only if they are wanted, and what is left of old ones is removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn values_apart() {
    let db = database("apart");
    create(
        &db,
        "t",
        "(id INT PRIMARY KEY, a TEXT, k INT, b TEXT, KEY (k))",
    )
    .await
    .unwrap();
    let text = |c: char, n: usize| {
        let all = (0..n).map(|i| if i % 50 == 0 { c } else { 'x' });
        all.collect::<String>()
    };
    let mut s = Session::new(&db);
    let (a, b) = (text('a', 300_000), text('b', 150_000));
    for i in 0..4 {
        s.ok(&format!("INSERT INTO t VALUES ({i}, '{a}', {i}, '{b}')"))
            .await;
    }
    let mut t = db.begin().await.unwrap();
    let c = t.catalog().await.unwrap();
    let table = c.table("s", "t").unwrap();
    let o = ReadOptions::default();
    let mut read = vec![];
    for wanted in [&[0, 2][..], &[0, 3], &[1], &[3, 1, 0, 2]] {
        for index in [None, Some(0)] {
            let access = match index {
                None => Access::of_rows(table, wanted, &c.packing),
                Some(i) => Access::of_index(table, i, wanted, &c.packing),
            };
            let before = t.work.read;
            let mut rows = vec![];
            let all = [(0, access.all(0))];
            let mut scan = t.scan(&access, all, &o).await.unwrap();
            while let Some(batch) = scan.next_batch(&mut t).await.unwrap() {
                rows.extend(rows_of(&batch, &access).unwrap());
            }
            read.push((t.work.read - before) as usize);
            for (i, row) in rows.iter().enumerate() {
                let want = ["a", "b"].map(|n| if n == "a" { &a } else { &b });
                for (v, &c) in row.iter().zip(wanted) {
                    match c {
                        1 => assert!(v.s[..] == *want[0].as_bytes()),
                        3 => assert!(v.s[..] == *want[1].as_bytes()),
                        _ => assert_eq!(v.n as usize, i),
                    }
                }
            }
            assert_eq!(rows.len(), 4);
            let access = Access::of_rows(table, wanted, &c.packing);
            let p = t.point(&access, 0, &[Value::int(2)], &o).await.unwrap();
            let one = p.row(&mut t, &access).await.unwrap();
            assert!(rows_of(&one, &access).unwrap()[0] == rows[2]);
        }
    }
    println!("bytes read: {read:?}");
    assert!(read[0] < 2000 && read[1] < 2000);
    assert!((600_000..700_000).contains(&read[2]) && (1_200_000..1_300_000).contains(&read[4]));
    // It gets shorter and longer, and a transaction sees its own.
    s.ok("START TRANSACTION").await;
    s.ok("UPDATE t SET a='short' WHERE id=1").await;
    s.ok("UPDATE t SET b='' WHERE id=2").await;
    s.ok(&format!("UPDATE t SET b='{a}' WHERE id=3")).await;
    assert_eq!(
        show_rows(&s.rows("SELECT id, a FROM t WHERE k=1").await),
        "1 short"
    );
    s.ok("SAVEPOINT x").await;
    s.ok("DELETE FROM t WHERE id=3").await;
    s.ok("ROLLBACK TO x").await;
    assert!(s.rows("SELECT b FROM t WHERE id=3").await[0][0].s[..] == *a.as_bytes());
    s.ok("COMMIT").await;
    check(&db, "t").await;
    s.ok("DELETE FROM t WHERE id<3").await;
    check(&db, "t").await;
}

/// What is too large fails as a whole, and the transaction goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sizes() {
    let db = database("sizes");
    create(&db, "t", "(id INT PRIMARY KEY, a TEXT)")
        .await
        .unwrap();
    let big = "z".repeat(900_000);
    let mut s = Session::new(&db);
    s.ok("START TRANSACTION").await;
    let mut n = 0;
    let e = loop {
        match s.run(&format!("INSERT INTO t VALUES ({n}, '{big}')")).await {
            Ok(_) => n += 1,
            Err(e) => break e,
        }
    };
    assert!(matches!(e, Failure::TooLarge), "{e:?}");
    assert_eq!(n, 11);
    // FoundationDB counts a little differently, so room is left here.
    s.ok("DELETE FROM t WHERE id>=8").await;
    s.rollback();
    assert!(s.rows("SELECT id FROM t").await.is_empty());
    let e = s
        .run(&format!("INSERT INTO t VALUES (1, '{big}{big}')"))
        .await;
    e.unwrap();
    check(&db, "t").await;
}

/// Statements of several steps: reads see what was flushed, and a duplicate is found later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_steps() {
    let db = database("steps");
    create(&db, "t", "(id INT PRIMARY KEY, u INT, UNIQUE KEY (u))")
        .await
        .unwrap();
    let mut s = Session::new(&db);
    for i in 0..10 {
        let rows: Vec<String> = (0..300)
            .map(|k| i * 300 + k)
            .map(|n| format!("({n}, {})", 2 * n))
            .collect();
        s.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
            .await;
    }
    for (add, mode) in [
        (1, LockMode::Local),
        (2, LockMode::Local),
        (1, LockMode::Optimistic),
    ] {
        let mut t = db.begin().await.unwrap();
        t.settings = Settings {
            lock_mode: mode,
            ..Settings::default()
        };
        t.several();
        let c = t.catalog().await.unwrap();
        let table = c.table("s", "t").unwrap();
        let access = Access::of_rows(table, &[0, 1], &c.packing);
        let o = ReadOptions {
            locking: true,
            ..ReadOptions::default()
        };
        // Each row gets another unique key, in steps of some rows.
        let run = async |t: &mut Txn| -> Result<usize, Failure> {
            let mut batch = t.batch();
            batch.later = true;
            let mut n = 0;
            let all = [(0, access.all(0))];
            let mut scan = t.scan(&access, all, &o).await?;
            while let Some(rows) = scan.next_batch(t).await? {
                for old in rows_of(&rows, &access)? {
                    let old: Vec<Value> = old.iter().map(|v| v.get()).collect();
                    let new = [old[0], Value::int(old[1].n as i64 + add)];
                    batch.update(t, table, &old, &new).await?;
                    n += 1;
                }
                batch.checked(t).await?;
                batch.flush(t)?;
                batch.later = true;
            }
            batch.apply(t)?;
            Ok(n)
        };
        let done = run(&mut t).await;
        if add == 2 {
            assert_eq!(error_text(&done.unwrap_err()), "1062 3 t.u");
            continue;
        }
        assert_eq!(done.unwrap(), 3000);
        t.keep_reads().unwrap();
        t.commit().await.unwrap();
        check(&db, "t").await;
        assert_eq!(s.rows("SELECT id FROM t WHERE u>=0").await.len(), 3000);
    }
    assert_eq!(db.locks().len(), 0);
}

/// Scans give up what they did not use: others can change it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn early_ends() {
    let db = database("early");
    create(&db, "t", "(id INT PRIMARY KEY, v INT, w INT, KEY (v))")
        .await
        .unwrap();
    let mut s = Session::new(&db).with_mode(LockMode::Optimistic);
    let mut o = Session::new(&db).with_mode(LockMode::Optimistic);
    let rows: Vec<String> = (0..500).map(|i| format!("({i}, {i}, 0)")).collect();
    s.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
        .await;
    s.level = Level::Serializable;
    for order in ["id", "v"] {
        for (other, fails) in [(400, false), (8, true), (10, false)] {
            s.ok("START TRANSACTION").await;
            let q = format!("SELECT * FROM t WHERE {order}>=5 ORDER BY {order} LIMIT 5");
            assert_eq!(s.rows(&q).await.len(), 5);
            s.ok("INSERT INTO t VALUES (1000, 1000, 0)").await;
            o.ok(&format!("UPDATE t SET w=w+1 WHERE id={other}")).await;
            assert_eq!(s.commit().await.is_err(), fails, "{order} {other}");
            s.ok("DELETE FROM t WHERE id=1000").await;
        }
    }
    // Arenas do not grow while rows are read into them again and again.
    let mut t = db.begin().await.unwrap();
    let c = t.catalog().await.unwrap();
    let table = c.table("s", "t").unwrap();
    let access = Access::of_rows(table, &[0, 2], &c.packing);
    let all = KeyRange::below(&table.parts[0].rows);
    let mut scan = t
        .scan(&access, [(0, all)], &ReadOptions::default())
        .await
        .unwrap();
    let mut arena = Arena::new(1 << 16);
    let mut n = 0;
    while let Some(batch) = scan.next_batch(&mut t).await.unwrap() {
        arena.reset();
        let mut row = [Value::NULL; 2];
        for i in 0..batch.len() {
            batch.read(&access, i, &arena, &mut row).unwrap();
            n += 1;
        }
    }
    assert_eq!(n, 500);
}
