//! EXCEPT and INTERSECT.

use crate::error::Result;
use crate::key::{Index, append_all};
use crate::memory::Charge;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};

/// The rows of one step that another one has too, or with `except` those that it lacks. The
/// second one is read first.
pub struct Sets {
    pub left: Box<dyn Node>,
    pub right: Box<dyn Node>,
    /// The values that make rows equal, in both.
    pub of: Vec<Operand>,
    pub except: bool,
    /// A row can come as often as it is there. Without it, equal rows come once.
    pub all: bool,
}

impl Node for Sets {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            left: self.left.start(run)?,
            right: Some(self.right.start(run)?),
            known: Index::default(),
            left_over: vec![],
            charge: Charge::new(&run.account),
        }))
    }

    fn name(&self) -> &'static str {
        if self.except { "except" } else { "intersect" }
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.left, &*self.right]
    }
}

struct State<'p> {
    node: &'p Sets,
    left: Box<dyn Step + 'p>,
    /// Until it has been read.
    right: Option<Box<dyn Step + 'p>>,
    known: Index,
    /// For each known row how many of the second step have not met one of the first.
    left_over: Vec<u64>,
    charge: Charge,
}

impl State<'_> {
    /// Whether a row of the first step is in the result.
    fn keeps(&mut self, key: &[u8]) -> bool {
        let n = self.node;
        if n.all {
            let count = self
                .known
                .find(key)
                .map(|i| &mut self.left_over[i as usize]);
            let met = count.filter(|c| **c > 0).map(|c| *c -= 1).is_some();
            return met != n.except;
        }
        if n.except {
            return self.known.number(key).1;
        }
        // The count says whether the row has come already.
        let count = self
            .known
            .find(key)
            .map(|i| &mut self.left_over[i as usize]);
        count.is_some_and(|c| std::mem::take(c) > 0)
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            let (mut key, of) = (vec![], &self.node.of);
            if let Some(mut right) = self.right.take() {
                while let Some(mut chunk) = right.next(run).await? {
                    for &i in &chunk.selection {
                        key.clear();
                        append_all(&mut key, of, &run.cx.params, chunk.row(i));
                        match self.known.number(&key) {
                            (_, true) => self.left_over.push(1),
                            (n, false) => self.left_over[n as usize] += 1,
                        }
                    }
                    let counts = self.left_over.capacity() * size_of::<u64>();
                    self.charge.set(self.known.size() + counts)?;
                    chunk.check()?;
                    chunk.recycle(run.pool);
                }
            }
            let Some(mut chunk) = self.left.next(run).await? else {
                return Ok(None);
            };
            let mut selection = std::mem::take(&mut chunk.selection);
            selection.retain(|&i| {
                key.clear();
                append_all(&mut key, of, &run.cx.params, chunk.row(i));
                self.keeps(&key)
            });
            chunk.selection = selection;
            let counts = self.left_over.capacity() * size_of::<u64>();
            self.charge.set(self.known.size() + counts)?;
            Ok(Some(chunk))
        })
    }
}
