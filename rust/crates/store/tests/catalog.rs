//! Changes of definitions, by themselves and while others use the tables.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::catalog::{self, IndexState, Schema};
use fundb_store::{Access, Database, Failure, LockMode};
use sql::{Random, Session, check, create, database, definition, error_text, servers, show_rows};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;
use tokio::time::sleep;

/// An ordinary index on a column with a number.
fn index(name: &str, column: usize, unique: bool) -> catalog::Index {
    catalog::Index {
        name: name.into(),
        unique,
        columns: vec![column],
        prefixes: vec![0],
        state: IndexState::Public,
        ..Default::default()
    }
}

/// The definitions of an instance as text, as the server sees them and as a new one would.
async fn compare(db: &Database) {
    let list = |c: &fundb_store::Catalog| {
        let mut all = vec![];
        for (name, s) in &c.schemas {
            all.push(format!("{name}: {:?}", s.def));
            let tables = s.tables.iter();
            all.extend(tables.map(|(n, t)| format!("{name}.{n}: {:?} {:?}", t.def, t.name)));
        }
        all.sort();
        all
    };
    let (own, new) = (db.catalog().await.unwrap(), db.beside(None));
    assert_eq!(list(&own), list(&new.catalog().await.unwrap()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names() {
    let db = database("names");
    let schema = Schema::default();
    db.create_schema("s", &schema).await.unwrap();
    let again = db.create_schema("s", &schema).await;
    assert!(matches!(again, Err(Failure::SchemaExists)));
    let def = definition("(id INT PRIMARY KEY, v INT, KEY (v))");
    for n in ["a", "b", "c"] {
        db.create_table(("s", n), &def, 1, false).await.unwrap();
    }
    let again = db.create_table(("s", "a"), &def, 1, false).await;
    assert!(matches!(again, Err(Failure::TableExists)));
    let nowhere = db.create_table(("x", "a"), &def, 1, false).await;
    assert!(matches!(nowhere, Err(Failure::NoSchema)));

    let mut s = Session::new(&db);
    s.ok("INSERT INTO a VALUES (1, 10), (2, 20)").await;
    s.ok("INSERT INTO b VALUES (3, 30)").await;
    // They change places.
    let (a, b, x) = (("s", "a"), ("s", "b"), ("s", "x"));
    db.rename_tables(&[(a, x), (b, a), (x, b)]).await.unwrap();
    assert_eq!(show_rows(&s.rows("SELECT * FROM a").await), "3 30");
    assert_eq!(
        show_rows(&s.rows("SELECT * FROM b WHERE v=20").await),
        "2 20"
    );
    let taken = db.rename_tables(&[(a, x), (x, b)]).await;
    assert!(matches!(taken, Err(Failure::TableExists)));
    assert!(matches!(
        db.rename_tables(&[(x, a)]).await,
        Err(Failure::NoTable)
    ));

    let dropped = db.drop_tables(&[a, x], false).await;
    assert!(matches!(dropped, Err(Failure::NoTable)));
    assert_eq!(db.drop_tables(&[a, x], true).await.unwrap(), [1]);
    assert!(matches!(
        s.run("SELECT * FROM a").await,
        Err(Failure::NoTable)
    ));

    db.truncate_table(b).await.unwrap();
    assert!(s.rows("SELECT * FROM b").await.is_empty());
    s.ok("INSERT INTO b VALUES (2, 21)").await;
    check(&db, "b").await;
    // With IF NOT EXISTS the caller looks first. OR REPLACE is part of the change.
    db.create_table(b, &def, 1, true).await.unwrap();
    assert!(s.rows("SELECT * FROM b").await.is_empty());
    compare(&db).await;

    assert_eq!(db.drop_schema("s").await.unwrap(), 2);
    assert!(matches!(db.drop_schema("s").await, Err(Failure::NoSchema)));
    compare(&db).await;
    // Only the counters of ids and the definitions' version are left.
    let mut t = db.begin().await.unwrap();
    let all = fundb_store::keys::KeyRange::below(db.keyspace().prefix());
    let left = t.stored(&all).await.unwrap();
    let rows = left.iter().filter(|(k, _)| {
        let p = fundb_store::keys::place_of(&k[db.keyspace().prefix().len()..]);
        p.is_some_and(|p| p.table != 0)
    });
    assert_eq!(rows.count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indexes() {
    let db = database("indexes");
    create(&db, "t", "(id INT PRIMARY KEY, v INT, w VARCHAR(50))")
        .await
        .unwrap();
    let mut s = Session::new(&db);
    for i in 0..10 {
        let rows: Vec<String> = (0..300)
            .map(|k| format!("({}, {}, 'w{k}')", i * 300 + k, k % 7))
            .collect();
        s.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
            .await;
    }
    let t = ("s", "t");
    db.create_index(t, |_| Ok(index("v", 1, false)))
        .await
        .unwrap();
    check(&db, "t").await;
    let again = db.create_index(t, |_| Ok(index("v", 1, false))).await;
    assert!(matches!(again, Err(Failure::IndexExists)));
    let unique = db.create_index(t, |_| Ok(index("u", 1, true))).await;
    assert_eq!(error_text(&unique.unwrap_err()), "1062 0 t.u");
    compare(&db).await;
    check(&db, "t").await;

    db.drop_index(t, "v").await.unwrap();
    assert!(matches!(db.drop_index(t, "v").await, Err(Failure::NoIndex)));
    check(&db, "t").await;
    // The name can be used again, and nothing of the old one shows.
    s.ok("DELETE FROM t WHERE id>=100").await;
    db.create_index(t, |_| Ok(index("v", 1, false)))
        .await
        .unwrap();
    check(&db, "t").await;
    assert_eq!(s.rows("SELECT id FROM t WHERE v=3").await.len(), 14);

    // More than one transaction can have.
    create(&db, "big", "(id INT PRIMARY KEY, v VARCHAR(2000))")
        .await
        .unwrap();
    let long = "x".repeat(1900);
    for i in 0..30 {
        let rows: Vec<String> = (0..200)
            .map(|k| format!("({}, '{k}{long}')", i * 200 + k))
            .collect();
        s.ok(&format!("INSERT INTO big VALUES {}", rows.join(",")))
            .await;
    }
    let big = db
        .create_index(("s", "big"), |_| Ok(index("v", 1, false)))
        .await;
    assert!(matches!(big, Err(Failure::TableTooBig)), "{big:?}");
    check(&db, "big").await;
}

/// A transaction that writes cannot commit if the definition of a table has changed that it has
/// used. Those of other tables do not matter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transactions_rely_on_definitions() {
    for mode in [LockMode::Local, LockMode::Optimistic] {
        let db = database("rely");
        for n in ["a", "b", "other"] {
            create(&db, n, "(id INT PRIMARY KEY, v INT)").await.unwrap();
        }
        let mut s = Session::new(&db).with_mode(mode);
        s.ok("INSERT INTO a VALUES (1, 1)").await;
        for (changed, fails) in [("other", false), ("a", true), ("b", true)] {
            s.ok("START TRANSACTION").await;
            s.ok("SELECT * FROM a").await;
            s.ok(&format!("REPLACE INTO b VALUES (1, {})", fails as i32))
                .await;
            db.create_index(("s", changed), |_| Ok(index("v", 1, false)))
                .await
                .unwrap();
            let done = s.run("COMMIT").await.map(|_| ());
            match fails {
                true => assert_eq!(error_text(&done.unwrap_err()), "1213"),
                false => done.unwrap(),
            }
            check(&db, "b").await;
        }
        // A transaction goes on with the definitions that it has seen.
        s.ok("START TRANSACTION").await;
        s.ok("SELECT * FROM a").await;
        db.drop_tables(&[("s", "b")], false).await.unwrap();
        s.ok("SELECT * FROM b").await;
        s.ok("COMMIT").await;
        assert!(matches!(
            s.run("SELECT * FROM b").await,
            Err(Failure::NoTable)
        ));
    }
}

/// Servers that change different tables do not disturb each other, and know the same in the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_changes_at_once() {
    let all = servers("many", 4);
    all[0].create_schema("s", &Schema::default()).await.unwrap();
    all[0].create_schema("z", &Schema::default()).await.unwrap();
    // It sees none of them until the end, and then all at once.
    let late = all[0].beside(None);
    let before = late.catalog().await.unwrap();
    let mut tasks = vec![];
    for (i, db) in all.iter().enumerate() {
        for k in 0..3 {
            let db = db.clone();
            tasks.push(tokio::spawn(async move {
                let def = definition("(id INT PRIMARY KEY, v INT, w INT)");
                let name = format!("t{i}_{k}");
                let t = ("s", &name[..]);
                let mut s = Session::new(&db);
                for round in 0..12 {
                    db.create_table(t, &def, 1, false).await.unwrap();
                    s.ok(&format!("INSERT INTO {name} VALUES (1, 2, 3)")).await;
                    db.create_index(t, |_| Ok(index("v", 1, false)))
                        .await
                        .unwrap();
                    db.alter_table(t, |d| {
                        d.comment = format!("round {round}");
                        Ok(())
                    })
                    .await
                    .unwrap();
                    check(&db, &name).await;
                    if round < 11 {
                        db.drop_tables(&[t], false).await.unwrap();
                    }
                }
            }));
        }
    }
    for t in tasks {
        t.await.unwrap();
    }
    for db in all.iter().chain([&late]) {
        compare(db).await;
    }
    let c = late.catalog().await.unwrap();
    assert_eq!((before.tables(), c.tables()), (0, 12));
    // What has not changed is shared.
    late.alter_table(("s", "t0_0"), |d| {
        d.comment = "last".into();
        Ok(())
    })
    .await
    .unwrap();
    let now = late.catalog().await.unwrap();
    for (name, t) in &c.schemas["s"].tables {
        let same = Arc::ptr_eq(t, &now.schemas["s"].tables[name]);
        assert_eq!(same, &name[..] != "t0_0", "{name}");
    }
}

/// Tables are emptied, renamed, and get and lose indexes while sessions on two servers use them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_under_load() {
    let all = servers("load", 2);
    for n in ["a", "b"] {
        create(
            &all[0],
            n,
            "(id INT PRIMARY KEY, v INT, w INT, UNIQUE KEY (w))",
        )
        .await
        .unwrap();
    }
    let (stop, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut tasks = vec![];
    for i in 0..8 {
        let mut s = Session::new(&all[i % 2]);
        s.settings.lock_wait = Duration::from_secs(20);
        if i % 4 == 3 {
            s.settings.lock_mode = LockMode::Optimistic;
        }
        let (stop, done) = (stop.clone(), done.clone());
        tasks.push(tokio::spawn(async move {
            let mut r = Random::new(i as u64);
            while !stop.load(Relaxed) {
                let (t, id) = (["a", "b"][r.below(2)], r.below(60));
                let some: [String; 4] = [
                    format!(
                        "REPLACE INTO {t} VALUES ({id}, {}, {})",
                        r.below(9),
                        r.below(90)
                    ),
                    format!("DELETE FROM {t} WHERE id={id}"),
                    format!("UPDATE {t} SET v=v+1 WHERE v={}", r.below(9)),
                    format!("SELECT * FROM {t} WHERE v={}", r.below(9)),
                ];
                let several = r.below(2) == 0;
                if several {
                    s.ok("START TRANSACTION").await;
                }
                for _ in 0..1 + 2 * several as usize {
                    let e = match s.run(&some[r.below(4)]).await {
                        Ok(_) => continue,
                        Err(e) => error_text(&e),
                    };
                    assert!(
                        ["1213", "1146", "1205", "1412"].contains(&&e[..])
                            && (several || e == "1146"),
                        "{e}"
                    );
                    if e == "1213" {
                        break;
                    }
                }
                if s.run("COMMIT").await.is_ok() {
                    done.fetch_add(1, Relaxed);
                }
            }
        }));
    }
    let (a, b, x) = (("s", "a"), ("s", "b"), ("s", "x"));
    for round in 0..12 {
        let db = &all[round % 2];
        db.create_index(a, |_| Ok(index("v", 1, false)))
            .await
            .unwrap();
        sleep(Duration::from_millis(40)).await;
        db.truncate_table(b).await.unwrap();
        sleep(Duration::from_millis(40)).await;
        db.rename_tables(&[(a, x), (b, a), (x, b)]).await.unwrap();
        sleep(Duration::from_millis(40)).await;
        db.drop_index(b, "v").await.unwrap();
        for n in ["a", "b"] {
            check(&all[(round + 1) % 2], n).await;
        }
    }
    stop.store(true, Relaxed);
    for t in tasks {
        t.await.unwrap();
    }
    for db in &all {
        compare(db).await;
        for n in ["a", "b"] {
            check(db, n).await;
        }
        assert!(db.locks().is_empty());
    }
    println!("{} transactions", done.load(Relaxed));
    assert!(done.load(Relaxed) > if sql::early() { 20 } else { 200 });
}

/// A server that has missed more changes than are listed reads all definitions.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_missed_changes() {
    let db = database("missed");
    for n in ["a", "b"] {
        create(&db, n, "(id INT PRIMARY KEY)").await.unwrap();
    }
    let late = db.beside(None);
    late.catalog().await.unwrap();
    // The list is cut off now and then, by chance.
    for i in 0..700 {
        db.alter_table(("s", "a"), |d| {
            d.comment = i.to_string();
            Ok(())
        })
        .await
        .unwrap();
        if i % 100 == 7 {
            compare(&late).await;
        }
    }
    compare(&late).await;
    let c = late.catalog().await.unwrap();
    assert_eq!(c.table("s", "a").unwrap().def.comment, "699");
    // Old versions can be read by those that are still there.
    let mut old = late.begin().await.unwrap();
    old.version().await.unwrap();
    db.drop_tables(&[("s", "b")], false).await.unwrap();
    late.catalog().await.unwrap();
    let c = old.catalog().await.unwrap();
    let t = c.table("s", "b").unwrap();
    let access = Access::of_rows(t, &[0], &c.packing);
    let none = old
        .scan(&access, [(0, access.all(0))], &Default::default())
        .await
        .unwrap()
        .next_batch(&mut old)
        .await
        .unwrap();
    assert!(none.is_none());
}
