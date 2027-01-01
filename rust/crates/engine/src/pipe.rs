//! What is done with the rows of a step before the next step gets them.

use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::Result;
use crate::program::{Operand, Program, holds};

/// Work on the rows of a chunk that needs nothing else.
#[derive(Clone, Debug)]
pub enum Work {
    /// Fills registers.
    Compute(Program),
    /// Keeps the rows for which the condition holds.
    Filter(Program, Operand),
}

/// Work that follows each other. Every step that makes rows has such a list, so that filters and
/// computed values need no steps of their own and can run in any thread.
#[derive(Clone, Debug, Default)]
pub struct Pipe(pub Vec<Work>);

impl Pipe {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn run(&self, cx: &mut Context<'_>, chunk: &mut Chunk) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        chunk.compute(cx, |cx, arena, t, selection| {
            for w in &self.0 {
                if selection.is_empty() {
                    break;
                }
                match w {
                    Work::Compute(p) => p.run(cx, arena, t, selection)?,
                    Work::Filter(p, test) => {
                        p.run(cx, arena, t, selection)?;
                        match test {
                            Operand::Reg(r) => {
                                let (width, r) = (t.width, *r as usize);
                                let end = t.end;
                                let values = &*t.values;
                                selection
                                    .retain(|&i| i < end && holds(&values[i as usize * width + r]));
                            }
                            o => {
                                if !holds(&o.value(&cx.params, &[])) {
                                    selection.clear();
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        })
    }
}
