//! What clients are told about the columns of results.

use crate::expr::Expr;
use crate::query::{Block, Source, What};
use crate::types::Type;
use fundb_collate::Collation;
use fundb_store::Kind;
use fundb_store::catalog::{ColumnType, Index};
use fundb_store::table::Table;
use fundb_wire::protocol::{flag, typ};
use fundb_wire::{Column as Field, Columns};

/// The collation of what is no text.
const BINARY: u16 = 63;

/// The number that MySQL has for a collation.
pub fn collation_id(c: Collation) -> u16 {
    match c {
        Collation::IgnoreCase => 255,
        Collation::CaseSensitive => 278,
        Collation::BinaryPad => 46,
        Collation::Binary => 309,
        Collation::IgnoreCaseOnly => 305,
        Collation::IgnoreCasePad => 2304,
    }
}

/// The type of a column for clients, and the most bytes that it takes as text.
fn sent_as(k: ColumnType, unsigned: bool) -> (u8, u32) {
    let sign = !unsigned as u32;
    match k {
        ColumnType::TinyInt => (typ::TINY, 3 + sign),
        ColumnType::SmallInt => (typ::SHORT, 5 + sign),
        ColumnType::MediumInt => (typ::INT24, 8 + sign),
        ColumnType::Int => (typ::LONG, 10 + sign),
        ColumnType::BigInt => (typ::LONGLONG, 20),
        ColumnType::Decimal => (typ::NEWDECIMAL, 0),
        ColumnType::Datetime => (typ::DATETIME, 19),
        ColumnType::Timestamp => (typ::TIMESTAMP, 19),
        ColumnType::Date => (typ::DATE, 10),
        ColumnType::Float => (typ::FLOAT, 12),
        ColumnType::Double => (typ::DOUBLE, 22),
        ColumnType::Time => (typ::TIME, 10),
        ColumnType::Year => (typ::YEAR, 4),
        ColumnType::Bit => (typ::BIT, 0),
        ColumnType::Varchar => (typ::VAR_STRING, 0),
        ColumnType::Text => (typ::BLOB, 0),
        ColumnType::Json => (typ::JSON, u32::MAX),
        ColumnType::Geometry => (typ::GEOMETRY, u32::MAX),
        ColumnType::Vector => (typ::VAR_STRING, 0),
        ColumnType::Char | ColumnType::Enum | ColumnType::Set => (typ::STRING, 0),
        ColumnType::Uuid => (typ::STRING, 4 * 36),
        ColumnType::Inet6 => (typ::STRING, 4 * 39),
        ColumnType::Inet4 => (typ::STRING, 4 * 15),
    }
}

/// The digits of a DECIMAL, a sign and a point.
fn decimal_width(digits: u32, scale: u8) -> u32 {
    digits + (scale > 0) as u32 + 1
}

/// How much longer the text of a time is with its fraction.
fn fraction(scale: u8) -> u32 {
    if scale > 0 { 1 + scale as u32 } else { 0 }
}

/// A column of a table, whose values have the type `t` in the result.
fn of_table<'a>(table: &'a Table, at: usize, alias: &'a str, name: &'a str, t: &Type) -> Field<'a> {
    let c = &table.def.columns[at];
    let (sent, length) = sent_as(c.kind, c.unsigned);
    let collation = collation_id(c.collation.0);
    let number = matches!(
        c.kind,
        ColumnType::TinyInt
            | ColumnType::SmallInt
            | ColumnType::MediumInt
            | ColumnType::Int
            | ColumnType::BigInt
            | ColumnType::Decimal
            | ColumnType::Float
            | ColumnType::Double
            | ColumnType::Bit
            | ColumnType::Year
    );
    let mut f = Field {
        schema: &table.schema,
        table: alias,
        org_table: &table.name,
        name,
        org_name: &c.name,
        collation: BINARY,
        length,
        typ: sent,
        flags: if number { 0 } else { flag::BINARY },
        ..Field::default()
    };
    match c.kind {
        _ if c.binary => {
            f.length = c.length;
            if c.kind == ColumnType::Text {
                f.flags |= flag::BLOB;
            }
        }
        ColumnType::Bit => f.length = c.length,
        ColumnType::Enum | ColumnType::Set => {
            (f.collation, f.length) = (collation, t.length.saturating_mul(4));
            f.flags = if c.kind == ColumnType::Set {
                flag::SET
            } else {
                flag::ENUM
            };
        }
        ColumnType::Text => {
            (f.collation, f.flags) = (collation, flag::BLOB);
            f.length = c.length.saturating_mul(4);
        }
        ColumnType::Char | ColumnType::Varchar => {
            (f.collation, f.flags) = (collation, 0);
            f.length = c.length * 4;
        }
        ColumnType::Decimal => {
            (f.length, f.decimals) = (decimal_width(c.length, c.scale), c.scale);
        }
        ColumnType::Float | ColumnType::Double => {
            f.decimals = 31;
            if c.length > 0 {
                (f.length, f.decimals) = (c.length, c.scale);
            }
        }
        ColumnType::Time | ColumnType::Datetime | ColumnType::Timestamp => {
            f.length += fraction(c.scale);
            f.decimals = c.scale;
        }
        _ => {}
    }
    let mut set = |on: bool, flag: u16| f.flags |= if on { flag } else { 0 };
    set(t.not_null, flag::NOT_NULL);
    let year = c.kind == ColumnType::Year;
    set(c.unsigned || year, flag::UNSIGNED);
    set(c.zerofill || year, flag::ZEROFILL);
    set(c.auto_increment, flag::AUTO_INCREMENT);
    let given = c.default.is_some() || c.default_now || !c.default_expr.is_empty();
    let made = c.auto_increment || !c.generated.is_empty();
    set(c.not_null && !given && !made, flag::NO_DEFAULT_VALUE);
    let moves = c.default_now || c.update_now;
    set(c.kind == ColumnType::Timestamp && moves, flag::TIMESTAMP);
    let key = table.def.primary_key.contains(&at);
    set(key, flag::PRI_KEY);
    let indexed = |ix: &Index| ix.columns.contains(&at);
    set(key || table.def.indexes.iter().any(indexed), flag::PART_KEY);
    for ix in table.def.indexes.iter().filter(|ix| ix.columns[0] == at) {
        let alone = ix.unique && ix.columns.len() == 1;
        set(alone, flag::UNIQUE_KEY);
        set(!alone, flag::MULTIPLE_KEY);
    }
    if c.display > 0 {
        f.length = c.display;
    }
    f
}

/// The type of a computed text of up to so many bytes.
fn text_type(length: u32) -> u8 {
    match length {
        0..=0xffff => typ::VAR_STRING,
        0x1_0000..=0xff_ffff => typ::MEDIUM_BLOB,
        _ => typ::LONG_BLOB,
    }
}

/// A value that was computed.
pub fn of_type<'a>(name: &'a str, t: &Type) -> Field<'a> {
    let mut f = Field {
        name,
        collation: BINARY,
        flags: flag::BINARY,
        typ: typ::NULL,
        ..Field::default()
    };
    match t.kind {
        Kind::Int | Kind::Uint => {
            (f.typ, f.length) = t
                .width
                .map_or((typ::LONGLONG, 21), |w| sent_as(w, t.kind == Kind::Uint));
            let counted = t.width.is_none() || t.width == Some(ColumnType::BigInt);
            if t.truth || t.width == Some(ColumnType::Bit) {
                f.length = t.length;
            } else if counted && t.length > 0 {
                f.length = t.chars();
            }
            if t.kind == Kind::Uint || t.is_year() {
                f.flags |= flag::UNSIGNED;
            }
            if t.fill > 0 {
                f.flags |= flag::ZEROFILL;
                f.length = t.fill as u32;
            }
        }
        Kind::Decimal => {
            let digits = t.length.max(t.scale as u32 + 1);
            (f.typ, f.length) = (typ::NEWDECIMAL, decimal_width(digits, t.scale));
            f.decimals = t.scale;
        }
        Kind::Float => {
            (f.typ, f.length) = (typ::DOUBLE, 23);
            f.decimals = if t.scale > 0 { t.scale } else { 31 };
        }
        Kind::Datetime => {
            let stamp = t.width == Some(ColumnType::Timestamp);
            f.typ = if stamp { typ::TIMESTAMP } else { typ::DATETIME };
            f.length = 19 + fraction(t.scale);
            f.decimals = t.scale;
        }
        Kind::Date => (f.typ, f.length) = (typ::DATE, 10),
        Kind::Time => {
            (f.typ, f.length) = (typ::TIME, 10 + fraction(t.scale));
            f.decimals = t.scale;
        }
        Kind::String | Kind::Enum | Kind::Set => {
            f.length = t.length.saturating_mul(4);
            f.decimals = 31;
            f.typ = match t.width {
                Some(ColumnType::Char) => typ::STRING,
                Some(ColumnType::Text) => typ::LONG_BLOB,
                Some(ColumnType::Varchar) => typ::VAR_STRING,
                _ => text_type(f.length),
            };
            (f.collation, f.flags) = (collation_id(t.collation), 0);
        }
        Kind::Bytes => {
            (f.typ, f.length) = (text_type(t.length), t.length.max(1));
            if t.width == Some(ColumnType::Text) {
                f.typ = typ::LONG_BLOB;
            }
        }
        _ => {}
    }
    if t.not_null {
        f.flags |= flag::NOT_NULL;
    }
    f
}

/// The source of a column and its number in it.
fn source_of<'b>(b: &'b Block, e: &Expr) -> Option<(&'b Source, usize)> {
    let c = e.column()?;
    Some((b.sources.get(c.source as usize)?, c.column as usize))
}

/// The column of a table that a column of a source is, also through queries and views.
fn stored((s, at): (&Source, usize)) -> Option<(&Table, usize)> {
    match &s.what {
        What::Table(t) => Some((t, at)),
        What::Derived(parts) => match &parts[..] {
            [p] => stored(source_of(&p.block, &p.block.out.get(at)?.e)?),
            _ => None,
        },
        _ => None,
    }
}

/// What only columns have that are read from their table.
const OF_KEYS: u16 = flag::AUTO_INCREMENT
    | flag::PRI_KEY
    | flag::UNIQUE_KEY
    | flag::MULTIPLE_KEY
    | flag::PART_KEY
    | flag::NO_DEFAULT_VALUE;

/// The columns of the result of a query.
pub fn of_block(b: &Block) -> Columns {
    Columns::new(b.out.iter().map(|o| {
        let Some(from) = source_of(b, &o.e) else {
            return of_type(&o.name, &o.e.t);
        };
        let mut f = match stored(from) {
            Some((t, at)) => of_table(t, at, &from.0.alias, &o.name, &o.e.t),
            None => of_type(&o.name, &o.e.t),
        };
        if !b.windowed.is_empty() {
            f.flags &= !OF_KEYS; // the values come from a temporary table
        }
        f.table = &from.0.alias;
        if let Some(v) = &from.0.view {
            f.org_table = &v.name;
        }
        f
    }))
}

/// Parameters, of which a client learns little but how many there are. Those in `limits` are
/// numbers of rows.
pub fn of_params(n: usize, limits: &[u32]) -> Columns {
    Columns::new((0..n as u32).map(|i| {
        let mut f = Field {
            name: "?",
            collation: BINARY,
            typ: typ::VAR_STRING,
            flags: flag::BINARY,
            ..Field::default()
        };
        if limits.contains(&i) {
            (f.typ, f.flags) = (typ::LONGLONG, flag::BINARY | flag::UNSIGNED);
        }
        f
    }))
}
