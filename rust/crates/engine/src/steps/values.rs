//! Rows that the plan has.

use super::ROWS;
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::program::{Operand, Program};
use crate::run::{Next, Node, Run, Step};

/// Some rows of constants, parameters and expressions. One row without columns is what a SELECT
/// without FROM reads.
#[derive(Default)]
pub struct Values {
    pub rows: usize,
    /// How many registers each row sets, from `base` on.
    pub columns: usize,
    pub base: u32,
    pub width: usize,
    /// The values, row after row. Those that are computed are registers.
    pub cells: Vec<Operand>,
    /// What to compute first for some of the rows.
    pub programs: Vec<(u32, Program)>,
    pub pipe: Pipe,
}

impl Node for Values {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State { node: self, at: 0 }))
    }

    fn name(&self) -> &'static str {
        "values"
    }
}

/// Returns the chunk that somebody has left in the `Run`.
pub struct Given {
    pub pipe: Pipe,
}

impl Node for Given {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(GivenStep(&self.pipe)))
    }

    fn name(&self) -> &'static str {
        "given"
    }
}

struct GivenStep<'p>(&'p Pipe);

impl Step for GivenStep<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            let mut given = run.given.take();
            if let Some(chunk) = &mut given {
                self.0.run(&mut run.cx, chunk)?;
            }
            Ok(given)
        })
    }
}

struct State<'p> {
    node: &'p Values,
    at: usize,
}

impl State<'_> {
    fn chunk(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let (v, at) = (self.node, self.at);
        if at >= v.rows {
            return Ok(None);
        }
        let n = (v.rows - at).min(ROWS);
        let cells = &v.cells[at * v.columns..(at + n) * v.columns];
        self.at += n;
        let held = run.pool.held(Default::default());
        let (base, params) = (v.base as usize, &run.cx.params);
        let mut chunk = Chunk::new(
            run.pool,
            &run.account,
            held,
            (n, v.width),
            |held, values| {
                if v.columns == 0 {
                    return Ok(());
                }
                let rows = values.chunks_mut(v.width).zip(cells.chunks(v.columns));
                for (to, from) in rows {
                    for (to, from) in to[base..].iter_mut().zip(from) {
                        if !matches!(from, Operand::Reg(_)) {
                            *to = from.value(params, &[]).copied_to(&held.arena)?;
                        }
                    }
                }
                Ok(())
            },
        )?;
        run.cx.before = at as u64;
        let from = v.programs.partition_point(|(i, _)| (*i as usize) < at);
        let computed = v.programs[from..].iter();
        let computed = computed.take_while(|(i, _)| (*i as usize) < at + n);
        chunk.compute(&mut run.cx, |cx, arena, t, _| {
            for (i, p) in computed {
                let i = *i - at as u32;
                p.run(cx, arena, t, &[i])?;
                if i >= t.end {
                    break;
                }
                let row = t.row(i);
                for c in 0..v.columns {
                    if let Operand::Reg(r) = cells[i as usize * v.columns + c] {
                        row[base + c] = row[r as usize];
                    }
                }
            }
            Ok(())
        })?;
        v.pipe.run(&mut run.cx, &mut chunk)?;
        Ok(Some(chunk))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            run.turn().await?;
            self.chunk(run)
        })
    }
}
