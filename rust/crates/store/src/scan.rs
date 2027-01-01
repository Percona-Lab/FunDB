//! Reads of single rows and of ranges.
//!
//! Their first requests are on their way when they are made, so several can be started before any
//! is waited for. Rows come in batches, as FoundationDB sends them, and are read from its memory.

use crate::Error;
use crate::access::{Access, Apart, Key, RowBatch, Rows};
use crate::failure::{Failure, Result};
use crate::keys::{KeyRange, joined};
use crate::locks::Hold;
use crate::row::{READ_APART, parts_of};
use crate::spans::Spans;
use crate::txn::Txn;
use crate::value::Value;
use fundb_fdb as fdb;
use smallvec::SmallVec;
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;

/// Whether the rows that a statement reads get locked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowLock {
    #[default]
    None,
    /// It waits for their owners.
    Wait,
    /// It fails if somebody else has one.
    NoWait,
    /// It leaves out rows that others have. The transaction then relies only on the rows it gets
    /// and not on the range, in which others are at work.
    Skip,
    /// As `Wait`, but it shares the locks with others who also share them. So readers do not wait
    /// for each other, but for those who change the rows, and these for them.
    Share,
    ShareNoWait,
    ShareSkip,
}

impl RowLock {
    fn hold(self) -> Hold {
        match self {
            RowLock::Share | RowLock::ShareNoWait | RowLock::ShareSkip => Hold::Shared,
            _ => Hold::Alone,
        }
    }

    fn waits(self) -> bool {
        matches!(self, RowLock::Wait | RowLock::Share)
    }

    fn skips(self) -> bool {
        matches!(self, RowLock::Skip | RowLock::ShareSkip)
    }
}

/// How to read.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadOptions {
    /// Makes the transaction conflict with those who change what it reads. Otherwise it reads
    /// its snapshot.
    pub locking: bool,
    /// This is only for locking reads.
    pub lock: RowLock,
    /// Keeps other transactions from committing that lock the same rows without waiting for this
    /// one: a row can stand for data elsewhere.
    pub guard: bool,
    pub reverse: bool,
    /// The most rows, 0 for all.
    pub limit: usize,
    /// The caller may stop early, so the first batches are small. Rows are locked one by one
    /// then.
    pub partial: bool,
    /// The transaction does not read the same again as far as the caller knows. What it does read
    /// twice costs more, the rest does not stay in memory.
    pub once: bool,
}

impl ReadOptions {
    /// Where the ranges belong that it reads.
    fn spans<'t>(&self, t: &'t mut Txn) -> &'t mut Spans {
        match self.lock.skips() {
            true => &mut t.statement.looked,
            false => &mut t.statement.spans,
        }
    }
}

/// A row that is being read.
#[must_use = "the read is cancelled when this is dropped"]
pub struct Point {
    part: u32,
    key: Key,
    view: fdb::Snapshot,
    /// Nothing if the row is left out.
    reply: Option<fdb::Reply<Option<fdb::Value>>>,
}

impl Txn {
    /// Starts reading the row with a complete primary key, in the order of its columns. `access`
    /// has to be one of rows. If the row is to be locked, this waits for the lock.
    pub async fn point(
        &mut self,
        access: &Access,
        part: usize,
        primary: &[Value<'_>],
        o: &ReadOptions,
    ) -> Result<Point> {
        let key = access.key(part, primary);
        self.point_at(access, part, key, o).await
    }

    async fn point_at(
        &mut self,
        access: &Access,
        part: usize,
        key: Key,
        o: &ReadOptions,
    ) -> Result<Point> {
        self.depend_on(&access.table);
        let mut point = Point {
            part: part as u32,
            view: self.tr.snapshot(),
            reply: None,
            key,
        };
        if o.lock != RowLock::None {
            let wait = o.lock.waits();
            match self.lock_key(&point.key, o.lock.hold(), wait).await {
                Err(Failure::NoWait) if o.lock.skips() => return Ok(point),
                r => r?,
            }
        }
        self.work.requests += 1;
        if o.locking {
            // FoundationDB notes this read by itself, which is cheaper than telling it
            // afterwards.
            self.statement.spans.add_key(&point.key, true);
            point.reply = Some(self.tr.get(&point.key));
            if o.guard {
                self.guard(&point.key);
            }
        } else {
            let view = self.view(&access.table, false).await?;
            point.view = if o.once { view.once() } else { view };
            point.reply = Some(point.view.get(&point.key));
        }
        Ok(point)
    }

    /// Returns all keys and values in a range as they are stored, which is for checks.
    pub async fn stored(&mut self, r: &KeyRange, limit: usize) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let all = fdb::RangeOptions::first(limit);
        let all = self.tr.snapshot().get_range(&r.begin, &r.end, all);
        let all = all.collect().await?;
        let copy = |kv: fdb::KeyValue| (kv.key.to_vec(), kv.value.to_vec());
        Ok(all.iter().map(copy).collect())
    }

    /// Starts reading the rows with keys in some ranges, each of a part of the table, in this
    /// order. The ranges come from `Access`.
    pub async fn scan<'p>(
        &mut self,
        access: &'p Access,
        ranges: impl IntoIterator<Item = (usize, KeyRange)>,
        o: &ReadOptions,
    ) -> Result<Scan<'p>> {
        self.depend_on(&access.table);
        let mut scan = Scan {
            access,
            o: *o,
            ranges: ranges.into_iter().collect(),
            at: None,
            given: 0,
            ahead: if o.partial { 8 } else { READ_AHEAD },
            divided: true,
        };
        scan.ranges.retain(|(_, r)| r.begin < r.end);
        scan.open(self).await?;
        Ok(scan)
    }
}

impl Point {
    /// Waits for the row. The batch is empty if there is none.
    pub async fn row(self, t: &mut Txn, access: &Access) -> Result<RowBatch> {
        let mut batch = RowBatch {
            part: self.part,
            rows: Rows::None,
            entries: false,
            apart: vec![],
        };
        let Some(reply) = self.reply else {
            return Ok(batch);
        };
        let Some(value) = reply.await? else {
            return Ok(batch);
        };
        t.work.rows += 1;
        t.work.read += (self.key.len() + value.len()) as u64;
        access.table.parts[self.part as usize].uses.note_read(1);
        batch.rows = Rows::One(self.key, value);
        fetch_apart(t, access, &self.view, &mut batch).await?;
        Ok(batch)
    }
}

/// How many rows an index scan asks for at once. The requests take memory, and more do not make
/// it faster, as this many already keep FoundationDB's client busy.
const READ_AHEAD: usize = 128;

/// A row that an index has led to.
struct Pending {
    entry: Key,
    key: Key,
    reply: fdb::Reply<Option<fdb::Value>>,
}

/// The range that is being read.
struct Current {
    part: usize,
    range: KeyRange,
    view: fdb::Snapshot,
    rows: fdb::Rows,
    /// What came last, and how much of it was used.
    batch: Option<(Arc<fdb::Batch>, usize)>,
    drained: bool,
    pending: VecDeque<Pending>,
    /// The part of the range that was given to the caller, for reads that rely on it, and the
    /// statement that does.
    span: Option<(usize, u64)>,
    /// The most rows, 0 for all, and how many there were.
    limit: usize,
    total: usize,
    /// The keys in the range of the last rows given, if there is a span.
    last: Given,
    /// The last key before these.
    before: Option<Key>,
}

/// The keys of rows that the caller has got.
enum Given {
    Range(Arc<fdb::Batch>, usize, usize),
    Keys(Vec<Key>),
}

impl Given {
    fn len(&self) -> usize {
        match self {
            Given::Range(_, from, to) => to - from,
            Given::Keys(list) => list.len(),
        }
    }

    fn key(&self, i: usize) -> Option<&[u8]> {
        match self {
            Given::Range(b, from, to) if from + i < *to => b.get(from + i).map(|kv| kv.key),
            Given::Range(..) => None,
            Given::Keys(list) => list.get(i).map(|k| &k[..]),
        }
    }

    fn last(&self) -> Option<&[u8]> {
        self.len().checked_sub(1).and_then(|i| self.key(i))
    }
}

/// A read of ranges that is under way.
#[must_use = "the read is cancelled when this is dropped"]
pub struct Scan<'p> {
    access: &'p Access,
    o: ReadOptions,
    ranges: VecDeque<(usize, KeyRange)>,
    at: Option<Current>,
    given: usize,
    ahead: usize,
    /// Rows of the last batch may have parts that are stored apart.
    divided: bool,
}

impl Scan<'_> {
    /// Begins with the next range.
    async fn open(&mut self, t: &mut Txn) -> Result<()> {
        let left = self.o.limit.saturating_sub(self.given);
        if self.o.limit > 0 && left == 0 {
            self.ranges.clear();
        }
        let Some((part, range)) = self.ranges.pop_front() else {
            self.at = None;
            return Ok(());
        };
        let o = &self.o;
        let view = t.view(&self.access.table, o.locking).await?;
        let view = if o.once { view.once() } else { view };
        let how = fdb::RangeOptions {
            // Rows that are left out do not count.
            limit: if o.lock.skips() { 0 } else { left },
            mode: if o.partial {
                fdb::Mode::Iterator
            } else {
                fdb::Mode::WantAll
            },
            reverse: o.reverse,
        };
        t.work.requests += 1;
        self.at = Some(Current {
            part,
            rows: view.get_range(&range.begin, &range.end, how),
            range,
            view,
            batch: None,
            drained: false,
            pending: VecDeque::new(),
            span: o.locking.then(|| (o.spans(t).add_range(), t.number)),
            limit: how.limit,
            total: 0,
            last: Given::Keys(vec![]),
            before: None,
        });
        Ok(())
    }

    /// Whether the index leads to the rows.
    fn looks_up(&self, part: usize) -> bool {
        self.access.index.is_some() && self.access.plan(part).entries.is_none()
    }

    /// Returns the next rows, or nothing at the end. What a locking read has returned counts as
    /// used, see `stop`.
    pub async fn next_batch(&mut self, t: &mut Txn) -> Result<Option<RowBatch>> {
        loop {
            let Some(at) = &self.at else { return Ok(None) };
            let found = if self.looks_up(at.part) {
                self.next_found(t).await?
            } else {
                self.next_read(t).await?
            };
            let Some(at) = &mut self.at else {
                return Ok(None);
            };
            if let Some(mut batch) = found {
                if batch.is_empty() {
                    continue; // all of them were left out
                }
                let n = batch.len();
                self.given += n;
                t.work.rows += n as u64;
                let size = (0..n).filter_map(|i| batch.stored(i));
                t.work.read += size.map(|(k, v)| k.len() + v.len()).sum::<usize>() as u64;
                let p = &self.access.table.parts[at.part];
                let uses = self.access.index.map_or(&p.uses, |ix| &p.indexes[ix].uses);
                uses.note_read(n);
                t.pace().await?;
                if self.divided {
                    fetch_apart(t, self.access, &at.view, &mut batch).await?;
                }
                if self.o.lock.skips() && self.o.limit > 0 && self.given >= self.o.limit {
                    self.ranges.clear();
                    self.at = None;
                }
                return Ok(Some(batch));
            }
            // The scan did not look further than its last key if it had a limit.
            let whole = at.limit == 0 || at.total < at.limit;
            if let Some((span, number)) = at.span
                && number == t.number
                && whole
            {
                let r = &at.range;
                self.o.spans(t).set_range(span, &r.begin, &r.end);
                t.statement.open |= at.total == 0;
            }
            self.open(t).await?;
        }
    }

    /// Returns rows, or entries of an index, as they come.
    async fn next_read(&mut self, t: &mut Txn) -> Result<Option<RowBatch>> {
        let Some(at) = &mut self.at else {
            return Ok(None);
        };
        if at.batch.as_ref().is_none_or(|(b, used)| *used == b.len()) {
            if at.batch.is_some() {
                t.work.requests += 1;
            }
            match at.rows.next_batch().await? {
                Some(b) => at.batch = Some((Arc::new(b), 0)),
                None => return Ok(None),
            }
        }
        let Some((batch, used)) = &mut at.batch else {
            return Ok(None);
        };
        let (from, mut to) = (*used, batch.len());
        let entries = self.access.index.is_some();
        self.divided = !entries;
        let locks = self.o.lock != RowLock::None;
        if locks && (self.o.partial || self.o.lock.skips()) {
            to = from + 1;
        } else if !entries {
            let n;
            (n, self.divided) = fitting(self.access, at.part, batch, from)?;
            to = from + n;
        }
        *used = to;
        let batch = batch.clone();
        let rows = RowBatch {
            part: at.part as u32,
            rows: Rows::Range(batch.clone(), from as u32, to as u32),
            entries,
            apart: vec![],
        };
        if locks {
            let found = (from..to).filter_map(|i| batch.get(i));
            let locked = if entries {
                let mut keys = Vec::with_capacity(to - from);
                for kv in found {
                    keys.push(row_key(self.access, at.part, kv.key, kv.value)?);
                }
                lock(t, keys.iter().map(|k| &k[..]), &self.o).await?
            } else {
                lock(t, found.map(|kv| kv.key), &self.o).await?
            };
            if !locked {
                return Ok(Some(nothing(at.part)));
            }
        }
        at.cover(t, &self.o, Given::Range(batch, from, to), to - from);
        Ok(Some(rows))
    }

    /// Returns rows to which the index has led, as many as are there.
    async fn next_found(&mut self, t: &mut Txn) -> Result<Option<RowBatch>> {
        self.fill(t).await?;
        let Some(at) = &mut self.at else {
            return Ok(None);
        };
        if at.pending.is_empty() {
            return Ok(None);
        }
        // A locking read relies on each row that it returns, see `stop`.
        let single = self.o.locking && (self.o.partial || self.o.lock.skips());
        let most = if single { 1 } else { usize::MAX };
        let (pending, plan) = (&mut at.pending, &self.access.plan(at.part).rows);
        let mut list: Vec<(Key, fdb::Value)> = Vec::with_capacity(pending.len().min(most));
        let (mut entries, mut apart) = (vec![], 0);
        let relies = at.span.is_some();
        poll_fn(|cx| {
            while let Some(p) = pending.front_mut()
                && list.len() < most
                && apart < READ_APART
            {
                match Pin::new(&mut p.reply).poll(cx) {
                    Poll::Pending if list.is_empty() => return Poll::Pending,
                    Poll::Pending => break,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(Failure::from(e))),
                    Poll::Ready(Ok(None)) => {
                        let ix = self
                            .access
                            .index
                            .map_or(0, |i| self.access.table.parts[at.part].indexes[i].id);
                        let table = self.access.table.clone();
                        return Poll::Ready(Err(Failure::MissingRow(table, ix)));
                    }
                    Poll::Ready(Ok(Some(v))) => {
                        apart += plan.lacks(&v, |_, _| ())?;
                        if let Some(p) = pending.pop_front() {
                            list.push((p.key, v));
                            if relies {
                                entries.push(p.entry);
                            }
                        }
                    }
                }
            }
            Poll::Ready(Ok(()))
        })
        .await?;
        if self.o.lock != RowLock::None {
            let keys: SmallVec<[&Key; 8]> = list.iter().map(|(k, _)| k).collect();
            let locked = lock(t, keys.iter().map(|k| &k[..]), &self.o).await;
            if !self.o.lock.skips() {
                keys.iter()
                    .for_each(|k| t.statement.spans.add_key(k, false));
            }
            if !locked? {
                return Ok(Some(nothing(at.part)));
            }
        } else if self.o.locking {
            list.iter()
                .for_each(|(k, _)| t.statement.spans.add_key(k, false));
        }
        at.cover(t, &self.o, Given::Keys(entries), list.len());
        Ok(Some(RowBatch {
            part: at.part as u32,
            rows: Rows::Found(list),
            entries: false,
            apart: vec![],
        }))
    }

    /// Asks for the rows of the next entries. Once half of them have been used it asks for more,
    /// which then arrive while the caller works on the others.
    async fn fill(&mut self, t: &mut Txn) -> Result<()> {
        let Some(at) = &mut self.at else {
            return Ok(());
        };
        if at.drained || at.pending.len() > self.ahead / 2 {
            return Ok(());
        }
        if at.total > 0 {
            self.ahead = (2 * self.ahead).min(READ_AHEAD); // the caller goes on
        }
        while at.pending.len() < self.ahead {
            let Some((batch, used)) = at.batch.take_if(|(b, used)| *used < b.len()) else {
                if at.batch.take().is_some() {
                    t.work.requests += 1;
                }
                match at.rows.next_batch().await? {
                    Some(b) => at.batch = Some((Arc::new(b), 0)),
                    None => {
                        at.drained = true;
                        break;
                    }
                }
                continue;
            };
            let to = batch.len().min(used + self.ahead - at.pending.len());
            for kv in (used..to).filter_map(|i| batch.get(i)) {
                let key = row_key(self.access, at.part, kv.key, kv.value)?;
                let reply = at.view.get(&key);
                let entry = if at.span.is_some() {
                    Key::from_slice(kv.key)
                } else {
                    Key::new()
                };
                at.pending.push_back(Pending { entry, key, reply });
                t.work.requests += 1;
            }
            at.batch = Some((batch, to));
        }
        Ok(())
    }

    /// Asks for the rows of the first entries of an index, so that those of many scans come
    /// together. Returns for how many rows it has asked, or nothing if there are no entries yet
    /// and it was not to wait for them.
    pub async fn ahead(&mut self, t: &mut Txn, wait: bool) -> Result<Option<usize>> {
        if self.at.as_ref().is_none_or(|at| !self.looks_up(at.part)) {
            return Ok(Some(0));
        }
        let ready = {
            let mut fill = pin!(self.fill(t));
            poll_fn(|cx| match fill.as_mut().poll(cx) {
                Poll::Pending if !wait => Poll::Ready(Ok(false)),
                p => p.map_ok(|()| true),
            })
            .await?
        };
        let asked = self.at.as_ref().map_or(0, |at| at.pending.len());
        Ok((ready || asked > 0).then_some(asked))
    }

    /// Ends the scan early: of the last batch the caller has looked at `used` rows only. The
    /// transaction then does not rely on the others.
    pub fn stop(mut self, t: &mut Txn, used: usize) {
        let Some(at) = self.at.take() else { return };
        let Some((span, number)) = at.span else {
            return;
        };
        if number != t.number || used >= at.last.len() {
            return;
        }
        let last = match used.checked_sub(1) {
            Some(i) => at.last.key(i),
            None => at.before.as_deref(),
        };
        match last {
            Some(key) => at.rely(t, &self.o, span, key),
            None => self.o.spans(t).unset_range(span),
        }
    }
}

impl Current {
    /// Notes that the caller gets `n` rows with these keys.
    fn cover(&mut self, t: &mut Txn, o: &ReadOptions, given: Given, n: usize) {
        self.total += n;
        let Some((span, number)) = self.span else {
            return;
        };
        let before = std::mem::replace(&mut self.last, given);
        self.before = before.last().map(Key::from_slice).or(self.before.take());
        if number == t.number
            && let Some(key) = self.last.last()
        {
            self.rely(t, o, span, key);
            // No other row can have a key that is complete.
            let r = &self.range;
            t.statement.open |= key != r.begin || KeyRange::below(key).end != r.end;
        }
    }

    /// Has the transaction rely on the range up to a key.
    fn rely(&self, t: &mut Txn, o: &ReadOptions, span: usize, key: &[u8]) {
        let r = &self.range;
        if o.reverse {
            o.spans(t).set_range(span, key, &r.end);
        } else {
            let end = joined(key, &[0]);
            o.spans(t).set_range(span, &r.begin, &end);
        }
    }
}

fn nothing(part: usize) -> RowBatch {
    RowBatch {
        part: part as u32,
        rows: Rows::None,
        entries: false,
        apart: vec![],
    }
}

/// The key of the row that has an entry in the index.
fn row_key(access: &Access, part: usize, key: &[u8], value: &[u8]) -> Result<Key> {
    let Some(ix) = access.index else {
        return Ok(Key::from_slice(key));
    };
    let p = &access.table.parts[part];
    let ix = &p.indexes[ix];
    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(vec![]) };
    }
    BUFFER.with_borrow_mut(|out| {
        out.clear();
        out.extend_from_slice(&p.rows);
        let key = key.get(ix.prefix.len()..).unwrap_or_default();
        ix.shape.primary_key(key, value, out)?;
        Ok(Key::from_slice(out))
    })
}

/// Locks rows, and returns whether that was possible for those that can be left out.
async fn lock<'k>(
    t: &mut Txn,
    keys: impl Iterator<Item = &'k [u8]> + Clone,
    o: &ReadOptions,
) -> Result<bool> {
    let wait = o.lock.waits();
    match t.lock_keys(keys.clone(), o.lock.hold(), wait).await {
        Err(Failure::NoWait) if o.lock.skips() => return Ok(false),
        r => r?,
    }
    for k in keys {
        if o.lock.skips() {
            t.statement.spans.add_key(k, false);
        }
        if o.guard {
            t.guard(k);
        }
    }
    Ok(true)
}

/// How many rows of a batch, from one on, can be given at once: what they have apart has to fit
/// in memory too. It also tells whether any of them has something apart.
fn fitting(access: &Access, part: usize, batch: &fdb::Batch, from: usize) -> Result<(usize, bool)> {
    let p = &access.plan(part).rows;
    let n = batch.len() - from;
    if !p.needs_value {
        return Ok((n, false));
    }
    let (mut size, mut any) = (0, false);
    for i in 0..n {
        let Some(kv) = batch.get(from + i) else { break };
        if parts_of(kv.value)? == 0 {
            continue;
        }
        any = true;
        size += p.lacks(kv.value, |_, _| ())?;
        if size >= READ_APART {
            return Ok((i + 1, true));
        }
    }
    Ok((n, any))
}

/// Reads what the rows of a batch have apart, if it is wanted.
async fn fetch_apart(
    t: &mut Txn,
    access: &Access,
    view: &fdb::Snapshot,
    batch: &mut RowBatch,
) -> Result<()> {
    if batch.entries {
        return Ok(());
    }
    let part = &access.table.parts[batch.part as usize];
    let p = &access.plan(batch.part as usize).rows;
    if !p.needs_value {
        return Ok(());
    }
    let mut reads = vec![];
    for i in 0..batch.len() {
        let Some((key, value)) = batch.stored(i) else {
            break;
        };
        if parts_of(value)? == 0 {
            continue;
        }
        let mut numbers: Vec<u32> = vec![];
        p.lacks(value, |from, to| numbers.extend(from as u32..to as u32))?;
        numbers.dedup(); // values can share one
        if !numbers.is_empty() {
            let read = |&n: &u32| (n, view.get(&part.part_key(key, n as usize)));
            reads.push((i as u32, numbers.iter().map(read).collect::<Vec<_>>()));
        }
    }
    for (row, list) in reads {
        let mut parts = Vec::with_capacity(list.len());
        for (n, read) in list {
            let v = read.await?.ok_or(Error::Missing)?;
            t.work.requests += 1;
            t.work.read += v.len() as u64;
            parts.push((n, v));
        }
        batch.apart.push(Apart { row, parts });
    }
    Ok(())
}
