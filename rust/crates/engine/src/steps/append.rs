//! One result after the other, as UNION ALL wants it.

use crate::error::Result;
use crate::run::{Next, Node, Run, Step};

/// Returns the rows of all steps below it, which use the same registers for the result.
pub struct Append(pub Vec<Box<dyn Node>>);

impl Node for Append {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            next: 0,
            at: None,
        }))
    }

    fn name(&self) -> &'static str {
        "append"
    }

    fn below(&self) -> Vec<&dyn Node> {
        self.0.iter().map(|n| &**n).collect()
    }
}

struct State<'p> {
    node: &'p Append,
    next: usize,
    at: Option<Box<dyn Step + 'p>>,
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            loop {
                if let Some(at) = &mut self.at
                    && let Some(chunk) = at.next(run).await?
                {
                    return Ok(Some(chunk));
                }
                let Some(n) = self.node.0.get(self.next) else {
                    return Ok(None);
                };
                self.next += 1;
                self.at = Some(n.start(run)?);
            }
        })
    }
}
