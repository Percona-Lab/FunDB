//! Joins that look rows up for each row of the left side.

use super::join::{JoinKind, Matches, NOBODY, Pair, copy_left, joined};
use super::scan::Reading;
use super::{ROWS, Scan};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::pipe::Pipe;
use crate::run::{Next, Node, Run, Step};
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

impl LookupJoin {
    fn with<'p>(&'p self, left: Box<dyn Step + 'p>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            left,
            chunk: None,
            next: 0,
            reads: VecDeque::new(),
            asked: VecDeque::new(),
            matches: Matches::default(),
        }))
    }
}

impl Node for LookupJoin {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let left = self.left.start(run)?;
        self.with(left)
    }

    fn start_on<'p>(
        &'p self,
        run: &mut Run<'_>,
        rows: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        let left = self.left.start_on(run, rows)?;
        self.with(left)
    }

    fn name(&self) -> &'static str {
        "lookup join"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.left]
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
    /// How many of these have asked for the rows that an index led to, and for how many each.
    asked: VecDeque<usize>,
    matches: Matches,
}

/// For how many rows of the left side the join reads at once.
const AHEAD: usize = 128;
/// The most rows that it asks for by the entries of an index, before those that come next.
const ROWS_AHEAD: usize = 1024;

/// Has the reads whose entries of an index have arrived ask for their rows, so that requests travel
/// together. It waits for the entries of the first one.
async fn ask(
    run: &mut Run<'_>,
    reads: &mut VecDeque<(u32, Reading<'_>)>,
    asked: &mut VecDeque<usize>,
) -> Result<()> {
    while asked.iter().sum::<usize>() < ROWS_AHEAD
        && let Some((_, reading)) = reads.get_mut(asked.len())
        && let Some(n) = reading.ahead(run, asked.is_empty()).await?
    {
        asked.push_back(n);
    }
    Ok(())
}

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
                    let reading = n.right.read(run, left.row(i)).await?;
                    self.reads.push_back((i, reading));
                    self.next += 1;
                }
                ask(run, &mut self.reads, &mut self.asked).await?;
                let Some((i, reading)) = self.reads.front_mut() else {
                    break;
                };
                if let Some(batch) = reading.next(run, &n.right.access).await? {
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
                self.asked.pop_front();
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
