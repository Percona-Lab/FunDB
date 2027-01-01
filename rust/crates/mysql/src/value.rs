//! What MySQL does with single values: conversions, comparisons and arithmetic.

use crate::error::{error, out_of_range};
use crate::front::{self, Cx};
use crate::types::Type;
use fundb_engine::Result;
use fundb_store::json::{self, Doc};
use fundb_store::value::compare_int;
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use num_bigint::{BigInt, Sign};
use std::cmp::Ordering;

pub fn trim(s: &[u8]) -> &[u8] {
    let space = |c: &u8| matches!(c, b' ' | b'\t'..=b'\r');
    let from = s.iter().position(|c| !space(c)).unwrap_or(s.len());
    let to = s.iter().rposition(|c| !space(c)).map_or(from, |i| i + 1);
    &s[from..to]
}

/// A text as messages have it: the first 128 bytes, those that are no characters as numbers.
pub fn printable(s: &[u8]) -> String {
    match std::str::from_utf8(s) {
        Ok(s) => s[..s.floor_char_boundary(128)].into(),
        Err(_) => in_numbers(s),
    }
}

fn in_numbers(s: &[u8]) -> String {
    let mut out = String::new();
    for &c in s {
        if out.len() >= 125 {
            break;
        }
        if (b' '..0x7f).contains(&c) {
            out.push(c as char);
        } else {
            out += &format!("\\x{c:02X}");
        }
    }
    out
}

/// A value as messages about it have it.
pub fn in_warning(v: &Value) -> String {
    let mut out = vec![];
    v.write_text(&mut out);
    if v.kind == Kind::Bytes {
        return in_numbers(&out);
    }
    printable(&out)
}

/// A floating point number as Rust and Go read it.
pub fn parse_float(s: &[u8]) -> Option<f64> {
    let s = trim(s);
    let named = s
        .iter()
        .any(|c| c.is_ascii_alphabetic() && !matches!(c, b'e' | b'E'));
    if named {
        let s = s.strip_prefix(b"-").or(s.strip_prefix(b"+")).unwrap_or(s);
        let special = [&b"inf"[..], b"infinity", b"nan"];
        if !special.iter().any(|w| s.eq_ignore_ascii_case(w)) {
            return None;
        }
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}

/// Whether a text is a number and nothing else.
pub fn entire(s: &[u8], fraction: bool) -> bool {
    let s = trim(s);
    if fraction {
        let plain = !s.is_empty() && s.iter().all(u8::is_ascii_digit);
        return plain || parse_float(s).is_some();
    }
    let s = s.strip_prefix(b"-").or(s.strip_prefix(b"+")).unwrap_or(s);
    !s.is_empty() && s.iter().all(u8::is_ascii_digit)
}

/// The integer at the start of a text, and whether there is nothing else.
pub fn leading(s: &[u8]) -> (u64, bool) {
    let s = trim(s);
    let digits = s.strip_prefix(b"-").or(s.strip_prefix(b"+")).unwrap_or(s);
    let negative = s.first() == Some(&b'-');
    let size = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    let n = digits[..size].iter().try_fold(0u64, |n, c| {
        n.checked_mul(10)?.checked_add((c - b'0') as u64)
    });
    let most = if negative { 1 << 63 } else { u64::MAX };
    let fits = n.is_some_and(|n| n <= most);
    let n = n.unwrap_or(most).min(most);
    let n = if negative { n.wrapping_neg() } else { n };
    (n, fits && size > 0 && size == digits.len())
}

pub fn big(v: &Value) -> BigInt {
    BigInt::from_signed_bytes_be(&decimal::unscaled(v).to_bytes())
}

pub fn of_big<'a>(n: &BigInt, scale: u8, arena: &'a Arena) -> Value<'a> {
    let n = decimal::Num::from_bytes(&n.to_signed_bytes_be());
    decimal::decimal(&n, scale, arena)
}

/// An integer for a number without decimals, if it is one of 64 bits.
pub fn of_whole(n: &decimal::Num) -> Option<Value<'static>> {
    let n = match n {
        decimal::Num::Small(n) => *n,
        decimal::Num::Big(_) => return None,
    };
    let signed = i64::try_from(n).ok().map(Value::int);
    signed.or_else(|| u64::try_from(n).ok().map(Value::uint))
}

/// Turns a value into a number, which is exact if it has no exponent.
pub fn to_number<'a>(v: &Value<'a>, arena: &'a Arena) -> Value<'a> {
    match v.kind {
        Kind::Null | Kind::Int | Kind::Uint | Kind::Decimal | Kind::Float => *v,
        Kind::Enum | Kind::Set => Value::uint(v.n),
        Kind::Uuid | Kind::Inet6 | Kind::Inet4 => Value::int(0),
        Kind::Time => {
            let n = datetime::clock_number(v);
            if n.scale > 0 {
                n
            } else {
                Value::int(n.as_int())
            }
        }
        Kind::Json => Value::float(v.as_float()),
        Kind::String | Kind::Bytes => {
            if v.kind == Kind::Bytes && v.scale == 1 {
                return Value::uint(v.as_number());
            }
            decimal::parse(v.s, arena).unwrap_or_else(|| Value::float(v.as_float()))
        }
        Kind::Date | Kind::Datetime => {
            let f = datetime::fields(v);
            let day = (f[0] * 100 + f[1]) * 100 + f[2];
            if v.kind == Kind::Date {
                return Value::int(day);
            }
            let n = ((day * 100 + f[3]) * 100 + f[4]) * 100 + f[5];
            if v.scale == 0 {
                return Value::int(n);
            }
            let all = decimal::Num::Small(n as i128 * 1_000_000 + f[6] as i128);
            decimal::rescale(&decimal::decimal(&all, 6, arena), v.scale, arena)
        }
    }
}

pub fn to_decimal<'a>(v: &Value<'a>, arena: &'a Arena) -> Option<Value<'a>> {
    decimal::from_number(&to_number(v, arena), arena)
}

pub fn truth(v: &Value) -> bool {
    match v.kind {
        Kind::Null => false,
        Kind::Int | Kind::Uint | Kind::Enum | Kind::Set => v.n != 0,
        Kind::Uuid | Kind::Inet6 | Kind::Inet4 => v.s.iter().any(|&b| b != 0),
        Kind::Decimal => v.n != 0 || !v.s.is_empty(),
        Kind::Date | Kind::Datetime => v.n != 0,
        Kind::Json => !crate::document::is_zero(Doc(v.s)),
        _ => v.as_float() != 0.0,
    }
}

/// Rounded to a 64-bit integer, negative ones in two's complement.
pub fn bits(v: &Value, arena: &Arena) -> u64 {
    if v.is_integer() {
        return v.n;
    }
    // The result has no reference to the arena, so a shorter life is enough.
    let v = match v.copied_to(arena) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    if v.kind == Kind::Datetime && v.scale > 0 && datetime::is_real_date(&v) {
        // The fraction rounds the second, which may be the last one of a day.
        let v = datetime::from_micros(datetime::to_micros(&v) + 500_000, 0);
        return to_number(&v, arena).n;
    }
    let n = to_number(&v, arena);
    if n.kind == Kind::Float {
        // Half goes to the even number, and what is too large to the largest.
        return n.as_float().round_ties_even() as i64 as u64;
    }
    let Some(d) = decimal::from_number(&n, arena) else {
        return 0;
    };
    let n = decimal::unscaled(&decimal::rescale(&d, 0, arena));
    match of_whole(&n) {
        Some(v) => v.n,
        None if n.is_negative() => 1 << 63,
        None => u64::MAX,
    }
}

/// As a signed integer.
pub fn whole(v: &Value, arena: &Arena) -> i64 {
    if v.kind == Kind::Int {
        return v.as_int();
    }
    let n = bits(v, arena);
    if n > i64::MAX as u64 && (v.kind == Kind::Uint || v.as_float() > 0.0) {
        return i64::MAX;
    }
    n as i64
}

/// Orders two values that are not NULL by MySQL's rules.
pub fn compare<'a>(a: &Value<'a>, b: &Value<'a>, arena: &'a Arena) -> Result<Ordering> {
    if a.is_integer() && b.is_integer() {
        return Ok(compare_int(a, b));
    }
    if a.kind == Kind::String && b.kind == Kind::String {
        let c = if a.scale > b.scale { a } else { b };
        return Ok(fundb_collate::compare(a.s, b.s, c.collation()));
    }
    let (mut a, mut b) = (*a, *b);
    if a.kind as u8 >= Kind::Time as u8 || b.kind as u8 >= Kind::Time as u8 {
        if let Some(o) = special(&mut a, &mut b) {
            return Ok(o);
        }
        if a.kind == Kind::String && b.kind == Kind::String {
            return compare(&a, &b, arena);
        }
    }
    if a.is_text() && b.is_text() {
        return Ok(a.s.cmp(b.s));
    }
    if a.is_time() || b.is_time() {
        for v in [&mut a, &mut b] {
            if v.is_text() {
                *v = datetime::parse_datetime(v.s, 6).ok_or_else(|| wrong_time("DATETIME", v.s))?;
            }
        }
        if a.is_time() && b.is_time() {
            return Ok(a.n.cmp(&b.n));
        }
    }
    let (a, b) = (to_number(&a, arena), to_number(&b, arena));
    if a.kind != Kind::Float
        && b.kind != Kind::Float
        && let (Some(x), Some(y)) = (
            decimal::from_number(&a, arena),
            decimal::from_number(&b, arena),
        )
    {
        return Ok(decimal::compare(&x, &y));
    }
    let (x, y) = (a.as_float(), b.as_float());
    Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal))
}

/// Compares values of which one is a TIME, ENUM, SET or an address, or makes ordinary ones of
/// them.
fn special<'a>(a: &mut Value<'a>, b: &mut Value<'a>) -> Option<Ordering> {
    if a.is_address() || b.is_address() || a.kind == Kind::Json || b.kind == Kind::Json {
        return Some(match (a.kind, b.kind) {
            (Kind::Json, Kind::Json) => json::compare(Doc(a.s), Doc(b.s)),
            _ => a.s.cmp(b.s),
        });
    }
    for i in 0..2 {
        let (v, other) = if i == 0 { (&mut *a, *b) } else { (&mut *b, *a) };
        if matches!(v.kind, Kind::Enum | Kind::Set) {
            let text = other.is_text() || matches!(other.kind, Kind::Enum | Kind::Set);
            *v = if text {
                let c = if other.kind == Kind::String {
                    other.collation()
                } else {
                    v.collation()
                };
                Value::string(v.s).collated(c)
            } else {
                Value::uint(v.n)
            };
        }
    }
    let clocks = (a.kind == Kind::Time) as u8 + (b.kind == Kind::Time) as u8;
    if clocks == 0 {
        return None;
    }
    for v in [&mut *a, &mut *b] {
        if v.is_text() {
            if let Some((t, _)) = datetime::parse_clock(v.s, 6) {
                *v = t;
            }
        } else if v.kind == Kind::Datetime && clocks == 1 {
            *v = datetime::time_of_day(v);
        }
    }
    (a.kind == Kind::Time && b.kind == Kind::Time).then(|| a.as_int().cmp(&b.as_int()))
}

pub fn wrong_time(kind: &str, text: &[u8]) -> fundb_engine::Error {
    error(
        crate::error::code::WRONG_VALUE,
        format!("Incorrect {kind} value: '{}'", printable(text)),
    )
}

/// How many digits a DECIMAL may have before it is stored.
const MOST_DIGITS: usize = 81;

/// a op b, where op is one of + - * / %. Divisions by zero have no result.
pub fn arithmetic<'a>(op: u8, a: &Value<'a>, b: &Value<'a>, arena: &'a Arena) -> Result<Value<'a>> {
    with_digits(op, a, b, 0, arena)
}

/// `arithmetic` for quotients too, which have at least so many digits `more` than a.
pub fn with_digits<'a>(
    op: u8,
    a: &Value<'a>,
    b: &Value<'a>,
    more: u8,
    arena: &'a Arena,
) -> Result<Value<'a>> {
    if a.is_null() || b.is_null() {
        return Ok(Value::NULL);
    }
    let number = |v: &Value<'a>| {
        if v.is_text() {
            Value::float(v.as_float())
        } else {
            to_number(v, arena)
        }
    };
    let (a, b) = (number(a), number(b));
    if a.kind == Kind::Float || b.kind == Kind::Float {
        let (x, y) = (a.as_float(), b.as_float());
        let f = match op {
            b'+' => x + y,
            b'-' => x - y,
            b'*' => x * y,
            _ if y == 0.0 => return Ok(Value::NULL),
            b'%' => x % y,
            _ => x / y,
        };
        if f.is_infinite() {
            return Err(out_of_range("DOUBLE"));
        }
        return Ok(Value::float(f));
    }
    if a.is_integer() && b.is_integer() && op != b'/' {
        return integers(op, &a, &b);
    }
    let zero = || Value::number_of(Kind::Decimal, 0, 0);
    let x = decimal::from_number(&a, arena).unwrap_or_else(zero);
    let y = decimal::from_number(&b, arena).unwrap_or_else(zero);
    let mut d = match op {
        b'+' => decimal::add(&x, &y, arena),
        b'-' => decimal::subtract(&x, &y, arena),
        b'*' => decimal::multiply(&x, &y, arena),
        b'/' => match decimal::divide(&x, &y, more, arena) {
            Some(d) => d,
            None => return Ok(Value::NULL),
        },
        _ => {
            if !truth(&y) {
                return Ok(Value::NULL);
            }
            let s = x.scale.max(y.scale);
            let (x, y) = (
                decimal::rescale(&x, s, arena),
                decimal::rescale(&y, s, arena),
            );
            of_big(&(big(&x) % big(&y)), s, arena)
        }
    };
    if !d.s.is_empty() && d.scale > decimal::MAX_SCALE && decimal::digits(&d) > MOST_DIGITS {
        d = decimal::rescale(&d, decimal::MAX_SCALE, arena); // digits beyond do not matter
    }
    if !d.s.is_empty() && decimal::digits(&d) > MOST_DIGITS {
        return Err(out_of_range("DECIMAL"));
    }
    Ok(d)
}

/// The result is unsigned as soon as one operand is, except that a remainder has the sign of the
/// dividend.
fn integers(op: u8, a: &Value, b: &Value) -> Result<Value<'static>> {
    let unsigned = a.kind == Kind::Uint || b.kind == Kind::Uint && op != b'%';
    let of = |v: &Value| match v.kind {
        Kind::Uint => v.n as i128,
        _ => v.as_int() as i128,
    };
    let (x, y) = (of(a), of(b));
    let n = match op {
        b'+' => x + y,
        b'-' => x - y,
        b'*' => x.checked_mul(y).unwrap_or(i128::MAX),
        _ if y == 0 => return Ok(Value::NULL),
        _ => x % y,
    };
    if unsigned {
        let n = u64::try_from(n).map_err(|_| out_of_range("BIGINT UNSIGNED"))?;
        return Ok(Value::uint(n));
    }
    let n = i64::try_from(n).map_err(|_| out_of_range("BIGINT"))?;
    Ok(Value::int(n))
}

/// a DIV b, NULL if b is 0.
pub fn integer_division<'a>(
    a: &Value<'a>,
    b: &Value<'a>,
    arena: &'a Arena,
) -> Result<Value<'static>> {
    if a.is_null() || b.is_null() {
        return Ok(Value::NULL);
    }
    let unsigned = a.kind == Kind::Uint || b.kind == Kind::Uint;
    let too_large = || {
        out_of_range(if unsigned {
            "BIGINT UNSIGNED"
        } else {
            "BIGINT"
        })
    };
    if a.is_integer() && b.is_integer() {
        let whole = |v: &Value| match v.kind {
            Kind::Uint => v.n as i128,
            _ => v.as_int() as i128,
        };
        let Some(n) = whole(a).checked_div(whole(b)) else {
            return Ok(Value::NULL);
        };
        let n = if unsigned {
            u64::try_from(n).ok().map(Value::uint)
        } else {
            i64::try_from(n).ok().map(Value::int)
        };
        return n.ok_or_else(too_large);
    }
    // A DOUBLE can be larger than any DECIMAL.
    let Some(y) = to_decimal(b, arena) else {
        return Ok(Value::int(0));
    };
    let Some(x) = to_decimal(a, arena) else {
        return Err(too_large());
    };
    if !truth(&y) {
        return Ok(Value::NULL);
    }
    let s = x.scale.max(y.scale);
    let (x, y) = (
        decimal::rescale(&x, s, arena),
        decimal::rescale(&y, s, arena),
    );
    let q = big(&x) / big(&y);
    let n = if unsigned {
        u64::try_from(&q).ok().map(Value::uint)
    } else {
        i64::try_from(&q).ok().map(Value::int)
    };
    n.ok_or_else(too_large)
}

/// Cuts a Decimal to the given digits after the point, or before it if `places` is negative, and
/// rounds the last one if `round` is set.
pub fn round_decimal<'a>(d: &Value<'a>, places: i32, round: bool, arena: &'a Arena) -> Value<'a> {
    let drop = d.scale as i32 - places;
    if drop <= 0 {
        return *d;
    }
    let unit = BigInt::from(10).pow(drop as u32);
    let n = big(d);
    let (mut q, r) = (&n / &unit, &n % &unit);
    if round && (r * 2u8).magnitude() >= unit.magnitude() {
        q += if n.sign() == Sign::Minus { -1 } else { 1 };
    }
    if places < 0 {
        q *= BigInt::from(10).pow(-places as u32);
    }
    of_big(&q, places.max(0) as u8, arena)
}

/// The largest whole number that is not above d, and whether it equals d.
pub fn floor_decimal<'a>(d: &Value<'a>, arena: &'a Arena) -> (Value<'a>, bool) {
    if d.scale == 0 {
        return (*d, true);
    }
    let cut = round_decimal(d, 0, false, arena);
    if decimal::compare(&cut, d).is_eq() {
        return (cut, true);
    }
    if decimal::compare(&cut, d).is_lt() {
        return (cut, false);
    }
    let one = Value::number_of(Kind::Decimal, 0, 1);
    (decimal::subtract(&cut, &one, arena), false)
}

/// A time of the day of `now`.
pub fn today(v: &Value, now: i64, scale: u8) -> Value<'static> {
    const DAY: i64 = 86_400_000_000;
    datetime::from_micros(now.div_euclid(DAY) * DAY + v.as_int(), scale)
}

/// Converts a computed value to the static type announced to the client. A Decimal may have
/// fewer digits than announced: CASE WHEN .. THEN 0 ELSE 1.5 END gives 0, not 0.0.
pub fn coerce<'a>(v: &Value<'a>, t: &Type, now: i64, arena: &'a Arena) -> Value<'a> {
    let mut v = *v;
    if v.is_null() || v.kind == t.kind && (v.kind != Kind::Decimal || v.scale <= t.scale) {
        match v.kind {
            Kind::String => v = v.collated(t.collation),
            Kind::Datetime | Kind::Time => v.scale = v.scale.max(t.scale),
            // A FLOAT that becomes a DOUBLE shows its digits beyond the sixth.
            Kind::Float if !t.short => return Value::float(v.as_float()),
            _ => {}
        }
        return v;
    }
    match t.kind {
        Kind::Decimal => {
            if let Some(d) = to_decimal(&v, arena) {
                return decimal::rescale(&d, t.scale.min(d.scale), arena);
            }
        }
        Kind::Float => return Value::float(v.as_float()),
        Kind::Datetime if v.kind == Kind::Time => return today(&v, now, t.scale),
        Kind::Datetime if v.kind == Kind::Date => (v.kind, v.scale) = (Kind::Datetime, t.scale),
        Kind::String => return Value::string(v.text(arena)).collated(t.collation),
        Kind::Bytes => return Value::bytes(v.text(arena)),
        Kind::Int | Kind::Uint => {
            if let Some(d) = to_decimal(&v, arena)
                && let Some(n) = of_whole(&decimal::unscaled(&decimal::rescale(&d, 0, arena)))
            {
                if t.kind == Kind::Uint && (n.kind == Kind::Uint || n.as_int() >= 0) {
                    return Value::uint(n.n);
                }
                if t.kind == Kind::Int && n.kind == Kind::Int {
                    return n;
                }
            }
        }
        _ => {}
    }
    v
}

/// `coerce` for values that go on into other functions, for which the digits that a quotient has
/// beyond its type still count.
pub fn pass<'a>(v: &Value<'a>, t: &Type, now: i64, arena: &'a Arena) -> Value<'a> {
    if v.kind == Kind::Decimal && t.kind == Kind::Decimal {
        *v
    } else {
        coerce(v, t, now, arena)
    }
}

/// Reports a text that is used as a number but is none.
pub fn check_number(cx: &mut Cx, v: &Value) -> Result<()> {
    check_as(cx, "DOUBLE", v)
}

pub fn check_as(cx: &mut Cx, kind: &str, v: &Value) -> Result<()> {
    let empty = kind == "DOUBLE"; // is no wrong number then
    let whole = |s: &[u8]| empty && trim(s).is_empty() || entire(s, true);
    if !v.is_text() || v.kind == Kind::Bytes && v.scale == 1 || whole(v.s) {
        return Ok(());
    }
    // Of bytes only those before a zero are shown.
    let mut shown = *v;
    if v.kind == Kind::Bytes {
        shown.s = v.s.split(|&c| c == 0).next().unwrap_or_default();
    }
    front::truncated(cx, kind, &shown)
}

/// The text of a value to read as a date. Numbers may lack the century and zeros at the start:
/// 10101 is 2001-01-01.
pub fn date_digits(v: &Value) -> Vec<u8> {
    let mut s = vec![];
    v.write_text(&mut s);
    if !v.is_integer() && !matches!(v.kind, Kind::Decimal | Kind::Float) {
        return s;
    }
    let whole = s.iter().position(|&c| c == b'.').unwrap_or(s.len());
    let fraction = s.split_off(whole);
    let n: Option<u64> = std::str::from_utf8(&s).ok().and_then(|s| s.parse().ok());
    const DAY: u64 = 1_000_000; // what a date is moved by if a time follows
    let century = |n: u64| match n {
        101..=691_231 => 20_000_000,
        700_101..=991_231 => 19_000_000,
        _ => 0,
    };
    match n {
        Some(0) => s = b"00000000".to_vec(),
        Some(n @ (101..=691_231 | 700_101..=991_231 | 1_000_101..=99_991_231)) => {
            s = format!("{:08}", n + century(n)).into_bytes();
        }
        Some(n) if n >= 101 * DAY => {
            s = format!("{:014}", n + century(n / DAY) * DAY).into_bytes();
            s.extend(fraction);
        }
        _ => s.clear(), // no date
    }
    s
}

/// The number at the start of a text.
pub fn number_in<'a>(v: &Value<'a>, arena: &'a Arena) -> Value<'a> {
    let s = trim(v.text(arena));
    let digit = |(i, c): (usize, &u8)| {
        let sign = i == 0 || matches!(s[i - 1], b'e' | b'E');
        c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E') || sign && matches!(c, b'-' | b'+')
    };
    let end = s.iter().enumerate().take_while(|&p| digit(p)).count();
    let found = (1..=end).rev().find_map(|end| {
        let float = || parse_float(&s[..end]).map(Value::float);
        decimal::parse(&s[..end], arena).or_else(float)
    });
    found.unwrap_or(Value::int(0))
}
