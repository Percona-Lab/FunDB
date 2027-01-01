//! Sorts rows.

use super::limit::number;
use super::{ROWS, copied, copy_row};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::key::{Keys, append_ordered};
use crate::memory::Charge;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};

/// What to sort by.
#[derive(Clone, Debug)]
pub struct SortKey {
    pub of: Operand,
    pub descends: bool,
}

/// Sorts rows. Equal ones keep their order.
pub struct Sort {
    pub below: Box<dyn Node>,
    pub by: Vec<SortKey>,
    /// What is kept of each row. It gets into the first registers.
    pub take: Vec<Operand>,
    pub width: usize,
    /// How many rows are wanted at most: the sum of these. The others are forgotten early.
    pub most: Option<(Operand, Operand)>,
}

impl Node for Sort {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let most = match &self.most {
            Some((a, b)) => number(a, &run.cx.params)?.saturating_add(number(b, &run.cx.params)?),
            None => u64::MAX,
        };
        Ok(Box::new(State {
            node: self,
            below: Some(self.below.start(run)?),
            most: usize::try_from(most).unwrap_or(usize::MAX),
            chunks: vec![],
            keys: Keys::default(),
            rows: vec![],
            last: None,
            charge: Charge::new(&run.account),
            returned: 0,
        }))
    }

    fn name(&self) -> &'static str {
        if self.most.is_some() {
            "first rows"
        } else {
            "sort"
        }
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

/// A row that is kept.
#[derive(Clone, Copy)]
struct Row {
    /// The first bytes of the key, which often decide.
    begin: u64,
    key: u32,
    chunk: u32,
    row: u32,
}

struct State<'p> {
    node: &'p Sort,
    below: Option<Box<dyn Step + 'p>>,
    most: usize,
    chunks: Vec<Chunk>,
    keys: Keys,
    rows: Vec<Row>,
    /// The key of the last row that can still be wanted.
    last: Option<Box<[u8]>>,
    charge: Charge,
    returned: usize,
}

fn beginning(key: &[u8]) -> u64 {
    let mut b = [0; 8];
    let n = key.len().min(8);
    b[..n].copy_from_slice(&key[..n]);
    u64::from_be_bytes(b)
}

impl State<'_> {
    fn sort(&mut self) {
        let keys = &self.keys;
        self.rows.sort_unstable_by(|a, b| {
            a.begin
                .cmp(&b.begin)
                .then_with(|| keys.get(a.key).cmp(keys.get(b.key)))
                .then(a.key.cmp(&b.key))
        });
    }

    fn add(&mut self, run: &mut Run<'_>, chunk: &Chunk) -> Result<()> {
        let (mut key, mut rows) = (vec![], run.cx.list());
        for &i in &chunk.selection {
            key.clear();
            let row = chunk.row(i);
            for k in &self.node.by {
                append_ordered(&mut key, &k.of.value(&run.cx.params, row), k.descends);
            }
            if self.last.as_ref().is_some_and(|last| key[..] >= **last) {
                continue;
            }
            self.rows.push(Row {
                begin: beginning(&key),
                key: self.keys.len() as u32,
                chunk: self.chunks.len() as u32,
                row: rows.len() as u32,
            });
            self.keys.push(&key);
            rows.push(i);
        }
        if !rows.is_empty() {
            self.chunks
                .push(copied(run, chunk, &rows, &self.node.take)?);
        }
        run.cx.give_list(rows);
        if self.rows.len() > self.most.saturating_mul(2).max(ROWS) {
            self.prune(run)?;
        }
        self.charge
            .set(self.keys.size() + self.rows.capacity() * size_of::<Row>())
    }

    /// Forgets rows that are not wanted.
    fn prune(&mut self, run: &mut Run<'_>) -> Result<()> {
        self.sort();
        self.rows.truncate(self.most);
        let (mut keys, mut chunks) = (Keys::default(), vec![]);
        let every: Vec<Operand> = (0..self.node.take.len() as u32).map(Operand::Reg).collect();
        // Equal keys keep their order, as the new numbers of the rows are in order.
        for part in self.rows.chunks_mut(ROWS) {
            let size = (part.len(), every.len());
            let held = run.pool.held(Default::default());
            let old = &self.chunks;
            let kept = Chunk::new(run.pool, &run.account, held, size, |held, values| {
                for (to, r) in values.chunks_mut(every.len().max(1)).zip(part.iter()) {
                    copy_row(&held.arena, old[r.chunk as usize].row(r.row), to)?;
                }
                Ok(())
            })?;
            for (i, r) in part.iter_mut().enumerate() {
                let key = keys.len() as u32;
                keys.push(self.keys.get(r.key));
                (r.key, r.chunk, r.row) = (key, chunks.len() as u32, i as u32);
            }
            chunks.push(kept.counted()?);
        }
        self.last = self.rows.last().map(|r| keys.get(r.key).into());
        (self.keys, self.chunks) = (keys, chunks);
        Ok(())
    }

    async fn result(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        if let Some(mut below) = self.below.take() {
            if self.most == 0 {
                return Ok(None);
            }
            while let Some(mut c) = below.next(run).await? {
                self.add(run, &c)?;
                c.check()?;
                c.recycle(run.pool);
            }
            self.sort();
            self.rows.truncate(self.most);
        }
        run.turn().await?;
        let from = self.returned;
        let rows = &self.rows[from..self.rows.len().min(from + ROWS)];
        if rows.is_empty() {
            return Ok(None);
        }
        self.returned += rows.len();
        let held = run.pool.held(Default::default());
        let (size, chunks) = ((rows.len(), self.node.width), &self.chunks);
        Chunk::new(run.pool, &run.account, held, size, |held, values| {
            for (to, r) in values.chunks_mut(size.1.max(1)).zip(rows) {
                copy_row(&held.arena, chunks[r.chunk as usize].row(r.row), to)?;
            }
            Ok(())
        })?
        .counted()
        .map(Some)
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.result(run))
    }
}
