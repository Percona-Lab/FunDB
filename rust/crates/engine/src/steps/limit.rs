//! Ends a result early.

use crate::error::{Error, Result};
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};
use fundb_store::OwnedValue;

/// Leaves out the first rows and ends after some number of others. Both are integers.
pub struct Limit {
    pub below: Box<dyn Node>,
    pub skip: Operand,
    pub count: Operand,
    /// Reads the other rows too, for who counts them.
    pub all: bool,
}

/// Counts the rows that pass, see `Run::passed`.
pub struct Tally {
    pub below: Box<dyn Node>,
}

/// The value of a number of rows.
pub(super) fn number(o: &Operand, params: &[OwnedValue]) -> Result<u64> {
    if matches!(o, Operand::Reg(_)) {
        return Err(Error::Plan("a limit that is not a constant"));
    }
    Ok(o.value(params, &[]).n)
}

impl Node for Limit {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            below: self.below.start(run)?,
            skip: number(&self.skip, &run.cx.params)?,
            left: number(&self.count, &run.cx.params)?,
            all: self.all,
        }))
    }

    fn name(&self) -> &'static str {
        "limit"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    below: Box<dyn Step + 'p>,
    skip: u64,
    left: u64,
    all: bool,
}

impl State<'_> {
    /// Reads what is left.
    async fn drain(&mut self, run: &mut Run<'_>) -> Result<()> {
        while let Some(mut c) = self.below.next(run).await? {
            c.check()?;
            c.recycle(run.pool);
        }
        Ok(())
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            if self.left == 0 {
                if std::mem::take(&mut self.all) {
                    self.drain(run).await?;
                }
                return Ok(None);
            }
            let Some(mut chunk) = self.below.next(run).await? else {
                return Ok(None);
            };
            let skipped = self.skip.min(chunk.selection.len() as u64);
            self.skip -= skipped;
            chunk.selection.drain(..skipped as usize);
            if chunk.selection.len() as u64 >= self.left {
                chunk.selection.truncate(self.left as usize);
                if !self.all {
                    chunk.failed = None;
                }
                if !self.all {
                    let used = chunk.selection.last().map_or(0, |i| i + 1);
                    self.below.stop(run, used);
                }
            }
            self.left -= chunk.selection.len() as u64;
            Ok(Some(chunk))
        })
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        self.below.stop(run, used);
    }
}

impl Node for Tally {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        run.passed = Some(0);
        Ok(Box::new(Counting(self.below.start(run)?)))
    }

    fn name(&self) -> &'static str {
        "tally"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct Counting<'p>(Box<dyn Step + 'p>);

impl Step for Counting<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            let chunk = self.0.next(run).await?;
            if let (Some(c), Some(n)) = (&chunk, &mut run.passed) {
                *n += c.selection.len() as u64;
            }
            Ok(chunk)
        })
    }
}
