//! INTERVAL, EXTRACT and the difference of two times.

use super::clock::{beyond, has_date, in_calendar, overflow, seconds, timed};
use super::date::{Called, DAY, SECOND, as_clock, as_time, day_of, real_time, usual_week};
use super::encode::integer;
use crate::error::unsupported;
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front, conversion, truncated};
use crate::types::Type;
use crate::value::{printable, trim};
use fundb_engine::Result;
use fundb_parser::TimeUnitType as Unit;
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value, datetime};

const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;

/// The parts of a unit of several, from the largest one: each in months if `months` is set, and
/// else in microseconds.
struct Parts {
    months: bool,
    sizes: &'static [i64],
}

fn parts_of(unit: Unit) -> Option<Parts> {
    let (months, sizes): (_, &[i64]) = match unit {
        Unit::Microsecond => (false, &[1]),
        Unit::Second => (false, &[SECOND]),
        Unit::Minute => (false, &[MINUTE]),
        Unit::Hour => (false, &[HOUR]),
        Unit::Day => (false, &[DAY]),
        Unit::Week => (false, &[7 * DAY]),
        Unit::Month => (true, &[1]),
        Unit::Quarter => (true, &[3]),
        Unit::Year => (true, &[12]),
        Unit::SecondMicrosecond => (false, &[SECOND, 1]),
        Unit::MinuteMicrosecond => (false, &[MINUTE, SECOND, 1]),
        Unit::MinuteSecond => (false, &[MINUTE, SECOND]),
        Unit::HourMicrosecond => (false, &[HOUR, MINUTE, SECOND, 1]),
        Unit::HourSecond => (false, &[HOUR, MINUTE, SECOND]),
        Unit::HourMinute => (false, &[HOUR, MINUTE]),
        Unit::DayMicrosecond => (false, &[DAY, HOUR, MINUTE, SECOND, 1]),
        Unit::DaySecond => (false, &[DAY, HOUR, MINUTE, SECOND]),
        Unit::DayMinute => (false, &[DAY, HOUR, MINUTE]),
        Unit::DayHour => (false, &[DAY, HOUR]),
        Unit::YearMonth => (true, &[12, 1]),
        Unit::Invalid => return None,
    };
    Some(Parts { months, sizes })
}

fn known(unit: Unit) -> Result<Parts> {
    parts_of(unit).ok_or_else(|| unsupported("this unit"))
}

/// Texts of dates and times have the type CHAR.
pub fn text_of_time(b: &Build) -> Type {
    Type {
        collation: b.text,
        width: Some(ColumnType::Char),
        ..Type::of(Kind::String).length(26)
    }
}

/// DATE_ADD(e, INTERVAL amount unit), or DATE_SUB if `negative` is set.
pub fn add_interval(
    b: &mut Build,
    e: Expr,
    amount: Expr,
    unit: Unit,
    negative: bool,
) -> Result<Expr> {
    let e = super::json::unquoted(b, e);
    let parts = known(unit)?;
    let last = *parts.sizes.last().unwrap_or(&1);
    let has_days = parts.months || parts.sizes[0] % DAY == 0;
    let whole_days = parts.months || last % DAY == 0;
    let fraction = match amount.t.kind {
        _ if last == 1 && !parts.months => 6,
        Kind::Decimal if unit == Unit::Second => amount.t.scale.min(6),
        Kind::Float | Kind::String | Kind::Bytes if unit == Unit::Second => 6,
        _ => 0,
    };
    // Dates remain dates unless hours or less are added, and times remain times unless days are.
    // Text remains text.
    let kind = match e.t.kind {
        Kind::Date if whole_days => Kind::Date,
        Kind::Time if !has_days => Kind::Time,
        Kind::Date | Kind::Time | Kind::Datetime => Kind::Datetime,
        _ => Kind::String,
    };
    let t = match kind {
        Kind::String => text_of_time(b),
        Kind::Date => Type::of(kind),
        _ => Type::of(kind).scale(e.t.scale.min(6).max(fraction)),
    };
    let args = vec![
        e,
        amount,
        Expr::info(unit as i64),
        Expr::info(negative as i64),
        Expr::info(t.packed()),
    ];
    Ok(timed(b, t, added, args))
}

/// The unit that an expression has as a number.
fn unit_of(v: &Value) -> Unit {
    use Unit::*;
    const ALL: [Unit; 21] = [
        Invalid,
        Microsecond,
        Second,
        Minute,
        Hour,
        Day,
        Week,
        Month,
        Quarter,
        Year,
        SecondMicrosecond,
        MinuteMicrosecond,
        MinuteSecond,
        HourMicrosecond,
        HourSecond,
        HourMinute,
        DayMicrosecond,
        DaySecond,
        DayMinute,
        DayHour,
        YearMonth,
    ];
    ALL[v.n as usize % ALL.len()]
}

/// How many months or microseconds an amount of a unit is. Nothing is more than any time.
fn amount_of(cx: &mut Cx, v: &Value, unit: Unit, arena: &Arena) -> Result<Option<i128>> {
    let Some(parts) = parts_of(unit) else {
        return Ok(None);
    };
    if let [size] = *parts.sizes {
        if unit == Unit::Second && !v.is_integer() {
            let us = seconds(cx, v, arena)?;
            return Ok((us.abs() < 1 << 60).then_some(us as i128));
        }
        let n = integer(cx, v, arena)? as i64;
        let far = matches!(n, i64::MIN | i64::MAX | -1) && v.as_float().abs() > 2.0;
        if far && !v.is_integer() || n == i64::MIN {
            return Ok(None);
        }
        return Ok(Some(n as i128 * size as i128));
    }
    // The numbers in a text are those of the last parts.
    let text = trim(v.text(arena));
    let (negative, text) = match text.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let numbers = text.split(|c| !c.is_ascii_digit());
    let numbers = numbers.filter(|n| !n.is_empty());
    let Some(missing) = parts.sizes.len().checked_sub(numbers.clone().count()) else {
        return Ok(None);
    };
    let mut total = 0;
    for (number, size) in numbers.zip(&parts.sizes[missing..]) {
        let digits = number.iter().fold(0i128, |n, c| {
            n.saturating_mul(10).saturating_add((c - b'0') as i128)
        });
        if digits > i64::MAX as i128 {
            return Ok(None);
        }
        // Microseconds are the digits of a fraction.
        let scaled = match *size == 1 && !parts.months && number.len() < 6 {
            true => digits * 10i128.pow(6 - number.len() as u32),
            false => digits,
        };
        total += scaled * *size as i128;
    }
    Ok(Some(if negative { -total } else { total }))
}

fn added<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() || a[1].is_null() {
        return Ok(Value::NULL);
    }
    let (unit, t) = (unit_of(&a[2]), Type::unpacked(a[4].n));
    let months = parts_of(unit).is_some_and(|p| p.months);
    if t.kind == Kind::Time {
        let n = amount_of(cx, &a[1], unit, arena)?;
        let n = n.map(|n| a[0].as_int() as i128 + if a[3].n != 0 { -n } else { n });
        return match n.filter(|n| n.unsigned_abs() <= datetime::MAX_TIME as u128) {
            Some(n) => Ok(datetime::time_value(n as i64, t.scale)),
            None => beyond(cx, "TIME"),
        };
    }
    let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let name = if t.kind == Kind::Date {
        "DATE"
    } else {
        "DATETIME"
    };
    let Some(n) = amount_of(cx, &a[1], unit, arena)? else {
        return beyond(cx, name);
    };
    let n = if a[3].n != 0 { -n } else { n };
    let at = match months {
        true if n.unsigned_abs() > 120_000 => return beyond(cx, name),
        true => add_months(&v, n as i64),
        false => match i64::try_from(datetime::to_micros(&v) as i128 + n) {
            Ok(at) if in_calendar(at) => at,
            _ => return overflow(cx),
        },
    };
    if !in_calendar(at) {
        return beyond(cx, name);
    }
    if t.kind != Kind::String {
        let out = datetime::from_micros(at, t.scale);
        return Ok(match t.kind {
            Kind::Date => datetime::to_date(&out),
            _ => out,
        });
    }
    let text = trim(a[0].text(arena));
    let digits = text.iter().all(u8::is_ascii_digit);
    let whole_days = months || matches!(unit, Unit::Day | Unit::Week);
    let mut out = datetime::from_micros(at, 6);
    if whole_days && !text.contains(&b':') && (text.len() < 12 || !digits) {
        out = datetime::to_date(&out);
    }
    Ok(written(&out, arena))
}

/// A time as text, which has six digits of a fraction or none.
pub fn written<'a>(v: &Value, arena: &'a Arena) -> Value<'a> {
    let out = Value::number_of(v.kind, 6, v.n).text(arena);
    Value::string(out.strip_suffix(b".000000").unwrap_or(out))
}

/// Keeps the day of the month if the new month has it, else takes its last day.
pub fn add_months(v: &Value, n: i64) -> i64 {
    let f = datetime::fields(v);
    let (year, month) = (f[0], f[1] + n);
    let first = day_of(year, month, 1);
    let last = day_of(year, month + 1, 1) - first;
    (first + f[2].min(last) - 1) * DAY + datetime::to_micros(v).rem_euclid(DAY)
}

/// TIMESTAMPDIFF(unit, from, to): how many whole units are between two times.
pub fn difference(b: &mut Build, unit: Unit, from: Expr, to: Expr) -> Result<Expr> {
    let parts = known(unit)?;
    let size = if let [size] = parts.sizes { *size } else { 1 };
    let args = vec![from, to, Expr::info(parts.months as i64), Expr::info(size)];
    Ok(timed(b, Type::of(Kind::Int), between, args))
}

fn between<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let Some(from) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let Some(to) = real_time(cx, &a[1], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let (x, y) = (datetime::to_micros(&from), datetime::to_micros(&to));
    if a[2].n == 0 {
        return Ok(Value::int((y - x) / a[3].as_int()));
    }
    let (sign, first, last) = match x <= y {
        true => (1, &from, &to),
        false => (-1, &to, &from),
    };
    let (f, t) = (datetime::fields(first), datetime::fields(last));
    let mut n = (t[0] - f[0]) * 12 + t[1] - f[1];
    if t[2..] < f[2..] {
        n -= 1; // the last month is not complete
    }
    Ok(Value::int(sign * (n / a[3].as_int())))
}

/// EXTRACT(unit FROM e)
pub fn extract(b: &mut Build, unit: Unit, e: Expr) -> Result<Expr> {
    known(unit)?;
    let digits = match unit {
        Unit::Quarter => 1,
        Unit::Month | Unit::Week | Unit::Day | Unit::Minute | Unit::Second => 2,
        Unit::Hour => 3,
        Unit::Year | Unit::MinuteSecond => 4,
        Unit::HourMinute => 5,
        Unit::Microsecond | Unit::YearMonth => 6,
        Unit::HourSecond => 7,
        Unit::DayHour | Unit::SecondMicrosecond => 8,
        Unit::DayMinute | Unit::MinuteMicrosecond => 10,
        Unit::DaySecond => 12,
        Unit::HourMicrosecond => 13,
        Unit::DayMicrosecond => 19,
        _ => 0,
    };
    let t = Type::of(Kind::Int).length(digits);
    Ok(match unit {
        Unit::Week => b.session(t, usual_week, vec![e], 0),
        _ => timed(b, t, extracted, vec![e, Expr::info(unit as i64)]),
    })
}

fn extracted<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let unit = unit_of(&a[1]);
    let of_date = matches!(
        unit,
        Unit::Year | Unit::Quarter | Unit::Month | Unit::Day | Unit::YearMonth
    );
    let (f, sign) = if of_date {
        let Some(v) = as_time(cx, &a[0], Called::Datetime)? else {
            return Ok(Value::NULL);
        };
        (datetime::fields(&v), 1)
    } else {
        let Some(v) = time_with_day(cx, &a[0])? else {
            return Ok(Value::NULL);
        };
        v
    };
    let join = |from: usize, to: usize| {
        let all = (from..=to).fold(0, |n, i| n * if i == 6 { 1_000_000 } else { 100 } + f[i]);
        sign * all
    };
    Ok(Value::int(match unit {
        Unit::Year => f[0],
        Unit::Quarter => (f[1] + 2) / 3,
        Unit::Month => f[1],
        Unit::Day => f[2],
        Unit::YearMonth => f[0] * 100 + f[1],
        Unit::Hour => join(3, 3),
        Unit::Minute => join(4, 4),
        Unit::Second => join(5, 5),
        Unit::Microsecond => join(6, 6),
        Unit::DayHour => join(2, 3),
        Unit::DayMinute => join(2, 4),
        Unit::DaySecond => join(2, 5),
        Unit::DayMicrosecond => join(2, 6),
        Unit::HourMinute => join(3, 4),
        Unit::HourSecond => join(3, 5),
        Unit::HourMicrosecond => join(3, 6),
        Unit::MinuteSecond => join(4, 5),
        Unit::MinuteMicrosecond => join(4, 6),
        _ => join(5, 6),
    }))
}

/// The fields of a value and its sign. A time has no day, but as many hours as it may have.
fn time_with_day(cx: &mut Cx, v: &Value) -> Result<Option<([i64; 7], i64)>> {
    let v = match v.kind {
        Kind::Date | Kind::Datetime => return Ok(Some((datetime::fields(v), 1))),
        Kind::String | Kind::Bytes | Kind::Time | Kind::Null => *v,
        _ => {
            // Numbers of five digits and more are dates if they can be.
            let text = match v.as_float() < 10_000.0 {
                true => vec![],
                false => crate::value::date_digits(v),
            };
            if let Some((d, rest)) = datetime::parse_loose_datetime(&text, 6, false) {
                if !trim(rest).is_empty() {
                    truncated(cx, "date", v)?;
                }
                return Ok(Some((datetime::fields(&d), 1)));
            }
            *v
        }
    };
    if v.is_text() && has_date(v.s) && v.s.iter().any(u8::is_ascii_digit) {
        let zero = cx.front::<Front>()?.modes.no_zero_date;
        let parsed = datetime::parse_loose_datetime(v.s, 6, false);
        let d = parsed.filter(|(d, _)| !zero || !datetime::is_zero_date(d));
        if d.is_none() {
            let text = format!("Incorrect datetime value: '{}'", printable(v.s));
            conversion(cx, text)?;
        }
        return Ok(d.map(|(d, _)| (datetime::fields(&d), 1)));
    }
    Ok(as_clock(cx, &v)?.map(|t| hours(t.as_int())))
}

fn hours(us: i64) -> ([i64; 7], i64) {
    let (n, sign) = (us.abs(), if us < 0 { -1 } else { 1 });
    let s = n / SECOND;
    ([0, 0, 0, s / 3600, s / 60 % 60, s % 60, n % SECOND], sign)
}
