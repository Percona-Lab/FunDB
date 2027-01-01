//! What foreign keys demand when rows change: rows that others refer to are looked for, and those
//! that refer to a changed row are refused, changed or removed too.
//!
//! Reads do not see what the batch of the statement has. So where a statement can meet its own
//! changes, rows are changed one by one, and the changes go to the transaction before the next
//! read. Else a whole chunk is done together.

use super::change::Target;
use crate::chunk::Chunk;
use crate::error::{Error, Raised, Result};
use crate::key::{Index, append};
use crate::run::{Node, Run, Step};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::keys::KeyRange;
use fundb_store::table::Table;
use fundb_store::{Access, Failure, Mark, ReadOptions, RowLock, Scan, Value};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The tables that a statement can change, its own ones first, and what connects them.
pub struct Links {
    pub tables: Vec<Linked>,
    /// Changes of one row can matter for what is read for another one.
    pub entangled: bool,
    /// What a row does can decide whether the next one finds the row to which it refers.
    pub in_turn: bool,
    /// Rows that foreign keys refuse are left as they are, with a warning.
    pub lenient: bool,
    /// The error of rows that refer to each other over more tables than may be.
    pub too_deep: Raised,
}

/// A table and the foreign keys that matter for its rows.
pub struct Linked {
    pub table: Arc<Table>,
    /// Reads rows by their primary keys, with all columns.
    pub rows: Arc<Access>,
    /// Those that it has.
    pub parents: Vec<Parent>,
    /// Those that refer to it.
    pub children: Vec<Child>,
}

/// A foreign key as the table sees it that has it.
pub struct Parent {
    pub columns: Vec<usize>,
    /// Finds the row that is referred to by its first columns. There is nothing if the table does
    /// not exist.
    pub access: Option<Arc<Access>>,
    /// The columns are the whole primary key.
    pub whole: bool,
    /// The columns that are referred to, if they are in the same table.
    pub own: Option<Vec<usize>>,
    pub refused: Raised,
}

/// A foreign key as the table sees it to which it refers.
pub struct Child {
    /// The columns of this table.
    pub parent: Vec<usize>,
    /// The number of the other table, if the statement can change its rows, and that of the
    /// foreign key there.
    pub table: Option<usize>,
    pub key: usize,
    /// Its columns.
    pub columns: Vec<usize>,
    /// Finds rows by these columns. `keys` reads only them, `rows` everything.
    pub keys: Arc<Access>,
    pub rows: Arc<Access>,
    pub on_delete: Action,
    pub on_update: Action,
    pub refused: Raised,
    /// Computes what depends on these columns: it gets rows as `Given` and leaves them in their
    /// registers, of which there are so many.
    pub refresh: Option<(Box<dyn Node>, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Refuse,
    Cascade,
    SetNull,
}

/// Why a change does not take place.
enum Stop {
    /// A foreign key does not allow it.
    Refused(Raised),
    Failed(Error),
}

impl Stop {
    fn error(self) -> Error {
        match self {
            Stop::Refused(why) => Error::Raised(Box::new(why)),
            Stop::Failed(e) => e,
        }
    }
}

impl<E: Into<Error>> From<E> for Stop {
    fn from(e: E) -> Stop {
        Stop::Failed(e.into())
    }
}

type Done<T = ()> = Result<T, Stop>;
/// Returns how many of the rows were still there.
type Work<'f> = Pin<Box<dyn Future<Output = Done<u64>> + Send + 'f>>;

/// The rows of a step that are to be changed. They are all read first if the changes become visible
/// for the reads of the statement.
pub(super) struct Source<'p> {
    step: Box<dyn Step + 'p>,
    first: bool,
    read: Option<VecDeque<Chunk>>,
}

impl<'p> Source<'p> {
    pub fn new(step: Box<dyn Step + 'p>, links: Option<&Links>) -> Source<'p> {
        Source {
            step,
            first: links.is_some_and(Links::flushes),
            read: None,
        }
    }

    pub async fn next(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        if !self.first {
            return self.step.next(run).await;
        }
        if self.read.is_none() {
            let mut all = VecDeque::new();
            while let Some(c) = self.step.next(run).await? {
                all.push_back(c);
            }
            self.read = Some(all);
        }
        Ok(self.read.as_mut().and_then(VecDeque::pop_front))
    }
}

/// The tables that a cascade has passed.
struct Path<'p> {
    table: usize,
    before: Option<&'p Path<'p>>,
    /// What `Run::cascades` was when the rows of this table were read.
    read: u64,
}

impl Path<'_> {
    fn has(&self, table: usize) -> bool {
        self.table == table || self.before.is_some_and(|b| b.has(table))
    }

    fn depth(&self) -> usize {
        1 + self.before.map_or(0, Path::depth)
    }
}

/// How many tables rows can go through.
const DEEPEST: usize = 15;
/// How many keys are looked for at once.
const KEYS: usize = 512;
/// How many parents a statement remembers.
const KNOWN: usize = 10_000;

/// Writes the key of some columns, which is the same for values that are equal. It returns false
/// if one of them is NULL.
fn key_of(row: &[Value<'_>], columns: &[usize], key: &mut Vec<u8>) -> bool {
    key.clear();
    for &c in columns {
        if row[c].is_null() {
            return false;
        }
        append(key, &row[c]);
    }
    true
}

fn same_key(a: &[Value<'_>], b: &[Value<'_>], columns: &[usize]) -> bool {
    let (mut x, mut y) = (vec![], vec![]);
    columns.iter().all(|&c| a[c] == b[c])
        || key_of(a, columns, &mut x) && key_of(b, columns, &mut y) && x == y
}

fn values_of<'v>(row: &[Value<'v>], columns: &[usize]) -> Vec<Value<'v>> {
    columns.iter().map(|&c| row[c]).collect()
}

/// Looks whether there is a row. Whoever wants to change that has to wait, or cannot commit.
const LOOK: ReadOptions = ReadOptions {
    locking: true,
    lock: RowLock::Share,
    guard: false,
    reverse: false,
    limit: 1,
    partial: false,
    once: false,
};

/// Reads rows to change them.
const TAKE: ReadOptions = ReadOptions {
    lock: RowLock::Wait,
    limit: 0,
    ..LOOK
};

/// Parents that the statement has found, for each foreign key of its table.
#[derive(Default)]
pub(super) struct Known(Vec<Index>);

impl Known {
    pub fn size(&self) -> usize {
        self.0.iter().map(Index::size).sum()
    }
}

/// Rows with some keys, chunk by chunk.
struct Found<'a> {
    access: &'a Arc<Access>,
    ranges: VecDeque<KeyRange>,
    open: VecDeque<Scan<'a>>,
}

impl<'a> Found<'a> {
    fn new<'v>(access: &'a Arc<Access>, keys: impl Iterator<Item = Vec<Value<'v>>>) -> Found<'a> {
        // Tables with foreign keys have no partitions.
        let ranges = keys.map(|k| access.range(0, &k, None, None)).collect();
        Found {
            access,
            ranges,
            open: VecDeque::new(),
        }
    }

    async fn next(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let (mut batches, mut rows) = (smallvec::smallvec![], 0);
        while rows < super::ROWS {
            while self.open.len() < KEYS
                && let Some(r) = self.ranges.pop_front()
            {
                let scan = run.txn()?.scan(self.access, [(0, r)], &TAKE).await?;
                self.open.push_back(scan);
            }
            let Some(scan) = self.open.front_mut() else {
                break;
            };
            match scan.next_batch(run.txn()?).await? {
                Some(b) => {
                    rows += b.len();
                    batches.push((self.access.clone(), b));
                }
                None => _ = self.open.pop_front(),
            }
        }
        if rows == 0 {
            return Ok(None);
        }
        let held = run.pool.held(batches);
        let width = self.access.columns();
        let size = (rows, width);
        let chunk = Chunk::new(run.pool, &run.account, held, size, |held, values| {
            let mut out = values.chunks_mut(width);
            for (access, batch) in &held.batches {
                for (i, row) in (0..batch.len()).zip(&mut out) {
                    batch.read(access, i, &held.arena, row)?;
                }
            }
            Ok(())
        })?;
        Ok(Some(chunk))
    }
}

/// Gives the changes so far to the transaction, so that reads see them.
async fn flush(run: &mut Run<'_>) -> Result<()> {
    let (txn, batch) = run.changes()?;
    if batch.is_empty() {
        return Ok(());
    }
    let later = batch.later;
    batch.checked(txn).await?;
    batch.flush(txn)?;
    batch.later = later;
    Ok(())
}

impl Links {
    /// The number of a table.
    pub fn place(&self, t: &Arc<Table>) -> usize {
        let at = self.tables.iter().position(|l| Arc::ptr_eq(&l.table, t));
        at.unwrap_or_default()
    }

    /// Whether the statement gives its changes to the transaction while it runs. Then it has to
    /// read all that it changes before.
    pub(super) fn flushes(&self) -> bool {
        self.entangled || self.undoes()
    }

    /// Whether changes that were made already can be refused later, and taken back.
    fn undoes(&self) -> bool {
        self.lenient && self.tables.iter().any(|t| !t.children.is_empty())
    }

    /// Has the next reads see what the statement has changed, if that can matter.
    async fn sees_own(&self, run: &mut Run<'_>) -> Result<()> {
        match self.entangled {
            true => flush(run).await,
            false => Ok(()),
        }
    }

    /// Returns for each row of table `n` that refers to one that does not exist its number and
    /// the foreign key, in the order of the rows. `old` has the rows as they were. Foreign key
    /// `except` was looked at before.
    async fn orphans(
        &self,
        run: &mut Run<'_>,
        n: usize,
        rows: &[Value<'_>],
        old: Option<&[Value<'_>]>,
        except: Option<usize>,
        known: &mut Known,
    ) -> Result<Vec<(usize, usize)>> {
        let t = &self.tables[n];
        let width = t.table.def.columns.len();
        let mut out: Vec<(usize, usize)> = vec![];
        known.0.resize_with(t.parents.len(), Index::default);
        let mut key = vec![];
        for (k, p) in t.parents.iter().enumerate() {
            if Some(k) == except {
                continue;
            }
            let known = &mut known.0[k];
            if known.keys.len() > KNOWN || self.entangled {
                known.clear();
            }
            // The keys that rows before and the row itself have.
            let mut own = Index::default();
            // The keys to look for, and the rows with each of them.
            let (mut asked, mut of) = (Index::default(), Vec::<Vec<usize>>::new());
            for (i, row) in rows.chunks_exact(width).enumerate() {
                if let Some(columns) = &p.own
                    && key_of(row, columns, &mut key)
                {
                    own.number(&key);
                }
                if !key_of(row, &p.columns, &mut key)
                    || own.find(&key).is_some()
                    || known.find(&key).is_some()
                    || old.is_some_and(|old| same_key(&old[i * width..], row, &p.columns))
                {
                    continue;
                }
                let (at, is_new) = asked.number(&key);
                if is_new {
                    of.push(vec![]);
                }
                of[at as usize].push(i);
            }
            let Some(access) = &p.access else {
                out.extend(of.iter().flatten().map(|&i| (i, k)));
                continue;
            };
            if !of.is_empty() {
                self.sees_own(run).await?;
            }
            for (from, some) in (0..).step_by(KEYS).zip(of.chunks(KEYS)) {
                let keys = some.iter();
                let keys = keys.map(|l| values_of(&rows[l[0] * width..], &p.columns));
                let found = exist(run, access, p.whole, keys).await?;
                for ((i, rows), found) in (from..).zip(some).zip(found) {
                    match found {
                        true => _ = known.number(asked.keys.get(i)),
                        false => out.extend(rows.iter().map(|&i| (i, k))),
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup_by_key(|o| o.0);
        Ok(out)
    }

    /// Returns which new rows refer to ones that do not exist, with the error of each.
    pub(super) async fn lacking(
        &self,
        run: &mut Run<'_>,
        rows: &[Value<'_>],
        known: &mut Known,
    ) -> Result<Vec<(usize, &Raised)>> {
        let bad = self.orphans(run, 0, rows, None, None, known).await?;
        let why = |k: usize| &self.tables[0].parents[k].refused;
        Ok(bad.into_iter().map(|(i, k)| (i, why(k))).collect())
    }

    /// Finds out for some rows, of which `which` has the numbers, whether others refer to them.
    async fn referred(
        &self,
        run: &mut Run<'_>,
        c: &Child,
        rows: &[Value<'_>],
        width: usize,
        which: &[usize],
    ) -> Result<Vec<(usize, bool)>> {
        let (mut keys, mut first, mut key) = (Index::default(), vec![], vec![]);
        for &i in which {
            let row = &rows[i * width..][..width];
            if key_of(row, &c.parent, &mut key) && keys.number(&key).1 {
                first.push(i);
            }
        }
        if !first.is_empty() {
            self.sees_own(run).await?;
        }
        let mut out = Vec::with_capacity(first.len());
        for some in first.chunks(KEYS) {
            let keys = some.iter();
            let keys = keys.map(|&i| values_of(&rows[i * width..], &c.parent));
            let found = exist(run, &c.keys, false, keys).await?;
            out.extend(some.iter().copied().zip(found));
        }
        Ok(out)
    }

    /// Fails for the first of some rows to which others refer.
    async fn refuse(
        &self,
        run: &mut Run<'_>,
        children: impl Iterator<Item = (&Child, Vec<usize>)>,
        rows: &[Value<'_>],
        width: usize,
    ) -> Done {
        let mut first: Option<(usize, &Child)> = None;
        for (c, which) in children {
            let found = self.referred(run, c, rows, width, &which).await?;
            if let Some(&(i, _)) = found.iter().find(|f| f.1)
                && first.is_none_or(|f| i < f.0)
            {
                first = Some((i, c));
            }
        }
        match first {
            Some((_, c)) => Err(Stop::Refused(c.refused.clone())),
            None => Ok(()),
        }
    }

    /// Of some rows those to which others refer. Removing rows never makes them more.
    async fn with_children(
        &self,
        run: &mut Run<'_>,
        t: &Linked,
        rows: &[Value<'_>],
    ) -> Result<Vec<bool>> {
        let width = t.table.def.columns.len();
        let all: Vec<usize> = (0..rows.len() / width).collect();
        if all.len() < 2 {
            return Ok(vec![true; all.len()]);
        }
        let mut out = vec![false; all.len()];
        let mut key = vec![];
        for c in &t.children {
            let found = self.referred(run, c, rows, width, &all).await?;
            let mut keys = Index::default();
            for (i, _) in found.iter().filter(|f| f.1) {
                key_of(&rows[i * width..][..width], &c.parent, &mut key);
                keys.number(&key);
            }
            for (i, row) in rows.chunks_exact(width).enumerate() {
                out[i] |= key_of(row, &c.parent, &mut key) && keys.find(&key).is_some();
            }
        }
        Ok(out)
    }

    /// How many values of rows are done together.
    fn step(&self, rows: &[Value<'_>], width: usize) -> usize {
        match self.entangled {
            true => width,
            false => rows.len().max(1),
        }
    }

    /// Reads a row again that a cascade can have changed or removed since it was read. It returns
    /// nothing if it is as it was, which `None` inside stands for.
    async fn present(
        &self,
        run: &mut Run<'_>,
        path: &Path<'_>,
        row: &[Value<'_>],
    ) -> Result<Option<Option<Chunk>>> {
        if !self.entangled || run.cascades == path.read {
            return Ok(None);
        }
        flush(run).await?;
        let t = &self.tables[path.table];
        let key = values_of(row, &t.table.def.primary_key);
        Found::new(&t.rows, [key].into_iter())
            .next(run)
            .await
            .map(Some)
    }

    /// Removes rows. What refers to one stays if the row that comes `instead` has the same key.
    fn remove<'f>(
        &'f self,
        run: &'f mut Run<'_>,
        path: &'f Path<'f>,
        rows: &'f [Value<'f>],
        instead: Option<&'f [Value<'f>]>,
    ) -> Work<'f> {
        Box::pin(async move {
            self.check_depth(path)?;
            let t = &self.tables[path.table];
            let width = t.table.def.columns.len();
            let mut gone = 0;
            let referred = match self.entangled {
                true => self.with_children(run, t, rows).await?,
                false => vec![true],
            };
            for (rows, referred) in rows.chunks(self.step(rows, width)).zip(referred) {
                let now = self.present(run, path, rows).await?;
                let rows = match &now {
                    None => rows,
                    Some(Some(c)) => c.values(),
                    Some(None) => continue,
                };
                let all: Vec<usize> = (0..rows.len() / width).collect();
                gone += all.len() as u64;
                let stays = |c: &Child| instead.is_some_and(|new| same_key(rows, new, &c.parent));
                let children = || t.children.iter().filter(|c| referred && !stays(c));
                // A row that refers to itself cannot go if that is refused.
                let before = |c: &Child| {
                    let own = c.table == Some(path.table) || !self.entangled;
                    c.on_delete == Action::Refuse && own
                };
                let first = children().filter(|c| before(c)).map(|c| (c, all.clone()));
                self.refuse(run, first, rows, width).await?;
                let (txn, batch) = run.changes()?;
                for row in rows.chunks_exact(width) {
                    batch.delete(txn, &t.table, row)?;
                }
                for c in children().filter(|c| !before(c)) {
                    match c.on_delete {
                        Action::Refuse => {
                            let c = [(c, all.clone())].into_iter();
                            self.refuse(run, c, rows, width).await?;
                        }
                        a => self.follow(run, path, c, a, (rows, None), &all).await?,
                    }
                }
            }
            Ok(gone)
        })
    }

    fn change<'f>(
        &'f self,
        run: &'f mut Run<'_>,
        path: &'f Path<'f>,
        old: &'f [Value<'f>],
        new: &'f [Value<'f>],
        except: Option<usize>,
        target: Option<&'f Target>,
    ) -> Work<'f> {
        Box::pin(async move {
            self.check_depth(path)?;
            let t = &self.tables[path.table];
            let width = t.table.def.columns.len();
            let step = self.step(old, width);
            let mut changed = 0;
            for (old, new) in old.chunks(step).zip(new.chunks(step)) {
                let now = self.present(run, path, old).await?;
                let mut both = vec![];
                let (old, new) = match &now {
                    None => (old, new),
                    Some(Some(c)) => {
                        both.extend_from_slice(c.values());
                        for (i, v) in both.iter_mut().enumerate() {
                            if old[i] != new[i] {
                                *v = new[i];
                            }
                        }
                        (c.values(), &both[..])
                    }
                    Some(None) => continue,
                };
                let moved = |c: &Child| {
                    let pairs = old.chunks_exact(width).zip(new.chunks_exact(width));
                    let moved = pairs
                        .enumerate()
                        .filter(|(_, (a, b))| !same_key(a, b, &c.parent));
                    moved.map(|(i, _)| i).collect::<Vec<_>>()
                };
                // What refers to a table that the cascade has changed before cannot follow.
                let stays = |c: &Child| {
                    c.on_update == Action::Refuse || c.table.is_some_and(|t| path.has(t))
                };
                let children = t.children.iter().map(|c| (c, moved(c)));
                // MySQL takes them in order, so the error can be one of what an earlier one does.
                let whole = !self.entangled || self.lenient;
                let before = |c: &Child| stays(c) && (whole || c.table == Some(path.table));
                let (first, then): (Vec<_>, Vec<_>) = children
                    .filter(|c| !c.1.is_empty())
                    .partition(|c| before(c.0));
                self.refuse(run, first.into_iter(), old, width).await?;
                if !t.parents.is_empty() {
                    let known = &mut Known::default();
                    let n = path.table;
                    let bad = self.orphans(run, n, new, Some(old), except, known);
                    if let Some(&(_, key)) = bad.await?.first() {
                        return Err(Stop::Refused(t.parents[key].refused.clone()));
                    }
                }
                if let (Some(target), None) = (target, path.before)
                    && target.is_taken(run, (old, new)).await?
                {
                    continue;
                }
                changed += (old.len() / width) as u64;
                let (txn, batch) = run.changes()?;
                let mut done = Ok(());
                for (old, new) in old.chunks_exact(width).zip(new.chunks_exact(width)) {
                    done = batch.update(txn, &t.table, old, new).await;
                    if done.is_err() {
                        break;
                    }
                }
                if let Some(above) = path.before {
                    if done.is_ok() {
                        done = batch.checked(txn).await;
                    }
                    let parent = &self.tables[above.table].table.name;
                    let key = except.map(|k| &t.parents[k].columns[..]);
                    done = done.map_err(|e| clashes(e, t, parent, key.unwrap_or_default(), new));
                }
                done?;
                for (c, which) in then {
                    let rows = (old, Some(new));
                    if stays(c) {
                        let c = [(c, which)].into_iter();
                        self.refuse(run, c, old, width).await?;
                        continue;
                    }
                    self.follow(run, path, c, c.on_update, rows, &which).await?;
                }
            }
            Ok(changed)
        })
    }

    fn check_depth(&self, path: &Path<'_>) -> Done {
        match path.depth() > DEEPEST {
            true => Err(Stop::Refused(self.too_deep.clone())),
            false => Ok(()),
        }
    }

    /// Removes or changes the rows that refer to some others, which have gone or changed.
    async fn follow(
        &self,
        run: &mut Run<'_>,
        path: &Path<'_>,
        c: &Child,
        action: Action,
        (rows, new): (&[Value<'_>], Option<&[Value<'_>]>),
        which: &[usize],
    ) -> Done {
        let Some(table) = c.table else {
            return Err(Error::Plan("a table that cannot change").into());
        };
        let width = self.tables[path.table].table.def.columns.len();
        // Which row has a key.
        let (mut keys, mut of, mut key) = (Index::default(), vec![], vec![]);
        for &i in which {
            let row = &rows[i * width..][..width];
            if key_of(row, &c.parent, &mut key) && keys.number(&key).1 {
                of.push(i);
            }
        }
        if of.is_empty() {
            return Ok(());
        }
        self.sees_own(run).await?;
        let sought = of.iter();
        let sought = sought.map(|&i| values_of(&rows[i * width..], &c.parent));
        let mut found = Found::new(&c.rows, sought);
        let mut all = VecDeque::new();
        while self.entangled
            && let Some(chunk) = found.next(run).await?
        {
            all.push_back(chunk);
        }
        let path = Path {
            table,
            before: Some(path),
            read: run.cascades,
        };
        loop {
            let next = match all.pop_front() {
                Some(chunk) => Some(chunk),
                None => found.next(run).await?,
            };
            let Some(chunk) = next else { return Ok(()) };
            run.turn().await?;
            if new.is_none() && action == Action::Cascade {
                self.remove(run, &path, chunk.values(), None).await?;
            } else {
                let t = &self.tables[table].table;
                let columns = t.def.columns.len();
                let mut now = chunk.values().to_vec();
                for row in now.chunks_exact_mut(columns) {
                    let mut from = None;
                    if let Some(new) = new.filter(|_| action == Action::Cascade) {
                        key_of(row, &c.columns, &mut key);
                        let at = keys.find(&key).map(|n| of[n as usize]);
                        let at = at.ok_or(Error::Plan("a row with another key"))?;
                        from = Some(&new[at * width..][..width]);
                    }
                    for (&to, &p) in c.columns.iter().zip(&c.parent) {
                        row[to] = from.map_or(Value::NULL, |f| f[p]);
                        if !fits(&t.def.columns[to], &row[to]) {
                            return Err(Stop::Refused(c.refused.clone()));
                        }
                    }
                }
                let made = match &c.refresh {
                    Some((node, registers)) => {
                        Some(refreshed(run, &**node, *registers, &now, columns).await?)
                    }
                    None => None,
                };
                if let Some(made) = &made {
                    now.clear();
                    for i in 0..made.rows() as u32 {
                        now.extend_from_slice(&made.row(i)[..columns]);
                    }
                }
                self.change(run, &path, chunk.values(), &now, Some(c.key), None)
                    .await?;
            }
            run.cascades += 1;
            chunk.recycle(run.pool);
        }
    }

    /// A point to go back to if a row is refused.
    async fn mark(&self, run: &mut Run<'_>) -> Result<Option<Mark>> {
        if !self.undoes() {
            return Ok(None);
        }
        flush(run).await?;
        Ok(Some(run.txn()?.mark()))
    }

    /// Removes rows of table `n`, with what follows from that, or changes them if there are new
    /// ones. It returns how many were there, and nothing if that is refused with a warning. A
    /// `target` tells whether rows are to stay as they are if their key is taken.
    pub(super) async fn apply(
        &self,
        run: &mut Run<'_>,
        n: usize,
        old: &[Value<'_>],
        new: Option<&[Value<'_>]>,
        target: Option<&Target>,
    ) -> Result<Option<u64>> {
        let mark = self.mark(run).await?;
        let path = Path {
            table: n,
            before: None,
            read: 0,
        };
        let done = match new {
            Some(new) => self.change(run, &path, old, new, None, target).await,
            None => self.remove(run, &path, old, None).await,
        };
        match done {
            Ok(n) => Ok(Some(n)),
            Err(Stop::Refused(why)) if self.lenient => {
                if let Some(mark) = mark {
                    let (txn, batch) = run.changes()?;
                    let later = batch.later;
                    batch.clear();
                    batch.later = later;
                    txn.rollback_to(mark).await?;
                }
                run.cx.warn(why.code, why.text);
                run.cx.pass(u32::MAX);
                Ok(None)
            }
            Err(e) => Err(e.error()),
        }
    }

    /// Removes a row of the first table to which others can refer, for a new one that takes its
    /// place.
    pub(super) async fn give_way(
        &self,
        run: &mut Run<'_>,
        old: &[Value<'_>],
        new: &[Value<'_>],
    ) -> Result<()> {
        let path = Path {
            table: 0,
            before: None,
            read: 0,
        };
        let done = self.remove(run, &path, old, Some(new)).await;
        done.map(|_| ()).map_err(Stop::error)
    }
}

/// The error of a row that cannot follow to another key, as its table has one with that already.
fn clashes(e: Failure, t: &Linked, parent: &str, columns: &[usize], rows: &[Value<'_>]) -> Failure {
    let d = match &e {
        Failure::Duplicate(d) if Arc::ptr_eq(&d.table, &t.table) => d,
        _ => return e,
    };
    let def = &t.table.def;
    let (name, key) = match d.index {
        Some(i) => (&def.indexes[i].name[..], &def.indexes[i].columns),
        None => ("PRIMARY", &def.primary_key),
    };
    let is = |row: &&[Value<'_>]| key.iter().zip(&d.values).all(|(&c, v)| row[c] == v.get());
    let mut all = rows.chunks_exact(def.columns.len());
    let first = all.clone().next();
    let mut record = vec![];
    for (i, v) in values_of(all.find(is).or(first).unwrap_or_default(), columns)
        .iter()
        .enumerate()
    {
        if i > 0 {
            record.push(b'-');
        }
        v.write_text(&mut record);
    }
    let text = format!(
        "Foreign key constraint for table '{parent}', record '{}' would lead to a duplicate entry \
         in table '{}', key '{name}'",
        String::from_utf8_lossy(&record),
        t.table.name
    );
    let why = Raised {
        code: 1761,
        text: text.into(),
    };
    Error::Raised(Box::new(why)).into()
}

/// Computes again what depends on the columns that a foreign key has changed.
async fn refreshed(
    run: &mut Run<'_>,
    node: &dyn Node,
    registers: usize,
    rows: &[Value<'_>],
    columns: usize,
) -> Result<Chunk> {
    let held = run.pool.held(Default::default());
    let size = (rows.len() / columns, registers);
    let given = Chunk::new(run.pool, &run.account, held, size, |held, values| {
        let to = values.chunks_mut(registers);
        for (to, row) in to.zip(rows.chunks_exact(columns)) {
            super::copy_row(&held.arena, row, to)?;
        }
        Ok(())
    })?;
    run.given = Some(given);
    let mut work = node.start(run)?;
    let made = work.next(run).await?;
    let mut made = made.ok_or(Error::Plan("no rows"))?;
    made.check()?;
    Ok(made)
}

/// Whether there are rows with these keys.
async fn exist<'v>(
    run: &mut Run<'_>,
    access: &Access,
    whole: bool,
    keys: impl Iterator<Item = Vec<Value<'v>>>,
) -> Result<Vec<bool>> {
    let mut out = vec![];
    let txn = run.txn()?;
    if whole {
        let mut points = vec![];
        for k in keys {
            points.push(txn.point(access, 0, &k, &LOOK).await?);
        }
        for p in points {
            out.push(!p.row(txn, access).await?.is_empty());
        }
        return Ok(out);
    }
    let mut scans = vec![];
    for k in keys {
        let range = access.range(0, &k, None, None);
        scans.push(txn.scan(access, [(0, range)], &LOOK).await?);
    }
    for mut s in scans {
        let mut found = false;
        while let Some(b) = s.next_batch(txn).await? {
            found |= !b.is_empty();
        }
        out.push(found);
    }
    Ok(out)
}

/// Whether a column can have a value of a column to which it refers.
fn fits(c: &Column, v: &Value<'_>) -> bool {
    if v.is_null() {
        return !c.not_null;
    }
    let most = c.length as usize;
    match c.kind {
        ColumnType::Enum => v.n as usize <= c.members.len(),
        ColumnType::Char | ColumnType::Varchar if v.s.len() > most => {
            !c.binary && String::from_utf8_lossy(v.s).chars().count() <= most
        }
        _ => true,
    }
}
