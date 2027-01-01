//! Leaves out rows that came before.

use crate::error::Result;
use crate::key::{Index, append_all};
use crate::memory::Charge;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};

/// Returns the first one of rows with equal values.
pub struct Distinct {
    pub below: Box<dyn Node>,
    pub of: Vec<Operand>,
}

impl Node for Distinct {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            below: self.below.start(run)?,
            seen: Index::default(),
            charge: Charge::new(&run.account),
        }))
    }

    fn name(&self) -> &'static str {
        "distinct"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

struct State<'p> {
    node: &'p Distinct,
    below: Box<dyn Step + 'p>,
    seen: Index,
    charge: Charge,
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            let Some(mut chunk) = self.below.next(run).await? else {
                return Ok(None);
            };
            let mut selection = std::mem::take(&mut chunk.selection);
            let (mut key, of) = (vec![], &self.node.of);
            selection.retain(|&i| {
                key.clear();
                append_all(&mut key, of, &run.cx.params, chunk.row(i));
                self.seen.number(&key).1
            });
            chunk.selection = selection;
            self.charge.set(self.seen.size())?;
            Ok(Some(chunk))
        })
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        self.below.stop(run, used);
    }
}
