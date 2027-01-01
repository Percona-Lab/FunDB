//! Counts all rows of a table without reading them.

use super::copied;
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};
use fundb_store::table::Table;
use fundb_store::{OwnedValue, Value};
use std::sync::Arc;

/// Returns one row with the number of rows of a table, which the store keeps. If only a scan can
/// tell, `below` has to count: its row has the number in the same registers.
pub struct RowCount {
    pub table: Arc<Table>,
    pub below: Box<dyn Node>,
    /// So many registers get the number, from the first one on.
    pub columns: u32,
    pub width: usize,
    pub pipe: Pipe,
}

impl Node for RowCount {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            done: false,
        }))
    }

    fn name(&self) -> &'static str {
        "row count"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    node: &'p RowCount,
    done: bool,
}

/// The first row that a step returns.
async fn first(run: &mut Run<'_>, of: &dyn Node) -> Result<Option<Chunk>> {
    let mut step = of.start(run)?;
    while let Some(mut c) = step.next(run).await? {
        if !c.selection.is_empty() || c.failed.is_some() {
            c.check()?;
            return Ok(Some(c));
        }
    }
    Ok(None)
}

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        if std::mem::replace(&mut self.done, true) {
            return Ok(None);
        }
        let n = self.node;
        let mut of = vec![Operand::Const(OwnedValue::default()); n.width];
        let numbers = &mut of[..n.columns as usize];
        let from = match run.txn()?.count(&n.table, None).await? {
            Some(rows) => {
                numbers.fill(Operand::Const(Value::int(rows).to_owned()));
                let held = run.pool.held(Default::default());
                Chunk::new(run.pool, &run.account, held, (1, 0), |_, _| Ok(()))?
            }
            None => {
                let registers = (0..n.columns).map(Operand::Reg);
                numbers.iter_mut().zip(registers).for_each(|(o, r)| *o = r);
                match first(run, &*n.below).await? {
                    Some(c) => c,
                    None => return Ok(None),
                }
            }
        };
        let mut out = copied(run, &from, &from.selection, &of)?;
        n.pipe.run(&mut run.cx, &mut out)?;
        Ok(Some(out))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
