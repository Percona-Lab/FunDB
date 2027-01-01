//! Aggregates that are not sums, counts or extremes: bits, variances and GROUP_CONCAT.

use crate::error::error;
use crate::front::{Cx, Front};
use fundb_collate::Collation;
use fundb_engine::key::{Index, append_all, append_ordered};
use fundb_engine::steps::{Aggregate, Totals};
use fundb_engine::{Chunk, Operand, Result};
use fundb_store::json::Doc;
use fundb_store::{Arena, Value};
use std::cell::Cell;

/// BIT_AND, BIT_OR and BIT_XOR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitOp {
    And,
    Or,
    Xor,
}

impl BitOp {
    fn of<T>(self, a: T, b: T) -> T
    where
        T: std::ops::BitAnd<Output = T>
            + std::ops::BitOr<Output = T>
            + std::ops::BitXor<Output = T>,
    {
        match self {
            BitOp::And => a & b,
            BitOp::Or => a | b,
            BitOp::Xor => a ^ b,
        }
    }

    /// Eight bits of what there is without values.
    fn none(self) -> u8 {
        if self == BitOp::And { 0xff } else { 0 }
    }
}

/// Of numbers, which are integers without a sign.
#[derive(Debug)]
pub struct Bits(pub BitOp);

impl Aggregate for Bits {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(BitTotals(self.0, vec![]))
    }
}

struct BitTotals(BitOp, Vec<u64>);

impl Totals for BitTotals {
    fn add(
        &mut self,
        cx: &mut Cx<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.1.resize(count, u64::from_ne_bytes([self.0.none(); 8]));
        for (&i, &g) in rows.iter().zip(groups) {
            let total = &mut self.1[g as usize];
            *total = self.0.of(*total, of[0].value(&cx.params, chunk.row(i)).n);
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Cx<'_>, group: u32, _: &'a Arena) -> Result<Value<'a>> {
        Ok(Value::uint(self.1[group as usize]))
    }

    fn keep(&mut self, group: u32) {
        self.1.swap(0, group as usize);
        self.1.truncate(1);
    }

    fn size(&self) -> usize {
        self.1.capacity() * 8
    }
}

/// Of binary strings, which all have the same length. Without any the result has the length of
/// the type.
#[derive(Debug)]
pub struct Masks {
    pub op: BitOp,
    pub length: usize,
}

impl Aggregate for Masks {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(MaskTotals {
            op: self.op,
            length: self.length,
            masks: vec![],
        })
    }
}

struct MaskTotals {
    op: BitOp,
    length: usize,
    masks: Vec<Option<Box<[u8]>>>,
}

impl Totals for MaskTotals {
    fn add(
        &mut self,
        cx: &mut Cx<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.masks.resize(count, None);
        for (&i, &g) in rows.iter().zip(groups) {
            let s = of[0].value(&cx.params, chunk.row(i)).s;
            match &mut self.masks[g as usize] {
                Some(mask) if mask.len() != s.len() => {
                    return Err(error(
                        3513,
                        "Binary operands of bitwise operators must be of equal length",
                    ));
                }
                Some(mask) => {
                    let op = self.op;
                    mask.iter_mut().zip(s).for_each(|(m, b)| *m = op.of(*m, *b));
                }
                none => *none = Some(s.into()),
            }
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Cx<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>> {
        if let Some(mask) = &self.masks[group as usize] {
            return Ok(Value::bytes(arena.copy(mask)?));
        }
        let out = arena.zeroed(self.length)?;
        out.fill(self.op.none());
        Ok(Value::bytes(out))
    }

    fn keep(&mut self, group: u32) {
        self.masks.swap(0, group as usize);
        self.masks.truncate(1);
    }

    fn size(&self) -> usize {
        self.masks.capacity() * 16 + self.masks.iter().flatten().map(|m| m.len()).sum::<usize>()
    }
}

/// VARIANCE and STDDEV: of all values, or of a sample, for which one value is not enough.
#[derive(Clone, Copy, Debug)]
pub struct Spread {
    pub sample: bool,
    pub root: bool,
}

impl Aggregate for Spread {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(Spreads(*self, vec![]))
    }
}

/// For each group the number of values, their mean, and the sum of the squares of the distances
/// from it, which are corrected with each value, as that loses the fewest digits.
struct Spreads(Spread, Vec<(f64, f64, f64)>);

impl Totals for Spreads {
    fn add(
        &mut self,
        cx: &mut Cx<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.1.resize(count, (0.0, 0.0, 0.0));
        for (&i, &g) in rows.iter().zip(groups) {
            let v = of[0].value(&cx.params, chunk.row(i)).as_float();
            let (n, mean, squares) = &mut self.1[g as usize];
            *n += 1.0;
            let before = v - *mean;
            *mean += before / *n;
            *squares += before * (v - *mean);
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Cx<'_>, group: u32, _: &'a Arena) -> Result<Value<'a>> {
        let (n, _, squares) = self.1[group as usize];
        let n = n - self.0.sample as u8 as f64;
        if n <= 0.0 {
            return Ok(Value::NULL);
        }
        let v = squares / n;
        Ok(Value::float(if self.0.root { v.sqrt() } else { v }))
    }

    fn keep(&mut self, group: u32) {
        self.1.swap(0, group as usize);
        self.1.truncate(1);
    }

    fn size(&self) -> usize {
        self.1.capacity() * 24
    }
}

/// GROUP_CONCAT, and the aggregates that make a JSON text in MariaDB. Its operands are the values
/// that make up the text of a row, and then those that the rows are sorted by.
#[derive(Clone, Debug)]
pub struct Joined {
    /// As errors call it.
    pub name: &'static str,
    /// How many of the operands are in the text.
    pub parts: usize,
    /// Operands behind them that tell rows apart instead of them, for DISTINCT.
    pub values: usize,
    /// For each of the others whether its order descends.
    pub descends: Box<[bool]>,
    pub distinct: bool,
    /// How many rows are left out first, and how many are taken then.
    pub limit: Option<(u64, u64)>,
    pub separator: Box<[u8]>,
    /// The text can be longer than group_concat_max_len.
    pub long: bool,
    pub collation: Collation,
    pub binary: bool,
}

impl Aggregate for Joined {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(JoinedTotals {
            how: self.clone(),
            lists: vec![],
            seen: Index::default(),
            bytes: 0,
            returned: Cell::new(0),
            buffer: vec![],
        })
    }
}

/// The rows of a group.
#[derive(Default)]
struct List {
    /// The result so far, or the keys and texts of the rows if they have to be sorted.
    bytes: Vec<u8>,
    /// Where the key of each row begins, and where it and the text end.
    rows: Vec<(u32, u32, u32)>,
    count: u32,
    /// The first row that was cut as the result is too long.
    cut: Option<u32>,
}

struct JoinedTotals {
    how: Joined,
    lists: Vec<List>,
    /// The values of all groups, each behind the number of its group.
    seen: Index,
    /// What the lists take.
    bytes: usize,
    /// The rows of the groups that were returned.
    returned: Cell<u32>,
    buffer: Vec<u8>,
}

/// Appends a text to a list, which can have `most` bytes. Returns false if it was cut, which is
/// not done within a character.
fn push(
    out: &mut Vec<u8>,
    separator: &[u8],
    text: &[u8],
    first: bool,
    most: usize,
    binary: bool,
) -> bool {
    let before = if first { &b""[..] } else { separator };
    for s in [before, text] {
        let left = most.saturating_sub(out.len());
        if s.len() <= left {
            out.extend_from_slice(s);
            continue;
        }
        let mut end = left;
        while !binary && end > 0 && s[end] & 0xc0 == 0x80 {
            end -= 1;
        }
        out.extend_from_slice(&s[..end]);
        return false;
    }
    true
}

impl JoinedTotals {
    fn most(&self, cx: &Cx<'_>) -> Result<usize> {
        if self.how.long {
            return Ok(crate::types::MAX_PACKET);
        }
        let n = cx.front::<Front>()?.settings.group_concat_max_len;
        Ok(n.min(crate::types::MAX_PACKET))
    }
}

impl Totals for JoinedTotals {
    fn add(
        &mut self,
        cx: &mut Cx<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        let most = self.most(cx)?;
        self.lists.resize_with(count, List::default);
        let how = &self.how;
        let (parts, others) = of.split_at(how.parts);
        let (values, keys) = others.split_at(how.values);
        let values = if values.is_empty() { parts } else { values };
        let (skipped, last) = match how.limit {
            Some((from, n)) => (from, from.saturating_add(n)),
            None => (0, u64::MAX),
        };
        let params = &cx.params;
        for (&i, &g) in rows.iter().zip(groups) {
            let row = chunk.row(i);
            if parts.iter().any(|p| p.value(params, row).is_null()) {
                continue;
            }
            if how.distinct {
                self.buffer.clear();
                self.buffer.extend_from_slice(&g.to_ne_bytes());
                append_all(&mut self.buffer, values, params, row);
                if !self.seen.number(&self.buffer).1 {
                    continue;
                }
            }
            let list = &mut self.lists[g as usize];
            list.count += 1;
            if list.cut.is_some() {
                continue;
            }
            let before = list.bytes.capacity() + list.rows.capacity() * 12;
            if keys.is_empty() {
                let n = u64::from(list.count);
                if n <= skipped || n > last {
                    continue;
                }
                self.buffer.clear();
                for p in parts {
                    p.value(params, row).write_text(&mut self.buffer);
                }
                let first = n == skipped + 1;
                if !push(
                    &mut list.bytes,
                    &how.separator,
                    &self.buffer,
                    first,
                    most,
                    how.binary,
                ) {
                    list.cut = Some(list.count);
                }
            } else {
                let start = list.bytes.len() as u32;
                for (k, &descends) in keys.iter().zip(&how.descends) {
                    append_ordered(&mut list.bytes, &k.value(params, row), descends);
                }
                let middle = list.bytes.len() as u32;
                for p in parts {
                    p.value(params, row).write_text(&mut list.bytes);
                }
                if list.bytes.len() > u32::MAX as usize {
                    return Err(error(
                        1041,
                        "Out of memory; a group of GROUP_CONCAT is too large",
                    ));
                }
                list.rows.push((start, middle, list.bytes.len() as u32));
            }
            self.bytes += list.bytes.capacity() + list.rows.capacity() * 12 - before;
        }
        Ok(())
    }

    fn value<'a>(&self, cx: &mut Cx<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>> {
        let list = &self.lists[group as usize];
        let before = self.returned.replace(self.returned.get() + list.count);
        if list.count == 0 {
            return Ok(Value::NULL);
        }
        let (mut sorted, mut cut) = (vec![], list.cut);
        let text = if self.how.descends.is_empty() {
            &list.bytes
        } else {
            let most = self.most(cx)?;
            let of = |from: u32, to: u32| &list.bytes[from as usize..to as usize];
            // Of rows with the same keys the last one comes first, as in MySQL.
            let mut rows: Vec<_> = list.rows.iter().rev().copied().collect();
            rows.sort_by(|a, b| of(a.0, a.1).cmp(of(b.0, b.1)));
            let (from, n) = self.how.limit.unwrap_or((0, u64::MAX));
            let rows = rows.iter().skip(from as usize).take(n as usize);
            for (i, r) in rows.enumerate() {
                let how = &self.how;
                if !push(
                    &mut sorted,
                    &how.separator,
                    of(r.1, r.2),
                    i == 0,
                    most,
                    how.binary,
                ) {
                    cut = Some(i as u32 + 1);
                    break;
                }
            }
            &sorted
        };
        if let Some(row) = cut {
            let text = format!("Row {} was cut by {}()", before + row, self.how.name);
            crate::front::doubtful(cx, 1260, text)?;
        }
        let text = arena.copy(text)?;
        Ok(match self.how.binary {
            true => Value::bytes(text),
            false => Value::string(text).collated(self.how.collation),
        })
    }

    fn keep(&mut self, group: u32) {
        self.lists.swap(0, group as usize);
        self.lists.truncate(1);
        let size = |l: &List| l.bytes.capacity() + l.rows.capacity() * 12;
        self.bytes = self.lists.iter().map(size).sum();
        if self.how.distinct {
            let mut kept = Index::default();
            for i in 0..self.seen.keys.len() as u32 {
                if let Some(key) = self.seen.keys.get(i).strip_prefix(&group.to_ne_bytes()) {
                    kept.number(&[&0u32.to_ne_bytes()[..], key].concat());
                }
            }
            self.seen = kept;
        }
    }

    fn size(&self) -> usize {
        self.bytes + self.lists.capacity() * size_of::<List>() + self.seen.size()
    }
}

/// JSON_ARRAYAGG and JSON_OBJECTAGG. The first operand is a constant, as they count NULL too. Then
/// come the name of a member, if it is an object, and the value as a document.
#[derive(Clone, Copy, Debug)]
pub struct Gathered {
    pub object: bool,
}

impl Aggregate for Gathered {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(Gathering {
            object: self.object,
            groups: vec![],
            bytes: 0,
        })
    }
}

/// For each group the names and values, each behind its length. A group has none before its first
/// row.
struct Gathering {
    object: bool,
    groups: Vec<Option<Vec<u8>>>,
    bytes: usize,
}

const NULL_DOCUMENT: &[u8] = &[0];

impl Totals for Gathering {
    fn add(
        &mut self,
        cx: &mut Cx<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.groups.resize(count, None);
        for (&i, &g) in rows.iter().zip(groups) {
            let row = chunk.row(i);
            let out = self.groups[g as usize].get_or_insert_default();
            let before = out.capacity();
            for (i, o) in of[1..].iter().enumerate() {
                let v = o.value(&cx.params, row);
                let s = match v.is_null() {
                    true if self.object && i == 0 => {
                        let text = "JSON documents may not contain NULL member names.";
                        return Err(error(3158, text));
                    }
                    true => NULL_DOCUMENT,
                    false => v.s,
                };
                out.extend_from_slice(&(s.len() as u32).to_ne_bytes());
                out.extend_from_slice(s);
            }
            self.bytes += out.capacity() - before;
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Cx<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>> {
        let Some(Some(all)) = self.groups.get(group as usize) else {
            return Ok(Value::NULL);
        };
        crate::functions::made_json(arena, |b| {
            let m = b.open();
            let mut rest = &all[..];
            let mut key = self.object;
            while let Some((n, after)) = rest.split_first_chunk() {
                let (s, after) = after.split_at(u32::from_ne_bytes(*n) as usize);
                rest = after;
                match key {
                    true => b.key(s),
                    false => b.add(Doc(s)),
                }
                key = self.object && !key;
            }
            crate::functions::closed(b.close(m, self.object))
        })
    }

    fn keep(&mut self, group: u32) {
        self.groups.swap(0, group as usize);
        self.groups.truncate(1);
        self.bytes = self.groups.iter().flatten().map(Vec::capacity).sum();
    }

    fn size(&self) -> usize {
        self.bytes + self.groups.capacity() * size_of::<Option<Vec<u8>>>()
    }
}
