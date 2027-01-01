//! Changes of tables while others write them.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::alter::{Alteration, Convert};
use fundb_store::catalog::{self, ColumnType};
use fundb_store::ddl::Requester;
use fundb_store::house::Housekeeper;
use fundb_store::keys::{KeyRange, place_of};
use fundb_store::table::Table;
use fundb_store::{Arena, Catalog, Database, Failure, Stop, Value};
use sql::{Random, Session, check, create, database, error_text, show_rows};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

const T: (&str, &str) = ("s", "t");

fn index(name: &str, columns: &[usize], unique: bool) -> catalog::Index {
    catalog::Index {
        name: name.into(),
        unique,
        columns: columns.into(),
        prefixes: vec![0; columns.len()],
        ..Default::default()
    }
}

/// A table with rows that take more than one transaction.
async fn fill(db: &Database, rows: usize, partitions: &str) {
    let columns = "(id INT PRIMARY KEY, v INT, u INT NOT NULL, w VARCHAR(8000), UNIQUE KEY (u))";
    db.set_slowdown(-1);
    create(db, "t", &format!("{columns}{partitions}"))
        .await
        .unwrap();
    let mut s = Session::new(db);
    let pad = "x".repeat(150);
    for from in (0..rows).step_by(1000) {
        let row = |i: usize| {
            format!(
                "({i}, {}, {}, '{}{pad}')",
                i % 10,
                2 * i,
                i * 7919 % 100_003
            )
        };
        let list: Vec<String> = (from..rows.min(from + 1000)).map(row).collect();
        s.ok(&format!("INSERT INTO t VALUES {}", list.join(",")))
            .await;
    }
}

/// What a row of the table is, by its id.
type Model = BTreeMap<usize, Values>;
type Values = (usize, usize, String);

/// Writes the rows whose ids have a remainder, until it is to stop, and returns what they are.
async fn write(db: Database, me: usize, of: usize, rows: usize, stop: Arc<AtomicBool>) -> Model {
    let mut model = Model::new();
    let pad = "x".repeat(150);
    for id in (me..rows).step_by(of) {
        let w = format!("{}{pad}", id * 7919 % 100_003);
        model.insert(id, (id % 10, 2 * id, w));
    }
    let mut r = Random::new(me as u64 + 1);
    let mut s = Session::new(&db);
    let mut next = rows / of * of + of + me;
    let mut n = 0;
    while !stop.load(Relaxed) {
        n += 1;
        let mut some = || {
            let from = r.below(next);
            let id = model.range(from..).next().or(model.iter().next());
            *id.unwrap().0
        };
        let (a, b, kind) = (some(), some(), n % 8);
        let (x, y) = (model[&a].clone(), model[&b].clone());
        // What the rows are then.
        let mut after: Vec<(usize, Option<Values>)> = vec![];
        let sql = match kind {
            0 => {
                after.push((next, Some((3, 2 * next, "new".into()))));
                let sql = format!("INSERT INTO t VALUES ({next}, 3, {}, 'new')", 2 * next);
                next += of;
                vec![sql]
            }
            1 => {
                after.push((a, None));
                vec![format!("DELETE FROM t WHERE id={a}")]
            }
            2 => {
                let w = "long".repeat(1900);
                after.push((a, Some((x.0, x.1, w.clone()))));
                vec![format!("UPDATE t SET w='{w}' WHERE id={a}")]
            }
            // Two rows exchange their unique keys.
            3 if a != b => {
                after.push((a, Some((x.0, y.1, x.2))));
                after.push((b, Some((y.0, x.1, y.2))));
                vec![
                    "START TRANSACTION".into(),
                    format!("UPDATE t SET u=0-1-{me} WHERE id={a}"),
                    format!("UPDATE t SET u={} WHERE id={b}", x.1),
                    format!("UPDATE t SET u={} WHERE id={a}", y.1),
                    "COMMIT".into(),
                ]
            }
            // It gives its key away.
            4 if a != b => {
                let (u, w) = (x.1, x.2);
                after.push((a, None));
                after.push((b, Some((5, u, w.clone()))));
                vec![
                    "START TRANSACTION".into(),
                    format!("DELETE FROM t WHERE id={a}"),
                    format!("UPDATE t SET v=5, u={u}, w='{w}' WHERE id={b}"),
                    "COMMIT".into(),
                ]
            }
            _ => {
                let v = n % 1000;
                after.push((a, Some((v, x.1, x.2))));
                vec![format!("UPDATE t SET v={v} WHERE id={a}")]
            }
        };
        let several = sql.len() > 1;
        let mut done = Ok(());
        for q in &sql {
            if let Err(e) = s.run(q).await {
                done = Err((q, e));
                break;
            }
        }
        match done {
            Ok(()) => {
                for (id, row) in after {
                    match row {
                        Some(row) => model.insert(id, row),
                        None => model.remove(&id),
                    };
                }
            }
            // One that has used the old definition cannot go on.
            Err((_, e)) if several && error_text(&e) == "1213" => s.rollback(),
            Err((q, e)) => panic!("{q}: {e:?}"),
        }
    }
    println!("writer {me}: {n}");
    model
}

/// Runs a change while others write, and returns what the rows were at the end.
async fn with_writers<F: Future<Output = ()>>(db: &Database, rows: usize, change: F) -> Model {
    let stop = Arc::new(AtomicBool::new(false));
    let of = 4;
    let writers: Vec<_> = (0..of)
        .map(|me| tokio::spawn(write(db.clone(), me, of, rows, stop.clone())))
        .collect();
    tokio::time::sleep(Duration::from_millis(100)).await;
    change.await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    stop.store(true, Relaxed);
    let mut all = Model::new();
    for w in writers {
        all.append(&mut w.await.unwrap());
    }
    all
}

/// Nothing is left of the work on tables.
async fn clean(db: &Database) {
    let mut t = db.begin().await.unwrap();
    let ks = db.keyspace().prefix().to_vec();
    let c = t.catalog().await.unwrap();
    let known: Vec<i64> = (c.schemas.values())
        .flat_map(|s| s.tables.values())
        .flat_map(|t| t.parts.iter().map(|p| p.id).chain([t.def.id]))
        .collect();
    for (k, _) in t.stored(&KeyRange::below(&ks), 0).await.unwrap() {
        let k = &k[ks.len()..];
        assert!(!k.starts_with(b"\x02w\0"), "{}", k.escape_ascii());
        if let Some(p) = place_of(k).filter(|p| p.table.abs() > 0) {
            assert!(known.contains(&p.table.abs()), "{}", k.escape_ascii());
        }
    }
    for t in c.schemas.values().flat_map(|s| s.tables.values()) {
        assert!(!t.def.is_busy());
    }
}

fn expected(m: &Model) -> String {
    let show = |(id, (v, u, w)): (&usize, &Values)| format!("{id} {v} {u} {w}");
    m.iter().map(show).collect::<Vec<_>>().join("; ")
}

/// Fails with the rows that differ.
fn same(found: &str, expected: &str) {
    let set = |s: &str| -> BTreeSet<String> { s.split("; ").map(Into::into).collect() };
    let (a, b) = (set(found), set(expected));
    let short = |s: &String| s.chars().take(40).collect::<String>();
    let more: Vec<String> = a.difference(&b).take(9).map(short).collect();
    let less: Vec<String> = b.difference(&a).take(9).map(short).collect();
    assert!(found == expected, "found {more:?} instead of {less:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexes_while_others_write() {
    for partitions in ["", " PARTITION BY HASH (id) PARTITIONS 3"] {
        let db = database("indexes");
        fill(&db, 20_000, partitions).await;
        let model = with_writers(&db, 20_000, async {
            let w = |_: &catalog::Table| Ok(index("w", &[3], false));
            db.create_index(T, w).await.unwrap();
            let both = |def: &mut catalog::Table| {
                def.indexes.retain(|ix| ix.name != "w");
                def.indexes.push(index("two", &[2, 3], true));
                def.indexes.push(index("v", &[1, 3], false));
                Ok(())
            };
            db.alter_table(T, both).await.unwrap();
        })
        .await;
        let mut s = Session::new(&db);
        let rows = s.rows("SELECT * FROM t ORDER BY id").await;
        same(&show_rows(&rows), &expected(&model));
        check(&db, "t").await;
        clean(&db).await;
        let c = db.catalog().await.unwrap();
        let mut names: Vec<&str> = (c.table("s", "t").unwrap().def.indexes.iter())
            .map(|ix| &ix.name[..])
            .collect();
        names.sort();
        assert_eq!(names, ["two", "u", "v"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicates_end_an_index() {
    let db = database("duplicates");
    fill(&db, 20_000, "").await;
    let mut s = Session::new(&db);
    s.ok("UPDATE t SET w='same' WHERE id=77").await;
    s.ok("UPDATE t SET w='same' WHERE id=19000").await;
    let unique = |_: &catalog::Table| Ok(index("w", &[3], true));
    let done = db.create_index(T, unique).await;
    assert_eq!(error_text(&done.unwrap_err()), "1062 same t.w");
    clean(&db).await;
    check(&db, "t").await;
    s.ok("UPDATE t SET w='other' WHERE id=77").await;

    // A transaction that reads the past cannot use an index that is not complete. It conflicts
    // until the index is there, so it never adds a duplicate to one that is being built.
    if sql::early() {
        return;
    }

    // A writer adds the duplicate, and does not notice.
    let task = loop {
        let other = db.beside(None);
        let task = tokio::spawn(async move { other.create_index(T, unique).await });
        busy(&db).await;
        let sql = "INSERT INTO t VALUES (50000, 1, 1, 'new'), (50001, 1, 3, 'new')";
        match s.run(sql).await {
            Ok(_) => break task,
            // The index was complete already.
            Err(e) => assert_eq!(error_text(&e), "1062 new t.w"),
        }
        task.await.unwrap().unwrap();
        db.drop_index(T, "w").await.unwrap();
    };
    for sql in [
        "INSERT INTO t VALUES (50003, 1, 7, 'new')",
        "UPDATE t SET w='new' WHERE id=3",
        "REPLACE INTO t VALUES (50002, 1, 5, 'new')",
    ] {
        s.ok(sql).await;
    }
    let done = task.await.unwrap();
    assert_eq!(error_text(&done.unwrap_err()), "1062 new t.w");
    assert_eq!(s.rows("SELECT id FROM t WHERE w='new'").await.len(), 5);
    clean(&db).await;
    check(&db, "t").await;
}

/// Rows that take the place of others are no duplicates for an index that is being built.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replaced_rows_are_no_duplicates() {
    let db = database("replaced");
    fill(&db, 20_000, "").await;
    let other = db.beside(None);
    let task = tokio::spawn(async move {
        let unique = |_: &catalog::Table| Ok(index("uw", &[2, 3], true));
        other.create_index(T, unique).await
    });
    busy(&db).await;
    let (mut s, mut n) = (Session::new(&db), 0);
    while !task.is_finished() {
        let w = format!("{}{}", n * 7919 % 100_003, "x".repeat(150));
        let u = 2 * n;
        for sql in [
            format!(
                "INSERT INTO t VALUES ({}, 1, {u}, '{w}') ON DUPLICATE KEY UPDATE v=7",
                n + 50_000
            ),
            format!(
                "INSERT IGNORE INTO t VALUES ({}, 1, {u}, '{w}')",
                n + 50_000
            ),
            format!("REPLACE INTO t VALUES ({}, 8, {u}, '{w}')", n + 50_000),
        ] {
            s.ok(&sql).await;
        }
        n += 1;
    }
    task.await.unwrap().unwrap();
    println!("{n} rows");
    check(&db, "t").await;
    clean(&db).await;
}

/// Changes the type of v, and the primary key if `keys`.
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

fn changed(old: &catalog::Table, keys: bool, convert: Arc<dyn Convert>) -> Alteration {
    let mut def = old.clone();
    def.columns[1].id = 1 + def.columns.iter().map(|c| c.id).max().unwrap();
    def.columns[1].kind = ColumnType::BigInt;
    if keys {
        def.primary_key.push(2);
    }
    if let Some(p) = &mut def.partitioning {
        p.anew();
    }
    def.indexes.push(index("v", &[1], false));
    Alteration {
        convert: Some(convert),
        ..Alteration::new(def)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rewrites_while_others_write() {
    for (keys, partitions) in [
        (false, ""),
        (true, ""),
        (false, " PARTITION BY HASH (id) PARTITIONS 3"),
    ] {
        let db = database("rewrites");
        fill(&db, 20_000, partitions).await;
        let model = with_writers(&db, 20_000, async {
            let begin = std::time::Instant::now();
            let old = db.catalog().await.unwrap().table("s", "t").unwrap().clone();
            let plan = |_: &Catalog, old: &Arc<Table>| Ok(changed(&old.def, keys, Arc::new(Same)));
            db.change_table(T, plan).await.unwrap();
            println!("rewritten in {:?}", begin.elapsed());
            let new = db.catalog().await.unwrap().table("s", "t").unwrap().clone();
            assert_ne!(old.def.id, new.def.id);
            assert_eq!(new.def.columns[1].kind, ColumnType::BigInt);
        })
        .await;
        let mut s = Session::new(&db);
        let rows = s.rows("SELECT * FROM t ORDER BY id").await;
        same(&show_rows(&rows), &expected(&model));
        check(&db, "t").await;
        clean(&db).await;
    }
}

/// However much is written on a machine that is busy, a change catches up. Writers get slower for
/// that, but go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_catch_up_under_load() {
    const ROWS: usize = 4000;
    let db = database("load");
    fill(&db, ROWS, "").await;
    db.set_slowdown(20);
    let stop = Arc::new(AtomicBool::new(false));
    let cores = std::thread::available_parallelism().map_or(8, |n| n.get());
    let burners: Vec<_> = (0..cores)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || while !stop.load(Relaxed) {})
        })
        .collect();
    let writers: Vec<_> = (0..48)
        .map(|me| {
            let (db, stop) = (db.clone(), stop.clone());
            tokio::spawn(async move {
                let (mut s, mut r) = (Session::new(&db), Random::new(me + 1));
                let mut n = 0;
                while !stop.load(Relaxed) {
                    let id = r.below(ROWS / 4) * 4;
                    let sql = format!("UPDATE t SET v=v+1 WHERE id BETWEEN {id} AND {}", id + 3);
                    s.ok(&sql).await;
                    n += 4;
                }
                n
            })
        })
        .collect();
    let brake = {
        let (db, stop) = (db.clone(), stop.clone());
        tokio::spawn(async move {
            let mut most = 0;
            while !stop.load(Relaxed) {
                let t = db.catalog().await.unwrap().table("s", "t").unwrap().clone();
                most = most.max(t.def.rewrite.as_ref().map_or(0, |r| r.brake));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            most
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let begin = std::time::Instant::now();
    let changes = async {
        let plan = |_: &Catalog, old: &Arc<Table>| Ok(changed(&old.def, false, Arc::new(Same)));
        db.change_table(T, plan).await.unwrap();
        println!("rewritten after {:?}", begin.elapsed());
        let v = |_: &catalog::Table| Ok(index("again", &[1], false));
        db.create_index(T, v).await.unwrap();
        println!("index after {:?}", begin.elapsed());
    };
    let done = tokio::time::timeout(Duration::from_secs(90), changes).await;
    stop.store(true, Relaxed);
    let mut written = 0;
    for w in writers {
        written += w.await.unwrap();
    }
    for b in burners {
        b.join().unwrap();
    }
    println!("{written} rows written, brake {} us", brake.await.unwrap());
    done.expect("the changes did not end in time");
    // Each write counted once.
    let first: usize = (0..ROWS).map(|i| i % 10).sum();
    let rows = show_rows(&Session::new(&db).rows("SELECT v FROM t").await);
    let sum: usize = rows.split("; ").map(|v| v.parse::<usize>().unwrap()).sum();
    assert_eq!(sum, first + written);
    check(&db, "t").await;
    clean(&db).await;
}

/// Rows that take little room, but whose entries of an index take much. The random test found this
/// with SEED=1: a step of the change had more than one transaction can take, each time again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_rows_with_large_entries() {
    let db = database("large");
    let columns = "(id INT PRIMARY KEY, v INT, u INT NOT NULL, w VARCHAR(8000), KEY (w))";
    create(&db, "t", columns).await.unwrap();
    db.set_slowdown(-1);
    let mut s = Session::new(&db);
    let w = "long".repeat(1900);
    for from in (0..3000).step_by(100) {
        let row = |i: usize| format!("({i}, 0, {i}, '{w}')");
        let rows: Vec<String> = (from..from + 100).map(row).collect();
        s.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
            .await;
    }
    let plan = |_: &Catalog, old: &Arc<Table>| Ok(changed(&old.def, true, Arc::new(Same)));
    let change = db.change_table(T, plan);
    let done = tokio::time::timeout(Duration::from_secs(60), change).await;
    done.expect("it does not end").unwrap();
    check(&db, "t").await;
    clean(&db).await;
}

/// The instance for a session that can be stopped.
fn stoppable(db: &Database) -> (Database, Stop) {
    let stop = Stop::default();
    let r = Requester {
        patience: Duration::from_secs(1),
        stop: stop.clone(),
        ..Default::default()
    };
    (db.for_session(r), stop)
}

async fn busy(db: &Database) {
    for _ in 0..1000 {
        let c = db.catalog().await.unwrap();
        if c.table("s", "t").unwrap().def.is_busy() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("nobody is at work");
}

fn define(db: &Database) -> impl Future<Output = Arc<catalog::Table>> {
    let db = db.clone();
    async move {
        db.catalog()
            .await
            .unwrap()
            .table("s", "t")
            .unwrap()
            .def
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_end_early() {
    let db = database("stopped");
    fill(&db, 20_000, "").await;
    let before = define(&db).await;
    for rewrite in [false, true] {
        for drop in [false, true] {
            let (own, stop) = stoppable(&db);
            let mut task = tokio::spawn(async move {
                let plan = |_: &Catalog, old: &Arc<Table>| {
                    Ok(match rewrite {
                        true => changed(&old.def, true, Arc::new(Same)),
                        false => {
                            let mut def = (*old.def).clone();
                            def.indexes.push(index("w", &[3], false));
                            Alteration::new(def)
                        }
                    })
                };
                own.change_table(T, plan).await
            });
            busy(&db).await;
            // Others have to wait for it.
            let (other, _) = stoppable(&db);
            let r = other.beside(None).for_session(Requester {
                patience: Duration::from_millis(50),
                stop: Stop::default(),
                ..Default::default()
            });
            let v = |_: &catalog::Table| Ok(index("v", &[1], false));
            let waited = r.create_index(T, v).await;
            assert_eq!(error_text(&waited.unwrap_err()), "1205");
            if drop {
                task.abort();
                let _ = (&mut task).await;
            } else {
                stop.stop();
                assert_eq!(error_text(&task.await.unwrap().unwrap_err()), "1317");
            }
            // This waits until all is undone.
            db.alter_table(T, |_| Ok(())).await.unwrap();
            let mut after = (*define(&db).await).clone();
            after.next_index_id = before.next_index_id;
            assert!(after == *before);
            check(&db, "t").await;
            clean(&db).await;
        }
    }
}

/// The server that is at work stops, and another one ends the work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn servers_stop() {
    let db = database("gone");
    fill(&db, 30_000, " PARTITION BY HASH (id) PARTITIONS 3").await;
    for (kind, name) in ["index", "indexes", "rewrite"].into_iter().enumerate() {
        let own = db.beside(None);
        own.set_slowdown(-1);
        let gone = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        gone.spawn(async move {
            let plan = |_: &Catalog, old: &Arc<Table>| {
                let mut def = (*old.def).clone();
                def.indexes.push(index("w", &[3], false));
                def.indexes.push(index("wu", &[3, 0], true));
                Ok(match kind {
                    0 => Alteration::new(def),
                    1 => Alteration {
                        also: Some(Box::new(|_| Ok(()))),
                        ..Alteration::new(def)
                    },
                    _ => changed(&old.def, true, Arc::new(Same)),
                })
            };
            own.change_table(T, plan).await
        });
        busy(&db).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        gone.shutdown_background();
        let before = define(&db).await;
        assert!(before.is_busy(), "{name} is complete");
        let mut keepers: Vec<Housekeeper> = (0..2)
            .map(|_| Housekeeper::new(&db.beside(None)).with_silence(Duration::from_secs(1)))
            .collect();
        let begin = std::time::Instant::now();
        while define(&db).await.is_busy() {
            for k in &mut keepers {
                k.look().await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(begin.elapsed() < Duration::from_secs(30));
        }
        assert!(begin.elapsed() > Duration::from_millis(900));
        check(&db, "t").await;
        clean(&db).await;
        let after = define(&db).await;
        match kind {
            0 => {
                assert_eq!(after.indexes.len(), 3);
                db.drop_index(T, "w").await.unwrap();
                db.drop_index(T, "wu").await.unwrap();
            }
            _ => assert_eq!(after.indexes.len(), 1),
        }
    }
}

/// Only even ids stay, and v gets 100 more.
struct Half;

impl Convert for Half {
    fn convert<'a>(
        &'a self,
        old: &[Value<'a>],
        arena: &'a Arena,
        new: &mut [Value<'a>],
    ) -> Result<bool, Failure> {
        new[0] = old[0];
        new[1] = Value::int(old[1].as_int() + 100);
        let w = [b"w".as_slice(), old[2].as_int().to_string().as_bytes()].concat();
        new[2] = Value::string(arena.copy(&w)?);
        Ok(old[0].as_int() % 2 == 0)
    }
}

/// Rows are converted, and get numbers in their order, no matter how many there are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbers_follow_the_rows() {
    for rows in [10, 30_000] {
        let db = database("numbers");
        fill(&db, rows, "").await;
        let plan = |_: &Catalog, old: &Arc<Table>| {
            let mut def = sql::definition(
                "(id INT, v INT, t VARCHAR(20), n INT NOT NULL AUTO_INCREMENT PRIMARY KEY, KEY (v))",
            );
            let used = old.def.columns.len() as u32;
            for c in &mut def.columns[1..] {
                c.id += used;
            }
            Ok(Alteration {
                convert: Some(Arc::new(Half)),
                ..Alteration::new(def)
            })
        };
        db.change_table(T, plan).await.unwrap();
        check(&db, "t").await;
        clean(&db).await;
        let mut s = Session::new(&db);
        s.ok("INSERT INTO t (id, v, t) VALUES (1, 2, 'last')").await;
        let all = s.rows("SELECT * FROM t ORDER BY n").await;
        let mut expected: Vec<String> = (0..rows)
            .step_by(2)
            .enumerate()
            .map(|(n, i)| format!("{i} {} w{} {}", i % 10 + 100, 2 * i, n + 1))
            .collect();
        expected.push(format!("1 2 last {}", rows / 2 + 1));
        assert!(show_rows(&all) == expected.join("; "));
        // The same again, with the numbers as they are.
        db.change_table(T, |_, old| Ok(renumbered(&old.def)))
            .await
            .unwrap();
        s.ok("INSERT INTO t (id, v, t) VALUES (1, 2, 'last')").await;
        let n = s.rows("SELECT n FROM t WHERE v=2 ORDER BY n").await;
        let last = rows / 2 + 1;
        assert_eq!(show_rows(&n), format!("{last}; {}", last + 1));
        check(&db, "t").await;
    }
}

fn renumbered(old: &catalog::Table) -> Alteration {
    Alteration {
        convert: Some(Arc::new(Same)),
        ..Alteration::new(old.clone())
    }
}
