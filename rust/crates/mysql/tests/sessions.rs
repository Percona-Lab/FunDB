//! Statements of sessions, with their results, errors and warnings. They need a FoundationDB, which
//! FDB_CLUSTER_FILE names.

use fundb_engine::Error;
use fundb_mysql::error::sent;
use fundb_mysql::session::{Limits, Server, Session};
use fundb_store::{Database, Options};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

struct Client(Session);

async fn server(name: &str) -> Arc<Server> {
    let db = Database::open(Options {
        keyspace: format!("sessions-{name}"),
        ..Options::default()
    });
    let server = serving(db.await.unwrap());
    let mut c = client(&server);
    c.run("DROP DATABASE IF EXISTS s; CREATE DATABASE s").await;
    server
}

fn serving(db: Database) -> Arc<Server> {
    let limits = Limits {
        memory: 1 << 30,
        session_memory: 64 << 20,
        trees: 4 << 20,
        plans: 4 << 20,
    };
    Arc::new(Server::new(db, limits))
}

fn client(server: &Arc<Server>) -> Client {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Relaxed);
    Client(Session::new(server, id, "root", "localhost", Arc::new(|| {})).unwrap())
}

impl Client {
    /// The rows as text, with `|` between the values.
    async fn try_rows(&mut self, sql: &str) -> Result<Vec<String>, Error> {
        let kept = self.0.ask(sql).await?;
        let text = |v: &fundb_store::OwnedValue| {
            let mut s = vec![];
            v.get().write_text(&mut s);
            String::from_utf8_lossy(&s).into_owned()
        };
        let row = |r: &Vec<_>| r.iter().map(text).collect::<Vec<_>>().join("|");
        Ok(kept.rows.iter().map(row).collect())
    }

    async fn rows(&mut self, sql: &str) -> Vec<String> {
        let rows = self.try_rows(sql).await;
        rows.unwrap_or_else(|e| panic!("{sql}: {}", sent(&e).message))
    }

    async fn run(&mut self, sql: &str) {
        for s in sql.split(';') {
            self.rows(s).await;
        }
    }

    async fn is(&mut self, sql: &str, rows: &[&str]) {
        assert_eq!(self.rows(sql).await, rows, "{sql}");
    }

    async fn fails(&mut self, sql: &str, code: u16) {
        match self.try_rows(sql).await {
            Ok(rows) => panic!("{sql}: {rows:?}"),
            Err(e) => assert_eq!(sent(&e).code, code, "{sql}: {}", sent(&e).message),
        }
    }
}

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
    c.fails("SELECT id, ROW_NUMBER() OVER () FROM a", 1235)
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
