//! Sessions of a server for tests.
#![allow(dead_code)] // no test uses all of it

use fundb_engine::Error;
use fundb_mysql::error::sent;
use fundb_mysql::session::{Limits, Server, Session};
use fundb_store::catalog::AccountName;
use fundb_store::{Database, Options};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub struct Client(pub Session);

pub async fn server(name: &str) -> Arc<Server> {
    let db = Database::open(Options {
        keyspace: format!("sessions-{name}"),
        ..Options::default()
    });
    let server = serving(db.await.unwrap());
    let mut c = client(&server);
    c.run("DROP DATABASE IF EXISTS s; CREATE DATABASE s").await;
    server
}

pub fn serving(db: Database) -> Arc<Server> {
    let limits = Limits {
        plugin: None,
        memory: 1 << 30,
        session_memory: 64 << 20,
        trees: 4 << 20,
        plans: 4 << 20,
    };
    Arc::new(Server::new(db, limits))
}

pub fn client(server: &Arc<Server>) -> Client {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Relaxed);
    Client(Session::new(server, id, "root", "localhost", Arc::new(|| {})).unwrap())
}

/// Accounts of their own for a test, as sessions that have logged in.
pub async fn signed_in(server: &Arc<Server>, user: &str) -> Client {
    let mut c = client(server);
    let name = AccountName {
        user: user.into(),
        host: "%".into(),
    };
    let catalog = server.db.catalog().await.unwrap();
    c.0.sign_in(name, &catalog, false).unwrap();
    c
}

impl Client {
    /// The rows as text, with `|` between the values.
    pub async fn try_rows(&mut self, sql: &str) -> Result<Vec<String>, Error> {
        let kept = self.0.ask(sql).await?;
        let text = |v: &fundb_store::OwnedValue| {
            let mut s = vec![];
            v.get().write_text(&mut s);
            String::from_utf8_lossy(&s).into_owned()
        };
        let row = |r: &Vec<_>| r.iter().map(text).collect::<Vec<_>>().join("|");
        Ok(kept.rows.iter().map(row).collect())
    }

    pub async fn rows(&mut self, sql: &str) -> Vec<String> {
        let rows = self.try_rows(sql).await;
        rows.unwrap_or_else(|e| panic!("{sql}: {}", sent(&e).message))
    }

    pub async fn run(&mut self, sql: &str) {
        for s in sql.split(';') {
            self.rows(s).await;
        }
    }

    pub async fn is(&mut self, sql: &str, rows: &[&str]) {
        assert_eq!(self.rows(sql).await, rows, "{sql}");
    }

    pub async fn fails(&mut self, sql: &str, code: u16) {
        match self.try_rows(sql).await {
            Ok(rows) => panic!("{sql}: {rows:?}"),
            Err(e) => assert_eq!(sent(&e).code, code, "{sql}: {}", sent(&e).message),
        }
    }
}
