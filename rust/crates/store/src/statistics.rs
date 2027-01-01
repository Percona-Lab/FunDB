//! What a planner wants to know of the rows of a table.
//!
//! It comes from a sample of about a thousand rows that the server takes when it first needs one,
//! and again once the table has changed much. Nothing of it is stored, so no write has to keep
//! anything up. The sample consists of runs of neighbours from all over the table: these also
//! tell how often the first columns of its keys change from one row to the next, and so how many
//! different values there are.

use crate::access::{Access, RowBatch, Rows};
use crate::catalog::{self, ColumnType, Counting};
use crate::compress::Dictionaries;
use crate::database::{Database, Engine};
use crate::failure::Result;
use crate::keys::{Bound, KeyRange, put_value};
use crate::row::is_cut;
use crate::table::{Table, Uses};
use crate::tuple::Reader;
use crate::value::{Kind, OwnedValue, Value};
use crate::{Arena, Error};
use fundb_fdb as fdb;
use smallvec::SmallVec;
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

/// How many rows a sample has, and in how many runs of neighbours. The error of an estimate falls
/// with the root of the number, while the time for it grows with the number.
const ROWS: usize = 1024;
const RUNS: usize = 16;
/// FoundationDB's estimates for less than this are far off, so smaller tables are read completely.
const SMALL: i64 = 2 << 20;
/// The most bytes that the values of a sample take, and how much of a long text is kept.
const MOST_BYTES: usize = 2 << 20;
const MOST_TEXT: usize = 1000;
/// Differences between neighbours that are too few to tell how many rows each value has.
const FEW: f64 = 8.0;
/// How often tables in use are compared with their statistics.
const CHECK: Duration = Duration::from_secs(5);

/// Statistics of a table.
pub struct Statistics {
    pub rows: f64,
    /// The average size of a row, and of an entry of each index, as they are stored.
    pub row_bytes: f64,
    pub entry_bytes: Vec<f64>,
    /// The number of different values of the first 1, 2, ... columns of the primary key and of
    /// each index. It is empty for indexes that cannot be used.
    pub primary: Vec<f64>,
    pub indexes: Vec<Vec<f64>>,
    /// The values of each column in the rows of the sample.
    pub sample: Vec<Vec<OwnedValue>>,
    /// Which rows of the sample come right after the one before.
    follows: Vec<bool>,
    /// Where its runs begin.
    runs: Vec<usize>,
    columns: Vec<OnceLock<Column>>,
    /// FoundationDB's estimate of the size of the rows.
    size: i64,
    uses: Vec<Arc<Uses>>,
    changes: u64,
    bytes: usize,
    used: AtomicBool,
    stale: AtomicBool,
}

/// The values of a column in a sample as keys, in order, without NULLs. Neighbours with the same
/// value are there once: if the rows lie in the order of the column, or nearly so, that it has a
/// value twice in one place tells nothing about the other places.
#[derive(Default)]
struct Column {
    keys: Vec<u8>,
    /// Where each key ends, and how many rows have this one or one before it.
    ends: Vec<(u32, u32)>,
    distinct: f64,
    /// A value is there often if that is more than so many times: then the sample tells its share.
    /// How many such values there are, and how many rows have others.
    often: u32,
    values_often: usize,
    rows_of_rare: u32,
    /// Its values at places that are spread evenly over the table, if the rows lie in its order
    /// and it has numbers.
    steps: Vec<f64>,
}

/// Where a table keeps its statistics.
#[derive(Default)]
pub(crate) struct Slot {
    current: Mutex<Option<Arc<Statistics>>>,
    /// Held by whoever takes a sample.
    line: tokio::sync::Mutex<()>,
}

/// The tables that have statistics, from the one that got them first.
#[derive(Default)]
pub(crate) struct Sampled {
    list: VecDeque<(Weak<Table>, usize)>,
    bytes: usize,
    /// Whether somebody looks after them.
    watched: bool,
}

impl Slot {
    fn get(&self) -> Option<Arc<Statistics>> {
        let s = self.current.lock();
        s.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn put(&self, new: Option<Arc<Statistics>>) {
        let mut s = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = std::mem::replace(&mut *s, new) {
            old.stale.store(true, Relaxed);
        }
    }
}

fn changes(uses: &[Arc<Uses>]) -> u64 {
    let of = |u: &Arc<Uses>| {
        u.inserted.load(Relaxed) + u.updated.load(Relaxed) + u.deleted.load(Relaxed)
    };
    uses.iter().map(of).sum()
}

impl Database {
    /// Statistics that are there already and still hold, without waiting.
    pub fn known_statistics(&self, t: &Table) -> Option<Arc<Statistics>> {
        t.statistics.get().filter(|s| {
            s.used.store(true, Relaxed);
            s.changed() <= 200.0 + s.rows / 2.0
        })
    }

    /// Statistics of a table. This waits for a sample if there is none, or if the table has
    /// changed too much since. It returns nothing if the rows cannot be read.
    ///
    /// They tell of the moment when the sample was taken, which the server also does by itself
    /// for tables in use. Changes of up to half the rows since then are not in them, not even in
    /// the number of rows: who needs that exactly has to take `Txn::count`.
    pub async fn statistics(&self, t: &Arc<Table>) -> Option<Arc<Statistics>> {
        match self.known_statistics(t) {
            Some(s) => Some(s),
            None => self.sample(t, t.statistics.get()).await,
        }
    }

    /// Has the next plan take a new sample.
    pub fn forget_statistics(&self, t: &Table) {
        t.statistics.put(None);
    }

    /// Takes a sample unless somebody has done so since `old`.
    async fn sample(
        &self,
        t: &Arc<Table>,
        old: Option<Arc<Statistics>>,
    ) -> Option<Arc<Statistics>> {
        let _line = t.statistics.line.lock().await;
        let now = t.statistics.get();
        if let Some(now) = now.filter(|n| old.as_ref().is_none_or(|o| !Arc::ptr_eq(o, n))) {
            return Some(now);
        }
        let Ok(s) = self.take_sample(t).await else {
            return old;
        };
        let s = Arc::new(s);
        t.statistics.put(Some(s.clone()));
        self.0.keep(self, t, s.bytes);
        Some(s)
    }

    async fn take_sample(&self, t: &Arc<Table>) -> Result<Statistics> {
        let uses: Vec<_> = t.parts.iter().map(|p| p.uses.clone()).collect();
        let changes = changes(&uses);
        let dictionaries = self.catalog().await?.packing.clone();
        let tr = self.0.handles[self.pick()].begin()?;
        let view = tr.snapshot();
        let counted = self.counted(&view, t).await?;
        let shares = shares(&counted);
        let ranges = |of: &dyn Fn(usize) -> KeyRange| -> Vec<(usize, usize, KeyRange)> {
            shares.iter().map(|&(p, n)| (p, n, of(p))).collect()
        };
        let sizes: Vec<_> = t
            .parts
            .iter()
            .map(|p| KeyRange::below(&p.rows))
            .map(|r| view.estimated_size(&r.begin, &r.end))
            .collect();
        let usable: Vec<usize> = (0..t.def.indexes.len())
            .filter(|&i| {
                let ix = &t.def.indexes[i];
                ix.is_ordinary() && ix.state == catalog::IndexState::Public
            })
            .collect();
        // All indexes at the same time.
        let entries = usable.iter().map(|&i| {
            let view = view.clone();
            let ranges = ranges(&|p| KeyRange::below(&t.parts[p].indexes[i].prefix));
            tokio::spawn(async move { Runs::read(&view, ranges).await })
        });
        let entries: Vec<_> = entries.collect();
        let mut size = 0;
        for s in sizes {
            size += s.await?;
        }
        let runs = Runs::read(&view, ranges(&|p| KeyRange::below(&t.parts[p].rows))).await?;
        let rows = if runs.complete && shares.len() == counted.len() {
            runs.rows as f64
        } else if t.def.counting == Counting::Counted {
            counted.iter().map(|n| n.max(&0)).sum::<i64>().max(1) as f64
        } else {
            (size as f64 / runs.each().max(1.0)).max(runs.rows as f64)
        };
        let mut s = Statistics {
            rows,
            row_bytes: runs.each(),
            entry_bytes: vec![0.0; t.def.indexes.len()],
            primary: vec![],
            indexes: vec![vec![]; t.def.indexes.len()],
            sample: vec![],
            follows: vec![],
            runs: vec![],
            columns: t.def.columns.iter().map(|_| OnceLock::new()).collect(),
            size,
            uses,
            changes,
            bytes: 0,
            used: AtomicBool::new(true),
            stale: AtomicBool::new(false),
        };
        let columns = t.def.primary_key.len();
        let prefix = |p: usize| t.parts[p].rows.len();
        s.primary = runs.distinct(&view, prefix, columns, true, rows).await?;
        for (i, read) in usable.into_iter().zip(entries) {
            let runs = read.await.map_err(|_| Error::Missing)??;
            let ix = &t.def.indexes[i];
            let prefix = |p: usize| t.parts[p].indexes[i].prefix.len();
            s.entry_bytes[i] = runs.each();
            s.indexes[i] = runs
                .distinct(&view, prefix, ix.columns.len(), ix.unique, rows)
                .await?;
        }
        s.fill(t, runs, &dictionaries);
        if t.parts.len() > 1 {
            s.join_parts(t);
        }
        Ok(s)
    }

    /// The number of rows of each part, 1 if it is not known.
    async fn counted(&self, view: &fdb::Snapshot, t: &Table) -> Result<Vec<i64>> {
        if t.def.counting != Counting::Counted {
            return Ok(vec![1; t.parts.len()]);
        }
        let mut out = vec![];
        for some in t.parts.chunks(100) {
            let reads: Vec<_> = some
                .iter()
                .map(|p| {
                    let r = KeyRange::below(&crate::key!(self.0.ks, "c", p.id));
                    view.get_range(&r.begin, &r.end, fdb::RangeOptions::all())
                })
                .collect();
            for read in reads {
                out.push(crate::counts::sum(&read.collect().await?)?);
            }
        }
        Ok(out)
    }

    /// Compares the tables in use with their statistics, for as long as there are any. Other
    /// servers change them too, which their sizes tell.
    async fn watch(engine: Weak<Engine>) {
        loop {
            tokio::time::sleep(CHECK).await;
            let Some(db) = engine.upgrade().map(Database) else {
                return;
            };
            let tables: Vec<Weak<Table>> = {
                let mut all = db.0.sampled.lock().unwrap_or_else(PoisonError::into_inner);
                all.drop_gone();
                if all.list.is_empty() {
                    all.watched = false;
                    return;
                }
                all.list.iter().map(|(t, _)| t.clone()).collect()
            };
            if db.0.speeds.is_due() {
                let all = tables.iter().filter_map(Weak::upgrade);
                let size = |t: &Arc<Table>| t.statistics.get().map_or(0, |s| s.size);
                if let Some(largest) = all.max_by_key(size) {
                    db.measure(&largest).await;
                }
            }
            for t in tables {
                let Some((t, s)) = t
                    .upgrade()
                    .and_then(|t| Some((t.clone(), t.statistics.get()?)))
                else {
                    continue;
                };
                if s.used.swap(false, Relaxed) && db.has_changed(&t, &s).await.unwrap_or(false) {
                    db.sample(&t, Some(s)).await;
                }
            }
        }
    }

    async fn has_changed(&self, t: &Table, s: &Statistics) -> Result<bool> {
        if s.changed() > 20.0 + s.rows / 5.0 {
            return Ok(true);
        }
        let tr = self.0.handles[self.pick()].begin()?;
        let view = tr.snapshot();
        let mut size = 0;
        for p in &t.parts {
            let r = KeyRange::below(&p.rows);
            size += view.estimated_size(&r.begin, &r.end).await?;
        }
        Ok(size.abs_diff(s.size) > s.size as u64 / 5 + 4096)
    }
}

impl Sampled {
    fn drop_gone(&mut self) {
        self.list
            .retain(|(t, _)| t.upgrade().is_some_and(|t| t.statistics.get().is_some()));
        self.bytes = self.list.iter().map(|(_, n)| n).sum();
    }
}

impl Engine {
    /// Notes that a table has statistics, and has others forgotten if that is too much. Those
    /// that were used since the last time stay.
    fn keep(&self, db: &Database, t: &Arc<Table>, bytes: usize) {
        let mut all = self.sampled.lock().unwrap_or_else(PoisonError::into_inner);
        all.list
            .retain(|(o, _)| !std::ptr::eq(o.as_ptr(), Arc::as_ptr(t)));
        all.list.push_back((Arc::downgrade(t), bytes));
        all.drop_gone();
        let mut chances = all.list.len();
        while all.bytes > self.most_sampled && all.list.len() > 1 {
            let Some((t, bytes)) = all.list.pop_front() else {
                break;
            };
            let used = |t: &Arc<Table>| {
                t.statistics
                    .get()
                    .is_some_and(|s| s.used.swap(false, Relaxed))
            };
            chances = chances.saturating_sub(1);
            if chances > 0 && t.upgrade().is_some_and(|t| used(&t)) {
                all.list.push_back((t, bytes));
                continue;
            }
            all.bytes -= bytes;
            if let Some(t) = t.upgrade() {
                t.statistics.put(None);
            }
        }
        if !std::mem::replace(&mut all.watched, true) {
            tokio::spawn(Database::watch(Arc::downgrade(&db.0)));
        }
    }
}

/// Divides the runs of a sample among the parts of a table: the more rows one has, the more.
fn shares(counts: &[i64]) -> Vec<(usize, usize)> {
    let total: i128 = counts.iter().map(|&n| n.max(0) as i128).sum();
    if counts.len() == 1 || total == 0 {
        return vec![(0, RUNS)];
    }
    let (mut next, mut seen, mut out) = (0, 0, vec![]);
    for (i, &n) in counts.iter().enumerate() {
        seen += n.max(0) as i128;
        let before = next;
        while next < RUNS && (2 * next as i128 + 1) * total < 2 * RUNS as i128 * seen {
            next += 1;
        }
        if next > before {
            out.push((i, next - before));
        }
    }
    out
}

/// Runs of neighbours from all over a table or an index, or all that there is if it is small.
struct Runs {
    list: Vec<Run>,
    rows: usize,
    bytes: usize,
    complete: bool,
}

struct Run {
    part: usize,
    batches: Vec<Arc<fdb::Batch>>,
    rows: usize,
    /// The share of the table that it stands for.
    share: f64,
}

impl Runs {
    /// Reads so many runs from each range.
    async fn read(view: &fdb::Snapshot, ranges: Vec<(usize, usize, KeyRange)>) -> Result<Runs> {
        let mut runs = Runs {
            list: vec![],
            rows: 0,
            bytes: 0,
            complete: true,
        };
        let whole = ranges.len() == 1;
        let size = |r: &KeyRange| view.estimated_size(&r.begin, &r.end);
        let sizes: Vec<_> = ranges.iter().map(|(.., r)| size(r)).collect();
        for ((part, n, range), size) in ranges.into_iter().zip(sizes) {
            let size = size.await?;
            let first = fdb::RangeOptions::first;
            let share = n as f64 / RUNS as f64;
            if size < SMALL && (whole || size < SMALL * n as i64 / (RUNS / 2) as i64) {
                let most = 1 << 16; // the estimate can be wrong
                let all = view.get_range(&range.begin, &range.end, first(most));
                let all = all.collect().await?;
                if all.len() < most {
                    runs.add(part, all, share);
                    continue;
                }
            }
            runs.complete = false;
            let mut starts = vec![range.begin.clone()];
            if size >= SMALL && n > 1 {
                let step = size / (4 * n as i64) + 1;
                let points = view.split_points(&range.begin, &range.end, step).await?;
                let (all, pieces) = (
                    points.len().saturating_sub(1),
                    points.len().min(n + 1).saturating_sub(1),
                );
                // In the middle of each piece, so that no place counts more than others.
                let inner = (0..pieces).map(|i| &points[(2 * i + 1) * all / (2 * pieces)]);
                let inner = inner.filter(|p| **p < range.end).cloned();
                if pieces > 1 {
                    starts = inner.collect();
                }
            }
            // Without places to begin at, the two ends have to do.
            let few = starts.len() < n.min(4);
            let length = ROWS / RUNS * if few { n / starts.len() } else { 1 };
            let ends = starts.iter().skip(1).chain([&range.end]);
            let mut reads: Vec<_> = starts
                .iter()
                .zip(ends)
                .map(|(begin, end)| view.get_range(begin, end, first(length)))
                .collect();
            if few {
                let o = first(length).reversed();
                reads.push(view.get_range(&range.begin, &range.end, o));
            }
            let share = share / reads.len() as f64;
            for read in reads {
                runs.add(part, read.collect().await?, share);
            }
        }
        Ok(runs)
    }

    fn add(&mut self, part: usize, run: fdb::Collected, share: f64) {
        let rows = run.len();
        self.rows += rows;
        let sizes = run.iter().map(|kv| kv.key.len() + kv.value.len());
        self.bytes += sizes.sum::<usize>();
        self.list.push(Run {
            part,
            batches: run.batches().into_iter().map(Arc::new).collect(),
            rows,
            share,
        });
    }

    /// The average size of an entry.
    fn each(&self) -> f64 {
        self.bytes as f64 / self.rows.max(1) as f64
    }

    /// Estimates how many different values the first 1, 2, ... columns of a key have, in so many
    /// rows. `prefix` is the length of what the keys of a part begin with.
    async fn distinct(
        &self,
        view: &fdb::Snapshot,
        prefix: impl Fn(usize) -> usize,
        columns: usize,
        unique: bool,
        rows: f64,
    ) -> Result<Vec<f64>> {
        let (mut differ, mut pairs) = (vec![0.0; columns], 0.0);
        let mut firsts = vec![];
        for run in &self.list {
            let prefix = prefix(run.part);
            let mut before: Option<(&[u8], Places)> = None;
            for kv in run.batches.iter().flat_map(|b| b.iter()) {
                let ends = ends(kv.key, prefix, columns)?;
                match &before {
                    None => firsts.push((kv.key, ends.clone())),
                    Some((key, old)) => {
                        pairs += 1.0;
                        let same = |i: usize| key[..old[i]] == kv.key[..ends[i]];
                        let from = (0..columns).find(|&i| !same(i)).unwrap_or(columns);
                        differ[from..].iter_mut().for_each(|n| *n += 1.0);
                    }
                }
                before = Some((kv.key, ends));
            }
        }
        // Where neighbours hardly ever differ, ask how much there is of the values met.
        let mut per_value = vec![0.0; columns];
        if pairs > ROWS as f64 / 2.0 && !self.complete {
            let mut sizes = vec![];
            for (key, ends) in &firsts {
                for (i, _) in differ.iter().enumerate().take_while(|(_, n)| **n < FEW) {
                    let r = KeyRange::below(&key[..ends[i]]);
                    sizes.push((i, view.estimated_size(&r.begin, &r.end)));
                }
            }
            for (i, size) in sizes {
                per_value[i] += size.await? as f64 / self.each().max(1.0) / firsts.len() as f64;
            }
        }
        let most = rows.max(1.0);
        let mut least = 1.0;
        for (n, per_value) in differ.iter_mut().zip(per_value) {
            *n = if per_value > (ROWS / RUNS) as f64 {
                rows / per_value
            } else {
                rows * (*n + 1.0) / (pairs + 1.0)
            };
            *n = n.max(least).min(most);
            least = *n;
        }
        if let Some(n) = differ.last_mut().filter(|_| unique) {
            *n = most;
        }
        Ok(differ)
    }
}

/// The places where the elements of a key end.
type Places = SmallVec<[usize; 8]>;

fn ends(key: &[u8], prefix: usize, columns: usize) -> Result<Places> {
    let mut r = Reader::new(key.get(prefix..).ok_or(Error::Corrupt("key"))?);
    let mut ends = Places::new();
    for _ in 0..columns {
        if r.stored_bytes()?.is_none() {
            r.element()?;
        }
        ends.push(key.len() - r.rest.len());
    }
    Ok(ends)
}

impl Statistics {
    /// Whether plans made with this should be made again.
    pub fn is_stale(&self) -> bool {
        if !self.used.load(Relaxed) {
            self.used.store(true, Relaxed);
        }
        self.stale.load(Relaxed) || self.uses.len() <= 4 && self.changed() > 200.0 + self.rows / 2.0
    }

    /// How many rows this server has changed since the sample was taken.
    fn changed(&self) -> f64 {
        changes(&self.uses).saturating_sub(self.changes) as f64
    }

    /// The parts may have the same values, so there can be fewer than each has by itself.
    fn join_parts(&mut self, t: &Table) {
        let of_sample = |columns: &[usize], n: &mut f64| {
            *n = n.min(self.of_sample(columns));
        };
        let (mut primary, mut indexes) = (self.primary.clone(), self.indexes.clone());
        let last = primary.len().saturating_sub(1);
        for (i, n) in primary[..last].iter_mut().enumerate() {
            of_sample(&t.def.primary_key[..=i], n);
        }
        for (ix, counts) in t.def.indexes.iter().zip(&mut indexes) {
            let unique = ix.unique as usize;
            for i in 0..counts.len().saturating_sub(unique) {
                of_sample(&ix.columns[..=i], &mut counts[i]);
            }
        }
        (self.primary, self.indexes) = (primary, indexes);
    }

    /// Takes up to `ROWS` rows from the runs, spread evenly, or fewer if they are large. What
    /// cannot be read is left out.
    fn fill(&mut self, t: &Arc<Table>, runs: Runs, dictionaries: &Arc<Dictionaries>) {
        let every: Vec<usize> = (0..t.def.columns.len()).collect();
        let access = Access::of_rows(t, &every, dictionaries);
        let single: Vec<OnceCell<Access>> = every.iter().map(|_| OnceCell::new()).collect();
        self.sample = every.iter().map(|_| vec![]).collect();
        let size = self.row_bytes as usize + t.def.columns.len() * size_of::<OwnedValue>();
        let most = ROWS.min(MOST_BYTES / size + 1);
        let whole = runs.rows <= most;
        let mut arena = Arena::new(MOST_BYTES * 8);
        for run in runs.list {
            self.runs.push(self.follows.len());
            let wanted = (most as f64 * run.share).ceil() as usize;
            // Rows that are chosen from more come in groups of neighbours too.
            let (group, groups) = if whole || run.rows <= wanted {
                (run.rows, 1)
            } else {
                (4, wanted.div_ceil(4))
            };
            let start = |g: usize| g * run.rows / groups;
            let (mut g, mut at, mut last) = (0, 0, None);
            for b in run.batches {
                let n = b.len();
                let rows = RowBatch {
                    part: run.part as u32,
                    rows: Rows::Range(b, 0, n as u32),
                    entries: false,
                    apart: vec![],
                };
                for i in 0..n {
                    g += (at >= start(g) + group) as usize;
                    if g < groups
                        && at >= start(g)
                        && self.bytes < 2 * MOST_BYTES
                        && self.add(t, (&rows, i), &access, &single, dictionaries, &arena)
                    {
                        self.follows.push(last.is_some_and(|last| last + 1 == at));
                        last = Some(at);
                    }
                    at += 1;
                    arena.reset();
                }
            }
        }
    }

    fn add(
        &mut self,
        t: &Arc<Table>,
        (rows, i): (&RowBatch, usize),
        access: &Access,
        single: &[OnceCell<Access>],
        dictionaries: &Arc<Dictionaries>,
        arena: &Arena,
    ) -> bool {
        if rows.stored(i).is_none_or(|(_, v)| is_cut(v)) {
            return false;
        }
        let mut row = vec![Value::NULL; access.columns()];
        if rows.read(access, i, arena, &mut row).is_err() {
            // A long value is apart, or one is compressed with an unknown dictionary.
            for (c, v) in row.iter_mut().enumerate() {
                let one = single[c].get_or_init(|| Access::of_rows(t, &[c], dictionaries));
                let mut out = [Value::NULL];
                *v = match rows.read(one, i, arena, &mut out) {
                    Ok(()) => out[0],
                    Err(_) => unknown(&t.def.columns[c]),
                };
            }
        }
        for (v, all) in row.iter().zip(&mut self.sample) {
            let v = shortened(v).to_owned();
            self.bytes += size_of::<OwnedValue>() + 2 * v.s.len();
            all.push(v);
        }
        true
    }

    /// The values of a column as keys. It is made when somebody asks for it.
    fn column(&self, c: usize) -> Option<&Column> {
        let column = self.columns.get(c)?;
        Some(column.get_or_init(|| Column {
            steps: self.steps(c).unwrap_or_default(),
            ..self.together(&[c])
        }))
    }

    fn steps(&self, c: usize) -> Option<Vec<f64>> {
        let all = &self.sample[c];
        let firsts = self.runs.iter().filter_map(|&i| all.get(i));
        let mut steps = firsts
            .map(|v| number_of(&v.get()))
            .collect::<Option<Vec<f64>>>()?;
        if steps.first() > steps.last() {
            steps.reverse();
        }
        (steps.len() >= RUNS / 2 && steps.is_sorted()).then_some(steps)
    }

    /// Estimates how many different values some columns have together, without NULL.
    pub fn distinct(&self, t: &Table, columns: &[usize]) -> f64 {
        let begins = |key: &[usize]| {
            key.len() >= columns.len() && columns.iter().all(|c| key[..columns.len()].contains(c))
        };
        let n = columns.len();
        let counts =
            |key: &[usize], counts: &[f64]| begins(key).then_some(*counts.get(n.wrapping_sub(1))?);
        let of_indexes = t.def.indexes.iter().zip(&self.indexes);
        let of_indexes = of_indexes
            .filter(|(ix, _)| (0..n).all(|i| ix.prefix(i) == 0))
            .filter_map(|(ix, n)| counts(&ix.columns, n));
        let of_keys = counts(&t.def.primary_key, &self.primary);
        if let Some(n) = of_keys.into_iter().chain(of_indexes).reduce(f64::max) {
            return n;
        }
        match columns {
            [] => 1.0,
            &[c] => self.column(c).map_or(1.0, |c| c.distinct),
            _ => self.of_sample(columns),
        }
    }

    fn of_sample(&self, columns: &[usize]) -> f64 {
        self.together(columns).distinct
    }

    /// The values of some columns together.
    fn together(&self, columns: &[usize]) -> Column {
        let keys = (0..self.follows.len()).map(|i| {
            let mut key = vec![];
            let values = || columns.iter().map(|&c| &self.sample[c][i]);
            values().for_each(|v| put_value(&mut key, &v.get(), 0));
            (columns.len() > 1 || values().any(|v| v.kind != Kind::Null)).then_some(key)
        });
        Column::new(keys.collect(), &self.follows, self.rows)
    }

    /// Estimates how many different ones there are among keys made of the rows of the sample.
    pub fn different(&self, keys: Vec<Vec<u8>>) -> f64 {
        let keys = keys.into_iter().map(Some).collect();
        Column::new(keys, &self.follows, self.rows).distinct
    }

    /// Whether some values of a column are in many more rows than others.
    pub fn varies(&self, c: usize) -> bool {
        self.column(c).is_some_and(|c| c.values_often > 0)
    }

    /// The share of rows that have NULL in a column.
    pub fn nulls(&self, c: usize) -> f64 {
        let all = self.follows.len().max(1) as f64;
        self.column(c)
            .filter(|_| !self.follows.is_empty())
            .map_or(0.0, |x| 1.0 - x.rows() as f64 / all)
    }

    /// The share of rows that have a value, one that the column can have.
    pub fn equal(&self, c: usize, v: &Value) -> f64 {
        let all = self.follows.len() as f64;
        let Some(x) = self.column(c).filter(|x| !x.ends.is_empty()) else {
            return 0.0;
        };
        let mut key = vec![];
        put_value(&mut key, v, 0);
        let (from, to) = (x.below(&key, false), x.below(&key, true));
        let found = x.rows_below(to) - x.rows_below(from);
        if to - from > x.often as usize || all >= self.rows {
            return found as f64 / all;
        }
        // The values that are rare share the rows that the others leave.
        let rare = (x.distinct - x.values_often as f64).max(1.0);
        (x.rows_of_rare as f64).max(0.5) / all / rare
    }

    /// The share of rows whose value lies within limits, ones that the column can have.
    pub fn between(&self, c: usize, low: Option<&Bound>, high: Option<&Bound>) -> f64 {
        // Whether the limit comes after what is equal to it.
        let limit = |b: &Bound, after: bool| {
            let mut key = b.place();
            if b.begins && after {
                key.push(0xff);
            }
            (key, after)
        };
        let low = low.map(|b| limit(b, !b.inclusive));
        self.part(c, low, high.map(|b| limit(b, b.inclusive)))
    }

    /// The same for keys, each with whether the limit comes after it.
    fn part(&self, c: usize, low: Option<Limit>, high: Option<Limit>) -> f64 {
        let all = self.follows.len() as f64;
        let Some(x) = self.column(c).filter(|x| !x.ends.is_empty()) else {
            return 0.0;
        };
        let place = |(key, after): &Limit| x.rows_below(x.below(key, *after));
        let from = low.as_ref().map_or(0, place);
        let to = high.as_ref().map_or(x.rows(), place);
        let found = to.saturating_sub(from);
        if all >= self.rows {
            return found as f64 / all;
        }
        // Rows that lie in the order of the column are in few of the runs, or between them.
        let few = if x.steps.is_empty() {
            0
        } else {
            2 * ROWS / RUNS
        };
        if let (true, Some(low), Some(high)) = (found as usize <= few, low, high)
            && let Some(share) = x.narrow(low, high, all)
        {
            return share.max(0.5 / self.rows);
        }
        // What no row of a sample has can still be in some.
        (found as f64).max(0.5) / all
    }

    /// The least and the greatest value of a column in the sample.
    pub fn ends(&self, c: usize) -> Option<Ends> {
        let x = self.column(c).filter(|x| !x.ends.is_empty())?;
        let v = self.sample[c].iter().find(|v| v.kind != Kind::Null)?;
        Some(Ends {
            kind: (v.kind, v.scale),
            least: x.get(0).to_vec(),
            greatest: x.get(x.ends.len() - 1).to_vec(),
        })
    }

    /// The share of rows whose value lies between the ends of another column, and that of the
    /// rows of the sample which `of` chooses. Nothing if the two have different types.
    pub fn within(&self, c: usize, other: &Ends, of: Option<&[bool]>) -> Option<(f64, f64)> {
        if self.ends(c)?.kind != other.kind {
            return None;
        }
        let Ends {
            least, greatest, ..
        } = other;
        let all = self.part(
            c,
            Some((least.clone(), false)),
            Some((greatest.clone(), true)),
        );
        let Some(of) = of else {
            return Some((all, all));
        };
        let (mut chosen, mut inside, mut key) = (0, 0, vec![]);
        for (v, _) in self.sample[c].iter().zip(of).filter(|(_, of)| **of) {
            key.clear();
            put_value(&mut key, &v.get(), 0);
            chosen += 1;
            inside += (key >= *least && key <= *greatest) as u32;
        }
        Some((all, inside as f64 / chosen.max(1) as f64))
    }
}

/// A key, and whether what is equal to it is before the limit.
type Limit = (Vec<u8>, bool);

/// Between which values those of a column lie.
pub struct Ends {
    kind: (Kind, u8),
    least: Vec<u8>,
    greatest: Vec<u8>,
}

/// A value as a number, if the numbers of its kind have an even distance.
fn number_of(v: &Value) -> Option<f64> {
    let mut key = vec![];
    put_value(&mut key, v, 0);
    number(&key)
}

fn number(key: &[u8]) -> Option<f64> {
    let (n, negative) = Reader::new(key).integer().ok()??;
    Some(if negative { n as i64 as f64 } else { n as f64 })
}

/// Stands for a value that was not read, because it is long: it is not NULL at least.
fn unknown(c: &catalog::Column) -> Value<'static> {
    let (kind, scale) = c.text_kind();
    Value {
        scale,
        ..Value::text_of(
            if c.kind == ColumnType::Json {
                Kind::Null
            } else {
                kind
            },
            &[],
        )
    }
}

/// The beginning of a long text is enough for estimates. Documents would be broken.
fn shortened<'a>(v: &Value<'a>) -> Value<'a> {
    match v.kind {
        Kind::Json if v.s.len() > 16 * MOST_TEXT => Value::NULL,
        Kind::String | Kind::Bytes if v.s.len() > MOST_TEXT => {
            let inner = |&n: &usize| v.kind == Kind::String && v.s[n] & 0xc0 == 0x80;
            let n = (0..=MOST_TEXT).rev().find(|n| !inner(n)).unwrap_or(0);
            Value { s: &v.s[..n], ..*v }
        }
        _ => *v,
    }
}

/// How many different keys there are in a list in order, and how many of them only once.
fn repeats<'a>(keys: impl Iterator<Item = &'a [u8]>) -> (usize, usize) {
    let (mut different, mut single, mut before, mut times) = (0, 0, None, 0);
    for k in keys {
        if before == Some(k) {
            times += 1;
            single -= (times == 2) as usize;
        } else {
            (before, times) = (Some(k), 1);
            (different, single) = (different + 1, single + 1);
        }
    }
    (different, single)
}

/// Estimates how many different values there are among `all` from those of a sample, by how many
/// occur only once (Haas and Stokes, estimator Duj1).
fn estimate(sample: usize, different: usize, single: usize, all: f64) -> f64 {
    let (n, d, one) = (sample as f64, different as f64, single as f64);
    if all <= n || single == 0 {
        d.max(1.0)
    } else if single == sample {
        all
    } else {
        (n * d / (n - one + one * n / all)).max(d).min(all)
    }
}

impl Column {
    /// Makes it from the keys of the rows of a sample, and of how many rows that is one.
    fn new(all: Vec<Option<Vec<u8>>>, follows: &[bool], rows: f64) -> Column {
        let sample = all.len();
        let (mut pairs, mut begins, mut present) = (0, 0, 0);
        let mut keys: Vec<(Vec<u8>, u32)> = vec![];
        let mut before = false;
        for (k, &follows) in all.into_iter().zip(follows) {
            pairs += follows as usize;
            let Some(k) = k else {
                before = false;
                continue;
            };
            present += 1;
            match keys.last_mut() {
                Some((last, n)) if follows && before && *last == k => *n += 1,
                _ => {
                    begins += follows as usize;
                    keys.push((k, 1));
                }
            }
            before = true;
        }
        keys.sort_unstable();
        let mut c = Column::default();
        let mut sum = 0;
        for (k, n) in &keys {
            sum += n;
            c.keys.extend_from_slice(k);
            c.ends.push((c.keys.len() as u32, sum));
        }
        let different = repeats(c.iter());
        // In how many places the table has a value that the row before does not have.
        let share = present as f64 / sample.max(1) as f64;
        let places = (begins + 1) as f64 / (pairs + 1) as f64;
        let places = rows * places.min(share);
        c.distinct = if sample as f64 >= rows {
            (different.0 as f64).max(1.0)
        } else {
            estimate(keys.len(), different.0, different.1, places)
        };
        c.find_often(&keys);
        c
    }

    fn find_often(&mut self, keys: &[(Vec<u8>, u32)]) {
        let average = self.ends.len() as f64 / self.distinct;
        self.often = if average < 4.0 {
            4 + 2 * average as u32
        } else {
            0
        };
        for same in keys.chunk_by(|a, b| a.0 == b.0) {
            // Neighbours count as one.
            if same.len() > self.often as usize {
                self.values_often += 1;
            } else {
                self.rows_of_rare += same.iter().map(|(_, n)| n).sum::<u32>();
            }
        }
    }

    /// The share of rows between two numbers that the sample has few or no rows for: as if the
    /// values around them were spread evenly.
    fn narrow(&self, low: Limit, high: Limit, rows: f64) -> Option<f64> {
        let at = |(key, after): &Limit| Some(number(key)? + *after as u8 as f64);
        let (from, to) = (at(&low)?, at(&high)?);
        let step = |n: f64| {
            let i = self.steps.partition_point(|s| *s <= n);
            let (a, b) = (*self.steps.get(i.checked_sub(1)?)?, *self.steps.get(i)?);
            Some(i as f64 + (n - a) / (b - a))
        };
        if !self.steps.is_empty() {
            return Some((step(to)? - step(from)?).max(0.0) / self.steps.len() as f64);
        }
        let i = self.below(&low.0, true);
        if i == 0 || i == self.ends.len() {
            return None;
        }
        let (a, b) = (number(self.get(i - 1))?, number(self.get(i))?);
        Some(((to - from) / (b - a)).clamp(0.0, 1.0) / rows)
    }

    fn rows(&self) -> u32 {
        self.rows_below(self.ends.len())
    }

    /// How many rows have the first `n` keys.
    fn rows_below(&self, n: usize) -> u32 {
        n.checked_sub(1).map_or(0, |i| self.ends[i].1)
    }

    fn get(&self, i: usize) -> &[u8] {
        let from = i.checked_sub(1).map_or(0, |i| self.ends[i].0);
        &self.keys[from as usize..self.ends[i].0 as usize]
    }

    fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.ends.len()).map(|i| self.get(i))
    }

    /// How many keys are less than another, or equal too.
    fn below(&self, key: &[u8], with_equal: bool) -> usize {
        let (mut from, mut to) = (0, self.ends.len());
        while from < to {
            let middle = (from + to) / 2;
            let k = self.get(middle);
            if k < key || with_equal && k == key {
                from = middle + 1;
            } else {
                to = middle;
            }
        }
        from
    }
}
