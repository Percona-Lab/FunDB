//! Functions of dates and times.

use super::clock::{beyond, global, local, of_today, scale_of, seconds};
use super::encode::integer;
use super::{Entry, Returns, entry, special};
use crate::expr::{Build, Expr, Node};
use crate::front::{Cx, Front, conversion, truncated};
use crate::types::Type;
use crate::value::{date_digits, in_warning, trim};
use fundb_engine::Result;
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use jiff::tz::TimeZone;
use std::io::Write;

const INT: Returns = Returns::Maybe(Type::of(Kind::Int));
const DATE: Returns = Returns::Maybe(Type::of(Kind::Date));
const NAME: Returns = Returns::Ascii(9);
pub const SECOND: i64 = 1_000_000;
pub const DAY: i64 = 86_400 * SECOND;

/// The end of what MySQL converts from and to seconds, in 3001.
pub const LAST_UNIX_TIME: i64 = 32_536_771_199;

pub const TABLE: &[Entry] = &[
    entry("year", 1, 1, INT, |cx, _, a| field(cx, a, 0)),
    entry("month", 1, 1, INT, |cx, _, a| field(cx, a, 1)),
    entry("dayofmonth", 1, 1, INT, |cx, _, a| field(cx, a, 2)),
    entry("quarter", 1, 1, INT, |cx, _, a| {
        let m = field(cx, a, 1)?;
        Ok(if m.is_null() {
            m
        } else {
            Value::int((m.as_int() + 2) / 3)
        })
    }),
    entry("hour", 1, 1, INT, |cx, _, a| {
        clock(cx, a, |us| us / 3600 / SECOND)
    }),
    entry("minute", 1, 1, INT, |cx, _, a| {
        clock(cx, a, |us| us / 60 / SECOND % 60)
    }),
    entry("second", 1, 1, INT, |cx, _, a| {
        clock(cx, a, |us| us / SECOND % 60)
    }),
    entry("microsecond", 1, 1, INT, |cx, _, a| {
        clock(cx, a, |us| us % SECOND)
    }),
    entry("time_to_sec", 1, 1, INT, |cx, _, a| {
        Ok(as_clock(cx, &a[0])?.map_or(Value::NULL, |t| Value::int(t.as_int() / SECOND)))
    }),
    entry("dayofweek", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| weekday_of(d) + 1)
    }),
    entry("weekday", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| (weekday_of(d) + 6) % 7)
    }),
    entry("dayofyear", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| {
            since_zero(d) - since_zero(first_day(year_of(d))) + 1
        })
    }),
    entry("dayname", 1, 1, NAME, |cx, _, a| {
        named(calendar(cx, a, weekday_of)?, &WEEKDAYS)
    }),
    entry("monthname", 1, 1, NAME, |cx, _, a| {
        let m = field(cx, a, 1)?;
        if m.is_null() || m.n == 0 {
            return Ok(Value::NULL);
        }
        named(Value::int(m.as_int() - 1), &MONTHS)
    }),
    entry("to_seconds", 1, 1, INT, |cx, _, a| {
        let v = as_time(cx, &a[0], Called::Datetime)?.filter(datetime::is_real_date);
        let of = |v| {
            let (day, us) = (day_number(&v), datetime::to_micros(&v));
            since_zero(day) * 86_400 + us.rem_euclid(DAY) / SECOND
        };
        Ok(v.map_or(Value::NULL, |v| Value::int(of(v))))
    }),
    entry("from_days", 1, 1, DATE, |cx, arena, a| {
        let n = integer(cx, &a[0], arena)? as i64;
        if !(1..=3_652_424).contains(&n) {
            return beyond(cx, "DATE");
        }
        let us = (n - (n < 60) as i64 - 719_528) * DAY;
        Ok(datetime::to_date(&datetime::from_micros(us, 0)))
    }),
    entry("makedate", 2, 2, DATE, |cx, arena, a| {
        let year = integer(cx, &a[0], arena)? as i64;
        let day = integer(cx, &a[1], arena)? as i64;
        if !(0..=9999).contains(&year) || !(1..=4_000_000).contains(&day) {
            return Ok(Value::NULL);
        }
        let year = match year {
            0..=69 => year + 2000,
            70..=99 => year + 1900,
            y => y,
        };
        let days = first_day(year) + day - 1;
        if days >= first_day(10_000) {
            return Ok(Value::NULL);
        }
        Ok(datetime::to_date(&datetime::from_micros(days * DAY, 0)))
    }),
    entry("to_days", 1, 1, INT, |cx, _, a| calendar(cx, a, since_zero)),
    entry("weekofyear", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| week_of(d, 3).1)
    }),
    special("week", 1, 2, |b, args| {
        let t = Type::of(Kind::Int);
        if args.len() == 1 {
            return Ok(b.session(t, usual_week, args, 0));
        }
        Ok(b.call(t, |cx, arena, a| week_or_year(cx, arena, a, false), args))
    }),
    special("yearweek", 1, 2, |b, args| {
        let t = Type::of(Kind::Int);
        Ok(b.call(t, |cx, arena, a| week_or_year(cx, arena, a, true), args))
    }),
    entry("date", 1, 1, DATE, |cx, _, a| {
        let d = dated(cx, &a[0], true)?;
        let m = &cx.front::<Front>()?.modes;
        let d = d.filter(|d| !(a[0].is_time() && m.refuse(d)));
        Ok(d.map_or(Value::NULL, |v| datetime::to_date(&v)))
    }),
    entry("last_day", 1, 1, DATE, |cx, _, a| {
        let Some(v) = as_time(cx, &a[0], Called::Date)? else {
            return Ok(Value::NULL);
        };
        let f = datetime::fields(&v);
        if f[1] == 0 {
            if a[0].is_text() {
                complain(cx, &a[0], Called::Date)?;
            }
            return Ok(Value::NULL);
        }
        let next = day_of(f[0], f[1] + 1, 1);
        Ok(datetime::to_date(&datetime::from_micros(
            (next - 1) * DAY,
            0,
        )))
    }),
    entry("datediff", 2, 2, INT, |cx, _, a| {
        let Some(x) = real_time(cx, &a[0], Called::Date)? else {
            return Ok(Value::NULL);
        };
        let Some(y) = real_time(cx, &a[1], Called::Date)? else {
            return Ok(Value::NULL);
        };
        let day = |v| since_zero(day_number(v));
        Ok(Value::int(day(&x) - day(&y)))
    }),
    entry(
        "date_format",
        2,
        2,
        Returns::Maybe(Type::of(Kind::String).length(64)),
        |cx, arena, a| match as_time(cx, &a[0], Called::Datetime)? {
            Some(v) => format_time(&v, a[1].text(arena), arena),
            None => Ok(Value::NULL),
        },
    ),
    special("unix_timestamp", 0, 1, unix_timestamp),
    special("from_unixtime", 1, 2, from_unixtime),
];

/// The days from the year 0 to 1970. MySQL has no leap day in the year 0, so what is before March
/// of it is one day further.
pub fn since_zero(days: i64) -> i64 {
    let n = days + 719_528;
    n + (n < 60) as i64
}

/// How MySQL calls a text in a warning that is not what a function needs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Called {
    Date,
    Datetime,
    /// By whether it has a time.
    Either,
}

fn complain(cx: &mut Cx, v: &Value, called: Called) -> Result<()> {
    match called {
        Called::Either if v.s.contains(&b':') => return truncated(cx, "datetime", v),
        Called::Date | Called::Either if v.is_text() => return truncated(cx, "date", v),
        _ => {}
    }
    conversion(cx, format!("Incorrect datetime value: '{}'", in_warning(v)))
}

/// The date that a value is, which may be the zero date.
pub fn as_time(cx: &mut Cx, v: &Value, called: Called) -> Result<Option<Value<'static>>> {
    let written;
    let text = match v.kind {
        Kind::Null => return Ok(None),
        Kind::Date | Kind::Datetime => {
            return Ok(Some(Value::number_of(v.kind, v.scale, v.n)));
        }
        Kind::Time => return of_today(cx, v).map(Some),
        Kind::String | Kind::Bytes => v.s,
        _ => {
            written = date_digits(v);
            &written
        }
    };
    let parsed = datetime::parse_loose_datetime(text, 6, false);
    match &parsed {
        None => complain(cx, v, called)?,
        Some((t, _)) if v.is_text() && datetime::is_zero_date(t) => {
            if cx.front::<Front>()?.modes.no_zero_date {
                complain(cx, v, called)?;
                return Ok(None);
            }
        }
        Some((_, rest)) if !trim(rest).is_empty() => {
            let only_date = called == Called::Date || !text.contains(&b':');
            truncated(cx, if only_date { "date" } else { "datetime" }, v)?;
        }
        Some(_) => {}
    }
    Ok(parsed.map(|p| p.0))
}

/// `as_time` for what needs a day of the calendar.
pub fn real_time(cx: &mut Cx, v: &Value, called: Called) -> Result<Option<Value<'static>>> {
    match as_time(cx, v, called)? {
        Some(t) if !datetime::is_real_date(&t) => {
            if !v.is_time() {
                complain(cx, v, called)?;
            }
            Ok(None)
        }
        t => Ok(t),
    }
}

/// `as_time` for functions of a date, for which a text with the zero date is wrong if the SQL
/// mode says so. `whole` asks for a day of the calendar.
pub fn dated(cx: &mut Cx, v: &Value, whole: bool) -> Result<Option<Value<'static>>> {
    let Some(t) = as_time(cx, v, Called::Date)? else {
        return Ok(None);
    };
    let strict = !v.is_time() && cx.front::<Front>()?.modes.no_zero_date;
    if strict && whole && !datetime::is_real_date(&t) {
        complain(cx, v, Called::Date)?;
        return Ok(None);
    }
    Ok(Some(t))
}

/// The year, month or day. The numbers up to 31 are days without a month of the year 2000.
fn field<'a>(cx: &mut Cx, a: &[Value<'a>], i: usize) -> Result<Value<'a>> {
    if a[0].is_integer() && a[0].n <= 31 {
        return Ok(Value::int([2000, 0, a[0].as_int()][i]));
    }
    let v = dated(cx, &a[0], false)?;
    Ok(v.map_or(Value::NULL, |v| Value::int(datetime::fields(&v)[i])))
}

/// Something about a day of the calendar, which `f` gets as the days since 1970.
fn calendar<'a>(cx: &mut Cx, a: &[Value<'a>], f: impl Fn(i64) -> i64) -> Result<Value<'a>> {
    let v = dated(cx, &a[0], true)?.filter(datetime::is_real_date);
    Ok(v.map_or(Value::NULL, |v| Value::int(f(day_number(&v)))))
}

/// The week in the mode that the session has.
pub fn usual_week<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let mode = cx.front::<Front>()?.settings.default_week_format;
    calendar(cx, a, |d| week_of(d, mode & 7).1)
}

fn week_or_year<'a>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
    year: bool,
) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let mode = match a.get(1) {
        Some(m) if m.is_null() => return Ok(Value::int(0)),
        Some(m) => integer(cx, m, arena)? as i32 as i64,
        _ => 0,
    };
    // A negative one counts as 0, also for YEARWEEK.
    let mode = match mode {
        ..0 => 0,
        m => m & 7 | (year as i64) << 1,
    };
    calendar(cx, a, |d| {
        let (y, w) = week_of(d, mode);
        if year { y * 100 + w } else { w }
    })
}

pub fn as_clock(cx: &mut Cx, v: &Value) -> Result<Option<Value<'static>>> {
    let text = match v.kind {
        Kind::Null => return Ok(None),
        Kind::Time => return Ok(Some(Value::number_of(Kind::Time, v.scale, v.n))),
        Kind::Date | Kind::Datetime => return Ok(Some(datetime::time_of_day(v))),
        Kind::String | Kind::Bytes => v.s,
        _ => return number_as_clock(cx, v),
    };
    let parsed = datetime::parse_clock(text, 6);
    if !parsed.is_some_and(|p| p.1) {
        truncated(cx, "time", v)?;
    }
    Ok(parsed.map(|p| p.0))
}

/// A number like 101112 as a time. One that is too large for that is a date with a time.
fn number_as_clock(cx: &mut Cx, v: &Value) -> Result<Option<Value<'static>>> {
    let us = seconds(cx, v, &Arena::new(1 << 10))?;
    let (n, part) = (us.abs() / SECOND, us.abs() % SECOND);
    let (h, m, s) = (n / 10_000, n / 100 % 100, n % 100);
    if n >= 10_000_000_000 {
        let text = date_digits(v);
        let parsed = datetime::parse_loose_datetime(&text, 6, false);
        return match parsed {
            Some((v, _)) => Ok(Some(datetime::time_of_day(&v))),
            None => complain_of_time(cx, v),
        };
    }
    if n > 8_385_959 || m > 59 || s > 59 {
        return complain_of_time(cx, v);
    }
    let t = ((h * 60 + m) * 60 + s) * SECOND + part;
    Ok(Some(datetime::time_value(if us < 0 { -t } else { t }, 6)))
}

fn complain_of_time(cx: &mut Cx, v: &Value) -> Result<Option<Value<'static>>> {
    truncated(cx, "time", v)?;
    Ok(None)
}

fn weekday_of(days: i64) -> i64 {
    (since_zero(days) - 719_528 + 4).rem_euclid(7)
}

fn clock<'a>(cx: &mut Cx, a: &[Value<'a>], f: fn(i64) -> i64) -> Result<Value<'a>> {
    let t = as_clock(cx, &a[0])?;
    Ok(t.map_or(Value::NULL, |t| Value::int(f(t.as_int().abs()))))
}

pub fn day_number(v: &Value) -> i64 {
    datetime::to_micros(v).div_euclid(DAY)
}

/// The days since 1970 of a day, whose month may be 13.
pub fn day_of(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (
        year + (month - 1).div_euclid(12),
        (month - 1).rem_euclid(12) + 1,
    );
    let n = ((year as u64) << 4 | month as u64) << 5 | 1;
    let first = Value::number_of(Kind::Date, 0, n << datetime::TIME_OF_DAY);
    day_number(&first) + day - 1
}

fn year_of(days: i64) -> i64 {
    datetime::fields(&datetime::from_micros(days * DAY, 0))[0]
}

pub fn first_day(year: i64) -> i64 {
    day_of(year, 1, 1)
}

/// The number of a day's week and the year it belongs to. Bit 0 of the mode makes weeks start on
/// Monday, bit 1 counts the days before week 1 to the previous year, and bit 2 selects how week 1
/// is found, see WEEK() in the MySQL manual.
pub fn week_of(days: i64, mode: i64) -> (i64, i64) {
    week_in(year_of(days), days, mode)
}

/// The same for a day whose year is known. One without a month is before its year, where MySQL
/// has numbers that are too large.
fn week_in(year: i64, days: i64, mode: i64) -> (i64, i64) {
    let (monday, mut week_year, mut full) = (mode & 1 != 0, mode & 2 != 0, mode & 4 != 0);
    if !monday {
        full = !full;
    }
    let mut year = year;
    let start_of_year = first_day(year);
    let mut first = (start_of_year + 4).rem_euclid(7); // the day of the week, from Sunday
    if monday {
        first = (first + 6) % 7;
    }
    let day = days - start_of_year;
    let mut start = 0;
    let short = |weekday: i64| full && weekday != 0 || !full && weekday >= 4;
    if (0..7 - first).contains(&day) {
        if !week_year && short(first) {
            return (year, 0);
        }
        week_year = true;
        year -= 1;
        let length = start_of_year - first_day(year);
        start = -length;
        first = (first + 53 * 7 - length) % 7;
    }
    let passed = if short(first) {
        day - (start + 7 - first)
    } else {
        day - (start - first)
    };
    let passed = passed as u32 as i64; // negative ones are large in MySQL
    if week_year && passed >= 52 * 7 {
        let length = first_day(year + 1) - first_day(year);
        if !short((first + length) % 7) {
            return (year + 1, 1);
        }
    }
    (year, passed / 7 + 1)
}

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// What MySQL writes for the date 0000-00-00: the week before the first one has the largest number.
fn of_no_date(c: u8) -> Option<&'static [u8]> {
    match c {
        b'j' => Some(b"000"),
        b'U' | b'u' | b'V' => Some(b"613566757"),
        b'v' => Some(b"01"),
        b'X' => Some(b"0000"),
        b'x' => Some(b"0001"),
        _ => None,
    }
}

/// DATE_FORMAT
pub fn format_time<'a>(v: &Value, format: &[u8], arena: &'a Arena) -> Result<Value<'a>> {
    format_parts(datetime::fields(v), None, format, arena)
}

/// Writes the parts from the year to the microseconds. A time has no date, but `negative` if it
/// is so.
pub fn format_parts<'a>(
    f: [i64; 7],
    negative: Option<bool>,
    format: &[u8],
    arena: &'a Arena,
) -> Result<Value<'a>> {
    if format.is_empty() {
        return Ok(Value::NULL);
    }
    let days = day_of(f[0], f[1], f[2]);
    let week_of = |days, mode| week_in(f[0], days, mode);
    let weekday = weekday_of(days) as usize;
    let hour = (f[3] + 11) % 12 + 1;
    let half = if f[3] % 24 >= 12 { "PM" } else { "AM" };
    let mut b = Vec::with_capacity(format.len() * 2);
    if negative == Some(true) {
        b.push(b'-');
    }
    let mut at = format.iter();
    while let Some(&c) = at.next() {
        let Some(&c) = at.as_slice().first().filter(|_| c == b'%') else {
            b.push(c);
            continue;
        };
        at.next();
        let no_date = f[..3] == [0; 3];
        let only_dates = negative.is_some() && b"aDWjUuVvXxw".contains(&c);
        if only_dates || f[1] == 0 && b"bM".contains(&c) || no_date && b"aWw".contains(&c) {
            return Ok(Value::NULL); // there is no such day
        }
        if no_date && let Some(text) = of_no_date(c) {
            b.extend(text);
            continue;
        }
        let month = MONTHS[(f[1] - 1).max(0) as usize % 12];
        // Writing to a vector does not fail.
        let _ = match c {
            b'a' => write!(b, "{}", &WEEKDAYS[weekday][..3]),
            b'b' => write!(b, "{}", &month[..3]),
            b'c' => write!(b, "{}", f[1]),
            b'D' => {
                let suffix = match (f[2] % 100, f[2] % 10) {
                    (11..=13, _) => "th",
                    (_, 1) => "st",
                    (_, 2) => "nd",
                    (_, 3) => "rd",
                    _ => "th",
                };
                write!(b, "{}{suffix}", f[2])
            }
            b'd' => write!(b, "{:02}", f[2]),
            b'e' => write!(b, "{}", f[2]),
            b'f' => write!(b, "{:06}", f[6]),
            b'H' => write!(b, "{:02}", f[3]),
            b'h' | b'I' => write!(b, "{hour:02}"),
            b'i' => write!(b, "{:02}", f[4]),
            b'j' => write!(b, "{:03}", days - first_day(f[0]) + 1),
            b'k' => write!(b, "{}", f[3]),
            b'l' => write!(b, "{hour}"),
            b'M' => write!(b, "{month}"),
            b'm' => write!(b, "{:02}", f[1]),
            b'p' => write!(b, "{half}"),
            b'r' => write!(b, "{hour:02}:{:02}:{:02} {half}", f[4], f[5]),
            b'S' | b's' => write!(b, "{:02}", f[5]),
            b'T' => write!(b, "{:02}:{:02}:{:02}", f[3], f[4], f[5]),
            b'U' => write!(b, "{:02}", week_of(days, 0).1),
            b'u' => write!(b, "{:02}", week_of(days, 1).1),
            b'V' => write!(b, "{:02}", week_of(days, 2).1),
            b'v' => write!(b, "{:02}", week_of(days, 3).1),
            b'X' => write!(b, "{:04}", week_of(days, 2).0),
            b'x' => write!(b, "{:04}", week_of(days, 3).0),
            b'W' => write!(b, "{}", WEEKDAYS[weekday]),
            b'w' => write!(b, "{weekday}"),
            b'Y' => write!(b, "{:04}", f[0]),
            b'y' => write!(b, "{:02}", f[0] % 100),
            c => {
                b.push(c);
                Ok(())
            }
        };
    }
    Ok(Value::string(arena.copy(&b)?))
}

fn unix_timestamp(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let Some(a) = args.first() else {
        let t = Type::of(Kind::Int).always();
        return Ok(b.session(
            t,
            |cx, _, _| Ok(Value::int(cx.front::<Front>()?.now.div_euclid(SECOND))),
            args,
            0,
        ));
    };
    let scale = scale_of(a);
    let t = if scale > 0 {
        Type::of(Kind::Decimal)
            .length(11 + scale as u32)
            .scale(scale)
    } else {
        Type::of(Kind::Int)
    };
    let mut args = args;
    // A TIMESTAMP column has the moment itself, which its time in the session may not tell.
    let mut utc = false;
    if let Node::Column(c) = &mut args[0].node {
        utc = std::mem::take(&mut c.local);
    }
    args.push(Expr::info(scale as i64));
    args.push(Expr::info(utc as i64));
    let t = if args[0].t.not_null { t.always() } else { t };
    Ok(b.session(
        t,
        |cx, arena, a| {
            if a[0].is_null() {
                return Ok(Value::NULL);
            }
            let scale = a[1].n as u8;
            let v = real_time(cx, &a[0], Called::Datetime)?;
            let zone = match a[2].n {
                0 => &cx.front::<Front>()?.zone,
                _ => &TimeZone::UTC,
            };
            let us = v
                .map(|v| global(zone, datetime::to_micros(&v)))
                .filter(|us| (0..=LAST_UNIX_TIME).contains(&us.div_euclid(SECOND)))
                .unwrap_or(0);
            if scale == 0 {
                return Ok(Value::int(us / SECOND));
            }
            let d = Value::number_of(Kind::Decimal, 6, us as u64);
            Ok(decimal::rescale(&d, scale, arena))
        },
        args,
        0,
    ))
}

fn from_unixtime(b: &mut Build, mut args: Vec<Expr>) -> Result<Expr> {
    let a = args[0].t;
    let scale = if a.is_text() || a.kind == Kind::Float {
        6
    } else {
        a.scale.min(6)
    };
    let t = if args.len() == 2 {
        Type {
            collation: b.text,
            ..Type::of(Kind::String).length(64)
        }
    } else {
        args.push(Expr::info(scale as i64));
        Type::of(Kind::Datetime).scale(scale)
    };
    Ok(b.session(
        t,
        |cx, arena, a| {
            if a.iter().any(Value::is_null) {
                return Ok(Value::NULL);
            }
            let us = seconds(cx, &a[0], arena)?;
            if !(0..=LAST_UNIX_TIME).contains(&us.div_euclid(SECOND)) {
                return Ok(Value::NULL);
            }
            let us = local(&cx.front::<Front>()?.zone, us);
            if a[1].is_integer() {
                return Ok(datetime::from_micros(us, a[1].n as u8));
            }
            format_time(&datetime::from_micros(us, 6), a[1].text(arena), arena)
        },
        args,
        0,
    ))
}

fn named<'a>(i: Value<'a>, names: &[&'static str]) -> Result<Value<'a>> {
    Ok(match names.get(i.as_int().max(0) as usize) {
        Some(n) if !i.is_null() => Value::string(n.as_bytes()),
        _ => Value::NULL,
    })
}
