//! The encoding of rows.
//!
//! ```text
//! flags, number of the layout
//! number of parts                      if some values are apart
//! a bit for each NULL                  if there are any
//! values of a fixed size
//! where the others end, 1, 2 or 4 bytes each
//! the others
//! ```
//!
//! NULLs of a fixed size take no space. So the place of each value is known when a row without
//! NULL is read. Numbers have their lowest byte first. The key of a row has columns too: those
//! that it gives back are not in the value.
//!
//! With the flag `MARKED` each value of varying size begins with a byte that tells whether it is
//! there as it is (`PLAIN`), compressed, apart, or is a text of the key, of which only the
//! capital letters are marked.
//!
//! A long row keeps its large values apart, under keys of their own, as InnoDB keeps them on
//! pages of their own: statements that do not use them do not read them. They lie in the row's
//! parts in the order of the columns. One that does not fit into the rest of a part begins with
//! the next, so that it can be read without its neighbours. A row that is too large even so has
//! only the flag `WHOLE` and its length, and its encoding is cut into parts.

use crate::catalog::{ColumnType, Compression, Storage};
use crate::compress::{Dictionaries, Packing, unpack};
use crate::decimal::Num;
use crate::keys::{KeyStep, text_of_key};
use crate::shape::{Class, Layout, Shape};
use crate::value::{Kind, OwnedValue, Value};
use crate::{Arena, Error, decimal};
use std::sync::Arc;

/// FoundationDB limits a value to 100,000 bytes.
pub const PART_SIZE: usize = 90000;
/// Rows up to this size are stored as a whole.
pub const LONG_ROW: usize = 8000;
const LARGE_VALUE: usize = 1000;
/// What an external column does not keep apart: it is hardly longer than what is there instead.
const SHORT_VALUE: usize = 100;
/// About how many bytes of values that are apart should be requested at once.
pub const READ_APART: usize = 1 << 20;

// Flags of a row. The lowest two bits are the version of the format.
const VERSION_BITS: u8 = 3;
const WHOLE: u8 = 0;
const VERSION: u8 = 1;
/// The size of the places where values end: 1, 2 or 4 bytes as a power of two.
const WIDTH_SHIFT: u8 = 2;
/// Numbers of 8 bytes take 4.
const NARROW: u8 = 1 << 4;
const NULLS: u8 = 1 << 5;
const MARKED: u8 = 1 << 6;
const APART: u8 = 1 << 7;

// What a value begins with in a row with the flag MARKED.
const PLAIN: u8 = 0;
const PACKED: u8 = 1;
const PLAIN_APART: u8 = 2;
const PACKED_APART: u8 = 3;
const OF_KEY: u8 = 4;

const CORRUPT: Error = Error::Corrupt("row");

pub(crate) fn put_number(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Reads what `put_number` has written.
pub(crate) fn take_number(b: &mut &[u8]) -> Result<u64, Error> {
    let mut n = 0;
    for (i, &x) in b.iter().enumerate().take(10) {
        n |= ((x & 0x7f) as u64) << (7 * i);
        if x < 0x80 {
            *b = &b[i + 1..];
            return Ok(n);
        }
    }
    Err(CORRUPT)
}

/// Finds the place of values in the parts, one after the other.
#[derive(Default)]
struct Shelf {
    part: usize,
    at: usize,
}

impl Shelf {
    fn place(&mut self, size: usize) -> (usize, usize) {
        if self.at > 0 && self.at + size > PART_SIZE {
            (self.part, self.at) = (self.part + 1, 0);
        }
        let place = (self.part, self.at);
        let end = self.at + size;
        (self.part, self.at) = (self.part + end / PART_SIZE, end % PART_SIZE);
        place
    }
}

/// A value of varying size that is about to be stored.
#[derive(Clone, Copy)]
enum Cell {
    Null,
    /// As it is in the row.
    Plain(usize),
    /// Bytes of `Encoder::made` with a marker.
    Made {
        mark: u8,
        from: usize,
        to: usize,
    },
}

/// Encodes rows. It keeps its memory for the next ones, but not that of very long ones.
#[derive(Default)]
pub struct Encoder {
    cells: Vec<Cell>,
    made: Vec<u8>,
    /// What is stored at the key of the row.
    pub value: Vec<u8>,
    /// The further parts of a long row.
    pub parts: Vec<Vec<u8>>,
}

/// Memory above this is given back after a row.
const KEPT: usize = 1 << 20;

/// The unscaled bytes of a Decimal that has no fixed size.
fn decimal_bytes(v: &Value, buf: &mut [u8; 8]) -> usize {
    *buf = v.n.to_be_bytes();
    let n = v.as_int();
    (if n < 0 {
        n.leading_ones()
    } else {
        n.leading_zeros()
    }
    .saturating_sub(1)
        / 8) as usize
}

/// The number that is stored for a value.
#[inline]
fn number_for(v: &Value, class: Class) -> Result<u64, Error> {
    let (signed, unit) = class.number();
    let n = match (class, v.kind) {
        (Class::Float, _) => {
            let (f, single) = (f64::from_bits(v.n), f64::from_bits(v.n) as f32);
            if v.kind != Kind::Float || (single as f64).to_bits() != f.to_bits() {
                return Err(Error::Domain);
            }
            return Ok(single.to_bits() as u64);
        }
        (_, Kind::Enum | Kind::Set) if class.kind() == Kind::Enum => v.n,
        (_, Kind::Int) if class.kind() == Kind::Uint && v.as_int() >= 0 => v.n,
        (_, Kind::Uint) if class.kind() == Kind::Int && v.as_int() >= 0 => v.n,
        (_, Kind::Decimal) if !v.s.is_empty() => return Err(Error::Domain),
        (_, k) if k == class.kind() => v.n,
        _ => return Err(Error::Domain),
    };
    if unit > 1 {
        let (q, r) = if signed {
            ((n as i64 / unit as i64) as u64, n as i64 % unit as i64)
        } else {
            (n / unit, (n % unit) as i64)
        };
        return if r == 0 && fits(q, class.width(), signed) {
            Ok(q)
        } else {
            Err(Error::Domain)
        };
    }
    if fits(n, class.width(), signed) {
        Ok(n)
    } else {
        Err(Error::Domain)
    }
}

#[inline]
fn fits(n: u64, width: usize, signed: bool) -> bool {
    let free = 64 - 8 * width as u32;
    (if signed {
        ((n << free) as i64 >> free) as u64
    } else {
        n << free >> free
    }) == n
}

impl Encoder {
    pub fn new() -> Encoder {
        Encoder::default()
    }

    /// Encodes `row`, which has a value for each column of the table, into `value` and `parts`.
    pub fn encode(
        &mut self,
        shape: &Shape,
        row: &[Value],
        packing: &Packing,
        dictionaries: &Dictionaries,
    ) -> Result<(), Error> {
        if self.value.capacity() > KEPT {
            self.value = Vec::new();
        }
        self.parts.clear();
        let layout = shape.layouts.last().ok_or(Error::Corrupt("definition"))?;
        if row.len() != shape.columns.len() {
            return Err(Error::Domain);
        }
        self.cells.clear();
        self.made.clear();
        let (mut nulls, mut wide, mut size, mut fixed, mut varying) = (false, false, 0, 0, 0);
        for (stored, &c) in layout.columns.iter().zip(&shape.places) {
            let (v, width) = (&row[c], stored.class.width());
            if v.is_null() {
                nulls = true;
                if width == 0 {
                    varying += 1;
                    self.cells.push(Cell::Null);
                }
                continue;
            }
            if width > 0 {
                fixed += width;
                if stored.class.narrows() {
                    let n = v.n;
                    wide |= if stored.class == Class::Uint64 {
                        n >> 32 != 0
                    } else {
                        n as i32 as i64 as u64 != n
                    };
                }
                continue;
            }
            varying += 1;
            let mut buf = [0; 8];
            let size_of = match (stored.class.kind(), v.kind) {
                (Kind::Decimal, Kind::Decimal) if v.s.is_empty() => 8 - decimal_bytes(v, &mut buf),
                (kind, of) if kind == of => v.s.len(),
                _ => return Err(Error::Domain),
            };
            size += size_of;
            self.cells.push(Cell::Plain(size_of));
        }
        let marked = shape.careful && self.look(shape, row, layout, packing, dictionaries)?;
        let (long, head) = (fixed + 8, layout.columns.len() / 8 + 5 * varying);
        if !marked && !shape.external && size + long + head <= LONG_ROW {
            self.write(shape, row, layout, nulls, !wide, false, |_, _| false)?;
        } else {
            self.write_long(shape, row, layout, nulls, !wide, marked)?;
        }
        if self.made.capacity() > KEPT {
            self.made = Vec::new();
        }
        Ok(())
    }

    /// Replaces cells by shorter ones. Returns whether there are any.
    fn look(
        &mut self,
        shape: &Shape,
        row: &[Value],
        layout: &Layout,
        p: &Packing,
        dictionaries: &Dictionaries,
    ) -> Result<bool, Error> {
        let first = layout.columns.len() - self.cells.len();
        let mut any = false;
        for (i, cell) in self.cells.iter_mut().enumerate() {
            let &mut Cell::Plain(size) = cell else {
                continue;
            };
            let c = shape.places[first + i];
            let column = &shape.columns[c];
            let from = self.made.len();
            let mark = if let Some(how) = &column.compression
                && pack(how, row[c].s, p, dictionaries, &mut self.made)?
            {
                PACKED
            } else if size > layout.columns.len() - first
                && column.told_by_key()
                && shape.primary_key.contains(&c)
                && crate::keys::put_capitals(&mut self.made, row[c].s, column.collation())
            {
                OF_KEY
            } else {
                self.made.truncate(from);
                continue;
            };
            *cell = Cell::Made {
                mark,
                from,
                to: self.made.len(),
            };
            any = true;
        }
        Ok(any)
    }

    /// Stores a row that may have values apart.
    fn write_long(
        &mut self,
        shape: &Shape,
        row: &[Value],
        layout: &Layout,
        nulls: bool,
        narrow: bool,
        marked: bool,
    ) -> Result<(), Error> {
        for (long, crowded) in [(false, false), (true, false), (true, true)] {
            let apart = |c: usize, size: usize| match shape.columns[c].storage {
                Storage::External => size > SHORT_VALUE,
                Storage::Inline if !crowded => false,
                _ => long && size >= LARGE_VALUE && shape.columns[c].kind != ColumnType::Decimal,
            };
            self.write(shape, row, layout, nulls, narrow, marked, apart)?;
            if self.value.len() <= if long { PART_SIZE } else { LONG_ROW } {
                return Ok(());
            }
        }
        self.write(shape, row, layout, nulls, narrow, marked, |_, _| false)?;
        self.parts = self.value.chunks(PART_SIZE).map(<[u8]>::to_vec).collect();
        let size = self.value.len() as u64;
        self.value = vec![WHOLE];
        put_number(&mut self.value, size);
        Ok(())
    }

    /// Writes `value` and `parts`. `apart` tells which values of a column and size go there.
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        shape: &Shape,
        row: &[Value],
        layout: &Layout,
        nulls: bool,
        narrow: bool,
        mut marked: bool,
        apart: impl Fn(usize, usize) -> bool,
    ) -> Result<(), Error> {
        let (first, out) = (layout.columns.len() - self.cells.len(), &mut self.value);
        let size_of = |cell: &Cell| match *cell {
            Cell::Null => 0,
            Cell::Plain(n) => n,
            Cell::Made { from, to, .. } => to - from,
        };
        let moves = |i: usize, cell: &Cell| {
            !matches!(cell, Cell::Null | Cell::Made { mark: OF_KEY, .. })
                && apart(shape.places[first + i], size_of(cell))
        };
        let (mut shelf, mut any, mut size) = (Shelf::default(), false, 0);
        for (i, cell) in self.cells.iter().enumerate() {
            if moves(i, cell) {
                any = true;
                shelf.place(size_of(cell));
                size += 10; // at most
            } else {
                size += size_of(cell);
            }
        }
        marked |= any;
        if marked {
            size += self.cells.len();
        }
        let code = (size > 0xff) as u8 + (size > 0xffff) as u8;
        if size > u32::MAX as usize {
            return Err(Error::Domain);
        }
        out.clear();
        self.parts.clear();
        let mut flags = VERSION | code << WIDTH_SHIFT;
        for (on, flag) in [
            (narrow, NARROW),
            (nulls, NULLS),
            (marked, MARKED),
            (any, APART),
        ] {
            flags |= if on { flag } else { 0 };
        }
        out.reserve(32 + 9 * layout.columns.len() + size);
        out.extend_from_slice(&[flags, layout.number]);
        if any {
            put_number(out, (shelf.part + (shelf.at > 0) as usize) as u64);
        }
        if nulls {
            let from = out.len();
            out.resize(from + layout.columns.len().div_ceil(8), 0);
            for (i, &c) in shape.places.iter().enumerate() {
                out[from + i / 8] |= (row[c].is_null() as u8) << (i % 8);
            }
        }
        for (stored, &c) in layout.columns[..first].iter().zip(&shape.places) {
            let v = &row[c];
            if v.is_null() {
                continue;
            }
            let (class, width) = (stored.class, stored.class.width());
            if matches!(class, Class::Uuid | Class::Inet6 | Class::Inet4) {
                if v.kind != class.kind() || v.s.len() != width {
                    return Err(Error::Domain);
                }
                out.extend_from_slice(v.s);
                continue;
            }
            let n = number_for(v, class)?;
            let width = if narrow && class.narrows() { 4 } else { width };
            out.extend_from_slice(&n.to_le_bytes()[..width]);
        }
        let ends = out.len();
        out.resize(ends + (self.cells.len() << code), 0);
        let data = out.len();
        let mut shelf = Shelf::default();
        for (i, cell) in self.cells.iter().enumerate() {
            let mut buf = [0; 8];
            let (mark, bytes) = match *cell {
                Cell::Null => (None, &[][..]),
                Cell::Plain(_) => {
                    let v = &row[shape.places[first + i]];
                    let decimal = v.kind == Kind::Decimal && v.s.is_empty();
                    (
                        Some(PLAIN),
                        if decimal {
                            let from = decimal_bytes(v, &mut buf);
                            &buf[from..]
                        } else {
                            v.s
                        },
                    )
                }
                Cell::Made { mark, from, to } => (Some(mark), &self.made[from..to]),
            };
            if moves(i, cell) {
                out.push(if mark == Some(PACKED) {
                    PACKED_APART
                } else {
                    PLAIN_APART
                });
                put_number(out, bytes.len() as u64);
                let (mut part, _) = shelf.place(bytes.len());
                let mut rest = bytes;
                while !rest.is_empty() {
                    if part == self.parts.len() {
                        self.parts
                            .push(Vec::with_capacity(rest.len().min(PART_SIZE)));
                    }
                    let to = &mut self.parts[part];
                    let (now, later) = rest.split_at(rest.len().min(PART_SIZE - to.len()));
                    to.extend_from_slice(now);
                    (rest, part) = (later, part + 1);
                }
            } else {
                if let Some(mark) = mark.filter(|_| marked) {
                    out.push(mark);
                }
                out.extend_from_slice(bytes);
            }
            let end = ((out.len() - data) as u32).to_le_bytes();
            out[ends + (i << code)..][..1 << code].copy_from_slice(&end[..1 << code]);
        }
        Ok(())
    }
}

/// Appends a compressed value if that is shorter.
fn pack(
    how: &Compression,
    s: &[u8],
    p: &Packing,
    dictionaries: &Dictionaries,
    out: &mut Vec<u8>,
) -> Result<bool, Error> {
    let from = out.len();
    out.push(how.method as u8);
    put_number(out, s.len() as u64);
    let shorter =
        crate::compress::pack(how, s, p, dictionaries, out)? && out.len() - from + 2 < s.len();
    if !shorter {
        out.truncate(from);
    }
    Ok(shorter)
}

/// How a wanted value is made from its bytes.
#[derive(Clone, Copy, Debug)]
enum Op {
    /// A number: moved up by `shift` bits and down again, which takes away other bytes, and
    /// multiplied with `unit`.
    Number {
        kind: Kind,
        scale: u8,
        shift: u8,
        signed: bool,
        unit: u64,
    },
    Float,
    /// The number of an ENUM or SET.
    Member {
        set: bool,
        shift: u8,
    },
    Address {
        kind: Kind,
        size: u8,
    },
    Decimal {
        scale: u8,
    },
    Text {
        kind: Kind,
        scale: u8,
    },
}

/// A wanted column of a layout.
#[derive(Clone, Copy, Debug)]
struct Step {
    op: Op,
    /// Where the value goes.
    slot: u32,
    /// Where it is among the columns of the layout.
    place: u16,
    /// Where it is among the values of a fixed size, or which of the others it is.
    at: u32,
    /// Its position in the table.
    column: u32,
}

/// How to read the rows of a layout with numbers of one size.
#[derive(Debug, Default)]
struct Plan {
    fixed: usize,
    steps: Vec<Step>,
    /// How many of them are of a fixed size.
    numbers: usize,
}

#[derive(Debug)]
struct Plans {
    /// Of 8 bytes, of 4 bytes.
    sizes: [Plan; 2],
    /// How many columns there are, and how many of them vary in size.
    columns: usize,
    varying: usize,
    /// The sizes of the others.
    widths: Vec<(u8, bool)>,
    /// Wanted columns that the rows do not have, by slot and column.
    absent: Vec<(u32, u32)>,
}

/// What is needed for a row without anything special: one that has no NULL, nothing compressed,
/// nothing apart.
#[derive(Debug, Default)]
struct Quick {
    /// Where the values of varying size begin, and how many of them there are.
    fixed: usize,
    varying: usize,
    numbers: Vec<Number>,
    texts: Vec<Text>,
    /// Wanted columns of a fixed size that are no numbers.
    others: Vec<Step>,
    /// See `Plans::absent`.
    absent: Vec<(u32, u32)>,
    /// Whether there are large Decimals, which are left to `read_slowly`.
    slow: bool,
}

/// See `Op::Number`.
#[derive(Clone, Copy, Debug)]
struct Number {
    at: u32,
    slot: u32,
    kind: Kind,
    scale: u8,
    shift: u8,
    signed: bool,
    unit: u64,
}

/// See `Op::Text`.
#[derive(Clone, Copy, Debug)]
struct Text {
    at: u32,
    slot: u32,
    kind: Kind,
    scale: u8,
}

impl Quick {
    fn new(plans: &Plans, plan: &Plan) -> Quick {
        let mut q = Quick {
            fixed: plan.fixed,
            varying: plans.varying,
            absent: plans.absent.clone(),
            ..Quick::default()
        };
        for step in &plan.steps {
            let &Step { op, slot, at, .. } = step;
            match op {
                Op::Number {
                    kind,
                    scale,
                    shift,
                    signed,
                    unit,
                } => q.numbers.push(Number {
                    at,
                    slot,
                    kind,
                    scale,
                    shift,
                    signed,
                    unit,
                }),
                Op::Text { kind, scale } => q.texts.push(Text {
                    at,
                    slot,
                    kind,
                    scale,
                }),
                Op::Decimal { .. } => q.slow = true,
                _ => q.others.push(*step),
            }
        }
        q
    }

    /// Reads the texts of a row, whose places take `SIZE` bytes each.
    #[inline(always)]
    fn texts<'a, const SIZE: usize>(
        &self,
        b: &'a [u8],
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let (ends, data) = b
            .get(self.fixed..)
            .and_then(|b| b.split_at_checked(self.varying * SIZE))
            .ok_or(CORRUPT)?;
        let end = |i: usize| {
            let b = ends.get(i * SIZE..).and_then(|b| b.first_chunk::<SIZE>());
            b.map_or(0, |b| b.iter().rev().fold(0, |n, &b| n << 8 | b as usize))
        };
        for t in &self.texts {
            let i = t.at as usize;
            let from = if i == 0 { 0 } else { end(i - 1) };
            let s = data.get(from..end(i)).ok_or(CORRUPT)?;
            out[t.slot as usize] = Value {
                kind: t.kind,
                scale: t.scale,
                typ: 0,
                n: 0,
                s,
            };
        }
        Ok(())
    }
}

/// How to read some columns of the rows of a table. It is made once for a statement.
#[derive(Debug)]
pub struct Projection {
    shape: Arc<Shape>,
    /// By the numbers of the layouts.
    plans: Vec<Option<Box<Plans>>>,
    /// By the number of the layout twice, and 1 more for numbers of 4 bytes.
    quick: Vec<Option<Quick>>,
    keys: Vec<KeyStep>,
    /// Columns that neither rows nor keys have, by slot and column.
    constants: Vec<(u32, u32)>,
    prefix: usize,
    slots: usize,
    dictionaries: Arc<Dictionaries>,
    /// Whether anything but the key is needed.
    pub needs_value: bool,
}

/// The parts of a row that have been read.
pub trait Parts<'a> {
    fn part(&self, n: usize) -> Option<&'a [u8]>;
}

/// For rows of which nothing is apart, or not needed.
pub struct NoParts;

impl<'a> Parts<'a> for NoParts {
    fn part(&self, _: usize) -> Option<&'a [u8]> {
        None
    }
}

/// Parts from a number on.
pub struct PartsFrom<'s, 'a> {
    pub first: usize,
    pub list: &'s [&'a [u8]],
}

impl<'a> Parts<'a> for PartsFrom<'_, 'a> {
    fn part(&self, n: usize) -> Option<&'a [u8]> {
        self.list.get(n.checked_sub(self.first)?).copied()
    }
}

/// What a row consists of before its values.
struct Head<'p, 'a> {
    flags: u8,
    plans: &'p Plans,
    plan: &'p Plan,
    nulls: &'a [u8],
    /// Everything from the values of a fixed size on.
    body: &'a [u8],
}

impl Head<'_, '_> {
    fn null(&self, i: usize) -> bool {
        self.nulls.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 != 0)
    }

    /// The next column from the i-th on that is NULL.
    #[inline]
    fn null_from(&self, mut i: usize) -> usize {
        while let Some(b) = self.nulls.get(i / 8) {
            let b = b >> (i % 8);
            if b != 0 {
                return i + b.trailing_zeros() as usize;
            }
            i = (i / 8 + 1) * 8;
        }
        usize::MAX
    }
}

/// The 8 bytes at a place, or zeros for those that are not there.
#[inline(always)]
fn load(b: &[u8], at: usize) -> u64 {
    match b.get(at..at + 8) {
        Some(x) => u64::from_le_bytes(x.try_into().unwrap_or_default()),
        None => load_last(b, at),
    }
}

#[cold]
fn load_last(b: &[u8], at: usize) -> u64 {
    b.iter()
        .skip(at)
        .take(8)
        .rev()
        .fold(0, |n, &b| n << 8 | b as u64)
}

/// The place where the values of varying size end: the i-th of 1 << code bytes each.
#[inline(always)]
fn end_of(ends: &[u8], code: u8, i: usize) -> usize {
    let n = load(ends, i << code);
    (n & (u64::MAX >> (64 - (8 << code)))) as usize
}

impl Projection {
    /// Values of the columns `wanted` will go to the slots with the same positions. None is to
    /// be there twice. Keys begin with `prefix` bytes that do not belong to the row.
    pub fn new(
        shape: &Arc<Shape>,
        prefix: usize,
        wanted: &[usize],
        dictionaries: &Arc<Dictionaries>,
    ) -> Projection {
        let mut plans = vec![];
        for layout in &shape.layouts {
            let n = layout.number as usize;
            if plans.len() <= n {
                plans.resize_with(n + 1, || None);
            }
            plans[n] = Some(Box::new(Plans::new(shape, layout, wanted)));
        }
        let both = |p: &Option<Box<Plans>>| match p {
            Some(p) => p.sizes.each_ref().map(|plan| Some(Quick::new(p, plan))),
            None => [None, None],
        };
        let quick = plans.iter().flat_map(both).collect();
        let slot = |c: usize| wanted.iter().position(|&w| w == c);
        let keys = KeyStep::list(shape, &shape.primary_key, |_, c| {
            slot(c).filter(|_| shape.only_in_key[c])
        });
        let constant =
            |&(_, &c): &(usize, &usize)| shape.only_in_key[c] && !shape.primary_key.contains(&c);
        let constants = wanted
            .iter()
            .enumerate()
            .filter(constant)
            .map(|(slot, &c)| (slot as u32, c as u32))
            .collect();
        let needs_value = wanted.iter().any(|&c| !shape.only_in_key[c]);
        Projection {
            shape: shape.clone(),
            plans,
            quick,
            keys,
            constants,
            prefix,
            slots: wanted.len(),
            dictionaries: dictionaries.clone(),
            needs_value,
        }
    }

    /// How many slots a row needs.
    pub fn slots(&self) -> usize {
        self.slots
    }

    /// Looks at the beginning of a row.
    #[inline(always)]
    fn head<'p, 'a>(&'p self, val: &'a [u8]) -> Result<Head<'p, 'a>, Error> {
        let &[flags, number, ref rest @ ..] = val else {
            return Err(CORRUPT);
        };
        let plans = self
            .plans
            .get(number as usize)
            .and_then(|p| p.as_deref())
            .ok_or(CORRUPT)?;
        if flags & VERSION_BITS != VERSION {
            return Err(CORRUPT);
        }
        let plan = &plans.sizes[(flags & NARROW != 0) as usize];
        let (mut nulls, mut body) = (&[][..], rest);
        if flags & (APART | NULLS) != 0 {
            if flags & APART != 0 {
                take_number(&mut body)?;
            }
            if flags & NULLS != 0 {
                (nulls, body) = body
                    .split_at_checked(plans.columns.div_ceil(8))
                    .ok_or(CORRUPT)?;
            }
        }
        Ok(Head {
            flags,
            plans,
            plan,
            nulls,
            body,
        })
    }

    /// Reads a row into `out`, one value for each slot. `parts` has what `lacks` told.
    #[inline]
    pub fn read<'a>(
        &'a self,
        key: &'a [u8],
        val: &'a [u8],
        parts: &impl Parts<'a>,
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let out = out.get_mut(..self.slots).ok_or(Error::Domain)?;
        if !self.keys.is_empty() {
            let key = key.get(self.prefix..).ok_or(Error::Corrupt("key"))?;
            KeyStep::read(
                &self.keys,
                &self.shape,
                key,
                arena,
                out,
                |_, _, _, _| Ok(()),
            )?;
        }
        if !self.constants.is_empty() {
            self.absent(&self.constants, out);
        }
        if !self.needs_value {
            return Ok(());
        }
        if let &[flags, number, ref b @ ..] = val
            && flags & (VERSION_BITS | NULLS | MARKED | APART) == VERSION
            && let narrow = (flags & NARROW != 0) as usize
            && let Some(Some(q)) = self.quick.get(number as usize * 2 + narrow)
            && !q.slow
        {
            if b.len() < q.fixed {
                return Err(CORRUPT);
            }
            for c in &q.numbers {
                let n = load(b, c.at as usize) << c.shift;
                let n = if c.signed {
                    (n as i64 >> c.shift) as u64
                } else {
                    n >> c.shift
                };
                out[c.slot as usize] = Value::number_of(c.kind, c.scale, n.wrapping_mul(c.unit));
            }
            if !q.texts.is_empty() {
                match flags >> WIDTH_SHIFT & 3 {
                    0 => q.texts::<1>(b, out)?,
                    1 => q.texts::<2>(b, out)?,
                    2 => q.texts::<4>(b, out)?,
                    _ => return Err(CORRUPT),
                }
            }
            for s in &q.others {
                self.fixed(s, b, s.at as usize, arena, &mut out[s.slot as usize])?;
            }
            if !q.absent.is_empty() {
                self.absent(&q.absent, out);
            }
            return Ok(());
        }
        self.read_slowly(key, self.head(val)?, parts, arena, out)
    }

    fn absent<'a>(&'a self, list: &[(u32, u32)], out: &mut [Value<'a>]) {
        for &(slot, c) in list {
            out[slot as usize] = self.shape.initial[c as usize].get();
        }
    }

    /// Makes a value of a fixed size. All its bytes have to be there. It is written where it
    /// belongs, as the processor has to wait when a value is copied that was written in pieces.
    #[inline(always)]
    fn fixed<'a>(
        &'a self,
        s: &Step,
        b: &'a [u8],
        at: usize,
        arena: &'a Arena,
        out: &mut Value<'a>,
    ) -> Result<(), Error> {
        match s.op {
            Op::Number {
                kind,
                scale,
                shift,
                signed,
                unit,
            } => {
                let n = load(b, at) << shift;
                let n = if signed {
                    (n as i64 >> shift) as u64
                } else {
                    n >> shift
                };
                *out = Value::number_of(kind, scale, n.wrapping_mul(unit));
            }
            Op::Float => {
                *out = Value::number_of(
                    Kind::Float,
                    1,
                    (f32::from_bits(load(b, at) as u32) as f64).to_bits(),
                )
            }
            _ => *out = self.rare(s, b, at, arena)?,
        }
        Ok(())
    }

    fn rare<'a>(
        &'a self,
        s: &Step,
        b: &'a [u8],
        at: usize,
        arena: &'a Arena,
    ) -> Result<Value<'a>, Error> {
        let column = &self.shape.columns[s.column as usize];
        Ok(match s.op {
            Op::Address { kind, size } => {
                Value::text_of(kind, b.get(at..at + size as usize).ok_or(CORRUPT)?)
            }
            Op::Member { set, shift } => {
                let n = load(b, at) << shift >> shift;
                if set {
                    set_value(column, n, arena)?
                } else {
                    column.member(n)
                }
            }
            _ => return Err(CORRUPT),
        })
    }

    /// Reads rows that have NULLs, or values that are not there as they are or need the column.
    fn read_slowly<'a>(
        &'a self,
        key: &'a [u8],
        head: Head<'_, 'a>,
        parts: &impl Parts<'a>,
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let (plan, plans) = (head.plan, head.plans);
        let (numbers, texts) = plan.steps.split_at(plan.numbers);
        let narrow = head.flags & NARROW != 0;
        let width = |i: usize| match plans.widths[i] {
            (_, true) if narrow => 4,
            (n, _) => n as usize,
        };
        // `missing` is the size of the NULLs before `null`.
        let (mut missing, mut null) = (0, head.null_from(0));
        let mut pass = |to: usize| {
            while null < to {
                missing += width(null);
                null = head.null_from(null + 1);
            }
            (missing, null == to)
        };
        for s in numbers {
            let (missing, is_null) = pass(s.place as usize);
            let at = (s.at as usize).checked_sub(missing).ok_or(CORRUPT)?;
            let out = &mut out[s.slot as usize];
            if is_null {
                *out = Value::NULL;
            } else if at + width(s.place as usize) > head.body.len() {
                return Err(CORRUPT);
            } else {
                self.fixed(s, head.body, at, arena, out)?;
            }
        }
        self.absent(&plans.absent, out);
        if texts.is_empty() {
            return Ok(());
        }
        let fixed = plan
            .fixed
            .checked_sub(pass(plans.widths.len()).0)
            .ok_or(CORRUPT)?;
        let varying = Varying::new(&head, fixed)?;
        let (mut shelf, mut looked) = (Shelf::default(), 0);
        for s in texts {
            let (i, slot) = (s.at as usize, s.slot as usize);
            if head.null(s.place as usize) {
                out[slot] = Value::NULL;
                continue;
            }
            let cell = varying.get(i)?;
            if head.flags & MARKED == 0 {
                text(s.op, cell, &mut out[slot]);
                continue;
            }
            let (&mark, mut b) = cell.split_first().ok_or(CORRUPT)?;
            let column = &self.shape.columns[s.column as usize];
            if matches!(mark, PLAIN_APART | PACKED_APART) {
                for before in looked..i {
                    if let Some(size) = varying.apart(&head, before)? {
                        shelf.place(size);
                    }
                }
                looked = i + 1;
                let size = take_number(&mut b)? as usize;
                b = fetch(parts, shelf.place(size), size, arena)?;
            }
            let b = match mark {
                PLAIN | PLAIN_APART => b,
                PACKED | PACKED_APART => {
                    let (&method, mut b) = b.split_first().ok_or(CORRUPT)?;
                    let size = take_number(&mut b)?;
                    let dictionary = column.compression.as_ref().map_or(0, |c| c.dictionary);
                    unpack(
                        method,
                        b,
                        size as usize,
                        self.dictionaries.get(dictionary)?,
                        arena,
                    )?
                }
                OF_KEY => {
                    let key = key.get(self.prefix..).ok_or(Error::Corrupt("key"))?;
                    let place = self
                        .shape
                        .primary_key
                        .iter()
                        .position(|&c| c == s.column as usize);
                    text_of_key(key, place.ok_or(CORRUPT)?, column.collation(), b, arena)?
                }
                _ => return Err(CORRUPT),
            };
            text(s.op, b, &mut out[slot]);
        }
        Ok(())
    }

    /// Returns how many bytes have to be read besides `val` for the wanted columns, and calls
    /// `each` with the numbers of the parts where they are, from and to.
    pub fn lacks(&self, val: &[u8], mut each: impl FnMut(usize, usize)) -> Result<usize, Error> {
        let n = parts_of(val)?;
        if n == 0 || !self.needs_value {
            return Ok(0);
        }
        if val[0] & VERSION_BITS == WHOLE {
            each(0, n);
            return Ok(n * PART_SIZE);
        }
        let head = self.head(val)?;
        let (mut missing, narrow) = (0, head.flags & NARROW != 0);
        for (i, &(width, narrows)) in head.plans.widths.iter().enumerate() {
            if head.null(i) {
                missing += if narrows && narrow { 4 } else { width as usize };
            }
        }
        let varying = Varying::new(&head, head.plan.fixed.checked_sub(missing).ok_or(CORRUPT)?)?;
        let (mut all, mut shelf) = (0, Shelf::default());
        let mut wanted = head.plan.steps[head.plan.numbers..]
            .iter()
            .map(|s| s.at as usize)
            .peekable();
        for i in 0..head.plans.varying {
            let this = wanted.next_if_eq(&i).is_some();
            if let Some(size) = varying.apart(&head, i)? {
                let (part, at) = shelf.place(size);
                if this {
                    all += size;
                    let end = at.checked_add(size).ok_or(CORRUPT)?;
                    each(part, part + end.div_ceil(PART_SIZE));
                }
            }
        }
        Ok(all)
    }
}

/// Where the values of varying size are.
struct Varying<'a> {
    ends: &'a [u8],
    data: &'a [u8],
    code: u8,
}

impl<'a> Varying<'a> {
    fn new(head: &Head<'_, 'a>, fixed: usize) -> Result<Varying<'a>, Error> {
        let code = head.flags >> WIDTH_SHIFT & 3;
        let ends = head.body.get(fixed..).filter(|_| code < 3).ok_or(CORRUPT)?;
        Ok(Varying {
            ends,
            data: ends.get(head.plans.varying << code..).ok_or(CORRUPT)?,
            code,
        })
    }

    fn get(&self, i: usize) -> Result<&'a [u8], Error> {
        let from = if i == 0 {
            0
        } else {
            end_of(self.ends, self.code, i - 1)
        };
        self.data
            .get(from..end_of(self.ends, self.code, i))
            .ok_or(CORRUPT)
    }

    /// The size of a value that is apart.
    fn apart(&self, head: &Head, i: usize) -> Result<Option<usize>, Error> {
        if head.null(head.plans.widths.len() + i) {
            return Ok(None);
        }
        match self.get(i)? {
            [PLAIN_APART | PACKED_APART, rest @ ..] => {
                let mut rest = rest;
                let size = take_number(&mut rest)?;
                if size > u32::MAX as u64 {
                    Err(CORRUPT)
                } else {
                    Ok(Some(size as usize))
                }
            }
            _ => Ok(None),
        }
    }
}

/// Returns a value that is apart. It is only copied if it is in several parts.
fn fetch<'a>(
    parts: &impl Parts<'a>,
    (mut part, at): (usize, usize),
    size: usize,
    arena: &'a Arena,
) -> Result<&'a [u8], Error> {
    let first = parts
        .part(part)
        .ok_or(Error::Missing)?
        .get(at..)
        .ok_or(CORRUPT)?;
    if first.len() >= size {
        return Ok(&first[..size]);
    }
    let out = arena.zeroed(size)?;
    let (mut done, mut now) = (0, first);
    loop {
        now = &now[..now.len().min(size - done)];
        out[done..done + now.len()].copy_from_slice(now);
        done += now.len();
        if done == size {
            return Ok(out);
        }
        if part == usize::MAX || now.is_empty() {
            return Err(CORRUPT);
        }
        part += 1;
        now = parts.part(part).ok_or(Error::Missing)?;
    }
}

#[inline(always)]
fn text<'a>(op: Op, b: &'a [u8], out: &mut Value<'a>) {
    match op {
        Op::Text { kind, scale } => {
            *out = Value {
                kind,
                scale,
                typ: 0,
                n: 0,
                s: b,
            }
        }
        Op::Decimal { scale } => *out = decimal_value(b, scale),
        _ => *out = Value::NULL, // there are no others
    }
}

/// A Decimal of any size.
pub(crate) fn decimal_value(b: &[u8], scale: u8) -> Value<'_> {
    if b.len() > 8 {
        return Value {
            s: b,
            ..Value::number_of(Kind::Decimal, scale, 0)
        };
    }
    let n = if let Num::Small(n) = Num::from_bytes(b) {
        n
    } else {
        0
    };
    Value::number_of(Kind::Decimal, scale, n as u64)
}

pub(crate) fn set_value<'a>(
    c: &crate::catalog::Column,
    n: u64,
    arena: &'a Arena,
) -> Result<Value<'a>, Error> {
    let mut s = vec![];
    c.members_text(n, &mut s);
    Ok(Value {
        n,
        ..Value::text_of(Kind::Set, arena.copy(&s)?)
    })
}

/// How many parts a row has besides `val`.
pub fn parts_of(val: &[u8]) -> Result<usize, Error> {
    let (&flags, mut rest) = val.split_first().ok_or(CORRUPT)?;
    if flags & VERSION_BITS == WHOLE {
        let size = take_number(&mut rest)?;
        return if flags == WHOLE && size <= u32::MAX as u64 + (1 << 20) {
            Ok((size as usize).div_ceil(PART_SIZE))
        } else {
            Err(CORRUPT)
        };
    }
    if flags & APART == 0 {
        return Ok(0);
    }
    let n = take_number(
        rest.get(1..)
            .map(|r| {
                rest = r;
                &mut rest
            })
            .ok_or(CORRUPT)?,
    )?;
    if n > 1 << 24 {
        Err(CORRUPT)
    } else {
        Ok(n as usize)
    }
}

/// Whether a row is cut into parts as a whole, which `join` puts together.
pub fn is_cut(val: &[u8]) -> bool {
    val.first().is_some_and(|f| f & VERSION_BITS == WHOLE)
}

/// Puts a row together that is cut into parts.
pub fn join<'a>(val: &[u8], parts: &[&[u8]], arena: &'a Arena) -> Result<&'a [u8], Error> {
    let mut rest = val.get(1..).ok_or(CORRUPT)?;
    let size = take_number(&mut rest)? as usize;
    if !is_cut(val) || parts.iter().map(|p| p.len()).sum::<usize>() != size {
        return Err(CORRUPT);
    }
    let out = arena.zeroed(size)?;
    let mut at = 0;
    for p in parts {
        out[at..at + p.len()].copy_from_slice(p);
        at += p.len();
    }
    Ok(out)
}

impl Plans {
    fn new(shape: &Shape, layout: &Layout, wanted: &[usize]) -> Plans {
        let mut sizes = [Plan::default(), Plan::default()];
        let position = |id: u32| wanted.iter().position(|&w| shape.columns[w].id == id);
        for (plan, narrow) in sizes.iter_mut().zip([false, true]) {
            let (mut at, mut varying) = (0, 0);
            for (place, stored) in layout.columns.iter().enumerate() {
                let (class, full) = (stored.class, stored.class.width());
                let width = if narrow && class.narrows() { 4 } else { full };
                let here = if full == 0 { varying } else { at };
                (at, varying) = (at + width, varying + (full == 0) as usize);
                let Some(slot) = position(stored.id) else {
                    continue;
                };
                let column = &shape.columns[wanted[slot]];
                let (signed, unit) = class.number();
                let op = match class.kind() {
                    Kind::Enum => Op::Member {
                        set: column.kind == ColumnType::Set,
                        shift: 64 - 8 * width as u8,
                    },
                    Kind::Float if class == Class::Float => Op::Float,
                    kind @ (Kind::Uuid | Kind::Inet4 | Kind::Inet6) => Op::Address {
                        kind,
                        size: full as u8,
                    },
                    Kind::Decimal if full == 0 => Op::Decimal {
                        scale: stored.scale,
                    },
                    Kind::String => Op::Text {
                        kind: Kind::String,
                        scale: column.collation() as u8,
                    },
                    kind @ (Kind::Bytes | Kind::Json) => Op::Text { kind, scale: 0 },
                    kind => Op::Number {
                        kind,
                        scale: stored.scale,
                        shift: 64 - 8 * width as u8,
                        signed,
                        unit,
                    },
                };
                plan.numbers += (full > 0) as usize;
                plan.steps.push(Step {
                    op,
                    slot: slot as u32,
                    place: place as u16,
                    at: here as u32,
                    column: wanted[slot] as u32,
                });
            }
            plan.fixed = at;
        }
        let stored = |c: usize| layout.columns.iter().any(|s| s.id == shape.columns[c].id);
        let absent = wanted
            .iter()
            .enumerate()
            .filter(|&(_, &c)| !shape.only_in_key[c] && !stored(c));
        let first = layout.columns.iter().take_while(|c| c.class.width() > 0);
        Plans {
            sizes,
            columns: layout.columns.len(),
            varying: layout.columns.len() - first.clone().count(),
            widths: first
                .map(|c| (c.class.width() as u8, c.class.narrows()))
                .collect(),
            absent: absent.map(|(slot, &c)| (slot as u32, c as u32)).collect(),
        }
    }
}

/// The values that rows stored before a column was added have.
pub fn initial(shape: &Shape) -> &[OwnedValue] {
    &shape.initial
}

/// Whether a Decimal fits a column.
pub fn fits_decimal(v: &Value, digits: usize) -> bool {
    decimal::digits(v) <= digits
}
