//! Parameters of prepared statements, and attributes of queries.

use crate::codec::Reader;
use crate::error::SqlError;
use crate::protocol::typ;
use fundb_store::value::{Kind, Value};
use fundb_store::{Arena, datetime, decimal};

/// How a client has sent a parameter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ParamType {
    /// See `protocol::typ`.
    pub typ: u8,
    pub unsigned: bool,
}

impl ParamType {
    /// Of the two bytes that a client sends.
    pub(crate) fn read(&[typ, flags]: &[u8; 2]) -> ParamType {
        ParamType {
            typ,
            unsigned: flags & 0x80 != 0,
        }
    }
}

/// The parameters of one execution. Texts belong to the packet.
///
/// Integers, FLOAT, DOUBLE, DECIMAL, dates and times have the kind that their name says. All else
/// is a String, also bytes and JSON; `types` tells them apart.
pub struct Params<'a> {
    pub values: &'a [Value<'a>],
    pub types: &'a [ParamType],
    /// Names of attributes of the query, and their values.
    pub attributes: &'a [(&'a [u8], Value<'a>)],
}

/// What a client has given for a parameter of a bulk operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Given {
    /// A value, which may be NULL.
    Value,
    /// The word DEFAULT. The value is NULL.
    Default,
    /// Nothing: an UPDATE leaves the column as it is, an INSERT takes the default. The value is
    /// NULL.
    Ignored,
}

/// One set of parameters of a bulk operation.
pub struct Set<'s> {
    pub values: Vec<Value<'s>>,
    pub given: &'s [Given],
}

/// The sets of parameters with which a client of MariaDB runs a statement at once.
pub struct Sets<'a> {
    rest: &'a [u8],
    types: &'a [ParamType],
    /// For what does not stand in the packet as it is needed, of one set at a time.
    arena: Arena,
    given: Vec<Given>,
    each: bool,
}

/// What is wrong with a bulk operation that is not as it should be.
pub fn bad_sets() -> SqlError {
    SqlError::arguments("mysqld_stmt_bulk_execute")
}

impl<'a> Sets<'a> {
    pub(crate) fn new(data: &'a [u8], types: &'a [ParamType], each: bool) -> Sets<'a> {
        Sets {
            rest: data,
            types,
            arena: Arena::new(data.len()),
            given: vec![],
            each,
        }
    }

    /// How the client has sent the parameters, the same for all sets.
    pub fn types(&self) -> &'a [ParamType] {
        self.types
    }

    /// Whether the client wants a row of `UNIT_RESULTS` for each set.
    pub fn each(&self) -> bool {
        self.each
    }

    /// The next set, None at the end. An error says that the packet is wrong.
    pub fn next_set(&mut self) -> Result<Option<Set<'_>>, SqlError> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        self.arena.reset();
        let mut r = Reader(self.rest);
        self.given.clear();
        let mut values = Vec::with_capacity(self.types.len());
        for &t in self.types {
            let (given, value) = match r.u8() {
                Some(0) => (Given::Value, value(&mut r, t, &self.arena)?),
                Some(1) => (Given::Value, Value::NULL),
                Some(2) => (Given::Default, Value::NULL),
                Some(3) => (Given::Ignored, Value::NULL),
                _ => return Err(bad_sets()),
            };
            values.push(value);
            self.given.push(given);
        }
        self.rest = &self.rest[self.rest.len() - r.0.len()..];
        Ok(Some(Set {
            values,
            given: &self.given,
        }))
    }
}

/// Everything that `read` finds.
#[derive(Default)]
pub struct Found<'a> {
    pub values: Vec<Value<'a>>,
    pub attributes: Vec<(&'a [u8], Value<'a>)>,
}

/// Reads `total` values, of which the first `own` are parameters of the statement and the others
/// attributes. `types` has what the client sent before, as it sends types only if they change.
/// Values that came before in pieces are in `long`.
pub fn read<'a>(
    r: &mut Reader<'a>,
    (own, total): (usize, usize),
    named: bool,
    types: &mut Vec<ParamType>,
    long: &'a [Option<Vec<u8>>],
    arena: &'a Arena,
) -> Result<Found<'a>, SqlError> {
    let bad = SqlError::malformed;
    let mut found = Found::default();
    if total == 0 {
        return Ok(found);
    }
    let nulls = r.take(total.div_ceil(8)).ok_or_else(bad)?;
    let mut names = vec![];
    if r.u8().ok_or_else(bad)? == 1 {
        types.clear();
        for i in 0..total {
            types.push(ParamType::read(&r.array().ok_or_else(bad)?));
            let name = if named {
                r.bytes().ok_or_else(bad)?
            } else {
                b""
            };
            if i >= own {
                names.push(name);
            }
        }
    }
    if !types.is_empty() && types.len() != total {
        return Err(bad());
    }
    found.values.reserve_exact(own);
    for i in 0..total {
        let typ = types.get(i);
        let value = if let Some(Some(s)) = long.get(i) {
            if !typ.is_some_and(|t| may_be_long(t.typ)) {
                return Err(bad());
            }
            Value::string(s)
        } else if nulls[i / 8] & 1 << (i % 8) != 0 {
            Value::NULL
        } else {
            value(r, *typ.ok_or_else(bad)?, arena)?
        };
        if i < own {
            found.values.push(value);
        } else {
            found
                .attributes
                .push((names.get(i - own).copied().unwrap_or_default(), value));
        }
    }
    Ok(found)
}

fn out_of_range(what: &str) -> SqlError {
    SqlError::new(
        1690,
        format!("{what} value is out of range in 'set_parameter_value'"),
    )
}

/// Whether COM_STMT_SEND_LONG_DATA is for such parameters.
fn may_be_long(t: u8) -> bool {
    matches!(t, typ::JSON | typ::TINY_BLOB..=typ::STRING)
}

fn value<'a>(r: &mut Reader<'a>, t: ParamType, arena: &'a Arena) -> Result<Value<'a>, SqlError> {
    let integer = |signed: i64, unsigned: u64| {
        if t.unsigned {
            Value::uint(unsigned)
        } else {
            Value::int(signed)
        }
    };
    let read = match t.typ {
        typ::NULL => Some(Value::NULL),
        typ::TINY => r.u8().map(|n| integer((n as i8).into(), n.into())),
        typ::SHORT | typ::YEAR => r.u16().map(|n| integer((n as i16).into(), n.into())),
        typ::INT24 | typ::LONG => r.u32().map(|n| integer((n as i32).into(), n.into())),
        typ::LONGLONG => r.u64().map(|n| integer(n as i64, n)),
        typ::FLOAT => r
            .array()
            .map(|b| Value::float(f32::from_le_bytes(b).into())),
        typ::DOUBLE => r.array().map(|b| Value::float(f64::from_le_bytes(b))),
        typ::DATE | typ::NEWDATE | typ::DATETIME | typ::TIMESTAMP => {
            let fields = r.short_bytes().ok_or_else(SqlError::malformed)?;
            let only_date = matches!(t.typ, typ::DATE | typ::NEWDATE);
            return date(fields, only_date);
        }
        typ::TIME => return clock(r.short_bytes().ok_or_else(SqlError::malformed)?),
        typ::DECIMAL | typ::NEWDECIMAL => {
            return number(r.bytes().ok_or_else(SqlError::malformed)?, arena);
        }
        typ::VARCHAR | typ::BIT | typ::VECTOR | typ::JSON | typ::ENUM.. => {
            r.bytes().map(Value::string)
        }
        _ => return Err(SqlError::arguments("mysqld_stmt_execute")),
    };
    read.ok_or_else(SqlError::malformed)
}

/// A date or a moment. Days that are not in the calendar are left to whoever knows `sql_mode`.
fn date(b: &[u8], only_date: bool) -> Result<Value<'static>, SqlError> {
    let (kind, scale) = if only_date {
        (Kind::Date, 0)
    } else {
        (Kind::Datetime, 6)
    };
    let mut all = [0; 11];
    match b.len() {
        0 | 4 => {}
        7 | 11 if !only_date => {}
        _ => return Err(SqlError::malformed()),
    }
    all[..b.len()].copy_from_slice(b);
    let [y1, y2, month, day, hour, minute, second, us @ ..] = all;
    let (year, us) = (u16::from_le_bytes([y1, y2]), u32::from_le_bytes(us));
    if year > 9999
        || month > 12
        || day > 31
        || hour > 23
        || minute > 59
        || second > 59
        || us > 999_999
    {
        return Err(out_of_range(if only_date { "DATE" } else { "DATETIME" }));
    }
    let n = [(4, month), (5, day), (5, hour), (6, minute), (6, second)]
        .iter()
        .fold(year as u64, |n, &(bits, f)| n << bits | f as u64);
    Ok(Value::number_of(
        kind,
        scale,
        n << datetime::MICROS | us as u64,
    ))
}

/// A time, which may have days.
fn clock(b: &[u8]) -> Result<Value<'static>, SqlError> {
    if !matches!(b.len(), 0 | 8 | 12) {
        return Err(SqlError::malformed());
    }
    let mut all = [0; 12];
    all[..b.len()].copy_from_slice(b);
    let [negative, d1, d2, d3, d4, hour, minute, second, us @ ..] = all;
    let (days, us) = (u32::from_le_bytes([d1, d2, d3, d4]), u32::from_le_bytes(us));
    let s = ((days as i64 * 24 + hour as i64) * 60 + minute as i64) * 60 + second as i64;
    let all = s.saturating_mul(1_000_000).saturating_add(us.into());
    if minute > 59 || second > 59 || us > 999_999 || all > datetime::MAX_TIME {
        return Err(out_of_range("TIME"));
    }
    Ok(datetime::time_value(
        if negative != 0 { -all } else { all },
        6,
    ))
}

/// A DECIMAL, which comes as text and may have an exponent.
fn number<'a>(text: &[u8], arena: &'a Arena) -> Result<Value<'a>, SqlError> {
    let wrong = || SqlError::new(1366, "Incorrect DECIMAL value of a parameter");
    let s = text.trim_ascii();
    let digits = s.strip_prefix(b"-").or(s.strip_prefix(b"+")).unwrap_or(s);
    let e = digits.iter().position(|c| matches!(c, b'e' | b'E'));
    let (digits, exponent) = match e {
        Some(e) => {
            let n = std::str::from_utf8(&digits[e + 1..])
                .ok()
                .and_then(|n| n.parse::<i32>().ok());
            (&digits[..e], n.ok_or_else(wrong)?)
        }
        None => (digits, 0),
    };
    let point = digits
        .iter()
        .position(|&c| c == b'.')
        .unwrap_or(digits.len());
    let (whole, part) = (
        &digits[..point],
        digits.get(point + 1..).unwrap_or_default(),
    );
    let most = decimal::MAX_SCALE as usize + 1; // one more than is kept, for rounding
    if exponent == 0 && whole.len() <= decimal::MAX_DIGITS && part.len() <= most {
        return decimal::parse(s, arena).ok_or_else(wrong);
    }
    if digits.len() < 2 && whole.is_empty() || !whole.iter().chain(part).all(u8::is_ascii_digit) {
        return Err(wrong());
    }
    // Write it again without the exponent, zeros at the beginning and what is not kept.
    let zeros = whole.iter().chain(part).take_while(|&&c| c == b'0').count();
    let mut rest = whole.iter().chain(part).skip(zeros).copied().peekable();
    let point = whole.len() as i64 - zeros as i64 + exponent as i64;
    if point > decimal::MAX_DIGITS as i64 && rest.peek().is_some() {
        return Err(SqlError::new(
            1264,
            "Out of range value for a DECIMAL parameter",
        ));
    }
    let mut out = vec![b'0'];
    if s[0] == b'-' {
        out.insert(0, b'-');
    }
    for _ in 0..point.clamp(0, decimal::MAX_DIGITS as i64) {
        out.push(rest.next().unwrap_or(b'0'));
    }
    if rest.peek().is_some() {
        out.push(b'.');
        let before = most.min(point.min(0).unsigned_abs() as usize);
        out.resize(out.len() + before, b'0');
        out.extend(rest.take(most - before));
    }
    decimal::parse(&out, arena).ok_or_else(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: Value) -> String {
        let mut out = vec![];
        v.write_text(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn decimals() {
        let arena = Arena::new(1 << 20);
        let nines = "9".repeat(65);
        let long = format!("-0.{}5", "0".repeat(29));
        let many = format!("{}.{}", "0".repeat(100_000), "1".repeat(100_000));
        for (s, expect) in [
            ("1.50", "1.50"),
            ("-0.001", "-0.001"),
            ("+7", "7"),
            (&nines, &nines),
            ("1E+3", "1000"),
            ("1.25e1", "12.5"),
            ("-12.5E-3", "-0.0125"),
            ("0e99", "0"),
            (&long, &format!("-0.{}5", "0".repeat(29))),
            (&format!("{long}5"), &format!("-0.{}6", "0".repeat(29))),
            (&many, &format!("0.{}", "1".repeat(30))),
            ("1e-40", &format!("0.{}", "0".repeat(30))),
        ] {
            assert_eq!(text(number(s.as_bytes(), &arena).unwrap()), *expect, "{s}");
        }
        for s in [
            "",
            ".",
            "-",
            "1e",
            "e1",
            "1x",
            "1.2.3",
            "1e99999999999",
            "1x0e1",
            "..e1",
        ] {
            assert_eq!(number(s.as_bytes(), &arena).unwrap_err().code, 1366, "{s}");
        }
        for s in [&format!("{nines}0")[..], "1e65", "1e2147483647"] {
            assert_eq!(number(s.as_bytes(), &arena).unwrap_err().code, 1264, "{s}");
        }
    }

    #[test]
    fn dates() {
        let d = |b: &[u8], only| date(b, only).map(text).map_err(|e| e.code);
        assert_eq!(d(&[], true).unwrap(), "0000-00-00");
        assert_eq!(d(&[0xea, 7, 12, 28], true).unwrap(), "2026-12-28");
        assert_eq!(
            d(&[0xea, 7, 2, 30, 1, 2, 3], false).unwrap(),
            "2026-02-30 01:02:03.000000"
        );
        assert_eq!(d(&[0xea, 7, 2, 30, 1, 2, 3], true), Err(1835));
        assert_eq!(d(&[0xea, 7, 13, 1], true), Err(1690));
        assert_eq!(d(&[0xff; 11], false), Err(1690));
        let c = |b: &[u8]| clock(b).map(text).map_err(|e| e.code);
        assert_eq!(c(&[]).unwrap(), "00:00:00.000000");
        assert_eq!(c(&[1, 1, 0, 0, 0, 2, 3, 4]).unwrap(), "-26:03:04.000000");
        let most = [9, 34, 0, 0, 0, 22, 59, 59];
        assert_eq!(c(&most).unwrap(), "-838:59:59.000000");
        assert_eq!(c(&[&most[..], &[1, 0, 0, 0]].concat()), Err(1690));
        assert_eq!(c(&[0, 0, 0, 0, 0, 0, 60, 0]), Err(1690));
        assert_eq!(c(&[0xff; 12]), Err(1690));
        assert_eq!(c(&[0; 9]), Err(1835));
    }

    /// Any bytes give a value or an error.
    #[test]
    fn nonsense() {
        let mut x = 1u64;
        let mut random = move || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as u8
        };
        for _ in 0..200_000 {
            let bytes: Vec<u8> = (0..random() % 60).map(|_| random()).collect();
            let arena = Arena::new(1 << 20);
            let (own, more) = (random() as usize % 4, random() as usize % 3);
            let long = [Some(vec![1]), None];
            let _ = read(
                &mut Reader(&bytes),
                (own, own + more),
                random() % 2 == 0,
                &mut vec![],
                if random() % 2 == 0 { &long } else { &[] },
                &arena,
            );
        }
    }
}
