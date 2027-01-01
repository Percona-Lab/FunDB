//! Locks on names for several servers.

#[path = "common/sql.rs"]
mod sql;

use fundb_store::ddl::Requester;
use fundb_store::{Database, Failure, Stop};
use sql::{create, database};
use std::time::{Duration, Instant};

fn session(db: &Database, number: u64) -> (Database, Stop) {
    let stop = Stop::default();
    let r = Requester {
        session: number,
        stop: stop.clone(),
        ..Default::default()
    };
    (db.for_session(r), stop)
}

const LONG: Option<Duration> = Some(Duration::from_secs(20));
const NOW: Option<Duration> = Some(Duration::ZERO);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn names_are_locked_for_all_servers() {
    let db = database("names");
    create(&db, "t", "(id INT PRIMARY KEY)").await.unwrap();
    let other = db.beside(None);
    let ((a, _), (b, stop)) = (session(&db, 7), session(&other, 8));
    assert!(a.lock_name("n", NOW).await.unwrap());
    assert!(a.lock_name("n", NOW).await.unwrap());
    assert!(!b.lock_name("n", NOW).await.unwrap());
    let begin = Instant::now();
    let short = Some(Duration::from_millis(300));
    assert!(!b.lock_name("n", short).await.unwrap());
    assert!(begin.elapsed() >= Duration::from_millis(300));
    assert_eq!(b.name_owner("n").await.unwrap(), Some(7));
    assert_eq!(b.unlock_name("n").await.unwrap(), Some(false));
    assert_eq!(a.unlock_name("n").await.unwrap(), Some(true));
    assert_eq!(b.name_owner("n").await.unwrap(), Some(7));

    // Whoever waits has it soon after the other gives it up.
    let b2 = b.clone();
    let waits = tokio::spawn(async move { b2.lock_name("n", None).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!waits.is_finished());
    assert_eq!(a.unlock_name("n").await.unwrap(), Some(true));
    let begin = Instant::now();
    assert!(waits.await.unwrap().unwrap());
    assert!(begin.elapsed() < Duration::from_secs(1));
    assert_eq!(a.unlock_name("n").await.unwrap(), Some(false));

    // It lasts as long as its owner.
    tokio::time::sleep(Duration::from_secs(13)).await;
    a.sweep_names().await.unwrap();
    assert_eq!(a.name_owner("n").await.unwrap(), Some(8));
    assert!(b.lock_name("m", NOW).await.unwrap());
    assert!(b.lock_name("m", NOW).await.unwrap());
    assert_eq!(b.unlock_names().await.unwrap(), 3);
    assert_eq!(a.unlock_name("n").await.unwrap(), None);

    // KILL ends the wait.
    assert!(a.lock_name("n", NOW).await.unwrap());
    let waits = tokio::spawn(async move { b.lock_name("n", None).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    stop.stop();
    let done = waits.await.unwrap();
    assert!(matches!(done, Err(Failure::Interrupted)));
}

/// In a circle the last one gives up, wherever the others are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_of_a_circle_gives_up() {
    let db = database("circles");
    create(&db, "t", "(id INT PRIMARY KEY)").await.unwrap();
    for n in 2..6 {
        let server = |i: usize| [db.clone(), db.beside(None)][i % 2].clone();
        let all: Vec<_> = (0..n).map(|i| session(&server(i), i as u64).0).collect();
        for (i, s) in all.iter().enumerate() {
            assert!(s.lock_name(&format!("c{i}"), NOW).await.unwrap());
        }
        let tasks: Vec<_> = (all.iter().cloned().enumerate())
            .map(|(i, s)| {
                tokio::spawn(async move {
                    let done = s.lock_name(&format!("c{}", (i + 1) % n), LONG).await;
                    s.unlock_names().await.unwrap();
                    done
                })
            })
            .collect();
        let begin = Instant::now();
        let mut failed = 0;
        for t in tasks {
            match t.await.unwrap() {
                Ok(got) => assert!(got),
                Err(e) => {
                    assert!(matches!(e, Failure::Deadlock));
                    failed += 1;
                }
            }
        }
        assert_eq!(failed, 1);
        println!("{n}: {:?}", begin.elapsed());
        assert!(begin.elapsed() < Duration::from_secs(5));
    }
}

/// The locks of a server that is gone end by themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_goes() {
    let db = database("gone");
    create(&db, "t", "(id INT PRIMARY KEY)").await.unwrap();
    let gone = tokio::runtime::Runtime::new().unwrap();
    let theirs = session(&db.beside(None), 1).0;
    let lock = gone.spawn(async move { theirs.lock_name("n", NOW).await });
    assert!(lock.await.unwrap().unwrap());
    gone.shutdown_background();
    let mine = session(&db, 2).0;
    assert!(mine.lock_name("n", LONG).await.unwrap());
}
