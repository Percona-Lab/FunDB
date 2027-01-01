//! The keys of FunDB. Everything lives under one prefix, so that several instances, or other
//! layers, can share a cluster. Keys are tuples, see `tuple.rs`:
//!
//! ```text
//! (ks, "m", "id")                         next object id
//! (ks, "m", "v")                          changes with every definition
//! (ks, "m", "s", schema)                  schema
//! (ks, "m", "t", schema, table)           table definition
//! (ks, "m", "p", schema, kind and name)   stored procedure or function
//! (ks, "m", "n", schema, name)            event
//! (ks, "m", "u", user, host)              account with its privileges
//! (ks, "m", "d", name)                    compression dictionary
//! (ks, "m", "g", SRID)                    spatial reference system
//! (ks, "m", "o", name)                    global value of a system variable
//! (ks, "m", "e")                          snapshots
//! (ks, "m", "x", version, n)              which definitions have changed, see `schemas.rs`
//! (ks, "m", "y")                          where that list begins
//! (ks, "a", table)                        next AUTO_INCREMENT value
//! (ks, "b", table, primary key, n)        n-th part of a large row
//! (ks, "c", table, slot)                  number of rows
//! (ks, "f", ...)                          locks of LOCK TABLES, see `tablelocks.rs`
//! (ks, "g", ...), (ks, "h", ...)          what snapshots need
//! (ks, "i", table, index, columns, primary key)  entry of an index
//! (ks, "i", table, index, columns)        entry of a unique index, its value has the primary key
//! (ks, "j", ...)                          when events are due
//! (ks, "k", ...)                          what accounts have used, see `usage.rs`
//! (ks, "l", ...)                          locks of GET_LOCK, see `namelocks.rs`
//! (ks, "n")                               never read or set
//! (ks, "o", ...)                          binary log and settings
//! (ks, "p", table)                        how far rows have been counted
//! (ks, "q", ...)                          history for long transactions
//! (ks, "r", table, primary key)           row
//! (ks, "s", name)                         location for files
//! (ks, "t", ...)                          prepared transactions
//! (ks, "u", ...)                          large transactions
//! (ks, "v", ...)                          servers
//! (ks, "w", table, ...)                   work on a table
//! (ks, "x", ...)                          replication
//! (ks, "z", ...)                          tenants
//! ```

use crate::catalog::{AccountName, Column, ColumnType};
use crate::decimal;
use crate::json::{self, Doc};
use crate::row::{decimal_value, set_value};
use crate::shape::Shape;
use crate::tuple::{Element, Pack, Reader, unescaped};
use crate::value::{Kind, Value};
use crate::{Arena, Error};
use fundb_collate as collate;
use fundb_collate::{Collation, Folding};

const CORRUPT: Error = Error::Corrupt("key");

/// An element of a key as `key!` takes them.
pub trait Put {
    fn put(&self, to: &mut Vec<u8>);
}

impl Put for &str {
    fn put(&self, to: &mut Vec<u8>) {
        to.put_text(self);
    }
}

impl Put for &String {
    fn put(&self, to: &mut Vec<u8>) {
        to.put_text(self);
    }
}

impl Put for i64 {
    fn put(&self, to: &mut Vec<u8>) {
        to.put_int(*self);
    }
}

impl Put for &[u8] {
    fn put(&self, to: &mut Vec<u8>) {
        to.put_bytes(self);
    }
}

/// Makes a key of an instance: `key!(ks, "m", "t", schema, name)`.
#[macro_export]
macro_rules! key {
    ($ks:expr $(, $e:expr)*) => {{
        let mut key: Vec<u8> = $ks.prefix().to_vec();
        $($crate::keys::Put::put(&$e, &mut key);)*
        key
    }};
}

/// Makes the keys of an instance or a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyspace {
    name: String,
    prefix: Vec<u8>,
}

impl Keyspace {
    pub fn new(name: &str) -> Keyspace {
        let mut prefix = vec![];
        prefix.put_text(name);
        Keyspace {
            name: name.into(),
            prefix,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// What all keys begin with.
    pub fn prefix(&self) -> &[u8] {
        &self.prefix
    }

    /// The keyspace of a tenant.
    pub fn of_tenant(&self, id: i64) -> Keyspace {
        Keyspace::new(&format!("{}/{id}", self.name))
    }

    pub fn next_id(&self) -> Vec<u8> {
        key!(self, "m", "id")
    }

    pub fn version(&self) -> Vec<u8> {
        key!(self, "m", "v")
    }

    /// Where the definitions of a kind are: "s", "t", "p", "n", "u", "d", "g" or "o".
    pub fn definitions(&self, kind: &str) -> Vec<u8> {
        key!(self, "m", kind)
    }

    pub fn schema(&self, name: &str) -> Vec<u8> {
        key!(self, "m", "s", name)
    }

    pub fn table(&self, schema: &str, name: &str) -> Vec<u8> {
        key!(self, "m", "t", schema, name)
    }

    /// The name of a routine ignores case.
    pub fn routine(&self, schema: &str, kind: &str, name: &str) -> Vec<u8> {
        key!(
            self,
            "m",
            "p",
            schema,
            &format!("{kind} {}", name.to_lowercase())
        )
    }

    pub fn event(&self, schema: &str, name: &str) -> Vec<u8> {
        key!(self, "m", "n", schema, &name.to_lowercase())
    }

    pub fn account(&self, name: &AccountName) -> Vec<u8> {
        key!(self, "m", "u", &name.user, &name.host)
    }

    pub fn dictionary(&self, name: &str) -> Vec<u8> {
        key!(self, "m", "d", &name.to_lowercase())
    }

    pub fn spatial_system(&self, id: u32) -> Vec<u8> {
        key!(self, "m", "g", id as i64)
    }

    pub fn setting(&self, name: &str) -> Vec<u8> {
        key!(self, "m", "o", name)
    }

    /// Where the list of changed definitions is.
    pub fn changes(&self) -> Vec<u8> {
        key!(self, "m", "x")
    }

    /// The setting of long transactions.
    pub fn long(&self) -> Vec<u8> {
        key!(self, "o", "l")
    }

    /// A key that nobody reads or sets.
    pub fn nothing(&self) -> Vec<u8> {
        key!(self, "n")
    }

    pub fn snapshots(&self) -> Vec<u8> {
        key!(self, "m", "e")
    }

    pub fn auto_increment(&self, table: i64) -> Vec<u8> {
        key!(self, "a", table)
    }

    pub fn rows(&self, table: i64) -> Vec<u8> {
        key!(self, "r", table)
    }

    /// Where the parts of large rows are.
    pub fn parts(&self, table: i64) -> Vec<u8> {
        key!(self, "b", table)
    }

    pub fn index(&self, table: i64, index: i64) -> Vec<u8> {
        key!(self, "i", table, index)
    }

    pub fn indexes(&self, table: i64) -> Vec<u8> {
        key!(self, "i", table)
    }

    pub fn count(&self, table: i64, slot: i64) -> Vec<u8> {
        key!(self, "c", table, slot)
    }

    pub fn counted(&self, table: i64) -> Vec<u8> {
        key!(self, "p", table)
    }
}

/// A range of keys: from `begin` on and below `end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRange {
    pub begin: Vec<u8>,
    pub end: Vec<u8>,
}

/// Returns a key with more bytes.
pub fn joined(key: &[u8], more: &[u8]) -> Vec<u8> {
    [key, more].concat()
}

impl KeyRange {
    /// Every key that has elements after `prefix`.
    pub fn below(prefix: &[u8]) -> KeyRange {
        KeyRange {
            begin: joined(prefix, &[0]),
            end: joined(prefix, &[0xff]),
        }
    }
}

/// What a key belongs to that snapshots have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Place {
    pub kind: u8,
    /// 0 if it has none.
    pub table: i64,
    pub index: i64,
}

/// Looks at a key without the prefix of its keyspace, or at where a range of keys begins. There
/// is nothing for what is no part of a snapshot, such as the binary log and what servers tell
/// each other.
pub fn place_of(key: &[u8]) -> Option<Place> {
    let [2, kind, 0, rest @ ..] = key else {
        return None;
    };
    let mut place = Place {
        kind: *kind,
        ..Place::default()
    };
    let mut r = Reader::new(rest);
    let mut number = || r.integer().ok().flatten().map(|(n, _)| n as i64);
    let known = match kind {
        b'r' | b'b' | b'i' | b'c' | b'a' => {
            place.table = number()?;
            if *kind == b'i' {
                place.index = number().unwrap_or(0);
            }
            true
        }
        b'm' => matches!(
            rest,
            [2, b's' | b't' | b'p' | b'u' | b'd' | b'n', 0, ..] | [2, b'i', b'd', 0]
        ),
        b'o' => rest == [2, b'c', 0],
        _ => false,
    };
    known.then_some(place)
}

/// Appends a value to a key, cut to so many weights of text or bytes if `cut` is not 0. Cutting
/// weights rather than characters keeps equal text equal.
#[inline]
pub fn put_value(key: &mut Vec<u8>, v: &Value, cut: usize) {
    match v.kind {
        Kind::Int | Kind::Time => key.put_int(v.as_int()),
        Kind::Uint | Kind::Datetime | Kind::Date | Kind::Enum | Kind::Set => key.put_uint(v.n),
        Kind::String if cut > 0 => {
            key.put_made(|key| collate::append_sort_key_prefix(key, v.s, v.collation(), cut))
        }
        Kind::String => key.put_made(|key| collate::append_sort_key(key, v.s, v.collation())),
        Kind::Bytes if cut > 0 => key.put_bytes(&v.s[..v.s.len().min(cut)]),
        Kind::Bytes | Kind::Uuid | Kind::Inet6 | Kind::Inet4 => key.put_bytes(v.s),
        Kind::Decimal if v.s.is_empty() => key.put_int(v.as_int()), // with the scale of the column
        Kind::Decimal => key.put_num(&decimal::unscaled(v)),
        Kind::Float => key.put_double(f64::from_bits(v.n)),
        Kind::Null => key.put_nil(),
        Kind::Json => json::put_key(key, Doc(v.s)),
    }
}

/// How to read an element of a key.
#[derive(Clone, Copy, Debug)]
enum Op {
    /// An integer of this kind and scale, which can be negative or not.
    Number { kind: Kind, scale: u8, signed: bool },
    /// What the column has to explain.
    Column,
    /// Bytes as they are, of a text.
    Exact { kind: Kind, scale: u8 },
    /// Weights, which are left to others.
    Weights,
}

/// An element of a key that is read or passed over.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyStep {
    op: Op,
    slot: u32,
    column: u32,
}

const PASS: u32 = u32::MAX;

impl KeyStep {
    /// Plans reading a key of these columns. `slot` tells where the value of a column goes, for
    /// its place in the key and its position. What follows the last wanted one is not looked at.
    pub(crate) fn list(
        shape: &Shape,
        columns: &[usize],
        slot: impl Fn(usize, usize) -> Option<usize>,
    ) -> Vec<KeyStep> {
        let mut steps: Vec<KeyStep> = vec![];
        for (i, &c) in columns.iter().enumerate() {
            let column = &shape.columns[c];
            let (kind, scale) = column.text_kind();
            let of_integer = column.with_integer(0);
            let op = if column.exact_in_keys() {
                Op::Exact { kind, scale }
            } else if column.kind.lost_in_keys() {
                Op::Weights
            } else if column.kind.is_list()
                || column.kind.is_float()
                || column.kind.is_address()
                || column.kind == ColumnType::Decimal
            {
                Op::Column
            } else {
                Op::Number {
                    kind: of_integer.kind,
                    scale: of_integer.scale,
                    signed: matches!(of_integer.kind, Kind::Int | Kind::Time),
                }
            };
            steps.push(KeyStep {
                op,
                slot: slot(i, c).map_or(PASS, |s| s as u32),
                column: c as u32,
            });
        }
        let needed = steps
            .iter()
            .rposition(|s| s.slot != PASS)
            .map_or(0, |i| i + 1);
        steps.truncate(needed);
        steps
    }

    /// Reads the wanted elements. `weights` gets those of texts that do not tell everything:
    /// the slot, the column, the bytes and whether these have escaped ones among them.
    #[inline]
    pub(crate) fn read<'a>(
        steps: &[KeyStep],
        shape: &'a Shape,
        key: &'a [u8],
        arena: &'a Arena,
        out: &mut [Value<'a>],
        mut weights: impl FnMut(
            usize,
            &'a Column,
            (&'a [u8], bool),
            &mut [Value<'a>],
        ) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut r = Reader::new(key);
        for s in steps {
            let slot = s.slot as usize;
            if r.nil() {
                if s.slot != PASS {
                    out[slot] = Value::NULL;
                }
                continue;
            }
            match s.op {
                Op::Number {
                    kind,
                    scale,
                    signed,
                } => {
                    let (n, negative) = r.integer()?.ok_or(CORRUPT)?;
                    let wrong = if signed {
                        !negative && n >> 63 != 0
                    } else {
                        negative
                    };
                    if wrong {
                        return Err(CORRUPT);
                    }
                    if s.slot != PASS {
                        out[slot] = Value::number_of(kind, scale, n);
                    }
                }
                Op::Exact { .. } | Op::Weights => {
                    let (b, escaped) = r.stored_bytes()?.ok_or(CORRUPT)?;
                    if s.slot == PASS {
                        continue;
                    }
                    if let Op::Exact { kind, scale } = s.op {
                        out[slot] = Value {
                            kind,
                            scale,
                            typ: 0,
                            n: 0,
                            s: plain(b, escaped, arena)?,
                        };
                    } else {
                        weights(slot, &shape.columns[s.column as usize], (b, escaped), out)?;
                    }
                }
                Op::Column => {
                    let e = r.element()?;
                    if s.slot != PASS {
                        out[slot] = value_of(e, &shape.columns[s.column as usize], arena)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Bytes without the escapes.
fn plain<'a>(b: &'a [u8], escaped: bool, arena: &'a Arena) -> Result<&'a [u8], Error> {
    if escaped {
        arena.copy(&unescaped(b))
    } else {
        Ok(b)
    }
}

/// Makes a value of the element of a key.
fn value_of<'a>(e: Element<'a>, c: &'a Column, arena: &'a Arena) -> Result<Value<'a>, Error> {
    Ok(match e {
        Element::Nil => Value::NULL,
        Element::Int(n) if c.kind == ColumnType::Decimal => c.with_integer(n as u64),
        Element::Int(n) if c.kind.is_list() && n >= 0 => member_of(c, n as u64, arena)?,
        Element::Uint(n) if c.kind.is_list() => member_of(c, n, arena)?,
        Element::Uint(n) if c.kind == ColumnType::Decimal => {
            decimal::decimal(&decimal::Num::Small(n as i128), c.scale, arena)
        }
        Element::Num(n) if c.kind == ColumnType::Decimal => decimal::decimal(&n, c.scale, arena),
        Element::Double(f) if c.kind.is_float() => {
            Value::float_of_column(f, c.kind == ColumnType::Float)
        }
        Element::Bytes(b) if c.kind.is_address() => {
            let kind = match c.kind {
                ColumnType::Uuid => Kind::Uuid,
                ColumnType::Inet6 => Kind::Inet6,
                _ => Kind::Inet4,
            };
            if b.len() != crate::address::size(kind) {
                return Err(CORRUPT);
            }
            match b {
                std::borrow::Cow::Borrowed(b) => Value::text_of(kind, b),
                std::borrow::Cow::Owned(b) => Value::text_of(kind, arena.short(&b)),
            }
        }
        _ => return Err(CORRUPT),
    })
}

/// An ENUM or SET with a number.
pub(crate) fn member_of<'a>(c: &'a Column, n: u64, arena: &'a Arena) -> Result<Value<'a>, Error> {
    if c.kind == ColumnType::Enum {
        Ok(c.member(n))
    } else {
        set_value(c, n, arena)
    }
}

/// Appends a bit for each character of a text that tells whether it is a capital letter, up to
/// the last one. Together with the weights of the text this gives the text back. Returns false
/// for texts of which that is not true.
pub(crate) fn put_capitals(out: &mut Vec<u8>, s: &[u8], c: Collation) -> bool {
    if c == Collation::BinaryPad {
        return s.last() != Some(&b' ');
    }
    match collate::folds_to_sort_key(s, c) {
        Folding::Same => true,
        Folding::Other => false,
        Folding::Small => {
            let last = s.iter().rposition(u8::is_ascii_uppercase).unwrap_or(0);
            out.extend(s[..=last].chunks(8).map(|b| {
                b.iter()
                    .rev()
                    .fold(0, |n, c| n << 1 | c.is_ascii_uppercase() as u8)
            }));
            true
        }
    }
}

/// The text with these weights, as they are in a key, and capital letters.
pub(crate) fn text_of_weights<'a>(
    (b, escaped): (&'a [u8], bool),
    c: Collation,
    capitals: &[u8],
    arena: &'a Arena,
) -> Result<&'a [u8], Error> {
    if c == Collation::BinaryPad {
        return plain(b, escaped, arena);
    }
    if escaped || !c.folds() || capitals.len() > b.len().div_ceil(8) {
        return Err(CORRUPT); // texts of ASCII characters have no 0 in their weights
    }
    let out = arena.zeroed(b.len())?;
    if !collate::text_of_sort_key(out, b) {
        return Err(CORRUPT);
    }
    for (part, &bits) in out.chunks_mut(8).zip(capitals) {
        for (i, c) in part.iter_mut().enumerate() {
            if bits >> i & 1 != 0 {
                *c = c.to_ascii_uppercase();
            }
        }
    }
    Ok(out)
}

/// The text of the element `place` of a key.
pub(crate) fn text_of_key<'a>(
    key: &'a [u8],
    place: usize,
    c: Collation,
    capitals: &[u8],
    arena: &'a Arena,
) -> Result<&'a [u8], Error> {
    let mut r = Reader::new(key);
    for _ in 0..place {
        if r.stored_bytes()?.is_none() {
            r.element()?;
        }
    }
    text_of_weights(r.stored_bytes()?.ok_or(CORRUPT)?, c, capitals, arena)
}

/// A limit of a scan on one side.
#[derive(Clone, Copy, Debug)]
pub struct Bound<'a> {
    pub value: Value<'a>,
    pub inclusive: bool,
    /// The value is a text, and stands for all that begin with it.
    pub begins: bool,
}

impl<'a> Bound<'a> {
    pub fn new(value: Value<'a>, inclusive: bool) -> Bound<'a> {
        Bound {
            value,
            inclusive,
            begins: false,
        }
    }

    /// Appends the value to a key. What a text begins with has no end.
    fn put(&self, key: &mut Vec<u8>, cut: usize) {
        if !self.begins {
            return put_value(key, &self.value, cut);
        }
        put_value(key, &self.value, if cut > 0 { cut } else { usize::MAX });
        key.pop();
    }

    /// Where it is among other limits on the same side.
    pub fn place(&self) -> Vec<u8> {
        let mut key = vec![];
        self.put(&mut key, 0);
        key
    }
}

/// Returns the keys behind `prefix` whose first columns have the values `equal`, and whose next
/// column lies within the limits. `cut` tells how many weights the index has of each column,
/// as `Index::prefix`. Values have to be those that their columns can have.
pub fn scan_range(
    prefix: &[u8],
    cut: impl Fn(usize) -> usize,
    equal: &[Value],
    low: Option<&Bound>,
    high: Option<&Bound>,
) -> KeyRange {
    let mut base = prefix.to_vec();
    for (i, v) in equal.iter().enumerate() {
        put_value(&mut base, v, cut(i));
    }
    let cut = cut(equal.len());
    let mut r = KeyRange::below(&base);
    let with = |b: &Bound| {
        let mut key = base.clone();
        b.put(&mut key, cut);
        key
    };
    // A value is followed by nothing, or by another element, whose first byte is below 0xff.
    if let Some(low) = low {
        r.begin = with(low);
        if !low.inclusive && cut == 0 && !low.begins {
            r.begin.push(0xff);
        }
    } else if high.is_some() {
        r.begin = joined(&base, &[1]); // passes over NULL, which no comparison matches
    }
    if let Some(high) = high {
        r.end = with(high);
        if high.inclusive || cut > 0 || high.begins {
            r.end.push(0xff);
        }
    }
    if !equal.is_empty() && low.is_none() && high.is_none() {
        r.begin = base; // a complete key has no further elements
    }
    r
}

/// The value of a Decimal in an index entry.
pub(crate) fn stored_decimal(b: &[u8], scale: u8) -> Value<'_> {
    decimal_value(b, scale)
}
