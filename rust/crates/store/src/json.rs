//! JSON documents: a binary format in which a part is found without reading the rest, and in
//! which each part is a document itself, so that extracting it copies nothing.
//!
//! The first byte of a document is the type of its value:
//!
//! | | followed by |
//! |---|---|
//! | `NULL`, `FALSE`, `TRUE` | |
//! | `INT`, `UINT` | as few bytes as the number needs, the lowest first |
//! | `DOUBLE` | 8 bytes |
//! | `DECIMAL`, `TEXT` | the number or the text in UTF-8 |
//! | `DATE`, `DATETIME`, `TIMESTAMP`, `TIME` | `Value::n` in 8 bytes |
//! | `OPAQUE` | the number of a type in MySQL's protocol, and bytes |
//! | `ARRAY`, `OBJECT` + 0, 1, 2 | depth, count; for an object the ends of its keys; the ends of the values; the keys; the values. Count and ends take 1, 2 or 4 bytes |
//!
//! Ends are counted from the first key or the first value. The keys of an object are unique and
//! sorted by length, then by bytes. How long a value is follows from what it is in.

mod build;
mod mysql;
mod parse;
mod path;
mod text;

pub use build::{Builder, Mark};
pub use mysql::write_mysql;
pub use parse::{Fault, TOO_DEEP, parse};
pub use path::{Cell, Leg, Path, Step, at, exactly_at, write_path, write_steps};
pub use text::{base64, write_quoted};

use crate::arena::Arena;
use crate::tuple::Pack;
use crate::value::compare_int;
use crate::{Kind, Value, decimal};
use std::cmp::Ordering;

pub const MAX_DEPTH: u8 = 100;

const NULL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const INT: u8 = 3;
const UINT: u8 = 4;
const DOUBLE: u8 = 5;
const DECIMAL: u8 = 6;
const TEXT: u8 = 7;
const DATE: u8 = 8;
const DATETIME: u8 = 9;
const TIMESTAMP: u8 = 10;
const TIME: u8 = 11;
const OPAQUE: u8 = 12;
const ARRAY: u8 = 16;
const OBJECT: u8 = 32;

/// A document or a part of one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Doc<'a>(pub &'a [u8]);

/// What a document is.
#[derive(Clone, Copy, Debug)]
pub enum Item<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Double(f64),
    /// The text of an exact number.
    Decimal(&'a [u8]),
    Text(&'a [u8]),
    /// A Date, Datetime or Time; the other is whether it comes from a TIMESTAMP.
    Time(Value<'static>, bool),
    /// Bytes, and the number of their type in MySQL's protocol.
    Opaque(u8, &'a [u8]),
    Array(List<'a>),
    Object(List<'a>),
}

/// The elements of an array or object.
#[derive(Clone, Copy, Debug, Default)]
pub struct List<'a> {
    count: usize,
    /// The bytes of an end.
    wide: usize,
    /// For an object.
    key_ends: &'a [u8],
    ends: &'a [u8],
    keys: &'a [u8],
    values: &'a [u8],
}

fn number(b: &[u8], i: usize, wide: usize) -> usize {
    let mut n = [0; 8];
    if let Some(b) = b.get(i * wide..(i + 1) * wide) {
        n[..wide].copy_from_slice(b);
    }
    u64::from_le_bytes(n) as usize
}

fn part<'a>(of: &'a [u8], ends: &[u8], i: usize, wide: usize) -> &'a [u8] {
    let from = if i == 0 { 0 } else { number(ends, i - 1, wide) };
    of.get(from..number(ends, i, wide)).unwrap_or_default()
}

impl<'a> List<'a> {
    fn read(s: &'a [u8], wide: usize, object: bool) -> Option<List<'a>> {
        let s = s.get(1..)?; // the depth
        let count = number(s, 0, wide);
        let (_, s) = s.split_at_checked(wide)?;
        let size = count.checked_mul(wide)?;
        let (key_ends, s) = s.split_at_checked(if object { size } else { 0 })?;
        let (ends, s) = s.split_at_checked(size)?;
        let keys = match object && count > 0 {
            true => number(key_ends, count - 1, wide),
            false => 0,
        };
        let (keys, values) = s.split_at_checked(keys)?;
        Some(List {
            count,
            wide,
            key_ends,
            ends,
            keys,
            values,
        })
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Element `i`, which has to be there.
    pub fn get(&self, i: usize) -> Doc<'a> {
        Doc(part(self.values, self.ends, i, self.wide))
    }

    pub fn key(&self, i: usize) -> &'a [u8] {
        part(self.keys, self.key_ends, i, self.wide)
    }

    pub fn iter(self) -> impl ExactSizeIterator<Item = Doc<'a>> {
        (0..self.count).map(move |i| self.get(i))
    }

    pub fn members(self) -> impl ExactSizeIterator<Item = (&'a [u8], Doc<'a>)> {
        (0..self.count).map(move |i| (self.key(i), self.get(i)))
    }

    /// The number of the member with this key, or where it would be.
    pub fn find(&self, key: &[u8]) -> Result<usize, usize> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let i = (low + high) / 2;
            match compare_keys(self.key(i), key) {
                Ordering::Less => low = i + 1,
                Ordering::Greater => high = i,
                Ordering::Equal => return Ok(i),
            }
        }
        Err(low)
    }

    pub fn member(&self, key: &[u8]) -> Option<Doc<'a>> {
        self.find(key).ok().map(|i| self.get(i))
    }
}

/// The order of keys in an object.
pub fn compare_keys(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// The order of types.
fn rank(i: &Item) -> u8 {
    match i {
        Item::Null => 1,
        Item::Int(_) | Item::Uint(_) | Item::Double(_) | Item::Decimal(_) => 2,
        Item::Text(_) => 3,
        Item::Object(_) => 4,
        Item::Array(_) => 5,
        Item::Bool(_) => 6,
        Item::Time(v, _) => match v.kind {
            Kind::Date => 7,
            Kind::Time => 8,
            _ => 9,
        },
        Item::Opaque(16, _) => 11,
        Item::Opaque(t, _) if is_blob(*t) => 12,
        Item::Opaque(..) => 10,
    }
}

/// Whether a type of MySQL's protocol is one of binary strings.
pub fn is_blob(typ: u8) -> bool {
    matches!(typ, 15 | 249..=254)
}

impl<'a> Doc<'a> {
    pub fn item(self) -> Item<'a> {
        let Some((&tag, s)) = self.0.split_first() else {
            return Item::Null;
        };
        let word = || {
            let mut n = [0; 8];
            let size = s.len().min(8);
            n[..size].copy_from_slice(&s[..size]);
            u64::from_le_bytes(n)
        };
        let time = |kind, scale| Item::Time(Value::number_of(kind, scale, word()), false);
        match tag {
            FALSE | TRUE => Item::Bool(tag == TRUE),
            INT => {
                let unused = 64 - 8 * s.len().min(8) as u32;
                let n = word().checked_shl(unused).unwrap_or(0) as i64;
                Item::Int(n.checked_shr(unused).unwrap_or(0))
            }
            UINT => Item::Uint(word()),
            DOUBLE => Item::Double(f64::from_bits(word())),
            DECIMAL => Item::Decimal(s),
            TEXT => Item::Text(s),
            DATE => time(Kind::Date, 0),
            DATETIME => time(Kind::Datetime, 6),
            TIME => time(Kind::Time, 6),
            TIMESTAMP => Item::Time(Value::number_of(Kind::Datetime, 6, word()), true),
            OPAQUE => match s.split_first() {
                Some((&t, s)) => Item::Opaque(t, s),
                None => Item::Null,
            },
            _ => match self.list() {
                Some(l) if tag & OBJECT != 0 => Item::Object(l),
                Some(l) => Item::Array(l),
                None => Item::Null,
            },
        }
    }

    fn list(self) -> Option<List<'a>> {
        let (&tag, s) = self.0.split_first()?;
        let object = tag & OBJECT != 0;
        (object || tag & ARRAY != 0).then_some(())?;
        List::read(s, 1 << (tag & 3), object)
    }

    pub fn array(self) -> Option<List<'a>> {
        self.is_array().then(|| self.list()).flatten()
    }

    pub fn object(self) -> Option<List<'a>> {
        self.is_object().then(|| self.list()).flatten()
    }

    pub fn is_array(self) -> bool {
        self.0.first().is_some_and(|t| t & !3 == ARRAY)
    }

    pub fn is_object(self) -> bool {
        self.0.first().is_some_and(|t| t & !3 == OBJECT)
    }

    pub fn is_null(self) -> bool {
        matches!(self.0, [NULL, ..] | [])
    }

    pub fn text(self) -> Option<&'a [u8]> {
        match self.0 {
            [TEXT, s @ ..] => Some(s),
            _ => None,
        }
    }

    /// 1 for a single value, or more than what is in it.
    pub fn depth(self) -> u8 {
        match self.0 {
            [t, depth, ..] if t & (ARRAY | OBJECT) != 0 => *depth,
            _ => 1,
        }
    }

    /// What it counts as where a number is needed.
    pub fn as_float(self) -> f64 {
        match self.item() {
            Item::Bool(b) => b as u8 as f64,
            Item::Int(n) => n as f64,
            Item::Uint(n) => n as f64,
            Item::Double(f) => f,
            Item::Decimal(s) | Item::Text(s) => crate::value::numeric_prefix(s),
            _ => 0.0,
        }
    }

    /// A single value as an SQL value: texts in their own collation, others with their type.
    /// Nothing for arrays and objects.
    pub fn scalar<'b>(self, arena: &'b Arena) -> Option<Value<'b>>
    where
        'a: 'b,
    {
        Some(match self.item() {
            Item::Null => Value::NULL,
            Item::Bool(b) => Value::int(b as i64),
            Item::Text(s) => Value::string(s).collated(fundb_collate::Collation::BinaryPad),
            Item::Time(v, _) => v,
            Item::Opaque(_, s) => Value::bytes(s),
            Item::Array(_) | Item::Object(_) => return None,
            n => exact(&n, arena)?,
        })
    }
}

/// A number as a value.
fn exact<'b>(i: &Item, arena: &'b Arena) -> Option<Value<'b>> {
    Some(match i {
        Item::Int(n) => Value::int(*n),
        Item::Uint(n) => Value::uint(*n),
        Item::Double(f) => Value::float(*f),
        Item::Decimal(s) => decimal::parse(s, arena)?,
        _ => return None,
    })
}

/// Orders documents as MySQL does: first by their type, then by their value.
pub fn compare(a: Doc, b: Doc) -> Ordering {
    let (x, y) = (a.item(), b.item());
    match (&x, &y) {
        (Item::Text(s), Item::Text(t)) => s.cmp(t),
        (Item::Bool(s), Item::Bool(t)) => s.cmp(t),
        (Item::Double(s), Item::Double(t)) => s.partial_cmp(t).unwrap_or(Ordering::Equal),
        (Item::Opaque(t, s), Item::Opaque(u, r)) if rank(&x) == rank(&y) => s
            .cmp(r)
            .then_with(|| (!is_blob(*t) as u8 * t).cmp(&(!is_blob(*u) as u8 * u))),
        (Item::Time(s, _), Item::Time(t, _)) if rank(&x) == rank(&y) => match s.kind {
            Kind::Time => s.as_int().cmp(&t.as_int()),
            _ => s.n.cmp(&t.n),
        },
        (Item::Array(s), Item::Array(t)) => {
            let of = s.iter().zip(t.iter()).map(|(a, b)| compare(a, b));
            first(of).then(s.len().cmp(&t.len()))
        }
        (Item::Object(s), Item::Object(t)) => s.len().cmp(&t.len()).then_with(|| {
            let of = s.members().zip(t.members());
            first(of.map(|((k, a), (l, b))| k.cmp(l).then_with(|| compare(a, b))))
        }),
        _ if rank(&x) != rank(&y) => rank(&x).cmp(&rank(&y)),
        (Item::Null, _) => Ordering::Equal,
        _ => {
            let integer = |i: &Item| match i {
                Item::Int(n) => Some(Value::int(*n)),
                Item::Uint(n) => Some(Value::uint(*n)),
                _ => None,
            };
            if let (Some(a), Some(b)) = (integer(&x), integer(&y)) {
                return compare_int(&a, &b);
            }
            let (mut a, mut b) = (vec![], vec![]);
            put_number(&mut a, &x);
            put_number(&mut b, &y);
            a.cmp(&b)
        }
    }
}

fn first(mut of: impl Iterator<Item = Ordering>) -> Ordering {
    of.find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// Appends bytes that are equal for equal documents and have their order, none of which is the
/// beginning of another one's.
pub fn put_key(key: &mut Vec<u8>, d: Doc) {
    let i = d.item();
    key.push(rank(&i));
    match i {
        Item::Null => {}
        Item::Text(s) => key.put_bytes(s),
        Item::Bool(b) => key.push(b as u8),
        Item::Time(v, _) if v.kind == Kind::Time => key.put_int(v.as_int()),
        Item::Time(v, _) => key.put_uint(v.n),
        Item::Opaque(_, s) => key.put_bytes(s),
        Item::Array(l) => {
            l.iter().for_each(|d| put_key(key, d));
            key.push(0);
        }
        Item::Object(l) => {
            key.put_uint(l.len() as u64);
            for (k, d) in l.members() {
                key.put_bytes(k);
                put_key(key, d);
            }
        }
        n => put_number(key, &n),
    }
}

/// Appends a number so that those of all types are in the order of their size: its sign, the
/// power of ten, and its digits. A floating point number counts as what it is written as.
fn put_number(key: &mut Vec<u8>, n: &Item) {
    use std::io::Write;
    let mut buffer = [0u8; 48];
    let text: &[u8] = match n {
        Item::Decimal(s) => s,
        _ => {
            let size = buffer.len();
            let mut left = &mut buffer[..];
            // It is long enough.
            let _ = match n {
                Item::Int(n) => write!(left, "{n}"),
                Item::Uint(n) => write!(left, "{n}"),
                Item::Double(f) => write!(left, "{f:e}"),
                _ => Ok(()),
            };
            let used = size - left.len();
            &buffer[..used]
        }
    };
    let negative = text.first() == Some(&b'-');
    let text = &text[negative as usize..];
    let end = text.iter().position(|&c| c == b'e').unwrap_or(text.len());
    let power = text
        .get(end + 1..)
        .and_then(|s| std::str::from_utf8(s).ok());
    let power: i32 = power.and_then(|s| s.parse().ok()).unwrap_or(0);
    let text = &text[..end];
    let whole = text.iter().position(|&c| c == b'.').unwrap_or(text.len());
    let zeros = text.iter().take_while(|c| matches!(c, b'0' | b'.')).count();
    if zeros == text.len() {
        return key.push(2);
    }
    // Of 0.0012 the first digit is at -2, of 12 at 2.
    let first = match zeros > whole {
        true => whole as i32 + 1 - zeros as i32,
        false => (whole - zeros) as i32,
    };
    key.push(if negative { 1 } else { 3 });
    let from = key.len();
    key.extend_from_slice(&((power + first + (1 << 15)) as u16).to_be_bytes());
    key.extend(text[zeros..].iter().filter(|c| **c != b'.'));
    while key.last() == Some(&b'0') {
        key.pop();
    }
    key.push(0);
    if negative {
        key[from..].iter_mut().for_each(|b| *b = !*b);
    }
}

#[cfg(test)]
mod tests;
