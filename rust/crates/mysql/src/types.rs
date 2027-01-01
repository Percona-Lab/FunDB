//! The static types of expressions.

use fundb_collate::Collation;
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::{Kind, Value, decimal};

/// Whose collation wins when two texts are compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Firm {
    /// Literals and what is computed from them.
    #[default]
    Pliable,
    /// Columns.
    Implicit,
    /// COLLATE.
    Explicit,
}

/// Whether a text of MariaDB is a JSON document, which has no type of its own there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Document {
    #[default]
    No,
    /// A column with CHECK (json_valid(...)), or the result of a function.
    Whole,
    /// Of JSON_EXTRACT where only numbers look into it.
    Counted,
    /// Of JSON_EXTRACT, which is what it stands for where it is compared.
    Extract,
}

/// The type of an expression. Kind Null means unknown: a bare NULL, or a parameter before its
/// first use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Type {
    pub kind: Kind,
    /// Of a Decimal or a time. Of a Float it tells a fixed number of decimals.
    pub scale: u8,
    /// Characters of a text, digits of a number.
    pub length: u32,
    /// The type of the column that the values come from, if it is an integer.
    pub width: Option<ColumnType>,
    pub not_null: bool,
    /// An Int that is TRUE or FALSE.
    pub truth: bool,
    /// A Float with the precision of a FLOAT column.
    pub short: bool,
    pub collation: Collation,
    pub firm: Firm,
    /// Zeros are shown up to this width.
    pub fill: u8,
    /// The values are those of a VARCHAR or VARBINARY column.
    pub varying: bool,
    pub document: Document,
}

/// The longest text that a server sends.
pub const MAX_PACKET: usize = 64 << 20;

const INTEGERS: [ColumnType; 6] = [
    ColumnType::Year,
    ColumnType::TinyInt,
    ColumnType::SmallInt,
    ColumnType::MediumInt,
    ColumnType::Int,
    ColumnType::BigInt,
];

impl Type {
    pub const fn of(kind: Kind) -> Type {
        Type {
            kind,
            scale: 0,
            length: 0,
            width: None,
            not_null: false,
            truth: false,
            short: false,
            collation: Collation::IgnoreCase,
            firm: Firm::Pliable,
            fill: 0,
            varying: false,
            document: Document::No,
        }
    }

    /// What is never NULL.
    pub const fn always(self) -> Type {
        Type {
            not_null: true,
            ..self
        }
    }

    pub const fn nullable(self) -> Type {
        Type {
            not_null: false,
            ..self
        }
    }

    pub const fn length(self, length: u32) -> Type {
        Type { length, ..self }
    }

    pub const fn scale(self, scale: u8) -> Type {
        Type { scale, ..self }
    }

    /// 1 or 0.
    pub const TRUTH: Type = Type {
        truth: true,
        length: 1,
        not_null: true,
        ..Type::of(Kind::Int)
    };

    pub fn of_column(c: &Column) -> Type {
        let text = |t: Type| Type {
            collation: c.collation.0,
            firm: Firm::Implicit,
            ..t
        };
        let mut t = Type {
            length: c.length,
            scale: c.scale,
            not_null: c.not_null,
            varying: c.kind == ColumnType::Varchar,
            ..Type::of(Kind::Int)
        };
        match c.kind {
            ColumnType::Char | ColumnType::Varchar | ColumnType::Text => {
                if c.binary {
                    (t.kind, t.width) = (Kind::Bytes, Some(c.kind));
                } else {
                    t = text(t);
                    t.kind = Kind::String;
                    if c.kind == ColumnType::Text {
                        t.width = Some(c.kind);
                    }
                }
            }
            ColumnType::Enum => {
                t = text(t);
                t.kind = Kind::Enum;
                t.length = c
                    .members
                    .iter()
                    .map(|m| m.chars().count())
                    .max()
                    .unwrap_or(0) as u32;
            }
            ColumnType::Set => {
                t = text(t);
                t.kind = Kind::Set;
                let all: usize = c.members.iter().map(|m| m.chars().count() + 1).sum();
                t.length = all.saturating_sub(1) as u32;
            }
            ColumnType::Time => t.kind = Kind::Time,
            ColumnType::Json => t.kind = Kind::Json,
            ColumnType::Geometry | ColumnType::Vector => {
                (t.kind, t.width) = (Kind::Bytes, Some(c.kind));
            }
            ColumnType::Decimal => t.kind = Kind::Decimal,
            ColumnType::Date => t.kind = Kind::Date,
            ColumnType::Datetime => t.kind = Kind::Datetime,
            ColumnType::Timestamp => (t.kind, t.width) = (Kind::Datetime, Some(c.kind)),
            ColumnType::Float | ColumnType::Double => {
                (t.kind, t.short) = (Kind::Float, c.kind == ColumnType::Float);
            }
            ColumnType::Uuid => t.kind = Kind::Uuid,
            ColumnType::Inet6 => t.kind = Kind::Inet6,
            ColumnType::Inet4 => t.kind = Kind::Inet4,
            _ => {
                t.width = Some(c.kind);
                if c.unsigned {
                    t.kind = Kind::Uint;
                }
            }
        }
        if c.kind == ColumnType::Year {
            t.fill = 4;
        } else if c.zerofill {
            t.fill = c.display as u8;
        }
        t
    }

    pub fn of_value(v: &Value) -> Type {
        let mut t = Type {
            scale: v.scale,
            not_null: !v.is_null(),
            ..Type::of(v.kind)
        };
        match v.kind {
            Kind::String => {
                let chars = String::from_utf8_lossy(v.s).chars().count();
                (t.length, t.scale, t.collation) = (chars as u32, 0, v.collation());
            }
            Kind::Bytes => (t.length, t.scale) = (v.s.len() as u32, 0),
            Kind::Decimal => t.length = decimal::digits(v).max(v.scale as usize) as u32,
            Kind::Int | Kind::Uint => {
                let n = if v.kind == Kind::Int {
                    v.as_int().unsigned_abs()
                } else {
                    v.n
                };
                t.length = n.checked_ilog10().unwrap_or(0) + 1;
                if t.length >= 10 {
                    t.width = Some(ColumnType::BigInt);
                }
            }
            Kind::Float => t.scale = 0,
            _ => {}
        }
        t
    }

    /// How many digits an integer may have.
    pub fn digits(&self) -> u32 {
        if self.length > 0 && self.width != Some(ColumnType::Bit) {
            return self.length.min(20);
        }
        match self.width {
            Some(ColumnType::TinyInt | ColumnType::Year) => 3,
            Some(ColumnType::SmallInt) => 5,
            Some(ColumnType::MediumInt) => 8,
            Some(ColumnType::Int) => 10,
            Some(ColumnType::BigInt) if self.kind == Kind::Int => 19,
            Some(ColumnType::BigInt) => 20,
            _ if self.truth => 1,
            _ => 20,
        }
    }

    /// How long the text of a value may be.
    pub fn chars(&self) -> u32 {
        let fraction = if self.scale > 0 {
            1 + self.scale as u32
        } else {
            0
        };
        match self.kind {
            Kind::Int if self.truth => 1,
            Kind::Int => self.digits() + 1,
            Kind::Uint => self.digits(),
            Kind::Decimal => self.length + 1 + (self.scale > 0) as u32,
            Kind::Float => 23,
            Kind::Datetime => 19 + fraction,
            Kind::Date => 10,
            Kind::Time => 10 + fraction,
            Kind::Json => u32::MAX / 4,
            _ => self.length,
        }
    }

    /// The type of a column for an integer.
    pub fn integer_width(&self) -> ColumnType {
        self.width.unwrap_or(match self.digits() {
            ..=10 => ColumnType::Int,
            11 if self.kind == Kind::Uint => ColumnType::Int,
            _ => ColumnType::BigInt,
        })
    }

    pub fn is_null(&self) -> bool {
        self.kind == Kind::Null
    }

    /// A date, or a date with a time.
    pub fn is_time(&self) -> bool {
        matches!(self.kind, Kind::Datetime | Kind::Date)
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, Kind::String | Kind::Bytes)
    }

    /// A YEAR, whose text has four digits.
    pub fn is_year(&self) -> bool {
        self.is_integer() && self.width == Some(ColumnType::Year)
    }

    /// An ENUM or SET, which act as text or as numbers.
    pub fn is_list(&self) -> bool {
        matches!(self.kind, Kind::Enum | Kind::Set)
    }

    pub fn is_integer(&self) -> bool {
        matches!(self.kind, Kind::Int | Kind::Uint)
    }

    pub fn is_number(&self) -> bool {
        self.is_integer() || matches!(self.kind, Kind::Decimal | Kind::Float)
    }

    /// Whether its values have a collation.
    pub fn compares_as_text(&self) -> bool {
        self.kind == Kind::String || self.is_list()
    }

    /// The type of what yields either `self` or `b`, such as COALESCE or CASE.
    pub fn merge(mut self, mut b: Type) -> Type {
        if self.is_null() {
            return b.nullable();
        }
        if b.is_null() {
            return self.nullable();
        }
        for t in [&mut self, &mut b] {
            if t.is_list() {
                t.kind = Kind::String;
            }
        }
        let a = self;
        let (collation, firm, _) = mixed(&a, &b);
        let mut r = Type {
            kind: a.kind,
            scale: a.scale.max(b.scale),
            length: a.length.max(b.length),
            not_null: a.not_null && b.not_null,
            collation,
            firm,
            short: a.short && b.short,
            document: a.document.min(b.document),
            truth: a.truth && b.truth,
            ..Type::default()
        };
        let bit = Some(ColumnType::Bit);
        let big = Some(ColumnType::BigInt);
        if a.width == b.width {
            r.width = a.width;
        } else if a.kind == b.kind
            && a.is_integer()
            && (a.width.is_some() && b.width.is_some() || a.width == big || b.width == big)
            && a.width != bit
            && b.width != bit
        {
            let place = |t: &Type| INTEGERS.iter().position(|&w| w == t.integer_width());
            r.width = place(&a).max(place(&b)).map(|i| INTEGERS[i]);
        }
        if a.kind == Kind::Float || b.kind == Kind::Float {
            r.scale = fixed_scale(&a, &b);
        }
        if a.is_integer() && b.is_integer() {
            r.length = a.digits().max(b.digits());
        }
        if a.kind == b.kind {
            return r;
        }
        let either = |f: fn(&Type) -> bool| f(&a) || f(&b);
        if either(|t| t.kind == Kind::Json) {
            (r.kind, r.length) = (Kind::String, u16::MAX as u32);
        } else if a.is_integer() && b.is_integer() {
            r.kind = Kind::Decimal; // holds both signed and unsigned values
        } else if [&a, &b].iter().all(|t| t.is_time() || t.kind == Kind::Time) {
            r.kind = Kind::Datetime;
        } else if either(|t| t.kind == Kind::Bytes) {
            (r.kind, r.length) = (Kind::Bytes, a.chars().max(b.chars()));
        } else if either(|t| t.kind == Kind::String || t.is_time() || t.kind == Kind::Time) {
            (r.kind, r.length) = (Kind::String, a.chars().max(b.chars()));
        } else if either(|t| t.kind == Kind::Float) {
            r.kind = Kind::Float;
            // A FLOAT stays one with smaller integers, and with what may be larger behind it.
            let wide = Some(ColumnType::BigInt);
            let keeps = |t: &Type| t.is_integer() && t.width != Some(ColumnType::Int);
            r.short = a.short && (b.short || keeps(&b))
                || b.short && keeps(&a) && a.width.is_some() && a.width != wide;
        } else {
            r.kind = Kind::Decimal;
            let before = |t: &Type| match t.kind {
                Kind::Decimal => t.length.saturating_sub(t.scale as u32),
                _ => t.digits(),
            };
            r.length = before(&a).max(before(&b)) + r.scale as u32;
        }
        r
    }

    /// What `value::coerce` needs of it, as a constant argument of a function.
    pub fn packed(&self) -> i64 {
        self.kind as i64 | (self.scale as i64) << 8 | (self.collation as i64) << 16
    }

    /// The reverse of `packed`.
    pub fn unpacked(n: u64) -> Type {
        Type {
            kind: Kind::from_number(n as u8).unwrap_or_default(),
            scale: (n >> 8) as u8,
            collation: Collation::from_number((n >> 16) as u8).unwrap_or_default(),
            ..Type::default()
        }
    }
}

/// The collation for a result of or a comparison between two values. The last result is false if
/// they disagree with the same right.
pub fn mixed(a: &Type, b: &Type) -> (Collation, Firm, bool) {
    if !b.compares_as_text() || a.compares_as_text() && a.firm > b.firm {
        (a.collation, a.firm, true)
    } else if !a.compares_as_text() || b.firm > a.firm {
        (b.collation, b.firm, true)
    } else if a.collation == b.collation || a.collation.by_code() && !b.collation.by_code() {
        (a.collation, a.firm, true)
    } else if b.collation.by_code() && !a.collation.by_code() {
        (b.collation, b.firm, true)
    } else if a.firm == Firm::Pliable {
        let c = if a.collation as u8 > b.collation as u8 {
            a.collation
        } else {
            b.collation
        };
        (c, Firm::Pliable, true)
    } else {
        (a.collation, a.firm, false)
    }
}

/// How many decimals a FLOAT or DOUBLE computed from both always has. That is only the case for
/// columns like FLOAT(7,2), and what is computed from them.
pub fn fixed_scale(a: &Type, b: &Type) -> u8 {
    for t in [a, b] {
        let exact = t.is_integer() || t.kind == Kind::Decimal;
        if !exact && (t.kind != Kind::Float || t.scale == 0) {
            return 0;
        }
    }
    a.scale.max(b.scale)
}

/// The type of a op b for one of + - * / %.
pub fn arithmetic(op: u8, mut a: Type, mut b: Type) -> Type {
    let not_null = a.not_null && b.not_null && op != b'/' && op != b'%';
    for t in [&mut a, &mut b] {
        let whole = if t.kind == Kind::Time { 7 } else { 14 };
        match t.kind {
            Kind::Datetime | Kind::Date | Kind::Time => {
                let base = Type {
                    not_null: t.not_null,
                    ..Type::default()
                };
                *t = if t.scale > 0 {
                    Type {
                        kind: Kind::Decimal,
                        scale: t.scale,
                        length: whole + t.scale as u32,
                        ..base
                    }
                } else {
                    Type {
                        kind: Kind::Int,
                        ..base
                    }
                };
            }
            Kind::Null | Kind::Int | Kind::Uint | Kind::Decimal | Kind::Float => {}
            _ => t.kind = Kind::Float,
        }
    }
    let mut r = Type {
        not_null,
        ..Type::default()
    };
    let floating = |t: &Type| matches!(t.kind, Kind::Null | Kind::Float);
    if floating(&a) || floating(&b) {
        r.kind = Kind::Float;
        r.scale = fixed_scale(&a, &b);
        if op == b'/' && r.scale > 0 {
            r.scale = (r.scale + 4).min(decimal::MAX_SCALE);
        }
        return r;
    }
    if a.is_integer() && b.is_integer() && op != b'/' {
        r.kind = if op == b'%' {
            a.kind
        } else if a.kind == Kind::Uint || b.kind == Kind::Uint {
            Kind::Uint
        } else {
            Kind::Int
        };
        let (x, y) = (a.digits(), b.digits());
        r.length = match op {
            b'*' => (x + y).min(20),
            b'%' => x.max(y),
            _ => (x.max(y) + 1).min(20),
        };
        return r;
    }
    let digits = |t: &mut Type| {
        if t.is_integer() {
            t.scale = 0;
            t.digits()
        } else {
            t.length
        }
    };
    let (x, y) = (digits(&mut a), digits(&mut b));
    let most = decimal::MAX_SCALE;
    r.kind = Kind::Decimal;
    (r.scale, r.length) = match op {
        b'*' => ((a.scale + b.scale).min(most), x + y),
        b'/' => ((a.scale + 4).min(most), x + b.scale as u32 + 4),
        _ => {
            let s = a.scale.max(b.scale);
            let whole = (x.saturating_sub(a.scale as u32)).max(y.saturating_sub(b.scale as u32));
            (s, whole + s as u32 + 1)
        }
    };
    r.length = r.length.min(decimal::MAX_DIGITS as u32);
    r
}
