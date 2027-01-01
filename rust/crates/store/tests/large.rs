//! Transactions that are larger than FoundationDB allows.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::catalog::{IndexState, Schema};
use fundb_store::house::Housekeeper;
use fundb_store::{Database, Failure, Level};
use sql::{Answer, Random, Session, check, definition, error_text, servers, show_rows};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::time::sleep;

const ROWS: usize = 3000;

/// Two servers of an instance where transactions with more than 200 KB commit in steps.
async fn large_servers(name: &str) -> Vec<Database> {
    fundb_store::txn::LARGEST.store(200_000, Relaxed);
    let all = servers(name, 2);
    all[0].create_schema("s", &Schema::default()).await.unwrap();
    all[0]
        .change_long(|l| (l.on, l.large) = (true, true))
        .await
        .unwrap();
    // Until then there is not enough history.
    sleep(Duration::from_millis(5300)).await;
    let def = "(id INT PRIMARY KEY, k INT, u INT, note TEXT, KEY (k), UNIQUE (u))";
    let def = definition(def);
    all[0]
        .create_table(("s", "a"), &def, 1, false)
        .await
        .unwrap();
    all
}

fn session(db: &Database) -> Session {
    let mut s = Session::new(db);
    s.settings.long = true;
    s
}

/// Inserts rows in one transaction, and returns how it ends.
async fn fill(s: &mut Session, from: usize, to: usize) -> Result<(), Failure> {
    s.begin().await?;
    for i in (from..to).step_by(100) {
        let row = |i| format!("({i}, {}, {i}, '{}')", i % 50, "n".repeat(200));
        let rows: Vec<String> = (i..to.min(i + 100)).map(row).collect();
        s.run(&format!("INSERT INTO a VALUES {}", rows.join(",")))
            .await?;
    }
    s.commit().await
}

async fn count(s: &mut Session) -> String {
    s.rows("SELECT id FROM a").await.len().to_string()
}

/// Waits until all changes are where they belong.
async fn moved(db: &Database) {
    let begin = Instant::now();
    while db.large_keys().await.unwrap() > 0 {
        assert!(begin.elapsed() < Duration::from_secs(60), "they stay");
        sleep(Duration::from_millis(20)).await;
    }
    assert!(db.catalog().await.is_ok());
    assert_eq!(db.large_state().moving, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn they_commit() {
    let all = large_servers("large").await;
    let (mut a, mut b, mut old) = (session(&all[0]), session(&all[1]), session(&all[1]));
    fill(&mut a, 0, ROWS).await.unwrap();
    assert_eq!(all[0].large_state().commits, 1);
    // Whether the changes have moved yet makes no difference.
    assert_eq!(count(&mut b).await, ROWS.to_string());
    b.ok("UPDATE a SET note='b' WHERE id=7").await;
    b.ok("DELETE FROM a WHERE id=8").await;
    check(&all[1], "a").await;
    moved(&all[0]).await;
    check(&all[0], "a").await;
    let one = "SELECT note FROM a WHERE id=7";
    assert_eq!(show_rows(&a.rows(one).await), "b");

    // An older snapshot sees nothing of the next one.
    old.ok("START TRANSACTION").await;
    let before = show_rows(&old.rows("SELECT * FROM a ORDER BY id").await);
    a.ok("START TRANSACTION").await;
    a.ok("SAVEPOINT x").await;
    a.ok("UPDATE a SET note='x', k=k+1").await;
    a.ok("ROLLBACK TO x").await;
    a.ok("UPDATE a SET note=CONCAT(note, 'y'), k=k+1000, u=u+10000")
        .await;
    a.ok("DELETE FROM a WHERE id>=2990").await;
    let own = show_rows(&a.rows("SELECT * FROM a ORDER BY id").await);
    a.commit().await.unwrap();
    for _ in 0..2 {
        let now = show_rows(&old.rows("SELECT * FROM a ORDER BY id").await);
        assert!(before == now, "the snapshot changes");
        let now = show_rows(&b.rows("SELECT * FROM a ORDER BY id").await);
        assert!(own == now, "others see something else");
        let k = "SELECT id FROM a WHERE k>=1000 ORDER BY id";
        assert_eq!(b.rows(k).await.len(), 2989);
        moved(&all[1]).await;
    }
    old.rollback();
    check(&all[0], "a").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn they_conflict() {
    let all = large_servers("conflicts").await;
    let (mut a, mut b) = (session(&all[0]), session(&all[1]));
    fill(&mut a, 0, ROWS).await.unwrap();
    let all_rows = "UPDATE a SET note=CONCAT(note, 'y')";
    // Optimistic ones, as others could not write the rows otherwise.
    a.settings.lock_mode = fundb_store::LockMode::Optimistic;
    for (other, fails) in [
        ("UPDATE a SET k=k+1 WHERE id=77", true),
        ("INSERT INTO a VALUES (1000000, 1, 1000000, 'b')", true),
        ("SELECT * FROM a WHERE id=3", false),
    ] {
        a.ok("START TRANSACTION").await;
        a.ok(all_rows).await;
        b.ok(other).await;
        let done = a.commit().await;
        let error = done.as_ref().err().map(error_text);
        assert_eq!(error.as_deref(), fails.then_some("1213"), "{other}");
    }
    // The other way round.
    b.settings.lock_mode = fundb_store::LockMode::Optimistic;
    b.ok("START TRANSACTION").await;
    b.ok("UPDATE a SET k=k+1 WHERE id=5").await;
    a.ok(all_rows).await;
    assert_eq!(error_text(&b.commit().await.unwrap_err()), "1213");
    // There can be a limit.
    all[0].change_long(|l| l.max_large = 500_000).await.unwrap();
    let e = a.run("UPDATE a SET note=CONCAT(note, 'zz')").await;
    assert!(matches!(e, Err(Failure::TooLarge)), "{e:?}");
    all[0].change_long(|l| l.max_large = 0).await.unwrap();
    // The definition changes while they move.
    a.ok(all_rows).await;
    let build = Instant::now();
    all[1].drop_index(("s", "a"), "k").await.unwrap();
    assert!(build.elapsed() < Duration::from_secs(20));
    check(&all[1], "a").await;
}

/// A server can end at any point.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn servers_are_lost() {
    let all = large_servers("lost").await;
    let (mut a, mut b) = (session(&all[0]), session(&all[1]));
    let mut house = Housekeeper::new(&all[1]).with_silence(Duration::from_secs(3));
    let mut rows = 0;
    for at in ["staged", "marked", "open", "moving"] {
        all[0].fail_large(Some(at), 0);
        let done = fill(&mut a, rows, rows + 1000).await;
        let committed = ["open", "moving"].contains(&at);
        assert_eq!(done.is_ok(), committed, "{at}: {done:?}");
        rows += if committed { 1000 } else { 0 };
        let begin = Instant::now();
        if at != "marked" {
            assert_eq!(count(&mut b).await, rows.to_string(), "{at}");
            b.ok("INSERT INTO a VALUES (100000, 1, 100000, '')").await;
            b.ok("DELETE FROM a WHERE id=100000").await;
        }
        while all[1].large_keys().await.unwrap() > 0 {
            house.look().await.unwrap();
            sleep(Duration::from_millis(100)).await;
            assert!(begin.elapsed() < Duration::from_secs(60), "{at}");
        }
        b.ok("INSERT INTO a VALUES (100000, 1, 100000, '')").await;
        b.ok("DELETE FROM a WHERE id=100000").await;
        assert_eq!(count(&mut b).await, rows.to_string(), "{at}");
        check(&all[1], "a").await;
    }
}

/// Large and small transactions of both servers move amounts about, whose sum stays the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn among_others() {
    let var = |name: &str| std::env::var(name).ok().map(|s| s.parse::<u64>().unwrap());
    let seed = var("SEED").unwrap_or(1);
    let time = Duration::from_secs(var("FUNDB_TEST_SECONDS").unwrap_or(10));
    println!("SEED={seed}");
    let all = large_servers("others").await;
    fill(&mut session(&all[0]), 0, ROWS).await.unwrap();
    let sum = |s: &[sql::Row]| -> i64 { s.iter().map(|r| r[0].get().as_int()).sum() };
    let total = sum(&session(&all[0]).rows("SELECT k FROM a").await);
    let over = Arc::new(AtomicBool::new(false));
    let mut tasks = vec![];
    for i in 0..6u64 {
        let (mut s, over) = (session(&all[i as usize % 2]), over.clone());
        let large = i < 2;
        tasks.push(tokio::spawn(async move {
            let mut r = Random::new(seed * 10 + i);
            let mut counts = [0, 0];
            while !over.load(Relaxed) {
                let (x, y) = (r.below(ROWS), r.below(ROWS));
                let n = r.below(9);
                let end = x + if large { 900 } else { 2 };
                // These rows get more and as many others less.
                let list = [
                    format!(
                        "UPDATE a SET k=k+{n}, note=CONCAT('{i}', note) WHERE id>={x} AND id<{end}"
                    ),
                    format!("SELECT id FROM a WHERE id>={x} AND id<{end} FOR UPDATE"),
                ];
                s.ok("START TRANSACTION").await;
                let mut done = s.run(&list[0]).await;
                if let Ok(Answer::Changed(rows)) = done {
                    let less = format!("UPDATE a SET k=k-{} WHERE id={y}", n * rows);
                    done = s.run(&less).await;
                    if r.below(5) == 0 && done.is_ok() {
                        done = s.run(&list[1]).await;
                    }
                }
                let done = match done {
                    Ok(_) => s.commit().await,
                    Err(e) => Err(e),
                };
                if let Err(e) = &done {
                    let e = error_text(e);
                    assert!(["1205", "1213", "1412"].contains(&&e[..]), "{e}");
                    s.rollback();
                }
                counts[usize::from(done.is_err())] += 1;
            }
            counts
        }));
    }
    let (mut now, mut old) = (session(&all[0]), session(&all[1]));
    let (begin, mut looks) = (Instant::now(), 0);
    while begin.elapsed() < time {
        old.level = Level::RepeatableRead;
        old.ok("START TRANSACTION").await;
        let first = show_rows(&old.rows("SELECT id, k, note FROM a ORDER BY id").await);
        for _ in 0..8 {
            assert_eq!(sum(&now.rows("SELECT k FROM a WHERE id>=0").await), total);
            let by_index = now.rows("SELECT k FROM a WHERE k>=-100000000 ORDER BY k");
            assert_eq!(sum(&by_index.await), total, "the index");
            looks += 1;
        }
        let again = show_rows(&old.rows("SELECT id, k, note FROM a ORDER BY id").await);
        assert!(first == again, "the snapshot changes");
        old.rollback();
    }
    over.store(true, Relaxed);
    let mut counts = vec![];
    for t in tasks {
        counts.push(t.await.unwrap());
    }
    let state = [&all[0], &all[1]].map(|db| db.large_state());
    println!("transactions {counts:?}, large {state:?}, {looks} looks");
    assert!(state[0].commits > 2 && state[1].commits > 1);
    moved(&all[0]).await;
    check(&all[0], "a").await;
    assert_eq!(sum(&now.rows("SELECT k FROM a").await), total);
    let c = all[0].catalog().await.unwrap();
    let t = c.table("s", "a").unwrap();
    assert!(t.def.indexes.iter().all(|i| i.state == IndexState::Public));
}
