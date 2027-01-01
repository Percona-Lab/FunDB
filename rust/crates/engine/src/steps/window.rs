//! Window functions: values that rows get from the rows around them.

use super::ROWS;
use super::group::{Aggregate, Totals, is_before};
use crate::chunk::Chunk;
use crate::error::{Error, Raised, Result};
use crate::key::{Keys, append, append_all};
use crate::memory::Charge;
use crate::pipe::Pipe;
use crate::program::{Operand, Reg};
use crate::run::{Next, Node, Run, Step};
use fundb_store::{Arena, OwnedValue, Value};
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ops::Range;

/// Computes functions of a window. The rows of a partition follow each other, in the order of the
/// window. They stay in their chunks, and a partition is kept until its last row was read.
pub struct Window {
    pub below: Box<dyn Node>,
    /// A row with other values in these begins a partition.
    pub partition: Vec<Operand>,
    /// Rows of a partition with the same values in these are peers.
    pub order: Vec<Operand>,
    /// The functions, and the registers that get their results.
    pub functions: Vec<(Over, Reg)>,
    pub pipe: Pipe,
}

/// A function of a window.
pub enum Over {
    RowNumber,
    Rank,
    DenseRank,
    /// (rank - 1) / (rows - 1)
    PercentRank,
    /// How many rows are peers or come before, as a part of 1.
    CumulativeShare,
    /// The number of the part that a row is in, if the partition has so many of about the same
    /// size. The error is for a number below 1.
    Tile(Operand, Raised),
    /// `of` in the row this many rows before or `after`, or `other` of the present row if there
    /// is none.
    Shifted {
        of: Operand,
        by: Operand,
        after: bool,
        other: Operand,
    },
    First(Operand, Frame),
    Last(Operand, Frame),
    /// `of` in the row of the frame with this number, from 1. The error is for a lower number.
    Nth(Operand, Operand, Raised, Frame),
    Aggregate(Vec<Operand>, Box<dyn Aggregate>, Frame),
}

/// The rows of a partition that count for a row: from the first bound to the last one.
pub struct Frame {
    pub first: Bound,
    pub last: Bound,
}

pub enum Bound {
    /// The first or the last row of the partition.
    Unbounded,
    /// The row this many rows before or `after` the present one.
    Rows { by: Operand, after: bool },
    /// The first or the last peer.
    Peers,
    /// The first or the last row whose `value` is not beyond what `limit` is in the present row.
    /// Both have the same type. NULLs are peers of each other only.
    Value {
        value: Operand,
        limit: Operand,
        descends: bool,
    },
}

impl Node for Window {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            below: Some(self.below.start(run)?),
            chunks: VecDeque::new(),
            ready: 0,
            part: Part::default(),
            last: None,
            charge: Charge::new(&run.account),
        }))
    }

    fn name(&self) -> &'static str {
        "window"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }
}

/// The rows of a partition.
#[derive(Default)]
struct Part {
    /// Their chunks, as positions in the line of chunks, and their places there.
    rows: Vec<(u32, u32)>,
    /// The peers of each row, as a number, and where each group of peers begins.
    group: Vec<u32>,
    begins: Vec<u32>,
}

impl Part {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn peers(&self, k: usize) -> Range<usize> {
        let g = self.group[k] as usize;
        let end = self.begins.get(g + 1).map_or(self.len(), |e| *e as usize);
        self.begins[g] as usize..end
    }

    fn size(&self) -> usize {
        self.rows.capacity() * 8 + (self.group.capacity() + self.begins.capacity()) * 4
    }
}

struct State<'p> {
    node: &'p Window,
    below: Option<Box<dyn Step + 'p>>,
    chunks: VecDeque<Chunk>,
    /// How many of them have all results.
    ready: usize,
    part: Part,
    /// The keys of partition and order of the last row.
    last: Option<(Vec<u8>, Vec<u8>)>,
    charge: Charge,
}

/// The rows of a partition and their values.
struct Rows<'s> {
    chunks: &'s [Chunk],
    part: &'s Part,
    params: &'s [OwnedValue],
}

impl Rows<'_> {
    fn value<'v>(&'v self, k: usize, of: &'v Operand) -> Value<'v> {
        let (chunk, i) = self.part.rows[k];
        of.value(self.params, self.chunks[chunk as usize].row(i))
    }
}

/// What a function found for the rows of a partition.
enum Found {
    /// A number made of the place of the row.
    Place,
    /// The values of other rows, or of none.
    Rows(Vec<u32>),
    /// Values, and which one each row gets.
    Values(Vec<OwnedValue>, Vec<u32>),
}

/// Stands for no row.
const NONE: u32 = u32::MAX;
/// Stands for what `Shifted` gives instead of a row.
const OTHER: u32 = u32::MAX - 1;

impl Found {
    fn size(&self) -> usize {
        match self {
            Found::Place => 0,
            Found::Rows(of) => of.capacity() * 4,
            Found::Values(v, of) => {
                let texts: usize = v.iter().map(|v| v.s.len()).sum();
                v.capacity() * size_of::<OwnedValue>() + texts + of.capacity() * 4
            }
        }
    }
}

/// Finds one end of the frames of the rows, one after the other.
struct Edge<'f> {
    bound: &'f Bound,
    is_last: bool,
    /// The keys of `Bound::Value`.
    keys: Keys,
    /// How many rows are before the first one, or up to the last one.
    at: usize,
}

impl<'f> Edge<'f> {
    fn new(bound: &'f Bound, is_last: bool, rows: &Rows<'_>) -> Edge<'f> {
        let mut keys = Keys::default();
        if let Bound::Value { value, .. } = bound {
            let mut key = vec![];
            for k in 0..rows.part.len() {
                key.clear();
                append(&mut key, &rows.value(k, value));
                keys.push(&key);
            }
        }
        Edge {
            bound,
            is_last,
            keys,
            at: 0,
        }
    }

    /// How many rows are before the frame of row `k`, or how many there are up to its end.
    fn of(&mut self, k: usize, rows: &Rows<'_>) -> usize {
        let n = rows.part.len();
        let peers = |k| {
            let p = rows.part.peers(k);
            if self.is_last { p.end } else { p.start }
        };
        match self.bound {
            Bound::Unbounded => n * self.is_last as usize,
            Bound::Peers => peers(k),
            Bound::Rows { by, after } => {
                let by = usize::try_from(rows.value(k, by).n).unwrap_or(usize::MAX);
                let k = k + self.is_last as usize;
                if *after {
                    k.saturating_add(by).min(n)
                } else {
                    k.saturating_sub(by)
                }
            }
            Bound::Value {
                value,
                limit,
                descends,
            } => {
                let limit = rows.value(k, limit);
                if limit.is_null() || rows.value(k, value).is_null() {
                    return peers(k);
                }
                let mut key = vec![];
                append(&mut key, &limit);
                while self.at < n {
                    let is_null = rows.value(self.at, value).is_null();
                    let mut order = self.keys.get(self.at as u32).cmp(&key[..]);
                    if *descends {
                        order = order.reverse();
                    }
                    if is_null {
                        // They come before all others, or behind them.
                        order = match descends {
                            true => Ordering::Greater,
                            false => Ordering::Less,
                        };
                    }
                    if order.is_gt() || order.is_eq() && !self.is_last {
                        break;
                    }
                    self.at += 1;
                }
                self.at
            }
        }
    }
}

impl Frame {
    /// The frame of each row.
    fn all(&self, rows: &Rows<'_>, charge: &mut Charge, size: usize) -> Result<Vec<Range<u32>>> {
        let n = rows.part.len();
        let mut first = Edge::new(&self.first, false, rows);
        let mut last = Edge::new(&self.last, true, rows);
        charge.set(size + first.keys.size() + last.keys.size() + n * size_of::<Range<u32>>())?;
        let frame = |k| {
            let (from, to) = (first.of(k, rows) as u32, last.of(k, rows) as u32);
            from..to.max(from)
        };
        Ok((0..n).map(frame).collect())
    }
}

/// The numbers of the groups for aggregates, which have one here.
static ZEROS: [u32; ROWS] = [0; ROWS];

/// Adds rows to an aggregate, or takes them out. It returns false if that is not possible.
fn change(
    totals: &mut dyn Totals,
    cx: &mut crate::context::Context<'_>,
    of: &[Operand],
    (chunks, part): (&[Chunk], &Part),
    range: Range<u32>,
    adds: bool,
) -> Result<bool> {
    let mut list = cx.list();
    let mut left = &part.rows[range.start as usize..range.end as usize];
    let mut done = true;
    while let Some(&(chunk, _)) = left.first().filter(|_| done) {
        let same = left.iter().take(ROWS);
        let same = same.take_while(|r| r.0 == chunk).count();
        let of_chunk = &chunks[chunk as usize];
        let there = |i: &u32| match of.first() {
            Some(first) => !first.value(&cx.params, of_chunk.row(*i)).is_null(),
            None => true,
        };
        list.clear();
        list.extend(left[..same].iter().map(|r| r.1).filter(there));
        let zeros = &ZEROS[..list.len()];
        if adds {
            totals.add(cx, of, of_chunk, &list, zeros, 1)?;
        } else {
            done = totals.remove(cx, of, of_chunk, &list, zeros)?;
        }
        left = &left[same..];
    }
    cx.give_list(list);
    Ok(done)
}

impl State<'_> {
    /// Computes the results for a partition that is complete.
    fn close(&mut self, run: &mut Run<'_>) -> Result<()> {
        let n = self.node;
        let (chunks, part) = (&*self.chunks.make_contiguous(), &self.part);
        let (Some(&(from, _)), Some(&(to, _))) = (part.rows.first(), part.rows.last()) else {
            return Ok(());
        };
        let mut found = Vec::with_capacity(n.functions.len());
        let mut size = part.size();
        for (f, _) in &n.functions {
            found.push(f.find(run, (chunks, part), &mut self.charge, size)?);
            size += found.last().map_or(0, Found::size);
            self.charge.set(size)?;
        }
        let mut k = 0;
        for c in from..=to {
            let (before, rest) = self.chunks.make_contiguous().split_at_mut(c as usize);
            let Some((chunk, behind)) = rest.split_first_mut() else {
                break;
            };
            let own = part.rows[k..].iter().take_while(|r| r.0 == c).count();
            chunk.compute(&mut run.cx, |cx, arena, t, _| {
                for k in k..k + own {
                    let i = part.rows[k].1;
                    for ((f, to), found) in n.functions.iter().zip(&found) {
                        let v = match found {
                            Found::Place => f.place(k, part),
                            Found::Values(v, of) => v[of[k] as usize].get().copied_to(arena)?,
                            Found::Rows(of) => match (f, of[k]) {
                                (_, NONE) => Value::NULL,
                                (Over::Shifted { other, .. }, OTHER) => {
                                    other.value(&cx.params, t.row(i)).copied_to(arena)?
                                }
                                (f, k) => {
                                    let (at, i) = part.rows[k as usize];
                                    let Some(of) = f.operand() else { continue };
                                    match at.cmp(&c) {
                                        Ordering::Less => {
                                            let row = before[at as usize].row(i);
                                            of.value(&cx.params, row).copied_to(arena)?
                                        }
                                        Ordering::Equal => match of {
                                            Operand::Reg(r) => t.row(i)[*r as usize],
                                            of => of.value(&cx.params, &[]).copied_to(arena)?,
                                        },
                                        Ordering::Greater => {
                                            let row = behind[(at - c) as usize - 1].row(i);
                                            of.value(&cx.params, row).copied_to(arena)?
                                        }
                                    }
                                }
                            },
                        };
                        t.row(i)[*to as usize] = v;
                    }
                }
                Ok(())
            })?;
            k += own;
        }
        self.part = Part::default();
        self.charge.set(0)
    }

    /// Adds the rows of a chunk to partitions.
    fn add(&mut self, run: &mut Run<'_>, chunk: Chunk) -> Result<()> {
        let n = self.node;
        let (mut own, mut order) = (vec![], vec![]);
        let at = self.chunks.len() as u32;
        self.chunks.push_back(chunk);
        for j in 0..self.chunks[at as usize].selection.len() {
            let chunk = &self.chunks[at as usize];
            let i = chunk.selection[j];
            own.clear();
            order.clear();
            append_all(&mut own, &n.partition, &run.cx.params, chunk.row(i));
            append_all(&mut order, &n.order, &run.cx.params, chunk.row(i));
            let same = self.last.as_ref().is_some_and(|l| l.0 == own);
            if !same {
                self.close(run)?;
                self.ready = at as usize;
            }
            let part = &mut self.part;
            if !same || self.last.as_ref().is_none_or(|l| l.1 != order) {
                part.begins.push(part.rows.len() as u32);
                let last = self.last.get_or_insert_default();
                last.0.clone_from(&own);
                last.1.clone_from(&order);
            }
            part.group.push(part.begins.len() as u32 - 1);
            if part.rows.len() == OTHER as usize {
                return Err(Error::Memory("statement"));
            }
            part.rows.push((at, i));
        }
        self.charge.set(self.part.size())
    }

    async fn rows(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        while self.ready == 0
            && let Some(below) = &mut self.below
        {
            match below.next(run).await? {
                Some(mut c) => {
                    c.check()?;
                    self.add(run, c)?;
                    run.turn().await?;
                }
                None => {
                    self.close(run)?;
                    self.ready = self.chunks.len();
                    self.below = None;
                }
            }
        }
        let Some(mut c) = self.chunks.pop_front() else {
            return Ok(None);
        };
        self.ready -= 1;
        for r in &mut self.part.rows {
            r.0 -= 1;
        }
        self.node.pipe.run(&mut run.cx, &mut c)?;
        Ok(Some(c))
    }
}

impl Over {
    /// What `Found::Rows` takes from the other row.
    fn operand(&self) -> Option<&Operand> {
        match self {
            Over::Aggregate(of, ..) => of.first(),
            Over::Shifted { of, .. } | Over::First(of, _) => Some(of),
            Over::Last(of, _) | Over::Nth(of, ..) => Some(of),
            _ => None,
        }
    }

    /// The result of a function that only looks at the place of a row.
    fn place(&self, k: usize, part: &Part) -> Value<'static> {
        let n = part.len();
        match self {
            Over::RowNumber => Value::uint(k as u64 + 1),
            Over::Rank => Value::uint(part.peers(k).start as u64 + 1),
            Over::DenseRank => Value::uint(part.group[k] as u64 + 1),
            Over::PercentRank if n < 2 => Value::float(0.0),
            Over::PercentRank => Value::float(part.peers(k).start as f64 / (n - 1) as f64),
            Over::CumulativeShare => Value::float(part.peers(k).end as f64 / n as f64),
            _ => Value::NULL,
        }
    }

    /// `size` is what others take whom `charge` counts.
    fn find(
        &self,
        run: &mut Run<'_>,
        (chunks, part): (&[Chunk], &Part),
        charge: &mut Charge,
        size: usize,
    ) -> Result<Found> {
        let n = part.len();
        let rows = Rows {
            chunks,
            part,
            params: &run.cx.params,
        };
        let number = |o: &Operand| o.value(rows.params, &[]).as_int();
        let pick = |frame: &Frame, charge: &mut Charge, f: &dyn Fn(Range<u32>) -> u32| {
            let frames = frame.all(&rows, charge, size)?;
            Ok(Found::Rows(frames.into_iter().map(f).collect()))
        };
        match self {
            Over::Tile(parts, e) => {
                let parts = usize::try_from(number(parts)).unwrap_or(0);
                if parts == 0 {
                    return Err(Error::Raised(Box::new(e.clone())));
                }
                let (each, more) = (n / parts, n % parts);
                let large = more * (each + 1);
                let tile = |k: usize| match k < large {
                    true => k / (each + 1),
                    false => more + (k - large) / each,
                };
                let values = (0..parts.min(n)).map(|t| Value::uint(t as u64 + 1).to_owned());
                let of = (0..n).map(|k| tile(k) as u32);
                Ok(Found::Values(values.collect(), of.collect()))
            }
            Over::Shifted { by, after, .. } => {
                let by = usize::try_from(number(by)).unwrap_or(usize::MAX);
                let at = |k: usize| match after {
                    true => k.checked_add(by).filter(|k| *k < n),
                    false => k.checked_sub(by),
                };
                let of = (0..n).map(|k| at(k).map_or(OTHER, |k| k as u32));
                Ok(Found::Rows(of.collect()))
            }
            Over::First(_, frame) => pick(frame, charge, &|r| {
                if r.is_empty() { NONE } else { r.start }
            }),
            Over::Last(_, frame) => pick(frame, charge, &|r| {
                if r.is_empty() { NONE } else { r.end - 1 }
            }),
            Over::Nth(_, of, e, frame) => {
                let of = number(of);
                if of < 1 {
                    return Err(Error::Raised(Box::new(e.clone())));
                }
                let of = u32::try_from(of).unwrap_or(NONE);
                pick(frame, charge, &|r| {
                    if r.len() < of as usize {
                        NONE
                    } else {
                        r.start + of - 1
                    }
                })
            }
            Over::Aggregate(of, a, frame) => {
                let frames = frame.all(&rows, charge, size)?;
                if let (Some(largest), [of]) = (a.extreme(), &of[..]) {
                    return Ok(extremes(&rows, of, largest, frames));
                }
                let size = size + frames.capacity() * size_of::<Range<u32>>();
                totals(run, (chunks, part), (of, &**a), frames, charge, size)
            }
            _ => Ok(Found::Place),
        }
    }
}

/// The row with the smallest or the largest value of each frame.
fn extremes(rows: &Rows<'_>, of: &Operand, largest: bool, frames: Vec<Range<u32>>) -> Found {
    // Rows of the frame that are better than all behind them.
    let mut best: VecDeque<u32> = VecDeque::new();
    let mut end = 0;
    let found = frames.into_iter().map(|r| {
        while end < r.end {
            let v = rows.value(end as usize, of);
            while let Some(&b) = best.back() {
                let old = rows.value(b as usize, of);
                let better = match largest {
                    true => is_before(&old, &v),
                    false => is_before(&v, &old),
                };
                if v.is_null() || !better {
                    break;
                }
                best.pop_back();
            }
            if !v.is_null() {
                best.push_back(end);
            }
            end += 1;
        }
        while best.front().is_some_and(|&b| b < r.start) {
            best.pop_front();
        }
        match best.front() {
            Some(&b) if b < r.end => b,
            _ => NONE,
        }
    });
    Found::Rows(found.collect())
}

fn totals(
    run: &mut Run<'_>,
    (chunks, part): (&[Chunk], &Part),
    (of, aggregate): (&[Operand], &dyn Aggregate),
    frames: Vec<Range<u32>>,
    charge: &mut Charge,
    size: usize,
) -> Result<Found> {
    let at = (chunks, part);
    let (mut values, mut list) = (vec![], Vec::with_capacity(part.len()));
    let mut texts = 0;
    let mut now: Option<(Range<u32>, Box<dyn Totals>)> = None;
    let cx = &mut run.cx;
    let mut arena = Arena::new(usize::MAX);
    for r in frames {
        let same = |have: &Range<u32>| *have == r || have.is_empty() && r.is_empty();
        if now.as_ref().is_some_and(|n| same(&n.0)) {
            list.push(values.len() as u32 - 1);
            continue;
        }
        let mut next = None;
        // With more rows to take out than stay, it is better to begin again.
        if let Some((have, mut t)) = now.take()
            && have.start <= r.start
            && have.end <= r.end
            && r.start - have.start <= have.end.saturating_sub(r.start)
            && change(&mut *t, cx, of, at, have.start..r.start, false)?
        {
            change(&mut *t, cx, of, at, have.end..r.end, true)?;
            next = Some(t);
        }
        let t = match next {
            Some(t) => t,
            None => {
                let mut t = aggregate.start();
                t.add(cx, of, &chunks[0], &[], &[], 1)?;
                change(&mut *t, cx, of, at, r.clone(), true)?;
                t
            }
        };
        let v = t.value(cx, 0, &arena)?.to_owned();
        arena.reset();
        texts += v.s.len();
        values.push(v);
        list.push(values.len() as u32 - 1);
        if values.len() % ROWS == 0 {
            if run.stop.is_stopped() {
                return Err(Error::Stopped);
            }
            let own = values.capacity() * size_of::<OwnedValue>() + texts + t.size();
            charge.set(size + own + list.capacity() * 4)?;
        }
        now = Some((r, t));
    }
    Ok(Found::Values(values, list))
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.rows(run))
    }
}
