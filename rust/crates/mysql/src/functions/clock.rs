//! Functions of times and time zones, and those that read texts as times.

use super::date::{
    Called, DAY, LAST_UNIX_TIME, MONTHS, SECOND, WEEKDAYS, as_clock, as_time, day_of, first_day,
    format_parts, real_time,
};
use super::encode::integer;
use super::interval::{text_of_time, written};
use super::{Entry, Returns, entry, special};
use crate::error::error;
use crate::expr::{Build, Expr, PER_ROW};
use crate::front::{Cx, Front, conversion, doubtful, truncated};
use crate::types::Type;
use crate::value::{date_digits, entire, number_in, printable, to_number, today, trim};
use fundb_engine::{Ready, Result};
use fundb_parser::GetFormatSelectorType as Selector;
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use jiff::Timestamp;
use jiff::tz::{AmbiguousOffset, Offset, TimeZone};

pub const TABLE: &[Entry] = &[
    special("utc_date", 0, 0, |b, args| {
        let t = Type::of(Kind::Date).always();
        Ok(b.session(
            t,
            |cx, _, _| {
                let now = cx.front::<Front>()?.now;
                Ok(datetime::to_date(&datetime::from_micros(now, 0)))
            },
            args,
            0,
        ))
    }),
    special("utc_time", 0, 1, |b, args| now(b, args, "utc_time", 0)),
    special("utc_timestamp", 0, 1, |b, args| {
        now(b, args, "utc_timestamp", DATE)
    }),
    special("curtime", 0, 1, |b, args| now(b, args, "curtime", LOCAL)),
    special("current_time", 0, 1, |b, args| {
        now(b, args, "curtime", LOCAL)
    }),
    special("now", 0, 1, |b, args| now(b, args, "now", DATE | LOCAL)),
    special("localtime", 0, 1, |b, args| {
        now(b, args, "now", DATE | LOCAL)
    }),
    special("localtimestamp", 0, 1, |b, args| {
        now(b, args, "now", DATE | LOCAL)
    }),
    special("sysdate", 0, 1, |b, args| {
        now(b, args, "sysdate", DATE | LOCAL | REAL)
    }),
    special("curdate", 0, 0, |b, args| Ok(today_here(b, args))),
    special("current_date", 0, 0, |b, args| Ok(today_here(b, args))),
    special("time", 1, 1, |b, args| {
        let t = Type::of(Kind::Time).scale(scale_of(&args[0]));
        let args = scaled(args, t);
        Ok(b.strict(
            t,
            |cx, arena, a| {
                let v = as_clock(cx, &a[0])?;
                Ok(v.map_or(Value::NULL, |v| round_time(v, a[1].n as u8, arena)))
            },
            args,
        ))
    }),
    special("timestamp", 1, 2, |b, mut args| {
        let scale = args.iter().map(scale_of).max().unwrap_or(0);
        let t = Type::of(Kind::Datetime).scale(scale);
        if args.len() > 1 || !args[0].t.is_time() {
            let t = Type::of(Kind::Datetime).scale(6);
            let first = args.remove(0);
            args.insert(0, as_date(b, first, t, true, None));
        }
        Ok(b.ready(t, Stamp(scale), args, true))
    }),
    special("addtime", 2, 2, |b, args| Ok(add_time(b, args, 1))),
    special("subtime", 2, 2, |b, args| Ok(add_time(b, args, -1))),
    special("timediff", 2, 2, |b, args| {
        let t = Type::of(Kind::Time).scale(scale_of(&args[0]).max(scale_of(&args[1])));
        let args = scaled(args, t);
        Ok(b.strict(t, time_difference, args))
    }),
    special("maketime", 3, 3, |b, args| {
        let t = Type::of(Kind::Time).scale(scale_of_number(&args[2]));
        let args = scaled(args, t);
        Ok(b.strict(t, make_time, args))
    }),
    special("sec_to_time", 1, 1, |b, args| {
        let t = Type::of(Kind::Time).scale(scale_of_number(&args[0]));
        let args = scaled(args, t);
        Ok(b.strict(
            t,
            |cx, arena, a| {
                let us = seconds(cx, &a[0], arena)?;
                let shown = a[0].text(arena);
                clamped(cx, us, a[1].n as u8, || printable(shown))
            },
            args,
        ))
    }),
    entry(
        "time_format",
        2,
        2,
        Returns::Maybe(Type::of(Kind::String).length(64)),
        |cx, arena, a| {
            let format = a[1].text(arena);
            match moment_of(cx, &a[0], Called::Datetime)? {
                None => Ok(Value::NULL),
                Some(Moment::Date(us)) => {
                    let f = datetime::fields(&datetime::from_micros(us, 6));
                    format_parts(f, Some(false), format, arena)
                }
                Some(Moment::Time(us)) => {
                    let n = us.abs();
                    let s = n / SECOND;
                    let f = [0, 0, 0, s / 3600, s / 60 % 60, s % 60, n % SECOND];
                    format_parts(f, Some(us < 0), format, arena)
                }
            }
        },
    ),
    special("convert_tz", 3, 3, |b, args| {
        let t = Type::of(Kind::Datetime).scale(scale_of(&args[0]));
        let zone = |e: &Expr| match e.value() {
            Some(v) if v.is_text() => Zone::Known(zone_named(v.s)),
            _ => Zone::Later,
        };
        let f = Converted {
            from: zone(&args[1]),
            to: zone(&args[2]),
            scale: t.scale,
        };
        Ok(b.ready(t, f, args, true))
    }),
    special("str_to_date", 2, 2, |b, args| {
        let format = args[1].value().filter(|v| !v.is_null());
        let known = format.is_some();
        let format = format.map_or(vec![], |f| f.text(&Arena::new(0)).to_vec());
        let (date, time, fraction) = parts_of(&format);
        let kind = match (date, time) {
            _ if !known => Kind::Datetime,
            (true, true) => Kind::Datetime,
            (false, true) => Kind::Time,
            _ => Kind::Date,
        };
        let scale = if fraction || !known { 6 } else { 0 };
        let t = Type::of(kind).scale(scale);
        let f = Reader {
            format: known.then(|| format.into()),
            kind,
            scale,
        };
        Ok(b.ready(t, f, args, true))
    }),
    entry("period_add", 2, 2, Returns::Count, |cx, arena, a| {
        let n = months(cx, &a[0], "period_add", arena)?;
        let n = n.wrapping_add(integer(cx, &a[1], arena)?);
        let period = (n / 12).wrapping_mul(100).wrapping_add(n % 12 + 1);
        Ok(Value::int(period as i64))
    }),
    entry("period_diff", 2, 2, Returns::Count, |cx, arena, a| {
        let x = months(cx, &a[0], "period_diff", arena)?;
        let y = months(cx, &a[1], "period_diff", arena)?;
        Ok(Value::int(x.wrapping_sub(y) as i64))
    }),
];

const DATE: i64 = 1;
const LOCAL: i64 = 2;
/// The time at which it is asked for, not that at which the statement began.
const REAL: i64 = 4;

fn now(b: &mut Build, args: Vec<Expr>, name: &str, how: i64) -> Result<Expr> {
    let scale = match args.first().map(|a| (a.t, a.value())) {
        None => 0,
        Some((_, Some(v))) if v.is_integer() && v.n <= 6 => v.n as u8,
        Some((_, Some(v))) if v.is_integer() => {
            return Err(error(
                1426,
                format!(
                    "Too-big precision {} specified for '{name}'. Maximum is 6.",
                    v.n
                ),
            ));
        }
        Some(_) => return Err(error(1210, format!("Incorrect arguments to {name}"))),
    };
    let kind = if how & DATE != 0 {
        Kind::Datetime
    } else {
        Kind::Time
    };
    let deps = if how & REAL != 0 { PER_ROW } else { 0 };
    let args = vec![Expr::info(scale as i64), Expr::info(how)];
    Ok(b.session(Type::of(kind).scale(scale).always(), moment, args, deps))
}

/// The time at which the statement began.
pub fn at_start(b: &Build, scale: u8, utc: bool) -> Expr {
    let how = if utc { DATE } else { DATE | LOCAL };
    let args = vec![Expr::info(scale as i64), Expr::info(how)];
    let t = Type::of(Kind::Datetime).scale(scale).always();
    b.session(t, moment, args, 0)
}

fn moment<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let front = cx.front::<Front>()?;
    let how = a[1].as_int();
    let mut us = match how & REAL {
        0 => front.now,
        _ => crate::variables::clock() + cx.pause.as_micros() as i64,
    };
    if how & LOCAL != 0 {
        us = local(&front.zone, us);
    }
    let v = datetime::from_micros(us, a[0].n as u8);
    Ok(match how & DATE {
        0 => datetime::time_of_day(&v),
        _ => v,
    })
}

fn today_here(b: &Build, args: Vec<Expr>) -> Expr {
    b.session(
        Type::of(Kind::Date).always(),
        |cx, _, _| {
            let front = cx.front::<Front>()?;
            let now = local(&front.zone, front.now);
            Ok(datetime::to_date(&datetime::from_micros(now, 0)))
        },
        args,
        0,
    )
}

/// The time in a zone for microseconds since 1970 in UTC, as if it were one in UTC.
pub fn local(zone: &TimeZone, us: i64) -> i64 {
    if *zone == TimeZone::UTC {
        return us;
    }
    let Ok(at) = Timestamp::from_second(us.div_euclid(SECOND)) else {
        return us;
    };
    us + zone.to_offset(at).seconds() as i64 * SECOND
}

/// The reverse. A time that a zone does not have, as its clocks were set forward, is that of the
/// change. Of two it is the first one.
pub fn global(zone: &TimeZone, us: i64) -> i64 {
    if *zone == TimeZone::UTC {
        return us;
    }
    let s = us.div_euclid(SECOND);
    let Ok(civil) = Timestamp::from_second(s).map(|t| Offset::UTC.to_datetime(t)) else {
        return us;
    };
    let offset = |o: Offset| o.seconds() as i64 * SECOND;
    match zone.to_ambiguous_timestamp(civil).offset() {
        AmbiguousOffset::Unambiguous { offset: o } => us - offset(o),
        AmbiguousOffset::Fold { before, .. } => us - offset(before),
        AmbiguousOffset::Gap { before, .. } => {
            let at = us - offset(before);
            let change = Timestamp::from_second(at.div_euclid(SECOND) + 1)
                .ok()
                .and_then(|t| zone.preceding(t).next());
            let fraction = us.rem_euclid(SECOND);
            change.map_or(at, |t| t.timestamp().as_second() * SECOND + fraction)
        }
    }
}

/// The last moment at which the clocks of a zone show a time, which only differs from `global` if
/// they were set back.
pub fn global_last(zone: &TimeZone, us: i64) -> i64 {
    let first = global(zone, us);
    let civil = Timestamp::from_microsecond(us).map(|t| Offset::UTC.to_datetime(t));
    match civil.map(|c| zone.to_ambiguous_timestamp(c).offset()) {
        Ok(AmbiguousOffset::Fold { after, .. }) => us - after.seconds() as i64 * SECOND,
        _ => first,
    }
}

fn moved<'a>(v: &Value<'a>, to: impl FnOnce(i64) -> i64) -> Value<'a> {
    if !v.is_time() || datetime::is_zero_date(v) || !datetime::is_real_date(v) {
        return *v;
    }
    datetime::from_micros(to(datetime::to_micros(v)), v.scale)
}

/// A value of a TIMESTAMP column, which is in UTC, as the session sees it.
pub fn to_session<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(local_value(&cx.front::<Front>()?.zone, &a[0]))
}

pub fn local_value<'a>(zone: &TimeZone, v: &Value<'a>) -> Value<'a> {
    moved(v, |us| local(zone, us))
}

/// The reverse, and whether the time zone has that time.
pub fn to_utc<'a>(zone: &TimeZone, v: &Value<'a>) -> (Value<'a>, bool) {
    let out = moved(v, |us| global(zone, us));
    (out, moved(&out, |us| local(zone, us)).n == v.n)
}

/// A limit for a TIMESTAMP column in UTC. All rows that are within the limit in the session are
/// within this one, which can have more where the clocks of the zone were set.
pub fn limit_in_utc<'a>(zone: &TimeZone, v: &Value<'a>, upper: bool) -> Value<'a> {
    moved(&Value { scale: 6, ..*v }, |us| match upper {
        true => global_last(zone, us),
        false => match global(zone, us) {
            at if local(zone, at) != us => at - 1,
            at => at,
        },
    })
}

/// The zone with a name of the database of zones, or with an offset like +02:00.
pub fn zone_named(name: &[u8]) -> Option<TimeZone> {
    let name = std::str::from_utf8(name).ok()?;
    if name.eq_ignore_ascii_case("SYSTEM") {
        return Some(TimeZone::UTC);
    }
    let Some(rest) = name.strip_prefix(['+', '-']) else {
        return TimeZone::get(name).ok();
    };
    let (h, m) = rest.split_once(':')?;
    let digits =
        |s: &str, low| (low..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h, 1) || !digits(m, 2) {
        return None;
    }
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    let n = (h * 60 + m) * if name.starts_with('-') { -1 } else { 1 };
    let good = m < 60 && (-(13 * 60 + 59)..=14 * 60).contains(&n);
    let offset = Offset::from_seconds(n * 60).ok().filter(|_| good)?;
    Some(TimeZone::fixed(offset))
}

/// The digits of a second that a value has if it is used as a time.
pub fn scale_of(e: &Expr) -> u8 {
    match e.t.kind {
        Kind::Datetime | Kind::Time => e.t.scale,
        Kind::Date | Kind::Null => 0,
        Kind::String | Kind::Bytes => match e.value() {
            Some(v) if v.is_null() => 0,
            Some(v) => {
                let s = trim(v.s);
                let good = s.iter().any(u8::is_ascii_digit)
                    && s.iter().take_while(|c| !c.is_ascii_alphabetic()).count() > 1;
                let point = s.iter().position(|&c| c == b'.');
                match point {
                    _ if !good => 6,
                    None => 0,
                    Some(p) => {
                        let digits = s[p + 1..].iter().take_while(|c| c.is_ascii_digit());
                        digits.count().min(6) as u8
                    }
                }
            }
            None => 6,
        },
        _ => scale_of_number(e),
    }
}

pub fn scale_of_number(e: &Expr) -> u8 {
    match e.t.kind {
        Kind::Decimal | Kind::Time | Kind::Datetime => e.t.scale.min(6),
        Kind::Int | Kind::Uint | Kind::Null | Kind::Date => 0,
        _ => 6,
    }
}

fn scaled(mut args: Vec<Expr>, t: Type) -> Vec<Expr> {
    args.push(Expr::info(t.scale as i64));
    args
}

fn round_time<'a>(v: Value, scale: u8, arena: &'a Arena) -> Value<'a> {
    crate::convert::cut_fraction(&Value::number_of(v.kind, v.scale, v.n), scale, arena)
}

/// The microseconds of a number of seconds.
pub fn seconds(cx: &mut Cx, v: &Value, arena: &Arena) -> Result<i64> {
    if v.is_text() && !entire(v.s, true) {
        truncated(cx, "DECIMAL", v)?;
    }
    let v = v.copied_to(arena)?;
    let n = if v.is_text() && !(v.kind == Kind::Bytes && v.scale == 1) {
        number_in(&v, arena)
    } else {
        to_number(&v, arena)
    };
    if let Some(d) = decimal::from_number(&n, arena) {
        let d = decimal::rescale(&d, 6, arena);
        if let decimal::Num::Small(n) = decimal::unscaled(&d) {
            return Ok(n.clamp(-FAR as i128, FAR as i128) as i64);
        }
    }
    Ok(if n.as_float() < 0.0 { -FAR } else { FAR })
}

/// Further than any time.
const FAR: i64 = 1 << 60;
const LONGEST: i64 = datetime::MAX_TIME;

/// A TIME of so many microseconds, with a warning if it is cut to the longest one.
fn clamped<'a>(
    cx: &mut Cx,
    us: i64,
    scale: u8,
    shown: impl FnOnce() -> String,
) -> Result<Value<'a>> {
    if us.abs() > LONGEST {
        conversion(cx, format!("Truncated incorrect time value: '{}'", shown()))?;
    }
    Ok(datetime::time_value(us, scale))
}

/// The value is NULL as it is further than its type goes.
pub fn beyond<'a>(cx: &mut Cx, kind: &str) -> Result<Value<'a>> {
    doubtful(
        cx,
        6527,
        format!("{kind} value is out of range in 'expression'"),
    )?;
    Ok(Value::NULL)
}

pub fn overflow<'a>(cx: &mut Cx) -> Result<Value<'a>> {
    doubtful(
        cx,
        1441,
        "Datetime function: datetime field overflow".into(),
    )?;
    Ok(Value::NULL)
}

/// Whether microseconds since 1970 are a moment of the years 0 to 9999.
pub fn in_calendar(us: i64) -> bool {
    (first_day(0) * DAY..first_day(10_000) * DAY).contains(&us)
}

#[derive(Debug)]
struct Stamp(u8);

impl Ready for Stamp {
    fn call<'a>(&self, cx: &mut Cx<'_>, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        if a.len() == 1 && a[0].is_time() && !datetime::is_real_date(&a[0]) {
            return Ok(match cx.front::<Front>()?.modes.refuse(&a[0]) {
                true => Value::NULL,
                false => Value::number_of(Kind::Datetime, self.0, a[0].n),
            });
        }
        let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
            return Ok(Value::NULL);
        };
        let mut us = datetime::to_micros(&v);
        if let Some(t) = a.get(1) {
            let Some(t) = as_clock(cx, t)? else {
                return Ok(Value::NULL);
            };
            us += t.as_int();
        }
        if !in_calendar(us) {
            return beyond(cx, "DATETIME");
        }
        Ok(datetime::from_micros(us, self.0))
    }
}

/// Whether a text begins with a date, and not with hours.
pub fn has_date(s: &[u8]) -> bool {
    let s = trim(s);
    s.iter().skip(1).take(10).any(|&c| c == b'-')
        || s.len() >= 12 && datetime::parse_loose_datetime(s, 6, false).is_some()
}

/// A value as a date with a time, or as a time, whichever it is.
pub enum Moment {
    Date(i64),
    Time(i64),
}

fn moment_of(cx: &mut Cx, v: &Value, called: Called) -> Result<Option<Moment>> {
    let (text, arena) = (&mut vec![], Arena::new(1 << 10));
    let mut large = false; // too large for a time
    let v = match v.kind {
        Kind::Time => return Ok(Some(Moment::Time(v.as_int()))),
        Kind::Date | Kind::Datetime => {
            return Ok(real_time(cx, v, called)?.map(|v| Moment::Date(datetime::to_micros(&v))));
        }
        Kind::String | Kind::Bytes => v,
        _ => {
            large = v.as_float() > 8_385_959.0;
            *text = match large {
                true => date_digits(v),
                false => v.text(&arena).to_vec(),
            };
            &Value::string(text)
        }
    };
    if has_date(v.s) || large {
        let v = real_time(cx, v, called)?;
        return Ok(v.map(|v| Moment::Date(datetime::to_micros(&v))));
    }
    if !v.s.iter().any(u8::is_ascii_digit) {
        conversion(
            cx,
            format!("Incorrect datetime value: '{}'", printable(v.s)),
        )?;
        return Ok(None);
    }
    Ok(as_clock(cx, v)?.map(|v| Moment::Time(v.as_int())))
}

/// ADDTIME, and SUBTIME with -1.
fn add_time(b: &Build, mut args: Vec<Expr>, sign: i64) -> Expr {
    let scale = scale_of(&args[0]).max(scale_of(&args[1]));
    let t = match args[0].t.kind {
        Kind::Time => Type::of(Kind::Time).scale(scale),
        Kind::Date | Kind::Datetime => Type::of(Kind::Datetime).scale(scale),
        _ => text_of_time(b),
    };
    args.extend([Expr::info(sign), Expr::info(t.packed())]);
    b.strict(t, time_added, args)
}

fn time_added<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let t = Type::unpacked(a[3].n);
    let Some(from) = moment_of(cx, &a[0], Called::Either)? else {
        return Ok(Value::NULL);
    };
    let Some(more) = as_clock(cx, &a[1])? else {
        return Ok(Value::NULL);
    };
    let more = more.as_int() * a[2].as_int();
    let v = match from {
        Moment::Date(us) => {
            let us = us + more;
            if !in_calendar(us) {
                return beyond(cx, "DATETIME");
            }
            datetime::from_micros(us, t.scale.max(6 * (t.kind == Kind::String) as u8))
        }
        Moment::Time(us) => {
            let us = us + more;
            if us.abs() > LONGEST {
                let none = beyond(cx, "TIME")?;
                if t.kind != Kind::String {
                    return Ok(none);
                }
            }
            datetime::time_value(us, t.scale.max(6 * (t.kind == Kind::String) as u8))
        }
    };
    if t.kind != Kind::String {
        return Ok(v);
    }
    Ok(written(&v, arena))
}

fn time_difference<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let Some(x) = moment_of(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let Some(y) = moment_of(cx, &a[1], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let us = match (x, y) {
        (Moment::Date(x), Moment::Date(y)) | (Moment::Time(x), Moment::Time(y)) => x - y,
        _ => return Ok(Value::NULL),
    };
    clamped(cx, us, a[2].n as u8, || {
        let (sign, s) = (if us < 0 { "-" } else { "" }, us.abs() / SECOND);
        format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    })
}

fn make_time<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (h, m) = (integer(cx, &a[0], arena)?, integer(cx, &a[1], arena)?);
    let negative = a[0].kind != Kind::Uint && (h as i64) < 0;
    let us = seconds(cx, &a[2], arena)?;
    if m > 59 || !(0..60 * SECOND).contains(&us) {
        return Ok(Value::NULL);
    }
    let h = if negative { h.wrapping_neg() } else { h };
    let total = (h.min(100_000) as i64 * 3600 + m as i64 * 60) * SECOND + us;
    let total = if negative { -total } else { total };
    clamped(cx, total, a[3].n as u8, || {
        format!("{h}:{m:02}:{:02}", us / SECOND)
    })
}

/// The months since the year 0 of a period such as 202701 or 2701.
fn months(cx: &mut Cx, v: &Value, name: &str, arena: &Arena) -> Result<u64> {
    let n = integer(cx, v, arena)?;
    let (year, month) = (n / 100, n % 100);
    if n as i64 <= 0 || !(1..=12).contains(&month) {
        return Err(error(1210, format!("Incorrect arguments to {name}")));
    }
    let year = match year {
        0..70 => year + 2000,
        70..100 => year + 1900,
        y => y,
    };
    Ok(year * 12 + month - 1)
}

/// The format of a date or time in a country.
pub fn get_format(b: &mut Build, of: Selector, name: Expr) -> Expr {
    let t = Type {
        collation: b.text,
        ..Type::of(Kind::String).length(17)
    };
    let which = match of {
        Selector::Date => 0,
        Selector::Time => 1,
        _ => 2,
    };
    b.strict(
        t,
        |_, arena, a| {
            const FORMATS: [[&str; 3]; 4] = [
                ["%m.%d.%Y", "%h:%i:%s %p", "%Y-%m-%d %H.%i.%s"],
                ["%Y-%m-%d", "%H:%i:%s", "%Y-%m-%d %H:%i:%s"],
                ["%d.%m.%Y", "%H.%i.%s", "%Y-%m-%d %H.%i.%s"],
                ["%Y%m%d", "%H%i%s", "%Y%m%d%H%i%s"],
            ];
            let row = match &a[0].text(arena).to_ascii_uppercase()[..] {
                b"USA" => 0,
                b"JIS" | b"ISO" => 1,
                b"EUR" => 2,
                b"INTERNAL" => 3,
                _ => return Ok(Value::NULL),
            };
            Ok(Value::string(FORMATS[row][a[1].n as usize].as_bytes()))
        },
        vec![name, Expr::info(which)],
    )
}

#[derive(Debug)]
enum Zone {
    /// None if there is no such zone.
    Known(Option<TimeZone>),
    /// The argument is not constant.
    Later,
}

#[derive(Debug)]
struct Converted {
    from: Zone,
    to: Zone,
    scale: u8,
}

impl Ready for Converted {
    fn call<'a>(&self, cx: &mut Cx<'_>, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let of = |z: &Zone, v: &Value<'a>| match z {
            Zone::Known(z) => z.clone(),
            Zone::Later => zone_named(v.text(arena)),
        };
        let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
            return Ok(Value::NULL);
        };
        let Some((from, to)) = of(&self.from, &a[1]).zip(of(&self.to, &a[2])) else {
            return Ok(Value::NULL);
        };
        let us = datetime::to_micros(&v);
        let at = global(&from, us);
        // What MySQL does not have as seconds since 1970 stays as it is.
        let us = match at.div_euclid(SECOND) {
            1..=LAST_UNIX_TIME => local(&to, at),
            _ => us,
        };
        Ok(datetime::from_micros(us, self.scale))
    }
}

/// Whether a format has parts of a date, parts of a time, and a fraction.
fn parts_of(format: &[u8]) -> (bool, bool, bool) {
    let (mut date, mut time, mut fraction) = (false, false, false);
    let mut rest = format.iter();
    while let Some(c) = rest.next() {
        if *c != b'%' {
            continue;
        }
        match rest.next() {
            Some(b'f') => (time, fraction) = (true, true),
            Some(b'H' | b'h' | b'I' | b'i' | b'k' | b'l' | b'p' | b'r' | b'S' | b's' | b'T') => {
                time = true;
            }
            Some(
                b'a' | b'b' | b'c' | b'D' | b'd' | b'e' | b'j' | b'M' | b'm' | b'U' | b'u' | b'V'
                | b'v' | b'W' | b'w' | b'X' | b'x' | b'Y' | b'y',
            ) => date = true,
            _ => {}
        }
    }
    (date, time, fraction)
}

/// STR_TO_DATE
#[derive(Debug)]
struct Reader {
    /// Nothing if it is not constant.
    format: Option<Box<[u8]>>,
    kind: Kind,
    scale: u8,
}

/// What was read of a text.
#[derive(Default)]
struct Read {
    /// From the year to the microseconds.
    f: [i64; 7],
    /// The hour is one of twelve.
    half: bool,
    afternoon: bool,
    day_of_year: i64,
    /// From Monday as 1 to Sunday as 7.
    weekday: i64,
    /// The week, whether weeks begin on Monday, and whether the year is that of the week.
    week: Option<(i64, bool, bool)>,
    /// The year of the week, and whether weeks begin on Monday.
    week_year: Option<(i64, bool)>,
}

/// Takes a number of up to so many digits from the start.
pub fn digits(s: &mut &[u8], most: usize) -> Option<i64> {
    let n = s.iter().take(most).take_while(|c| c.is_ascii_digit());
    let n = n.count();
    let (number, rest) = s.split_at(n);
    *s = rest;
    (n > 0).then(|| number.iter().fold(0, |n, c| n * 10 + (c - b'0') as i64))
}

/// Takes the letters at the start, with which only one of some names may begin. If `short` is set
/// names have three letters.
fn name(s: &mut &[u8], names: &[&str], short: bool) -> Option<i64> {
    let letters = s.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    let size = letters;
    let begins = |n: &&str| {
        let n = if short { &n[..3] } else { n };
        let n = n.as_bytes().get(..size);
        n.is_some_and(|n| n.eq_ignore_ascii_case(&s[..size]))
    };
    let mut found = names.iter().enumerate().filter(|n| begins(n.1));
    let (i, _) = found.next().filter(|_| size > 0)?;
    if found.next().is_some() {
        return None;
    }
    *s = &s[size..];
    Some(i as i64)
}

fn year_of_two(y: i64) -> i64 {
    y + if y < 70 { 2000 } else { 1900 }
}

impl Read {
    /// Reads a text by a format, and returns what follows.
    fn read<'t>(&mut self, mut s: &'t [u8], format: &[u8]) -> Option<&'t [u8]> {
        let mut rest = format.iter();
        while let Some(&c) = rest.next() {
            while let [b' ' | b'\t'..=b'\r', more @ ..] = s {
                s = more;
            }
            if s.is_empty() {
                break;
            }
            if c == b'%' && !rest.as_slice().is_empty() {
                self.part(&mut s, *rest.next()?)?;
            } else if !c.is_ascii_whitespace() {
                s = s.strip_prefix(&[c])?;
            }
        }
        Some(s)
    }

    fn part(&mut self, s: &mut &[u8], c: u8) -> Option<()> {
        match c {
            b'Y' => {
                let before = s.len();
                let y = digits(s, 4)?;
                self.f[0] = if before - s.len() <= 2 {
                    year_of_two(y)
                } else {
                    y
                };
            }
            b'y' => self.f[0] = year_of_two(digits(s, 2)?),
            b'm' | b'c' => self.f[1] = digits(s, 2)?,
            b'M' => self.f[1] = name(s, &MONTHS, false)? + 1,
            b'b' => self.f[1] = name(s, &MONTHS, true)? + 1,
            b'd' | b'e' => self.f[2] = digits(s, 2)?,
            b'D' => {
                self.f[2] = digits(s, 2)?;
                *s = s.get(2..).unwrap_or_default();
            }
            b'h' | b'I' | b'l' => (self.f[3], self.half) = (digits(s, 2)?, true),
            b'H' | b'k' => self.f[3] = digits(s, 2)?,
            b'i' => self.f[4] = digits(s, 2)?,
            b's' | b'S' => self.f[5] = digits(s, 2)?,
            b'f' => {
                let before = s.len();
                let n = digits(s, 6)?;
                self.f[6] = n * 10i64.pow(6 - (before - s.len()) as u32);
            }
            b'p' => {
                let half = s.get(..2).filter(|_| self.half)?;
                self.afternoon = half.eq_ignore_ascii_case(b"PM");
                if !self.afternoon && !half.eq_ignore_ascii_case(b"AM") {
                    return None;
                }
                *s = &s[2..];
            }
            b'W' => self.weekday = (name(s, &WEEKDAYS, false)? + 6) % 7 + 1,
            b'a' => self.weekday = (name(s, &WEEKDAYS, true)? + 6) % 7 + 1,
            b'w' => {
                let day = digits(s, 1).filter(|&d| d < 7)?;
                self.weekday = (day + 6) % 7 + 1;
            }
            b'j' => self.day_of_year = digits(s, 3).filter(|n| (1..=366).contains(n))?,
            b'U' | b'u' | b'V' | b'v' => {
                let week = digits(s, 2)?;
                let strict = c.is_ascii_uppercase() && c == b'V' || c == b'v';
                if week > 53 || strict && week == 0 {
                    return None;
                }
                self.week = Some((week, c.is_ascii_lowercase(), strict));
            }
            b'X' | b'x' => self.week_year = Some((digits(s, 4)?, c == b'x')),
            b'r' => *s = self.read(s, b"%I:%i:%S %p")?,
            b'T' => *s = self.read(s, b"%H:%i:%S")?,
            b'.' => skip(s, u8::is_ascii_punctuation),
            b'@' => skip(s, u8::is_ascii_alphabetic),
            b'#' => skip(s, u8::is_ascii_digit),
            _ => return None,
        }
        Some(())
    }

    /// Puts the parts together, as far as they make sense.
    fn complete(&mut self) -> Option<()> {
        if self.half {
            if !(1..=12).contains(&self.f[3]) {
                return None;
            }
            self.f[3] = self.f[3] % 12 + if self.afternoon { 12 } else { 0 };
        }
        if self.day_of_year > 0 && self.f[0] == 0 {
            return None;
        }
        let mut day = (self.day_of_year > 0).then(|| first_day(self.f[0]) + self.day_of_year - 1);
        if let Some((week, monday, strict)) = self.week
            && self.weekday > 0
        {
            let year = match (strict, self.week_year) {
                (true, Some((y, m))) if m == monday => y,
                (false, None) => self.f[0],
                _ => return None,
            };
            // The first week is that of January 4 if weeks begin on Monday, or else the one that
            // begins with the first Sunday.
            let january = first_day(year);
            let start = if monday {
                january + 3 - (january + 3 + 3).rem_euclid(7)
            } else {
                january + (7 - (january + 4).rem_euclid(7)) % 7
            };
            let weekday = if monday {
                self.weekday - 1
            } else {
                self.weekday % 7
            };
            day = Some(start + (week - 1) * 7 + weekday);
        }
        if let Some(day) = day {
            if !(1..first_day(10_000)).contains(&(day - first_day(0))) {
                return None;
            }
            let f = datetime::fields(&datetime::from_micros(day * DAY, 0));
            self.f[..3].copy_from_slice(&f[..3]);
        }
        let most = [9999, 12, 31, 23, 59, 59, 999_999];
        let good = self.f.iter().zip(most).all(|(&n, most)| n <= most);
        good.then_some(())
    }
}

fn skip(s: &mut &[u8], what: fn(&u8) -> bool) {
    let n = s.iter().take_while(|c| what(c)).count();
    *s = &s[n..];
}

impl Ready for Reader {
    fn call<'a>(&self, cx: &mut Cx<'_>, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let s = a[0].text(arena);
        let format = match &self.format {
            Some(f) => f,
            None => a[1].text(arena),
        };
        let mut r = Read::default();
        let rest = r.read(s, format).filter(|_| r.complete().is_some());
        let value = rest.and_then(|rest| {
            let f = r.f;
            let time = ((f[3] * 60 + f[4]) * 60 + f[5]) * SECOND + f[6];
            if self.kind == Kind::Time {
                return Some((datetime::time_value(time, self.scale), rest));
            }
            let text = format!("{:04}-{:02}-{:02}", f[0], f[1], f[2]);
            let modes = &cx.front::<Front>().ok()?.modes;
            let (v, _) = datetime::parse_loose_datetime(text.as_bytes(), 0, modes.invalid_dates)?;
            let zero = f[1] == 0 || f[2] == 0;
            if zero && (modes.no_zero_in_date || f[..3] == [0; 3] && modes.no_zero_date) {
                return None;
            }
            let v = Value::number_of(Kind::Datetime, self.scale, v.n | clock_bits(f));
            Some((
                match self.kind {
                    Kind::Date => datetime::to_date(&v),
                    _ => v,
                },
                rest,
            ))
        });
        let Some((v, rest)) = value else {
            let text = format!(
                "Incorrect datetime value: '{}' for function str_to_date",
                printable(s)
            );
            doubtful(cx, 1411, text)?;
            return Ok(Value::NULL);
        };
        if !trim(rest).is_empty() {
            let kind = match self.kind {
                Kind::Time => "time",
                Kind::Date => "date",
                _ => "datetime",
            };
            truncated(cx, kind, &a[0])?;
        }
        Ok(v)
    }
}

/// The time in the number of a DATETIME.
fn clock_bits(f: [i64; 7]) -> u64 {
    let us = ((f[3] * 60 + f[4]) * 60 + f[5]) * SECOND + f[6];
    let with = datetime::from_micros(day_of(2000, 1, 1) * DAY + us, 6);
    let without = datetime::from_micros(day_of(2000, 1, 1) * DAY, 6);
    with.n - without.n
}

/// `strict` for functions of dates, for which a TIME is one of today, so that it is not computed
/// before the statement runs.
pub fn timed(b: &Build, t: Type, f: fundb_engine::Function, args: Vec<Expr>) -> Expr {
    if args.iter().any(|a| a.t.kind == Kind::Time) {
        b.session(t, f, args, 0)
    } else {
        b.strict(t, f, args)
    }
}

/// A value read as a DATE or DATETIME.
/// `exact` asks for a day of the calendar. What is no date becomes `other`.
pub fn as_date(b: &Build, e: Expr, t: Type, exact: bool, other: Option<Value>) -> Expr {
    if e.t.is_time() && e.t.kind == t.kind {
        return e;
    }
    let args = vec![
        e,
        Expr::info(t.packed()),
        Expr::info(exact as i64),
        other.map_or(Expr::info(0), |v| Expr::literal(&v)),
    ];
    let f: fundb_engine::Function = |cx, arena, a| {
        let t = Type::unpacked(a[1].n);
        let v = match a[2].n {
            0 => as_time(cx, &a[0], Called::Date)?,
            _ => real_time(cx, &a[0], Called::Datetime)?,
        };
        Ok(match v {
            None if a[0].is_null() => Value::NULL,
            None if a[3].kind == Kind::Int => Value::NULL,
            None => a[3],
            Some(v) if t.kind == Kind::Date => datetime::to_date(&v),
            Some(v) => round_time(
                Value::number_of(Kind::Datetime, v.scale, v.n),
                t.scale,
                arena,
            ),
        })
    };
    timed(b, t, f, args)
}

/// The time of day today for what needs a date.
pub fn of_today(cx: &Cx, v: &Value) -> Result<Value<'static>> {
    let front = cx.front::<Front>()?;
    Ok(today(v, local(&front.zone, front.now), 6))
}

#[cfg(test)]
mod tests {
    use super::super::date::week_of;
    use super::*;

    #[test]
    fn zones() {
        let zone = zone_named(b"Europe/Berlin").unwrap();
        let day = |y, m, d, h: i64| (day_of(y, m, d) * 24 + h) * 3600 * SECOND;
        assert_eq!(local(&zone, day(2026, 7, 1, 10)), day(2026, 7, 1, 12));
        assert_eq!(global(&zone, day(2026, 1, 1, 10)), day(2026, 1, 1, 9));
        // 02:00 does not exist on this day.
        assert_eq!(global(&zone, day(2026, 3, 29, 2)), day(2026, 3, 29, 1));
        assert!(zone_named(b"+14:01").is_none());
        assert_eq!(week_of(day_of(2026, 1, 1), 3).1, 1);
    }
}
