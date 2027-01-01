//! Functions of dates and times.

use super::{Entry, Returns, entry, special};
use crate::error::unsupported;
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front, conversion, truncated};
use crate::types::Type;
use crate::value::{in_warning, to_number, trim, whole};
use fundb_engine::Result;
use fundb_parser::TimeUnitType as Unit;
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use std::io::Write;

const INT: Returns = Returns::Maybe(Type::of(Kind::Int));
const DATE: Returns = Returns::Maybe(Type::of(Kind::Date));
const NAME: Returns = Returns::Ascii(9);
const SECOND: i64 = 1_000_000;
const DAY: i64 = 86_400 * SECOND;

/// The end of what MySQL converts from and to seconds, in 3001.
const LAST_UNIX_TIME: i64 = 32_536_771_199;

pub const TABLE: &[Entry] = &[
    special("now", 0, 1, now_of),
    special("utc_timestamp", 0, 1, now_of),
    special("localtime", 0, 1, now_of),
    special("localtimestamp", 0, 1, now_of),
    special("sysdate", 0, 1, |_, _| {
        Err(unsupported("the function sysdate()"))
    }),
    special("curdate", 0, 0, |b, args| {
        let t = Type::of(Kind::Date).always();
        Ok(b.session(t, today, args, 0))
    }),
    special("current_date", 0, 0, |b, args| {
        let t = Type::of(Kind::Date).always();
        Ok(b.session(t, today, args, 0))
    }),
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
        calendar(cx, a, |d| (d + 4).rem_euclid(7) + 1)
    }),
    entry("weekday", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| (d + 3).rem_euclid(7))
    }),
    entry("dayofyear", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| d - first_day(year_of(d)) + 1)
    }),
    entry("dayname", 1, 1, NAME, |cx, _, a| {
        named(calendar(cx, a, |d| (d + 4).rem_euclid(7))?, &WEEKDAYS)
    }),
    entry("monthname", 1, 1, NAME, |cx, _, a| {
        let m = field(cx, a, 1)?;
        if m.is_null() || m.n == 0 {
            return Ok(Value::NULL);
        }
        named(Value::int(m.as_int() - 1), &MONTHS)
    }),
    entry("to_seconds", 1, 1, INT, |cx, _, a| {
        let v = dated(cx, &a[0], true)?.filter(datetime::is_real_date);
        let of = |v| datetime::to_micros(&v).div_euclid(SECOND) + 719_528 * 86_400;
        Ok(v.map_or(Value::NULL, |v| Value::int(of(v))))
    }),
    entry("from_days", 1, 1, DATE, |_, arena, a| {
        let n = whole(&a[0], arena);
        if !(366..=3_652_424).contains(&n) {
            return Ok(Value::number_of(Kind::Date, 0, 0));
        }
        let us = (n - 719_528) * DAY;
        Ok(datetime::to_date(&datetime::from_micros(us, 0)))
    }),
    entry("makedate", 2, 2, DATE, |_, arena, a| {
        let (year, day) = (whole(&a[0], arena), whole(&a[1], arena));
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
    entry("to_days", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| d + 719_528)
    }),
    entry("weekofyear", 1, 1, INT, |cx, _, a| {
        calendar(cx, a, |d| week_of(d, 3).1)
    }),
    entry("week", 1, 2, INT, |cx, arena, a| {
        let mode = a.get(1).map_or(0, |m| whole(m, arena) & 7);
        calendar(cx, a, |d| week_of(d, mode).1)
    }),
    entry("yearweek", 1, 2, INT, |cx, arena, a| {
        let mode = a.get(1).map_or(0, |m| whole(m, arena) & 7) | 2;
        calendar(cx, a, |d| {
            let (y, w) = week_of(d, mode);
            y * 100 + w
        })
    }),
    entry("date", 1, 1, DATE, |cx, _, a| {
        Ok(dated(cx, &a[0], true)?.map_or(Value::NULL, |v| datetime::to_date(&v)))
    }),
    entry("last_day", 1, 1, DATE, |cx, _, a| {
        let Some(v) = real_time(cx, &a[0], Called::Date)? else {
            return Ok(Value::NULL);
        };
        let f = datetime::fields(&v);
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
        Ok(Value::int(day_number(&x) - day_number(&y)))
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

/// The time at which the statement began.
pub fn now(b: &Build, scale: u8) -> Expr {
    let t = Type::of(Kind::Datetime).scale(scale).always();
    b.session(t, moment, vec![Expr::info(scale as i64)], 0)
}

fn now_of(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let scale = match args.first() {
        None => 0,
        Some(a) => match a.known() {
            Some(v) if v.is_integer() && v.n <= 6 => v.n as u8,
            _ => return Err(unsupported("these arguments of now()")),
        },
    };
    Ok(now(b, scale))
}

/// The time at which the statement began.
fn moment<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let now = cx.front::<Front>()?.now;
    Ok(datetime::from_micros(now, a[0].n as u8))
}

fn today<'a>(cx: &mut Cx, _: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let now = cx.front::<Front>()?.now;
    Ok(datetime::to_date(&datetime::from_micros(now, 0)))
}

/// How MySQL calls a text in a warning that is not what a function needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Called {
    Date,
    Datetime,
}

fn complain(cx: &mut Cx, v: &Value, called: Called) -> Result<()> {
    if called == Called::Date && v.is_text() {
        return truncated(cx, "date", v);
    }
    conversion(cx, format!("Incorrect datetime value: '{}'", in_warning(v)))
}

/// The date that a value is, which may be the zero date.
fn as_time(cx: &mut Cx, v: &Value, called: Called) -> Result<Option<Value<'static>>> {
    let mut written = vec![];
    let text = match v.kind {
        Kind::Null => return Ok(None),
        Kind::Date | Kind::Datetime => {
            return Ok(Some(Value::number_of(v.kind, v.scale, v.n)));
        }
        Kind::String | Kind::Bytes => v.s,
        _ => {
            v.write_text(&mut written);
            &written
        }
    };
    let parsed = datetime::parse_loose_datetime(text, 6, false);
    match &parsed {
        None => complain(cx, v, called)?,
        Some((_, rest)) if v.is_text() && !trim(rest).is_empty() => {
            let only_date = called == Called::Date || !text.contains(&b':');
            truncated(cx, if only_date { "date" } else { "datetime" }, v)?;
        }
        Some(_) => {}
    }
    Ok(parsed.map(|p| p.0))
}

/// `as_time` for what needs a day of the calendar.
fn real_time(cx: &mut Cx, v: &Value, called: Called) -> Result<Option<Value<'static>>> {
    match as_time(cx, v, called)? {
        Some(t) if !datetime::is_real_date(&t) => {
            if v.is_text() {
                complain(cx, v, called)?;
            }
            Ok(None)
        }
        t => Ok(t),
    }
}

/// `as_time` for functions of a date, for which a text with the zero date is wrong if the SQL
/// mode says so, and a time is one of today. `whole` asks for a day of the calendar.
fn dated(cx: &mut Cx, v: &Value, whole: bool) -> Result<Option<Value<'static>>> {
    if v.kind == Kind::Time {
        let now = cx.front::<Front>()?.now;
        let today = datetime::to_date(&datetime::from_micros(now, 0));
        return Ok(Some(Value::number_of(Kind::Datetime, 0, today.n)));
    }
    let Some(t) = as_time(cx, v, Called::Date)? else {
        return Ok(None);
    };
    let strict = v.is_text() && cx.front::<Front>()?.modes.no_zero_date;
    if strict && (datetime::is_zero_date(&t) || whole && !datetime::is_real_date(&t)) {
        complain(cx, v, Called::Date)?;
        return Ok(None);
    }
    Ok(Some(t))
}

fn field<'a>(cx: &mut Cx, a: &[Value<'a>], i: usize) -> Result<Value<'a>> {
    let v = dated(cx, &a[0], false)?;
    Ok(v.map_or(Value::NULL, |v| Value::int(datetime::fields(&v)[i])))
}

/// Something about a day of the calendar, which `f` gets as the days since 1970.
fn calendar<'a>(cx: &mut Cx, a: &[Value<'a>], f: impl Fn(i64) -> i64) -> Result<Value<'a>> {
    let v = dated(cx, &a[0], true)?.filter(datetime::is_real_date);
    Ok(v.map_or(Value::NULL, |v| Value::int(f(day_number(&v)))))
}

fn as_clock(cx: &mut Cx, v: &Value) -> Result<Option<Value<'static>>> {
    let mut written = vec![];
    let text = match v.kind {
        Kind::Null => return Ok(None),
        Kind::Time => return Ok(Some(Value::number_of(Kind::Time, v.scale, v.n))),
        Kind::Date | Kind::Datetime => return Ok(Some(datetime::time_of_day(v))),
        Kind::String | Kind::Bytes => v.s,
        _ => {
            v.write_text(&mut written);
            &written
        }
    };
    let parsed = datetime::parse_clock(text, 6);
    if !parsed.is_some_and(|p| p.1) {
        truncated(cx, "time", v)?;
    }
    Ok(parsed.map(|p| p.0))
}

fn clock<'a>(cx: &mut Cx, a: &[Value<'a>], f: fn(i64) -> i64) -> Result<Value<'a>> {
    let t = as_clock(cx, &a[0])?;
    Ok(t.map_or(Value::NULL, |t| Value::int(f(t.as_int().abs()))))
}

fn day_number(v: &Value) -> i64 {
    datetime::to_micros(v).div_euclid(DAY)
}

/// The days since 1970 of a day, whose month may be 13.
fn day_of(year: i64, month: i64, day: i64) -> i64 {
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

fn first_day(year: i64) -> i64 {
    day_of(year, 1, 1)
}

/// The number of a day's week and the year it belongs to. Bit 0 of the mode makes weeks start on
/// Monday, bit 1 counts the days before week 1 to the previous year, and bit 2 selects how week 1
/// is found, see WEEK() in the MySQL manual.
fn week_of(days: i64, mode: i64) -> (i64, i64) {
    let (monday, mut week_year, mut full) = (mode & 1 != 0, mode & 2 != 0, mode & 4 != 0);
    if !monday {
        full = !full;
    }
    let mut year = year_of(days);
    let start_of_year = first_day(year);
    let mut first = (start_of_year + 4).rem_euclid(7); // the day of the week, from Sunday
    if monday {
        first = (first + 6) % 7;
    }
    let day = days - start_of_year;
    let mut start = 0;
    let short = |weekday: i64| full && weekday != 0 || !full && weekday >= 4;
    if day < 7 - first {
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
    if week_year && passed >= 52 * 7 {
        let length = first_day(year + 1) - first_day(year);
        if !short((first + length) % 7) {
            return (year + 1, 1);
        }
    }
    (year, passed / 7 + 1)
}

const MONTHS: [&str; 12] = [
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
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// DATE_FORMAT
pub fn format_time<'a>(v: &Value, format: &[u8], arena: &'a Arena) -> Result<Value<'a>> {
    let f = datetime::fields(v);
    let days = day_number(v);
    let weekday = (days + 4).rem_euclid(7) as usize;
    let hour = (f[3] + 11) % 12 + 1;
    let half = if f[3] >= 12 { "PM" } else { "AM" };
    let mut b = Vec::with_capacity(format.len() * 2);
    let mut at = format.iter();
    while let Some(&c) = at.next() {
        let Some(&c) = at.as_slice().first().filter(|_| c == b'%') else {
            b.push(c);
            continue;
        };
        at.next();
        let no_day = datetime::is_zero_date(v) || f[1] == 0 || f[0] == 0 && c != b'b' && c != b'M';
        if no_day && b"abMWjUuVvXxw".contains(&c) {
            return Ok(Value::NULL); // there is no such day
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
    let scale = if a.t.kind == Kind::Datetime {
        a.t.scale
    } else if !a.t.is_text() {
        0
    } else {
        match a.known() {
            Some(v) if datetime::parse_loose_datetime(v.s, 6, false).is_some() => {
                let point = v.s.iter().position(|&c| c == b'.');
                point.map_or(0, |p| (v.s.len() - p - 1).min(6) as u8)
            }
            _ => 6,
        }
    };
    let t = if scale > 0 {
        Type::of(Kind::Decimal)
            .length(12 + scale as u32)
            .scale(scale)
    } else {
        Type::of(Kind::Int)
    };
    let mut args = args;
    args.push(Expr::info(scale as i64));
    Ok(b.strict(
        t,
        |cx, arena, a| {
            let scale = a[1].n as u8;
            let us = real_time(cx, &a[0], Called::Datetime)?
                .map(|v| datetime::to_micros(&v))
                .filter(|us| (0..=LAST_UNIX_TIME).contains(&us.div_euclid(SECOND)))
                .unwrap_or(0);
            if scale == 0 {
                return Ok(Value::int(us / SECOND));
            }
            let d = Value::number_of(Kind::Decimal, 6, us as u64);
            Ok(decimal::rescale(&d, scale, arena))
        },
        args,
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
    Ok(b.strict(
        t,
        |_, arena, a| {
            let f = to_number(&a[0], arena).as_float();
            if !(0.0..=LAST_UNIX_TIME as f64).contains(&f) {
                return Ok(Value::NULL);
            }
            let us = f.floor() as i64 * SECOND + ((f % 1.0) * 1e6 + 0.5) as i64;
            if a[1].is_integer() {
                return Ok(datetime::from_micros(us, a[1].n as u8));
            }
            format_time(&datetime::from_micros(us, 6), a[1].text(arena), arena)
        },
        args,
    ))
}

/// A unit in months or microseconds.
fn unit_of(u: Unit) -> Option<(i64, i64)> {
    Some(match u {
        Unit::Microsecond => (0, 1),
        Unit::Second => (0, SECOND),
        Unit::Minute => (0, 60 * SECOND),
        Unit::Hour => (0, 3600 * SECOND),
        Unit::Day => (0, DAY),
        Unit::Week => (0, 7 * DAY),
        Unit::Month => (1, 0),
        Unit::Quarter => (3, 0),
        Unit::Year => (12, 0),
        _ => return None,
    })
}

/// DATE_ADD(e, INTERVAL amount unit), or DATE_SUB if `negative` is set.
pub fn add_interval(
    b: &mut Build,
    e: Expr,
    amount: Expr,
    unit: Unit,
    negative: bool,
) -> Result<Expr> {
    let Some((months, us)) = unit_of(unit) else {
        return Err(unsupported("intervals of several units"));
    };
    if e.t.kind == Kind::Time {
        return Err(unsupported("adding an interval to a TIME"));
    }
    // Dates remain dates unless hours or less are added; text remains text.
    let whole_days = months > 0 || us % DAY == 0;
    let fraction = us == 1
        || us == SECOND
            && (amount.t.scale > 0 || amount.t.is_text() || amount.t.kind == Kind::Float);
    let mut t = Type::of(Kind::Datetime).scale(e.t.scale.min(6));
    if e.t.kind == Kind::Date && whole_days {
        t.kind = Kind::Date;
    } else if e.t.is_time() && fraction {
        t.scale = if us == 1 || amount.t.kind != Kind::Decimal {
            6
        } else {
            e.t.scale.max(amount.t.scale).min(6)
        };
    } else if !e.t.is_time() {
        t = Type {
            collation: b.text,
            ..Type::of(Kind::String).length(26)
        };
    }
    let args = vec![
        e,
        amount,
        Expr::info(months * if negative { -1 } else { 1 }),
        Expr::info(us * if negative { -1 } else { 1 }),
        Expr::info(t.packed()),
    ];
    Ok(b.strict(t, added, args))
}

fn added<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let (months, us) = (a[2].as_int(), a[3].as_int());
    let at = if months != 0 {
        let n = whole(&a[1], arena);
        if n.saturating_abs() > 120_000 {
            return Ok(Value::NULL);
        }
        add_months(&v, n * months)
    } else {
        let mut n = to_number(&a[1], arena).as_float();
        if us.abs() != SECOND {
            n = whole(&a[1], arena) as f64; // only seconds can have a fraction
        }
        let n = n * us as f64;
        if n.abs() > 4e17 {
            return Ok(Value::NULL);
        }
        datetime::to_micros(&v) + n.round() as i64
    };
    let year = datetime::fields(&datetime::from_micros(at, 0))[0];
    let days = at.div_euclid(DAY);
    if days < day_of(1, 1, 1) || !(1..=9999).contains(&year) {
        return Ok(Value::NULL);
    }
    let t = Type::unpacked(a[4].n);
    if t.kind != Kind::String {
        let out = datetime::from_micros(at, t.scale);
        return Ok(if t.kind == Kind::Date {
            datetime::to_date(&out)
        } else {
            out
        });
    }
    let text = trim(a[0].text(arena));
    let whole_days = months != 0 || us % DAY == 0;
    let digits = text.iter().all(u8::is_ascii_digit);
    let mut out = datetime::from_micros(at, 6);
    if whole_days && !text.contains(&b':') && (text.len() < 12 || !digits) {
        out = datetime::to_date(&out);
    }
    let out = out.text(arena);
    Ok(Value::string(out.strip_suffix(b".000000").unwrap_or(out)))
}

/// Keeps the day of the month if the new month has it, else takes its last day.
fn add_months(v: &Value, n: i64) -> i64 {
    let f = datetime::fields(v);
    let (year, month) = (f[0], f[1] + n);
    let first = day_of(year, month, 1);
    let last = day_of(year, month + 1, 1) - first;
    (first + f[2].min(last) - 1) * DAY + datetime::to_micros(v).rem_euclid(DAY)
}

fn named<'a>(i: Value<'a>, names: &[&'static str]) -> Result<Value<'a>> {
    Ok(match names.get(i.as_int().max(0) as usize) {
        Some(n) if !i.is_null() => Value::string(n.as_bytes()),
        _ => Value::NULL,
    })
}

/// TIMESTAMPDIFF(unit, from, to): how many whole units are between two times.
pub fn difference(b: &mut Build, unit: Unit, from: Expr, to: Expr) -> Result<Expr> {
    let Some((months, us)) = unit_of(unit) else {
        return Err(unsupported("intervals of several units"));
    };
    if from.t.kind == Kind::Time || to.t.kind == Kind::Time {
        return Err(unsupported("TIMESTAMPDIFF of a TIME"));
    }
    let args = vec![from, to, Expr::info(months), Expr::info(us)];
    Ok(b.strict(Type::of(Kind::Int), between, args))
}

fn between<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let Some(from) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let Some(to) = real_time(cx, &a[1], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let (months, us) = (a[2].as_int(), a[3].as_int());
    let (x, y) = (datetime::to_micros(&from), datetime::to_micros(&to));
    if months == 0 {
        return Ok(Value::int((y - x) / us));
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
    Ok(Value::int(sign * (n / months)))
}

/// EXTRACT(unit FROM e)
pub fn extract(b: &mut Build, unit: Unit, e: Expr) -> Result<Expr> {
    let name = match unit {
        Unit::Year => "year",
        Unit::Month => "month",
        Unit::Day => "dayofmonth",
        Unit::Week => "week",
        Unit::Quarter => "quarter",
        Unit::Hour => "hour",
        Unit::Minute => "minute",
        Unit::Second => "second",
        Unit::Microsecond => "microsecond",
        _ => return Err(unsupported("EXTRACT of several units")),
    };
    if e.t.kind == Kind::Time || e.t.is_text() && matches!(name, "hour" | "minute" | "second") {
        return Err(unsupported("EXTRACT from a TIME"));
    }
    match super::find(name) {
        Some(f) => super::call(b, f, name, vec![e]),
        None => Err(unsupported("this unit")),
    }
}
