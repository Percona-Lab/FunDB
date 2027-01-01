//! Rows on their way through a plan.

use crate::context::Context;
use crate::error::{Error, Result};
use crate::memory::{Account, Charge};
use crate::program::Operand;
use fundb_store::{Access, Arena, OwnedValue, RowBatch, Value};
use self_cell::self_cell;
use smallvec::SmallVec;
use std::sync::Arc;

type Rows<'a> = Vec<Value<'a>>;

/// What the values of a chunk borrow from.
pub struct Held {
    pub batches: SmallVec<[(Arc<Access>, RowBatch); 1]>,
    pub chunks: Vec<Chunk>,
    pub arena: Arena,
}

self_cell! {
    struct Cell {
        owner: Held,
        #[covariant]
        dependent: Rows,
    }
}

/// Rows with a value for each register. It owns what the values borrow: answers of FoundationDB,
/// other chunks, and an arena for what was computed.
pub struct Chunk {
    cell: Cell,
    width: usize,
    /// The rows that count, in this order.
    pub selection: Vec<u32>,
    /// What went wrong with the row after the last selected one. Who takes rows out of the
    /// chunk until the last one has to look at it.
    pub failed: Option<Error>,
    charge: Charge,
}

self_cell! {
    struct Texts {
        owner: Vec<u8>,
        #[covariant]
        dependent: Rows,
    }
}

/// Copies of some values of some rows, which several tasks can read.
pub(crate) struct Copies {
    cell: Texts,
    width: usize,
}

impl Copies {
    pub fn of(chunk: &Chunk, rows: &[u32], of: &[Operand], params: &[OwnedValue]) -> Copies {
        let values = || {
            let rows = rows.iter().map(|i| chunk.row(*i));
            rows.flat_map(|r| of.iter().map(move |o| o.value(params, r)))
        };
        let mut texts = vec![];
        values().for_each(|v| texts.extend_from_slice(v.s));
        let cell = Texts::new(texts, |texts| {
            let mut rest = &texts[..];
            let copy = |v: Value<'_>| {
                let (s, after) = rest.split_at(v.s.len());
                rest = after;
                Value { s, ..v }
            };
            values().map(copy).collect()
        });
        Copies {
            cell,
            width: of.len(),
        }
    }

    #[inline]
    pub fn row(&self, i: u32) -> &[Value<'_>] {
        let at = i as usize * self.width;
        &self.cell.borrow_dependent()[at..at + self.width]
    }

    pub fn size(&self) -> usize {
        size_of_val(&self.cell.borrow_dependent()[..]) + self.cell.borrow_owner().len()
    }
}

/// The values of a chunk while they are computed.
pub struct Table<'c, 'a> {
    pub values: &'c mut [Value<'a>],
    pub width: usize,
    /// Rows from here on do not count, because of an error.
    pub end: u32,
    pub failed: Option<Error>,
}

impl<'a> Table<'_, 'a> {
    /// The registers of a row.
    #[inline]
    pub fn row(&mut self, i: u32) -> &mut [Value<'a>] {
        let at = i as usize * self.width;
        &mut self.values[at..at + self.width]
    }

    /// Notes that a row fails. Of several the first one counts, as if the rows had been
    /// computed one after the other.
    pub fn fail(&mut self, row: u32, e: Error) {
        if row < self.end {
            self.end = row;
            self.failed = Some(e);
        }
    }
}

/// Memory of chunks that are gone, for the next ones.
pub struct Pool {
    /// The most bytes of the arena of a chunk.
    most: usize,
    values: Vec<Vec<Value<'static>>>,
    selections: Vec<Vec<u32>>,
    arenas: Vec<Arena>,
}

/// What the pool keeps at most of each kind, and how large each may be.
const KEPT: usize = 4;
const KEPT_BYTES: usize = 256 << 10;

/// The same memory for values that borrow from something else.
fn relabelled<'b>(mut v: Vec<Value<'_>>) -> Vec<Value<'b>> {
    v.clear();
    v.into_iter().map(|_| Value::NULL).collect() // the library does this in place
}

impl Pool {
    pub fn new(most: usize) -> Pool {
        Pool {
            most,
            values: vec![],
            selections: vec![],
            arenas: vec![],
        }
    }

    /// The most bytes of the arena of a chunk.
    pub(crate) fn most(&self) -> usize {
        self.most
    }

    fn take(&mut self) -> Vec<Value<'static>> {
        self.values.pop().unwrap_or_default()
    }

    pub fn arena(&mut self) -> Arena {
        self.arenas.pop().unwrap_or_else(|| Arena::new(self.most))
    }

    /// For chunks that hold nothing but this.
    pub fn held(&mut self, batches: SmallVec<[(Arc<Access>, RowBatch); 1]>) -> Held {
        Held {
            batches,
            chunks: vec![],
            arena: self.arena(),
        }
    }
}

impl Chunk {
    /// Makes a chunk of `rows` rows, all selected. `fill` gets registers that are NULL.
    pub fn new(
        pool: &mut Pool,
        account: &Arc<Account>,
        held: Held,
        (rows, width): (usize, usize),
        fill: impl for<'a> FnOnce(&'a Held, &mut [Value<'a>]) -> Result<()>,
    ) -> Result<Chunk> {
        Chunk::grown(pool, account, held, width, |held, values, charge| {
            charge.set(rows * width * size_of::<Value>())?;
            values.resize(rows * width, Value::NULL);
            fill(held, values).map(|()| rows)
        })
    }

    /// Makes a chunk of as many rows as `fill` adds. It returns their number and counts their
    /// memory.
    pub fn grown(
        pool: &mut Pool,
        account: &Arc<Account>,
        held: Held,
        width: usize,
        fill: impl for<'a> FnOnce(&'a Held, &mut Vec<Value<'a>>, &mut Charge) -> Result<usize>,
    ) -> Result<Chunk> {
        let mut charge = Charge::new(account);
        let (values, mut rows) = (pool.take(), 0);
        let cell = Cell::try_new(held, |held| {
            let mut values: Rows = relabelled(values);
            rows = fill(held, &mut values, &mut charge)?;
            Ok::<_, Error>(values)
        })?;
        let mut selection = pool.selections.pop().unwrap_or_default();
        selection.extend(0..rows as u32);
        Ok(Chunk {
            cell,
            width,
            selection,
            failed: None,
            charge,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// How many rows there are, also those that do not count.
    pub fn rows(&self) -> usize {
        self.cell.borrow_dependent().len() / self.width.max(1)
    }

    #[inline]
    pub fn values(&self) -> &[Value<'_>] {
        self.cell.borrow_dependent()
    }

    #[inline]
    pub fn row(&self, i: u32) -> &[Value<'_>] {
        let at = i as usize * self.width;
        &self.cell.borrow_dependent()[at..at + self.width]
    }

    /// The bytes that it takes, without the answers of FoundationDB, which their client counts.
    pub fn bytes(&self) -> usize {
        self.charge.bytes()
    }

    /// Computes something for the selected rows. `work` can change the selection. Rows from one
    /// that fails on are not selected afterwards.
    pub fn compute(
        &mut self,
        cx: &mut Context<'_>,
        work: impl for<'a> FnOnce(
            &mut Context<'_>,
            &'a Arena,
            &mut Table<'_, 'a>,
            &mut Vec<u32>,
        ) -> Result<()>,
    ) -> Result<()> {
        let (width, selection) = (self.width, &mut self.selection);
        let (failed, size) = self.cell.with_dependent_mut(|held, values| {
            let mut t = Table {
                values,
                width,
                end: u32::MAX,
                failed: None,
            };
            work(cx, &held.arena, &mut t, selection)?;
            if t.failed.is_some() {
                let end = t.end;
                selection.truncate(selection.partition_point(|&i| i < end));
            }
            cx.pass(t.end);
            Ok::<_, Error>((t.failed, held.arena.size()))
        })?;
        if failed.is_some() {
            self.failed = failed;
        }
        self.charge.set(size_of_val(self.values()) + size)
    }

    /// Counts what `fill` has put into the arena.
    pub(crate) fn counted(mut self) -> Result<Chunk> {
        let size = self.cell.borrow_owner().arena.size();
        let values = size_of_val(self.values());
        self.charge.set(values + size)?;
        Ok(self)
    }

    /// Returns what went wrong, if all rows before it were used.
    pub fn check(&mut self) -> Result<()> {
        self.failed.take().map_or(Ok(()), Err)
    }

    /// Gives the memory to the pool.
    pub fn recycle(mut self, pool: &mut Pool) {
        if pool.values.len() < KEPT {
            let v = self
                .cell
                .with_dependent_mut(|_, v| relabelled(std::mem::take(v)));
            if v.capacity() * size_of::<Value>() <= KEPT_BYTES {
                pool.values.push(v);
            }
        }
        if pool.selections.len() < KEPT && self.selection.capacity() * 4 <= KEPT_BYTES {
            self.selection.clear();
            pool.selections.push(self.selection);
        }
        let held = self.cell.into_owner();
        let mut arena = held.arena;
        if pool.arenas.len() < KEPT && arena.size() > 0 && arena.size() <= KEPT_BYTES {
            arena.reset();
            pool.arenas.push(arena);
        }
        for c in held.chunks {
            c.recycle(pool);
        }
    }
}
