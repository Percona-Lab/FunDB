//! Dates and times.
//!
//! A Datetime packs its fields into `n` so that values sort by time: year, month (4 bits),
//! day (5), hour (5), minute (6), second (6), microsecond (20). 0 is MySQL's zero date,
//! 0000-00-00 00:00:00. A Date has no time of day.
//!
//! A Time is a span of up to 838:59:59 hours, in microseconds in `n`, that may be negative.

use crate::arena::Arena;
use crate::decimal;
use crate::value::{Kind, Value, trim};

/// Bits for the time of day.
pub const TIME_OF_DAY: u32 = 37;
/// Bits for the part of a second.
pub const MICROS: u32 = 20;

const SECOND: i64 = 1_000_000;
const DAY: i64 = 86400 * SECOND;

/// The longest TIME in microseconds.
pub const MAX_TIME: i64 = (838 * 3600 + 59 * 60 + 59) * SECOND;

/// The moment of a Datetime, or what one is made of: microseconds since 1970 in UTC.
pub type Micros = i64;

/// Days since 1970 of a day of the calendar. Months and days may be out of their range.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (
        year + (month - 1).div_euclid(12),
        (month - 1).rem_euclid(12),
    );
    let y = year - i64::from(month < 2); // years begin in March
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let of_year = (153 * ((month + 10) % 12) + 2) / 5 + day - 1;
    era * 146097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719468
}

/// The reverse of `days`.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let (era, of_era) = (z.div_euclid(146097), z.rem_euclid(146097));
    let y = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146096) / 365;
    let of_year = of_era - (365 * y + y / 4 - y / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (
        y + era * 400 + i64::from(month < 3),
        month,
        of_year - (153 * m + 2) / 5 + 1,
    )
}

/// The Datetime of a moment, cut to `scale` digits of a second.
pub fn from_micros(t: Micros, scale: u8) -> Value<'static> {
    let (year, month, day) = civil(t.div_euclid(DAY));
    let t = t.rem_euclid(DAY);
    let (s, mut us) = (t / SECOND, t % SECOND);
    us -= us % unit(scale);
    let mut n = year as u64;
    for (bits, f) in [
        (4, month),
        (5, day),
        (5, s / 3600),
        (6, s / 60 % 60),
        (6, s % 60),
        (20, us),
    ] {
        n = n << bits | f as u64;
    }
    Value::number_of(Kind::Datetime, scale, n)
}

/// Microseconds in a unit of the last digit of a second.
fn unit(scale: u8) -> i64 {
    10i64.pow(6 - scale.min(6) as u32)
}

/// Year, month, day, hour, minute, second and microsecond.
pub fn fields(v: &Value) -> [i64; 7] {
    let mut f = [0; 7];
    let mut n = v.n;
    for (i, bits) in [20, 6, 6, 5, 5, 4].into_iter().enumerate() {
        f[6 - i] = (n & ((1 << bits) - 1)) as i64;
        n >>= bits;
    }
    f[0] = n as i64;
    f
}

/// The moment of a Datetime or Date.
pub fn to_micros(v: &Value) -> Micros {
    moment(fields(v))
}

fn moment(f: [i64; 7]) -> Micros {
    days(f[0], f[1], f[2]) * DAY + ((f[3] * 60 + f[4]) * 60 + f[5]) * SECOND + f[6]
}

/// Without the time of day.
pub fn to_date(v: &Value) -> Value<'static> {
    Value::number_of(Kind::Date, 0, v.n >> TIME_OF_DAY << TIME_OF_DAY)
}

/// The time part of a Datetime.
pub fn time_of_day(v: &Value) -> Value<'static> {
    let f = fields(v);
    Value::number_of(
        Kind::Time,
        v.scale,
        (((f[3] * 60 + f[4]) * 60 + f[5]) * SECOND + f[6]) as u64,
    )
}

/// Whether it is 0000-00-00 00:00:00.
pub fn is_zero_date(v: &Value) -> bool {
    v.is_time() && v.n == 0
}

/// Whether it is a day of the calendar.
pub fn is_real_date(v: &Value) -> bool {
    let f = fields(v);
    f[1] > 0 && f[2] > 0 && (f[2] <= 28 || civil(days(f[0], f[1], f[2])).2 == f[2])
}

pub(crate) fn write_datetime(v: &Value, out: &mut Vec<u8>) {
    let f = fields(v).map(|f| f as u64);
    write_digits(out, f[0], 4);
    for (before, n) in [(b'-', f[1]), (b'-', f[2])] {
        out.push(before);
        write_digits(out, n, 2);
    }
    if v.kind == Kind::Date {
        return;
    }
    for (before, n) in [(b' ', f[3]), (b':', f[4]), (b':', f[5])] {
        out.push(before);
        write_digits(out, n, 2);
    }
    fraction(f[6], v.scale, out)
}

/// Appends a number with at least `width` digits.
pub(crate) fn write_digits(out: &mut Vec<u8>, mut n: u64, width: usize) {
    if width == 2 && n < 100 {
        return out.extend_from_slice(&[b'0' + n as u8 / 10, b'0' + n as u8 % 10]);
    }
    let (mut b, mut at) = ([b'0'; 20], 20);
    while n > 0 {
        at -= 1;
        b[at] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    out.extend_from_slice(&b[at.min(20 - width)..]);
}

fn fraction(us: u64, scale: u8, out: &mut Vec<u8>) {
    if scale > 0 {
        out.push(b'.');
        write_digits(out, us, 6);
        out.truncate(out.len() - 6 + scale.min(6) as usize);
    }
}

/// Converts text like 2026-12-28 17:05:00.25, 2026-12-28T17:05Z or 20261228170500, rounded to
/// `scale` digits of a second. Like MySQL it takes any punctuation between numbers and ignores
/// what follows the last one. A time zone offset such as +02:00 is applied, as the time is taken
/// for UTC.
pub fn parse_datetime(s: &[u8], scale: u8) -> Option<Value<'static>> {
    if let Some(v) = usual(s, scale) {
        return Some(v);
    }
    parse_time_text(s, scale).ok().map(|p| p.0)
}

/// `parse_datetime` for text without anything after the last number.
pub fn parse_exact_datetime(s: &[u8], scale: u8) -> Option<Value<'static>> {
    if let Some(v) = usual(s, scale) {
        return Some(v);
    }
    parse_time_text(s, scale)
        .ok()
        .filter(|p| trim(p.1).is_empty())
        .map(|p| p.0)
}

/// `parse_datetime` for SQL modes that allow a month or day of zero or, if `invalid` is set, days
/// that a month does not have. It also returns what follows the last number.
pub fn parse_loose_datetime(s: &[u8], scale: u8, invalid: bool) -> Option<(Value<'static>, &[u8])> {
    match parse_time_text(s, scale) {
        Ok(p) => Some(p),
        Err(Some((v, rest))) if trim(rest).is_empty() => {
            let f = fields(&v);
            (f[1] == 0 || f[2] == 0 || invalid).then_some((v, rest))
        }
        Err(_) => None,
    }
}

/// Reads the usual form, 2026-12-28 or 2026-12-28 17:05:00, if all is as it should be.
fn usual(s: &[u8], scale: u8) -> Option<Value<'static>> {
    let (day, time) = match s.len() {
        10 => (s, None),
        19 if s[10] == b' ' && s[13] == b':' && s[16] == b':' => (&s[..10], Some(&s[11..])),
        _ => return None,
    };
    if day[4] != b'-' || day[7] != b'-' {
        return None;
    }
    let mut good = true;
    let mut two = |s: &[u8]| {
        good &= s[0].is_ascii_digit() && s[1].is_ascii_digit();
        (s[0] as u64)
            .wrapping_mul(10)
            .wrapping_add(s[1] as u64)
            .wrapping_sub(11 * b'0' as u64)
    };
    let (year, month, day) = (
        two(day).wrapping_mul(100).wrapping_add(two(&day[2..])),
        two(&day[5..]),
        two(&day[8..]),
    );
    let (hour, minute, second) = time.map_or((0, 0, 0), |t| (two(t), two(&t[3..]), two(&t[6..])));
    if !good
        || year == 0
        || !(1..=12).contains(&month)
        || !(1..=28).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None; // the others are looked at more closely
    }
    let n = ((((year << 4 | month) << 5 | day) << 5 | hour) << 6 | minute) << 6 | second;
    Some(Value::number_of(Kind::Datetime, scale, n << MICROS))
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t'..=b'\r')
}

/// A value and what follows it.
type Parsed<'a> = (Value<'static>, &'a [u8]);

/// What is no day of the calendar is returned as an error.
fn parse_time_text(s: &[u8], scale: u8) -> Result<Parsed<'_>, Option<Parsed<'_>>> {
    let s = trim(s);
    let digit = |i: usize| {
        s.get(i)
            .filter(|c| c.is_ascii_digit())
            .map(|c| (c - b'0') as i64)
    };
    let run = s
        .iter()
        .take_while(|&&c| c.is_ascii_digit() || c == b'T')
        .count();
    // Without separators every number has a fixed width.
    let compact = run == s.len() || s[run] == b'.';
    let mut width = if compact && (run == 4 || run == 8 || run >= 14) {
        4
    } else {
        2
    };
    let mut f = [0i64; 7];
    let (mut us, mut count, mut year_digits, mut end, mut at) = (0, 0, 0, 0, 0); // end: of what is understood
    while count < 6 && digit(at).is_some() {
        let from = at;
        while let Some(d) = digit(at)
            && (!compact || at - from < width)
        {
            f[count] = f[count] * 10 + d;
            if f[count] > 999999 {
                return Err(None);
            }
            at += 1;
        }
        if count == 0 {
            year_digits = at - from;
        }
        (width, end) = (2, at);
        count += 1;
        if count == 3 && s.get(at) == Some(&b'T') {
            at += 1;
            continue;
        }
        if count == 6 {
            continue;
        }
        while let Some(&c) = s.get(at)
            && (is_space(c) || c.is_ascii_punctuation())
        {
            if is_space(c) && count != 3 {
                return Err(None);
            }
            at += 1;
        }
        end = at;
    }
    if count == 6 && s.get(end) == Some(&b'.') {
        end += 1;
        let from = end;
        while let Some(d) = digit(end) {
            match end - from {
                ..6 => us = us * 10 + d,
                6 if d >= 5 => us += 1,
                _ => {}
            }
            end += 1;
        }
        if end > from {
            us *= 10i64.pow(6usize.saturating_sub(end - from) as u32);
        }
    }
    if year_digits == 2 && f != [0; 7] {
        f[0] += if f[0] < 70 { 2000 } else { 1900 };
    }
    let mut rest = &s[end..];
    if count < 3 || f[1] > 12 || f[2] > 31 || f[3] > 23 || f[4] > 59 || f[5] > 59 || f[0] > 9999 {
        return Err(None);
    }
    if f == [0; 7] {
        return Ok((Value::number_of(Kind::Datetime, scale, 0), rest));
    }
    f[6] = us;
    let mut t = moment(f);
    if f[1] == 0 || f[2] == 0 || us < SECOND && civil(t.div_euclid(DAY)).2 != f[2] {
        let mut n = f[0] as u64; // such as 2026-02-30
        for (i, bits) in [4, 5, 5, 6, 6].into_iter().enumerate() {
            n = n << bits | f[i + 1] as u64;
        }
        return Err(Some((
            Value::number_of(Kind::Datetime, scale, n << MICROS),
            rest,
        )));
    }
    if count == 6 && matches!(rest.first(), Some(b'+' | b'-')) {
        t -= zone(rest).ok_or(None)? * SECOND;
        rest = b"";
    }
    let unit = unit(scale);
    t = (t + unit / 2).div_euclid(unit) * unit;
    let v = from_micros(t, scale);
    if civil(t.div_euclid(DAY)).0 > 9999 {
        Err(Some((v, rest)))
    } else {
        Ok((v, rest))
    }
}

/// The seconds of an offset like +02:00.
fn zone(s: &[u8]) -> Option<i64> {
    let [sign, h @ .., b':', m1, m2] = s else {
        return None;
    };
    let number = |a: u8, b: u8| {
        (a.is_ascii_digit() && b.is_ascii_digit()).then(|| ((a - b'0') * 10 + b - b'0') as i64)
    };
    let &[h1, h2] = h else { return None };
    let (h, m) = (number(h1, h2)?, number(*m1, *m2)?);
    if h > 24 || m > 60 {
        return None;
    }
    Some(if *sign == b'-' { -1 } else { 1 } * (h * 60 + m) * 60)
}

/// A TIME of so many microseconds, cut to `scale` digits of a second and to the longest one.
pub fn time_value(us: i64, scale: u8) -> Value<'static> {
    let us = us.clamp(-MAX_TIME, MAX_TIME);
    Value::number_of(Kind::Time, scale, (us - us % unit(scale)) as u64)
}

/// Whether it is negative, hours, minutes, seconds, microseconds.
fn clock_fields(v: &Value) -> (bool, i64, i64, i64, i64) {
    let n = v.as_int().unsigned_abs() as i64;
    let s = n / SECOND;
    (v.as_int() < 0, s / 3600, s / 60 % 60, s % 60, n % SECOND)
}

pub(crate) fn write_clock(v: &Value, out: &mut Vec<u8>) {
    let (negative, h, m, s, us) = clock_fields(v);
    if negative {
        out.push(b'-');
    }
    write_digits(out, h as u64, 2);
    for n in [m, s] {
        out.push(b':');
        write_digits(out, n as u64, 2);
    }
    fraction(us as u64, v.scale, out)
}

/// A TIME as the number hhmmss, with its fraction.
pub fn clock_number(v: &Value) -> Value<'static> {
    let (negative, h, m, s, us) = clock_fields(v);
    let n = (h * 10000 + m * 100 + s) * SECOND + us;
    // This fits into the value itself, so the arena stays empty.
    let d = decimal::rescale(
        &Value::number_of(Kind::Decimal, 6, if negative { -n } else { n } as u64),
        v.scale,
        &Arena::new(0),
    )
    .n;
    Value::number_of(Kind::Decimal, v.scale, d)
}

/// Whether a text is a date and a time: at least twelve digits, digits with a T between them,
/// or a space after the third number.
fn has_date(s: &[u8]) -> bool {
    let other = s.iter().position(|c| !c.is_ascii_digit());
    match other.map_or((s.len(), b'.'), |at| (at, s[at])) {
        (12.., b'.') | (6 | 8, b'T') => return true,
        _ => {}
    }
    let Some(space) = s.iter().position(|&c| is_space(c)) else {
        return false;
    };
    let numbers = s[..space].split(|c| !c.is_ascii_digit());
    numbers.filter(|n| !n.is_empty()).count() == 3
}

/// Converts text like -101:59:30.5, 3 12:30, 1012 (ten minutes and twelve seconds) or a date and
/// time, rounded to `scale` digits. The second result tells that nothing was left over and
/// nothing had to be cut.
pub fn parse_clock(s: &[u8], scale: u8) -> Option<(Value<'static>, bool)> {
    let s = trim(s);
    let body = s.strip_prefix(b"-").unwrap_or(s);
    let negative = body.len() < s.len();
    if s.len() >= 12 && has_date(s) {
        let space = s.iter().position(|&c| is_space(c));
        let time = space.map_or(&b""[..], |at| trim(&s[at..]));
        if time.first().is_some_and(|c| !c.is_ascii_digit()) {
            return None;
        }
        match parse_time_text(s, scale) {
            Ok((d, rest)) | Err(Some((d, rest))) => {
                return Some((time_of_day(&d), trim(rest).is_empty()));
            }
            // A wrong offset makes it no date.
            Err(None) if time.iter().any(|c| matches!(c, b'+' | b'-')) => {}
            Err(None) => return None,
        }
    }
    let digit = |i: usize| {
        body.get(i)
            .filter(|c| c.is_ascii_digit())
            .map(|c| (c - b'0') as i64)
    };
    let mut at = 0;
    let number = |at: &mut usize| {
        let mut n = 0;
        while let Some(d) = digit(*at) {
            if n < 1_000_000_000_000 {
                n = n * 10 + d;
            }
            *at += 1;
        }
        n
    };
    let first = number(&mut at);
    if at == 0 && body.first() != Some(&b'.') {
        return None;
    }
    let colon = |at: usize| body.get(at) == Some(&b':') && digit(at + 1).is_some();
    let (mut h, mut m, mut sec, mut days) = (first, 0, 0, 0);
    if body.get(at) == Some(&b' ') && digit(at + 1).is_some() {
        at += 1;
        days = first;
        h = number(&mut at);
    } else if !colon(at) {
        (h, m, sec) = (first / 10000, first / 100 % 100, first % 100);
    }
    let large =
        if days > 0 || h != first { days } else { h } > u32::MAX as i64 && (days > 0 || colon(at));
    if colon(at) {
        at += 1;
        m = number(&mut at);
        if colon(at) {
            at += 1;
            sec = number(&mut at);
        }
    }
    let mut us = 0;
    if body.get(at) == Some(&b'.') {
        at += 1;
        let from = at;
        while let Some(d) = digit(at) {
            match at - from {
                ..6 => us = us * 10 + d,
                6 if d >= 5 => us += 1,
                _ => {}
            }
            at += 1;
        }
        us *= 10i64.pow(6usize.saturating_sub(at - from) as u32);
    }
    let mut exact = trim(&body[at..]).is_empty();
    if m > 59 || sec > 59 || large {
        return None;
    }
    let mut total = MAX_TIME + 1;
    if h < 1_000_000 && days < 1_000_000 {
        total = (((days * 24 + h) * 60 + m) * 60 + sec) * SECOND + us;
    }
    let unit = unit(scale);
    total = (total + unit / 2) / unit * unit;
    if total > MAX_TIME {
        (total, exact) = (MAX_TIME, false);
    }
    Some((
        Value::number_of(
            Kind::Time,
            scale,
            if negative { -total } else { total } as u64,
        ),
        exact,
    ))
}
