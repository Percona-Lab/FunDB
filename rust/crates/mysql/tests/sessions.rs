//! Statements of sessions, with their results, errors and warnings. They need a FoundationDB, which
//! FDB_CLUSTER_FILE names.

mod common;

use common::*;
use fundb_mysql::error::sent;
use fundb_mysql::session::{Server, Session};
use fundb_store::catalog::AccountName;
use std::sync::Arc;
use std::time::{Duration, Instant};
const TABLES: &str = "USE s; \
    CREATE TABLE a (id INT PRIMARY KEY, k INT, v VARCHAR(10), n DECIMAL(8,2), KEY (k), KEY (v, k)); \
    CREATE TABLE b (id INT AUTO_INCREMENT PRIMARY KEY, k INT, d DATE, UNIQUE KEY (k)); \
    INSERT INTO a VALUES (1, 10, 'x', 1.5), (2, 10, 'Y', 2), (3, 20, NULL, NULL), (4, NULL, 'y', -3); \
    INSERT INTO b (k, d) VALUES (10, '2026-01-31'), (20, NULL), (30, '2024-02-29')";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queries() {
    let server = server("queries").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    c.is("SELECT v, n FROM a WHERE id=2", &["Y|2.00"]).await;
    c.is("SELECT id FROM a WHERE v='y' ORDER BY id", &["2", "4"])
        .await;
    c.is("SELECT id FROM a WHERE k=10 AND n>1.5", &["2"]).await;
    let join = "SELECT a.id, b.d FROM a JOIN b ON a.k=b.k WHERE b.d IS NOT NULL ORDER BY a.id";
    c.is(join, &["1|2026-01-31", "2|2026-01-31"]).await;
    let outer = "SELECT b.k, COUNT(a.id) FROM b LEFT JOIN a ON a.k=b.k GROUP BY b.k ORDER BY 1";
    c.is(outer, &["10|2", "20|1", "30|0"]).await;
    let group = "SELECT LOWER(v) x, SUM(n), MAX(id) FROM a GROUP BY x HAVING MAX(id)>1 ORDER BY x";
    c.is(group, &["NULL|NULL|3", "y|-1.00|4"]).await;
    let correlated = "SELECT id, (SELECT COUNT(*) FROM a x WHERE x.k=a.k) FROM a ORDER BY id DESC";
    c.is(correlated, &["4|0", "3|1", "2|2", "1|2"]).await;
    let within = "SELECT id FROM b WHERE k NOT IN (SELECT k FROM a WHERE k IS NOT NULL)";
    c.is(within, &["3"]).await;
    c.is(
        "SELECT 1 UNION SELECT 1.0 UNION ALL SELECT 2",
        &["1.0", "2.0"],
    )
    .await;
    c.is(
        "SELECT DISTINCT k FROM a ORDER BY k DESC LIMIT 1, 2",
        &["10", "NULL"],
    )
    .await;
    c.fails("CREATE TENANT x", 1235).await;
    c.is(
        "SELECT table_name FROM information_schema.tables WHERE table_name='nope'",
        &[],
    )
    .await;
    c.fails("SELEC 1", 1064).await;
    c.fails("SELECT nope FROM a", 1054).await;
    c.fails("SELECT k, v FROM a GROUP BY k", 1055).await;
    c.fails(
        "SELECT SUM(k) OVER (ROWS 1 PRECEDING EXCLUDE TIES) FROM a",
        1064,
    )
    .await;
    c.fails("SELECT COUNT(*) FROM a GROUP BY k WITH ROLLUP", 1235)
        .await;
}

/// Texts that differ only in literals share a plan, unless the literals matter for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_plans() {
    let server = server("plans").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    for i in 1..4 {
        let sql = format!("SELECT id FROM a WHERE id={i}");
        c.is(&sql, &[&i.to_string()]).await;
    }
    // The position in ORDER BY, the scale of ROUND and a name made of a literal are no values.
    c.is(
        "SELECT k, id FROM a WHERE id<3 ORDER BY 2 DESC",
        &["10|2", "10|1"],
    )
    .await;
    c.is(
        "SELECT k, id FROM a WHERE id<3 ORDER BY 1, 2",
        &["10|1", "10|2"],
    )
    .await;
    c.is("SELECT ROUND(1.25, 1)", &["1.3"]).await;
    c.is("SELECT ROUND(1.25, 2)", &["1.25"]).await;
    c.is("SELECT id FROM a WHERE v=0 ORDER BY id", &["1", "2", "4"])
        .await;
    c.is("SELECT id FROM a WHERE v='0' ORDER BY id", &[]).await;
    // A new definition makes a new plan.
    c.is("SELECT * FROM b WHERE k=10", &["1|10|2026-01-31"])
        .await;
    c.run("DROP TABLE b; CREATE TABLE b (k INT); INSERT INTO b VALUES (10)")
        .await;
    c.is("SELECT * FROM b WHERE k=10", &["10"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes() {
    let server = server("changes").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    c.fails("INSERT INTO b (k) VALUES (40), (10)", 1062).await;
    c.is("SELECT COUNT(*) FROM b WHERE k=40", &["0"]).await;
    // The numbers of rows that were refused are not used again, as in MySQL.
    c.run("INSERT INTO b (id, k) VALUES (DEFAULT, 50), (0, 60)")
        .await;
    c.is("SELECT COUNT(*), MIN(id)>3 FROM b WHERE k>=50", &["2|1"])
        .await;
    c.run(
        "INSERT INTO b (k, d) VALUES (10, '2000-01-01') ON DUPLICATE KEY UPDATE k=k+1, d=VALUES(d)",
    )
    .await;
    let warnings = c.rows("SHOW WARNINGS").await;
    assert!(warnings[0].starts_with("Warning|1287|"), "{warnings:?}");
    c.is("SELECT d FROM b WHERE k=11", &["2000-01-01"]).await;
    c.run("REPLACE INTO b (k) VALUES (20)").await;
    c.is("SELECT d, id>3 FROM b WHERE k=20", &["NULL|1"]).await;
    // Each value sees the one before it.
    c.run("UPDATE a SET k=k+1, n=k WHERE id=1").await;
    c.is("SELECT k, n FROM a WHERE id=1", &["11|11.00"]).await;
    c.run("DELETE a FROM a JOIN b ON a.k=b.k WHERE b.d IS NOT NULL")
        .await;
    c.is("SELECT id FROM a ORDER BY id", &["2", "3", "4"]).await;
    c.run("INSERT INTO b (k) SELECT id+100 FROM a ORDER BY id")
        .await;
    c.is("SELECT COUNT(*) FROM b WHERE k>100", &["3"]).await;
    c.fails("UPDATE a SET n=1000000 WHERE id=2", 1264).await;
    c.fails("UPDATE a SET v='12345678901' WHERE id=2", 1406)
        .await;
    c.fails("INSERT INTO a (k) VALUES (1)", 1364).await;
    c.run("INSERT IGNORE INTO a VALUES (2, 1, 'z', 1), (9, 1, '12345678901', 'z')")
        .await;
    c.is("SELECT v, n FROM a WHERE k=1", &["1234567890|0.00"])
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transactions() {
    let server = server("transactions").await;
    let (mut c, mut d) = (client(&server), client(&server));
    c.run(TABLES).await;
    d.run("USE s").await;
    c.run("BEGIN; UPDATE a SET k=77 WHERE id=1; SAVEPOINT p; DELETE FROM a; ROLLBACK TO p")
        .await;
    c.is("SELECT COUNT(*), MAX(k) FROM a", &["4|77"]).await;
    d.is("SELECT MAX(k) FROM a", &["20"]).await;
    c.run("COMMIT").await;
    d.is("SELECT MAX(k) FROM a", &["77"]).await;
    // A snapshot stays the same, and a change sees what is there now.
    d.run("START TRANSACTION").await;
    d.is("SELECT k FROM a WHERE id=1", &["77"]).await;
    c.run("UPDATE a SET k=78 WHERE id=1").await;
    d.is("SELECT k FROM a WHERE id=1", &["77"]).await;
    d.run("UPDATE a SET k=k+1 WHERE id=1; COMMIT").await;
    c.is("SELECT k FROM a WHERE id=1", &["79"]).await;
    // Statements of their own are done again after conflicts.
    let counters = (0..8).map(|_| {
        let mut c = client(&server);
        tokio::spawn(async move {
            c.run("USE s").await;
            for _ in 0..25 {
                c.run("UPDATE a SET n=n+1 WHERE id=2").await;
            }
        })
    });
    for c in counters.collect::<Vec<_>>() {
        c.await.unwrap();
    }
    c.is("SELECT n FROM a WHERE id=2", &["202.00"]).await;
}

/// Who reads FOR SHARE, or at SERIALIZABLE, does not disturb others who do, and keeps writers away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_locks() {
    let server = server("shared_locks").await;
    let (mut c, mut d, mut e) = (client(&server), client(&server), client(&server));
    c.run(TABLES).await;
    d.run("USE s").await;
    e.run("USE s; SET innodb_lock_wait_timeout=1").await;
    let taken = "SELECT k FROM a WHERE id=1 FOR UPDATE NOWAIT";
    c.run("BEGIN").await;
    c.is("SELECT k FROM a WHERE id=1 FOR SHARE", &["10"]).await;
    d.is("SELECT k FROM a WHERE id=1 FOR SHARE NOWAIT", &["10"])
        .await;
    e.fails(taken, 3572).await;
    e.fails("UPDATE a SET k=0 WHERE id=1", 1205).await;
    c.run("COMMIT").await;
    e.is(taken, &["10"]).await;
    e.run("BEGIN; UPDATE a SET k=0 WHERE id=1").await;
    d.fails("SELECT k FROM a WHERE id=1 FOR SHARE NOWAIT", 3572)
        .await;
    d.is("SELECT id FROM a WHERE id<3 FOR SHARE SKIP LOCKED", &["2"])
        .await;
    e.run("ROLLBACK").await;
    c.run("SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE; BEGIN")
        .await;
    c.is("SELECT k FROM a WHERE id=1", &["10"]).await;
    e.fails(taken, 3572).await;
    d.is("SELECT k FROM a WHERE id=1", &["10"]).await;
    c.run("COMMIT").await;
    c.is("SELECT k FROM a WHERE id=1", &["10"]).await;
    e.is(taken, &["10"]).await;
}

/// A statement that needs too much memory fails, and gives back all it had.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory() {
    let server = server("memory").await;
    let mut c = client(&server);
    c.run("USE s; CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(2000))")
        .await;
    c.run("INSERT INTO t (v) VALUES ('a'), ('b'), ('c'), ('d')")
        .await;
    for _ in 0..4 {
        c.run("INSERT INTO t (v) SELECT CONCAT(x.v, y.v, x.id) FROM t x, t y LIMIT 500")
            .await;
    }
    let sorted = "SELECT COUNT(*) FROM (SELECT DISTINCT CONCAT(x.v, y.id, REPEAT('x', 1000)) FROM t x, t y) q";
    c.fails(sorted, 1041).await;
    c.is("SELECT COUNT(*)>1000 FROM t", &["1"]).await;
}

/// A product of tables of which only the number of rows is needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn products_without_columns() {
    let server = server("products").await;
    let mut c = client(&server);
    c.run("USE s; CREATE TABLE p (a INT); INSERT INTO p VALUES (1), (2), (3)")
        .await;
    c.is("SELECT COUNT(*) FROM p x, p y", &["9"]).await;
    c.is("SELECT COUNT(*) FROM p x, (SELECT 1) y, p z", &["9"])
        .await;
    c.is("SELECT 1 FROM p x JOIN p y LIMIT 2", &["1", "1"])
        .await;
}

/// The rows come in the order of an index if a condition uses it, as nothing else orders them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indexes_of_new_tables() {
    let server = server("indexes").await;
    let mut c = client(&server);
    let columns =
        "k INT, v VARCHAR(10), g BIGINT AS (k*2), UNIQUE KEY (k), KEY (g), KEY ((LOWER(v)))";
    c.run("USE s; CREATE TABLE n (id INT PRIMARY KEY); INSERT INTO n VALUES (1), (2), (3), (4)")
        .await;
    c.run(&format!(
        "CREATE TABLE t1 (id INT PRIMARY KEY, {columns}); CREATE TABLE t2 LIKE t1; \
         CREATE TABLE t3 (id INT PRIMARY KEY, {columns}) \
         SELECT x.id+4*y.id+16*z.id+64*u.id AS id, 1000-x.id-4*y.id-16*z.id-64*u.id AS k, \
         'x' AS v FROM n x, n y, n z, n u"
    ))
    .await;
    for t in ["t1", "t2"] {
        c.run(&format!(
            "INSERT INTO {t} (id, k, v) SELECT id, k, v FROM t3"
        ))
        .await;
    }
    for t in ["t1", "t2", "t3"] {
        c.run(&format!(
            "UPDATE {t} SET v='A' WHERE id=130; UPDATE {t} SET v='b' WHERE id=129"
        ))
        .await;
        for condition in [
            "k IN (870, 871)",
            "g IN (1740, 1742)",
            "k*2 IN (1740, 1742)",
            "LOWER(v) IN ('a', 'b')",
        ] {
            c.is(
                &format!("SELECT id FROM {t} WHERE {condition}"),
                &["130", "129"],
            )
            .await;
        }
        c.is(
            &format!("SELECT id FROM {t} WHERE v IN ('A', 'b')"),
            &["129", "130"],
        )
        .await;
    }
}

/// Global values are for all servers, and for the sessions that begin after them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn global_variables() {
    let one = server("globals").await;
    let mut a = client(&one);
    a.run("SET GLOBAL sort_buffer_size = DEFAULT; RESET PERSIST")
        .await;
    let other = serving(one.db.beside(None));
    other.refresh().await.unwrap();
    let mut b = client(&other);
    a.run("SET GLOBAL sort_buffer_size = 40960, GLOBAL transaction_isolation = 'SERIALIZABLE'")
        .await;
    let both = "SELECT @@sort_buffer_size, @@global.sort_buffer_size, @@transaction_isolation";
    b.is(both, &["262144|40960|REPEATABLE-READ"]).await;
    let mut c = client(&other);
    c.is(both, &["40960|40960|SERIALIZABLE"]).await;
    c.0.reset().await.unwrap();
    // Nothing is changed if a part is wrong.
    a.fails(
        "SET GLOBAL sort_buffer_size = 50000, GLOBAL max_connections = 'x'",
        1232,
    )
    .await;
    b.is("SELECT @@global.sort_buffer_size", &["40960"]).await;
    a.run("SET PERSIST sort_buffer_size = 32769").await;
    let stored = "SELECT * FROM performance_schema.persisted_variables ORDER BY 1";
    let all = [
        "sort_buffer_size|32769",
        "transaction_isolation|SERIALIZABLE",
    ];
    b.is(stored, &all).await;
    b.run("RESET PERSIST IF EXISTS max_connections; RESET PERSIST")
        .await;
    b.fails("RESET PERSIST max_connections", 3615).await;
    a.is("SELECT @@global.sort_buffer_size", &["262144"]).await;
    a.run("SET GLOBAL super_read_only = ON").await;
    b.fails("CREATE TABLE s.t (i INT)", 1290).await;
    a.run("SET GLOBAL super_read_only = OFF; SET GLOBAL read_only = OFF")
        .await;
    b.run("CREATE TABLE s.t (i INT)").await;
}

/// What a variable is depends on the mode of the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn modes_have_their_own_variables() {
    let server = server("modes").await;
    let mut a = client(&server);
    a.is(
        "SELECT @@max_error_count, VERSION() LIKE '9.7%'",
        &["1024|1"],
    )
    .await;
    a.fails("SELECT @@join_cache_level", 1193).await;
    a.run("SET GLOBAL fundb_compatibility = 'mariadb'").await;
    let mut b = client(&server);
    b.is("SELECT @@max_error_count, @@join_cache_level", &["64|2"])
        .await;
    b.is("SELECT VERSION() LIKE '%-MariaDB-%'", &["1"]).await;
    b.fails("SELECT @@super_read_only", 1193).await;
    b.fails("SET PERSIST max_connections = 5", 1064).await;
    a.run("SET GLOBAL fundb_compatibility = DEFAULT").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hints_set_variables() {
    let server = server("hints").await;
    let mut c = client(&server);
    let sql = "SELECT /*+ SET_VAR(sort_buffer_size=64k) SET_VAR(sql_mode='') */ \
        @@sort_buffer_size, @@sql_mode";
    c.is(sql, &["65536|"]).await;
    c.is("SELECT @@sort_buffer_size", &["262144"]).await;
    for (hint, warning) in [
        ("x=1", "3128"),
        ("max_connections=1", "3637"),
        ("sort_buffer_size=1", "1292"),
        ("sort_buffer_size='a'", "1232"),
    ] {
        c.rows(&format!("SELECT /*+ SET_VAR({hint}) */ 1")).await;
        let found = c.rows("SHOW WARNINGS").await;
        assert!(found[0].contains(warning), "{hint}: {found:?}");
    }
}

/// COMMIT AND CHAIN, and what completion_type makes of COMMIT.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transactions_follow_each_other() {
    let server = server("chain").await;
    let mut c = client(&server);
    c.run("CREATE TABLE s.t (i INT); START TRANSACTION READ ONLY; COMMIT AND CHAIN")
        .await;
    c.fails("INSERT INTO s.t VALUES (1)", 1792).await;
    c.run("ROLLBACK; INSERT INTO s.t VALUES (1)").await;
    c.run("SET completion_type = CHAIN; BEGIN; COMMIT; INSERT INTO s.t VALUES (2)")
        .await;
    c.run("ROLLBACK AND NO CHAIN").await;
    c.is("SELECT COUNT(*) FROM s.t", &["1"]).await;
}

/// Errors and warnings tell which parts of an expression were computed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_computed() {
    let server = server("computed").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE p (id INT PRIMARY KEY, n INT, x VARCHAR(5), y VARCHAR(5)); \
         INSERT INTO p VALUES (1, NULL, '1x', '2y')",
    )
    .await;
    let (x, y) = ("CAST(x AS SIGNED)", "CAST(y AS SIGNED)");
    // An expression with X and Y for two values that warn, and the values that do.
    for (e, warn) in [
        ("X + Y", "1x 2y"),
        ("n + X", "1x"),
        ("CAST(n AS DECIMAL) + X", ""),
        ("n / X", ""),
        ("n DIV X", "1x"),
        ("n = X", ""),
        ("n <=> X", "1x"),
        ("n & X", ""),
        ("x + n", "1x"),
        ("x + y", "1x 2y"),
        ("-x", "1x"),
        ("x & 1", "1x"),
        ("x DIV 1", "1x"),
        ("x IN (1, 2, 3)", "1x"),
        ("x BETWEEN 1 AND 2", "1x"),
        ("X IN (1, Y)", "1x"),
        ("NULLIF(X, 5)", "1x 1x"),
        ("NULLIF(X, 1)", "1x"),
        ("IFNULL(X, Y)", "1x"),
        ("IF(n, X, Y)", "2y"),
        ("CASE X WHEN 1 THEN 2 WHEN Y THEN 3 END", "1x"),
        ("n AND X", "1x"),
        ("X OR Y", "1x"),
        ("CONCAT(X, n, Y)", "1x"),
        ("CONCAT_WS(n, X, Y)", ""),
        ("CONCAT_WS(',', n, X, Y)", "1x 2y"),
        ("GREATEST(n, X)", ""),
        ("ELT(2, X, Y)", "2y"),
        ("ELT(n, X, Y)", ""),
        ("FIELD(1, X, Y)", "1x"),
        ("FIELD(2, X, Y)", "1x 2y"),
        ("FIELD(n, X, Y)", ""),
        ("LOCATE(X, n)", ""),
        ("LOCATE(n, X)", "1x"),
        ("LPAD(n, X, Y)", ""),
        ("LPAD('a', X, Y)", "2y 1x"),
        ("LPAD('a', X, n)", ""),
        ("TRUNCATE(id DIV n, 3) / X", ""),
    ] {
        c.rows(&format!(
            "SELECT {} FROM p",
            e.replace('X', x).replace('Y', y)
        ))
        .await;
        let warnings = c.rows("SHOW WARNINGS").await;
        let of = |w: &String| w.split('\'').nth(1).map(str::to_owned);
        let found: Vec<String> = warnings.iter().filter_map(of).collect();
        assert_eq!(found.join(" "), warn, "{e}");
    }
    // Two rows for a value are an error, if somebody reads the value.
    let two = "(SELECT 1 UNION ALL SELECT 2)";
    for e in [
        "IF(id = 1, 7, TWO)",
        "CASE WHEN id = 2 THEN TWO ELSE 7 END",
        "CASE id WHEN 1 THEN 7 WHEN TWO THEN 8 END",
        "COALESCE(id + 6, TWO)",
        "7 - (id = 2 AND TWO)",
        "6 + (id = 1 OR TWO)",
        "IFNULL(n = TWO, 7)",
        "6 + (id = 1 OR EXISTS (SELECT TWO))",
        "IF(id = 2, 1 IN (SELECT 1 WHERE TWO), 7)",
        "IF(id = 2, CAST(1 + 9223372036854775807 * id AS CHAR) IN (SELECT 'a'), 7)",
    ] {
        let e = e.replace("TWO", two);
        c.is(&format!("SELECT {e} FROM p ORDER BY {e}"), &["7"])
            .await;
        c.is(&format!("SELECT id, n FROM p HAVING {e} = 7"), &["1|NULL"])
            .await;
    }
    for e in ["IF(id = 1, TWO, 7)", "id = 1 AND TWO", "n + TWO"] {
        let e = e.replace("TWO", two);
        c.fails(&format!("SELECT {e} FROM p"), 1242).await;
    }
    // One that was computed for some rows is computed again for the others.
    c.run("INSERT INTO p VALUES (2, 1, '3', '4')").await;
    c.is(
        "SELECT s FROM (SELECT id, (SELECT COUNT(*) FROM p q WHERE q.id <= p.id) AS s FROM p) t \
         ORDER BY IF(id = 1, s, 0)",
        &["2", "1"],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows() {
    let server = server("windows").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE w (id INT PRIMARY KEY, g INT, v INT UNSIGNED, s VARCHAR(5), d DATE); \
         INSERT INTO w VALUES (1, 1, 10, 'a', '2026-01-01'), (2, 1, 20, 'B', '2026-01-03'), \
         (3, 1, 20, 'b', '2026-01-03'), (4, 2, NULL, NULL, NULL), (5, 2, 5, 'x', '2026-02-02')",
    )
    .await;
    c.is(
        "SELECT id, RANK() OVER w, NTILE(2) OVER w, SUM(v) OVER w, LAG(s, 1, id) OVER w, \
         LAST_VALUE(s) OVER (w ROWS BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING) \
         FROM w WINDOW w AS (PARTITION BY g ORDER BY v) ORDER BY id",
        &[
            "1|1|1|10|1|b",
            "2|2|1|50|a|b",
            "3|2|2|50|B|b",
            "4|1|1|NULL|4|x",
            "5|2|2|5|NULL|x",
        ],
    )
    .await;
    // What is before the smallest number, intervals, and the other direction.
    c.is(
        "SELECT id, COUNT(*) OVER (ORDER BY v RANGE 15 PRECEDING), \
         COUNT(*) OVER (ORDER BY v DESC RANGE BETWEEN 10 PRECEDING AND CURRENT ROW), \
         COUNT(*) OVER (ORDER BY d RANGE INTERVAL 1 MONTH PRECEDING), AVG(v) OVER () \
         FROM w ORDER BY id",
        &[
            "1|2|3|1|13.7500",
            "2|4|2|3|13.7500",
            "3|4|2|3|13.7500",
            "4|1|1|1|13.7500",
            "5|1|2|3|13.7500",
        ],
    )
    .await;
    c.is(
        "SELECT g, SUM(v), RANK() OVER (ORDER BY SUM(v)), SUM(COUNT(*)) OVER () AS n \
         FROM w GROUP BY g HAVING g > 0 ORDER BY n, g DESC LIMIT 1",
        &["2|5|1|5"],
    )
    .await;
    c.is(
        "SELECT (SELECT MAX(id) FROM w x WHERE x.g = t.g) + ROW_NUMBER() OVER (ORDER BY (SELECT -t.id)) \
         FROM w t ORDER BY t.id",
        &["8", "7", "6", "7", "6"],
    )
    .await;
    for (sql, code) in [
        ("SELECT id FROM w WHERE RANK() OVER ()", 3593),
        ("SELECT SUM(RANK() OVER ()) OVER () FROM w", 3593),
        ("SELECT RANK() OVER (ORDER BY RANK() OVER ()) FROM w", 3595),
        ("SELECT RANK() OVER () r FROM w HAVING r = 1", 3594),
        ("SELECT RANK() OVER x FROM w", 3579),
        ("SELECT 1 FROM w WINDOW a AS (b), b AS (a)", 3580),
        (
            "SELECT SUM(v) OVER (ORDER BY s RANGE 1 PRECEDING) FROM w",
            3587,
        ),
        ("SELECT NTH_VALUE(v, 0) OVER () FROM w", 1210),
    ] {
        c.fails(sql, code).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recursion_and_rows() {
    let server = server("recursion").await;
    let mut c = client(&server);
    c.run(
        "USE s; CREATE TABLE p (id INT PRIMARY KEY, up INT, v TINYINT, n VARCHAR(5)); \
         INSERT INTO p VALUES (1, NULL, 100, 'a'), (2, 1, 1, 'b'), (3, 1, 2, 'c'), (4, 3, 3, 'd')",
    )
    .await;
    // Rows that were returned may still have to be read, and the other way round.
    c.is(
        "WITH RECURSIVE c AS (SELECT id, CAST(n AS CHAR(50)) AS path FROM p WHERE up IS NULL \
         UNION ALL SELECT p.id, CONCAT(path, '/', n) FROM c JOIN p ON p.up = c.id) SELECT * FROM c",
        &["1|a", "2|a/b", "3|a/c", "4|a/c/d"],
    )
    .await;
    c.is(
        "WITH RECURSIVE c (n) AS (SELECT 1 UNION ALL SELECT n + 10 FROM c WHERE n < 20 \
         UNION ALL SELECT n + 100 FROM c WHERE n < 100) SELECT * FROM c",
        &["1", "11", "21", "101", "111", "121"],
    )
    .await;
    c.is(
        "WITH RECURSIVE c (n) AS (SELECT 1 UNION SELECT (n * 7 + 3) % 1009 FROM c) \
         SELECT COUNT(*), SUM(n) FROM c",
        &["252|127008"],
    )
    .await;
    // One in a subquery that depends on the row.
    c.is(
        "SELECT id, (WITH RECURSIVE c (n) AS (SELECT p.id UNION ALL SELECT n + 1 FROM c \
         WHERE n < 4) SELECT SUM(n) FROM c) FROM p",
        &["1|10", "2|9", "3|7", "4|4"],
    )
    .await;
    c.is(
        "WITH RECURSIVE c (n) AS (SELECT 1 UNION ALL SELECT n * 2 FROM c LIMIT 4 OFFSET 1) \
         SELECT * FROM c",
        &["2", "4", "8", "16"],
    )
    .await;
    c.run("SET cte_max_recursion_depth = 3").await;
    for (query, code) in [
        ("SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 4", 3636),
        (
            "SELECT v FROM p WHERE id = 1 UNION ALL SELECT n + 100 FROM c",
            1264,
        ),
        ("SELECT 'a' UNION ALL SELECT CONCAT(n, 'b') FROM c", 1406),
        ("SELECT n FROM c", 3573),
        ("SELECT n FROM c UNION ALL SELECT 1", 3574),
        ("SELECT 1 UNION ALL SELECT MAX(n) FROM c", 3575),
        (
            "SELECT 1 UNION ALL SELECT c.n + 1 FROM p LEFT JOIN c ON c.n = id",
            3576,
        ),
        ("SELECT 1 UNION ALL SELECT 2 FROM c, c AS d", 3577),
        ("SELECT 1 UNION ALL SELECT (SELECT n FROM c)", 3577),
    ] {
        c.fails(
            &format!("WITH RECURSIVE c (n) AS ({query}) SELECT COUNT(*) FROM c"),
            code,
        )
        .await;
    }

    c.is(
        "SELECT SUM(column_0), MAX(column_1) FROM (VALUES ROW(1, 'a'), ROW(2.5, 'b')) t",
        &["3.5|b"],
    )
    .await;
    c.run("INSERT INTO p (id, v) VALUES ROW(8, 1), ROW(9, 2)")
        .await;
    c.run("INSERT INTO p (id, v) SELECT 10, 1 UNION ALL SELECT 11, 2")
        .await;
    for (query, rows, found) in [
        ("id FROM p ORDER BY v DESC LIMIT 1", "1", "8"),
        ("id FROM p WHERE id > 1 LIMIT 1", "2", "7"),
        ("DISTINCT v FROM p ORDER BY v LIMIT 1", "1", "4"),
        ("id FROM p UNION ALL SELECT 1 LIMIT 1", "1", "9"),
    ] {
        c.is(&format!("SELECT SQL_CALC_FOUND_ROWS {query}"), &[rows])
            .await;
        c.run("SHOW WARNINGS").await;
        c.is("SELECT FOUND_ROWS()", &[found]).await;
    }
}

/// ON DUPLICATE KEY UPDATE with columns of the query, and warnings that stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn values_of_the_query() {
    let server = server("more").await;
    let mut c = client(&server);
    c.run(TABLES).await;
    c.run("CREATE TABLE t (a INT PRIMARY KEY, c INT); INSERT INTO t VALUES (1, 0), (2, 0)")
        .await;
    let add = "INSERT INTO t SELECT id, 1 FROM a ON DUPLICATE KEY UPDATE c = t.c + k + a.n * 2";
    c.run(add).await;
    c.is("SELECT * FROM t", &["1|13", "2|14", "3|1", "4|1"])
        .await;
    // DISTINCT does not see the values that only the change needs.
    let distinct =
        "INSERT INTO t SELECT DISTINCT 1, 2 FROM a WHERE id < 3 ON DUPLICATE KEY UPDATE c = id + 5";
    c.run(distinct).await;
    c.is("SELECT c FROM t WHERE a=1", &["6"]).await;
    c.fails(
        "INSERT INTO t SELECT id, 1 FROM b ON DUPLICATE KEY UPDATE a = c + id + nope",
        1054,
    )
    .await;
    c.fails(
        "INSERT INTO t SELECT id, k c FROM a ON DUPLICATE KEY UPDATE c = id + c + b",
        1054,
    )
    .await;
    let group = "INSERT INTO t SELECT k, 1 FROM a GROUP BY k ON DUPLICATE KEY UPDATE c = a.k";
    c.fails(group, 1054).await;
    c.run("SET @v = 'x'; PREPARE s FROM 'SELECT ? + 1'; EXECUTE s USING @v")
        .await;
    for _ in 0..2 {
        assert_eq!(c.rows("SHOW WARNINGS").await.len(), 1);
    }
    // A unique key tells rows apart where its columns are not NULL.
    c.is(
        "SELECT d FROM b WHERE k > 10 GROUP BY k ORDER BY k",
        &["NULL", "2024-02-29"],
    )
    .await;
    c.fails("SELECT d FROM b WHERE k > 10 OR d IS NULL GROUP BY k", 1055)
        .await;
}

/// UPDATE IGNORE leaves rows out, WITH stands before changes, and errors name the right row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_in_part() {
    let server = server("part").await;
    let mut c = client(&server);
    c.run(
        "CREATE DATABASE p; USE p; CREATE TABLE t (id INT PRIMARY KEY, u INT UNIQUE, v VARCHAR(4))",
    )
    .await;
    c.run("INSERT INTO t VALUES (1, 1, 'a'), (2, 2, 'b'), (3, 3, 'c'), (4, NULL, 'd')")
        .await;
    c.run("UPDATE IGNORE t SET u = u + 1").await;
    c.is(
        "SHOW WARNINGS",
        &[
            "Warning|1062|Duplicate entry '2' for key 't.u'",
            "Warning|1062|Duplicate entry '3' for key 't.u'",
        ],
    )
    .await;
    c.is(
        "SHOW WARNINGS LIMIT 1, 5",
        &["Warning|1062|Duplicate entry '3' for key 't.u'"],
    )
    .await;
    c.run("UPDATE IGNORE t SET id = id + 1 ORDER BY id DESC; UPDATE IGNORE t SET v = 1/0 WHERE id = 5").await;
    c.is(
        "SELECT * FROM t",
        &["2|1|a", "3|2|b", "4|4|c", "5|NULL|NULL"],
    )
    .await;
    c.run("WITH q AS (SELECT 3 x) UPDATE t SET v = 'q' WHERE id = (SELECT x FROM q)")
        .await;
    c.run("WITH q AS (SELECT 2 x) DELETE t FROM t JOIN q ON id = x")
        .await;
    c.is("SELECT id, v FROM t", &["3|q", "4|c", "5|NULL"]).await;

    // A text that comes as it is from another VARCHAR column has its own error.
    c.run("CREATE TABLE s (id INT PRIMARY KEY, v VARCHAR(20)); INSERT INTO s VALUES (1, 'x'), (2, 'longer')").await;
    let cases = [
        ("REPLACE INTO t (id, v) SELECT id, v FROM s", 1265, 2),
        (
            "REPLACE INTO t (id, v) SELECT id, CONCAT(v) FROM s",
            1406,
            2,
        ),
        ("UPDATE t SET v = 'longer' WHERE v = 'c'", 1406, 2),
        (
            "UPDATE t SET v = IF(id = 4, 'longer', '') ORDER BY id DESC",
            1406,
            2,
        ),
        (
            "INSERT INTO t (id) SELECT id + 2 FROM s ON DUPLICATE KEY UPDATE v = s.v",
            1265,
            2,
        ),
    ];
    for (text, code, row) in cases {
        c.fails(text, code).await;
        let all = c.rows("SHOW WARNINGS").await;
        assert!(
            all[0].ends_with(&format!(" at row {row}")),
            "{text}: {all:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queries_in_changes() {
    let server = server("inside").await;
    let mut c = client(&server);
    c.run("CREATE DATABASE i; USE i; CREATE TABLE t (id INT PRIMARY KEY, a INT DEFAULT 7, b INT)")
        .await;
    c.run("CREATE TABLE s (k INT PRIMARY KEY, n INT); INSERT INTO s VALUES (1, 10), (2, 20)")
        .await;
    // Values come from queries that may use the columns before them.
    c.run("INSERT INTO t VALUES (1, (SELECT MAX(n) FROM s), a + 1), (2, DEFAULT(a), (SELECT n FROM s WHERE k = id))")
        .await;
    c.is("SELECT * FROM t", &["1|20|21", "2|7|20"]).await;
    c.run("INSERT INTO t VALUES (2, 0, 1) AS n(x, y, z) ON DUPLICATE KEY UPDATE a = (SELECT n FROM s WHERE k = x), b = a + z")
        .await;
    c.run("UPDATE t SET a = 1, b = (SELECT SUM(n) FROM s WHERE k <= a) WHERE id = 1")
        .await;
    c.is("SELECT * FROM t", &["1|1|10", "2|20|21"]).await;
    c.fails(
        "UPDATE t SET b = (SELECT CAST('2026-01-01' AS DATE) FROM s LIMIT 1)",
        1265,
    )
    .await;
    c.fails("INSERT INTO t VALUES (3, (SELECT MAX(a) FROM t), 1)", 1093)
        .await;
    c.fails("INSERT INTO t VALUES (3, 1, 1) AS n(x, y)", 1353)
        .await;
    c.fails("INSERT INTO t VALUES (3, 1, 1) AS n(x, x, z)", 1060)
        .await;
    c.fails("INSERT INTO t (id) VALUES (DEFAULT(id))", 1364)
        .await;

    c.run("SET sql_safe_updates = 1").await;
    c.fails("UPDATE t SET a = 1", 1175).await;
    c.fails("DELETE FROM t WHERE b > 1", 1175).await;
    c.run(
        "UPDATE t SET a = 1 WHERE b > 1 LIMIT 5; DELETE FROM t WHERE id = 2; DELETE FROM t WHERE 0",
    )
    .await;
    c.is("SELECT COUNT(*) FROM t", &["1"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sets_of_rows() {
    let server = server("sets").await;
    let mut c = client(&server);
    c.run("CREATE DATABASE e; USE e; CREATE TABLE a (v VARCHAR(5), n INT); CREATE TABLE b (v VARCHAR(5), n INT)")
        .await;
    c.run("INSERT INTO a VALUES ('x', 1), ('X', 1), (NULL, 2), ('y', 3), ('y', 3), ('y', 3)")
        .await;
    c.run("INSERT INTO b VALUES ('y', 3), (NULL, 2), ('z', 9)")
        .await;
    let cases: [(&str, &[&str]); 7] = [
        ("TABLE a EXCEPT TABLE b", &["x|1"]),
        (
            "TABLE a EXCEPT ALL TABLE b ORDER BY n",
            &["x|1", "X|1", "y|3", "y|3"],
        ),
        ("TABLE a INTERSECT TABLE b ORDER BY n", &["NULL|2", "y|3"]),
        (
            "TABLE a INTERSECT ALL TABLE b ORDER BY n",
            &["NULL|2", "y|3"],
        ),
        // INTERSECT comes before UNION.
        ("SELECT 1 UNION SELECT 2 INTERSECT SELECT 3", &["1"]),
        ("SELECT 1 EXCEPT SELECT 1 INTERSECT SELECT 1", &[]),
        (
            "VALUES ROW(1), ROW(1) EXCEPT ALL VALUES ROW(1) INTERSECT ALL VALUES ROW(1)",
            &["1"],
        ),
    ];
    for (sql, rows) in cases {
        c.is(sql, rows).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn into_variables() {
    let server = server("into").await;
    let mut c = client(&server);
    c.run("CREATE DATABASE v; USE v; CREATE TABLE t (a INT PRIMARY KEY, b VARCHAR(5)); INSERT INTO t VALUES (1, 'x'), (2, 'y')")
        .await;
    c.run("SELECT a, b INTO @a, @b FROM t WHERE a = 1").await;
    c.is("SELECT ROW_COUNT(), @a, @b", &["1|1|x"]).await;
    c.run("SELECT a FROM t WHERE a = 9 INTO @a").await;
    let none = "Warning|1329|No data - zero rows fetched, selected, or processed";
    c.is("SHOW WARNINGS", &[none]).await;
    c.run("PREPARE s FROM 'SELECT a FROM t WHERE b = ? UNION SELECT 9 LIMIT 1 INTO @c'; SET @y = 'y'; EXECUTE s USING @y")
        .await;
    c.is("SELECT @a, @c", &["1|2"]).await;
    let cases = [
        ("SELECT a FROM t INTO @a", 1172),
        ("SELECT a, b FROM t INTO @a", 1222),
        ("SELECT a INTO x FROM t", 1327),
        ("SELECT a INTO @a FROM t INTO @b", 3953),
        ("SELECT * FROM (SELECT 1 INTO @a) q", 3954),
        ("SELECT 1 INTO @a UNION SELECT 2", 3954),
    ];
    for (sql, code) in cases {
        c.fails(sql, code).await;
    }
}

/// What is wrong with the text of a statement is told when it is prepared.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notes_of_prepare() {
    let server = server("notes").await;
    let mut c = client(&server);
    c.run("PREPARE s FROM 'SELECT !1, 1/0'").await;
    let all = c.rows("SHOW WARNINGS").await;
    assert!(
        all.len() == 1 && all[0].starts_with("Warning|1287|'!' is"),
        "{all:?}"
    );
    c.run("EXECUTE s").await;
    c.is("SHOW WARNINGS", &["Warning|1365|Division by 0"]).await;
    c.run("SELECT !1").await;
    assert_eq!(c.rows("SHOW WARNINGS").await.len(), 1);
}

/// A panic ends the statement and its transaction, and nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn panics() {
    let server = server("panics").await;
    let end = Arc::new(|| panic!("this one is part of the test"));
    let mut a = Client(Session::new(&server, 1 << 20, "root", "localhost", end).unwrap());
    let mut b = client(&server);
    a.run("USE s; CREATE TABLE t (id INT PRIMARY KEY, v INT); INSERT INTO t VALUES (1, 1)")
        .await;
    b.run("USE s; SET innodb_lock_wait_timeout = 5").await;
    for begin in ["BEGIN", "SET autocommit = 0"] {
        a.run(begin).await;
        a.run("UPDATE t SET v = v + 10 WHERE id = 1").await;
        a.fails("KILL 1048576", 1105).await;
        b.run("UPDATE t SET v = v + 1 WHERE id = 1").await;
        a.is(
            "SELECT COUNT(*) FROM information_schema.processlist WHERE info LIKE 'KILL%'",
            &["0"],
        )
        .await;
        a.run("ROLLBACK").await;
    }
    a.is("SELECT v FROM t", &["3"]).await;
    a.fails("KILL 1048576", 1105).await;
    a.is("SELECT v FROM t", &["3"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sleeping() {
    let server = server("sleeping").await;
    let (mut a, mut b) = (client(&server), client(&server));
    a.run("USE s").await;
    b.run("USE s").await;
    a.run("CREATE TABLE t (id INT PRIMARY KEY, a INT)").await;
    a.run("INSERT INTO t VALUES (1, 0), (2, 0), (3, 0)").await;
    let begin = Instant::now();
    a.is(
        "SELECT SLEEP(0.1), TIMESTAMPDIFF(MICROSECOND, NOW(6), SYSDATE(6)) >= 100000",
        &["0|1"],
    )
    .await;
    a.is("SELECT COUNT(*) FROM t WHERE SLEEP(0.1) = 0", &["3"])
        .await;
    a.run("UPDATE t SET a = 1 WHERE SLEEP(0.1) = 0").await;
    assert!(begin.elapsed() >= Duration::from_millis(700));
    a.fails("SELECT SLEEP(-1)", 1210).await;
    a.fails("SELECT SLEEP(NULL)", 1210).await;
    a.is("SELECT /*+ MAX_EXECUTION_TIME(20) */ SLEEP(9), 2", &["1|2"])
        .await;
    a.fails("SELECT /*+ MAX_EXECUTION_TIME(20) */ SLEEP(9) FROM t", 3024)
        .await;

    // Who waits for whom is known from the first transaction of a session on.
    a.run("BEGIN").await;
    a.run("UPDATE t SET a = 2 WHERE id = 1").await;
    let waits = async {
        while server.db.locks().waits().is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let w = &server.db.locks().waits()[0];
        let both = (w.blocking, w.waiting);
        a.run("COMMIT").await;
        both
    };
    let (both, ()) = tokio::join!(waits, b.run("UPDATE t SET a = 3 WHERE id = 1"));
    let id = a.rows("SELECT CONNECTION_ID()").await;
    let other = b.rows("SELECT CONNECTION_ID()").await;
    assert_eq!(
        [both.0.to_string(), both.1.to_string()],
        [&id[0][..], &other[0]]
    );
}

/// The answers are those of MySQL 9.7.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn time_zones() {
    let server = server("zones").await;
    let mut c = client(&server);
    c.run("USE s; SET time_zone='Europe/Berlin'").await;
    c.run(
        "CREATE TABLE z (id INT PRIMARY KEY, ts TIMESTAMP NULL, t3 TIMESTAMP(3) NULL, dt DATETIME, \
         d TIMESTAMP NOT NULL DEFAULT '2026-07-01 12:00:00', KEY (ts)); \
         INSERT INTO z (id, ts, dt) VALUES (1, '2026-10-25 02:30:00', '2026-10-25 02:30:00'), \
         (2, '2026-07-01 00:00:00', '2026-07-01 00:00:00'), (3, NULL, NULL)",
    )
    .await;
    // An hour that there is twice: both moments are found, whether by index or not.
    c.run("SET time_zone='UTC'; INSERT INTO z (id, ts) VALUES (4, '2026-10-25 01:30:00')")
        .await;
    c.is(
        "SELECT id, ts, d, unix_timestamp(ts) FROM z WHERE id <> 3 ORDER BY id",
        &[
            "1|2026-10-25 00:30:00|2026-07-01 10:00:00|1792888200",
            "2|2026-06-30 22:00:00|2026-07-01 10:00:00|1782856800",
            "4|2026-10-25 01:30:00|2026-07-01 10:00:00|1792891800",
        ],
    )
    .await;
    c.run("SET time_zone='Europe/Berlin'").await;
    for hint in ["", "IGNORE INDEX (ts)"] {
        let q = format!("SELECT id FROM z {hint} WHERE ts = '2026-10-25 02:30:00' ORDER BY id");
        c.is(&q, &["1", "4"]).await;
        let q = format!("SELECT id FROM z {hint} WHERE ts > '2026-10-25 02:29:59' ORDER BY id");
        c.is(&q, &["1", "4"]).await;
        let q = format!("SELECT id FROM z {hint} WHERE ts < '2026-10-25 02:30:00' ORDER BY id");
        c.is(&q, &["2"]).await;
    }
    c.is("SELECT id FROM z WHERE ts = dt ORDER BY id", &["1", "2"])
        .await;
    c.is(
        "SELECT min(ts), (SELECT max(ts) FROM z) FROM z",
        &["2026-07-01 00:00:00|2026-10-25 02:30:00"],
    )
    .await;
    // Clocks were set forward at 2:00.
    c.fails(
        "INSERT INTO z (id, ts) VALUES (5, '2026-03-29 02:30:00')",
        1292,
    )
    .await;
    c.run("SET sql_mode=''; INSERT INTO z (id, t3) VALUES (5, '2026-03-29 02:30:00.886')")
        .await;
    c.is(
        "SHOW WARNINGS",
        &["Warning|1299|Invalid TIMESTAMP value in column 't3' at row 1"],
    )
    .await;
    c.is(
        "SELECT t3 FROM z WHERE id = 5",
        &["2026-03-29 03:00:00.886"],
    )
    .await;
    // Changes, and columns that get the values of others.
    c.run("INSERT INTO z (id, ts, dt, t3) VALUES (6, '2026-01-01 00:00:00', ts, dt)")
        .await;
    c.run("UPDATE z SET ts = ts + INTERVAL 1 HOUR, dt = ts WHERE id = 6")
        .await;
    c.run("INSERT INTO z (id) VALUES (6) ON DUPLICATE KEY UPDATE d = ts")
        .await;
    c.is(
        "SELECT ts, dt, t3, d, default(d) FROM z WHERE id = 6",
        &["2026-01-01 01:00:00|2026-01-01 01:00:00|2026-01-01 00:00:00.000|2026-01-01 01:00:00|2026-07-01 12:00:00"],
    )
    .await;
    // Hints of changes too, and the default of a column is a moment.
    c.run("INSERT /*+ SET_VAR(time_zone='+05:00') */ INTO z (id, ts) VALUES (7, '2026-01-01 05:00:00')")
        .await;
    c.run(
        "UPDATE /*+ SET_VAR(time_zone='+05:00') */ z SET t3 = '2026-01-01 05:00:00' WHERE id = 7",
    )
    .await;
    c.run("SET time_zone='+00:00'").await;
    c.is(
        "SELECT ts, t3, d FROM z WHERE id = 7",
        &["2026-01-01 00:00:00|2026-01-01 00:00:00.000|2026-07-01 10:00:00"],
    )
    .await;
    let made = c.rows("SHOW CREATE TABLE z").await.concat();
    assert!(made.contains("DEFAULT '2026-07-01 10:00:00'"), "{made}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zero_dates_and_nulls() {
    let server = server("zeros").await;
    let mut c = client(&server);
    c.run("USE s; CREATE TABLE z (id INT PRIMARY KEY, ts TIMESTAMP NULL, d DATE, a INT NOT NULL DEFAULT 5)")
        .await;
    c.run("SET sql_mode=''; INSERT INTO z (id, ts, d) VALUES (1, 0, '2026-00-01')")
        .await;
    let q = "SELECT date(ts), cast(ts AS DATE), cast(ts AS DATETIME), date(d), timestamp(d) FROM z";
    c.is(
        q,
        &["0000-00-00|0000-00-00|0000-00-00 00:00:00|2026-00-01|2026-00-01 00:00:00"],
    )
    .await;
    c.run("SET sql_mode='NO_ZERO_DATE'").await;
    c.is(q, &["NULL|NULL|NULL|2026-00-01|2026-00-01 00:00:00"])
        .await;
    c.run("SET sql_mode='NO_ZERO_IN_DATE'").await;
    c.is(
        "SELECT date(d), cast(d AS DATE), timestamp(d) FROM z",
        &["NULL|NULL|NULL"],
    )
    .await;
    // NULL for a column without is an error for a single row, and after ON DUPLICATE KEY UPDATE of a query.
    let set = "ON DUPLICATE KEY UPDATE a = nullif(1, 1)";
    c.fails(&format!("INSERT INTO z (id) VALUES (1) {set}"), 1048)
        .await;
    c.fails(&format!("INSERT INTO z (id) SELECT 1 {set}"), 1048)
        .await;
    c.run(&format!("INSERT INTO z (id) VALUES (1), (2) {set}"))
        .await;
    c.is("SELECT id, a FROM z ORDER BY id", &["1|0", "2|5"])
        .await;
}

const VIEWS: &str = "USE s; \
    CREATE TABLE t (a INT PRIMARY KEY, b VARCHAR(20), n INT); \
    CREATE TABLE u (a INT PRIMARY KEY, c INT); \
    INSERT INTO t VALUES (1, 'x', 1), (2, 'y', 2), (3, NULL, 3); \
    INSERT INTO u VALUES (1, 10), (2, 20); \
    CREATE VIEW small AS SELECT a, n FROM t WHERE a < 10 WITH CHECK OPTION; \
    CREATE VIEW above AS SELECT a AS x, n + 1 AS m, n FROM small WHERE a > 1; \
    CREATE VIEW two AS SELECT t.a, t.n, u.c FROM t JOIN u ON t.a = u.a";

/// The texts are those of MySQL 9.7.
#[tokio::test]
async fn views() {
    let server = server("views").await;
    let mut c = client(&server);
    c.run(VIEWS).await;
    let text = "select `small`.`a` AS `x`,(`small`.`n` + 1) AS `m`,`small`.`n` AS `n` from `small` \
        where (`small`.`a` > 1)";
    let rows = c.rows("SHOW CREATE VIEW above").await;
    assert!(
        rows[0].contains(&format!(" VIEW `above` AS {text}|")),
        "{rows:?}"
    );
    c.is("SELECT * FROM above ORDER BY x", &["2|3|2", "3|4|3"])
        .await;
    // A star is what it was when the view was made, and a view can be made of its own names.
    c.run("CREATE VIEW s AS SELECT * FROM two; CREATE OR REPLACE VIEW two AS SELECT 1 AS a")
        .await;
    c.fails("SELECT * FROM s", 1356).await;
    c.fails("DESC s", 1356).await;
    c.fails("CREATE OR REPLACE VIEW s AS SELECT * FROM s", 1146)
        .await;
    c.fails("CREATE VIEW s AS SELECT 1", 1050).await;
    c.fails("CREATE OR REPLACE VIEW t AS SELECT 1", 1347).await;
    c.fails("DROP TABLE s", 1051).await;
    c.fails("DROP VIEW t", 1347).await;
    c.fails("CREATE VIEW w AS SELECT 1 AS a, 2 AS a", 1060)
        .await;
    c.fails("CREATE VIEW w AS SELECT @a", 1351).await;
    c.fails(
        "CREATE VIEW w AS SELECT DISTINCT a FROM t WITH CHECK OPTION",
        1368,
    )
    .await;
    c.run("DROP VIEW s, two; DROP VIEW IF EXISTS s").await;
    // Another session reads all definitions anew.
    client(&server)
        .is("SELECT x FROM s.above ORDER BY 1", &["2", "3"])
        .await;
}

#[tokio::test]
async fn changes_through_views() {
    let server = server("through").await;
    let mut c = client(&server);
    c.run(VIEWS).await;
    c.run("INSERT INTO small VALUES (4, 4); UPDATE above SET n = m WHERE x = 4; DELETE FROM above WHERE m = 4")
        .await;
    c.is("SELECT a, n FROM t", &["1|1", "2|2", "4|5"]).await;
    // The condition of a view below counts although the one above has no CHECK OPTION.
    c.fails("UPDATE above SET x = 20 WHERE x = 2", 1369).await;
    c.fails("INSERT INTO small VALUES (5, 1), (10, 1)", 1369)
        .await;
    c.run("INSERT IGNORE INTO small VALUES (5, 1), (10, 1)")
        .await;
    c.is(
        "SHOW WARNINGS",
        &["Warning|1369|CHECK OPTION failed 's.small'"],
    )
    .await;
    c.fails("INSERT INTO above (x, n) VALUES (6, 1)", 1471)
        .await;
    c.fails("UPDATE above SET m = 1", 1348).await;
    c.run(
        "UPDATE two SET n = 7 WHERE c = 20; UPDATE two SET c = 21 WHERE a = 2; \
        INSERT INTO two (a, n) VALUES (8, 8)",
    )
    .await;
    c.is("SELECT * FROM two", &["1|1|10", "2|7|21"]).await;
    c.fails("UPDATE two SET n = 1, c = 1", 1393).await;
    c.fails("INSERT INTO two VALUES (1, 2, 3)", 1394).await;
    c.fails("DELETE FROM two", 1395).await;
    c.run(
        "CREATE VIEW g AS SELECT n, COUNT(*) c FROM t GROUP BY n; \
        CREATE VIEW mine AS SELECT a, n FROM t WHERE n IN (SELECT a FROM u) WITH CHECK OPTION",
    )
    .await;
    c.fails("UPDATE g SET n = 1", 1288).await;
    c.fails("DELETE FROM g", 1288).await;
    c.fails("INSERT INTO g VALUES (1, 1)", 1471).await;
    c.fails("UPDATE mine SET n = 3 WHERE a = 1", 1369).await;
    c.run("UPDATE mine SET n = 2 WHERE a = 1; INSERT INTO mine VALUES (9, 1)")
        .await;
    c.fails("UPDATE small SET n = (SELECT MAX(n) FROM t)", 1443)
        .await;
    c.fails("UPDATE small SET n = (SELECT MAX(n) FROM small)", 1093)
        .await;
    // A join with a view whose rows can be missing, and values of a prepared statement.
    c.run("UPDATE u LEFT JOIN small ON u.a = small.a SET small.n = 70 WHERE u.a = 1")
        .await;
    c.run("INSERT INTO small VALUES (2, 0) ON DUPLICATE KEY UPDATE n = 71")
        .await;
    c.fails(
        "INSERT INTO small VALUES (2, 0) ON DUPLICATE KEY UPDATE a = 71",
        1369,
    )
    .await;
    let rows = ["1|70", "2|71", "4|5", "5|1", "8|8", "9|1"];
    c.is("SELECT a, n FROM t", &rows).await;
}

/// Accounts of their own for a test, as sessions that have logged in.
async fn signed_in(server: &Arc<Server>, user: &str) -> Client {
    let mut c = client(server);
    let name = AccountName {
        user: user.into(),
        host: "%".into(),
    };
    let catalog = server.db.catalog().await.unwrap();
    c.0.sign_in(name, &catalog, false).unwrap();
    c
}

#[tokio::test]
async fn privileges() {
    let server = server("privileges").await;
    let mut root = client(&server);
    root.run(
        "DROP USER IF EXISTS u, w; DROP ROLE IF EXISTS r; CREATE TABLE s.t (a INT PRIMARY KEY, b \
         INT, c INT); INSERT INTO s.t VALUES (1, 2, 3); CREATE TABLE s.o (a INT PRIMARY KEY); \
         CREATE USER u IDENTIFIED BY 'one', w; CREATE ROLE r",
    )
    .await;
    let mut u = signed_in(&server, "u").await;
    for (sql, code) in [
        ("SELECT 1 FROM s.t", 1142),
        ("SELECT * FROM s.nothing", 1142),
        ("SELECT (SELECT MAX(a) FROM s.t)", 1142),
        ("INSERT INTO s.t VALUES (5, 5, 5)", 1142),
        ("UPDATE s.t SET a = 1", 1142),
        ("DELETE FROM s.t", 1142),
        ("DROP TABLE s.t", 1142),
        ("USE s", 1044),
        ("DROP DATABASE s", 1044),
        ("CREATE USER x", 1227),
        ("SET GLOBAL max_connections = 5", 1227),
        ("SELECT * FROM mysql.user", 1142),
    ] {
        u.fails(sql, code).await;
    }
    u.is("SHOW DATABASES", &["information_schema"]).await;

    // Columns.
    root.run("GRANT SELECT (a, b), INSERT (a), UPDATE (b) ON s.t TO u")
        .await;
    u.is("SELECT a, b FROM s.t", &["1|2"]).await;
    u.is("SELECT COUNT(*) FROM s.t", &["1"]).await;
    for sql in [
        "SELECT c FROM s.t",
        "SELECT a FROM s.t WHERE c = 3",
        "SELECT a FROM s.t ORDER BY c",
        "SELECT MAX(c) FROM s.t",
        "INSERT INTO s.t (a, b) VALUES (7, 7)",
        "INSERT INTO s.t (a) VALUES (1) ON DUPLICATE KEY UPDATE c = 1",
        "UPDATE s.t SET b = c",
        "UPDATE s.t SET c = 1",
    ] {
        u.fails(sql, 1143).await;
    }
    u.fails("SELECT * FROM s.t", 1142).await;
    u.run("INSERT INTO s.t (a) VALUES (7); UPDATE s.t SET b = 9 WHERE a = 7")
        .await;
    let sql = "SELECT column_name FROM information_schema.columns WHERE table_schema = 's'";
    u.is(sql, &["a", "b"]).await;

    // A plan that is kept is not for somebody who may not use it.
    let same = "SELECT b FROM s.t WHERE a = 1";
    root.is(same, &["2"]).await;
    u.is(same, &["2"]).await;
    let mut w = signed_in(&server, "w").await;
    w.fails(same, 1142).await;
    root.run("REVOKE SELECT (a, b) ON s.t FROM u").await;
    u.fails(same, 1142).await;

    // Roles.
    root.run("GRANT SELECT ON s.* TO r; GRANT r TO w").await;
    w.fails(same, 1142).await;
    w.run("SET ROLE r").await;
    w.is(same, &["2"]).await;
    w.is("SELECT CURRENT_ROLE()", &["`r`@`%`"]).await;
    w.is(
        "SHOW GRANTS",
        &[
            "GRANT USAGE ON *.* TO `w`@`%`",
            "GRANT SELECT ON `s`.* TO `w`@`%`",
            "GRANT `r`@`%` TO `w`@`%`",
        ],
    )
    .await;
    w.fails("GRANT SELECT ON s.* TO u", 1044).await;
    w.run("SET ROLE NONE").await;
    w.fails(same, 1142).await;
    root.run("DROP USER u").await;
    u.fails("SELECT a FROM s.o", 1142).await;
}

#[tokio::test]
async fn passwords() {
    let server = server("passwords").await;
    let mut root = client(&server);
    root.run("DROP USER IF EXISTS u; CREATE USER u IDENTIFIED BY 'a secret'")
        .await;
    let shown = root.rows("SHOW CREATE USER u").await.concat();
    assert!(
        shown.contains("caching_sha2_password") && !shown.contains("a secret"),
        "{shown}"
    );
    // What it shows makes the same account.
    root.run("SET print_identified_with_as_hex = ON").await;
    let text = root.rows("SHOW CREATE USER u").await.concat();
    root.run("DROP USER u").await;
    root.run(&text).await;
    root.run("SET print_identified_with_as_hex = OFF").await;
    root.is("SHOW CREATE USER u", &[&shown]).await;

    let catalog = server.db.catalog().await.unwrap();
    let name = AccountName {
        user: "u".into(),
        host: "%".into(),
    };
    let mut u = client(&server);
    u.0.sign_in(name, &catalog, true).unwrap();
    u.fails("SELECT 1", 1820).await;
    u.fails("ALTER USER root IDENTIFIED BY 'x'", 1820).await;
    u.run("ALTER USER USER() IDENTIFIED BY 'another'").await;
    u.is("SELECT 1", &["1"]).await;
}

#[tokio::test]
async fn read_only_once() {
    let server = server("once").await;
    let mut c = client(&server);
    c.run("USE s; CREATE TABLE t (a INT); SET TRANSACTION READ ONLY")
        .await;
    // Only a statement that reads a table and succeeds ends it.
    c.fails("INSERT INTO t VALUES (1)", 1792).await;
    c.fails("SELECT nosuch FROM t", 1054).await;
    c.is("SELECT 1", &["1"]).await;
    c.fails("INSERT INTO t VALUES (1)", 1792).await;
    c.is("SELECT COUNT(*) FROM t", &["0"]).await;
    c.run("INSERT INTO t VALUES (1); SET SESSION TRANSACTION READ ONLY")
        .await;
    c.fails("INSERT INTO t VALUES (2)", 1792).await;
    c.run("SET SESSION TRANSACTION READ WRITE; INSERT INTO t VALUES (3)")
        .await;
}

#[tokio::test]
async fn sessions_of_an_account() {
    let server = server("most").await;
    let mut root = client(&server);
    root.run("DROP USER IF EXISTS one, two; CREATE USER one WITH MAX_USER_CONNECTIONS 1; CREATE USER two")
        .await;
    let catalog = server.db.catalog().await.unwrap();
    let enter = |user| {
        let mut c = client(&server);
        let done = c.0.sign_in(AccountName::parse(user), &catalog, false);
        done.map(|()| c).map_err(|e| sent(&e).code)
    };
    let mut a = enter("one").unwrap();
    a.is("SELECT @@max_user_connections", &["1"]).await;
    a.0.reset().await.unwrap();
    a.is("SELECT @@max_user_connections", &["1"]).await;
    assert_eq!(enter("one").err(), Some(1226));
    root.run("SET GLOBAL max_user_connections = 2").await;
    let two = (enter("two").unwrap(), enter("two").unwrap());
    assert_eq!(enter("two").err(), Some(1203));
    drop(two);
    enter("two").unwrap();
    root.run("SET GLOBAL max_user_connections = DEFAULT").await;
}

/// What is shown is not always what others compute with. The answers are those of the servers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn digits_of_quotients() {
    let server = server("digits").await;
    let mut c = client(&server);
    c.run("USE s; CREATE TABLE q (a INT, d DECIMAL(10,2), k INT); INSERT INTO q VALUES (1, 1.1, 1), (2, 2.2, 1), (4, 4.5, 1)")
        .await;
    let averages = "SELECT avg(a), avg(a)*3, avg(a)=2.3333, coalesce(avg(a),0)*3, if(1,avg(a),0)*3, \
         avg(a)/3, avg(a)*1e0, cast(avg(a) AS DECIMAL(12,10)), (SELECT avg(a) FROM q)*3, sum(a/3)*3, \
         round(avg(a),8) FROM q";
    let quotients = "SELECT 1/3*3, 1/3=0.3333, abs(1/3)*3, (3*7)-if(0,10.00,1), coalesce(1,2.0000000)/3, \
         if(0,10.00,1), coalesce(1,2.0000000), round(1.5,8)";
    c.is(averages, &["2.3333|7.0000|0|6.9999|7.0000|0.77777778|2.3333333333333335|2.3333333330|7.0000|6.9999|2.3333"])
        .await;
    c.is(
        quotients,
        &["0.9999|1|0.9999|20.00|0.33333333300|1|1.0000000|1.5"],
    )
    .await;
    c.run("SET div_precision_increment=2").await;
    c.is(
        "SELECT 1/3, avg(a), avg(a)*3, avg(d), 1e0/4 FROM q",
        &["0.33|2.33|7.00|2.6000|0.25"],
    )
    .await;
    c.is(
        "SELECT /*+ SET_VAR(div_precision_increment=0) */ 2/3, 1.5/7, avg(a) FROM q",
        &["0|0.2|2"],
    )
    .await;
    c.run("SET div_precision_increment=30; CREATE TABLE r AS SELECT 1/3 x, avg(a) y FROM q")
        .await;
    c.is("SELECT x FROM r", &["0.333333333333333333333333333333"])
        .await;
    c.run("SET GLOBAL fundb_compatibility='mysql8.0'").await;
    let mut c = client(&server);
    c.run("USE s").await;
    c.is(averages, &["2.3333|7.0000|0|7.0000|7.0000|0.77777778|2.3333333333333335|2.3333333330|7.0000|7.0000|2.3333"])
        .await;
    c.is(
        quotients,
        &["1.0000|0|1.0000|20.00|0.33333333300|1|1.0000000|1.5"],
    )
    .await;
    c.run("SET GLOBAL fundb_compatibility='mariadb'").await;
    let mut c = client(&server);
    c.run("USE s").await;
    c.is(averages, &["2.3333|7.0000|1|7.0000|7.0000|0.77777778|2.3333333333333335|2.3333333330|7.0000|7.0000|2.33333333"])
        .await;
    c.is(
        quotients,
        &["1.0000|1|1.0000|20.00|0.33333333300|1.00|1.0000000|1.50000000"],
    )
    .await;
    c.run("SET GLOBAL fundb_compatibility=DEFAULT").await;
}

/// Runs the books of a server until the end of the test.
fn with_books(server: &Arc<Server>) {
    let server = server.clone();
    tokio::spawn(async move { server.keep_books(std::future::pending()).await });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_of_accounts() {
    let one = server("limits").await;
    let two = serving(one.db.beside(None));
    with_books(&one);
    with_books(&two);
    let mut root = client(&one);
    root.run(
        "DROP USER IF EXISTS u; CREATE USER u WITH MAX_USER_CONNECTIONS 2; GRANT ALL ON s.* TO u; \
         CREATE TABLE s.t (a INT PRIMARY KEY)",
    )
    .await;
    let a = signed_in(&one, "u").await;
    let mut b = signed_in(&two, "u").await;
    let refused = async |server: &Arc<Server>| {
        let catalog = server.db.catalog().await.unwrap();
        let e = client(server)
            .0
            .sign_in(AccountName::parse("u"), &catalog, false)
            .unwrap_err();
        assert_eq!(sent(&e).code, 1226);
    };
    tokio::time::sleep(Duration::from_secs(11)).await; // until both have told the other
    refused(&one).await;
    refused(&two).await;
    drop(a);
    let _a = signed_in(&one, "u").await;
    root.is(
        "SELECT max_user_connections, connections, max_request_units FROM \
         information_schema.fundb_accounts WHERE user = 'u'",
        &["2|2|NULL"],
    )
    .await;

    // A transaction that writes is a unit, and what was used before the limit is free.
    root.run("ALTER USER u REQUEST_UNITS 20 BURST_REQUEST_UNITS 20 BURST_SECONDS 1")
        .await;
    b.run("SELECT a FROM s.t").await; // the other server learns of it
    tokio::time::sleep(Duration::from_millis(500)).await;
    let begin = Instant::now();
    for i in 0..80 {
        b.run(&format!("INSERT INTO s.t VALUES ({i})")).await;
    }
    let time = begin.elapsed().as_secs_f64();
    assert!((2.5..8.0).contains(&time), "{time} seconds for 80 rows");
    // Nobody waits any more once the limit is gone.
    root.run("ALTER USER u REQUEST_UNITS 0").await;
    let begin = Instant::now();
    for i in 80..160 {
        b.run(&format!("INSERT INTO s.t VALUES ({i})")).await;
    }
    assert!(begin.elapsed() < Duration::from_secs(3));
    tokio::time::sleep(Duration::from_secs(6)).await;
    for table in ["fundb_accounts", "fundb_account_usage"] {
        let sql = format!(
            "SELECT SUM(write_transactions), SUM(statements) >= 161, \
             SUM(throttled_milliseconds) > 2000, SUM(request_units) >= 160 FROM \
             information_schema.{table} WHERE user = 'u'"
        );
        root.is(&sql, &["160|1|1|1"]).await;
    }
    // Others only see their own.
    b.is("SELECT user FROM information_schema.fundb_accounts", &["u"])
        .await;
}
