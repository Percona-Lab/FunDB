//! How long a server takes to know a change of definitions if there are many tables. It needs a
//! cluster. TABLES is how many there are.

use fundb_fdb as fdb;
use fundb_store::catalog::{self, ColumnType, IndexState};
use fundb_store::{Database, Options};
use std::time::{Duration, Instant};

fn definition() -> catalog::Table {
    let columns = (1..=12).map(|id| catalog::Column {
        id,
        name: format!("column_{id}"),
        kind: [ColumnType::Int, ColumnType::Varchar][id as usize % 2],
        length: 100,
        not_null: true,
        ..Default::default()
    });
    let indexes = (1..4).map(|i| catalog::Index {
        name: format!("index_{i}"),
        columns: vec![i, i + 1],
        prefixes: vec![0, 0],
        state: IndexState::Public,
        ..Default::default()
    });
    catalog::Table {
        columns: columns.collect(),
        primary_key: vec![1],
        indexes: indexes.collect(),
        ..Default::default()
    }
}

async fn time(name: &str, db: &Database) {
    let begun = Instant::now();
    let c = db.catalog().await.unwrap();
    let took = begun.elapsed().as_secs_f64() * 1e3;
    println!("{name:<34} {took:8.2} ms, {} tables", c.tables());
}

async fn run() {
    let library = std::env::var("FDB_LIB_DIR").ok();
    let o = Options {
        connect: fdb::Connect {
            library: library.map(|d| format!("{d}/libfdb_c.so").into()),
            ..Default::default()
        },
        keyspace: format!("bench/{}", std::process::id()),
        ..Options::default()
    };
    let db = Database::open(o).await.unwrap();
    let schema = catalog::Schema::default();
    db.create_schema("s", &schema).await.unwrap();
    let tables = std::env::var("TABLES").map_or(5000, |n| n.parse().unwrap());
    let begun = Instant::now();
    for i in 0..tables {
        let name = format!("table_{i}");
        db.create_table(("s", &name), &definition(), 1, false)
            .await
            .unwrap();
    }
    let each = begun.elapsed().as_secs_f64() * 1e3 / tables as f64;
    println!("{each:.2} ms for each CREATE TABLE");
    for _ in 0..3 {
        time("all definitions, by a new server", &db.beside(None)).await;
    }
    let other = db.beside(None);
    other.catalog().await.unwrap();
    for n in [1, 1, 1, 100] {
        for i in 0..n {
            let name = format!("table_{i}");
            let change = |t: &mut catalog::Table| {
                t.comment += "x";
                Ok(())
            };
            db.alter_table(("s", &name), change).await.unwrap();
        }
        // The cache of versions must not be what answers.
        tokio::time::sleep(Duration::from_millis(50)).await;
        time(&format!("what {n} changes have changed"), &other).await;
    }
    time("nothing has changed", &other).await;
}

fn main() {
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    let runtime = runtime.worker_threads(2).enable_all().build();
    runtime.unwrap().block_on(run());
}
