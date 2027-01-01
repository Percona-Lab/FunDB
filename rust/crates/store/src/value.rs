//! SQL values.

use crate::arena::Arena;
use crate::json::Doc;
use crate::{address, datetime, decimal};
use fundb_collate::Collation;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::io::Write;

/// The type of a value while a statement runs. The numbers are stored in definitions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Null = 0,
    /// Signed 64-bit integer.
    Int = 1,
    /// Unsigned 64-bit integer.
    Uint = 2,
    /// UTF-8 text. The scale is its collation.
    String = 3,
    /// Exact number, see `decimal.rs`. The scale is how many digits follow the point.
    Decimal = 4,
    /// 64-bit floating point. The scale is 1 for a value of a FLOAT column.
    Float = 5,
    /// Date and time, see `datetime.rs`. The scale is that of the seconds.
    Datetime = 6,
    /// A date in the format of `Datetime`.
    Date = 7,
    /// Binary string, compared byte by byte. The scale is 1 for a literal like x'41', which is
    /// also a number.
    Bytes = 8,
    /// Span of time in microseconds. The scale is that of the seconds.
    Time = 9,
    /// Member of a list: its number from 1 in `n`, its text in `s`. 0 is the invalid value ''.
    Enum = 10,
    /// Members of a list: a bit for each in `n`, their texts in `s`.
    Set = 11,
    /// Document in MySQL's normal form.
    Json = 12,
    /// These have the bytes by which they are ordered in `s`, see `address.rs`.
    Uuid = 13,
    Inet6 = 14,
    Inet4 = 15,
}

impl Kind {
    pub const ALL: [Kind; 16] = {
        use Kind::*;
        [
            Null, Int, Uint, String, Decimal, Float, Datetime, Date, Bytes, Time, Enum, Set, Json,
            Uuid, Inet6, Inet4,
        ]
    };

    pub fn from_number(n: u8) -> Option<Kind> {
        Self::ALL.get(n as usize).copied()
    }
}

/// A single SQL value. Its text belongs to a row, a definition or an arena. Equal values of one
/// column are equal with `==`, texts only if they are the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Value<'a> {
    pub kind: Kind,
    /// See `Kind`.
    pub scale: u8,
    /// A number for the type that front ends may use. The engine only keeps it.
    pub typ: u32,
    /// Int, Uint, Decimal and Time (two's complement), Float (bits), Datetime and Date (packed).
    pub n: u64,
    /// Text or bytes. Of a Decimal that does not fit `n`: the unscaled number.
    pub s: &'a [u8],
}

const _: () = assert!(size_of::<Value>() == 32);

impl<'a> Value<'a> {
    pub const NULL: Value<'static> = Value {
        kind: Kind::Null,
        scale: 0,
        typ: 0,
        n: 0,
        s: &[],
    };

    #[inline]
    pub const fn number_of(kind: Kind, scale: u8, n: u64) -> Self {
        Value {
            kind,
            scale,
            typ: 0,
            n,
            s: &[],
        }
    }

    #[inline]
    pub const fn text_of(kind: Kind, s: &'a [u8]) -> Self {
        Value {
            kind,
            scale: 0,
            typ: 0,
            n: 0,
            s,
        }
    }

    #[inline]
    pub const fn int(i: i64) -> Self {
        Self::number_of(Kind::Int, 0, i as u64)
    }

    #[inline]
    pub const fn uint(u: u64) -> Self {
        Self::number_of(Kind::Uint, 0, u)
    }

    #[inline]
    pub const fn float(f: f64) -> Self {
        Self::number_of(Kind::Float, 0, f.to_bits())
    }

    /// The value that a FLOAT or DOUBLE column has for `f`.
    pub fn float_of_column(f: f64, single: bool) -> Self {
        let f = if single { f as f32 as f64 } else { f };
        Self::number_of(Kind::Float, single as u8, (f + 0.0).to_bits()) // no negative zero
    }

    #[inline]
    pub const fn string(s: &'a [u8]) -> Self {
        Self::text_of(Kind::String, s)
    }

    #[inline]
    pub const fn bytes(s: &'a [u8]) -> Self {
        Self::text_of(Kind::Bytes, s)
    }

    /// The same text with another collation.
    #[inline]
    pub const fn collated(mut self, c: Collation) -> Self {
        self.scale = c as u8;
        self
    }

    /// How a String is compared.
    #[inline]
    pub fn collation(&self) -> Collation {
        Collation::from_number(self.scale).unwrap_or_default()
    }

    #[inline]
    pub fn is_null(&self) -> bool {
        self.kind == Kind::Null
    }

    pub fn is_integer(&self) -> bool {
        matches!(self.kind, Kind::Int | Kind::Uint)
    }

    /// Whether it is a string of characters or of bytes.
    pub fn is_text(&self) -> bool {
        matches!(self.kind, Kind::String | Kind::Bytes)
    }

    pub fn is_time(&self) -> bool {
        matches!(self.kind, Kind::Datetime | Kind::Date)
    }

    pub fn is_address(&self) -> bool {
        matches!(self.kind, Kind::Uuid | Kind::Inet6 | Kind::Inet4)
    }

    #[inline]
    pub fn as_int(&self) -> i64 {
        self.n as i64
    }

    fn negative(&self) -> bool {
        self.kind == Kind::Int && self.as_int() < 0
    }

    /// Appends the value as text.
    pub fn write_text(&self, out: &mut Vec<u8>) {
        match self.kind {
            Kind::Null => out.extend_from_slice(b"NULL"),
            Kind::Int => {
                if self.as_int() < 0 {
                    out.push(b'-');
                }
                datetime::write_digits(out, self.as_int().unsigned_abs(), 1);
            }
            Kind::Uint => datetime::write_digits(out, self.n, 1),
            Kind::String | Kind::Bytes | Kind::Enum | Kind::Set => out.extend_from_slice(self.s),
            Kind::Json => Doc(self.s).write(out),
            Kind::Decimal => decimal::write_text(self, out),
            // A FLOAT as MySQL shows it.
            Kind::Float if self.scale == 1 => write_float(rounded(f64::from_bits(self.n), 6), out),
            Kind::Float => write_float(f64::from_bits(self.n), out),
            Kind::Time => datetime::write_clock(self, out),
            Kind::Datetime | Kind::Date => datetime::write_datetime(self, out),
            // Writing to a vector does not fail.
            Kind::Uuid | Kind::Inet6 | Kind::Inet4 => {
                address::write_text(self, out).unwrap_or_default()
            }
        }
    }

    /// The value as text, which is only copied if it is none.
    pub fn text<'b>(&self, arena: &'b Arena) -> &'b [u8]
    where
        'a: 'b,
    {
        if matches!(
            self.kind,
            Kind::String | Kind::Bytes | Kind::Enum | Kind::Set
        ) {
            return self.s;
        }
        arena.written(|out| self.write_text(out))
    }

    /// The text of a Float with as many digits as fit into `width` characters.
    pub fn float_text(&self, width: usize) -> Vec<u8> {
        let mut s = vec![];
        self.write_text(&mut s);
        if !f64::from_bits(self.n).is_finite() {
            return s;
        }
        let f = numeric_prefix(&s);
        let mut digits = 17;
        while s.len() > width && digits > 0 {
            let g = rounded(f, digits);
            let mut t = vec![];
            write_float(g, &mut t);
            if t.len() <= width {
                return t;
            }
            t.clear();
            write_scientific(g, &mut t);
            if t.len() <= width {
                return t;
            }
            digits -= 1;
        }
        s
    }

    /// A number as a floating point value. Text counts as its longest numeric prefix, as in
    /// MySQL.
    pub fn as_float(&self) -> f64 {
        match self.kind {
            Kind::Int => self.as_int() as f64,
            Kind::Uint | Kind::Enum | Kind::Set => self.n as f64,
            Kind::Time => datetime::clock_number(self).as_float(),
            Kind::Float => f64::from_bits(self.n),
            Kind::Decimal => decimal::to_float(self),
            Kind::String => numeric_prefix(self.s),
            Kind::Json => Doc(self.s).as_float(),
            Kind::Bytes if self.scale == 1 => self.as_number() as f64,
            Kind::Bytes => numeric_prefix(self.s),
            _ => 0.0,
        }
    }

    /// Bytes as an unsigned integer, the first one being the highest.
    pub fn as_number(&self) -> u64 {
        self.s.iter().fold(0, |n, &b| n << 8 | b as u64)
    }

    /// A copy that owns its text.
    pub fn to_owned(&self) -> OwnedValue {
        OwnedValue {
            kind: self.kind,
            scale: self.scale,
            typ: self.typ,
            n: self.n,
            s: self.s.into(),
        }
    }

    /// The same value with its text in an arena.
    pub fn copied_to<'b>(&self, arena: &'b Arena) -> Result<Value<'b>, crate::Error> {
        let s: &[u8] = if self.s.is_empty() {
            &[]
        } else {
            arena.copy(self.s)?
        };
        Ok(Value {
            kind: self.kind,
            scale: self.scale,
            typ: self.typ,
            n: self.n,
            s,
        })
    }
}

impl std::fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let mut s = vec![];
        self.write_text(&mut s);
        write!(
            f,
            "{:?}({}, {:?})",
            self.kind,
            self.scale,
            String::from_utf8_lossy(&s)
        )
    }
}

/// Orders two integer values, whatever their signedness.
#[inline]
pub fn compare_int(a: &Value, b: &Value) -> Ordering {
    match (a.negative(), b.negative()) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a.n.cmp(&b.n), // negative ones are in the same order as unsigned numbers
    }
}

/// A value that owns its text, as definitions and plans have them.
#[derive(Clone, PartialEq, Eq, Hash, Default, Debug)]
pub struct OwnedValue {
    pub kind: Kind,
    pub scale: u8,
    pub typ: u32,
    pub n: u64,
    pub s: Box<[u8]>,
}

impl OwnedValue {
    #[inline]
    pub fn get(&self) -> Value<'_> {
        Value {
            kind: self.kind,
            scale: self.scale,
            typ: self.typ,
            n: self.n,
            s: &self.s,
        }
    }
}

/// How definitions have values. Bytes that are not text are in `b`. A Decimal that does not fit
/// `n` has its digits as text.
#[derive(Serialize, Deserialize)]
struct StoredValue {
    k: u8,
    #[serde(default, skip_serializing_if = "crate::catalog::is_default")]
    d: u8,
    #[serde(default, skip_serializing_if = "crate::catalog::is_default")]
    t: u32,
    #[serde(default, skip_serializing_if = "crate::catalog::is_default")]
    n: u64,
    #[serde(default, skip_serializing_if = "crate::catalog::is_default")]
    s: String,
    #[serde(default, skip_serializing_if = "crate::catalog::is_default")]
    b: crate::catalog::Base64,
}

impl Serialize for OwnedValue {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let (s, b) = match std::str::from_utf8(&self.s) {
            _ if self.kind == Kind::Decimal && !self.s.is_empty() => {
                (decimal::unscaled(&self.get()).to_string(), vec![])
            }
            Ok(s) => (s.to_string(), vec![]),
            Err(_) => (String::new(), self.s.to_vec()),
        };
        let b = crate::catalog::Base64(b);
        StoredValue {
            k: self.kind as u8,
            d: self.scale,
            t: self.typ,
            n: self.n,
            s,
            b,
        }
        .serialize(to)
    }
}

impl<'de> Deserialize<'de> for OwnedValue {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let v = StoredValue::deserialize(from)?;
        let kind = Kind::from_number(v.k)
            .ok_or_else(|| serde::de::Error::custom("unknown kind of a value"))?;
        if kind == Kind::Decimal && !v.s.is_empty() {
            let arena = Arena::new(0);
            let n = decimal::parse(v.s.as_bytes(), &arena)
                .ok_or_else(|| serde::de::Error::custom("no number"))?;
            return Ok(OwnedValue {
                scale: v.d,
                typ: v.t,
                ..n.to_owned()
            });
        }
        let s = if v.b.0.is_empty() {
            v.s.into_bytes()
        } else {
            v.b.0
        };
        Ok(OwnedValue {
            kind,
            scale: v.d,
            typ: v.t,
            n: v.n,
            s: s.into(),
        })
    }
}

/// `f` with so many digits.
fn rounded(f: f64, digits: usize) -> f64 {
    format!("{f:.*e}", digits - 1).parse().unwrap_or(f)
}

/// Appends the shortest text that is read as this number, without an exponent.
pub(crate) fn write_positional(f: f64, out: &mut Vec<u8>) {
    let (digits, exponent) = shortest(f, out);
    let point = digits.len() as i32 + exponent; // the digits before the point
    if point <= 0 {
        out.extend_from_slice(b"0.");
        out.resize(out.len() + (-point) as usize, b'0');
        out.extend_from_slice(digits.as_bytes());
    } else if exponent >= 0 {
        out.extend_from_slice(digits.as_bytes());
        out.resize(out.len() + exponent as usize, b'0');
    } else {
        let (whole, rest) = digits.split_at(point as usize);
        out.extend_from_slice(whole.as_bytes());
        out.push(b'.');
        out.extend_from_slice(rest.as_bytes());
    }
}

/// Appends the same with an exponent.
fn write_scientific(f: f64, out: &mut Vec<u8>) {
    let (digits, exponent) = shortest(f, out);
    let (first, rest) = digits.split_at(1);
    out.extend_from_slice(first.as_bytes());
    if !rest.is_empty() {
        out.push(b'.');
        out.extend_from_slice(rest.as_bytes());
    }
    let _ = write!(out, "e{}", exponent + rest.len() as i32);
}

/// Appends the sign of a finite number and returns its digits and by which power of ten they
/// are to be multiplied. The standard library chooses the other one of two equally near numbers
/// than MySQL and Go.
fn shortest(f: f64, out: &mut Vec<u8>) -> (String, i32) {
    if f.is_sign_negative() {
        out.push(b'-');
    }
    let mut buf = ryu::Buffer::new();
    let text = buf.format_finite(f.abs());
    let (number, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let (whole, rest) = number.split_once('.').unwrap_or((number, ""));
    let rest = rest.trim_end_matches('0');
    let exponent = exponent.parse().unwrap_or(0) - rest.len() as i32;
    let all = format!("{whole}{rest}");
    let all = all.trim_start_matches('0');
    let digits = all.trim_end_matches('0');
    if digits.is_empty() {
        ("0".into(), 0)
    } else {
        (digits.into(), exponent + (all.len() - digits.len()) as i32)
    }
}

/// Appends a number as MySQL shows it.
fn write_float(f: f64, out: &mut Vec<u8>) {
    let a = f.abs();
    if f.is_nan() {
        out.extend_from_slice(b"NaN");
    } else if f.is_infinite() {
        out.extend_from_slice(if f > 0.0 { b"+Inf" } else { b"-Inf" });
    } else if a != 0.0 && !(1e-15..1e15).contains(&a) {
        write_scientific(f, out);
    } else {
        write_positional(f, out);
    }
}

/// The number that a text begins with, or 0.
pub fn numeric_prefix(s: &[u8]) -> f64 {
    let start = s
        .iter()
        .position(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(s.len());
    let s = &s[start..];
    let (mut end, mut digits, mut point, mut i) = (0, false, false, 0);
    while i < s.len() {
        match s[i] {
            b'0'..=b'9' => (digits, end) = (true, i + 1),
            b'+' | b'-' if i == 0 => {}
            b'.' if !point => point = true,
            b'e' | b'E' if digits => {
                let mut j = i + 1;
                if matches!(s.get(j), Some(b'+' | b'-')) {
                    j += 1;
                }
                while matches!(s.get(j), Some(b'0'..=b'9')) {
                    (j, end) = (j + 1, j + 1);
                }
                break;
            }
            _ => break,
        }
        i += 1;
    }
    std::str::from_utf8(&s[..end])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0)
}

/// Takes spaces of any kind away from both ends.
pub(crate) fn trim(mut s: &[u8]) -> &[u8] {
    let space = |c: u32| char::from_u32(c).is_some_and(char::is_whitespace);
    while let Some((c, n)) = fundb_collate::decode_char(s)
        && space(c)
    {
        s = &s[n..];
    }
    while let Some(at) = s.iter().rposition(|b| b & 0xc0 != 0x80)
        && let Some((c, n)) = fundb_collate::decode_char(&s[at..])
        && at + n == s.len()
        && space(c)
    {
        s = &s[..at];
    }
    s
}
