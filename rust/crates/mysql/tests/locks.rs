//! LOCK TABLES and GET_LOCK. The answers are those of MySQL 9.7.

use fundb_mysql::error::sent;
use fundb_mysql::session::{Limits, Server, Session};
use fundb_store::{Database, Options};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

async fn server(name: &str) -> Arc<Server> {
    let db = Database::open(Options {
        keyspace: format!("locks-{name}"),
        ..Options::default()
    });
    let limits = Limits {
        plugin: None,
        memory: 1 << 30,
        session_memory: 64 << 20,
        trees: 4 << 20,
        plans: 4 << 20,
    };
    Arc::new(Server::new(db.await.unwrap(), limits))
}

fn session(server: &Arc<Server>) -> Session {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Relaxed);
    Session::new(server, id, "root", "localhost", Arc::new(|| {})).unwrap()
}

/// The values of all rows, or the number of the error.
async fn ask(s: &mut Session, sql: &str) -> String {
    let mut out = String::new();
    for q in sql.split(';') {
        let kept = match s.ask(q).await {
            Ok(k) => k,
            Err(e) => return sent(&e).code.to_string(),
        };
        out.clear();
        for v in kept.rows.iter().flatten() {
            let mut text = vec![];
            v.get().write_text(&mut text);
            out += &format!("{} ", String::from_utf8_lossy(&text));
        }
    }
    out.trim_end().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tables() {
    let server = server("tables").await;
    let (mut a, mut b) = (session(&server), session(&server));
    for s in ["DROP DATABASE IF EXISTS s", "CREATE DATABASE s"] {
        ask(&mut a, s).await;
    }
    let make = "USE s; DROP TABLE IF EXISTS c, d, a, b; CREATE TABLE a (id INT PRIMARY KEY, v INT); \
                CREATE TABLE b LIKE a; INSERT INTO a VALUES (1, 1)";
    for (sql, write, read) in [
        ("SELECT * FROM b", "1100", "1100"),
        ("INSERT INTO b VALUES (1, 1)", "1100", "1100"),
        ("INSERT INTO a VALUES (2, 2)", "", "1099"),
        ("SELECT id FROM a", "1", "1"),
        ("SELECT * FROM a x", "1100", "1100"),
        ("SELECT * FROM (SELECT 1) x", "1", "1"),
        ("LOCK TABLES b READ; SELECT * FROM b", "", ""),
        ("CREATE TABLE c (id INT)", "1100", "1100"),
        ("CREATE TABLE a (id INT)", "1050", "1050"),
        ("CREATE TABLE IF NOT EXISTS a (id INT)", "", ""),
        ("DROP TABLE b", "1100", "1100"),
        ("DROP TABLE nope", "1100", "1100"),
        ("DROP TABLE a; SELECT * FROM b", "", "1099"),
        ("TRUNCATE a", "", "1099"),
        ("CREATE INDEX i ON a (v); SELECT id FROM a", "1", "1099"),
        ("CREATE INDEX i ON b (v)", "1100", "1100"),
        ("RENAME TABLE a TO d; SELECT id FROM d", "1", "1099"),
        ("START TRANSACTION; SELECT COUNT(*) FROM b", "0", "0"),
        ("COMMIT; SELECT * FROM b", "1100", "1100"),
        ("ROLLBACK; SELECT * FROM b", "1100", "1100"),
        ("CREATE DATABASE q", "1192", "1192"),
        ("DROP DATABASE s", "1192", "1192"),
        ("UNLOCK TABLES; SELECT COUNT(*) FROM b", "0", "0"),
    ] {
        for (how, expected) in [("WRITE", write), ("READ", read)] {
            assert_eq!(ask(&mut a, "UNLOCK TABLES").await, "");
            assert_eq!(ask(&mut a, make).await, "");
            let lock = format!("LOCK TABLES a {how}");
            assert_eq!(ask(&mut a, &lock).await, "");
            assert_eq!(ask(&mut a, sql).await, expected, "{how}: {sql}");
        }
    }
    ask(&mut a, "UNLOCK TABLES").await;
    ask(&mut a, make).await;
    assert_eq!(ask(&mut a, "LOCK TABLES a READ, a WRITE").await, "1066");
    assert_eq!(ask(&mut a, "LOCK TABLES a READ, nope WRITE").await, "1146");
    assert_eq!(ask(&mut a, "SELECT COUNT(*) FROM b").await, "0");

    // The tables that a view reads are locked with it.
    ask(&mut b, "USE s; SET lock_wait_timeout = 1").await;
    ask(&mut a, "CREATE VIEW v AS SELECT v FROM a").await;
    assert_eq!(ask(&mut a, "LOCK TABLES v READ").await, "");
    for (sql, expected) in [
        ("SELECT * FROM v", "1"),
        ("SELECT * FROM v q", "1"),
        ("SELECT id FROM a", "1"),
        ("SELECT * FROM a x", "1100"),
        ("INSERT INTO a VALUES (2, 2)", "1099"),
        ("DROP TABLE a", "1099"),
        ("DROP VIEW v", "1192"),
    ] {
        assert_eq!(ask(&mut a, sql).await, expected, "{sql}");
    }
    assert_eq!(ask(&mut b, "SELECT * FROM v").await, "1");
    assert_eq!(ask(&mut b, "UPDATE a SET v = 2").await, "1205");
    ask(&mut a, "UNLOCK TABLES; DROP VIEW v").await;

    // The same statement is a plan that is kept, before and after.
    ask(&mut a, "LOCK TABLES b WRITE").await;
    assert_eq!(ask(&mut a, "SELECT COUNT(*) FROM b").await, "0");
    ask(&mut a, "LOCK TABLES a WRITE").await;
    assert_eq!(ask(&mut a, "SELECT COUNT(*) FROM b").await, "1100");
    // Others wait, and the end of the session ends its locks.
    assert_eq!(ask(&mut b, "SELECT id FROM a").await, "1205");
    assert_eq!(ask(&mut b, "DROP TABLE a").await, "1205");
    ask(&mut b, "SET lock_wait_timeout = 20").await;
    let task = tokio::spawn(async move { ask(&mut b, "SELECT id FROM a").await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!task.is_finished());
    drop(a);
    assert_eq!(task.await.unwrap(), "1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn names() {
    let server = server("names").await;
    let (mut a, mut b) = (session(&server), session(&server));
    for (sql, expected) in [
        (
            "SELECT GET_LOCK('x', NULL), GET_LOCK('y', '1.5'), GET_LOCK('z', -0.4), RELEASE_ALL_LOCKS()",
            "1 1 1 3",
        ),
        ("SELECT GET_LOCK(NULL, 1)", "3057"),
        ("SELECT GET_LOCK('', 1)", "3057"),
        ("SELECT GET_LOCK(REPEAT('a', 65), 1)", "4163"),
        (
            "SELECT GET_LOCK(REPEAT('é', 64), 1), RELEASE_ALL_LOCKS()",
            "1 1",
        ),
        ("SELECT RELEASE_LOCK(NULL)", "3057"),
        ("SELECT IS_FREE_LOCK(REPEAT('a', 65))", "4163"),
        (
            "SELECT IS_USED_LOCK('q'), IS_FREE_LOCK('q'), RELEASE_LOCK('q'), RELEASE_ALL_LOCKS()",
            "NULL 1 NULL 0",
        ),
        ("SELECT GET_LOCK('N', 0), GET_LOCK('n', 0)", "1 1"),
        ("SELECT IS_USED_LOCK('n') = CONNECTION_ID()", "1"),
    ] {
        assert_eq!(ask(&mut a, sql).await, expected, "{sql}");
    }
    assert_eq!(ask(&mut b, "SELECT GET_LOCK('n', 0)").await, "0");
    assert_eq!(ask(&mut b, "SELECT RELEASE_LOCK('n')").await, "0");
    assert_eq!(ask(&mut b, "SELECT GET_LOCK('m', 0)").await, "1");
    let task = tokio::spawn(async move {
        let got = ask(&mut b, "SELECT GET_LOCK('n', 20)").await;
        (b, got)
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ask(&mut a, "SELECT GET_LOCK('m', 20)").await, "3058");
    drop(a);
    let (mut b, got) = task.await.unwrap();
    assert_eq!(got, "1");
    assert_eq!(ask(&mut b, "SELECT RELEASE_ALL_LOCKS()").await, "2");
}
