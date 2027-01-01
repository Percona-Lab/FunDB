//! Changes and removes rows that the steps below have read and locked.

use super::insert::Warn;
use crate::chunk::Chunk;
use crate::error::Result;
use crate::key::{Index, append};
use crate::memory::Charge;
use crate::program::Reg;
use crate::run::{Next, Node, Run, Step};
use fundb_store::table::Table;
use fundb_store::{Access, Value, duplicate_of};
use smallvec::SmallVec;
use std::sync::Arc;

/// A table of which rows are changed or removed.
pub struct Target {
    pub table: Arc<Table>,
    /// The first register of the row as it is. It has all columns of the table. If the first
    /// column of the primary key is NULL there is no row, as an outer join has found none.
    pub old: u32,
    /// The same for the row as it is to be.
    pub new: u32,
    /// Columns that get the values of these registers if another one changes.
    pub stamps: Vec<(u32, Reg)>,
    /// A row can come several times, of which the first one counts.
    pub repeats: bool,
    /// Rows stay as they are if another one has their new key. This reads that one, with all
    /// columns, and notes a warning.
    pub leave_out: Option<(Arc<Access>, Warn)>,
}

impl Target {
    fn old<'c, 'a>(&self, row: &'c [Value<'a>]) -> &'c [Value<'a>] {
        &row[self.old as usize..][..self.table.def.columns.len()]
    }

    /// Whether a changed row has a key that another row has.
    async fn is_taken(
        &self,
        run: &mut Run<'_>,
        (access, warn): &(Arc<Access>, Warn),
        (old, new): (&[Value<'_>], &[Value<'_>]),
    ) -> Result<bool> {
        let t = &self.table;
        let differs = |c: usize| old[c] != new[c];
        let own = |row: &[Value<'_>]| t.def.primary_key.iter().all(|&c| row[c] == old[c]);
        let indexes = t.parts[0].indexes.iter().zip(&t.def.indexes);
        let mut unique = indexes.filter(|(_, d)| d.unique);
        if !t.def.primary_key.iter().any(|&c| differs(c))
            && !unique.any(|(ix, _)| ix.shape.columns().any(differs))
        {
            return Ok(false);
        }
        let (txn, batch) = run.changes()?;
        let conflicts = batch.conflicts(txn, t, new).await?;
        let arena = run.pool.arena();
        let mut row = vec![Value::NULL; new.len()];
        for c in &conflicts {
            c.read(access, &arena, &mut row)?;
            if !own(&row) {
                warn(&mut run.cx, &duplicate_of(t, c.part, &row, new));
                run.cx.pass(u32::MAX);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether there is a row that has not come before.
    fn counts(&self, old: &[Value<'_>], seen: &mut Index) -> bool {
        let key = &self.table.def.primary_key;
        if old[key[0]].is_null() {
            return false;
        }
        if !self.repeats {
            return true;
        }
        let mut k = vec![];
        for &c in key {
            append(&mut k, &old[c]);
        }
        seen.number(&k).1
    }
}

/// Replaces rows by new ones. It returns no rows.
pub struct Update {
    pub below: Box<dyn Node>,
    pub targets: Vec<Target>,
}

impl Node for Update {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State::new(
            run,
            &*self.below,
            &self.targets,
            true,
        )?))
    }

    fn name(&self) -> &'static str {
        "update"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

/// Removes rows. It returns none.
pub struct Delete {
    pub below: Box<dyn Node>,
    pub targets: Vec<Target>,
}

impl Node for Delete {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State::new(
            run,
            &*self.below,
            &self.targets,
            false,
        )?))
    }

    fn name(&self) -> &'static str {
        "delete"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    below: Box<dyn Step + 'p>,
    targets: &'p [Target],
    seen: Vec<Index>,
    updates: bool,
    charge: Charge,
}

impl<'p> State<'p> {
    fn new(
        run: &mut Run<'_>,
        below: &'p dyn Node,
        targets: &'p [Target],
        updates: bool,
    ) -> Result<State<'p>> {
        Ok(State {
            below: below.start(run)?,
            targets,
            seen: targets.iter().map(|_| Index::default()).collect(),
            updates,
            charge: Charge::new(&run.account),
        })
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        run.changes()?.1.later = self.updates;
        while let Some(mut chunk) = self.below.next(run).await? {
            for n in 0..chunk.selection.len() {
                let i = chunk.selection[n];
                for (t, seen) in self.targets.iter().zip(&mut self.seen) {
                    let row = chunk.row(i);
                    let old = t.old(row);
                    if !t.counts(old, seen) {
                        continue;
                    }
                    run.counts.found += 1;
                    if !self.updates {
                        let (txn, batch) = run.changes()?;
                        batch.delete(txn, &t.table, old)?;
                        run.counts.deleted += 1;
                        continue;
                    }
                    let new = &row[t.new as usize..][..old.len()];
                    if old == new {
                        continue;
                    }
                    let mut stamped: SmallVec<[Value; 16]> = SmallVec::new();
                    let new = if t.stamps.is_empty() {
                        new
                    } else {
                        stamped.extend_from_slice(new);
                        for (c, r) in &t.stamps {
                            stamped[*c as usize] = row[*r as usize];
                        }
                        &stamped[..]
                    };
                    if let Some(l) = &t.leave_out
                        && t.is_taken(run, l, (old, new)).await?
                    {
                        continue;
                    }
                    let (txn, batch) = run.changes()?;
                    batch.update(txn, &t.table, old, new).await?;
                    run.counts.updated += 1;
                }
            }
            let (txn, batch) = run.changes()?;
            batch.checked(txn).await?;
            self.charge.set(self.seen.iter().map(Index::size).sum())?;
            chunk.check()?;
            chunk.recycle(run.pool);
        }
        Ok(None)
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
