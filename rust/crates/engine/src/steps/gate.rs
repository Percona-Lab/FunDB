//! Conditions that are the same for all rows.

use super::measured::Nothing;
use crate::error::Result;
use crate::program::{Operand, Program, holds};
use super::Scan;
use crate::run::{Node, Prepared, Run, Step};

/// Runs the steps below it only if a condition holds.
pub struct Gate {
    pub below: Box<dyn Node>,
    pub program: Program,
    pub holds: Operand,
    /// How many registers the program needs.
    pub width: usize,
}

impl Node for Gate {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let v = self.program.once(&mut run.cx, &self.holds, self.width)?;
        if !holds(&v.get()) {
            return Ok(Box::new(Nothing));
        }
        self.below.start(run)
    }

    fn name(&self) -> &'static str {
        "gate"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }

    fn spread(&self) -> Option<&Scan> {
        self.below.spread()
    }

    fn prepare<'s>(&'s self, run: &'s mut Run<'_>) -> Prepared<'s> {
        Box::pin(async move {
            let v = self.program.once(&mut run.cx, &self.holds, self.width)?;
            Ok(holds(&v.get()) && self.below.prepare(run).await?)
        })
    }
}
