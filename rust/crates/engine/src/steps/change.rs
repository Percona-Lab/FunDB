//! Changes and removes rows that the steps below have read and locked.

use super::insert::Warn;
use super::links::{Links, Source};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::key::{Index, append};
use crate::memory::Charge;
use crate::program::Reg;
use crate::run::{Next, Node, Run, Step};
use fundb_store::table::Table;
use fundb_store::{Access, OwnedValue, Value, duplicate_of};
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
    /// The columns that it sets, if another target is the same table. A row can be one of each
    /// then, and gets the values of all of them, those of the last one at last.
    pub sets: Option<Vec<u32>>,
    /// The number of the table in `Links`, if there are any.
    pub link: usize,
}

/// Changes of several targets that are the same table.
#[derive(Default)]
struct Joint {
    rows: Index,
    /// For each row what it is, and what each of the targets makes of it.
    changes: Vec<(Vec<OwnedValue>, Vec<Change>)>,
    bytes: usize,
}

/// The number of a target, and new values for some columns.
type Change = (usize, Vec<(u32, OwnedValue)>);

impl Joint {
    fn size(&self) -> usize {
        self.rows.size() + self.bytes
    }

    /// Notes what target `n` makes of a row.
    fn note(&mut self, n: usize, t: &Target, sets: &[u32], row: &[Value<'_>]) {
        let (old, new) = (t.old(row), &row[t.new as usize..]);
        if sets.iter().all(|&c| old[c as usize] == new[c as usize]) {
            return;
        }
        let set = sets.iter().map(|&c| (c, new[c as usize].to_owned()));
        let stamps = t
            .stamps
            .iter()
            .map(|(c, r)| (*c, row[*r as usize].to_owned()));
        let set: Vec<_> = set.chain(stamps).collect();
        let (i, is_new) = self.rows.number(&t.key(old));
        if is_new {
            let old: Vec<OwnedValue> = old.iter().map(Value::to_owned).collect();
            self.bytes += old.iter().map(bytes_of).sum::<usize>();
            self.changes.push((old, vec![]));
        }
        self.bytes += set.iter().map(|(_, v)| bytes_of(v)).sum::<usize>();
        self.changes[i as usize].1.push((n, set));
    }

    /// Changes the rows.
    async fn apply(
        &mut self,
        run: &mut Run<'_>,
        targets: &[Target],
        links: Option<&Links>,
    ) -> Result<()> {
        for (old, mut changes) in std::mem::take(&mut self.changes) {
            changes.sort_by_key(|c| c.0);
            let old: Vec<Value> = old.iter().map(OwnedValue::get).collect();
            let (mut now, mut updated) = (old.clone(), 0);
            for (n, set) in &changes {
                let mut new = now.clone();
                for (c, v) in set {
                    new[*c as usize] = v.get();
                }
                if new == now {
                    continue;
                }
                if let Some(l) = &targets[*n].leave_out
                    && targets[*n].is_taken(run, l, (&old, &new)).await?
                {
                    continue;
                }
                now = new;
                updated += 1;
            }
            if let Some((n, _)) = changes.first().filter(|_| now != old) {
                let t = &targets[*n];
                if let Some(links) = links {
                    let done = links.apply(run, t.link, &old, Some(&now)).await?;
                    updated *= done.unwrap_or_default();
                } else {
                    let (txn, batch) = run.changes()?;
                    batch.update(txn, &t.table, &old, &now).await?;
                }
            }
            run.counts.updated += updated;
        }
        let (txn, batch) = run.changes()?;
        Ok(batch.checked(txn).await?)
    }
}

fn bytes_of(v: &OwnedValue) -> usize {
    std::mem::size_of::<OwnedValue>() + v.get().s.len()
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

    fn key(&self, row: &[Value<'_>]) -> Vec<u8> {
        let mut k = vec![];
        for &c in &self.table.def.primary_key {
            append(&mut k, &row[c]);
        }
        k
    }

    /// Whether there is a row that has not come before.
    fn counts(&self, old: &[Value<'_>], seen: &mut Index) -> bool {
        if old[self.table.def.primary_key[0]].is_null() {
            return false;
        }
        !self.repeats || seen.number(&self.key(old)).1
    }
}

/// Replaces rows by new ones. It returns no rows.
pub struct Update {
    pub below: Box<dyn Node>,
    pub targets: Vec<Target>,
    /// What foreign keys demand.
    pub links: Option<Box<Links>>,
}

impl Node for Update {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State::new(
            run,
            &*self.below,
            (&self.targets, self.links.as_deref()),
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
    /// What foreign keys demand.
    pub links: Option<Box<Links>>,
}

impl Node for Delete {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State::new(
            run,
            &*self.below,
            (&self.targets, self.links.as_deref()),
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
    below: Source<'p>,
    targets: &'p [Target],
    links: Option<&'p Links>,
    seen: Vec<Index>,
    /// For each target the first one that is the same table.
    first: Vec<usize>,
    joint: Vec<Joint>,
    updates: bool,
    charge: Charge,
}

impl<'p> State<'p> {
    fn new(
        run: &mut Run<'_>,
        below: &'p dyn Node,
        (targets, links): (&'p [Target], Option<&'p Links>),
        updates: bool,
    ) -> Result<State<'p>> {
        let place = |t: &Target| targets.iter().position(|o| Arc::ptr_eq(&o.table, &t.table));
        Ok(State {
            below: Source::new(below.start(run)?, links),
            targets,
            links,
            seen: targets.iter().map(|_| Index::default()).collect(),
            first: targets.iter().filter_map(place).collect(),
            joint: targets.iter().map(|_| Joint::default()).collect(),
            updates,
            charge: Charge::new(&run.account),
        })
    }

    /// Changes or removes rows of a target and what refers to them.
    async fn linked(
        &mut self,
        run: &mut Run<'_>,
        n: usize,
        old: &[Value<'_>],
        new: &[Value<'_>],
    ) -> Result<()> {
        let (t, Some(links)) = (&self.targets[n], self.links) else {
            return Ok(());
        };
        let columns = t.table.def.columns.len();
        // Of rows that can be refused one by one the others stay.
        let step = match links.lenient {
            true => columns,
            false => old.len().max(1),
        };
        let mut new = new.chunks(step);
        for old in old.chunks(step) {
            let new = new.next();
            if let (Some(l), Some(new)) = (&t.leave_out, new)
                && t.is_taken(run, l, (old, new)).await?
            {
                continue;
            }
            let Some(done) = links.apply(run, t.link, old, new).await? else {
                continue;
            };
            match self.updates {
                true => run.counts.updated += done,
                // Rows of other tables than the first one count even if they have gone before.
                false if n > 0 => run.counts.deleted += (old.len() / columns) as u64,
                false => run.counts.deleted += done,
            }
        }
        Ok(())
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        run.changes()?.1.later = self.updates;
        while let Some(mut chunk) = self.below.next(run).await? {
            // With foreign keys the rows of each target, as they are and as they are to be.
            let mut linked = vec![(vec![], vec![]); self.links.map_or(0, |_| self.targets.len())];
            for n in 0..chunk.selection.len() {
                let i = chunk.selection[n];
                for (n, t) in self.targets.iter().enumerate() {
                    let row = chunk.row(i);
                    let old = t.old(row);
                    let same = if self.updates { n } else { self.first[n] };
                    if !t.counts(old, &mut self.seen[same]) {
                        continue;
                    }
                    run.counts.found += 1;
                    if !self.updates {
                        if let Some(l) = linked.get_mut(n) {
                            l.0.extend_from_slice(old);
                            continue;
                        }
                        let (txn, batch) = run.changes()?;
                        batch.delete(txn, &t.table, old)?;
                        run.counts.deleted += 1;
                        continue;
                    }
                    if let Some(sets) = &t.sets {
                        self.joint[self.first[n]].note(n, t, sets, row);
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
                    if let Some(l) = linked.get_mut(n) {
                        l.0.extend_from_slice(old);
                        l.1.extend_from_slice(new);
                        continue;
                    }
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
            for (n, (old, new)) in linked.iter().enumerate() {
                self.linked(run, n, old, new).await?;
            }
            let (txn, batch) = run.changes()?;
            batch.checked(txn).await?;
            let seen: usize = self.seen.iter().map(Index::size).sum();
            self.charge
                .set(seen + self.joint.iter().map(Joint::size).sum::<usize>())?;
            chunk.check()?;
            chunk.recycle(run.pool);
        }
        for j in self.joint.iter_mut().filter(|j| !j.changes.is_empty()) {
            j.apply(run, self.targets, self.links).await?;
        }
        Ok(None)
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
