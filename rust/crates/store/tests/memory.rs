//! Memory over many rounds of all that can happen, in a program of its own.

#[path = "../../fdb/tests/common/counting.rs"]
mod counting;
#[path = "common/sql.rs"]
mod sql;

use counting::{Counting, LIVE, LIVE_BYTES, resident};
use fundb_store::catalog::{self, IndexState};
use fundb_store::{Access, LockMode, ReadOptions};
use sql::{Random, Session, create, database};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const TABLE: &str = "(id INT PRIMARY KEY, v INT, u VARCHAR(30), b TEXT, KEY (v), UNIQUE KEY (u))";

/// Statements that succeed and fail, transactions that are given up in all ways.
async fn round(s: &mut Session, r: &mut Random, name: &str) {
    for _ in 0..30 {
        let id = r.below(200);
        let long = "b".repeat([0, 10, 3000, 60_000][r.below(4)]);
        let all = [
            format!("REPLACE INTO {name} VALUES ({id}, {id}, 'u{id}', '{long}')"),
            format!("INSERT INTO {name} VALUES ({id}, 1, 'u{}', 'x')", id + 1),
            format!("UPDATE {name} SET v=v+1 WHERE v<{id}"),
            format!("SELECT * FROM {name} WHERE v={id} FOR UPDATE"),
            format!("SELECT * FROM {name} ORDER BY id LIMIT 7"),
            format!("DELETE FROM {name} WHERE id={id}"),
        ];
        match r.below(12) {
            0 => drop(s.run("START TRANSACTION").await),
            1 => drop(s.run("COMMIT").await),
            2 => s.rollback(),
            3 => drop(s.run("SAVEPOINT x").await),
            4 if s.open => drop(s.run("ROLLBACK TO x").await),
            5 => *s = Session::new(&s.db), // with whatever it has under way
            6 => {
                // A scan that nobody finishes, and reads that nobody waits for.
                let mut t = s.db.begin().await.unwrap();
                let c = t.catalog().await.unwrap();
                let table = c.table("s", name).unwrap();
                let access = Access::of_index(table, 0, &[0, 3], &c.packing);
                let o = ReadOptions::default();
                let all = [(0, access.all(0))];
                let mut scan = t.scan(&access, all, &o).await.unwrap();
                let some = scan.next_batch(&mut t).await.unwrap();
                if id % 2 == 0 {
                    drop(t);
                }
                drop((scan, some));
            }
            7 => {
                // A statement that is given up while it waits.
                let short = Duration::from_micros(200 * r.below(10) as u64);
                _ = tokio::time::timeout(short, s.run(&all[r.below(6)])).await;
                *s = Session::new(&s.db);
            }
            _ => drop(s.run(&all[r.below(6)]).await),
        }
    }
    s.rollback();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rounds() {
    let db = database("memory");
    let names = ["a", "b"];
    for n in names {
        create(&db, n, TABLE).await.unwrap();
    }
    let mut seen = vec![];
    let rounds: usize = std::env::var("ROUNDS").map_or(12, |n| n.parse().unwrap());
    for i in 0..rounds {
        let mut tasks = vec![];
        for k in 0..6 {
            let db = db.clone();
            tasks.push(tokio::spawn(async move {
                let mut s = Session::new(&db);
                s.settings.lock_wait = Duration::from_millis(50);
                if k == 5 {
                    s.settings.lock_mode = LockMode::Optimistic;
                }
                let mut r = Random::new((i * 10 + k) as u64);
                for _ in 0..8 {
                    round(&mut s, &mut r, names[k % 2]).await;
                }
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        for n in 0..20 {
            create(&db, "extra", TABLE).await.unwrap();
            let t = ("s", "extra");
            db.create_index(t, |_| {
                Ok(catalog::Index {
                    name: format!("i{n}"),
                    columns: vec![1],
                    prefixes: vec![0],
                    state: IndexState::Public,
                    ..Default::default()
                })
            })
            .await
            .unwrap();
            db.drop_tables(&[t], false).await.unwrap();
        }
        assert_eq!(db.noted(), 0);
        assert!(db.locks().is_empty() && db.locks().waits().is_empty());
        // What was given up ends a little later.
        for _ in 0..200 {
            if db.meter().results() == 0 && db.meter().kept() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((db.meter().results(), db.meter().kept()), (0, 0));
        seen.push((LIVE.load(Relaxed), LIVE_BYTES.load(Relaxed), resident()));
    }
    for (n, bytes, resident) in &seen {
        println!("{n} allocations, {} kB, {} MB", bytes >> 10, resident >> 20);
    }
    let (first, last) = (seen[rounds / 3], seen[rounds - 1]);
    assert!(last.0 < first.0 + 500 && last.1 < first.1 + (1 << 20));
    assert!(last.2 < first.2 + (30 << 20));
}
