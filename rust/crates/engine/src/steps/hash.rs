//! Joins that keep one side in a hash table.

use super::join::{JoinKind, Matches, NOBODY, Pair, copy_left, joined};
use super::team::address;
use super::{ROWS, Scan, copy_row};
use crate::chunk::{Chunk, Copies};
use crate::error::{Error, Result};
use crate::key::{Index, append_all};
use crate::memory::Charge;
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Prepared, Run, Step};
use std::sync::Arc;

/// Reads the right side first and keeps what is wanted of it. Without keys each row of the left
/// side meets all rows of the right one. The result has the order of the left side.
pub struct HashJoin {
    pub left: Box<dyn Node>,
    pub right: Box<dyn Node>,
    /// The values that have to be equal, of the same types on both sides. NULLs equal nothing.
    pub left_keys: Vec<Operand>,
    pub right_keys: Vec<Operand>,
    /// What is kept of the right side. It gets into the registers from `base` on.
    pub take: Vec<Operand>,
    pub base: u32,
    pub width: usize,
    pub kind: JoinKind,
    /// The condition of the join besides the keys.
    pub on: Pipe,
    pub pipe: Pipe,
}

impl Node for HashJoin {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            left: self.left.start(run)?,
            kept: run.built.get(&address(self)).and_then(|k| k.clone().downcast().ok()),
            chunk: None,
            next: 0,
            follow: NOBODY,
            matches: Matches::default(),
        }))
    }

    fn name(&self) -> &'static str {
        "hash join"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.left, &*self.right]
    }

    fn spread(&self) -> Option<&Scan> {
        self.left.spread()
    }

    fn prepare<'s>(&'s self, run: &'s mut Run<'_>) -> Prepared<'s> {
        Box::pin(async move {
            let kept = Kept::of(self, run).await?;
            let some = !kept.next.is_empty() || !self.needs_right();
            run.built.insert(address(self), Arc::new(kept));
            Ok(some && self.left.prepare(run).await?)
        })
    }
}

impl HashJoin {
    /// Whether rows of the left side are nothing without one of the right side.
    fn needs_right(&self) -> bool {
        matches!(self.kind, JoinKind::Inner | JoinKind::Semi)
    }
}

/// The rows of the right side.
struct Kept {
    rows: Vec<Copies>,
    /// The first and the last row of each key.
    index: Index,
    ends: Vec<(u32, u32)>,
    /// The next row with the same key, or `NOBODY`. Each row is found by its number.
    next: Vec<u32>,
    places: Vec<(u32, u32)>,
    /// The bytes of `rows`.
    texts: usize,
    charge: Charge,
}

impl Kept {
    fn new(run: &Run<'_>) -> Kept {
        Kept {
            rows: vec![],
            index: Index::default(),
            ends: vec![],
            next: vec![],
            places: vec![],
            texts: 0,
            charge: Charge::new(&run.account),
        }
    }

    /// Reads the right side of a join.
    async fn of(n: &HashJoin, run: &mut Run<'_>) -> Result<Kept> {
        let mut kept = Kept::new(run);
        let mut right = n.right.start(run)?;
        while let Some(mut c) = right.next(run).await? {
            kept.add(run, n, &c)?;
            c.check()?;
            c.recycle(run.pool);
        }
        Ok(kept)
    }

    fn add(&mut self, run: &mut Run<'_>, n: &HashJoin, chunk: &Chunk) -> Result<()> {
        let first_only = !matches!(n.kind, JoinKind::Inner | JoinKind::Left) && n.on.is_empty();
        let mut key = vec![];
        let mut rows = run.cx.list();
        for &i in &chunk.selection {
            key.clear();
            if !append_all(&mut key, &n.right_keys, &run.cx.params, chunk.row(i)) {
                continue;
            }
            let row = self.next.len() as u32;
            if row == NOBODY - 1 {
                return Err(Error::Memory("statement"));
            }
            let (number, new) = self.index.number(&key);
            if !new && first_only {
                continue;
            }
            if new {
                self.ends.push((row, row));
            } else {
                let last = &mut self.ends[number as usize].1;
                self.next[*last as usize] = row;
                *last = row;
            }
            self.next.push(NOBODY);
            self.places
                .push((self.rows.len() as u32, rows.len() as u32));
            rows.push(i);
        }
        if !rows.is_empty() {
            let copies = Copies::of(chunk, &rows, &n.take, &run.cx.params);
            self.texts += copies.size();
            self.rows.push(copies);
        }
        run.cx.give_list(rows);
        let lists = self.ends.capacity() + self.places.capacity();
        self.charge
            .set(self.texts + self.index.size() + lists * 8 + self.next.capacity() * 4)
    }
}

struct State<'p> {
    node: &'p HashJoin,
    left: Box<dyn Step + 'p>,
    /// Nothing until the right side was read.
    kept: Option<Arc<Kept>>,
    chunk: Option<Chunk>,
    /// The next selected row of `chunk`, and the row of the right side that comes next for it
    /// if it has had some already.
    next: usize,
    follow: u32,
    matches: Matches,
}

impl State<'_> {
    /// Finds the next pairs for the rows of a chunk.
    fn pairs(&mut self, run: &Run<'_>, kept: &Kept, left: &Chunk) -> Vec<Pair> {
        let n = self.node;
        let mut pairs = Vec::with_capacity(left.selection.len().min(ROWS));
        let mut key = vec![];
        while let Some(&i) = left.selection.get(self.next) {
            let mut right = std::mem::replace(&mut self.follow, NOBODY);
            if right == NOBODY {
                key.clear();
                if append_all(&mut key, &n.left_keys, &run.cx.params, left.row(i))
                    && let Some(number) = kept.index.find(&key)
                {
                    right = kept.ends[number as usize].0;
                }
            }
            while right != NOBODY {
                if pairs.len() >= ROWS {
                    self.follow = right;
                    return pairs;
                }
                pairs.push(Pair { left: i, right });
                right = kept.next[right as usize];
            }
            if n.kind.needs_end() {
                pairs.push(Pair {
                    left: i,
                    right: NOBODY,
                });
            }
            self.next += 1;
            if pairs.len() >= ROWS {
                break;
            }
        }
        pairs
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        let kept = match &self.kept {
            Some(k) => k.clone(),
            None => self.kept.insert(Arc::new(Kept::of(n, run).await?)).clone(),
        };
        loop {
            let Some(mut left) = (match self.chunk.take() {
                Some(c) => Some(c),
                None => {
                    if kept.next.is_empty() && n.needs_right() {
                        return Ok(None); // the left side cannot find anything
                    }
                    self.next = 0;
                    self.left.next(run).await?
                }
            }) else {
                return Ok(None);
            };
            let pairs = self.pairs(run, &kept, &left);
            let last = self.next == left.selection.len();
            let failed = if last { left.failed.take() } else { None };
            let mut held = run.pool.held(Default::default());
            if last {
                held.chunks.push(left);
            } else {
                self.chunk = Some(left);
            }
            let size = (pairs.len(), n.width);
            let mut out = Chunk::new(run.pool, &run.account, held, size, |held, values| {
                copy_left(held, self.chunk.as_ref(), (n.width, &pairs), values)?;
                let base = n.base as usize;
                for (row, p) in values.chunks_mut(n.width.max(1)).zip(&pairs) {
                    if p.right != NOBODY {
                        let (chunk, i) = kept.places[p.right as usize];
                        let from = kept.rows[chunk as usize].row(i);
                        copy_row(&held.arena, from, &mut row[base..base + from.len()])?;
                    }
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
            run.turn().await?;
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
