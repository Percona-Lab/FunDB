//! Adds rows to a table.

use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::{Error, Raised, Result};
use crate::memory::Charge;
use crate::program::Reg;
use crate::run::{Next, Node, Run, Step};
use crate::steps::links::{Known, Links, Source};
use fundb_store::table::Table;
use fundb_store::{Access, Counter, Kind, Value, duplicate_of};
use std::sync::Arc;

/// Notes that a row was left out because of another one.
pub type Warn = fn(&mut Context<'_>, &fundb_store::Failure);

/// What happens to a row whose key exists already.
pub enum Clash {
    Fail,
    /// It is left out, and the function notes a warning.
    LeaveOut(Warn),
    /// The rows in the way are removed.
    Replace,
    Update(Box<OnDuplicate>),
}

/// Changes the row that is there.
pub struct OnDuplicate {
    /// Computes the changed row in the chunk that it finds as `Given`. That has one row of
    /// registers, which begins with the present row, followed by the one that was to be added. Each has all columns of the table. Then come
    /// the `more` values that the step below has behind a row.
    pub node: Box<dyn Node>,
    pub width: usize,
    pub more: usize,
    /// The first register of the changed row.
    pub new: Reg,
    /// See `Target::stamps`.
    pub stamps: Vec<(u32, Reg)>,
}

/// Adds the rows of the step below. It returns no rows.
pub struct Insert {
    pub below: Box<dyn Node>,
    pub table: Arc<Table>,
    /// The first register of the row, which has all columns of the table.
    pub row: Reg,
    /// The column whose NULLs become the next numbers, the largest one that it can have, and the
    /// error if there are no more.
    pub auto: Option<(u32, u64, Raised)>,
    pub clash: Clash,
    /// Reads rows with all columns, for the rows in the way.
    pub access: Arc<Access>,
    /// What foreign keys demand. The table is the first one there.
    pub links: Option<Box<Links>>,
}

impl Node for Insert {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        run.numbers.again();
        Ok(Box::new(State {
            node: self,
            below: Source::new(self.below.start(run)?, self.links.as_deref()),
            stored: 0,
            known: Known::default(),
            charge: Charge::new(&run.account),
        }))
    }

    fn name(&self) -> &'static str {
        "insert"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    node: &'p Insert,
    below: Source<'p>,
    /// The rows that had to be looked up first so far.
    stored: u64,
    /// Rows to which others refer, which were found.
    known: Known,
    charge: Charge,
}

/// How many rows are looked up ahead when rows can be in the way.
const AHEAD: usize = 256;

impl Insert {
    /// Takes numbers that follow each other, or those that an earlier run has taken.
    async fn numbers(&self, run: &mut Run<'_>, count: u64) -> Result<u64> {
        let Some((_, most, error)) = &self.auto else {
            return Err(crate::Error::Plan("no numbers"));
        };
        let numbers = &mut *run.numbers;
        let first = match numbers.portions.get(numbers.next) {
            Some(&(first, n)) if n >= count => first,
            _ => {
                let db = run
                    .txn
                    .as_ref()
                    .ok_or(crate::Error::Plan("no transaction"))?;
                let db = db.database().clone();
                let first = db.take_numbers(&self.table, Counter::Auto, count).await?;
                numbers.portions.truncate(numbers.next);
                numbers.portions.push((first, count));
                first
            }
        };
        numbers.next += 1;
        let last = first.checked_add(count - 1).filter(|l| l <= most);
        if last.is_none() || last == Some(u64::MAX) {
            return Err(crate::Error::Raised(Box::new(error.clone())));
        }
        Ok(first)
    }
}

impl<'p> State<'p> {
    /// Gives the rows the numbers that they lack.
    async fn number(&mut self, run: &mut Run<'_>, chunk: &mut Chunk) -> Result<()> {
        let n = self.node;
        let db = run.txn()?.database().clone();
        if let Some((c, ..)) = &n.auto {
            let at = (n.row + c) as usize;
            // Rows that lack a number and have no larger one between them get theirs together.
            let (mut lacking, mut ends, mut largest) = (run.cx.list(), vec![], None);
            for &i in &chunk.selection {
                match chunk.row(i)[at] {
                    v if v.is_null() => {
                        if let Some(largest) = largest.take() {
                            ends.push((lacking.len(), Some(largest)));
                        }
                        lacking.push(i);
                    }
                    v if v.kind == Kind::Int && v.as_int() <= 0 => {}
                    v => largest = largest.max(Some(v.n)),
                }
            }
            ends.push((lacking.len(), largest));
            let mut from = 0;
            for (to, largest) in ends {
                if to > from {
                    let first = n.numbers(run, (to - from) as u64).await?;
                    let unsigned = n.table.def.columns[*c as usize].unsigned;
                    let kind = if unsigned { Kind::Uint } else { Kind::Int };
                    chunk.compute(&mut run.cx, |_, _, t, _| {
                        for (&i, number) in lacking[from..to].iter().zip(first..) {
                            t.row(i)[at] = Value::number_of(kind, 0, number);
                        }
                        Ok(())
                    })?;
                    from = to;
                }
                if let Some(largest) = largest {
                    db.note_number(&n.table, Counter::Auto, largest).await?;
                }
            }
            run.cx.give_list(lacking);
        }
        if let Some((c, counter)) = n.table.hidden_key() {
            let at = n.row as usize + c;
            let count = chunk.selection.len() as u64;
            let first = db.take_numbers(&n.table, counter, count).await?;
            chunk.compute(&mut run.cx, |_, _, t, selection| {
                for (&i, number) in selection.iter().zip(first..) {
                    t.row(i)[at] = Value::uint(number);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn note_last(&self, run: &mut Run<'_>, row: &[Value<'_>]) {
        if let Some((c, ..)) = self.node.auto {
            let n = row[c as usize].n;
            let given = |p: &(u64, u64)| n >= p.0 && n - p.0 < p.1;
            run.numbers.last = Some(n);
            if run.numbers.used.is_none() && run.numbers.portions.iter().any(given) {
                run.numbers.used = Some(n);
            }
        }
    }

    /// Adds rows that follow each other in `rows`.
    async fn add(
        &mut self,
        run: &mut Run<'_>,
        rows: Vec<Value<'_>>,
        more: &[Value<'_>],
    ) -> Result<()> {
        let n = self.node;
        let columns = n.table.def.columns.len();
        if let Clash::Fail = n.clash {
            let bad = self.lacking(run, &rows).await?;
            let (txn, batch) = run.changes()?;
            if let Some(&(row, why)) = bad.first() {
                // Other errors of the rows before come first.
                if row > 0 {
                    batch.insert(txn, &n.table, &rows[..row * columns]).await?;
                    batch.checked(txn).await?;
                }
                return Err(Error::Raised(Box::new(why.clone())));
            }
            batch.insert(txn, &n.table, &rows).await?;
            run.counts.inserted += (rows.len() / columns) as u64;
            let first = run.numbers.portions.first().map(|p| p.0);
            run.numbers.used = run.numbers.used.or(first);
            self.note_last(run, &rows[rows.len() - columns..]);
            return Ok(());
        }
        let width = more.len() / (rows.len() / columns).max(1);
        let mut more = (0..).map(|i| &more[i * width..(i + 1) * width]);
        let in_turn = n.links.as_ref().is_some_and(|l| l.in_turn);
        for rows in rows.chunks(columns * if in_turn { 1 } else { AHEAD }) {
            let bad = self.lacking(run, rows).await?;
            let mut bad = bad.into_iter().peekable();
            if rows.len() > columns {
                let (txn, batch) = run.changes()?;
                batch.expect(txn, &n.table, rows).await?;
            }
            for (i, (row, more)) in rows.chunks(columns).zip(&mut more).enumerate() {
                if let Some((_, why)) = bad.next_if(|b| b.0 == i) {
                    if !n.links.as_ref().is_some_and(|l| l.lenient) {
                        return Err(Error::Raised(Box::new(why.clone())));
                    }
                    run.cx.warn(why.code, why.text.clone());
                    self.leave_out(run, row);
                    self.stored += 1;
                    continue;
                }
                self.store(run, row, more).await?;
                self.stored += 1;
            }
        }
        Ok(())
    }

    /// The rows that refer to ones that do not exist.
    async fn lacking(
        &mut self,
        run: &mut Run<'_>,
        rows: &[Value<'_>],
    ) -> Result<Vec<(usize, &'p Raised)>> {
        let Some(links) = &self.node.links else {
            return Ok(vec![]);
        };
        let bad = links.lacking(run, rows, &mut self.known).await?;
        self.charge.set(self.known.size())?;
        Ok(bad)
    }

    /// Counts a row that is not added. A warning says why.
    fn leave_out(&self, run: &mut Run<'_>, row: &[Value<'_>]) {
        run.cx.pass(u32::MAX);
        run.counts.duplicates += 1;
        if let Some((c, ..)) = self.node.auto {
            run.numbers.last = Some(row[c as usize].n);
        }
    }

    /// Whether a row is the same as the one that it replaces. Then there is nothing to do,
    /// unless other rows could be in its way too.
    fn is_same(&self, old: &[Value<'_>], row: &[Value<'_>]) -> bool {
        let t = &self.node.table;
        let hidden = t.hidden_key().map(|(c, _)| c);
        let unique = t.def.indexes.iter().filter(|ix| ix.unique).count();
        unique + hidden.is_none() as usize == 1
            && (0..row.len()).all(|c| Some(c) == hidden || old[c] == row[c])
    }

    /// Adds a row, or does what is to be done if its key exists.
    async fn store(
        &mut self,
        run: &mut Run<'_>,
        row: &[Value<'_>],
        more: &[Value<'_>],
    ) -> Result<()> {
        let (n, t) = (self.node, &self.node.table);
        let (txn, batch) = run.changes()?;
        let conflicts = batch.conflicts(txn, t, row).await?;
        if conflicts.is_empty() {
            batch.insert_new(txn, t, row)?;
            run.counts.inserted += 1;
            self.note_last(run, row);
            return Ok(());
        }
        let arena = run.pool.arena();
        let mut old = vec![Value::NULL; row.len()];
        match &n.clash {
            Clash::Fail => {}
            Clash::LeaveOut(warn) => {
                conflicts[0].read(&n.access, &arena, &mut old)?;
                warn(&mut run.cx, &duplicate_of(t, conflicts[0].part, &old, row));
                self.leave_out(run, row);
            }
            Clash::Replace => {
                conflicts[0].read(&n.access, &arena, &mut old)?;
                // MySQL replaces a row to which others can refer in any case.
                let links = n.links.as_ref();
                let referred = links.is_some_and(|l| !l.tables[0].children.is_empty());
                if !referred && conflicts.len() == 1 && self.is_same(&old, row) {
                    run.counts.inserted += 1;
                    self.note_last(run, row);
                    return Ok(());
                }
                for c in &conflicts {
                    c.read(&n.access, &arena, &mut old)?;
                    if let Some(links) = &n.links {
                        links.give_way(run, &old, row).await?;
                    } else {
                        let (txn, batch) = run.changes()?;
                        batch.delete(txn, t, &old)?;
                    }
                    run.counts.deleted += 1;
                }
                // The rows that have gone can be those to which it refers.
                if let Some(links) = n.links.as_ref().filter(|l| l.in_turn) {
                    let bad = links.lacking(run, row, &mut Known::default()).await?;
                    if let Some((_, why)) = bad.first() {
                        return Err(Error::Raised(Box::new((*why).clone())));
                    }
                }
                let (txn, batch) = run.changes()?;
                batch.insert_new(txn, t, row)?;
                run.counts.inserted += 1;
                run.counts.duplicates += conflicts.len() as u64;
                self.note_last(run, row);
            }
            Clash::Update(how) => {
                conflicts[0].read(&n.access, &arena, &mut old)?;
                self.update(run, how, &old, (row, more)).await?;
            }
        }
        Ok(())
    }

    async fn update(
        &mut self,
        run: &mut Run<'_>,
        how: &OnDuplicate,
        old: &[Value<'_>],
        (row, more): (&[Value<'_>], &[Value<'_>]),
    ) -> Result<()> {
        let held = run.pool.held(Default::default());
        let columns = old.len();
        let size = (1, how.width);
        let c = Chunk::new(run.pool, &run.account, held, size, |held, values| {
            super::copy_row(&held.arena, old, values)?;
            super::copy_row(&held.arena, row, &mut values[columns..])?;
            super::copy_row(&held.arena, more, &mut values[2 * columns..])
        })?;
        run.given = Some(c);
        let mut work = how.node.start(run)?;
        let before = std::mem::replace(&mut run.cx.before, self.stored);
        let done = work.next(run).await;
        run.cx.before = before;
        let mut c = done?.ok_or(crate::Error::Plan("no row"))?;
        c.check()?;
        run.counts.found += 1;
        let all = c.row(0);
        let mut new = all[how.new as usize..][..columns].to_vec();
        if new == all[..columns] {
            return Ok(());
        }
        for (column, r) in &how.stamps {
            new[*column as usize] = all[*r as usize];
        }
        if let Some(links) = &self.node.links {
            if links.apply(run, 0, old, Some(&new), None).await?.is_none() {
                return Ok(());
            }
        } else {
            let (txn, batch) = run.changes()?;
            batch.update(txn, &self.node.table, old, &new).await?;
        }
        run.counts.updated += 1;
        self.note_last(run, &new);
        Ok(())
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            while let Some(mut chunk) = self.below.next(run).await? {
                if !chunk.selection.is_empty() {
                    self.number(run, &mut chunk).await?;
                    let columns = self.node.table.def.columns.len();
                    let base = self.node.row as usize;
                    let mut rows = Vec::with_capacity(columns * chunk.selection.len());
                    let mut more = vec![];
                    let width = match &self.node.clash {
                        Clash::Update(how) => how.more,
                        _ => 0,
                    };
                    for &i in &chunk.selection {
                        let (row, behind) = chunk.row(i)[base..].split_at(columns);
                        rows.extend_from_slice(row);
                        more.extend_from_slice(&behind[..width]);
                    }
                    self.add(run, rows, &more).await?;
                }
                chunk.check()?;
                chunk.recycle(run.pool);
            }
            Ok(None)
        })
    }
}
