//! Functions of MariaDB that MySQL does not have, and those of its sql_mode=ORACLE, whose names
//! end in _oracle if MySQL has others with the same name. They are there in all modes.

use super::clock::timed;
use super::date::{Called, DAY, MONTHS, SECOND, WEEKDAYS, day_of, real_time};
use super::encode::{crc32c, integer, uuid_type, uuid_v4, uuid_v7};
use super::interval::add_interval;
use super::{Entry, MANY, Returns, call, entry, find, special, text_of};
use crate::error::{error, wrong_arguments};
use crate::expr::{Arm, Build, Expr, PER_ROW};
use crate::front::{Cx, Front, conversion, doubtful};
use crate::types::Type;
use crate::value::{printable, trim, whole};
use fundb_engine::Result;
use fundb_parser::TimeUnitType;
use fundb_store::{Arena, Kind, Value, datetime};
use md5::Digest;
use std::fmt::Write;

const TEXT: Returns = Returns::Maybe(Type::of(Kind::String).length(255));

pub const TABLE: &[Entry] = &[
    special("nvl", 2, 2, |b, args| other(b, "ifnull", args)),
    special("nvl2", 3, 3, |b, mut args| {
        let first = args.remove(0);
        args.insert(0, b.is_null(first, true));
        other(b, "if", args)
    }),
    special("lengthb", 1, 1, |b, args| other(b, "length", args)),
    special("chr", 1, 1, |b, args| {
        let t = Type::of(Kind::Bytes).length(4);
        let e = b.strict(
            t,
            |cx, arena, a| {
                let n = integer(cx, &a[0], arena)? as u32;
                let bytes = n.to_be_bytes();
                let zeros = bytes[..3].iter().take_while(|&&b| b == 0).count();
                Ok(Value::bytes(arena.copy(&bytes[zeros..])?))
            },
            args,
        );
        Ok(b.valid_text(e))
    }),
    special("add_months", 2, 2, |b, mut args| {
        let n = args.remove(1);
        add_interval(b, args.remove(0), n, TimeUnitType::Month, false)
    }),
    entry("crc32c", 1, 2, Returns::Count, |cx, arena, a| {
        let (from, text) = from_and_text(cx, arena, a)?;
        Ok(Value::int(crc32c(from, text) as i64))
    }),
    special("uuid_v4", 0, 0, |b, args| {
        Ok(b.session(uuid_type(b), uuid_v4, args, PER_ROW))
    }),
    special("uuid_v7", 0, 0, |b, args| {
        Ok(b.session(uuid_type(b), uuid_v7, args, PER_ROW))
    }),
    special("sys_guid", 0, 0, |b, args| {
        let t = uuid_type(b).length(32);
        let f: fundb_engine::Function = |cx, arena, a| {
            let id = uuid_v7(cx, arena, a)?;
            let digits: Vec<u8> = id.s.iter().copied().filter(|&c| c != b'-').collect();
            Ok(Value::string(arena.copy(&digits)?))
        };
        Ok(b.session(t, f, args, PER_ROW))
    }),
    special("password", 1, 1, |b, args| {
        let t = Type {
            collation: b.text,
            ..Type::of(Kind::String).length(41)
        };
        Ok(b.call(t, password, args))
    }),
    special("natural_sort_key", 1, 1, |b, args| {
        let mut t = text_of(&args);
        t.length = args[0].t.chars().saturating_mul(2);
        Ok(b.strict(t, natural_key, args))
    }),
    entry("to_char", 1, 2, TEXT, to_char),
    special("concat_operator_oracle", 1, MANY, |b, args| {
        let mut t = text_of(&args);
        t.length = args.iter().map(|a| a.t.chars()).sum();
        t.not_null = args.iter().any(|a| a.t.not_null);
        Ok(b.call(
            t,
            |cx, arena, a| {
                if a.iter().all(Value::is_null) {
                    return Ok(Value::NULL);
                }
                let parts = a.iter().filter(|v| !v.is_null()).map(|v| v.text(arena));
                super::text::together(cx, "concat", arena, parts)
            },
            args,
        ))
    }),
    special("decode_oracle", 3, MANY, decode),
    special("substr_oracle", 2, 3, |b, mut args| {
        // The position 0 is that of the first character.
        let t = Type::of(Kind::Int);
        args[1] = b.strict(
            t,
            |_, arena, a| {
                Ok(Value::int(
                    whole(&a[0], arena) + (whole(&a[0], arena) == 0) as i64,
                ))
            },
            vec![args[1].clone()],
        );
        no_text(b, "substring", args)
    }),
    special("trim_oracle", 1, 3, |b, mut args| {
        let side = args.get(2).and_then(Expr::value).map_or(0, |v| v.as_int());
        args.truncate(2);
        let of = args.remove(0);
        let what = args.pop();
        let what = what.unwrap_or_else(|| Expr::literal(&Value::string(b" ")));
        let e = super::trimmed(b, of, what, side != 2, side != 1);
        Ok(empty_is_null(b, e))
    }),
    special("ltrim_oracle", 1, 1, |b, args| no_text(b, "ltrim", args)),
    special("rtrim_oracle", 1, 1, |b, args| no_text(b, "rtrim", args)),
    special("lpad_oracle", 2, 3, |b, args| {
        no_text(b, "lpad", with_space(args))
    }),
    special("rpad_oracle", 2, 3, |b, args| {
        no_text(b, "rpad", with_space(args))
    }),
    special("replace_oracle", 3, 3, |b, mut args| {
        let with = args.remove(2);
        let what = args.remove(1);
        let what = null_is_empty(b, what)?;
        let with = null_is_empty(b, with)?;
        args.extend([what, with]);
        no_text(b, "replace", args)
    }),
    special("regexp_replace_oracle", 3, 3, |b, mut args| {
        let with = args.remove(2);
        args.push(null_is_empty(b, with)?);
        other(b, "regexp_replace", args)
    }),
    special("months_between", 2, 2, |b, args| {
        Ok(timed(b, Type::of(Kind::Float), months_between, args))
    }),
    special("trunc", 1, 2, |b, args| {
        Ok(timed(b, Type::of(Kind::Datetime), truncated_date, args))
    }),
    special("to_date", 2, 2, |b, args| {
        let has = |v: Value| v.s.to_ascii_uppercase().windows(2).any(|w| w == b"FF");
        let scale = if args[1].value().is_none_or(has) {
            6
        } else {
            0
        };
        let t = Type::of(Kind::Datetime).scale(scale);
        // What the format does not have is that of today.
        Ok(b.session(t, to_date, args, 0))
    }),
    entry(
        "to_number",
        1,
        2,
        Returns::Maybe(Type::of(Kind::Float)),
        |cx, arena, a| {
            let text = a[0].text(arena);
            let format = a.get(1).map_or(&b""[..], |f| f.text(arena));
            let (text, format) = (
                String::from_utf8_lossy(text),
                String::from_utf8_lossy(format),
            );
            if let Some(n) = number_by(&text, &format) {
                return Ok(Value::float(n));
            }
            let shown = format!(
                "Incorrect <number format>='{format}' value: '{text}' for function to_number"
            );
            doubtful(cx, 1411, shown)?;
            Ok(Value::NULL)
        },
    ),
];

fn password<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    if s.is_empty() || a[0].is_null() {
        return Ok(Value::string(b""));
    }
    let mut out = String::from("*");
    for b in sha1::Sha1::digest(sha1::Sha1::digest(s)) {
        let _ = write!(out, "{b:02X}"); // writing to a String does not fail
    }
    Ok(Value::string(arena.copy(out.as_bytes())?))
}

/// Calls a function of MySQL.
fn other(b: &mut Build, name: &str, args: Vec<Expr>) -> Result<Expr> {
    match find(name) {
        Some(f) => call(b, f, name, args),
        None => Err(wrong_arguments(name)),
    }
}

/// The checksum to go on from, if there is one, and the text.
pub fn from_and_text<'a>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<(u32, &'a [u8])> {
    Ok(match a {
        [from, text] => (integer(cx, from, arena)? as u32, text.text(arena)),
        _ => (0, a[0].text(arena)),
    })
}

fn empty_is_null(b: &Build, e: Expr) -> Expr {
    b.strict(
        e.t.nullable(),
        |_, _, a| Ok(if a[0].s.is_empty() { Value::NULL } else { a[0] }),
        vec![e],
    )
}

/// A function for texts for which one without characters is NULL.
fn no_text(b: &mut Build, name: &str, args: Vec<Expr>) -> Result<Expr> {
    let e = other(b, name, args)?;
    Ok(empty_is_null(b, e))
}

fn null_is_empty(b: &mut Build, e: Expr) -> Result<Expr> {
    other(b, "ifnull", vec![e, Expr::literal(&Value::string(b""))])
}

fn with_space(mut args: Vec<Expr>) -> Vec<Expr> {
    if args.len() == 2 {
        args.push(Expr::literal(&Value::string(b" ")));
    }
    args
}

/// DECODE(e, a, x, b, y, .., other): the value behind the first one that is equal to e, where
/// NULL is equal to NULL.
fn decode(b: &mut Build, mut args: Vec<Expr>) -> Result<Expr> {
    let of = args.remove(0);
    let other = match args.len() % 2 {
        0 => Expr::null(),
        _ => args.pop().unwrap_or_else(Expr::null),
    };
    b.with(of, |b, of| {
        let mut t = other.t;
        let mut arms = vec![];
        let mut rest = args.into_iter();
        while let (Some(key), Some(then)) = (rest.next(), rest.next()) {
            t = then.t.merge(t);
            let op = (fundb_engine::Cmp::Eq, true);
            let when = b.compare("<=>", op, of.clone(), key, crate::compare::Place::Lenient)?;
            arms.push(Arm {
                when,
                then: Some(then),
            });
        }
        Ok(b.case(arms, other, t))
    })
}

/// A text by which numbers in texts are sorted by their value: what is before each number tells
/// how many digits it has.
fn natural_key<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let mut out = Vec::with_capacity(s.len() * 2);
    let mut i = 0;
    while i < s.len() {
        let n = s[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let number = &s[i..i + n];
        i += n;
        let zeros = number[..n - 1].iter().take_while(|&&c| c == b'0').count();
        let number = &number[zeros..];
        match number.len() {
            n @ ..=9 => out.push(b'0' + n as u8 - 1),
            n @ ..=18 => out.extend([b'9', b'0' + n as u8 - 10]),
            n => out.extend(format!("99{n:09}").bytes()),
        }
        out.extend_from_slice(number);
    }
    Ok(Value::string(arena.copy(&out)?))
}

fn bad_format(rest: &[u8], function: &str) -> fundb_engine::Error {
    let rest = printable(rest);
    error(
        3047,
        format!(
            "Invalid argument error: date format not recognized at {rest} in function {function}."
        ),
    )
}

/// What the formats of TO_CHAR and TO_DATE are made of. What begins like another is before it.
const WORDS: [&str; 34] = [
    "SYYYY", "YYYY", "RRRR", "YYY", "MONTH", "HH24", "HH12", "A.M.", "P.M.", "A.D.", "B.C.", "MON",
    "DDD", "DAY", "FF1", "FF2", "FF3", "FF4", "FF5", "FF6", "YY", "RR", "MM", "MI", "DD", "DY",
    "HH", "SS", "FF", "AM", "PM", "AD", "BC", "Y",
];

/// Takes the next word of a format.
fn word(format: &mut &[u8]) -> Option<&'static str> {
    let begins = |w: &&&str| {
        let start = format.get(..w.len());
        start.is_some_and(|s| s.eq_ignore_ascii_case(w.as_bytes()))
    };
    let w = *WORDS.iter().find(begins)?;
    *format = &format[w.len()..];
    Some(w)
}

/// Takes a text in quotes.
fn quoted<'f>(format: &mut &'f [u8]) -> Option<&'f [u8]> {
    let rest = format.strip_prefix(b"\"")?;
    let end = rest.iter().position(|&c| c == b'"')?;
    *format = &rest[end + 1..];
    Some(&rest[..end])
}

fn to_char<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if !matches!(
        a[0].kind,
        Kind::Date | Kind::Datetime | Kind::Time | Kind::String | Kind::Bytes
    ) {
        return Err(error(
            3047,
            "Invalid argument error: data type of first argument must be type date/datetime/time \
             or string in function to_char.",
        ));
    }
    let mut format = a
        .get(1)
        .map_or(&b"YYYY-MM-DD HH24:MI:SS"[..], |f| f.text(arena));
    let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let f = datetime::fields(&v);
    let day = day_of(f[0], f[1], f[2]);
    let (month, weekday) = (
        MONTHS[f[1] as usize - 1],
        WEEKDAYS[(day + 4).rem_euclid(7) as usize],
    );
    let (hour, pm) = ((f[3] + 11) % 12 + 1, f[3] >= 12);
    let mut out = String::new();
    let mut width = 9;
    while let Some(&c) = format.first() {
        if let Some(s) = quoted(&mut format) {
            out += &String::from_utf8_lossy(s);
            continue;
        }
        if c.is_ascii_punctuation() || c == b' ' {
            out.push(c as char);
            format = &format[1..];
            continue;
        }
        if format.len() > 1 && format[..2].eq_ignore_ascii_case(b"FM") {
            (format, width) = (&format[2..], 9 - width);
            continue;
        }
        let rest = format;
        // Writing to a String does not fail.
        let _ = match word(&mut format).unwrap_or_default() {
            "YYYY" | "RRRR" => write!(out, "{:04}", f[0]),
            "YYY" => write!(out, "{:03}", f[0] % 1000),
            "YY" | "RR" => write!(out, "{:02}", f[0] % 100),
            "Y" => write!(out, "{}", f[0] % 10),
            "MONTH" => write!(out, "{month:width$}"),
            "MON" => write!(out, "{}", &month[..3]),
            "MM" => write!(out, "{:02}", f[1]),
            "DAY" => write!(out, "{weekday:width$}"),
            "DY" => write!(out, "{}", &weekday[..3]),
            "DD" => write!(out, "{:02}", f[2]),
            "HH24" => write!(out, "{:02}", f[3]),
            "HH12" | "HH" => write!(out, "{hour:02}"),
            "MI" => write!(out, "{:02}", f[4]),
            "SS" => write!(out, "{:02}", f[5]),
            "AM" | "PM" => write!(out, "{}", if pm { "PM" } else { "AM" }),
            "A.M." | "P.M." => write!(out, "{}", if pm { "P.M." } else { "A.M." }),
            "AD" | "BC" => write!(out, "AD"),
            "A.D." | "B.C." => write!(out, "A.D."),
            _ => return Err(bad_format(rest, "to_char")),
        };
    }
    Ok(Value::string(arena.copy(out.as_bytes())?))
}

/// The difference in months, where the rest counts as parts of a month with 31 days. The time of
/// day matters only if the days differ and neither is the last one of its month.
fn months_between<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let Some(x) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let Some(y) = real_time(cx, &a[1], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let (f, g) = (datetime::fields(&x), datetime::fields(&y));
    let months = ((f[0] - g[0]) * 12 + f[1] - g[1]) as f64;
    let last = |f: [i64; 7]| day_of(f[0], f[1], f[2] + 1) == day_of(f[0], f[1] + 1, 1);
    if f[2] == g[2] || last(f) && last(g) {
        return Ok(Value::float(months));
    }
    let us = |f: [i64; 7], v: &Value| f[2] * DAY + datetime::to_micros(v).rem_euclid(DAY);
    let rest = (us(f, &x) - us(g, &y)) as f64 / (31 * DAY) as f64;
    Ok(Value::float(months + rest))
}

/// The start of the day, month or year of a date.
fn truncated_date<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a.iter().any(Value::is_null) {
        return Ok(Value::NULL);
    }
    let Some(v) = real_time(cx, &a[0], Called::Datetime)? else {
        return Ok(Value::NULL);
    };
    let f = datetime::fields(&v);
    let format = a.get(1).map_or(&b"DD"[..], |f| f.text(arena));
    let day = match &format.to_ascii_uppercase()[..] {
        b"DD" | b"DDD" | b"J" => day_of(f[0], f[1], f[2]),
        b"MM" | b"MON" | b"MONTH" | b"RM" => day_of(f[0], f[1], 1),
        b"SYEAR" | b"SYYYY" | b"Y" | b"YEAR" | b"YY" | b"YYY" | b"YYYY" => day_of(f[0], 1, 1),
        _ => {
            conversion(
                cx,
                format!("Incorrect TRUNC value: '{}'", printable(format)),
            )?;
            return Ok(Value::NULL);
        }
    };
    Ok(datetime::from_micros(day * DAY, 0))
}

/// The year with two digits that is nearest.
fn near(year: i64, this: i64) -> i64 {
    let century = this / 100 * 100;
    century
        + year
        + match (year < 50, this % 100 < 50) {
            (true, false) => 100,
            (false, true) => -100,
            _ => 0,
        }
}

fn to_date<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a.iter().any(Value::is_null) {
        return Ok(Value::NULL);
    }
    let front = cx.front::<Front>()?;
    let now = super::clock::local(&front.zone, front.now);
    let text = a[0].text(arena);
    if let Some(v) = date_by(text, a[1].text(arena), now)? {
        return Ok(v);
    }
    let text = printable(text);
    doubtful(
        cx,
        1411,
        format!("Incorrect datetime value: '{text}' for function to_date"),
    )?;
    Ok(Value::NULL)
}

/// Takes one of some texts from the start, whatever the case of its letters.
fn one_of(s: &mut &[u8], list: impl Iterator<Item = &'static str>) -> Option<usize> {
    for (i, w) in list.enumerate() {
        let start = s.get(..w.len());
        if start.is_some_and(|s| s.eq_ignore_ascii_case(w.as_bytes())) {
            *s = &s[w.len()..];
            return Some(i);
        }
    }
    None
}

/// Reads a date by a format of Oracle. Nothing if the text does not fit it.
fn date_by(mut s: &[u8], mut format: &[u8], now: i64) -> Result<Option<Value<'static>>> {
    let today = datetime::fields(&datetime::from_micros(now, 0));
    let mut f = [today[0], today[1], today[2], 0, 0, 0, 0];
    let (mut days, mut half, mut scale) = (0, None, 0);
    let mut seen = [false; WORDS.len()];
    let mark = |c: &u8| c.is_ascii_punctuation() || c.is_ascii_whitespace();
    let skip = |s: &mut &[u8]| {
        let n = s.iter().take_while(|c| mark(c)).count();
        *s = &s[n..];
    };
    while let Some(c) = format.first() {
        if *c == b'"' {
            let Some(want) = quoted(&mut format) else {
                return Err(bad_format(format, "to_date"));
            };
            match s.get(..want.len()) {
                Some(t) if t.eq_ignore_ascii_case(want) => s = &s[want.len()..],
                _ => return Ok(None),
            }
            continue;
        }
        if mark(c) {
            format = &format[1..];
            skip(&mut s);
            continue;
        }
        let rest = format;
        let w = word(&mut format).ok_or_else(|| bad_format(rest, "to_date"))?;
        let place = WORDS.iter().position(|x| *x == w).unwrap_or(0);
        if std::mem::replace(&mut seen[place], true) {
            return Err(bad_format(rest, "to_date"));
        }
        if s.is_empty() {
            continue; // the rest is that of today
        }
        let before = s.len();
        let number = |s: &mut &[u8], most| super::clock::digits(s, most);
        let good = match w {
            "SYYYY" | "YYYY" | "RRRR" => {
                s = s.strip_prefix(b"+").unwrap_or(s);
                let before = s.len();
                number(&mut s, 4).map(|y| {
                    let two = w == "RRRR" && before - s.len() <= 2;
                    f[0] = if two { near(y, today[0]) } else { y };
                })
            }
            "YYY" => number(&mut s, 3).map(|y| f[0] = today[0] / 1000 * 1000 + y),
            "YY" => number(&mut s, 2).map(|y| f[0] = today[0] / 100 * 100 + y),
            "Y" => number(&mut s, 1).map(|y| f[0] = today[0] / 10 * 10 + y),
            "RR" => number(&mut s, 2).map(|y| f[0] = near(y, today[0])),
            // Years before the first one have no date.
            "AD" | "A.D." | "BC" | "B.C." => one_of(&mut s, ["A.D.", "AD"].into_iter()).map(|_| ()),
            "MM" => number(&mut s, 2).map(|n| f[1] = n),
            "MON" => {
                one_of(&mut s, MONTHS.into_iter().map(|m| &m[..3])).map(|i| f[1] = i as i64 + 1)
            }
            "MONTH" => one_of(&mut s, MONTHS.into_iter()).map(|i| f[1] = i as i64 + 1),
            "DD" => number(&mut s, 2).map(|n| f[2] = n),
            "DDD" => number(&mut s, 3).filter(|&n| n > 0).map(|n| days = n),
            "DAY" => one_of(&mut s, WEEKDAYS.into_iter()).map(|_| ()),
            "DY" => one_of(&mut s, WEEKDAYS.into_iter().map(|d| &d[..3])).map(|_| ()),
            "HH24" => number(&mut s, 2).map(|n| f[3] = n),
            "HH" | "HH12" => number(&mut s, 2).filter(|n| (1..=12).contains(n)).map(|n| {
                f[3] = n;
                half = half.or(Some(false));
            }),
            "MI" => number(&mut s, 2).map(|n| f[4] = n),
            "SS" => number(&mut s, 2).map(|n| f[5] = n),
            "AM" | "PM" | "A.M." | "P.M." => {
                let found = one_of(&mut s, ["A.M.", "AM", "P.M.", "PM"].into_iter());
                found.map(|i| half = Some(i > 1))
            }
            _ => {
                let most = w.as_bytes().get(2).map_or(6, |c| (c - b'0') as usize);
                scale = scale.max(most as u8);
                let n = number(&mut s, most);
                n.map(|n| f[6] = n * 10i64.pow(6 - (before - s.len()) as u32))
            }
        };
        if good.is_none() {
            return Ok(None);
        }
    }
    skip(&mut s);
    match half {
        Some(true) if f[3] < 12 => f[3] += 12,
        Some(false) if f[3] == 12 => f[3] = 0,
        _ => {}
    }
    let most = [9999, 12, 31, 23, 59, 59, 999_999];
    if !s.is_empty() || f.iter().zip(most).any(|(&n, most)| n > most) || f[1] == 0 || f[2] == 0 {
        return Ok(None);
    }
    let day = match days {
        0 => day_of(f[0], f[1], f[2]),
        n => day_of(f[0], 1, n),
    };
    let us = day * DAY + ((f[3] * 60 + f[4]) * 60 + f[5]) * SECOND + f[6];
    let v = datetime::from_micros(us, scale);
    let g = datetime::fields(&v);
    let same = g[0] == f[0] && (days > 0 || g[1..3] == f[1..3]);
    Ok(same.then_some(v))
}

/// Reads a number, of which a format tells the form.
fn number_by(text: &str, format: &str) -> Option<f64> {
    let text = std::str::from_utf8(trim(text.as_bytes())).ok()?;
    if format.is_empty() {
        let n: f64 = text.parse().ok()?;
        return n.is_finite().then_some(n);
    }
    let mut f = &format.to_ascii_uppercase()[..];
    if f.bytes().all(|c| c == b'X') {
        let n = u64::from_str_radix(text, 16).ok()?;
        return (text.len() <= f.len()).then_some(n as f64);
    }
    let sign = |c: char| matches!(c, '+' | '-');
    let (negative, text) = match f.strip_suffix("MI").or(f.strip_suffix('S')) {
        Some(rest) => {
            f = rest;
            (text.ends_with('-'), text.trim_end_matches(sign))
        }
        None => {
            f = f.strip_prefix('S').unwrap_or(f);
            (text.starts_with('-'), text.trim_start_matches(sign))
        }
    };
    let text = match f.strip_prefix('$') {
        Some(rest) => {
            f = rest;
            text.strip_prefix('$').unwrap_or(text)
        }
        None => text,
    };
    let f = f.replace('G', ",").replace('D', ".").replace('0', "9");
    if f.contains(|c| !matches!(c, '9' | ',' | '.')) || f.matches('.').count() > 1 {
        return None;
    }
    let (before, after) = f.split_once('.').unwrap_or((&f, ""));
    let (left, right) = text.trim().split_once('.').unwrap_or((text.trim(), ""));
    // The groups are counted from the end.
    let same = left.len() <= before.len() && right.len() <= after.len() && {
        let places = before[before.len() - left.len()..].chars();
        left.chars()
            .zip(places)
            .all(|(c, p)| (c == ',') == (p == ','))
    };
    let n: f64 = format!("0{}.{right}0", left.replace(',', ""))
        .parse()
        .ok()?;
    same.then_some(if negative { -n } else { n })
}
