//! Conversions of values to the types of columns, where they are stored or looked up.

use crate::error::{code, error};
use crate::front::{Cx, Front};
use crate::functions::to_utc;
use crate::types::Type;
use crate::value::{
    self, bits, date_digits, in_warning, number_in, parse_float, printable, round_decimal,
    to_decimal, to_number, trim, truth,
};
use fundb_engine::{Error, Result};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::json::{TOO_DEEP, parse};
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use jiff::tz::TimeZone;
use std::cmp::Ordering;

const DAY: i64 = 86_400;
const SECOND: i64 = 1_000_000;

/// The last second of a TIMESTAMP, in 2038.
const LAST_TIMESTAMP: i64 = i32::MAX as i64;

fn out_of_range(c: &Column, row: u64) -> Error {
    error(
        code::COLUMN_RANGE,
        format!("Out of range value for column '{}' at row {row}", c.name),
    )
}

fn truncated(c: &Column, row: u64) -> Error {
    error(
        code::DATA_TRUNCATED,
        format!("Data truncated for column '{}' at row {row}", c.name),
    )
}

fn too_long(c: &Column, row: u64) -> Error {
    error(
        code::TOO_LONG,
        format!("Data too long for column '{}' at row {row}", c.name),
    )
}

pub fn bad_null(c: &Column) -> Error {
    error(
        code::BAD_NULL,
        format!("Column '{}' cannot be null", c.name),
    )
}

/// What MySQL calls a wrong value of a column of dates or times.
fn time_word(c: &Column) -> &'static str {
    match c.kind {
        ColumnType::Date => "date",
        _ => "datetime",
    }
}

fn incorrect(what: &str, c: &Column, v: &Value, row: u64) -> Error {
    let mut text = vec![];
    let mut shown = *v;
    if v.kind == Kind::Datetime && what == "datetime" {
        shown.scale = c.scale;
    }
    v.write_text(&mut text);
    if what == "integer" && starts_number(&text) {
        return truncated(c, row);
    }
    let code = if c.kind.is_time() {
        code::TRUNCATED_WRONG
    } else {
        code::WRONG_FOR_FIELD
    };
    let text = in_warning(&shown);
    error(
        code,
        format!(
            "Incorrect {what} value: '{text}' for column '{}' at row {row}",
            c.name
        ),
    )
}

fn starts_number(s: &[u8]) -> bool {
    let sign = |c: &&u8| matches!(c, b'+' | b'-' | b'.' | b' ' | b'\t');
    s.iter().find(|c| !sign(c)).is_some_and(u8::is_ascii_digit)
}

/// The largest value of an integer column.
pub fn largest(c: &Column) -> u64 {
    let bits = match c.kind {
        ColumnType::TinyInt => 8,
        ColumnType::SmallInt => 16,
        ColumnType::MediumInt => 24,
        ColumnType::Int => 32,
        ColumnType::Year => return 2155,
        ColumnType::Bit => return u64::MAX >> (64 - c.length.clamp(1, 64)),
        _ => 64,
    };
    u64::MAX >> (64 - bits + !c.unsigned as u32)
}

/// Converts a value for a column as strict mode does. `row` is for messages.
pub fn assign<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    if v.is_null() {
        return if c.not_null { Err(bad_null(c)) } else { Ok(*v) };
    }
    let mut v = *v;
    if v.kind == Kind::Json {
        v = crate::document::part_for(c, &v, row, arena)?;
    }
    let cut = matches!(
        c.kind,
        ColumnType::Bit | ColumnType::Year | ColumnType::Enum | ColumnType::Set
    );
    if v.kind == Kind::Float && cut {
        v = Value::float(v.as_float().trunc()); // others are rounded
    }
    match c.kind {
        ColumnType::Char | ColumnType::Varchar | ColumnType::Text => {
            if v.kind == Kind::Float {
                let text = v.float_text(c.length as usize);
                return string(c, arena.copy(&text)?, row, arena);
            }
            string(c, v.text(arena), row, arena)
        }
        ColumnType::Decimal => exact(c, &v, row, arena),
        ColumnType::Date | ColumnType::Datetime | ColumnType::Timestamp => time(c, &v, row),
        ColumnType::Float | ColumnType::Double => float(c, &v, row),
        ColumnType::Time => clock(c, &v, row, arena),
        ColumnType::Enum | ColumnType::Set => member(c, &v, row, arena),
        ColumnType::Year => year(c, &v, row, arena),
        ColumnType::Bit => {
            if v.is_text() {
                if v.s.len() > 8 {
                    return Err(too_long(c, row));
                }
                v = Value::uint(v.as_number());
            }
            integer(c, &v, row, arena).map_err(|_| too_long(c, row))
        }
        ColumnType::Json => json(c, &v, arena),
        ColumnType::Vector
        | ColumnType::Geometry
        | ColumnType::Uuid
        | ColumnType::Inet6
        | ColumnType::Inet4 => Err(crate::error::unsupported("columns of this type")),
        _ => integer(c, &v, row, arena),
    }
}

fn json<'a>(c: &Column, v: &Value<'a>, arena: &'a Arena) -> Result<Value<'a>> {
    let wrong = |text: &str, at| {
        let name = &c.name;
        let text =
            format!("Invalid JSON text: \"{text}\" at position {at} in value for column '{name}'.");
        error(code::INVALID_JSON, text)
    };
    match v.kind {
        Kind::Json => Ok(*v),
        Kind::String | Kind::Enum | Kind::Set => crate::functions::made_json(arena, |b| {
            parse(v.s, b).map_err(|e| match e.text {
                TOO_DEEP => error(3157, TOO_DEEP),
                text => wrong(text, e.at),
            })
        }),
        Kind::Bytes => Err(crate::functions::from_bytes()),
        _ => Err(wrong("not a JSON text, may need CAST", 0)),
    }
}

fn integer<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    let mut v = *v;
    if v.scale > 0 && v.kind == Kind::Time {
        let half = SECOND / 2 * v.as_int().signum();
        v = datetime::time_value(v.as_int() + half, 0);
    } else if v.scale > 0 && v.kind == Kind::Datetime {
        v = datetime::parse_exact_datetime(v.text(arena), 0).unwrap_or(v);
    }
    if v.kind == Kind::Float {
        v = Value::float(v.as_float().round_ties_even()); // 2.5e0 is 2, but 2.5 is 3
    }
    if !v.is_integer() {
        let Some(d) = exact_number(&v, arena) else {
            return Err(if too_large(&v) {
                out_of_range(c, row)
            } else {
                incorrect("integer", c, &v, row)
            });
        };
        let n = decimal::unscaled(&decimal::rescale(&d, 0, arena)); // fractions are rounded
        v = value::of_whole(&n).ok_or_else(|| out_of_range(c, row))?;
    }
    let most = largest(c);
    if v.kind == Kind::Int && v.as_int() < 0 {
        if c.unsigned || v.as_int() < -(most as i64) - 1 {
            return Err(out_of_range(c, row));
        }
        return Ok(Value::int(v.as_int()));
    }
    if v.n > most {
        return Err(out_of_range(c, row));
    }
    Ok(if c.unsigned || c.kind == ColumnType::Bit {
        Value::uint(v.n)
    } else {
        Value::int(v.as_int())
    })
}

/// Converts numbers, and texts that are entirely a number.
fn exact_number<'a>(v: &Value<'a>, arena: &'a Arena) -> Option<Value<'a>> {
    let mut v = *v;
    if !v.is_text() || v.kind == Kind::Bytes && v.scale == 1 {
        v = to_number(&v, arena);
    }
    if v.is_text() {
        if let Some(d) = decimal::parse(v.s, arena) {
            return Some(d);
        }
        v = Value::float(parse_float(v.s)?);
    }
    decimal::from_number(&v, arena)
}

/// Whether it is a number that no DECIMAL can hold.
fn too_large(v: &Value) -> bool {
    let mut s = vec![];
    v.write_text(&mut s);
    parse_float(&s).is_some_and(|f| f.abs() > 1e65)
}

fn float<'a>(c: &Column, v: &Value<'a>, row: u64) -> Result<Value<'a>> {
    let mut f = v.as_float();
    if v.is_time() {
        f = to_number(v, &Arena::new(1024)).as_float();
    } else if v.is_text() && !(v.kind == Kind::Bytes && v.scale == 1) {
        f = parse_float(v.s).ok_or_else(|| {
            let name = c.kind.name().to_uppercase();
            incorrect(&name, c, v, row)
        })?;
    }
    if c.length > 0 {
        let unit = 10f64.powi(c.scale as i32); // FLOAT(M,D)
        let r = (f * unit).round_ties_even() / unit;
        if r.is_finite() {
            f = r;
        }
        if f.abs() >= 10f64.powi(c.length as i32 - c.scale as i32) {
            return Err(out_of_range(c, row));
        }
    }
    let d = Value::float_of_column(f, c.kind == ColumnType::Float);
    if !d.as_float().is_finite() || c.unsigned && f < 0.0 {
        return Err(out_of_range(c, row));
    }
    Ok(d)
}

fn exact<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    let Some(d) = exact_number(v, arena) else {
        return Err(if too_large(v) {
            out_of_range(c, row)
        } else {
            incorrect("decimal", c, v, row)
        });
    };
    let d = decimal::rescale(&d, c.scale, arena);
    let small = d.s.is_empty() && c.length >= 19;
    let negative = c.unsigned && decimal::unscaled(&d).is_negative();
    if negative || !small && decimal::digits(&d) > c.length as usize {
        return Err(out_of_range(c, row));
    }
    Ok(d)
}

fn time<'a>(c: &Column, v: &Value<'a>, row: u64) -> Result<Value<'a>> {
    let mut d = Some(*v).filter(Value::is_time);
    if d.is_none_or(|d| d.scale > c.scale) {
        d = datetime::parse_exact_datetime(&date_digits(v), c.scale);
    }
    if c.kind == ColumnType::Date {
        return match d {
            Some(d) => Ok(datetime::to_date(&d)),
            None => Err(incorrect("date", c, v, row)),
        };
    }
    if let Some(t) = d
        && c.kind == ColumnType::Timestamp
        && !datetime::is_zero_date(&t)
    {
        let s = datetime::to_micros(&t).div_euclid(SECOND);
        if !datetime::is_real_date(&t) || s <= -DAY || s > u32::MAX as i64 + DAY {
            d = None;
        }
    }
    let mut d = d.ok_or_else(|| incorrect("datetime", c, v, row))?;
    (d.kind, d.scale) = (Kind::Datetime, c.scale);
    Ok(d)
}

fn clock<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    let v = match v.kind {
        Kind::Time if v.scale == c.scale => return Ok(*v),
        Kind::Time => *v,
        Kind::Date | Kind::Datetime => datetime::time_of_day(v),
        _ => {
            let mut text = v.text(arena);
            if v.kind == Kind::Float
                && let Some(d) = to_decimal(v, arena)
            {
                text = d.text(arena);
            }
            return match datetime::parse_clock(text, c.scale) {
                Some((t, true)) => Ok(t),
                _ => Err(error(
                    code::TRUNCATED_WRONG,
                    format!(
                        "Incorrect time value: '{}' for column '{}' at row {row}",
                        printable(text),
                        c.name
                    ),
                )),
            };
        }
    };
    let unit = 10i64.pow(6 - c.scale.min(6) as u32);
    let n = v.as_int();
    let n = (n.abs() + unit / 2) / unit * unit * n.signum();
    Ok(datetime::time_value(n, c.scale))
}

fn year<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    if v.is_time() {
        return Ok(Value::uint(datetime::fields(v)[0] as u64));
    }
    let d = exact_number(v, arena).ok_or_else(|| incorrect("integer", c, v, row))?;
    let n = decimal::unscaled(&decimal::rescale(&d, 0, arena));
    let y = value::of_whole(&n).ok_or_else(|| out_of_range(c, row))?;
    let y = match y.as_int() {
        0 if v.is_text() && trim(v.s).len() < 4 => 2000,
        0 => 0,
        y @ 1..70 => y + 2000,
        y @ 70..100 => y + 1900,
        y @ 1901..=2155 => y,
        _ => return Err(out_of_range(c, row)),
    };
    Ok(Value::uint(y as u64))
}

/// The value with this number of an ENUM or SET, with its text in the arena.
fn member_of<'a>(c: &Column, n: u64, arena: &'a Arena) -> Result<Value<'a>> {
    if c.kind == ColumnType::Enum {
        return Ok(c.member(n).copied_to(arena)?);
    }
    let mut text = vec![];
    c.members_text(n, &mut text);
    let v = Value {
        n,
        ..Value::text_of(Kind::Set, &text)
    };
    Ok(v.copied_to(arena)?)
}

/// Finds a value among the members of an ENUM or SET column.
fn member<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    let find = |s: &[u8]| {
        let s = fundb_collate::trim_spaces(s);
        let same =
            |m: &String| m.as_bytes() == s || fundb_collate::equal(m.as_bytes(), s, c.collation.0);
        c.members.iter().position(same)
    };
    let set = c.kind == ColumnType::Set;
    let most = if set {
        u64::MAX >> (64 - c.members.len().clamp(1, 64))
    } else {
        c.members.len() as u64
    };
    if v.is_integer() || matches!(v.kind, Kind::Decimal | Kind::Float) {
        let d = to_decimal(v, arena).ok_or_else(|| truncated(c, row))?;
        let n = value::of_whole(&decimal::unscaled(&round_decimal(&d, 0, false, arena)));
        let n = n.filter(|n| n.kind == Kind::Uint || n.as_int() >= 0);
        return match n {
            Some(n) if n.n <= most && (set || n.n > 0) => member_of(c, n.n, arena),
            _ => Err(truncated(c, row)),
        };
    }
    let s = v.text(arena);
    let number = || std::str::from_utf8(s).ok()?.parse::<u64>().ok();
    if !set {
        if let Some(i) = find(s) {
            return member_of(c, i as u64 + 1, arena);
        }
        return match number() {
            Some(n) if n > 0 && n <= most => member_of(c, n, arena),
            _ => Err(truncated(c, row)),
        };
    }
    if s.is_empty() {
        return member_of(c, 0, arena);
    }
    let mut all = 0;
    for part in s.split(|&b| b == b',') {
        match find(part) {
            Some(i) => all |= 1 << i,
            None => {
                return match number() {
                    Some(n) if n <= most => member_of(c, n, arena),
                    _ => Err(truncated(c, row)),
                };
            }
        }
    }
    member_of(c, all, arena)
}

fn string<'a>(c: &Column, mut s: &'a [u8], row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    let most = c.length as usize;
    if c.binary {
        if c.kind == ColumnType::Char && s.len() < most {
            let padded = arena.zeroed(most)?; // BINARY ends with zero bytes
            padded[..s.len()].copy_from_slice(s);
            s = padded;
        }
        if s.len() > most {
            return Err(too_long(c, row));
        }
        return Ok(Value::bytes(s));
    }
    let text = std::str::from_utf8(s).map_err(|e| {
        let wrong = &s[e.valid_up_to()..];
        let more = if wrong.len() > 6 { "..." } else { "" };
        let shown = printable(&wrong[..wrong.len().min(6)]);
        let name = &c.name;
        let text =
            format!("Incorrect string value: '{shown}{more}' for column '{name}' at row {row}");
        error(code::WRONG_FOR_FIELD, text)
    })?;
    if c.kind == ColumnType::Char {
        s = fundb_collate::trim_spaces(s); // CHAR never returns spaces at the end
    }
    if s.len() > most {
        if c.kind == ColumnType::Text {
            return Err(too_long(c, row));
        }
        let text = &text[..s.len()];
        // Spaces at the end that are too many are cut, anything else fails.
        if let Some((end, _)) = text.char_indices().nth(most) {
            if !fundb_collate::trim_spaces(&s[end..]).is_empty() {
                return Err(too_long(c, row));
            }
            s = &s[..end];
        }
    }
    Ok(Value::string(s).collated(c.collation.0))
}

/// What MySQL stores where a column has no default.
pub fn implicit_default(c: &Column) -> Value<'static> {
    match c.kind {
        ColumnType::Char | ColumnType::Varchar | ColumnType::Text if !c.binary => {
            Value::string(b"").collated(c.collation.0)
        }
        ColumnType::Char | ColumnType::Varchar | ColumnType::Text => Value::bytes(b""),
        ColumnType::Time => datetime::time_value(0, c.scale),
        ColumnType::Decimal => Value::number_of(Kind::Decimal, c.scale, 0),
        ColumnType::Date => Value::number_of(Kind::Date, 0, 0),
        ColumnType::Datetime | ColumnType::Timestamp => {
            Value::number_of(Kind::Datetime, c.scale, 0)
        }
        ColumnType::Float | ColumnType::Double => {
            Value::float_of_column(0.0, c.kind == ColumnType::Float)
        }
        ColumnType::Year | ColumnType::Bit => Value::uint(0),
        _ if c.unsigned => Value::uint(0),
        _ => Value::int(0),
    }
}

/// The same for an expression, also for what depends on the members or the length of a column.
pub fn usual(c: &Column) -> Result<fundb_store::OwnedValue> {
    Ok(default_in(c, &Arena::new(1 << 10))?.to_owned())
}

pub fn default_in<'a>(c: &Column, arena: &'a Arena) -> Result<Value<'a>> {
    match c.kind {
        ColumnType::Enum => member_of(c, 1, arena),
        ColumnType::Set => member_of(c, 0, arena),
        ColumnType::Char if c.binary => Ok(Value::bytes(arena.zeroed(c.length as usize)?)),
        _ => Ok(implicit_default(c)),
    }
}

/// What MySQL stores in place of a value that does not fit.
pub fn nearest<'a>(c: &Column, v: &Value<'a>, arena: &'a Arena) -> Result<Value<'a>> {
    if v.is_null() {
        return default_in(c, arena);
    }
    let text = v.text(arena);
    Ok(match c.kind {
        ColumnType::Date | ColumnType::Datetime | ColumnType::Timestamp => {
            let d = datetime::parse_datetime(text, c.scale);
            match d.map(|d| time(c, &d, 0)) {
                Some(Ok(d)) => d,
                _ => implicit_default(c),
            }
        }
        ColumnType::Time => {
            datetime::parse_clock(text, c.scale).map_or(implicit_default(c), |t| t.0)
        }
        ColumnType::Enum => member_of(c, 0, arena)?,
        ColumnType::Year => {
            let n = if starts_number(text) {
                year(c, &number_in(v, arena), 0, arena).ok()
            } else {
                None
            };
            n.unwrap_or(Value::uint(0))
        }
        ColumnType::Set if v.is_text() => {
            let mut all = 0;
            for part in text.split(|&b| b == b',').filter(|p| !p.is_empty()) {
                if let Ok(m) = member(c, &Value::string(part), 0, arena) {
                    all |= m.n;
                }
            }
            member_of(c, all, arena)?
        }
        ColumnType::Set => {
            let most = u64::MAX >> (64 - c.members.len().clamp(1, 64));
            member_of(c, bits(v, arena) & most, arena)?
        }
        ColumnType::Bit if v.is_text() => Value::uint(largest(c)),
        ColumnType::Char | ColumnType::Varchar | ColumnType::Text => shortened(c, text),
        ColumnType::Float | ColumnType::Double => {
            let mut f = v.as_float();
            if c.unsigned {
                f = f.max(0.0);
            }
            let most = if c.length > 0 {
                let unit = 10f64.powi(c.scale as i32);
                (10f64.powi(c.length as i32) - 1.0) / unit
            } else if c.kind == ColumnType::Float {
                f32::MAX as f64
            } else {
                f64::MAX
            };
            Value::float_of_column(f.clamp(-most, most), c.kind == ColumnType::Float)
        }
        ColumnType::Decimal => {
            let n = numeric(v, arena);
            let negative = n.as_float() < 0.0;
            if negative && c.unsigned {
                return Ok(implicit_default(c));
            }
            match decimal::from_number(&n, arena).map(|d| exact(c, &d, 0, arena)) {
                Some(Ok(d)) => d,
                _ => {
                    let sign = if negative { "-" } else { "" };
                    let nines = "9".repeat(c.length as usize);
                    let n =
                        num_bigint::BigInt::parse_bytes(format!("{sign}{nines}").as_bytes(), 10);
                    value::of_big(&n.unwrap_or_default(), c.scale, arena)
                }
            }
        }
        _ => {
            let n = numeric(v, arena);
            match integer(c, &n, 0, arena) {
                Ok(n) => n,
                Err(_) => {
                    let most = largest(c);
                    let negative = n.as_float() < 0.0;
                    match (c.unsigned || c.kind == ColumnType::Bit, negative) {
                        (true, true) => Value::uint(0),
                        (true, false) => Value::uint(most),
                        (false, true) => Value::int(-(most as i64) - 1),
                        (false, false) => Value::int(most as i64),
                    }
                }
            }
        }
    })
}

/// The number that a value is, or that its text begins with.
fn numeric<'a>(v: &Value<'a>, arena: &'a Arena) -> Value<'a> {
    if v.is_text() && !(v.kind == Kind::Bytes && v.scale == 1) {
        if value::entire(v.s, true) {
            return to_number(v, arena);
        }
        return number_in(v, arena);
    }
    to_number(v, arena)
}

/// The beginning of a text that fits.
fn shortened<'a>(c: &Column, s: &'a [u8]) -> Value<'a> {
    let most = c.length as usize;
    if c.binary {
        return Value::bytes(&s[..s.len().min(most)]);
    }
    let valid = match std::str::from_utf8(s) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&s[..e.valid_up_to()]).unwrap_or(""),
    };
    let end = if c.kind == ColumnType::Text {
        (0..=most.min(valid.len()))
            .rev()
            .find(|&i| valid.is_char_boundary(i))
            .unwrap_or(0)
    } else {
        valid.char_indices().nth(most).map_or(valid.len(), |p| p.0)
    };
    Value::string(&s[..end]).collated(c.collation.0)
}

/// Cuts the digits of a time after the first `scale` ones, which would be rounded otherwise.
pub fn cut_fraction<'a>(v: &Value<'a>, scale: u8, arena: &'a Arena) -> Value<'a> {
    let text = v.text(arena);
    let point = text.iter().position(|&c| c == b'.');
    let Some(point) = point.filter(|&p| p > 0 && text[p - 1].is_ascii_digit()) else {
        return *v;
    };
    let digits = fundb_collate::trim_spaces(&text[point + 1..]);
    if !digits.iter().all(u8::is_ascii_digit) || digits.len() <= scale as usize {
        return *v;
    }
    let end = if scale > 0 {
        point + 1 + scale as usize
    } else {
        point
    };
    let text = &text[..end];
    match v.kind {
        Kind::Time => datetime::parse_clock(text, scale).map_or(*v, |t| t.0),
        Kind::Datetime => datetime::parse_exact_datetime(text, scale).unwrap_or(*v),
        Kind::Decimal | Kind::Float => decimal::parse(text, arena).unwrap_or(*v),
        Kind::String | Kind::Bytes => Value { s: text, ..*v },
        _ => *v,
    }
}

/// Converts a value for a column by the rules of the SQL mode. If `adjust` is set, the nearest
/// valid value is stored instead of failing, with a warning.
pub fn assign_in<'a>(
    cx: &mut Cx,
    c: &Column,
    v: &Value<'a>,
    (row, adjust): (u64, bool),
    arena: &'a Arena,
) -> Result<Value<'a>> {
    let f = cx.front::<Front>()?;
    let m = &f.modes;
    let given = *v;
    let mut v = given;
    if c.kind.is_time() {
        if v.kind == Kind::Time {
            v = value::today(&v, f.now, 6);
        }
        if v.is_text()
            && (!m.no_zero_in_date || m.invalid_dates)
            && let Some((d, rest)) = datetime::parse_loose_datetime(v.s, c.scale, m.invalid_dates)
            && trim(rest).is_empty()
        {
            v = d;
        }
    }
    if m.truncate && (c.kind.is_time() || c.kind == ColumnType::Time) {
        v = cut_fraction(&v, c.scale, arena);
    }
    let outside = |t: &Value| {
        let s = datetime::to_micros(t).div_euclid(SECOND);
        t.is_time() && !datetime::is_zero_date(t) && (s <= 0 || s > LAST_TIMESTAMP)
    };
    let mut out = assign(c, &v, row, arena);
    let stored = c.kind == ColumnType::Timestamp;
    let zone = Some(&f.zone).filter(|z| stored && **z != TimeZone::UTC);
    if let (Some(zone), Ok(t)) = (zone, &out) {
        let (t, known) = to_utc(zone, t);
        if !known && !adjust {
            out = Err(incorrect("datetime", c, &given, row));
        } else if !known {
            let text = format!(
                "Invalid TIMESTAMP value in column '{}' at row {row}",
                c.name
            );
            cx.warn(1299, text);
            return Ok(t);
        } else {
            out = Ok(t);
        }
    }
    if let Ok(t) = &out
        && t.is_time()
        && (c.kind == ColumnType::Timestamp && outside(t)
            || m.no_zero_date && datetime::is_zero_date(t))
    {
        out = Err(incorrect(time_word(c), c, &given, row));
    }
    if c.kind.is_time() && matches!(v.kind, Kind::Decimal | Kind::Float) {
        let n = v.as_float();
        if n.abs() < 1e8 && n.fract() != 0.0 {
            out = Err(incorrect(time_word(c), c, &given, row)); // a fraction of a day
        }
    }
    let e = match out {
        Err(Error::Raised(e)) if adjust => e,
        Ok(d) => {
            let whole = v.is_integer() || v.kind == Kind::Decimal && v.scale <= c.scale;
            if c.kind == ColumnType::Decimal && !whole && !v.is_null() {
                let exact = exact_number(&v, arena);
                if exact.is_some_and(|e| decimal::compare(&e, &d).is_ne()) {
                    let text = format!("Data truncated for column '{}' at row {row}", c.name);
                    cx.warn(code::DATA_TRUNCATED | NOTE, text);
                }
            }
            // Only spaces can have been left out.
            if c.kind == ColumnType::Varchar && !c.binary && v.is_text() && d.s.len() < v.s.len() {
                let text = format!("Data truncated for column '{}' at row {row}", c.name);
                cx.warn(code::DATA_TRUNCATED | NOTE, text);
            }
            return Ok(d);
        }
        out => return out,
    };
    if matches!(e.code, code::UNSUPPORTED | code::INVALID_JSON | 3144 | 3157) {
        return Err(Error::Raised(e));
    }
    let zone = zone.cloned();
    adjusted(cx, c, &v, row, *e)?;
    let mut out = nearest(c, &v, arena)?;
    if let Some(zone) = zone {
        out = to_utc(&zone, &out).0;
    }
    Ok(if c.kind == ColumnType::Timestamp && outside(&out) {
        implicit_default(c)
    } else {
        out
    })
}

/// Warns about a value that was replaced with the nearest one.
fn adjusted(
    cx: &mut Cx,
    c: &Column,
    v: &Value,
    row: u64,
    mut e: fundb_engine::Raised,
) -> Result<()> {
    let strict = cx.front::<Front>()?.modes.strict;
    let mut text = vec![];
    v.write_text(&mut text);
    let text = trim(&text);
    if e.code == code::TOO_LONG {
        e.code = code::DATA_TRUNCATED;
    }
    let mut level = 0;
    if v.is_null() {
    } else if c.kind == ColumnType::Time
        && (v.is_integer() || v.kind == Kind::Decimal || large_minutes(text))
    {
        e.code = code::COLUMN_RANGE;
    } else if c.kind == ColumnType::Decimal
        && e.code == code::WRONG_FOR_FIELD
        && starts_number(text)
    {
        (level, e.code) = (NOTE, code::DATA_TRUNCATED);
    } else if strict {
        // IGNORE only makes the error a warning.
    } else if c.kind.is_time() {
        e.code = code::DATA_TRUNCATED;
        let digits = date_digits(v);
        let loose = match v.is_time() {
            true => Some((*v, &b""[..])),
            false => datetime::parse_loose_datetime(&digits, c.scale, true),
        };
        if let Some((d, rest)) = loose
            && trim(rest).is_empty()
            && !datetime::is_zero_date(&d)
        {
            e.code = code::COLUMN_RANGE;
        }
    } else if c.kind == ColumnType::Time {
        e.code = code::DATA_TRUNCATED;
    }
    let text = match e.code {
        code::DATA_TRUNCATED => format!("Data truncated for column '{}' at row {row}", c.name),
        code::COLUMN_RANGE => format!("Out of range value for column '{}' at row {row}", c.name),
        _ => e.text.into(),
    };
    cx.warn(e.code | level, text);
    Ok(())
}

/// Is added to the number of a warning that is only a note.
pub const NOTE: u32 = 1 << 16;

/// Whether it is digits with one or two colons between them.
fn large_minutes(s: &[u8]) -> bool {
    let s = s.strip_prefix(b"-").unwrap_or(s);
    let parts: Vec<&[u8]> = s.split(|&c| c == b':').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit))
}

/// What becomes of a value that is looked up in an index.
pub enum Fit<'a> {
    /// A value of the column, and how it compares with the original.
    Value(Value<'a>, Ordering),
    /// No value of the column is in this direction of it: all are less or greater.
    Beyond(Ordering),
    /// The order of the index says nothing about it.
    Unknown,
}

/// Converts a value for a lookup in an index on a column. The result says whether the value of the
/// column is less than, equal to or greater than the one that is looked up.
pub fn fit<'a>(c: &Column, v: &Value<'a>, arena: &'a Arena) -> Fit<'a> {
    let plain = Column {
        not_null: false,
        ..lookup_column(c)
    };
    if c.kind.is_text() {
        return match v.kind {
            Kind::String if !c.binary => Fit::Value(v.collated(c.collation.0), Ordering::Equal),
            Kind::Bytes if c.binary => Fit::Value(*v, Ordering::Equal),
            _ => Fit::Unknown,
        };
    }
    let v = if v.is_text() && v.scale == 1 {
        to_number(v, arena)
    } else {
        *v
    };
    if c.kind.is_integer() {
        let n = match v.kind {
            Kind::Int | Kind::Uint | Kind::Decimal => to_decimal(&v, arena),
            Kind::Float if v.as_float().abs() < 9e15 => to_decimal(&v, arena),
            _ => None,
        };
        let Some(n) = n else { return Fit::Unknown };
        let (floor, exact) = value::floor_decimal(&n, arena);
        let side = if exact {
            Ordering::Equal
        } else {
            Ordering::Less
        };
        let negative = n.as_float() < 0.0;
        let beyond = Fit::Beyond(if negative {
            Ordering::Greater
        } else {
            Ordering::Less
        });
        return match value::of_whole(&decimal::unscaled(&floor)) {
            Some(n) => match integer(&plain, &n, 0, arena) {
                Ok(n) if c.kind != ColumnType::Year => Fit::Value(n, side),
                Ok(n) if truth(&n) => Fit::Value(n, side),
                _ if c.kind == ColumnType::Year => Fit::Unknown,
                _ if floor.as_float() == -1.0 && !exact && (c.unsigned) => {
                    Fit::Beyond(Ordering::Greater)
                }
                _ => beyond,
            },
            None => beyond,
        };
    }
    let same = match c.kind {
        ColumnType::Decimal => v.is_integer() || v.kind == Kind::Decimal,
        ColumnType::Double => v.kind == Kind::Float || v.is_integer() && v.as_float().abs() < 9e15,
        ColumnType::Date | ColumnType::Datetime | ColumnType::Timestamp => v.is_time(),
        ColumnType::Time => v.kind == Kind::Time,
        _ => false,
    };
    if !same {
        return Fit::Unknown;
    }
    let out = match c.kind {
        ColumnType::Double => Ok(Value::float_of_column(v.as_float(), false)),
        ColumnType::Date => Ok(datetime::to_date(&v)),
        ColumnType::Datetime | ColumnType::Timestamp => {
            if datetime::is_zero_date(&v) || !datetime::is_real_date(&v) {
                return Fit::Unknown;
            }
            Ok(datetime::from_micros(datetime::to_micros(&v), c.scale))
        }
        ColumnType::Time => Ok(datetime::time_value(v.as_int(), c.scale)),
        _ => exact(&plain, &v, 0, arena),
    };
    match out {
        Ok(out) => match value::compare(&out, &v, arena) {
            Ok(o) => Fit::Value(out, o),
            Err(_) => Fit::Unknown,
        },
        Err(_) => Fit::Beyond(if v.as_float() < 0.0 {
            Ordering::Greater
        } else {
            Ordering::Less
        }),
    }
}

/// The parts of a column that conversions need.
fn lookup_column(c: &Column) -> Column {
    Column {
        name: String::new(),
        kind: c.kind,
        unsigned: c.unsigned,
        length: c.length,
        scale: c.scale,
        ..Column::default()
    }
}

/// The column that holds the values of an expression, as CREATE TABLE ... SELECT makes it.
pub fn column_for(name: &str, t: &Type) -> Column {
    let mut c = Column {
        name: name.into(),
        not_null: t.not_null,
        ..Column::default()
    };
    match t.kind {
        Kind::Int | Kind::Uint => {
            c.unsigned = t.kind == Kind::Uint;
            c.kind = t.integer_width();
            if c.kind == ColumnType::Bit {
                c.length = t.length;
            }
        }
        Kind::Decimal => {
            (c.kind, c.scale) = (ColumnType::Decimal, t.scale);
            c.length = t.length.max(t.scale as u32 + 1).min(65);
        }
        Kind::Float => {
            c.kind = if t.short {
                ColumnType::Float
            } else {
                ColumnType::Double
            };
            if t.scale > 0 && t.scale <= 30 {
                let length = if t.length > 0 {
                    t.length
                } else {
                    17 + t.scale as u32
                };
                (c.length, c.scale) = (length, t.scale);
            }
        }
        Kind::Datetime => {
            (c.kind, c.scale) = (ColumnType::Datetime, t.scale);
            if t.width == Some(ColumnType::Timestamp) {
                c.kind = ColumnType::Timestamp;
            }
        }
        Kind::Date => c.kind = ColumnType::Date,
        Kind::Time => (c.kind, c.scale) = (ColumnType::Time, t.scale),
        Kind::Json => c.kind = ColumnType::Json,
        Kind::Null => (c.kind, c.binary) = (ColumnType::Varchar, true),
        _ => {
            (c.kind, c.length) = (ColumnType::Varchar, t.length);
            c.binary = t.kind == Kind::Bytes;
            c.collation = t.collation.into();
            if c.binary {
                c.collation = Default::default();
            }
            if c.length > 16383 {
                let wide = if c.binary { 1 } else { 4 };
                let bytes = t.length as u64 * wide;
                let sizes = &crate::describe::TEXT_SIZES[1..];
                let fits = sizes.iter().find(|s| bytes <= s.1 as u64);
                (c.kind, c.length) = (ColumnType::Text, fits.map_or(u32::MAX, |s| s.1));
            }
        }
    }
    c
}
