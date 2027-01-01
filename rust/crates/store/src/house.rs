//! What every server does for the instance from time to time.
//!
//! Servers that change a table give a sign of life with every step. If there is none for a while,
//! another server completes the indexes that were being built, and undoes what it cannot
//! complete: it does not know how to convert rows.

use crate::build::{self, Build};
use crate::catalog::IndexState;
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::pieces::{Job, SIGN, sign};
use crate::rewrite;
use crate::table::Table;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often it looks, and when a server that is silent counts as gone, by its own clock.
const EVERY: Duration = Duration::from_secs(3);
const SILENCE: Duration = Duration::from_secs(15);

/// Looks after what servers that are gone have left undone.
pub struct Housekeeper {
    db: Database,
    silence: Duration,
    /// The signs of life by their keys, and since when they are the same.
    seen: HashMap<Vec<u8>, (Vec<u8>, Instant)>,
}

/// Work on a table: the key of its sign, what this is, and the table.
type Work = (Vec<u8>, Vec<u8>, Arc<Table>);

impl Housekeeper {
    pub fn new(db: &Database) -> Housekeeper {
        Housekeeper {
            db: Database(db.0.clone(), None),
            silence: SILENCE,
            seen: HashMap::new(),
        }
    }

    /// Takes servers for gone that are silent for that long, which is for tests.
    pub fn with_silence(mut self, silence: Duration) -> Housekeeper {
        self.silence = silence;
        self
    }

    /// Looks once, and does what it finds. This is to be called every few seconds.
    pub async fn look(&mut self) -> Result<()> {
        let all: Result<Vec<Work>> = crate::update!(self.db, t, {
            let mut list = vec![];
            let c = t.catalog().await?;
            for table in c.schemas.values().flat_map(|s| s.tables.values()) {
                let def = &table.def;
                let key = match &def.rewrite {
                    Some(r) => rewrite::sign_key(self.db.keyspace(), r.id),
                    None if def.is_busy() => build::sign_key(self.db.keyspace(), def.id),
                    None => continue,
                };
                let sign = t.tr.snapshot().get(&key).await?;
                let sign = sign.map_or(vec![], |s| s.to_vec());
                list.push((key, sign, table.clone()));
            }
            Ok(list)
        });
        // If FoundationDB cannot be reached, nobody could give a sign either.
        let before = std::mem::take(&mut self.seen);
        let mut silent = vec![];
        for (key, sign, table) in all? {
            let since = match before.get(&key) {
                Some((last, since)) if *last == sign => *since,
                _ => Instant::now(),
            };
            self.seen.insert(key.clone(), (sign.clone(), since));
            if since.elapsed() >= self.silence {
                silent.push((key, sign, table));
            }
        }
        for work in silent {
            self.seen.remove(&work.0);
            self.take_over(work).await?;
        }
        Ok(())
    }

    async fn take_over(&self, (key, last, table): Work) -> Result<()> {
        let more = last.get(SIGN..).unwrap_or_default();
        let (alone, from) = more
            .split_first()
            .map_or((true, &[][..]), |(a, k)| (*a != 0, k));
        // Only one server gets to go on.
        let claimed = crate::update!(self.db, t, {
            let now = t.tr.get(&key).await?;
            let mine = now.as_deref().unwrap_or_default() == last;
            if mine {
                t.set(&key, Some(&sign(more)));
            }
            Ok(mine)
        })?;
        if !claimed {
            return Ok(());
        }
        let job = || Job {
            db: self.db.clone(),
            schema: table.schema.clone(),
            name: table.name.clone(),
            id: table.def.id,
            left: Arc::default(),
        };
        if let Some(r) = &table.def.rewrite {
            return self.db.undo_rewrite(&job(), r.id).await;
        }
        let building = |ix: &crate::catalog::Index| ix.state == IndexState::Building;
        if alone || !table.def.indexes.iter().any(building) {
            return self.db.undo_build(&job()).await;
        }
        let done = async {
            let b = Arc::new(Build::new(job(), &table, false, from).await?);
            b.run().await?;
            b.publish(|_| Ok(false)).await
        };
        match done.await {
            Err(Failure::TableChanged) | Ok(()) => Ok(()),
            // Nobody waits for the answer.
            Err(e) if e.code().is_none() => self.db.undo_build(&job()).await,
            Err(e) => Err(e),
        }
    }
}

impl Database {
    /// Looks after the instance for as long as the server runs.
    pub async fn keep_house(&self) {
        let mut h = Housekeeper::new(self);
        loop {
            tokio::time::sleep(EVERY).await;
            // What could not be done now is there the next time.
            let _ = h.look().await;
        }
    }
}
