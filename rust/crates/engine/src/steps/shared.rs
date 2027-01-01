//! A query that several steps read and that runs once.

use super::{ROWS, copied};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};
use fundb_store::OwnedValue;
use std::sync::Arc;

/// Returns the rows of a query. The first step with this `slot` that needs them runs it and
/// keeps them for the others.
pub struct Shared {
    pub slot: usize,
    pub below: Arc<dyn Node>,
    /// What is kept of its rows.
    pub of: Arc<[Operand]>,
    /// The columns of these that are returned, from the first register on.
    pub take: Vec<u32>,
    pub width: usize,
    pub pipe: Pipe,
}

impl Node for Shared {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let mut take: Vec<Operand> = self.take.iter().map(|c| Operand::Reg(*c)).collect();
        take.resize(self.width, Operand::Const(OwnedValue::default()));
        Ok(Box::new(State {
            node: self,
            take,
            next: (0, 0),
        }))
    }

    fn name(&self) -> &'static str {
        "shared"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    node: &'p Shared,
    take: Vec<Operand>,
    /// The next chunk, and its next row.
    next: (usize, usize),
}

impl State<'_> {
    /// Runs the query.
    async fn fill(&mut self, run: &mut Run<'_>) -> Result<()> {
        let n = self.node;
        let (mut all, mut step) = (vec![], n.below.start(run)?);
        while let Some(mut c) = step.next(run).await? {
            c.check()?;
            if !c.selection.is_empty() {
                all.push(copied(run, &c, &c.selection, &n.of)?);
            }
            c.recycle(run.pool);
        }
        if run.shared.len() <= n.slot {
            run.shared.resize_with(n.slot + 1, || None);
        }
        run.shared[n.slot] = Some(all);
        Ok(())
    }

    /// Copies the next rows.
    fn copy(&mut self, run: &mut Run<'_>, all: &[Chunk]) -> Result<Option<Chunk>> {
        let (at, from) = self.next;
        let Some(chunk) = all.get(at) else {
            return Ok(None);
        };
        let to = chunk.selection.len().min(from + ROWS);
        self.next = match to < chunk.selection.len() {
            true => (at, to),
            false => (at + 1, 0),
        };
        copied(run, chunk, &chunk.selection[from..to], &self.take).map(Some)
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let slot = self.node.slot;
        if run.shared.get(slot).is_none_or(Option::is_none) {
            self.fill(run).await?;
        }
        run.turn().await?;
        let all = run.shared[slot].take().unwrap_or_default();
        let out = self.copy(run, &all);
        run.shared[slot] = Some(all);
        let Some(mut out) = out? else {
            return Ok(None);
        };
        self.node.pipe.run(&mut run.cx, &mut out)?;
        Ok(Some(out))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
