//! How the columns of a table are stored in its rows.
//!
//! A row does not say what it consists of but has the number of a layout, which the definition
//! of the table explains. Each change of the columns makes a new layout, so that rows need not
//! be written anew, until there are 255 of them.

use crate::Error;
use crate::catalog::{Collated, Column, ColumnType, PartLayout, Storage, Table};
use crate::datetime;
use crate::value::{Kind, OwnedValue, Value};
use fundb_collate::Collation;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// How a value of a column is in a row. The numbers are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Class {
    // Integers of 1, 2, 3, 4 and 8 bytes.
    Int8 = 1,
    Int16 = 2,
    Int24 = 3,
    Int32 = 4,
    Int64 = 5,
    Uint8 = 6,
    Uint16 = 7,
    Uint24 = 8,
    Uint32 = 9,
    Uint64 = 10,
    /// Unscaled numbers of 4, 8 and any number of bytes.
    Decimal32 = 11,
    Decimal64 = 12,
    Decimal = 13,
    Float = 14,
    Double = 15,
    /// Without the time of day, 3 bytes.
    Date = 16,
    /// Without parts of a second, 5 bytes.
    Datetime = 17,
    /// 8 bytes.
    DatetimeMicros = 18,
    /// In seconds, 3 bytes.
    Time = 19,
    /// 6 bytes.
    TimeMicros = 20,
    /// The number of an ENUM or SET in 1, 2, 3, 4 and 8 bytes.
    Member8 = 21,
    Member16 = 22,
    Member24 = 23,
    Member32 = 24,
    Member64 = 25,
    /// 16 bytes, like the next one.
    Uuid = 26,
    Inet6 = 27,
    /// 4 bytes.
    Inet4 = 28,
    Text = 29,
    Bytes = 30,
    Json = 31,
}

use Class::*;

impl Class {
    const ALL: [Class; 31] = [
        Int8,
        Int16,
        Int24,
        Int32,
        Int64,
        Uint8,
        Uint16,
        Uint24,
        Uint32,
        Uint64,
        Decimal32,
        Decimal64,
        Decimal,
        Float,
        Double,
        Date,
        Datetime,
        DatetimeMicros,
        Time,
        TimeMicros,
        Member8,
        Member16,
        Member24,
        Member32,
        Member64,
        Uuid,
        Inet6,
        Inet4,
        Text,
        Bytes,
        Json,
    ];

    fn from_number(n: u8) -> Option<Class> {
        Self::ALL.get((n as usize).wrapping_sub(1)).copied()
    }

    /// The bytes of a value, 0 if they vary.
    pub(crate) fn width(self) -> usize {
        match self {
            Int8 | Uint8 | Member8 => 1,
            Int16 | Uint16 | Member16 => 2,
            Int24 | Uint24 | Member24 | Date | Time => 3,
            Int32 | Uint32 | Member32 | Decimal32 | Float | Inet4 => 4,
            Datetime => 5,
            TimeMicros => 6,
            Int64 | Uint64 | Member64 | Decimal64 | Double | DatetimeMicros => 8,
            Uuid | Inet6 => 16,
            Decimal | Text | Bytes | Json => 0,
        }
    }

    /// Whether the values of a row take 4 bytes if all such ones fit.
    pub(crate) fn narrows(self) -> bool {
        matches!(self, Int64 | Uint64 | Decimal64)
    }

    /// For numbers: whether they can be negative, and the unit in which they are stored.
    pub(crate) fn number(self) -> (bool, u64) {
        match self {
            Int8 | Int16 | Int24 | Int32 | Int64 | Decimal32 | Decimal64 | TimeMicros => (true, 1),
            Time => (true, 1_000_000),
            Date => (false, 1 << datetime::TIME_OF_DAY),
            Datetime => (false, 1 << datetime::MICROS),
            _ => (false, 1),
        }
    }

    pub(crate) fn kind(self) -> Kind {
        match self {
            Int8 | Int16 | Int24 | Int32 | Int64 => Kind::Int,
            Uint8 | Uint16 | Uint24 | Uint32 | Uint64 => Kind::Uint,
            Decimal32 | Decimal64 | Decimal => Kind::Decimal,
            Float | Double => Kind::Float,
            Date => Kind::Date,
            Datetime | DatetimeMicros => Kind::Datetime,
            Time | TimeMicros => Kind::Time,
            Member8 | Member16 | Member24 | Member32 | Member64 => Kind::Enum,
            Uuid => Kind::Uuid,
            Inet6 => Kind::Inet6,
            Inet4 => Kind::Inet4,
            Text => Kind::String,
            Bytes => Kind::Bytes,
            Json => Kind::Json,
        }
    }

    /// How the values of a column are stored.
    fn of(c: &Column) -> Class {
        let pick = |signed, unsigned| if c.unsigned { unsigned } else { signed };
        let member = |bytes| match bytes {
            0 | 1 => Member8,
            2 => Member16,
            3 => Member24,
            4 => Member32,
            _ => Member64,
        };
        match c.kind {
            ColumnType::TinyInt => pick(Int8, Uint8),
            ColumnType::SmallInt | ColumnType::Year => pick(Int16, Uint16),
            ColumnType::MediumInt => pick(Int24, Uint24),
            ColumnType::Int => pick(Int32, Uint32),
            ColumnType::BigInt => pick(Int64, Uint64),
            ColumnType::Bit => match c.length {
                _ if !c.unsigned => Int64,
                1..=8 => Uint8,
                9..=16 => Uint16,
                17..=24 => Uint24,
                25..=32 => Uint32,
                _ => Uint64,
            },
            ColumnType::Decimal => match c.length {
                1..=9 => Decimal32,
                10..=18 => Decimal64,
                _ => Decimal,
            },
            ColumnType::Float => Float,
            ColumnType::Double => Double,
            ColumnType::Date => Date,
            ColumnType::Datetime | ColumnType::Timestamp if c.scale == 0 => Datetime,
            ColumnType::Datetime | ColumnType::Timestamp => DatetimeMicros,
            ColumnType::Time if c.scale == 0 => Time,
            ColumnType::Time => TimeMicros,
            ColumnType::Enum => member(1 + (c.members.len() > 0xff) as usize),
            ColumnType::Set => member(c.members.len().div_ceil(8)),
            ColumnType::Uuid => Uuid,
            ColumnType::Inet6 => Inet6,
            ColumnType::Inet4 => Inet4,
            ColumnType::Json => Json,
            ColumnType::Char | ColumnType::Varchar | ColumnType::Text if !c.binary => Text,
            _ => Bytes,
        }
    }
}

/// How a column is stored in the rows of a layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stored {
    /// The id of the column.
    pub id: u32,
    pub class: Class,
    /// The digits after the point of a Decimal, Datetime or Time.
    pub scale: u8,
}

impl Serialize for Stored {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        (self.id, self.class as u8, self.scale).serialize(to)
    }
}

impl<'de> Deserialize<'de> for Stored {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let (id, class, scale) = Deserialize::deserialize(from)?;
        let class = Class::from_number(class)
            .ok_or_else(|| serde::de::Error::custom("unknown class of a column"))?;
        Ok(Stored { id, class, scale })
    }
}

/// What the rows with a number consist of: first the columns of a fixed size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub number: u8,
    pub columns: Vec<Stored>,
}

/// The time at which current rows of a versioned table end, 2106-02-07 06:28:15.999999: the
/// last moment that a TIMESTAMP of MariaDB can be.
pub const END_OF_TIME: Value<'static> = Value::number_of(Kind::Datetime, 6, {
    let n = (2106 << 4 | 2) << 5 | 7;
    (((n << 5 | 6) << 6 | 28) << 6 | 15) << 20 | 999_999
});

impl Table {
    /// Whether only the key of a row has the values of a column: if the key gives them back.
    /// `past` is for the past rows of a versioned table, whose key also has their end.
    pub(crate) fn only_in_key(&self, i: usize, past: bool) -> bool {
        let c = &self.columns[i];
        let of_end = self.versioning.is_some() && c.row_time == crate::catalog::RowTime::End;
        // The end of current rows is always the same, so they do not have it either.
        past && of_end
            || of_end
            || self.primary_key.contains(&i) && (!c.kind.lost_in_keys() || c.exact_in_keys())
    }

    /// Makes sure that the last layout is the one of the present columns, also for the parts that
    /// have their own. This has to be done before a definition is stored whose columns have
    /// changed. A table whose rows are written anew should have its layouts cleared before.
    pub fn lay_out(&mut self) -> Result<(), Error> {
        let mut columns: Vec<Stored> = (0..self.columns.len())
            .filter(|&i| !self.only_in_key(i, false))
            .map(|i| {
                let c = &self.columns[i];
                let class = Class::of(c);
                let scaled = matches!(class.kind(), Kind::Decimal | Kind::Datetime | Kind::Time);
                Stored {
                    id: c.id,
                    class,
                    scale: if scaled { c.scale } else { 0 },
                }
            })
            .collect();
        columns.sort_by_key(|c| c.class.width() == 0);
        for p in self.partitioning.iter_mut().flat_map(|p| p.leaves_mut()) {
            if let Some(own) = p.layout.as_mut()
                && !(own.columns.is_empty() && own.layouts.is_empty())
            {
                let id = |id: u32| own.columns.get(&id).copied().unwrap_or(id);
                let columns = columns.iter().map(|c| Stored { id: id(c.id), ..*c });
                let columns = columns.collect();
                make_last(&mut own.layouts, columns)?;
            }
        }
        make_last(&mut self.layouts, columns)
    }
}

/// Moves the layout with these columns to the end, or adds it.
fn make_last(layouts: &mut Vec<Layout>, columns: Vec<Stored>) -> Result<(), Error> {
    if let Some(at) = layouts.iter().position(|l| l.columns == columns) {
        layouts[at..].rotate_left(1);
        return Ok(());
    }
    let used = |n: u8| layouts.iter().any(|l| l.number == n);
    let number = (1..=u8::MAX).find(|&n| !used(n)).ok_or(Error::Layouts)?;
    layouts.push(Layout { number, columns });
    Ok(())
}

/// What follows from the definition of a table for its rows. Parts of a table share it unless
/// they were written under another definition.
#[derive(Debug)]
pub struct Shape {
    pub columns: Vec<Column>,
    pub primary_key: Vec<usize>,
    pub(crate) layouts: Vec<Layout>,
    /// For each column of the last layout its position in `columns`.
    pub(crate) places: Vec<usize>,
    /// Which columns rows have only in their key.
    pub(crate) only_in_key: Vec<bool>,
    /// The values of columns in rows that lack them.
    pub(crate) initial: Vec<OwnedValue>,
    /// Some column is compressed, kept apart, or a text of the key that can be told from it, so
    /// that values need to be looked at one by one.
    pub(crate) careful: bool,
    /// A column is always kept apart.
    pub(crate) external: bool,
}

impl Shape {
    /// `part` tells what differs for a part, and `past` that it is about past rows, whose key
    /// has `primary_key`.
    pub(crate) fn new(def: &Table, part: Option<&PartLayout>, past: bool) -> Result<Shape, Error> {
        let mut columns = def.columns.clone();
        if let Some(part) = part {
            for c in &mut columns {
                if let Some(&id) = part.columns.get(&c.id) {
                    (c.initial, c.id) = (part.initial.get(&c.id).cloned(), id);
                }
            }
        }
        let layouts = match part {
            Some(p) if !p.layouts.is_empty() => p.layouts.clone(),
            _ => def.layouts.clone(),
        };
        let mut initial: Vec<OwnedValue> = columns
            .iter()
            .map(|c| c.initial.clone().unwrap_or_default())
            .collect();
        let mut primary_key = def.primary_key.clone();
        if def.versioning.is_some()
            && let Some(end) = columns
                .iter()
                .position(|c| c.row_time == crate::catalog::RowTime::End)
        {
            initial[end] = END_OF_TIME.to_owned();
            if past {
                primary_key.push(end);
            }
        }
        if primary_key.iter().any(|&c| c >= columns.len()) {
            return Err(Error::Corrupt("definition"));
        }
        let mut places = vec![];
        for s in layouts.last().map_or(&[][..], |l| &l.columns) {
            places.push(
                columns
                    .iter()
                    .position(|c| c.id == s.id)
                    .ok_or(Error::Corrupt("definition"))?,
            );
        }
        let only_in_key: Vec<bool> = (0..columns.len())
            .map(|i| def.only_in_key(i, past))
            .collect();
        if (0..columns.len()).any(|i| only_in_key[i] == places.contains(&i)) && !layouts.is_empty()
        {
            return Err(Error::Corrupt("definition"));
        }
        let told = primary_key.iter().any(|&c| columns[c].told_by_key());
        Ok(Shape {
            careful: told || columns.iter().any(|c| c.compression.is_some()),
            external: columns.iter().any(|c| c.storage == Storage::External),
            primary_key,
            layouts,
            places,
            only_in_key,
            initial,
            columns,
        })
    }
}

impl Column {
    /// Whether some texts of the column can be told from their weights, but not all.
    pub(crate) fn told_by_key(&self) -> bool {
        self.kind.is_text()
            && !self.exact_in_keys()
            && (self.collation().folds() || self.collation() == Collation::BinaryPad)
    }

    /// Converts an integer that keys or index entries have.
    pub(crate) fn with_integer(&self, n: u64) -> Value<'_> {
        let kind = match self.kind {
            ColumnType::Enum => return self.member(n),
            ColumnType::Set => Kind::Set,
            ColumnType::Time => Kind::Time,
            ColumnType::Decimal => Kind::Decimal,
            ColumnType::Date => Kind::Date,
            ColumnType::Datetime | ColumnType::Timestamp => Kind::Datetime,
            _ if self.unsigned => Kind::Uint,
            _ => Kind::Int,
        };
        let scaled = matches!(kind, Kind::Time | Kind::Decimal | Kind::Datetime);
        Value::number_of(kind, if scaled { self.scale } else { 0 }, n)
    }

    /// The kind and scale that texts of the column have.
    pub(crate) fn text_kind(&self) -> (Kind, u8) {
        match self.kind {
            ColumnType::Json => (Kind::Json, 0),
            ColumnType::Char | ColumnType::Varchar | ColumnType::Text if !self.binary => {
                (Kind::String, self.collation() as u8)
            }
            _ => (Kind::Bytes, 0),
        }
    }

    /// Returns a value of the column as a row has it, whose kind and scale can be different in
    /// a condition.
    pub fn normal<'a>(&self, mut v: Value<'a>) -> Value<'a> {
        match v.kind {
            Kind::Int if self.kind.is_integer() && self.unsigned && v.as_int() >= 0 => {
                v.kind = Kind::Uint
            }
            Kind::Uint if self.kind.is_integer() && !self.unsigned && v.as_int() >= 0 => {
                v.kind = Kind::Int
            }
            Kind::Date | Kind::Datetime if self.kind == ColumnType::Date => {
                return datetime::to_date(&v);
            }
            Kind::Date | Kind::Datetime => (v.kind, v.scale) = (Kind::Datetime, self.scale),
            Kind::String if !self.binary => v.scale = self.collation() as u8,
            Kind::Float if self.kind.is_float() => {
                return Value::float_of_column(f64::from_bits(v.n), self.kind == ColumnType::Float);
            }
            _ => {}
        }
        v
    }
}

impl From<Collation> for Collated {
    fn from(c: Collation) -> Self {
        Collated(c)
    }
}
