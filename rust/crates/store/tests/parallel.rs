//! One statement whose rows are read by several tasks.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::parallel::Ranges;
use fundb_store::{Access, Catalog, Failure, ReadOptions, Txn};
use std::sync::Arc;

async fn read(t: &mut Txn, access: &Access, ranges: Ranges) -> Result<Vec<Row>, Failure> {
    let mut rows = vec![];
    let mut scan = t.scan(access, ranges, &ReadOptions::default()).await?;
    while let Some(b) = scan.next_batch(t).await? {
        rows.extend(rows_of(&b, access)?);
    }
    Ok(rows)
}

/// Reads a table by its rows or by an index, all at once and in pieces by several tasks. Both
/// have to be the same.
async fn compare(t: &mut Txn, c: &Catalog, index: Option<usize>, least: i64) -> usize {
    let table = c.table("s", "t").unwrap();
    let every: Vec<usize> = (0..table.def.columns.len()).collect();
    let access = Arc::new(match index {
        Some(ix) => Access::of_index(table, ix, &every, &c.packing),
        None => Access::of_rows(table, &every, &c.packing),
    });
    let ranges: Ranges = (0..table.parts.len()).map(|p| (p, access.all(p))).collect();
    let whole = read(t, &access, ranges.clone()).await.unwrap();
    let pieces = Arc::new(t.divide(ranges, least, 12).await.unwrap());
    let n = pieces.len();
    assert!(n <= 12);
    let mut readers = t.readers(2, &[table]).await.unwrap();
    // One is given up in the middle, and others come later.
    let mut late = t.readers(2, &[table]).await.unwrap();
    let mut gone = late.pop().unwrap();
    let o = ReadOptions::default();
    let mut scan = gone.scan(&access, pieces[0].clone(), &o).await.unwrap();
    _ = tokio::time::timeout(Default::default(), scan.next_batch(&mut gone)).await;
    drop((scan, gone));
    readers.extend(late);
    let mut tasks = vec![];
    for (i, mut r) in readers.into_iter().enumerate() {
        let (pieces, access) = (pieces.clone(), access.clone());
        tasks.push(tokio::spawn(async move {
            let mut found = vec![];
            for p in (i..pieces.len()).step_by(3) {
                let rows = read(&mut r, &access, pieces[p].clone()).await.unwrap();
                found.push((p, rows));
            }
            (r, found)
        }));
    }
    let (mut all, before) = (vec![], t.work.rows);
    for task in tasks {
        let (r, found) = task.await.unwrap();
        t.take_back(r);
        all.extend(found);
    }
    assert_eq!(t.work.rows - before, whole.len() as u64);
    all.sort_by_key(|(p, _)| *p);
    let most = all.iter().map(|(_, r)| r.len()).max().unwrap();
    let all: Vec<Row> = all.into_iter().flat_map(|(_, r)| r).collect();
    assert_eq!(show_rows(&all), show_rows(&whole));
    // The sizes that FoundationDB tells for small indexes are far off at times.
    assert!(
        index.is_some() || n < 4 || most * 2 < whole.len(),
        "{most} of {}",
        whole.len()
    );
    n
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn pieces_have_the_same_rows() {
    pieces("").await;
    pieces(" PARTITION BY HASH (id) PARTITIONS 3").await;
}

async fn pieces(partitions: &str) {
    let db = database("pieces");
    let (mut a, mut b) = (Session::new(&db), Session::new(&db));
    let columns = "(id INT PRIMARY KEY, v INT NOT NULL, c VARCHAR(300), KEY (v))";
    a.ok(&format!("CREATE TABLE t {columns}{partitions}")).await;
    let pad = "x".repeat(250);
    // The places to divide at come from a sample of the keys, of which an index needs many.
    for i in 0..40 {
        let row = |j: i32| format!("({},{},'{pad}')", i * 500 + j, (i * 500 + j) * 7919 % 5003);
        let rows: Vec<String> = (0..500).map(row).collect();
        a.ok(&format!("INSERT INTO t VALUES {}", rows.join(",")))
            .await;
    }
    let c = db.catalog().await.unwrap();
    a.begin().await.unwrap();
    assert_eq!(a.rows("SELECT v FROM t WHERE id=7").await.len(), 1);
    let t = a.txn().await.unwrap();
    assert!(compare(t, &c, None, 100_000).await > 8);
    assert!(compare(t, &c, Some(0), 2_000).await > 1);
    // It is not worth it.
    assert_eq!(compare(t, &c, None, 10_000_000).await, 1);
    // With own changes, which are beside those of others that the snapshot does not have.
    a.ok("UPDATE t SET v=0-1 WHERE id=77").await;
    a.ok("DELETE FROM t WHERE id=4000").await;
    let t = a.txn().await.unwrap();
    compare(t, &c, None, 100_000).await;
    compare(t, &c, Some(0), 2_000).await;
    b.ok("UPDATE t SET v=0-2 WHERE id=78").await;
    b.ok("DELETE FROM t WHERE id=4001").await;
    a.ok("UPDATE t SET v=v-5 WHERE id=78").await;
    let t = a.txn().await.unwrap();
    compare(t, &c, None, 100_000).await;
    compare(t, &c, Some(0), 2_000).await;
    let seen = a
        .rows("SELECT v FROM t WHERE id IN (77,78) ORDER BY id")
        .await;
    assert_eq!(show_rows(&seen), "-1; -7");
    assert_eq!(a.rows("SELECT v FROM t WHERE id=4001").await.len(), 1);
    a.commit().await.unwrap();
    assert_eq!(a.rows("SELECT v FROM t").await.len(), 19_998);
    check(&db, "t").await;
}
