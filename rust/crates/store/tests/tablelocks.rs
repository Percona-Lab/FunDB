//! LOCK TABLES.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::catalog;
use fundb_store::ddl::Requester;
use fundb_store::house::Housekeeper;
use fundb_store::{Database, Failure};
use sql::{Session, create, database, error_text, show_rows};
use std::time::Duration;
use tokio::task::JoinHandle;

const T: (&str, &str) = ("s", "t");

/// A session, and the instance for its changes of definitions.
struct Client {
    s: Session,
    db: Database,
}

fn client(db: &Database, number: u64) -> Client {
    let mut s = Session::new(db);
    s.settings.session = number;
    s.settings.table_wait = Duration::from_secs(20);
    let r = Requester {
        session: number,
        patience: Duration::from_secs(20),
        ..Default::default()
    };
    let db = db.for_session(r);
    Client { s, db }
}

async fn tables(name: &str) -> Database {
    let db = database(name);
    for t in ["t", "u"] {
        create(&db, t, "(id INT PRIMARY KEY, v INT)").await.unwrap();
        let sql = format!("INSERT INTO {t} VALUES (1, 1), (2, 2)");
        Session::new(&db).ok(&sql).await;
    }
    db
}

fn later(mut c: Client, sql: &'static str) -> JoinHandle<Client> {
    tokio::spawn(async move {
        c.s.ok(sql).await;
        c
    })
}

async fn still_waits<T>(t: &JoinHandle<T>) {
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!t.is_finished());
}

async fn soon<T>(t: JoinHandle<T>) -> T {
    let done = tokio::time::timeout(Duration::from_secs(10), t).await;
    done.expect("it still waits").unwrap()
}

async fn locks(db: &Database) -> usize {
    let c = db.catalog().await.unwrap();
    let all = c.schemas.values().flat_map(|s| s.tables.values());
    all.map(|t| t.def.locks.len()).sum()
}

/// The locks count for the sessions of all servers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn others_wait() {
    let db = tables("locks").await;
    let other = db.beside(None);
    let (mut a, b, c) = (client(&db, 1), client(&db, 2), client(&other, 1));
    a.db.lock_tables(&[(T, true)]).await.unwrap();
    a.s.ok("UPDATE t SET v=5 WHERE id=1").await;
    let read = later(b, "SELECT v FROM t WHERE id=1");
    let write = later(c, "UPDATE t SET v=v+1 WHERE id=1");
    still_waits(&read).await;
    still_waits(&write).await;
    // Another table is free.
    client(&db, 3).s.ok("UPDATE u SET v=0 WHERE id=1").await;
    a.s.ok("UPDATE t SET v=6 WHERE id=1").await;
    a.db.unlock_tables().await.unwrap();
    let (mut b, c) = (soon(read).await, soon(write).await);
    assert_eq!(
        show_rows(&b.s.rows("SELECT v FROM t WHERE id=1").await),
        "7"
    );

    // All read, nobody writes.
    a.db.lock_tables(&[(T, false)]).await.unwrap();
    b.db.lock_tables(&[(T, false), (("s", "u"), true)])
        .await
        .unwrap();
    assert_eq!(
        show_rows(&b.s.rows("SELECT v FROM t WHERE id=1").await),
        "7"
    );
    let write = later(c, "UPDATE t SET v=v+1 WHERE id=1");
    still_waits(&write).await;
    a.db.unlock_tables().await.unwrap();
    still_waits(&write).await;
    // New locks take the place of the old ones.
    b.db.lock_tables(&[(("s", "u"), true)]).await.unwrap();
    soon(write).await;
    b.db.unlock_tables().await.unwrap();
    assert_eq!(locks(&db).await, 0);
}

/// Transactions that have used the table before cannot go against a new lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transactions_before_a_lock() {
    let db = tables("before").await;
    let (a, mut b, mut c) = (client(&db, 1), client(&db, 2), client(&db, 3));
    b.s.ok("START TRANSACTION").await;
    b.s.ok("UPDATE t SET v=8 WHERE id=1").await;
    c.s.ok("START TRANSACTION").await;
    c.s.ok("UPDATE u SET v=8 WHERE id=1").await;
    a.db.lock_tables(&[(T, true)]).await.unwrap();
    assert_eq!(error_text(&b.s.run("COMMIT").await.unwrap_err()), "1213");
    c.s.ok("COMMIT").await;
    b.s.settings.table_wait = Duration::from_millis(100);
    let e = b.s.run("SELECT v FROM t WHERE id=1").await.unwrap_err();
    assert_eq!(error_text(&e), "1205");
    b.s.settings.stop.stop();
    let e = b.s.run("SELECT v FROM t WHERE id=1").await.unwrap_err();
    assert_eq!(error_text(&e), "1317");
    a.db.unlock_tables().await.unwrap();
}

/// Tools replace a table by a copy like this: while the table is locked, others begin to rename
/// it, which is done before anybody writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_replaces_a_table() {
    let db = tables("copy").await;
    let other = db.beside(None);
    for round in 0..10 {
        create(&db, "old", "(id INT PRIMARY KEY)").await.unwrap();
        let (a, b) = (client(&db, 1), client(&other, 2));
        a.db.lock_tables(&[(T, true), (("s", "old"), true)])
            .await
            .unwrap();
        let writes: Vec<_> = (0..6)
            .map(|i| {
                let c = client([&db, &other][i % 2], 10 + i as u64);
                later(c, "INSERT INTO t VALUES (3, 3)")
            })
            .map(|w| tokio::spawn(async move { w.await.is_ok() }))
            .collect();
        let rename = tokio::spawn(async move {
            let names = [(T, ("s", "old")), (("s", "u"), T)];
            b.db.rename_tables(&names).await
        });
        still_waits(&rename).await;
        a.db.drop_tables(&[("s", "old")], false).await.unwrap();
        a.db.unlock_tables().await.unwrap();
        soon(rename).await.unwrap();
        let mut done = 0;
        for w in writes {
            done += soon(w).await as usize;
        }
        assert_eq!(done, 1, "{round}");
        let mut s = Session::new(&db);
        assert_eq!(show_rows(&s.rows("SELECT id FROM old").await), "1; 2");
        assert_eq!(show_rows(&s.rows("SELECT id FROM t").await), "1; 2; 3");
        assert_eq!(locks(&db).await, 0);
        db.drop_tables(&[T], false).await.unwrap();
        let names = [(("s", "old"), T)];
        db.rename_tables(&names).await.unwrap();
        create(&db, "u", "(id INT PRIMARY KEY, v INT)")
            .await
            .unwrap();
        s.ok("INSERT INTO u VALUES (1, 1), (2, 2)").await;
    }
}

/// Changes wait, and leave nothing when they give up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_give_up() {
    let db = tables("up").await;
    let (mut a, mut b) = (client(&db, 1), client(&db, 2));
    a.db.lock_tables(&[(T, false)]).await.unwrap();
    b.db = db.for_session(Requester {
        session: 2,
        patience: Duration::from_millis(300),
        ..Default::default()
    });
    let add = |t: &mut catalog::Table| {
        t.comment = "new".into();
        Ok(())
    };
    let e = b.db.alter_table(T, add).await.unwrap_err();
    assert!(matches!(e, Failure::LockTimeout));
    let gone = tokio::time::timeout(Duration::from_millis(100), b.db.drop_tables(&[T], false));
    assert!(gone.await.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(locks(&db).await, 1);
    // Others read on.
    b.s.ok("SELECT v FROM t WHERE id=1").await;
    a.db.unlock_tables().await.unwrap();
    b.db.alter_table(T, add).await.unwrap();
    // The session itself changes what it has locked, and keeps the lock.
    a.db.lock_tables(&[(T, true)]).await.unwrap();
    let index = |_: &catalog::Table| {
        Ok(catalog::Index {
            name: "v".into(),
            columns: [1].into(),
            prefixes: [0].into(),
            ..Default::default()
        })
    };
    a.db.create_index(T, index).await.unwrap();
    a.db.truncate_table(T).await.unwrap();
    a.s.ok("INSERT INTO t VALUES (1, 1)").await;
    assert_eq!(locks(&db).await, 1);
    a.db.unlock_tables().await.unwrap();
}

/// The locks of a server that is gone do not stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_goes() {
    let db = tables("goes").await;
    let gone = tokio::runtime::Runtime::new().unwrap();
    let other = db.beside(None);
    let theirs = client(&other, 1);
    let lock = gone.spawn(async move { theirs.db.lock_tables(&[(T, true)]).await });
    lock.await.unwrap().unwrap();
    let mine = client(&db, 1);
    mine.db.lock_tables(&[(("s", "u"), true)]).await.unwrap();
    let mut h = Housekeeper::new(&db).with_silence(Duration::from_secs(7));
    for _ in 0..9 {
        h.look().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(locks(&db).await, 2);
    gone.shutdown_background();
    for _ in 0..12 {
        h.look().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(locks(&db).await, 1);
    client(&db, 2).s.ok("UPDATE t SET v=0 WHERE id=1").await;
}
