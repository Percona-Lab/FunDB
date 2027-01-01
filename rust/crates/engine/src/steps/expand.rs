//! Tables that a function makes of values of the rows before it.

use super::ROWS;
use super::join::{JoinKind, Matches, NOBODY, Pair, joined};
use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};
use fundb_store::{Arena, Value};
use std::fmt::Debug;
use std::sync::Arc;

/// Takes the values of a row.
pub type Emit<'e, 'a> = &'e mut dyn FnMut(&[Value<'a>]) -> Result<()>;

/// A function that returns rows.
pub trait Rows: Send + Sync + Debug {
    /// Gives each row to `emit`, with all columns.
    fn rows<'a>(
        &self,
        cx: &mut Context<'_>,
        arena: &'a Arena,
        args: &[Value<'a>],
        emit: Emit<'_, 'a>,
    ) -> Result<()>;
}

/// Joins each row of the left side with the rows that a function returns for it. The result has
/// the order of the left side.
pub struct Expand {
    pub left: Box<dyn Node>,
    pub function: Arc<dyn Rows>,
    pub args: Vec<Operand>,
    /// The columns to take. They are put into the registers from `base` on.
    pub take: Vec<u32>,
    pub base: u32,
    pub width: usize,
    pub kind: JoinKind,
    /// The condition of the join.
    pub on: Pipe,
    pub pipe: Pipe,
}

impl Node for Expand {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            left: self.left.start(run)?,
            chunk: None,
            next: 0,
            matches: Matches::default(),
        }))
    }

    fn name(&self) -> &'static str {
        "expand"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.left]
    }
}

struct State<'p> {
    node: &'p Expand,
    left: Box<dyn Step + 'p>,
    chunk: Option<Chunk>,
    /// The next selected row of `chunk`.
    next: usize,
    matches: Matches,
}

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        loop {
            run.turn().await?;
            if self.chunk.is_none() {
                self.next = 0;
                self.chunk = self.left.next(run).await?;
            }
            let Some(left) = &mut self.chunk else {
                return Ok(None);
            };
            let (mut pairs, mut failed): (Vec<Pair>, _) = (vec![], None);
            let held = run.pool.held(Default::default());
            let (cx, width) = (&mut run.cx, n.width);
            let (next, stop) = (&mut self.next, &run.stop);
            let mut out =
                Chunk::grown(run.pool, &run.account, held, width, |held, all, charge| {
                    let (mut row, mut args) = (vec![Value::NULL; width], vec![]);
                    let base = n.base as usize;
                    while pairs.len() < ROWS
                        && failed.is_none()
                        && let Some(&i) = left.selection.get(*next)
                    {
                        *next += 1;
                        super::copy_row(&held.arena, left.row(i), &mut row)?;
                        args.clear();
                        for o in &n.args {
                            args.push(match o {
                                Operand::Reg(r) => row[*r as usize],
                                o => o.value(&cx.params, &[]).copied_to(&held.arena)?,
                            });
                        }
                        let made = n.function.rows(cx, &held.arena, &args, &mut |from| {
                            for (to, c) in row[base..].iter_mut().zip(&n.take) {
                                *to = from[*c as usize];
                            }
                            all.extend_from_slice(&row);
                            pairs.push(Pair { left: i, right: 0 });
                            if pairs.len() % ROWS == 0 {
                                if stop.is_stopped() {
                                    return Err(Error::Stopped);
                                }
                                charge.set(size_of_val(&all[..]) + held.arena.size())?;
                            }
                            Ok(())
                        });
                        if let Err(e) = made {
                            failed = Some(e);
                            break;
                        }
                        if n.kind.needs_end() {
                            row[base..base + n.take.len()].fill(Value::NULL);
                            all.extend_from_slice(&row);
                            pairs.push(Pair {
                                left: i,
                                right: NOBODY,
                            });
                        }
                    }
                    charge.set(size_of_val(&all[..]) + held.arena.size())?;
                    Ok(pairs.len())
                })?;
            run.cx.pass(u32::MAX);
            out.failed = failed;
            joined(run, (n.kind, &n.on), &mut self.matches, &pairs, &mut out)?;
            n.pipe.run(&mut run.cx, &mut out)?;
            if let Some(left) = &mut self.chunk
                && self.next == left.selection.len()
            {
                if out.failed.is_none() {
                    out.failed = left.failed.take();
                }
                if let Some(c) = self.chunk.take() {
                    c.recycle(run.pool);
                }
            }
            if !out.selection.is_empty() || out.failed.is_some() {
                return Ok(Some(out));
            }
            out.recycle(run.pool);
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
