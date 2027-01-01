//! Subqueries whose result an expression needs.

use super::group::append_exact;
use crate::chunk::Chunk;
use crate::error::{Error, Raised, Result};
use crate::key::{Index, append_all};
use crate::memory::Charge;
use crate::pipe::Pipe;
use crate::program::{Operand, Reg, holds};
use crate::run::{Next, Node, Run, Step};
use fundb_store::{OwnedValue, Value};

/// What a subquery stands for.
#[derive(Clone, Debug)]
pub enum Reduce {
    /// A value of its only row, NULL without one. More rows are this error.
    Value(Operand, Raised),
    /// 1 if it has a row, otherwise 0.
    Exists,
    /// A condition that is computed for its rows: 1 if it holds for one of them, otherwise NULL
    /// if it is NULL for one, otherwise 0.
    Any(Operand),
}

/// Runs a subquery for the rows of a chunk and puts what it stands for into a register. It runs
/// once for equal outer values.
pub struct Apply {
    pub below: Box<dyn Node>,
    /// Only rows for which this holds need the value. The others get NULL.
    pub when: Option<Operand>,
    /// Outer values, and the parameters through which the subquery reads them.
    pub outer: Vec<(Operand, u32)>,
    pub inner: Box<dyn Node>,
    pub reduce: Reduce,
    pub to: Reg,
    pub pipe: Pipe,
}

impl Apply {
    fn with<'p>(
        &'p self,
        run: &mut Run<'_>,
        below: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            below,
            known: Index::default(),
            results: vec![],
            texts: 0,
            charge: Charge::new(&run.account),
        }))
    }
}

impl Node for Apply {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start(run)?;
        self.with(run, below)
    }

    fn start_on<'p>(
        &'p self,
        run: &mut Run<'_>,
        rows: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start_on(run, rows)?;
        self.with(run, below)
    }

    fn name(&self) -> &'static str {
        "apply"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below, &*self.inner]
    }
}

struct State<'p> {
    node: &'p Apply,
    below: Box<dyn Step + 'p>,
    /// The outer values for which the subquery has run, and its results.
    known: Index,
    results: Vec<OwnedValue>,
    texts: usize,
    charge: Charge,
}

/// Runs a subquery.
async fn reduced(run: &mut Run<'_>, inner: &dyn Node, how: &Reduce) -> Result<OwnedValue> {
    let mut step = inner.start(run)?;
    let mut value: Option<OwnedValue> = None;
    let mut is_null = false;
    while let Some(mut c) = step.next(run).await? {
        for (n, &i) in c.selection.iter().enumerate() {
            match how {
                Reduce::Value(of, many) => {
                    if value.is_some() {
                        return Err(Error::Raised(Box::new(many.clone())));
                    }
                    value = Some(of.value(&run.cx.params, c.row(i)).to_owned());
                }
                Reduce::Exists => {
                    step.stop(run, c.selection[n] + 1);
                    return Ok(Value::int(1).to_owned());
                }
                Reduce::Any(of) => {
                    let v = of.value(&run.cx.params, c.row(i));
                    if holds(&v) {
                        step.stop(run, i + 1);
                        return Ok(Value::int(1).to_owned());
                    }
                    is_null |= v.is_null();
                }
            }
        }
        c.check()?;
        c.recycle(run.pool);
    }
    Ok(match how {
        Reduce::Value(..) => value.unwrap_or_default(),
        _ if is_null => OwnedValue::default(),
        _ => Value::int(0).to_owned(),
    })
}

/// Selects the rows that need a value.
fn needy(run: &Run<'_>, when: &Option<Operand>, chunk: &Chunk) -> Vec<u32> {
    let needs = |i: &&u32| match when {
        Some(test) => holds(&test.value(&run.cx.params, chunk.row(**i))),
        None => true,
    };
    chunk.selection.iter().filter(needs).copied().collect()
}

/// Has the chunk end before a row because of an error, if it is one of a row.
fn end_at(chunk: &mut Chunk, row: u32, e: Error) -> Result<()> {
    if !matches!(e, Error::Raised(_)) {
        return Err(e);
    }
    chunk.selection.retain(|&i| i < row);
    chunk.failed = Some(e);
    Ok(())
}

impl State<'_> {
    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        let Some(mut chunk) = self.below.next(run).await? else {
            return Ok(None);
        };
        let rows = needy(run, &n.when, &chunk);
        let mut found: Vec<(u32, u32)> = Vec::with_capacity(rows.len());
        let mut key = vec![];
        for i in rows {
            key.clear();
            for (of, _) in &n.outer {
                append_exact(&mut key, &of.value(&run.cx.params, chunk.row(i)));
            }
            let (number, new) = self.known.number(&key);
            if new {
                for (of, slot) in &n.outer {
                    let v = of.value(&run.cx.params, chunk.row(i)).to_owned();
                    let slot = *slot as usize;
                    if run.cx.params.len() <= slot {
                        run.cx.params.resize(slot + 1, OwnedValue::default());
                    }
                    run.cx.params[slot] = v;
                }
                match reduced(run, &*n.inner, &n.reduce).await {
                    Ok(v) => {
                        self.texts += v.s.len();
                        self.results.push(v);
                    }
                    Err(e) => {
                        end_at(&mut chunk, i, e)?;
                        self.known.clear();
                        self.results.clear();
                        break;
                    }
                }
            }
            found.push((i, number));
        }
        if !self.results.is_empty() {
            let results = &self.results;
            chunk.compute(&mut run.cx, |_, arena, t, _| {
                for &(i, number) in &found {
                    t.row(i)[n.to as usize] = results[number as usize].get().copied_to(arena)?;
                }
                Ok(())
            })?;
        }
        let size =
            self.known.size() + self.results.capacity() * size_of::<OwnedValue>() + self.texts;
        if self.charge.set(size).is_err() {
            // It does without what it knows.
            (self.known, self.results, self.texts) = (Index::default(), vec![], 0);
            self.charge.set(0)?;
        }
        n.pipe.run(&mut run.cx, &mut chunk)?;
        Ok(Some(chunk))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        self.below.stop(run, used);
    }
}

/// `of IN (subquery)` for a subquery that does not depend on the outer row. It runs once, when
/// the first row needs it.
pub struct Member {
    pub below: Box<dyn Node>,
    /// As in `Apply`.
    pub when: Option<Operand>,
    /// The values on both sides have the same types.
    pub of: Vec<Operand>,
    pub inner: Box<dyn Node>,
    pub values: Vec<Operand>,
    pub to: Reg,
    pub pipe: Pipe,
}

impl Member {
    fn with<'p>(
        &'p self,
        run: &mut Run<'_>,
        below: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(Members {
            node: self,
            below,
            set: None,
            charge: Charge::new(&run.account),
        }))
    }
}

impl Node for Member {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start(run)?;
        self.with(run, below)
    }

    fn start_on<'p>(
        &'p self,
        run: &mut Run<'_>,
        rows: Box<dyn Step + 'p>,
    ) -> Result<Box<dyn Step + 'p>> {
        let below = self.below.start_on(run, rows)?;
        self.with(run, below)
    }

    fn name(&self) -> &'static str {
        "member"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below, &*self.inner]
    }
}

struct Members<'p> {
    node: &'p Member,
    below: Box<dyn Step + 'p>,
    /// The keys of the subquery, and whether there is a NULL among them.
    set: Option<(Index, bool)>,
    charge: Charge,
}

impl Members<'_> {
    async fn collect(&mut self, run: &mut Run<'_>) -> Result<(Index, bool)> {
        let n = self.node;
        let (mut set, mut has_null, mut key) = (Index::default(), false, vec![]);
        let mut step = n.inner.start(run)?;
        while let Some(mut c) = step.next(run).await? {
            for &i in &c.selection {
                key.clear();
                if append_all(&mut key, &n.values, &run.cx.params, c.row(i)) {
                    set.number(&key);
                } else {
                    has_null = true;
                }
            }
            self.charge.set(set.size())?;
            c.check()?;
            c.recycle(run.pool);
        }
        Ok((set, has_null))
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        let Some(mut chunk) = self.below.next(run).await? else {
            return Ok(None);
        };
        let rows = needy(run, &n.when, &chunk);
        if let Some(&first) = rows.first() {
            if self.set.is_none() {
                match self.collect(run).await {
                    Ok(s) => self.set = Some(s),
                    Err(e) => {
                        end_at(&mut chunk, first, e)?;
                        return Ok(Some(chunk));
                    }
                }
            }
            let Some((set, has_null)) = &self.set else {
                return Ok(None);
            };
            let mut key = vec![];
            chunk.compute(&mut run.cx, |cx, _, t, _| {
                for &i in &rows {
                    key.clear();
                    let row = t.row(i);
                    let complete = append_all(&mut key, &n.of, &cx.params, row);
                    row[n.to as usize] = if set.keys.is_empty() && !has_null {
                        Value::int(0)
                    } else if !complete {
                        Value::NULL
                    } else if set.find(&key).is_some() {
                        Value::int(1)
                    } else if *has_null {
                        Value::NULL
                    } else {
                        Value::int(0)
                    };
                }
                Ok(())
            })?;
        }
        n.pipe.run(&mut run.cx, &mut chunk)?;
        Ok(Some(chunk))
    }
}

impl Step for Members<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        self.below.stop(run, used);
    }
}
