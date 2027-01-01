//! What every server does for the instance from time to time.
//!
//! Servers that change a table give a sign of life with every step. If there is none for a while,
//! another server completes the indexes that were being built, and undoes what it cannot
//! complete: it does not know how to convert rows. In the same way it unlocks the tables that
//! sessions of a server had locked.

use crate::build::{self, Build};
use crate::catalog::IndexState;
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::keys::KeyRange;
use crate::namelocks::SWEEP;
use crate::pieces::{Job, SIGN, sign};
use crate::rewrite;
use crate::table::Table;
use crate::tablelocks;
use crate::tuple::Reader;
use fundb_fdb as fdb;
use std::collections::{BTreeSet, HashMap};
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

/// What needs a server that is there: the key of its sign, what this is, and what it does.
type Work = (Vec<u8>, Vec<u8>, What);

enum What {
    /// It changes a table.
    Change(Arc<Table>),
    /// Its sessions have locked tables.
    Locks(u64),
    /// It commits a large transaction, or moves its changes.
    Large(i64),
}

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
            let mut list: Vec<Work> = vec![];
            let mut servers = BTreeSet::new();
            let c = t.catalog().await?;
            for table in c.schemas.values().flat_map(|s| s.tables.values()) {
                let def = &table.def;
                servers.extend(def.locks.iter().map(|l| l.server));
                let key = match &def.rewrite {
                    Some(r) => rewrite::sign_key(self.db.keyspace(), r.id),
                    None if def.is_busy() => build::sign_key(self.db.keyspace(), def.id),
                    None => continue,
                };
                list.push((key, vec![], What::Change(table.clone())));
            }
            for server in servers {
                let key = tablelocks::sign_key(self.db.keyspace(), server);
                list.push((key, vec![], What::Locks(server)));
            }
            let prefix = self.db.keyspace().signs_of_large();
            let all = KeyRange::below(&prefix);
            let view = t.tr.snapshot();
            let all = view.get_range(&all.begin, &all.end, fdb::RangeOptions::all());
            for kv in all.collect().await?.iter() {
                if let Some((id, _)) = Reader::new(&kv.key[prefix.len()..]).integer()? {
                    list.push((kv.key.to_vec(), vec![], What::Large(id as i64)));
                }
            }
            for (key, sign, _) in &mut list {
                let now = t.tr.snapshot().get(key).await?;
                *sign = now.map_or(vec![], |s| s.to_vec());
            }
            Ok(list)
        });
        // If FoundationDB cannot be reached, nobody could give a sign either.
        let before = std::mem::take(&mut self.seen);
        let mut silent = vec![];
        for (key, sign, what) in all? {
            let since = match before.get(&key) {
                Some((last, since)) if *last == sign => *since,
                _ => Instant::now(),
            };
            self.seen.insert(key.clone(), (sign.clone(), since));
            if since.elapsed() >= self.silence {
                silent.push((key, sign, what));
            }
        }
        for (key, sign, what) in silent {
            self.seen.remove(&key);
            match what {
                What::Change(table) => self.take_over(key, sign, table).await?,
                What::Locks(server) => self.unlock(key, sign, server).await?,
                What::Large(id) => self.db.end_large(id).await?,
            }
        }
        Ok(())
    }

    async fn unlock(&self, key: Vec<u8>, last: Vec<u8>, server: u64) -> Result<()> {
        crate::change!(self.db, d, {
            d.rely_on(&key)?;
            let now = d.txn().tr.get(&key).await?;
            if now.as_deref().unwrap_or_default() == last {
                d.unlock_tables(|l| l.server == server)?;
                d.txn().set(&key, None);
            }
            Ok(())
        })
    }

    async fn take_over(&self, key: Vec<u8>, last: Vec<u8>, table: Arc<Table>) -> Result<()> {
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
        let mut swept = Instant::now();
        loop {
            tokio::time::sleep(EVERY).await;
            if swept.elapsed() >= SWEEP && self.sweep_names().await.is_ok() {
                swept = Instant::now();
            }
            // What could not be done now is there the next time.
            let _ = h.look().await;
        }
    }
}
