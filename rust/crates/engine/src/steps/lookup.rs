//! Joins that look rows up for each row of the left side.

use super::join::{JoinKind, Matches, NOBODY, Pair, copy_left, joined};
use super::measured::Since;
use super::scan::Reading;
use super::{ROWS, Scan};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::run::{Next, Node, Prepared, Run, Step};
use smallvec::SmallVec;
use std::collections::VecDeque;

/// Reads the right side for a whole chunk of the left side at once. The result has the order of
/// the left side.
pub struct LookupJoin {
    pub left: Box<dyn Node>,
    /// Its places depend on registers of the left side. Its own pipe is not used.
    pub right: Scan,
    pub kind: JoinKind,
    /// The condition of the join.
    pub on: Pipe,
    pub pipe: Pipe,
}

impl Node for LookupJoin {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            left: self.left.start(run)?,
            chunk: None,
            next: 0,
            reads: VecDeque::new(),
            matches: Matches::default(),
        }))
    }

    fn name(&self) -> &'static str {
        "lookup join"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.left, &self.right]
    }

    fn spread(&self) -> Option<&Scan> {
        self.left.spread().filter(|_| !self.right.options.locking)
    }

    fn prepare<'s>(&'s self, run: &'s mut Run<'_>) -> Prepared<'s> {
        self.left.prepare(run)
    }
}

struct State<'p> {
    node: &'p LookupJoin,
    left: Box<dyn Step + 'p>,
    chunk: Option<Chunk>,
    /// The next selected row of `chunk` to look up.
    next: usize,
    /// What is being read for which rows, in their order.
    reads: VecDeque<(u32, Reading<'p>)>,
    matches: Matches,
}

/// For how many rows of the left side the join reads at once.
const AHEAD: usize = 128;

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        loop {
            if self.chunk.is_none() {
                self.next = 0;
                self.chunk = self.left.next(run).await?;
            }
            let Some(left) = &mut self.chunk else {
                return Ok(None);
            };
            let mut pairs: Vec<Pair> = vec![];
            let mut batches = SmallVec::new();
            let mut count = 0;
            while pairs.len() < ROWS {
                while self.reads.len() < AHEAD
                    && let Some(&i) = left.selection.get(self.next)
                {
                    let since = n.right.step.map(|s| (s, Since::now(run)));
                    let reading = n.right.read(run, left.row(i)).await?;
                    if let Some((step, since)) = since {
                        since.add(run, step);
                        run.measure(step).loops += 1;
                    }
                    self.reads.push_back((i, reading));
                    self.next += 1;
                }
                let Some((i, reading)) = self.reads.front_mut() else {
                    break;
                };
                let since = n.right.step.map(|s| (s, Since::now(run)));
                let batch = reading.next(run, &n.right.access).await?;
                if let Some((step, since)) = since {
                    let time = since.add(run, step);
                    let m = run.measure(step);
                    m.first += time;
                    m.rows += batch.as_ref().map_or(0, |b| b.len()) as u64;
                }
                if let Some(batch) = batch {
                    let rows = count..count + batch.len() as u32;
                    count = rows.end;
                    pairs.extend(rows.map(|right| Pair { left: *i, right }));
                    batches.push((n.right.access.clone(), batch));
                    continue;
                }
                if n.kind.needs_end() {
                    pairs.push(Pair {
                        left: *i,
                        right: NOBODY,
                    });
                }
                self.reads.pop_front();
            }
            let last = self.reads.is_empty() && self.next == left.selection.len();
            let failed = if last { left.failed.take() } else { None };
            let mut held = run.pool.held(batches);
            let copied = if last {
                held.chunks.extend(self.chunk.take());
                None
            } else {
                self.chunk.as_ref()
            };
            let width = n.right.width;
            let size = (pairs.len(), width);
            let mut out = Chunk::new(run.pool, &run.account, held, size, |held, values| {
                copy_left(held, copied, (width, &pairs), values)?;
                let base = n.right.base as usize;
                let found = held.batches.iter();
                let found = found.flat_map(|(a, b)| (0..b.len()).map(move |i| (a, b, i)));
                let rows = values.chunks_mut(width.max(1)).zip(&pairs);
                let rows = rows.filter(|(_, p)| p.right != NOBODY);
                for ((row, _), (access, batch, i)) in rows.zip(found) {
                    let to = &mut row[base..base + access.columns()];
                    batch.read(access, i, &held.arena, to)?;
                }
                Ok(())
            })?;
            joined(run, (n.kind, &n.on), &mut self.matches, &pairs, &mut out)?;
            n.pipe.run(&mut run.cx, &mut out)?;
            if out.failed.is_none() {
                out.failed = failed;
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
