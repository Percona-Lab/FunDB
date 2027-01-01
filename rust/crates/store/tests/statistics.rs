//! What statistics tell of tables whose contents are known.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::keys::Bound;
use fundb_store::{Database, Statistics};
use std::sync::Arc;

const DEFINITION: &str = "(id INT, customer INT, state INT, day INT, name VARCHAR(200), none INT, \
     PRIMARY KEY (id), KEY (customer, day), KEY (state), UNIQUE KEY (name))";

/// Rows of which each customer has about 10, half the states are 0, a day has 100 neighbours, and every
/// fourth row has NULL in the last column.
async fn insert(s: &mut Session, from: usize, to: usize) {
    let (text, mut random) = ("x".repeat(100), Random::new(1));
    let all: Vec<usize> = (from..to).collect();
    for some in all.chunks(2000) {
        let rows = some.iter().map(|i| {
            let customer = random.below(to / 10);
            let state = if i % 2 == 0 { 0 } else { i % 20 };
            let none = if i % 4 == 0 {
                "NULL".into()
            } else {
                (i % 3).to_string()
            };
            format!("({i},{customer},{state},{},'{i}{text}',{none})", i / 100)
        });
        let rows: Vec<String> = rows.collect();
        s.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
            .await;
    }
}

async fn statistics(db: &Database) -> Arc<Statistics> {
    let c = db.catalog().await.unwrap();
    db.statistics(c.table("s", "t").unwrap()).await.unwrap()
}

/// Whether a number is about right.
fn near(what: &str, n: f64, right: f64, factor: f64) {
    assert!(
        n >= right / factor && n <= right * factor,
        "{what}: {n}, not {right}"
    );
}

async fn check_statistics(name: &str, rows: usize, factor: f64, partitions: &str) -> Database {
    let db = database(name);
    let mut s = Session::new(&db);
    create(&db, "t", &format!("{DEFINITION}{partitions}"))
        .await
        .unwrap();
    insert(&mut s, 0, rows).await;
    let c = db.catalog().await.unwrap();
    let t = c.table("s", "t").unwrap();
    assert!(db.known_statistics(t).is_none());
    let x = db.statistics(t).await.unwrap();
    let n = rows as f64;
    assert_eq!(x.rows, n);
    near("size of a row", x.row_bytes, 150.0, 1.3);
    let different = [n, n / 10.0, 11.0, n / 100.0, n, 3.0];
    for (c, right) in different.into_iter().enumerate() {
        if c == 3 && !partitions.is_empty() {
            continue; // the sample only has the ends of each part, where days are neighbours
        }
        near(&format!("column {c}"), x.distinct(t, &[c]), right, factor);
    }
    near(
        "customer and day",
        x.distinct(t, &[1, 3]),
        n,
        factor.max(1.2),
    );
    near(
        "day and customer",
        x.distinct(t, &[3, 1]),
        n,
        factor.max(1.2),
    );
    near("state and none", x.distinct(t, &[2, 5]), 50.0, 1.5);
    let state = t.def.indexes.iter().position(|ix| ix.columns == [2]);
    near(
        "states in the index",
        x.indexes[state.unwrap()][0],
        11.0,
        1.01,
    );
    let [half, few, other] = [0, 7, 2].map(|i| x.equal(2, &int(i).get()));
    near("the state that half have", half, 0.5, 1.2);
    near("a state that few have", few, 0.05, 1.7);
    near(
        "one customer",
        x.equal(1, &int(5).get()),
        10.0 / n,
        factor.max(1.1),
    );
    assert!(other < 0.01);
    near("NULL", x.nulls(5), 0.25, 1.2);
    let a_quarter = int(rows as i64 / 4);
    let quarter = Bound {
        value: a_quarter.get(),
        inclusive: false,
        begins: false,
    };
    near(
        "the first quarter",
        x.between(0, None, Some(&quarter)),
        0.25,
        // FoundationDB only guesses where the 16 places of a sample are: 2 more or less of them can
        // be in the first quarter.
        if factor > 2.0 { 2.0 } else { 1.35 },
    );
    near("the others", x.between(0, Some(&quarter), None), 0.75, 1.35);
    if partitions.is_empty() {
        // Few rows in one place, where the sample has none or many.
        for part in 3..13 {
            let (from, to) = (
                int((rows * part / 16) as i64),
                int((rows * part / 16) as i64 + 99),
            );
            let (from, to) = (Bound::new(from.get(), true), Bound::new(to.get(), true));
            let found = x.between(0, Some(&from), Some(&to));
            near("100 rows", found * n, 100.0, factor.max(1.2));
        }
    }
    assert!(Arc::ptr_eq(&x, &db.known_statistics(t).unwrap()));
    assert!(!x.is_stale());
    // Once the table has changed much, others come.
    insert(&mut s, rows, rows * 2).await;
    assert!(x.is_stale() || t.parts.len() > 4);
    // The server can have taken them by itself while rows came. Then they hold although they miss
    // the rows that came after that, but not more than `statistics` allows.
    let now = statistics(&db).await.rows;
    assert!(
        now <= 2.0 * n && 2.0 * n - now <= 200.0 + now / 2.0,
        "{now} rows"
    );
    assert!(x.is_stale());
    s.begin().await.unwrap();
    let stored = s.txn().await.unwrap().count(t, None).await.unwrap();
    let found = s.rows("SELECT id FROM t").await.len();
    s.commit().await.unwrap();
    assert_eq!((stored, found), (Some(2 * rows as i64), 2 * rows));
    db.forget_statistics(t);
    assert!(db.known_statistics(t).is_none());
    assert_eq!(statistics(&db).await.rows, 2.0 * n);
    db
}

#[tokio::test(flavor = "multi_thread")]
async fn small_table() {
    check_statistics("small", 5000, 1.01, "").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn large_table() {
    let db = check_statistics("large", 40_000, 2.5, "").await;
    // The server measures with it how fast it is.
    let begin = std::time::Instant::now();
    let speed = loop {
        if let Some(s) = db.speed() {
            break s;
        }
        assert!(begin.elapsed().as_secs() < 60);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert!(db.speed_edition() > 0);
    // One of many reads costs less than one on its own, and a row of a long range even less.
    assert!(
        speed.trip > speed.point && speed.trip > speed.fetch,
        "{speed:?}"
    );
    assert!(
        speed.point > speed.scan * fundb_store::speed::ROW,
        "{speed:?}"
    );
    assert!(speed.compute > 0.0, "{speed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn partitions() {
    check_statistics("parts", 20_000, 2.5, "PARTITION BY HASH (id) PARTITIONS 8").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_table() {
    let db = database("empty");
    create(&db, "t", DEFINITION).await.unwrap();
    let x = statistics(&db).await;
    assert_eq!(x.rows, 0.0);
    assert_eq!(x.equal(0, &int(1).get()), 0.0);
    assert_eq!(x.nulls(0), 0.0);
}
