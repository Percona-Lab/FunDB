//! Entries of secondary indexes.
//!
//! The key of an entry has the sort keys of texts, from which the text often cannot be told. So
//! that queries need not read the row for it, the value of the entry can have columns too:
//! `Index::holds` lists them. These are the texts of the key, including those of the primary
//! key, and what INCLUDE names. The value of an entry is
//!
//! ```text
//! the primary key                      of a unique entry; with its length before it if the index
//!                                      holds columns
//! for each such column:
//! id, 2 * length + 1 if it is only the capital letters of a text of the key, bytes
//! ```
//!
//! What follows from the key is left out: a text of ASCII characters without capital letters,
//! for the collations that ignore case. So is NULL.

use crate::catalog::{Column, ColumnType, Index, Table};
use crate::keys::{KeyStep, put_capitals, put_value, stored_decimal, text_of_weights};
use crate::row::{put_number, take_number};
use crate::shape::Shape;
use crate::tuple::Reader;
use crate::value::{Kind, Value};
use crate::{Arena, Error};
use std::sync::Arc;

const CORRUPT: Error = Error::Corrupt("index entry");

/// What follows from the definition of an index.
#[derive(Debug)]
pub struct IndexShape {
    pub unique: bool,
    /// How many of `key` are columns of the index. The others are those of the primary key.
    pub own: usize,
    /// The columns that order the entries.
    pub key: Vec<usize>,
    prefixes: Vec<usize>,
    holds: Vec<usize>,
    /// Columns whose texts can be taken from the key together with what the entry holds.
    given: Vec<bool>,
    /// Columns of which entries have the values.
    has: Vec<bool>,
}

impl Table {
    /// Decides what the entries of a new index hold besides their key.
    pub fn choose_holds(&self, ix: &mut Index) {
        let mut holds: Vec<usize> = ix
            .include
            .iter()
            .copied()
            .filter(|&c| !self.key_gives(ix, c))
            .collect();
        if !ix.bare {
            holds.extend(self.texts_of(ix));
        }
        holds.sort();
        holds.dedup();
        ix.holds = holds;
    }

    /// The columns in the key of an index whose texts cannot be told from it.
    fn texts_of(&self, ix: &Index) -> Vec<usize> {
        let whole = |&(i, c): &(usize, usize)| {
            let x = &self.columns[c];
            x.kind.is_text() && x.generated.is_empty() && !x.exact_in_keys() && ix.prefix(i) == 0
        };
        self.key_columns(ix)
            .into_iter()
            .enumerate()
            .filter(whole)
            .map(|(_, c)| c)
            .collect()
    }

    /// Whether an index does not hold texts that it could.
    pub fn lacks_texts(&self, ix: &Index) -> bool {
        ix.bare && self.texts_of(ix).iter().any(|c| !ix.include.contains(c))
    }

    /// Whether the keys of an index have the values of a column.
    fn key_gives(&self, ix: &Index, c: usize) -> bool {
        let x = &self.columns[c];
        (!x.kind.lost_in_keys() || x.exact_in_keys())
            && self
                .key_columns(ix)
                .iter()
                .enumerate()
                .any(|(i, &k)| k == c && ix.prefix(i) == 0)
    }
}

impl IndexShape {
    pub(crate) fn new(def: &Table, ix: &Index, primary_key: &[usize]) -> IndexShape {
        let key: Vec<usize> = ix.columns.iter().chain(primary_key).copied().collect();
        let whole = |c: usize| {
            key.iter()
                .enumerate()
                .any(|(i, &k)| k == c && ix.prefix(i) == 0)
        };
        let given: Vec<bool> = (0..def.columns.len())
            .map(|c| {
                let x = &def.columns[c];
                ix.is_ordinary()
                    && x.kind.is_text()
                    && whole(c)
                    && (x.exact_in_keys() || ix.holds.contains(&c))
            })
            .collect();
        let has = (0..def.columns.len())
            .map(|c| {
                let x = &def.columns[c];
                let lost = x.kind.lost_in_keys();
                x.generated.is_empty()
                    && (ix.is_ordinary() || !lost)
                    && (ix.holds.contains(&c) || whole(c) && (!lost || x.exact_in_keys()))
            })
            .collect();
        IndexShape {
            unique: ix.unique,
            own: ix.columns.len(),
            key,
            prefixes: ix.prefixes.clone(),
            holds: ix.holds.clone(),
            given,
            has,
        }
    }

    /// Whether entries have the values of a column, so that the row is not needed for it.
    pub fn has(&self, c: usize) -> bool {
        self.has[c]
    }

    /// All columns that decide what an entry is.
    pub(crate) fn columns(&self) -> impl Iterator<Item = usize> {
        self.key.iter().chain(&self.holds).copied()
    }

    fn prefix(&self, i: usize) -> usize {
        self.prefixes.get(i).copied().unwrap_or(0)
    }

    /// Makes the entry of a row: `key` behind `prefix`, and `value`. Returns whether no other
    /// row may have the same key; NULLs never collide in MySQL.
    pub fn encode(
        &self,
        shape: &Shape,
        prefix: &[u8],
        row: &[Value],
        key: &mut Vec<u8>,
        value: &mut Vec<u8>,
    ) -> bool {
        key.clear();
        value.clear();
        key.extend_from_slice(prefix);
        let unique = self.unique && self.key[..self.own].iter().all(|&c| !row[c].is_null());
        for (i, &c) in self.key[..if unique { self.own } else { self.key.len() }]
            .iter()
            .enumerate()
        {
            put_value(key, &row[c], self.prefix(i));
        }
        if unique {
            for &c in &self.key[self.own..] {
                put_value(value, &row[c], 0);
            }
        }
        if self.holds.is_empty() {
            return unique;
        }
        insert_numbers(value, 0, &[value.len() as u64]);
        for &c in &self.holds {
            self.put_held(&shape.columns[c], c, &row[c], value);
        }
        unique
    }

    fn put_held(&self, column: &Column, c: usize, v: &Value, out: &mut Vec<u8>) {
        if v.is_null() {
            return;
        }
        let from = out.len();
        let of_key =
            self.given[c] && (column.exact_in_keys() || put_capitals(out, v.s, column.collation()));
        if of_key && out.len() == from {
            return;
        }
        if !of_key {
            out.truncate(from);
            put_plain(v, out);
        }
        let size = out.len() - from;
        insert_numbers(
            out,
            from,
            &[column.id as u64, (size as u64) << 1 | of_key as u64],
        );
    }

    /// Splits the value of an entry into the primary key, empty if it is part of the entry's
    /// key, and what it holds.
    fn split<'a>(&self, mut value: &'a [u8]) -> Result<(&'a [u8], &'a [u8]), Error> {
        if self.holds.is_empty() {
            return Ok((value, &[]));
        }
        let size = take_number(&mut value).map_err(|_| CORRUPT)?;
        value.split_at_checked(size as usize).ok_or(CORRUPT)
    }

    /// Appends the primary key of an entry's row to `out`, which may begin with the prefix of
    /// rows. `key` is without the prefix of the index.
    pub fn primary_key(&self, key: &[u8], value: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
        let (own, _) = self.split(value)?;
        if !own.is_empty() {
            out.extend_from_slice(own);
            return Ok(());
        }
        let mut r = Reader::new(key);
        for _ in 0..self.own {
            if r.stored_bytes()?.is_none() {
                r.element()?;
            }
        }
        if r.is_empty() {
            return Err(CORRUPT);
        }
        out.extend_from_slice(r.rest);
        Ok(())
    }
}

/// Writes numbers before what `out` has from a place on.
fn insert_numbers(out: &mut Vec<u8>, from: usize, numbers: &[u64]) {
    let end = out.len();
    numbers.iter().for_each(|&n| put_number(out, n));
    let size = out.len() - end;
    out[from..].rotate_right(size);
}

/// Appends a value as entries have it: numbers in as few bytes as they need.
fn put_plain(v: &Value, out: &mut Vec<u8>) {
    match v.kind {
        Kind::Int | Kind::Time | Kind::Decimal if v.s.is_empty() => {
            let n = v.as_int();
            let bits = if n < 0 {
                n.leading_ones()
            } else {
                n.leading_zeros()
            };
            out.extend_from_slice(&n.to_be_bytes()[(bits.saturating_sub(1) / 8) as usize..]);
        }
        Kind::Uint | Kind::Datetime | Kind::Date | Kind::Enum | Kind::Set => {
            out.extend_from_slice(&v.n.to_be_bytes()[v.n.leading_zeros() as usize / 8..]);
        }
        Kind::Float => out.extend_from_slice(&v.n.to_be_bytes()),
        _ => out.extend_from_slice(v.s),
    }
}

/// The reverse of `put_plain`.
fn plain<'a>(c: &'a Column, b: &'a [u8], arena: &'a Arena) -> Result<Value<'a>, Error> {
    let unsigned = |b: &[u8]| b.iter().fold(0, |n, &b| n << 8 | b as u64);
    if c.kind == ColumnType::Decimal {
        return Ok(stored_decimal(b, c.scale));
    }
    if c.kind.lost_in_keys() || c.kind == ColumnType::Json {
        let (kind, scale) = c.text_kind();
        return Ok(Value {
            kind,
            scale,
            typ: 0,
            n: 0,
            s: b,
        });
    }
    if c.kind.is_address() {
        let kind = match c.kind {
            ColumnType::Uuid => Kind::Uuid,
            ColumnType::Inet6 => Kind::Inet6,
            _ => Kind::Inet4,
        };
        return if b.len() == crate::address::size(kind) {
            Ok(Value::text_of(kind, b))
        } else {
            Err(CORRUPT)
        };
    }
    if b.len() > 8 {
        return Err(CORRUPT);
    }
    if c.kind.is_float() {
        return Ok(Value::number_of(
            Kind::Float,
            (c.kind == ColumnType::Float) as u8,
            unsigned(b),
        ));
    }
    if c.kind.is_list() {
        return crate::keys::member_of(c, unsigned(b), arena);
    }
    let v = c.with_integer(unsigned(b));
    if !matches!(v.kind, Kind::Int | Kind::Time) || b.is_empty() {
        return Ok(v);
    }
    let free = 64 - 8 * b.len() as u32;
    Ok(Value {
        n: ((v.n << free) as i64 >> free) as u64,
        ..v
    })
}

/// How to read some columns of the entries of an index. It is made once for a statement.
#[derive(Debug)]
pub struct EntryProjection {
    shape: Arc<Shape>,
    index: Arc<IndexShape>,
    prefix: usize,
    /// For entries whose key has all columns.
    whole: Vec<KeyStep>,
    /// For those of which the value has the primary key.
    own: Vec<KeyStep>,
    primary: Vec<KeyStep>,
    /// The ids of the columns, which the entry holds or has in its key, by slots.
    ids: Vec<u32>,
    holds: bool,
}

impl EntryProjection {
    /// Values of the columns `wanted`, which entries must have, will go to the slots with the
    /// same positions. Keys begin with `prefix` bytes that do not belong to the entry.
    pub fn new(
        shape: &Arc<Shape>,
        index: &Arc<IndexShape>,
        prefix: usize,
        wanted: &[usize],
    ) -> Option<EntryProjection> {
        if !wanted.iter().all(|&c| index.has(c)) {
            return None;
        }
        let place = |c: usize| {
            index
                .key
                .iter()
                .enumerate()
                .position(|(i, &k)| k == c && index.prefix(i) == 0)
        };
        let slot = |i: usize, c: usize| {
            let known = !shape.columns[c].kind.lost_in_keys() || index.given[c];
            wanted
                .iter()
                .position(|&w| w == c)
                .filter(|_| known && place(c) == Some(i))
        };
        let (own, primary) = index.key.split_at(index.own);
        Some(EntryProjection {
            shape: shape.clone(),
            index: index.clone(),
            prefix,
            whole: KeyStep::list(shape, &index.key, slot),
            own: KeyStep::list(shape, own, slot),
            primary: KeyStep::list(shape, primary, |i, c| slot(i + index.own, c)),
            ids: wanted.iter().map(|&c| shape.columns[c].id).collect(),
            holds: wanted.iter().any(|c| index.holds.contains(c)),
        })
    }

    /// Reads an entry into `out`, one value for each slot.
    pub fn read<'a>(
        &'a self,
        key: &'a [u8],
        value: &'a [u8],
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let out = out.get_mut(..self.ids.len()).ok_or(Error::Domain)?;
        let key = key.get(self.prefix..).ok_or(CORRUPT)?;
        let (primary, mut held) = self.index.split(value)?;
        if self.holds {
            out.fill(Value::NULL);
            while !held.is_empty() {
                let id = take_number(&mut held).map_err(|_| CORRUPT)?;
                let size = take_number(&mut held).map_err(|_| CORRUPT)?;
                let (b, rest) = held.split_at_checked((size >> 1) as usize).ok_or(CORRUPT)?;
                held = rest;
                let Some(slot) = self.ids.iter().position(|&x| x as u64 == id) else {
                    continue;
                };
                out[slot] = if size & 1 != 0 {
                    Value::text_of(Kind::Null, b) // the capital letters, until the key is read
                } else {
                    let column = self
                        .shape
                        .columns
                        .iter()
                        .find(|c| c.id as u64 == id)
                        .ok_or(CORRUPT)?;
                    plain(column, b, arena)?
                };
            }
        }
        let text =
            |slot: usize, c: &'a Column, weights: (&'a [u8], bool), out: &mut [Value<'a>]| {
                if out[slot].is_null() {
                    let (kind, scale) = c.text_kind();
                    let s = text_of_weights(weights, c.collation(), out[slot].s, arena)?;
                    out[slot] = Value {
                        kind,
                        scale,
                        typ: 0,
                        n: 0,
                        s,
                    };
                }
                Ok(())
            };
        if primary.is_empty() {
            return KeyStep::read(&self.whole, &self.shape, key, arena, out, text);
        }
        KeyStep::read(&self.own, &self.shape, key, arena, out, text)?;
        KeyStep::read(&self.primary, &self.shape, primary, arena, out, text)
    }
}
