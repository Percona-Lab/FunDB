//! That plans read no more rows than they have to, and that results do not depend on them. They need
//! a FoundationDB, which FDB_CLUSTER_FILE names.

mod common;

use common::*;

/// How many rows and index entries a statement reads once its tables have statistics.
async fn read(c: &mut Client, sql: &str) -> u64 {
    c.rows(sql).await;
    let mut n = [0; 2];
    for n in &mut n {
        let r = c.rows("SHOW GLOBAL STATUS LIKE 'Innodb_rows_read'").await;
        *n = r[0].split_once('|').unwrap().1.parse().unwrap();
        c.rows(sql).await;
    }
    n[1] - n[0]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exists_beside_other_conditions() {
    let server = server("exists").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE a (id INT PRIMARY KEY, k INT, g INT);
         CREATE TABLE b (id INT PRIMARY KEY, k INT, d DECIMAL(6,1), KEY (d));
         INSERT INTO a WITH RECURSIVE n AS (SELECT 1 i UNION ALL SELECT i+1 FROM n WHERE i<900)
             SELECT i, IF(i%9=0, NULL, i), i%3 FROM n;
         INSERT INTO b SELECT id, IF(id%5=0, NULL, id*2), id/2 FROM a",
    )
    .await;
    // One run for all rows, whatever the limit in it says.
    let of = "SELECT COUNT(*), SUM(id) FROM a WHERE g=5 OR EXISTS";
    for inner in [
        "b.k=a.k",
        "b.k=a.k LIMIT 1",
        "a.k=b.k AND b.id>0 ORDER BY b.d",
    ] {
        let sql = format!("{of} (SELECT * FROM b WHERE {inner})");
        let n = read(&mut c, &sql).await;
        assert!(n <= 1800, "{sql}: {n}");
        c.is(&sql, &["320|144000"]).await;
    }
    // What was found out is there after sorting too.
    let order = "k IN (SELECT k FROM b)";
    let sql = format!("SELECT id, {order} FROM a WHERE id < 5 ORDER BY {order}, id");
    c.is(&sql, &["1|NULL", "3|NULL", "2|1", "4|1"]).await;
    // By the index for the few rows that need it.
    let sql = "SELECT id, EXISTS (SELECT * FROM b WHERE b.d=a.k) FROM a WHERE id IN (3, 9, 800)";
    assert!(read(&mut c, sql).await <= 6);
    c.is(sql, &["3|1", "9|0", "800|0"]).await;
    // NULL is equal to nothing, also for NOT.
    c.is(
        "SELECT SUM(EXISTS (SELECT 1 FROM b WHERE b.k=a.k)), SUM(NOT EXISTS (SELECT 1 FROM b \
         WHERE b.k=a.k)), SUM(EXISTS (SELECT 1 FROM b WHERE b.k=a.k AND b.id<0)) FROM a",
        &["320|580|0"],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn estimates_know_what_is_computed() {
    let server = server("estimates").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE day (id INT PRIMARY KEY, d DATE, y INT, m INT, KEY (d));
         INSERT INTO day WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i+1 FROM n WHERE i<999)
             SELECT i, DATE '2020-01-01' + INTERVAL i DAY, 2020 + i DIV 366, i DIV 30 FROM n;
         CREATE TABLE sale (id INT PRIMARY KEY, day INT, KEY (day));
         INSERT INTO sale SELECT a.id*4+b.id, a.id*4+b.id FROM day a JOIN day b ON b.id<4 WHERE a.id<250",
    )
    .await;
    // Few days, so that their sales are looked up, by an index for the days too.
    for of in [
        "d >= DATE '2022-09-01' - INTERVAL 3 DAY AND d < DATE '2022-09-01' + INTERVAL 1 DAY",
        "d BETWEEN CAST('2022-08-29' AS DATE) AND ADDDATE('2022-08-29', 3)",
    ] {
        let sql = format!("SELECT COUNT(*) FROM day JOIN sale ON day=day.id WHERE {of}");
        let n = read(&mut c, &sql).await;
        assert!(n <= 16, "{sql}: {n}");
        c.is(&sql, &["4"]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn index_hints() {
    let server = server("hints").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT, c INT, KEY a (a), KEY b (b));
         INSERT INTO t WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i+1 FROM n WHERE i<899)
             SELECT i, i DIV 10, i%3, i FROM n",
    )
    .await;
    // Ten rows have this a, 300 this b, and an entry of an index counts beside its row.
    for (hint, least, most) in [
        ("", 10, 20),
        ("USE INDEX (b)", 300, 900),
        ("FORCE INDEX (b)", 300, 600),
        ("IGNORE INDEX (a)", 300, 900),
        ("FORCE INDEX FOR JOIN (b)", 300, 600),
        ("IGNORE INDEX FOR ORDER BY (a)", 10, 20),
        ("USE INDEX ()", 900, 900),
        ("USE INDEX (PRIMARY)", 900, 900),
        ("USE INDEX (a, b) IGNORE INDEX (b)", 10, 20),
    ] {
        let sql = format!("SELECT SUM(c) FROM t {hint} WHERE a=7 AND b=1");
        let n = read(&mut c, &sql).await;
        assert!((least..=most).contains(&n), "{sql}: {n}");
        c.is(&sql, &["298"]).await;
    }
    c.fails("SELECT 1 FROM t USE INDEX (nope)", 1176).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_calendar_that_is_longer_than_the_sales() {
    let server = server("calendar").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE day (id INT PRIMARY KEY, m INT);
         CREATE TABLE customer (id INT PRIMARY KEY, name VARCHAR(20));
         INSERT INTO customer WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i+1 FROM n WHERE i<999)
             SELECT i, CONCAT('c', i) FROM n;
         INSERT INTO day SELECT a.id*1000+b.id, (a.id*1000+b.id) DIV 30 FROM customer a JOIN customer b
             WHERE a.id<20;
         CREATE TABLE sale (id INT PRIMARY KEY, day INT, customer INT);
         INSERT INTO sale SELECT id, 10000+id*7%600, id*3%1000 FROM day WHERE id<12000",
    )
    .await;
    // 180 of 20,000 days, but almost a third of those with sales: too many for a lookup each.
    let sql = "SELECT COUNT(*), COUNT(DISTINCT name) FROM sale JOIN day ON day=day.id
        JOIN customer ON customer=customer.id WHERE m BETWEEN 340 AND 345";
    let n = read(&mut c, sql).await;
    assert!(n <= 12_000 + 20_000 + 1000, "{n}");
    c.is(sql, &["3600|900"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_number_of_rows_decides() {
    let server = server("either").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE b (id INT PRIMARY KEY, name VARCHAR(20), g INT, KEY (g));
         INSERT INTO b WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i+1 FROM n WHERE i<999)
             SELECT i, CONCAT('b', i), i FROM n;
         CREATE TABLE a (id INT PRIMARY KEY, k INT, b INT);
         INSERT INTO a SELECT x.id*1000+y.id, IF(x.id<5, -1, y.id), y.id FROM b x JOIN b y WHERE x.id<6;
         CREATE TABLE k (v INT); INSERT INTO k VALUES (-1)",
    )
    .await;
    // Nobody knows before which k it is: one of 5,000 rows, or one of a single row.
    let (all, b) = (6000, 1000);
    for (of, joined, left, missing) in [("MIN(v)", 5000, 5000, 0), ("MAX(v)+8", 1, 1, 0)] {
        let few = if joined == 1 { 6 } else { 3 * b };
        for (sql, result) in [
            ("SELECT COUNT(name) FROM a JOIN b ON a.b=b.id WHERE", joined),
            ("SELECT COUNT(*) FROM a LEFT JOIN b ON a.b=b.g WHERE", left),
            (
                "SELECT COUNT(*) FROM a WHERE NOT EXISTS (SELECT * FROM b WHERE a.b=b.g AND b.id>=0) AND",
                missing,
            ),
            // A subquery with a join runs for each row, or once.
            (
                "SELECT COUNT(*) FROM a WHERE EXISTS (SELECT * FROM b JOIN b o ON b.id=o.g WHERE a.b=b.g) AND",
                joined,
            ),
        ] {
            let sql = format!("{sql} k = (SELECT {of} FROM k)");
            let n = read(&mut c, &sql).await;
            assert!(n <= all + few + 1, "{sql}: {n}");
            c.is(&sql, &[&result.to_string()]).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn texts_joined_with_numbers() {
    let server = server("texts").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE a (id INT PRIMARY KEY, c VARCHAR(5));
         CREATE TABLE b (id INT PRIMARY KEY, d DOUBLE, f FLOAT, i INT, n DECIMAL(5,2));
         INSERT INTO a VALUES (1,'1'),(2,'0'),(3,'2.5'),(4,NULL),(5,'1e0');
         INSERT INTO b VALUES (1,1,1,1,1),(2,0,0,0,0),(3,2.5,2.5,2,2.5)",
    )
    .await;
    for (column, third) in [("d", "3|3"), ("f", "3|3"), ("i", ""), ("n", "3|3")] {
        let sql = format!("SELECT a.id, b.id FROM a JOIN b ON c={column} ORDER BY a.id");
        let mut right = vec!["1|1", "2|2", third, "5|1"];
        right.retain(|r| !r.is_empty());
        c.is(&sql, &right).await;
    }
}
