//! Changes of a table that convert its rows while the table stays in use.
//!
//! The new rows go to a table with an id of its own:
//!
//!  1. The definition gets a `catalog::Rewrite`. From then on whoever writes a row also marks its
//!     key. Those who have not seen this definition cannot commit.
//!  2. The rows are copied in small transactions.
//!  3. Marked rows are copied again until few are left. Each pass has to leave fewer than the
//!     one before. If it does not, writers rest after each commit, and longer after each such
//!     pass, so it catches up however much is written.
//!  4. With `closing` set, writers wait. The last marked rows are copied and the new definition
//!     replaces the old one, which takes some ten milliseconds.
//!
//! None of this conflicts with writers. A mark is a random value that is removed only if it is
//! still the one that was read, so a row that changes in the meantime stays marked. If the server
//! stops, another one undoes the change, see `house.rs`.
//!
//! The keys of the work follow the id of the new table. A row is what follows the prefix of its
//! key, see `Table::row_part`:
//!
//! ```text
//! "t", old row    mark
//! "n", old row    the row in the new table, if keys change
//! "o", new row    the reverse
//! "b"             sign of life
//! ```

use crate::access::Access;
use crate::alter::Convert;
use crate::batch::Batch;
use crate::catalog;
use crate::database::Database;
use crate::ddl::Ddl;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::locks::{LockMode, random};
use crate::parallel::Ranges;
use crate::pieces::{
    Job, PIECE, PIECES, Pieces, Progress, STEP, next_key, persist, persist_change, row_of_job, sign,
};
use crate::row::READ_APART;
use crate::scan::ReadOptions;
use crate::table::Table;
use crate::txn::Txn;
use crate::value::Value;
use crate::{Arena, Error, pace};
use fundb_fdb as fdb;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// Writers have to wait for the last marked rows, so there should be few.
const FEW: usize = 500;

/// How long writers rest at first and at most if it does not catch up, in microseconds.
const BRAKE: u64 = 500;
const LONGEST_BRAKE: u64 = 1_000_000;

/// So many passes are enough with the longest rest, whatever the writers do.
const PASSES: usize = 40;

/// Bytes of marks that a worker takes at least.
const MARKS: i64 = 50_000;

/// How many rows are converted together if there are no steps.
const ROWS: usize = 1000;

/// How much the values of a step take at most in memory, besides what was read.
const VALUES: usize = 256 << 20;

/// Where a rewrite has its sign of life.
pub(crate) fn sign_key(ks: &Keyspace, new: i64) -> Vec<u8> {
    key!(ks, "w", new, "b")
}

impl catalog::Rewrite {
    /// Whether the rows of a part are converted.
    pub(crate) fn covers(&self, part: i64) -> bool {
        self.from.is_empty() || self.from.iter().any(|&(a, b)| (a..=b).contains(&part))
    }
}

/// Converts rows and stores them in the new table.
pub(crate) struct Converter {
    ks: Keyspace,
    pub old: Arc<Table>,
    pub new: Arc<Table>,
    convert: Arc<dyn Convert>,
    /// Rows keep their keys.
    same: bool,
    /// The columns whose values are numbers that rows get here, in the order in which they are
    /// stored. With `true` all get one, else those that have none.
    numbers: Vec<(usize, bool)>,
    from: Access,
    to: Access,
}

/// The last numbers that rows have, for each of `Converter::numbers`.
pub(crate) type Last = Vec<u64>;

/// Rows to be stored, one after the other.
struct Converted<'a> {
    /// Which old rows they come from.
    from: Vec<&'a [u8]>,
    values: Vec<Value<'a>>,
}

/// Whether rows have the same primary key in both tables.
fn same_keys(a: &catalog::Table, b: &catalog::Table) -> bool {
    let pairs = || a.primary_key.iter().zip(&b.primary_key);
    a.partitioning.is_none()
        && b.partitioning.is_none()
        && a.primary_key.len() == b.primary_key.len()
        && pairs().all(|(&x, &y)| {
            let (x, y) = (&a.columns[x], &b.columns[y]);
            x.id == y.id
                && (x.kind, x.unsigned, x.length, x.scale, x.binary)
                    == (y.kind, y.unsigned, y.length, y.scale, y.binary)
                && x.collation() == y.collation()
        })
}

impl Converter {
    pub fn new(
        db: &Database,
        old: &Arc<Table>,
        new: &Arc<Table>,
        convert: Arc<dyn Convert>,
    ) -> Converter {
        let packing = db.cached_catalog().map(|c| c.packing.clone());
        let packing = packing.unwrap_or_default();
        let every = |t: &Arc<Table>| {
            let columns: Vec<usize> = (0..t.def.columns.len()).collect();
            Access::of_rows(t, &columns, &packing)
        };
        let mut numbers = vec![];
        for (c, _) in new.auto.iter().chain(&new.row_ids) {
            let of = &new.def.columns[*c];
            let had = old.auto.iter().chain(&old.row_ids);
            let goes_on = had
                .into_iter()
                .any(|(o, _)| old.def.columns[*o].id == of.id);
            // Two partitions can have the same hidden key.
            let anew = of.hidden && old.def.partitioning.is_some();
            if !goes_on || anew {
                numbers.push((*c, anew || of.hidden));
            }
        }
        Converter {
            ks: db.keyspace().clone(),
            same: same_keys(&old.def, &new.def),
            from: every(old),
            to: every(new),
            old: old.clone(),
            new: new.clone(),
            convert,
            numbers,
        }
    }

    /// The ranges of the rows that are to be converted, in the order of the table.
    fn everything(&self, r: &catalog::Rewrite) -> Ranges {
        let parts = self.old.parts.iter().enumerate();
        let covered = parts.filter(|(_, p)| r.covers(p.id));
        covered.map(|(i, _)| (i, self.from.all(i))).collect()
    }

    /// Converts all rows within one transaction.
    pub async fn convert_all(&self, t: &mut Txn, r: &catalog::Rewrite) -> Result<Last> {
        let mut last = vec![0; self.numbers.len()];
        let mut ranges = self.everything(r);
        loop {
            let done = self.copy(t, ranges.clone(), ROWS, false, None, &mut last);
            let Some(at) = done.await?.next else {
                return Ok(last);
            };
            if t.is_spent() {
                return Err(Failure::TableTooBig);
            }
            ranges = crate::pieces::after(ranges, &at);
        }
    }

    /// Converts some rows from the beginning of the ranges on. With `again`, the new table may
    /// have them from before. `job` is set if others write the table meanwhile.
    async fn copy(
        &self,
        t: &mut Txn,
        ranges: Ranges,
        limit: usize,
        again: bool,
        job: Option<&Job>,
        last: &mut Last,
    ) -> Result<Progress> {
        t.settings.lock_mode = LockMode::Optimistic;
        let o = ReadOptions {
            locking: job.is_none(),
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
        let mut batches = vec![];
        let mut scan = t.scan(&self.from, ranges, &o).await?;
        while let Some(batch) = scan.next_batch(t).await? {
            for i in 0..batch.len() {
                let (k, v) = batch.stored(i).ok_or(Error::Missing)?;
                done.bytes += k.len() + v.len();
            }
            done.bytes += batch.size_apart();
            done.rows += batch.len();
            if done.rows >= limit || done.bytes > STEP {
                let key = batch.key(batch.len() - 1);
                done.next = key.map(|k| (batch.part(), next_key(k)));
            }
            batches.push(batch);
            if done.next.is_some() {
                break;
            }
        }
        let arena = Arena::new(VALUES);
        let mut rows = Converted {
            from: Vec::with_capacity(done.rows),
            values: Vec::with_capacity(done.rows * self.new.def.columns.len()),
        };
        for batch in &batches {
            for i in 0..batch.len() {
                let mut old = vec![Value::NULL; self.old.def.columns.len()];
                batch.read(&self.from, i, &arena, &mut old)?;
                let key = batch.key(i).ok_or(Error::Missing)?;
                self.convert(key, &old, &arena, last, &mut rows)?;
            }
        }
        let from: Vec<&[u8]> = match again {
            true => batches
                .iter()
                .flat_map(|b| (0..b.len()).filter_map(|i| b.key(i)))
                .filter_map(|k| self.old.row_part(k))
                .collect(),
            false => vec![],
        };
        self.store(t, &rows, &from, job, false).await?;
        done.weight = t.weight;
        Ok(done)
    }

    fn convert<'a>(
        &'a self,
        key: &'a [u8],
        old: &[Value<'a>],
        arena: &'a Arena,
        last: &mut Last,
        to: &mut Converted<'a>,
    ) -> Result<()> {
        let n = to.values.len();
        to.values
            .resize(n + self.new.def.columns.len(), Value::NULL);
        let new = &mut to.values[n..];
        if !self.convert.convert(old, arena, new)? {
            to.values.truncate(n);
            return Ok(());
        }
        for (&(c, all), last) in self.numbers.iter().zip(last) {
            let column = &self.new.def.columns[c];
            if all || new[c].is_null() {
                *last += 1;
                if *last > column.largest() {
                    return Err(Failure::NoNumbers);
                }
                new[c] = column.with_integer(*last);
            } else if new[c].kind != crate::Kind::Int || new[c].as_int() > 0 {
                *last = (*last).max(new[c].as_number());
            }
        }
        to.from
            .push(self.old.row_part(key).ok_or(Error::Corrupt("key"))?);
        Ok(())
    }

    /// Stores new rows. What the old rows `gone` have become before is removed. Returns which of
    /// the rows have to wait for a later pass, because their unique keys belong to others that
    /// have changed since they were copied. They get a mark if they are not `marked` yet.
    async fn store(
        &self,
        t: &mut Txn,
        rows: &Converted<'_>,
        gone: &[&[u8]],
        job: Option<&Job>,
        marked: bool,
    ) -> Result<HashSet<usize>> {
        let mut b = t.batch();
        // The key of a row is unique in the old table already.
        b.owned = self.same;
        self.remove(t, &mut b, gone).await?;
        let mut later = HashSet::new();
        match (b.insert(t, &self.new, &rows.values).await, job) {
            (Ok(()), _) => {}
            (Err(Failure::Duplicate(_)), Some(job)) => {
                b.clear();
                self.remove(t, &mut b, gone).await?;
                later = self.store_most(t, &mut b, rows, job).await?;
                if !marked {
                    for &i in &later {
                        b.put(&self.work("t", rows.from[i]), Some(&mark()));
                    }
                }
            }
            (Err(e), _) => return Err(e),
        }
        if !self.same && job.is_some() {
            let width = self.new.def.columns.len();
            for (i, row) in rows.values.chunks_exact(width).enumerate() {
                if later.contains(&i) {
                    continue;
                }
                let part = t.db.part_of(&self.new, row)?;
                let mut key = vec![];
                self.new.parts[part].row_key(row, &mut key);
                let to = self.new.row_part(&key).ok_or(Error::Corrupt("key"))?;
                b.put(&self.work("n", rows.from[i]), Some(to));
                b.put(&self.work("o", to), Some(rows.from[i]));
            }
        }
        t.keep_reads()?;
        b.apply(t)?;
        Ok(later)
    }

    fn work(&self, what: &str, row: &[u8]) -> Vec<u8> {
        row_of_job(&self.ks, self.new.def.id, what, row)
    }

    /// Removes what old rows have become so far.
    async fn remove(&self, t: &mut Txn, b: &mut Batch, gone: &[&[u8]]) -> Result<()> {
        let place = |row: &[u8]| self.new.place(row).ok_or(Error::Corrupt("key"));
        let mut at = vec![];
        if self.same {
            for row in gone {
                at.push(place(row)?);
            }
        } else {
            let view = t.tr.snapshot();
            let ask = |row: &&[u8]| view.get(&self.work("n", row));
            let moved: Vec<_> = gone.iter().map(ask).collect();
            for (row, to) in gone.iter().zip(moved) {
                let Some(to) = to.await? else { continue };
                b.put(&self.work("n", row), None);
                b.put(&self.work("o", &to), None);
                at.push(place(&to)?);
            }
        }
        for row in t.stored_rows(&self.new, at).await?.iter().flatten() {
            let arena = Arena::new(4 * READ_APART);
            let mut values = vec![Value::NULL; self.new.def.columns.len()];
            row.read(&self.to, &arena, &mut values)?;
            b.delete(t, &self.new, &values)?;
        }
        Ok(())
    }

    /// Stores rows one by one, except those that are in the way of others which may have given
    /// up a unique key since they were copied.
    async fn store_most(
        &self,
        t: &mut Txn,
        b: &mut Batch,
        rows: &Converted<'_>,
        job: &Job,
    ) -> Result<HashSet<usize>> {
        let (mut later, mut stored) = (HashSet::new(), HashSet::new());
        let width = self.new.def.columns.len();
        b.expect(t, &self.new, &rows.values).await?;
        for (i, row) in rows.values.chunks_exact(width).enumerate() {
            let in_the_way = b.conflicts(t, &self.new, row).await?;
            for other in &in_the_way {
                let owner = self
                    .new
                    .row_part(other.key())
                    .ok_or(Error::Corrupt("key"))?;
                let view = t.tr.snapshot();
                let marked = if stored.contains(owner) {
                    false // it comes from this very step
                } else {
                    let old = match self.same {
                        true => Some(owner.to_vec()),
                        false => view.get(&self.work("o", owner)).await?.map(|v| v.to_vec()),
                    };
                    match old {
                        Some(old) => view.get(&self.work("t", &old)).await?.is_some(),
                        None => false,
                    }
                };
                if !marked {
                    let arena = Arena::new(4 * READ_APART);
                    let mut values = vec![Value::NULL; width];
                    other.read(&self.to, &arena, &mut values)?;
                    return Err(crate::duplicate_of(&self.new, other.part, &values, row));
                }
                later.insert(i);
            }
            if !later.contains(&i) {
                b.insert_new(t, &self.new, row)?;
                let part = t.db.part_of(&self.new, row)?;
                let mut key = vec![];
                self.new.parts[part].row_key(row, &mut key);
                let own = self.new.row_part(&key).ok_or(Error::Corrupt("key"))?;
                stored.insert(own.to_vec());
            }
        }
        job.wanted()?;
        Ok(later)
    }

    /// Copies marked rows again. Returns how many there were and where to go on.
    async fn catch_up(
        &self,
        t: &mut Txn,
        ranges: &Ranges,
        limit: usize,
        job: &Job,
        last: &mut Last,
    ) -> Result<Progress> {
        t.settings.lock_mode = LockMode::Optimistic;
        let mut done = Progress {
            rows: 0,
            bytes: 0,
            weight: 0,
            next: None,
        };
        let prefix = self.work("t", &[]);
        let Some((_, range)) = ranges.first() else {
            return Ok(done);
        };
        let some = fdb::RangeOptions::first(limit);
        let marks = t.tr.snapshot().get_range(&range.begin, &range.end, some);
        let marks = marks.collect().await?;
        let marks: Vec<(&[u8], &[u8])> = marks.iter().map(|kv| (kv.key, kv.value)).collect();
        let rows = marks.iter().map(|(k, _)| k.get(prefix.len()..));
        let mut places = vec![];
        for row in rows.clone() {
            let place = row.and_then(|r| self.old.place(r));
            places.push(place.ok_or(Error::Corrupt("key"))?);
        }
        let found = t.stored_rows(&self.old, places.clone()).await?;
        let arena = Arena::new(VALUES);
        let mut new = Converted {
            from: vec![],
            values: vec![],
        };
        let mut gone = vec![];
        for (i, (row, place)) in found.iter().zip(&places).enumerate() {
            gone.push(&marks[i].0[prefix.len()..]);
            done.rows += 1;
            if let Some(row) = row {
                let mut old = vec![Value::NULL; self.old.def.columns.len()];
                row.read(&self.from, &arena, &mut old)?;
                self.convert(&place.1, &old, &arena, last, &mut new)?;
                done.bytes += row.size();
            }
            if done.bytes > STEP {
                break;
            }
        }
        if done.rows == limit || done.rows < marks.len() {
            done.next = Some((0, next_key(marks[done.rows - 1].0)));
        }
        let later = self.store(t, &new, &gone, Some(job), true).await?;
        let later: HashSet<&[u8]> = later.iter().map(|&i| new.from[i]).collect();
        for (row, (key, value)) in gone.iter().zip(&marks) {
            if !later.contains(row) {
                t.tr.compare_and_clear(key, value);
                t.dirty = true;
            }
        }
        done.weight = t.weight;
        Ok(done)
    }
}

/// The value of a mark.
pub(crate) fn mark() -> [u8; 8] {
    random().to_be_bytes()
}

/// A table that is being rewritten.
pub(crate) struct Rewriter {
    pub job: Job,
    converter: Converter,
    rewrite: catalog::Rewrite,
    pieces: Mutex<Arc<Pieces>>,
    last: Mutex<Last>,
    /// It is at the marked rows, and how many it has met in this pass.
    catching_up: AtomicBool,
    met: AtomicUsize,
}

impl Rewriter {
    pub fn new(job: Job, converter: Converter, rewrite: catalog::Rewrite) -> Rewriter {
        Rewriter {
            job,
            last: Mutex::new(vec![0; converter.numbers.len()]),
            converter,
            rewrite,
            pieces: Mutex::new(Arc::new(Pieces::new(vec![]))),
            catching_up: AtomicBool::new(false),
            met: AtomicUsize::new(0),
        }
    }

    fn last(&self) -> Last {
        let last = self.last.lock();
        last.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Does all pieces of some ranges. Numbers are given in the order of the rows.
    async fn all(self: &Arc<Self>, ranges: Ranges, least: i64) -> Result<()> {
        let most = if self.converter.numbers.is_empty() {
            0
        } else {
            1
        };
        let list = persist!(self.job, t, {
            t.divide(ranges.clone(), least, PIECES).await
        })?;
        let pieces = Arc::new(Pieces::new(list));
        *self.pieces.lock().unwrap_or_else(PoisonError::into_inner) = pieces.clone();
        // It has to be faster than those who mark rows.
        let urgent = self.catching_up.load(Relaxed);
        pace::run(&self.job.db, self, most, urgent).await?;
        pieces.check()
    }

    async fn catch_up(self: &Arc<Self>) -> Result<usize> {
        self.catching_up.store(true, Relaxed);
        self.met.store(0, Relaxed);
        let marks = KeyRange::below(&key!(self.converter.ks, "w", self.rewrite.id, "t"));
        self.all(vec![(0, marks)], MARKS).await?;
        Ok(self.met.load(Relaxed))
    }

    /// Converts everything, up to the change of the definition.
    pub async fn run(self: &Arc<Self>) -> Result<()> {
        self.all(self.converter.everything(&self.rewrite), PIECE)
            .await?;
        let (mut before, mut brake) = (usize::MAX, 0);
        for _ in 0..PASSES {
            let met = self.catch_up().await?;
            if met <= FEW {
                break;
            }
            if met > before / 2 {
                brake = (2 * brake).clamp(BRAKE, LONGEST_BRAKE);
                self.slow_writers(brake).await?;
            }
            before = met;
        }
        persist_change!(self.job, d, {
            let old = self.job.own(d)?;
            let mut def = (*old.def).clone();
            match &mut def.rewrite {
                Some(r) if r.id == self.rewrite.id => r.closing = true,
                _ => return Err(Failure::TableChanged),
            }
            d.put_table((&self.job.schema, &self.job.name), &def)
        })?;
        while self.catch_up().await? > 0 {}
        Ok(())
    }

    /// Has whoever writes the table rest after each commit. Transactions do not conflict with that.
    async fn slow_writers(&self, brake: u64) -> Result<()> {
        persist_change!(self.job, d, {
            let old = self.job.own(d)?;
            let mut def = (*old.def).clone();
            match &mut def.rewrite {
                Some(r) if r.id == self.rewrite.id => r.brake = brake,
                _ => return Err(Failure::TableChanged),
            }
            d.put_table_quietly((&self.job.schema, &self.job.name), &def)
        })
    }

    /// Puts the new table in the place of the old one. `finish` makes the rest of the change.
    pub async fn finish(&self, finish: impl Fn(&mut Ddl) -> Result<()>) -> Result<()> {
        let last = self.last();
        persist_change!(self.job, d, {
            let old = match self.job.own(d) {
                Ok(old) => old,
                // The last try has succeeded after all.
                Err(Failure::TableChanged) if self.is_done(d) => return Ok(()),
                Err(e) => return Err(e),
            };
            self.converter.replace(d, &old, &last).await?;
            finish(d)
        })
    }

    fn is_done(&self, d: &Ddl) -> bool {
        let t = d.catalog().table(&self.job.schema, &self.job.name);
        t.is_some_and(|t| t.def.id == self.rewrite.id)
    }
}

impl pace::Steps for Rewriter {
    async fn step(&self) -> Result<Option<usize>> {
        let pieces = self
            .pieces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((mut piece, _)) = pieces.take() else {
            return Ok(None);
        };
        let (marks, begin) = (self.catching_up.load(Relaxed), Instant::now());
        let (mut tries, before, mut last) = (0, self.last(), vec![]);
        if marks {
            piece.limit = piece.limit.min(FEW);
        }
        let done = persist!(self.job, t, {
            tries += 1;
            if tries > 1 {
                pieces.failed(&mut piece);
            }
            let now = self.job.table(t).await?;
            if now
                .def
                .rewrite
                .as_ref()
                .is_none_or(|r| r.id != self.rewrite.id)
            {
                return Err(Failure::TableChanged);
            }
            t.set(
                &sign_key(&self.converter.ks, self.rewrite.id),
                Some(&sign(&[])),
            );
            last.clone_from(&before);
            let (job, c) = (&self.job, &self.converter);
            let done = if marks {
                c.catch_up(t, &piece.ranges, piece.limit, job, &mut last)
                    .await?
            } else {
                let ranges = piece.ranges.clone();
                c.copy(t, ranges, piece.limit, piece.again, Some(job), &mut last)
                    .await?
            };
            Ok(done)
        })?;
        if !self.converter.numbers.is_empty() {
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
        }
        self.met.fetch_add(done.rows, Relaxed);
        let bytes = done.bytes;
        pieces.done(piece, done, begin.elapsed());
        Ok(Some(bytes))
    }
}

impl Converter {
    /// Moves the counters to the new table and removes the old rows. The definition is up to the
    /// caller. `last` are the largest numbers that rows have.
    pub async fn replace(&self, d: &mut Ddl<'_>, old: &Table, last: &Last) -> Result<()> {
        for (c, key) in self.new.auto.iter().chain(&self.new.row_ids) {
            let mut next = 0;
            let given = self.numbers.iter().zip(last);
            for (_, last) in given.filter(|((n, _), _)| n == c) {
                next = last.saturating_add(1);
            }
            for (o, before) in old.auto.iter().chain(&old.row_ids) {
                if old.def.columns[*o].id == self.new.def.columns[*c].id {
                    next = next.max(d.free_number(before).await?);
                }
            }
            if next > 1 {
                d.txn().set(key, Some(&next.to_be_bytes()));
            }
        }
        d.clear_id(old.def.id);
        for p in old.parts.iter().filter(|p| p.id != old.def.id) {
            if self.new.part_with(p.id).is_none() {
                d.clear_id(p.id);
            }
        }
        d.end_work(self.new.def.id);
        Ok(())
    }
}

impl Database {
    /// Undoes a rewrite that has not ended.
    pub(crate) async fn undo_rewrite(&self, job: &Job, new: i64) -> Result<()> {
        persist_change!(job, d, {
            let old = match job.own(d) {
                Err(Failure::TableChanged) => return Ok(()),
                r => r?,
            };
            let mut def = (*old.def).clone();
            let Some(r) = def.rewrite.take_if(|r| r.id == new) else {
                return Ok(());
            };
            d.clear_id(r.id);
            for id in r.parts.iter().flat_map(|&(a, b)| a..=b) {
                d.clear_id(id);
            }
            d.put_table((&job.schema, &job.name), &def)
        })
    }
}
