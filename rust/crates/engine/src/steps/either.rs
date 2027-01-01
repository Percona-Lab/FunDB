//! Two ways to go on, of which the number of rows decides.

use super::copied;
use crate::chunk::Chunk;
use crate::error::{Error, Result};
use crate::program::{Operand, Reg};
use crate::run::{Next, Node, Run, Step};
use std::collections::VecDeque;

/// Collects rows until it knows whether there are more than `most`. Then `few` or `many` gets
/// them, which have a `Left` at their lower end. Both make the same rows.
pub struct Either {
    pub below: Box<dyn Node>,
    /// The number of registers of its rows.
    pub width: usize,
    pub few: Box<dyn Node>,
    pub many: Box<dyn Node>,
    pub most: usize,
}

/// Stands for the rows that `Node::start_on` is given.
pub struct Left;

impl Node for Left {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Err(Error::Plan("no rows to go on with"))
    }

    fn start_on<'p>(
        &'p self,
        _: &mut Run<'_>,
        left: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        Ok(left)
    }

    fn name(&self) -> &'static str {
        "left"
    }
}

impl Node for Either {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            below: Some(self.below.start(run)?),
            chosen: None,
        }))
    }

    fn name(&self) -> &'static str {
        "either"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below, &*self.few, &*self.many]
    }
}

struct State<'p> {
    node: &'p Either,
    below: Option<Box<dyn Step + 'p>>,
    chosen: Option<Box<dyn Step + 'p>>,
}

/// Rows that are there, and those that come after them.
struct Collected<'p> {
    chunks: VecDeque<Chunk>,
    rest: Option<Box<dyn Step + 'p>>,
}

impl Either {
    async fn choose<'p>(
        &'p self,
        run: &mut Run<'_>,
        mut below: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        let n = self;
        let (mut chunks, mut rows) = (VecDeque::new(), 0);
        let rest = loop {
            if rows > n.most {
                break Some(below);
            }
            let Some(mut c) = below.next(run).await? else {
                break None;
            };
            rows += c.selection.len();
            if c.failed.is_some() {
                chunks.push_back(c);
                break Some(below);
            }
            if c.selection.len() < c.rows() / 2 {
                // The rows that do not count take no memory meanwhile.
                let all: Vec<Operand> = (0..n.width as Reg).map(Operand::Reg).collect();
                let small = copied(run, &c, &c.selection, &all)?;
                std::mem::replace(&mut c, small).recycle(run.pool);
            }
            if !c.selection.is_empty() {
                chunks.push_back(c);
            }
        };
        let way = if rows > n.most { &n.many } else { &n.few };
        way.start_on(run, Box::new(Collected { chunks, rest }))
    }
}

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        if let Some(below) = self.below.take() {
            self.chosen = Some(self.node.choose(run, below).await?);
        }
        match &mut self.chosen {
            Some(step) => step.next(run).await,
            None => Ok(None),
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        if let Some(step) = &mut self.chosen {
            step.stop(run, used);
        }
    }
}

impl Step for Collected<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            match (self.chunks.pop_front(), &mut self.rest) {
                (None, Some(rest)) => rest.next(run).await,
                (c, _) => Ok(c),
            }
        })
    }
}
