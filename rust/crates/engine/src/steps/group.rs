//! Groups rows and computes sums, counts and their like.

use super::{ROWS, copied, copy_row};
use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::Result;
use crate::key::{Index, append, append_all};
use crate::memory::Charge;
use crate::pipe::Pipe;
use crate::program::Operand;
use crate::run::{Next, Node, Run, Step};
use fundb_store::{Arena, Kind, Value};
use hashbrown::HashTable;

/// A function of the rows of a group.
pub trait Aggregate: Send + Sync {
    /// Begins without rows.
    fn start(&self) -> Box<dyn Totals>;

    /// Whether it is the largest value, or the smallest one. Nothing for others.
    fn extreme(&self) -> Option<bool> {
        None
    }
}

impl<T: Aggregate + ?Sized> Aggregate for std::sync::Arc<T> {
    fn start(&self) -> Box<dyn Totals> {
        (**self).start()
    }
}

/// What an aggregate has seen of each group. Groups have numbers from 0.
pub trait Totals: Send {
    /// Adds rows of a chunk, of which the i-th one belongs to `groups[i]`. `of` are the operands
    /// of the aggregate, of which the first one is not NULL. There are `count` groups now.
    fn add(
        &mut self,
        cx: &mut Context<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()>;

    /// Takes rows out that were added before. It returns false if it cannot do that.
    fn remove(
        &mut self,
        _cx: &mut Context<'_>,
        _of: &[Operand],
        _chunk: &Chunk,
        _rows: &[u32],
        _groups: &[u32],
    ) -> Result<bool> {
        Ok(false)
    }

    /// The result for a group.
    fn value<'a>(&self, cx: &mut Context<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>>;

    /// Forgets all groups but this one, which becomes number 0.
    fn keep(&mut self, group: u32);

    /// The bytes that it takes.
    fn size(&self) -> usize;
}

/// A result of `Group` for each group.
pub struct Output {
    pub of: Vec<Operand>,
    pub aggregate: Box<dyn Aggregate>,
    /// Equal values of a group count once.
    pub distinct: bool,
}

/// Groups rows by some values. The result has in its first registers `first`, as the first row
/// of each group has them, and then the outputs.
pub struct Group {
    pub below: Box<dyn Node>,
    /// Without keys there is exactly one group, also if there are no rows.
    pub keys: Vec<Operand>,
    pub first: Vec<Operand>,
    pub outputs: Vec<Output>,
    /// The rows of a group follow each other, so that it can be returned at the end of them.
    pub ordered: bool,
    pub width: usize,
    pub pipe: Pipe,
}

impl Node for Group {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            below: Some(self.below.start(run)?),
            groups: Groups::default(),
            first: vec![],
            totals: self.outputs.iter().map(|o| o.aggregate.start()).collect(),
            seen: self.outputs.iter().map(|_| Index::default()).collect(),
            charge: Charge::new(&run.account),
            returned: 0,
            finished: None,
        }))
    }

    fn name(&self) -> &'static str {
        if self.ordered {
            "ordered group"
        } else {
            "group"
        }
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

/// Numbers the groups.
#[derive(Default)]
pub(super) struct Groups {
    count: u32,
    /// Groups with a single key that is a signed integer.
    by_number: HashTable<(u64, u32)>,
    /// All others.
    by_key: Index,
    /// The numbers of the groups in `by_key`.
    numbers: Vec<u32>,
    key: Vec<u8>,
}

impl Groups {
    fn hash_number(n: u64) -> u64 {
        crate::key::hash(&n.to_ne_bytes())
    }

    fn number(
        &mut self,
        keys: &[Operand],
        params: &[fundb_store::OwnedValue],
        row: &[Value<'_>],
    ) -> u32 {
        use hashbrown::hash_table::Entry;
        if let [one] = keys {
            let v = one.value(params, row);
            if v.kind == Kind::Int {
                let same = |e: &(u64, u32)| e.0 == v.n;
                let hash = |e: &(u64, u32)| Self::hash_number(e.0);
                return match self.by_number.entry(Self::hash_number(v.n), same, hash) {
                    Entry::Occupied(e) => e.get().1,
                    Entry::Vacant(e) => {
                        e.insert((v.n, self.count));
                        self.count += 1;
                        self.count - 1
                    }
                };
            }
        }
        self.key.clear();
        append_all(&mut self.key, keys, params, row);
        let (number, new) = self.by_key.number(&self.key);
        if new {
            self.numbers.push(self.count);
            self.count += 1;
        }
        self.numbers[number as usize]
    }

    fn size(&self) -> usize {
        self.by_number.capacity() * 17 + self.by_key.size() + self.numbers.capacity() * 4
    }

    fn clear(&mut self) {
        self.count = 0;
        self.by_number.clear();
        self.by_key.clear();
        self.numbers.clear();
    }

    /// Finds the group of each selected row, and appends the rows that begin one.
    fn assign(
        &mut self,
        (keys, params): (&[Operand], &[fundb_store::OwnedValue]),
        chunk: &Chunk,
        groups: &mut Vec<u32>,
        begins: &mut Vec<u32>,
    ) {
        // Rows with the same key often follow each other, as keys of FoundationDB are in order.
        let mut last: Option<(u32, u32)> = None;
        for &i in &chunk.selection {
            let row = chunk.row(i);
            if let Some((j, group)) = last {
                let before = chunk.row(j);
                if keys
                    .iter()
                    .all(|k| k.value(params, row) == k.value(params, before))
                {
                    groups.push(group);
                    continue;
                }
            }
            let known = self.count;
            let group = self.number(keys, params, row);
            if group == known {
                begins.push(i);
            }
            groups.push(group);
            last = Some((i, group));
        }
    }
}

struct State<'p> {
    node: &'p Group,
    /// Nothing once all its rows are in groups.
    below: Option<Box<dyn Step + 'p>>,
    groups: Groups,
    /// The values of the first rows, and the number of the group of the first of each chunk.
    first: Vec<(u32, Chunk)>,
    totals: Vec<Box<dyn Totals>>,
    /// What distinct aggregates have seen.
    seen: Vec<Index>,
    charge: Charge,
    returned: u32,
    /// Groups before this number are complete and can be returned. The chunk has the last row
    /// of the group that may go on.
    finished: Option<(u32, Chunk)>,
}

impl State<'_> {
    fn add(&mut self, run: &mut Run<'_>, chunk: &Chunk) -> Result<()> {
        let n = self.node;
        let (mut groups, mut begins) = (run.cx.list(), run.cx.list());
        let known = self.groups.count;
        if n.keys.is_empty() {
            groups.resize(chunk.selection.len(), 0);
            if known == 0 && !chunk.selection.is_empty() {
                self.groups.count = 1;
                begins.push(chunk.selection[0]);
            }
        } else {
            let of = (&n.keys[..], &run.cx.params[..]);
            self.groups.assign(of, chunk, &mut groups, &mut begins);
        }
        if !begins.is_empty() && !n.first.is_empty() {
            self.first
                .push((known, copied(run, chunk, &begins, &n.first)?));
        }
        let count = self.groups.count as usize;
        let all = n.outputs.iter().zip(&mut self.totals).zip(&mut self.seen);
        let mut size = self.groups.size();
        for ((o, totals), seen) in all {
            let (mut rows, mut of) = (run.cx.list(), run.cx.list());
            if let Some(first) = o.of.first() {
                let mut key = vec![];
                for (&i, &g) in chunk.selection.iter().zip(&groups) {
                    let row = chunk.row(i);
                    if first.value(&run.cx.params, row).is_null() {
                        continue;
                    }
                    if o.distinct {
                        key.clear();
                        key.extend_from_slice(&g.to_ne_bytes());
                        if !append_all(&mut key, &o.of, &run.cx.params, row) || !seen.number(&key).1
                        {
                            continue;
                        }
                    }
                    rows.push(i);
                    of.push(g);
                }
                totals.add(&mut run.cx, &o.of, chunk, &rows, &of, count)?;
            } else {
                totals.add(&mut run.cx, &o.of, chunk, &chunk.selection, &groups, count)?;
            }
            run.cx.give_list(rows);
            run.cx.give_list(of);
            size += totals.size() + seen.size();
        }
        run.cx.give_list(groups);
        run.cx.give_list(begins);
        self.charge.set(size)
    }

    /// Returns the next groups before number `end`.
    fn result(&mut self, run: &mut Run<'_>, end: u32) -> Result<Option<Chunk>> {
        let n = self.node;
        let from = self.returned;
        let to = end.min(from.saturating_add(ROWS as u32));
        if from >= to {
            return Ok(None);
        }
        self.returned = to;
        let held = run.pool.held(Default::default());
        let size = ((to - from) as usize, n.width);
        let (first, totals, cx) = (&self.first, &self.totals, &mut run.cx);
        let mut out = Chunk::new(run.pool, &run.account, held, size, |held, values| {
            for (row, group) in values.chunks_mut(n.width.max(1)).zip(from..to) {
                let at = first.partition_point(|(start, _)| *start <= group);
                if let Some((start, chunk)) = at.checked_sub(1).and_then(|i| first.get(i)) {
                    copy_row(&held.arena, chunk.row(group - start), row)?;
                }
                for (v, t) in row[n.first.len()..].iter_mut().zip(totals) {
                    *v = t.value(cx, group, &held.arena)?;
                }
            }
            Ok(())
        })?
        .counted()?;
        run.cx.pass(u32::MAX);
        n.pipe.run(&mut run.cx, &mut out)?;
        Ok(Some(out))
    }

    /// Forgets the groups that were returned, which are all but the last one.
    fn forget(&mut self, run: &mut Run<'_>, chunk: &Chunk) -> Result<()> {
        let last = self.groups.count - 1;
        for t in &mut self.totals {
            t.keep(last);
        }
        // The values of a distinct aggregate are those of finished groups, except the last one's.
        for s in &mut self.seen {
            let mut kept = Index::default();
            for i in 0..s.keys.len() as u32 {
                let key = s.keys.get(i);
                if key[..4] == last.to_ne_bytes() {
                    let key = [&0u32.to_ne_bytes()[..], &key[4..]].concat();
                    kept.number(&key);
                }
            }
            *s = kept;
        }
        if let Some((start, c)) = self.first.pop() {
            let every: Vec<Operand> = (0..c.width() as u32).map(Operand::Reg).collect();
            let c = copied(run, &c, &[last - start], &every)?;
            self.first.clear();
            self.first.push((0, c));
        }
        self.groups.clear();
        self.returned = 0;
        if let Some(&i) = chunk.selection.last() {
            self.groups
                .number(&self.node.keys, &run.cx.params, chunk.row(i));
        }
        Ok(())
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        loop {
            if let Some((end, chunk)) = self.finished.take() {
                if let Some(out) = self.result(run, end)? {
                    self.finished = Some((end, chunk));
                    return Ok(Some(out));
                }
                self.forget(run, &chunk)?;
                chunk.recycle(run.pool);
            }
            let Some(below) = &mut self.below else {
                return self.result(run, self.groups.count);
            };
            let Some(mut chunk) = below.next(run).await? else {
                self.below = None;
                if self.node.keys.is_empty() && self.groups.count == 0 {
                    self.groups.count = 1;
                    let held = run.pool.held(Default::default());
                    let none = Chunk::new(run.pool, &run.account, held, (0, 1), |_, _| Ok(()))?;
                    for (o, t) in self.node.outputs.iter().zip(&mut self.totals) {
                        t.add(&mut run.cx, &o.of, &none, &[], &[], 1)?;
                    }
                }
                continue;
            };
            self.add(run, &chunk)?;
            chunk.check()?;
            let count = self.groups.count;
            if self.node.ordered && count as usize > ROWS / 2 {
                self.finished = Some((count - 1, chunk));
            } else {
                chunk.recycle(run.pool);
            }
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            if self.below.is_none() {
                run.turn().await?;
            }
            self.rows(run).await
        })
    }
}

/// Appends what makes a value different from others, for those that can tell equal values apart.
pub(super) fn append_exact(key: &mut Vec<u8>, v: &Value) {
    key.push(v.kind as u8);
    key.push(v.scale);
    key.extend_from_slice(&v.n.to_ne_bytes());
    key.extend_from_slice(&(v.s.len() as u32).to_ne_bytes());
    key.extend_from_slice(v.s);
}

/// Whether `a` comes before `b` in the order of their type.
pub(super) fn is_before(a: &Value, b: &Value) -> bool {
    if a.kind == b.kind {
        match a.kind {
            Kind::Int | Kind::Time => return (a.n as i64) < b.n as i64,
            Kind::Uint | Kind::Datetime | Kind::Date => return a.n < b.n,
            Kind::String if a.scale == b.scale => {
                return fundb_collate::compare(a.s, b.s, a.collation()).is_lt();
            }
            Kind::Bytes => return a.s < b.s,
            Kind::Decimal => return fundb_store::decimal::compare(a, b).is_lt(),
            _ => {}
        }
    }
    let (mut x, mut y) = (vec![], vec![]);
    append(&mut x, a);
    append(&mut y, b);
    x < y
}
