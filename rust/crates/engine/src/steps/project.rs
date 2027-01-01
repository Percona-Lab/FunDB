//! Gives rows another shape.

use super::copied;
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};

/// Computes something more for the rows of a step that has no pipe of its own. They stay in
/// their chunks.
pub struct Through {
    pub below: Box<dyn Node>,
    pub pipe: Pipe,
    pub counts: Counts,
}

/// What `Context::row_number` counts.
#[derive(Clone, Copy, PartialEq)]
pub enum Counts {
    /// Nothing of its own.
    No,
    /// The rows that come here.
    Selected,
    /// The same, after this many others.
    After(u64),
    /// Also the rows of their chunks that a condition has left out.
    Read,
}

/// Copies some values of each row into chunks with other registers, from the first one on.
pub struct Project {
    pub below: Box<dyn Node>,
    pub take: Vec<Operand>,
}

impl Through {
    fn with<'p>(&'p self, below: Box<dyn Step + 'p>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            below,
            pipe: Some(&self.pipe),
            counts: self.counts,
            count: match self.counts {
                Counts::After(n) => n,
                _ => 0,
            },
            take: &[],
        }))
    }
}

impl Node for Through {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start(run)?;
        self.with(below)
    }

    fn start_on<'p>(
        &'p self,
        run: &mut Run<'_>,
        rows: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start_on(run, rows)?;
        self.with(below)
    }

    fn name(&self) -> &'static str {
        "compute"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

impl Node for Project {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            below: self.below.start(run)?,
            pipe: None,
            counts: Counts::No,
            count: 0,
            take: &self.take,
        }))
    }

    fn name(&self) -> &'static str {
        "project"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    below: Box<dyn Step + 'p>,
    pipe: Option<&'p Pipe>,
    counts: Counts,
    count: u64,
    take: &'p [Operand],
}

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let Some(mut chunk) = self.below.next(run).await? else {
            return Ok(None);
        };
        if let Some(p) = self.pipe {
            if self.counts != Counts::No {
                let all = chunk.rows() as u64;
                let rows = (self.counts != Counts::Read).then(|| chunk.selection.clone());
                let count = rows.as_ref().map_or(all, |r| r.len() as u64);
                run.cx
                    .counted(self.count, rows, |cx| p.run(cx, &mut chunk))?;
                self.count += count;
            } else {
                p.run(&mut run.cx, &mut chunk)?;
            }
            return Ok(Some(chunk));
        }
        let mut out = copied(run, &chunk, &chunk.selection, self.take)?;
        out.failed = chunk.failed.take();
        chunk.recycle(run.pool);
        Ok(Some(out))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        if self.pipe.is_some() {
            self.below.stop(run, used);
        } else {
            self.below.stop(run, u32::MAX);
        }
    }
}
