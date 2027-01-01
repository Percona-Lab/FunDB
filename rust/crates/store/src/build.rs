//! Adding indexes to a table that has rows.
//!
//! The definition gets the indexes as `IndexState::Building`. From then on writers maintain them,
//! and those that do not know of them yet cannot commit. Then the entries for all rows are written
//! in small transactions, which conflict with writers of the same rows, and at last queries may
//! use the indexes. If the server stops, another one goes on, see `house.rs`.
//!
//! A writer does not fail because of a unique index that is not complete. It notes the duplicate
//! key instead, and the index fails.

use crate::access::Access;
use crate::catalog::{Index, IndexState};
use crate::database::Database;
use crate::failure::{Duplicate, Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::parallel::Ranges;
use crate::pieces::{
    BRAKE, FULL, Job, LONGEST_BRAKE, PIECE, PIECES, Pieces, Progress, STEP, after, next_key,
    persist, persist_change, sign,
};
use crate::row::READ_APART;
use crate::scan::ReadOptions;
use crate::table::Table;
use crate::txn::{Txn, weigh};
use crate::value::{OwnedValue, Value};
use crate::{Arena, Error, pace};
use fundb_fdb as fdb;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// After so many steps and conflicts it looks whether writers are to rest.
const ENOUGH: usize = 8;

/// Where indexes of a table that are being built have a sign of life. Its first byte after that
/// tells whether others can complete them, and the rest is the key before which all rows are done.
pub(crate) fn sign_key(ks: &Keyspace, table: i64) -> Vec<u8> {
    key!(ks, "w", table, "i")
}

/// Where a writer notes that a unique index cannot be built.
pub(crate) fn duplicate_key(ks: &Keyspace, table: i64, index: i64) -> Vec<u8> {
    key!(ks, "w", table, "x", index)
}

/// Writes the entries of some indexes for rows that are there.
pub(crate) struct Filler {
    pub table: Arc<Table>,
    /// Their positions.
    indexes: Vec<usize>,
    /// The columns that they need.
    columns: Vec<usize>,
    access: Access,
}

/// An entry of a unique index, whose key somebody else may have.
struct Ask {
    row: usize,
    index: usize,
    key: Range<usize>,
    value: Range<usize>,
    reply: fdb::Reply<Option<fdb::Value>>,
}

/// Unique keys of earlier rows.
pub(crate) type Seen = HashSet<Vec<u8>>;

impl Filler {
    /// `ids` are the indexes.
    pub fn new(db: &Database, table: &Arc<Table>, ids: &[i64]) -> Filler {
        let all = table.def.indexes.iter().enumerate();
        let indexes: Vec<usize> = all
            .filter(|(_, ix)| ids.contains(&ix.id))
            .map(|(i, _)| i)
            .collect();
        let mut columns = table.def.primary_key.clone();
        for p in &table.parts {
            columns.extend(indexes.iter().flat_map(|&i| p.indexes[i].shape.columns()));
        }
        columns.sort();
        columns.dedup();
        let packing = db.cached_catalog().map(|c| c.packing.clone());
        Filler {
            access: Access::of_rows(table, &columns, &packing.unwrap_or_default()),
            table: table.clone(),
            indexes,
            columns,
        }
    }

    /// The ranges of all rows, in the order of their keys.
    fn everything(&self) -> Ranges {
        let parts = self.table.by_key.iter().map(|&p| p as usize);
        parts.map(|p| (p, self.access.all(p))).collect()
    }

    /// Indexes some rows from the beginning of the ranges on, at most `limit` unless that is 0.
    /// Whoever changes one of them meanwhile conflicts. `seen` has the unique keys of the rows
    /// before, if nobody else writes the indexes.
    async fn fill(
        &self,
        t: &mut Txn,
        ranges: Ranges,
        limit: usize,
        mut seen: Option<&mut Seen>,
    ) -> Result<Progress> {
        let o = ReadOptions {
            locking: true,
            once: true,
            limit,
            ..ReadOptions::default()
        };
        let mut done = Progress {
            rows: 0,
            bytes: 0,
            weight: 0,
            next: None,
        };
        let mut arena = Arena::new(4 * READ_APART);
        let (mut key, mut value, mut bytes) = (vec![], vec![], vec![]);
        let (mut asks, mut own): (Vec<Ask>, Seen) = (vec![], Seen::new());
        let mut scan = t.scan(&self.access, ranges, &o).await?;
        while let Some(batch) = scan.next_batch(t).await? {
            let part = batch.part();
            let p = &self.table.parts[part];
            asks.clear();
            bytes.clear();
            for i in 0..batch.len() {
                arena.reset();
                let mut row = vec![Value::NULL; self.table.def.columns.len()];
                self.read(&batch, i, &arena, &mut row)?;
                for &n in &self.indexes {
                    let ix = &p.indexes[n];
                    let shape = &ix.shape;
                    let unique = shape.encode(&p.shape, &ix.prefix, &row, &mut key, &mut value);
                    t.written += key.len() + value.len();
                    t.weight += weigh(key.len(), value.len());
                    if !unique {
                        // It is different for each row, so nobody can be in the way.
                        t.tr.set_quietly(&key, &value);
                        continue;
                    }
                    let known = seen.as_deref_mut().unwrap_or(&mut own);
                    if !known.insert(key.clone()) {
                        return Err(self.duplicate(n, &row));
                    }
                    if seen.is_some() {
                        t.tr.set_quietly(&key, &value);
                        continue;
                    }
                    let from = bytes.len();
                    bytes.extend_from_slice(&key);
                    let middle = bytes.len();
                    bytes.extend_from_slice(&value);
                    asks.push(Ask {
                        row: i,
                        index: n,
                        key: from..middle,
                        value: middle..bytes.len(),
                        reply: t.tr.get(&key),
                    });
                }
                let (k, v) = batch.stored(i).ok_or(Error::Missing)?;
                done.bytes += k.len() + v.len();
            }
            for a in asks.drain(..) {
                let (key, value) = (&bytes[a.key], &bytes[a.value]);
                if let Some(v) = a.reply.await? {
                    // A writer may have indexed this very row already.
                    let mut owner = p.rows.clone();
                    p.indexes[a.index].shape.primary_key(&[], &v, &mut owner)?;
                    if batch.key(a.row) != Some(&owner[..]) {
                        arena.reset();
                        let mut row = vec![Value::NULL; self.table.def.columns.len()];
                        self.read(&batch, a.row, &arena, &mut row)?;
                        return Err(self.duplicate(a.index, &row));
                    }
                }
                t.tr.set(key, value);
            }
            t.dirty = true;
            done.rows += batch.len();
            let last = batch.len() - 1;
            if limit > 0 && (done.rows >= limit || done.bytes > STEP || t.weight > FULL) {
                done.next = batch.key(last).map(|k| (part, next_key(k)));
                break;
            }
            if limit == 0 && t.is_spent() {
                return Err(Failure::TableTooBig);
            }
        }
        t.keep_reads()?;
        done.weight = t.weight;
        Ok(done)
    }

    fn read<'a>(
        &'a self,
        batch: &'a crate::RowBatch,
        i: usize,
        arena: &'a Arena,
        row: &mut [Value<'a>],
    ) -> Result<()> {
        let mut some = vec![Value::NULL; self.columns.len()];
        batch.read(&self.access, i, arena, &mut some)?;
        for (&c, v) in self.columns.iter().zip(some) {
            row[c] = v;
        }
        Ok(())
    }

    /// Indexes all rows within one transaction that also adds the indexes.
    pub async fn fill_all(&self, t: &mut Txn) -> Result<()> {
        let mut seen = Seen::new();
        self.fill(t, self.everything(), 0, Some(&mut seen))
            .await
            .map(|_| ())
    }

    fn duplicate(&self, index: usize, row: &[Value]) -> Failure {
        let columns = self.table.def.indexes[index].columns.iter();
        self.duplicate_with(index, columns.map(|&c| row[c].to_owned()).collect())
    }

    fn duplicate_with(&self, index: usize, values: Vec<OwnedValue>) -> Failure {
        Failure::Duplicate(Box::new(Duplicate {
            table: self.table.clone(),
            index: Some(index),
            values,
        }))
    }
}

/// Indexes that are being built.
pub(crate) struct Build {
    pub job: Job,
    filler: Filler,
    pieces: Pieces,
    sign: Vec<u8>,
    /// Another server could complete them.
    alone: bool,
    /// Steps since the brake was looked at, and how often one has met somebody who writes.
    steps: AtomicUsize,
    conflicts: AtomicUsize,
    brake: AtomicU64,
}

impl Build {
    /// `table` has the indexes. `from` is the key before which the rows are done.
    pub async fn new(job: Job, table: &Arc<Table>, alone: bool, from: &[u8]) -> Result<Build> {
        let building = |ix: &&Index| ix.state == IndexState::Building;
        let indexes = table.def.indexes.iter().filter(building);
        let ids: Vec<i64> = indexes.map(|ix| ix.id).collect();
        let filler = Filler::new(&job.db, table, &ids);
        let pieces = persist!(job, t, {
            let mut all = filler.everything();
            let here = all.iter().find(|(_, r)| *from < r.end[..]);
            if let Some(at) = here.map(|(p, r)| (*p, r.begin.clone().max(from.to_vec()))) {
                all = after(all, &at);
            }
            t.divide(all, PIECE, PIECES).await
        })?;
        Ok(Build {
            sign: sign_key(job.db.keyspace(), job.id),
            job,
            filler,
            pieces: Pieces::new(pieces),
            alone,
            steps: AtomicUsize::new(0),
            conflicts: AtomicUsize::new(0),
            brake: AtomicU64::new(table.def.brake),
        })
    }

    /// Writes all entries.
    pub async fn run(self: &Arc<Self>) -> Result<()> {
        pace::run(&self.job.db, self, 0, false).await?;
        self.pieces.check()
    }

    /// Has writers rest longer if most steps meet them, and less if few do, so that it gets on
    /// however much is written.
    async fn slow_writers(&self) -> Result<()> {
        let steps = self.steps.load(Relaxed);
        let met = self.conflicts.load(Relaxed);
        if steps + met < ENOUGH {
            return Ok(());
        }
        self.steps.store(0, Relaxed);
        self.conflicts.store(0, Relaxed);
        let now = self.brake.load(Relaxed);
        let next = match (met > steps, 4 * met < steps) {
            (true, _) => (4 * now).clamp(BRAKE, LONGEST_BRAKE),
            (_, true) if now > BRAKE => now / 2,
            _ => now,
        };
        if next == now || self.brake.swap(next, Relaxed) == next {
            return Ok(());
        }
        match self.job.slow_writers(next).await {
            Err(Failure::TableChanged) => Ok(()), // another server was faster
            done => done,
        }
    }

    fn is_mine(&self, ix: &Index) -> bool {
        let mut mine = self.filler.indexes.iter();
        mine.any(|&i| self.filler.table.def.indexes[i].id == ix.id)
    }

    /// Fails if a writer has noted a duplicate key.
    async fn check(&self, t: &mut Txn) -> Result<()> {
        for &i in &self.filler.indexes {
            let ix = &self.filler.table.def.indexes[i];
            let key = duplicate_key(self.job.db.keyspace(), self.job.id, ix.id);
            if ix.unique
                && let Some(v) = t.tr.get(&key).await?
            {
                let values = serde_json::from_slice(&v).map_err(|_| Error::Corrupt("note"))?;
                return Err(self.filler.duplicate_with(i, values));
            }
        }
        Ok(())
    }

    /// Lets queries use the indexes. `finish` makes the rest of the change.
    pub async fn publish(
        &self,
        finish: impl Fn(&mut crate::ddl::Ddl) -> Result<bool>,
    ) -> Result<()> {
        persist_change!(self.job, d, {
            let now = self.job.own(d)?;
            let mut def = (*now.def).clone();
            let mine = def.indexes.iter_mut().filter(|ix| self.is_mine(ix));
            let (mut n, mut open) = (0, 0);
            for ix in mine {
                n += 1;
                open += (ix.state == IndexState::Building) as usize;
                ix.state = IndexState::Public;
            }
            if n < self.filler.indexes.len() {
                return Err(Failure::TableChanged);
            }
            if open == 0 {
                return Ok(()); // the last try has succeeded, or another server was faster
            }
            def.brake = 0;
            self.check(d.txn()).await?;
            d.end_work(self.job.id);
            if finish(d)? {
                return Ok(());
            }
            def.sort_indexes();
            d.put_table((&self.job.schema, &self.job.name), &def)
        })
    }
}

impl pace::Steps for Build {
    async fn step(&self) -> Result<Option<usize>> {
        let Some((mut piece, before)) = self.pieces.take() else {
            return Ok(None);
        };
        let (mut tries, begin) = (0, Instant::now());
        let done = persist!(self.job, t, {
            tries += 1;
            if tries > 1 {
                self.pieces.failed(&mut piece, t.conflicted);
                self.conflicts.fetch_add(t.conflicted as usize, Relaxed);
                self.slow_writers().await?;
            }
            self.job.table(t).await?;
            let filled = self.filler.fill(t, piece.ranges.clone(), piece.limit, None);
            let done = filled.await?;
            let more = [&[self.alone as u8], &before[..]].concat();
            t.tr.set(&self.sign, &sign(&more));
            t.dirty = true;
            Ok(done)
        })?;
        self.steps.fetch_add(1, Relaxed);
        self.slow_writers().await?;
        let bytes = done.bytes;
        self.pieces.done(piece, done, begin.elapsed());
        Ok(Some(bytes))
    }
}

impl Database {
    /// Removes the indexes of a table that are being built.
    pub(crate) async fn undo_build(&self, job: &Job) -> Result<()> {
        persist_change!(job, d, {
            let old = match job.own(d) {
                Err(Failure::TableChanged) => return Ok(()),
                r => r?,
            };
            let mut def = (*old.def).clone();
            def.indexes.retain(|ix| ix.state == IndexState::Public);
            if def.indexes.len() == old.def.indexes.len() {
                return Ok(());
            }
            def.brake = 0;
            d.clear_indexes(&old, |id| !def.indexes.iter().any(|ix| ix.id == id));
            d.end_work(job.id);
            d.put_table((&job.schema, &job.name), &def)
        })
    }
}

impl crate::ddl::Ddl<'_> {
    /// Removes the entries of some indexes.
    pub(crate) fn clear_indexes(&mut self, t: &Table, gone: impl Fn(i64) -> bool) {
        for p in &t.parts {
            let all = p.indexes.iter().zip(&t.def.indexes);
            for (ix, _) in all.filter(|(_, x)| gone(x.id)) {
                self.clear_range(&KeyRange::below(&ix.prefix));
            }
        }
    }

    /// Removes what work on a table has noted.
    pub(crate) fn end_work(&mut self, id: i64) {
        let all = key!(self.keyspace(), "w", id);
        self.clear_range(&KeyRange::below(&all));
    }
}
