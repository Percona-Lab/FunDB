//! Servers that share their locks by asking each other.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::locks::{Hold, SharedLocks, Stop, Who};
use fundb_store::peers::Peers;
use fundb_store::{Database, Failure, LockMode};
use sql::{Random, Session, create, database, error_text, show_rows};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

struct Servers(Vec<(Database, Arc<Peers>)>);

impl Servers {
    async fn new(name: &str, n: usize) -> Servers {
        let one = database(name);
        create(&one, "t", "(id INT PRIMARY KEY, v INT)")
            .await
            .unwrap();
        let rows: Vec<String> = (1..=50).map(|i| format!("({i}, 0)")).collect();
        let sql = format!("INSERT INTO t VALUES {}", rows.join(","));
        Session::new(&one).ok(&sql).await;
        let mut all = vec![];
        for _ in 0..n {
            let db = one.beside(None);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let peers = db.join(listener, &address).await.unwrap();
            all.push((db, peers));
        }
        let s = Servers(all);
        s.know(n).await;
        s
    }

    /// Waits until all know so many.
    async fn know(&self, n: usize) {
        let begin = Instant::now();
        while self.0.iter().any(|(_, p)| p.count() != n) {
            assert!(begin.elapsed() < Duration::from_secs(20));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn session(&self, n: usize) -> Session {
        Session::new(&self.0[n % self.0.len()].0).with_mode(LockMode::Pessimistic)
    }
}

/// Nobody has a lock any more, soon.
async fn free(s: &Servers) {
    let begin = Instant::now();
    while s.0.iter().any(|(db, _)| !db.locks().is_empty()) {
        assert!(begin.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Wherever the locks are, exactly one of a circle has to give up, soon.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_of_a_circle_gives_up() {
    let servers = Servers::new("circles", 3).await;
    let mut r = Random::new(1);
    for round in 0..60 {
        let n = 2 + round % 4;
        let share = round % 3 == 2;
        let first = r.below(40);
        let mut all = vec![];
        for i in 0..n {
            let mut s = servers.session(r.below(3));
            s.ok("START TRANSACTION").await;
            let id = first + i;
            s.ok(&match share {
                true => format!("SELECT v FROM t WHERE id IN ({id}, 50) LOCK IN SHARE MODE"),
                false => format!("UPDATE t SET v=v+1 WHERE id={id}"),
            })
            .await;
            all.push(s);
        }
        let begin = Instant::now();
        let tasks: Vec<_> = (all.into_iter().enumerate())
            .map(|(i, mut s)| {
                let id = first + (i + 1) % n;
                tokio::spawn(async move {
                    let done = s.run(&format!("UPDATE t SET v=v+1 WHERE id={id}")).await;
                    match done {
                        Ok(_) => s.run("COMMIT").await.map(|_| ()),
                        Err(e) => {
                            s.rollback();
                            Err(e)
                        }
                    }
                })
            })
            .collect();
        let mut failed = vec![];
        for t in tasks {
            if let Err(e) = t.await.unwrap() {
                failed.push(error_text(&e));
            }
        }
        let took = begin.elapsed();
        assert_eq!(failed, ["1213"], "{round}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
    free(&servers).await;
}

/// Whoever waits for a row goes on with what its last owner has committed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_wait_for_each_other() {
    let servers = Arc::new(Servers::new("transfers", 3).await);
    let add = async |sessions: usize, of: usize| {
        let tasks: Vec<_> = (0..sessions)
            .map(|i| {
                let servers = servers.clone();
                tokio::spawn(async move {
                    let mut s = servers.session(i % of);
                    let mut failed = 0;
                    for j in 0..40 {
                        let id = 1 + (i + j) % 5;
                        s.ok("START TRANSACTION").await;
                        let done = async {
                            s.run(&format!("UPDATE t SET v=v+1 WHERE id={id}")).await?;
                            s.run("UPDATE t SET v=v+1 WHERE id=6").await?;
                            s.run("COMMIT").await
                        };
                        if let Err(e) = done.await {
                            // There is no circle if all servers agree who has which lock.
                            let agree = servers.0.iter().all(|(_, p)| p.lost() == 0);
                            assert!(!agree || !matches!(e, Failure::Deadlock), "{i} {j}");
                            assert_eq!(error_text(&e), "1213");
                            s.rollback();
                            failed += 1;
                        }
                    }
                    failed
                })
            })
            .collect();
        let mut failed = 0;
        for t in tasks {
            failed += t.await.unwrap();
        }
        failed
    };
    let failed = add(12, 3).await;
    println!("{failed} of 480 failed");
    // Without locks most fail. A few do if a server does not get on for some seconds.
    assert!(
        failed <= 24,
        "{failed} of 480 failed although they can wait"
    );
    free(&servers).await;

    // One of them goes away while its locks are in use.
    let gone = servers.0[2].1.clone();
    let begin = Instant::now();
    let (more, ()) = tokio::join!(add(12, 2), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        gone.vanish();
    });
    println!("{more} of 480 failed, {:?}", begin.elapsed());
    assert!(begin.elapsed() < Duration::from_secs(40));
    assert!(more <= 120, "{more} of 480 failed after a server had gone");
    let mut s = servers.session(0);
    let sum = s.rows("SELECT v FROM t WHERE id=6").await;
    assert_eq!(show_rows(&sum), (960 - failed - more).to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_end() {
    let servers = Servers::new("ends", 3).await;
    for id in 1..=12 {
        let (mut a, mut b) = (servers.session(0), servers.session(1));
        let sql = format!("SELECT v FROM t WHERE id={id} FOR UPDATE");
        a.ok("START TRANSACTION").await;
        a.ok(&sql).await;
        b.ok("START TRANSACTION").await;
        let text = |r: Result<sql::Answer, _>| error_text(&r.unwrap_err());
        assert_eq!(text(b.run(&format!("{sql} NOWAIT")).await), "3572");
        assert!(b.rows(&format!("{sql} SKIP LOCKED")).await.is_empty());
        b.rollback();
        b.settings.lock_wait = Duration::from_millis(50);
        b.ok("START TRANSACTION").await;
        assert_eq!(text(b.run(&sql).await), "1205");
        b.rollback();
        b.settings.lock_wait = Duration::from_secs(20);
        b.ok("START TRANSACTION").await;
        let stop = b.settings.stop.clone();
        let task = tokio::spawn(async move {
            let done = b.run(&sql).await;
            (b, done, sql)
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        stop.stop();
        let (mut b, done, sql) = task.await.unwrap();
        assert_eq!(text(done), "1317");
        stop.reset();
        // Somebody who waits in vain is in nobody's way.
        a.ok(&format!("UPDATE t SET v=7 WHERE id={id}")).await;
        a.ok("COMMIT").await;
        b.rollback();
        assert_eq!(show_rows(&b.rows(&sql).await), "7");
        b.rollback();
        free(&servers).await;
    }
}

/// Questions that are withdrawn at any moment leave nothing behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_left() {
    let servers = Arc::new(Servers::new("left", 3).await);
    let tasks: Vec<_> = (0..12u64)
        .map(|i| {
            let servers = servers.clone();
            tokio::spawn(async move {
                let peers = servers.0[i as usize % 3].1.clone();
                let mut r = Random::new(i);
                for n in 0..400 {
                    let id = (i + 1) << 40 | n;
                    let who = Who { id, session: i };
                    let stop = Stop::default();
                    for _ in 0..3 {
                        let names: Vec<u64> = (0..1 + r.below(4))
                            .map(|_| (r.below(12) as u64) << 40)
                            .collect();
                        let how = [Hold::Alone, Hold::Shared][r.below(2)];
                        let until = Instant::now() + Duration::from_millis(r.below(20) as u64);
                        let wait = (r.below(4) > 0).then_some(until);
                        let got = peers.acquire(who, &names, how, wait, &stop);
                        let _ = match r.below(2) {
                            0 => got.await.is_ok(),
                            _ => {
                                let time = Duration::from_micros(r.below(3000) as u64);
                                tokio::time::timeout(time, got).await.is_ok()
                            }
                        };
                    }
                    peers.release(id, n as i64);
                }
            })
        })
        .collect();
    for t in tasks {
        t.await.unwrap();
    }
    free(&servers).await;
}
