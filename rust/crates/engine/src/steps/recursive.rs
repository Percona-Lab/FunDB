//! Queries that read their own result, as WITH RECURSIVE has them.

use super::ROWS;
use crate::chunk::Chunk;
use crate::error::{Error, Raised, Result};
use crate::key::{Index, append_all};
use crate::memory::{Account, Charge};
use crate::pipe::Pipe;
use crate::program::{Operand, Reg};
use crate::run::{Next, Node, Run, Step};
use fundb_store::OwnedValue;
use std::collections::VecDeque;
use std::sync::Arc;

/// Returns the rows of the first parts and then those of the others, which see the rows that came
/// since they ran last (see `Recent`) and run until there are no new ones.
pub struct Recursive {
    /// All parts, which put their columns into the first registers.
    pub parts: Vec<Box<dyn Node>>,
    /// How many of them do not see the result.
    pub first: usize,
    /// Parts before this one return only rows that are new.
    pub distinct: usize,
    pub columns: usize,
    /// The place of the rows, see `Recent`.
    pub slot: usize,
    /// The error for a part that was to run more often than `Run::most_rounds`.
    pub too_often: fn(u64) -> Raised,
    /// The columns that are returned, from the first register on.
    pub take: Vec<u32>,
    pub width: usize,
    pub pipe: Pipe,
}

/// The rows that a part of a `Recursive` sees in this round.
pub struct Recent {
    pub slot: usize,
    pub take: Vec<u32>,
    pub width: usize,
    pub pipe: Pipe,
}

/// Rows that somebody still has to read.
#[derive(Debug)]
pub(crate) struct Log {
    columns: usize,
    values: VecDeque<OwnedValue>,
    texts: usize,
    /// The number of the first row that is there, and of the one behind the last.
    first: usize,
    end: usize,
    /// What `Recent` returns now.
    shown: (usize, usize),
    charge: Charge,
}

impl Log {
    fn new(account: &Arc<Account>, columns: usize) -> Log {
        Log {
            columns,
            values: VecDeque::new(),
            texts: 0,
            first: 0,
            end: 0,
            shown: (0, 0),
            charge: Charge::new(account),
        }
    }

    fn push(&mut self, row: impl Iterator<Item = OwnedValue>) {
        for v in row {
            self.texts += v.s.len();
            self.values.push_back(v);
        }
        self.end += 1;
    }

    fn charge(&mut self) -> Result<()> {
        let values = self.values.capacity() * size_of::<OwnedValue>();
        self.charge.set(values + self.texts)
    }

    fn forget(&mut self, before: usize) {
        let gone = self.values.drain(..(before - self.first) * self.columns);
        self.texts -= gone.map(|v| v.s.len()).sum::<usize>();
        self.first = before;
    }
}

/// Makes a chunk of rows `from..to` of a log.
fn chunk(
    run: &mut Run<'_>,
    slot: usize,
    (from, to): (usize, usize),
    (take, width): (&[u32], usize),
    pipe: &Pipe,
) -> Result<Chunk> {
    let held = run.pool.held(Default::default());
    let log = &run.logs[slot];
    let size = (to - from, width);
    let chunk = Chunk::new(run.pool, &run.account, held, size, |held, values| {
        for (i, row) in values.chunks_mut(width.max(1)).enumerate() {
            let at = (from - log.first + i) * log.columns;
            for (v, c) in row.iter_mut().zip(take) {
                *v = log.values[at + *c as usize].get().copied_to(&held.arena)?;
            }
        }
        Ok(())
    });
    let mut chunk = chunk.and_then(Chunk::counted)?;
    pipe.run(&mut run.cx, &mut chunk)?;
    Ok(chunk)
}

impl Node for Recursive {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        while run.logs.len() <= self.slot {
            run.logs.push(Log::new(&run.account, 0));
        }
        run.logs[self.slot] = Log::new(&run.account, self.columns);
        Ok(Box::new(State {
            node: self,
            began: 0,
            at: 0,
            readers: vec![Reader::default(); self.parts.len() - self.first],
            seen: Index::default(),
            charge: Charge::new(&run.account),
            returned: 0,
            wanted: 1,
            over: false,
            failed: None,
        }))
    }

    fn name(&self) -> &'static str {
        "recursive"
    }

    fn below(&self) -> Vec<&dyn Node> {
        self.parts.iter().map(|n| &**n).collect()
    }
}

/// How far a part that sees the result has come.
#[derive(Clone, Default)]
struct Reader {
    rows: usize,
    rounds: u64,
}

struct State<'p> {
    node: &'p Recursive,
    /// How many of the first parts have run.
    began: usize,
    /// The other part that runs now.
    at: usize,
    readers: Vec<Reader>,
    seen: Index,
    charge: Charge,
    /// How many rows were returned, and how many the next chunk should have: more and more, so
    /// that who needs few rows gets them early.
    returned: usize,
    wanted: usize,
    over: bool,
    failed: Option<Error>,
}

impl State<'_> {
    /// Adds the rows of a part.
    async fn collect(&mut self, run: &mut Run<'_>, part: usize) -> Result<()> {
        let n = self.node;
        let mut step = n.parts[part].start(run)?;
        let of: Vec<Operand> = (0..n.columns as Reg).map(Operand::Reg).collect();
        let mut key = vec![];
        while let Some(mut c) = step.next(run).await? {
            let log = &mut run.logs[n.slot];
            for &i in &c.selection {
                let row = c.row(i);
                if part < n.distinct {
                    key.clear();
                    append_all(&mut key, &of, &run.cx.params, row);
                    if !self.seen.number(&key).1 {
                        continue;
                    }
                }
                log.push(row[..n.columns].iter().map(|v| v.to_owned()));
            }
            log.charge()?;
            self.charge.set(self.seen.size())?;
            c.check()?;
            c.recycle(run.pool);
        }
        Ok(())
    }

    /// Runs the next part, or finds that no part has new rows to see.
    async fn round(&mut self, run: &mut Run<'_>) -> Result<()> {
        let n = self.node;
        if self.began < n.first {
            self.began += 1;
            return self.collect(run, self.began - 1).await;
        }
        let end = run.logs[n.slot].end;
        let parts = self.readers.len();
        let next = (self.at..self.at + parts).find(|r| self.readers[r % parts].rows < end);
        let Some(next) = next else {
            self.over = true;
            return Ok(());
        };
        self.at = next % parts;
        let r = &mut self.readers[self.at];
        r.rounds += 1;
        if r.rounds > run.most_rounds {
            return Err(Error::Raised(Box::new((n.too_often)(r.rounds))));
        }
        run.logs[n.slot].shown = (r.rows, end);
        r.rows = end;
        self.collect(run, n.first + self.at).await?;
        let read = self.readers.iter().map(|r| r.rows).min();
        let read = read.unwrap_or(end).min(self.returned);
        run.logs[n.slot].forget(read);
        Ok(())
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        loop {
            let ready = run.logs[n.slot].end - self.returned;
            if ready >= self.wanted || self.over && ready > 0 {
                let rows = (self.returned, self.returned + ready.min(ROWS));
                self.returned = rows.1;
                self.wanted = (self.wanted * 2).min(ROWS);
                return chunk(run, n.slot, rows, (&n.take, n.width), &n.pipe).map(Some);
            }
            if self.over {
                return self.failed.take().map_or(Ok(None), Err);
            }
            run.turn().await?;
            match self.round(run).await {
                // The rows before it count.
                Err(e @ Error::Raised(_)) => (self.failed, self.over) = (Some(e), true),
                done => done?,
            }
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}

impl Node for Recent {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let Some(log) = run.logs.get(self.slot) else {
            return Err(Error::Plan("rows of a round that is not there"));
        };
        Ok(Box::new(Shown {
            node: self,
            left: log.shown,
        }))
    }

    fn name(&self) -> &'static str {
        "recent"
    }
}

struct Shown<'p> {
    node: &'p Recent,
    left: (usize, usize),
}

impl Step for Shown<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            let (from, end) = self.left;
            if from == end {
                return Ok(None);
            }
            run.turn().await?;
            let (n, to) = (self.node, end.min(from + ROWS));
            self.left.0 = to;
            chunk(run, n.slot, (from, to), (&n.take, n.width), &n.pipe).map(Some)
        })
    }
}
