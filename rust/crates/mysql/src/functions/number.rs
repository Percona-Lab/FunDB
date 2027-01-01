//! Functions of numbers.

use super::encode::integer;
use super::{Entry, MANY, Returns, entry, special};
use crate::error::out_of_range;
use crate::expr::{Build, Expr, Turns, at_most, at_scale};
use crate::front::{Cx, Front, by_zero, undefined};
use crate::types::{self, Type};
use crate::value::{
    self, check_number, floor_decimal, round_decimal, to_decimal, to_number, whole,
};
use fundb_engine::{Cmp, Kernel, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value, decimal};

const FLOAT: Returns = Returns::Maybe(Type::of(Kind::Float));

pub const TABLE: &[Entry] = &[
    special("abs", 1, 1, |b, args| {
        let (uneven, long) = (args[0].is_uneven(), args[0].is_long());
        let of = b.exact(args[0].clone());
        let args = vec![b.as_number(of, false)];
        let mut t = args[0].t;
        (t.truth, t.fill, t.short) = (false, 0, false);
        if !t.is_number() {
            t = types::arithmetic(b'+', t, Type::of(Kind::Int).always(), 0);
            if t.kind != Kind::Decimal {
                t.scale = 0;
            }
        }
        let e = b.strict(t, abs, args);
        Ok(if uneven {
            with_all_digits(b, e, long)
        } else {
            e
        })
    }),
    special("pow", 2, 2, |b, args| {
        let number = |a| b.as_number(b.real(a), false);
        let args = args.into_iter().map(number).collect();
        Ok(b.strict(Type::of(Kind::Float), pow, args))
    }),
    special("mod", 2, 2, |b, args| {
        let [l, r] = two(args);
        Ok(arithmetic(b, b'%', l, r))
    }),
    special("round", 1, 2, |b, args| Ok(rounding(b, ROUND, args))),
    special("truncate", 2, 2, |b, args| Ok(rounding(b, CUT, args))),
    special("floor", 1, 1, |b, args| Ok(rounding(b, FLOOR, args))),
    special("ceil", 1, 1, |b, args| Ok(rounding(b, CEIL, args))),
    special("greatest", 2, MANY, |b, args| extreme(b, args, true)),
    special("least", 2, MANY, |b, args| extreme(b, args, false)),
    entry(
        "sign",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Int)),
        |_, arena, a| {
            let f = to_number(&a[0], arena).as_float();
            Ok(Value::int((f > 0.0) as i64 - (f < 0.0) as i64))
        },
    ),
    entry("sqrt", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::sqrt)),
    entry("exp", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::exp)),
    entry("sin", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::sin)),
    entry("cos", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::cos)),
    entry("tan", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::tan)),
    entry("cot", 1, 1, FLOAT, |_, arena, a| {
        real(a, arena, |x| 1.0 / x.tan())
    }),
    entry("asin", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::asin)),
    entry("acos", 1, 1, FLOAT, |_, arena, a| real(a, arena, f64::acos)),
    entry("atan", 1, 2, FLOAT, |_, arena, a| match a.get(1) {
        Some(x) => {
            let x = as_real(x, arena);
            real(a, arena, |y| y.atan2(x))
        }
        None => real(a, arena, f64::atan),
    }),
    entry("log", 1, 2, FLOAT, |cx, arena, a| {
        let Some(x) = a.get(1) else {
            return logarithm(cx, a, arena, f64::ln);
        };
        let (base, x) = (as_real(&a[0], arena), as_real(x, arena));
        if base <= 0.0 || base == 1.0 || x <= 0.0 {
            return undefined(cx, 3020, "Invalid argument for logarithm");
        }
        finite(x.ln() / base.ln())
    }),
    entry("radians", 1, 1, FLOAT, |_, arena, a| {
        real(a, arena, |x| x * std::f64::consts::PI / 180.0)
    }),
    entry("degrees", 1, 1, FLOAT, |_, arena, a| {
        real(a, arena, |x| x * 180.0 / std::f64::consts::PI)
    }),
    entry("ln", 1, 1, FLOAT, |cx, arena, a| {
        logarithm(cx, a, arena, f64::ln)
    }),
    entry("log2", 1, 1, FLOAT, |cx, arena, a| {
        logarithm(cx, a, arena, f64::log2)
    }),
    entry("log10", 1, 1, FLOAT, |cx, arena, a| {
        logarithm(cx, a, arena, f64::log10)
    }),
    entry(
        "pi",
        0,
        0,
        Returns::Maybe(Type::of(Kind::Float).length(8).scale(6).always()),
        |_, _, _| Ok(Value::float(std::f64::consts::PI)),
    ),
];

fn two(args: Vec<Expr>) -> [Expr; 2] {
    args.try_into()
        .unwrap_or_else(|_| [Expr::null(), Expr::null()])
}

pub fn as_real(v: &Value, arena: &Arena) -> f64 {
    match v.copied_to(arena) {
        Ok(v) if v.kind != Kind::Float => to_number(&v, arena).as_float(),
        _ => v.as_float(),
    }
}

/// A function of one real number.
fn real<'a>(a: &[Value], arena: &Arena, f: impl Fn(f64) -> f64) -> Result<Value<'a>> {
    finite(f(as_real(&a[0], arena)))
}

fn finite<'a>(f: f64) -> Result<Value<'a>> {
    if f.is_infinite() {
        return Err(out_of_range("DOUBLE"));
    }
    Ok(if f.is_nan() {
        Value::NULL
    } else {
        Value::float(f)
    })
}

fn logarithm<'a>(cx: &mut Cx, a: &[Value], arena: &Arena, f: fn(f64) -> f64) -> Result<Value<'a>> {
    let x = as_real(&a[0], arena);
    if x <= 0.0 {
        return undefined(cx, 3020, "Invalid argument for logarithm");
    }
    let y = f(x);
    Ok(if y.is_finite() {
        Value::float(y)
    } else {
        Value::NULL
    })
}

fn abs<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_text() || a[0].kind == Kind::Float {
        return Ok(Value::float(as_real(&a[0], arena).abs()));
    }
    let v = to_number(&a[0], arena);
    if v.kind == Kind::Float {
        return Ok(Value::float(v.as_float().abs()));
    }
    if v.as_float() >= 0.0 {
        return Ok(v);
    }
    value::arithmetic(b'-', &Value::int(0), &v, arena)
}

fn pow<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let f = as_real(&a[0], arena).powf(as_real(&a[1], arena));
    if !f.is_finite() {
        return Err(crate::error::error(
            crate::error::code::OUT_OF_RANGE,
            "DOUBLE value is out of range in 'pow()'",
        ));
    }
    Ok(Value::float(f))
}

/// l op r, where op is one of + - * / %.
pub fn arithmetic(b: &mut Build, op: u8, l: Expr, r: Expr) -> Expr {
    let t = types::arithmetic(op, l.t, r.t, b.more);
    let uneven = l.is_uneven() || r.is_uneven();
    let (l, r) = match t.kind {
        Kind::Float => (b.real(l), b.real(r)),
        _ => (b.exact(l), b.exact(r)),
    };
    let (l, r) = (b.as_number(l, false), b.as_number(r, false));
    if op == b'/' || uneven && t.kind == Kind::Decimal {
        let f = match op {
            b'+' => cut::<b'+'>,
            b'-' => cut::<b'-'>,
            b'*' => cut::<b'*'>,
            b'/' => cut::<b'/'>,
            _ => cut::<b'%'>,
        };
        let digits = [b.more, t.scale].map(|n| Expr::info(n as i64));
        let args = [l, r].into_iter().chain(digits).collect();
        let turns = turns_for(&t);
        if !b.carries() || t.kind != Kind::Decimal {
            let e = b.strict(t, f, args).turned(turns);
            return if uneven {
                with_all_digits(b, e, false)
            } else {
                e
            };
        }
        let e = b.rounds(t, f, args).turned(turns);
        return if op == b'/' && !uneven {
            e
        } else {
            with_all_digits(b, e, false)
        };
    }
    let ints = l.t.kind == Kind::Int && r.t.kind == Kind::Int;
    let decimals = l.t.kind == Kind::Decimal && r.t.kind == Kind::Decimal;
    let same = decimals && l.t.scale == r.t.scale;
    let kernel = match op {
        b'+' if ints => Kernel::AddInts,
        b'-' if ints => Kernel::SubtractInts,
        b'*' if ints => Kernel::MultiplyInts,
        b'+' if same => Kernel::AddDecimals,
        b'-' if same => Kernel::SubtractDecimals,
        b'*' if decimals => Kernel::MultiplyDecimals,
        _ => Kernel::None,
    };
    let f = match op {
        b'+' => computed::<b'+'>,
        b'-' => computed::<b'-'>,
        b'*' => computed::<b'*'>,
        _ => computed::<b'%'>,
    };
    b.pair(t, f, kernel, l, r).turned(turns_for(&t))
}

/// Only DECIMAL arithmetic is done as soon as one side is NULL.
fn turns_for(t: &Type) -> Turns {
    if t.kind == Kind::Decimal {
        Turns::InOrder
    } else {
        Turns::All
    }
}

fn computed<'a, const OP: u8>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = value::arithmetic(OP, &a[0], &a[1], arena)?;
    if v.is_null() && OP == b'%' {
        return by_zero(cx);
    }
    Ok(v)
}

/// `computed` with no more digits than `a[3]` tells.
fn cut<'a, const OP: u8>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = value::with_digits(OP, &a[0], &a[1], a[2].n as u8, arena)?;
    if v.is_null() {
        return by_zero(cx);
    }
    Ok(at_most(v, &a[3], arena))
}

/// l DIV r
pub fn integer_divide(b: &mut Build, l: Expr, r: Expr) -> Expr {
    let unsigned = l.t.kind == Kind::Uint || r.t.kind == Kind::Uint;
    let mut t = Type::of(if unsigned { Kind::Uint } else { Kind::Int });
    if l.t.is_integer() {
        t.length = l.t.digits();
    }
    let turns = if l.t.is_integer() && r.t.is_integer() {
        Turns::All
    } else {
        Turns::InOrder
    };
    let args = vec![b.as_number(l, true), b.as_number(r, true)];
    b.strict(t, div, args).turned(turns)
}

fn div<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = value::integer_division(&a[0], &a[1], arena)?;
    if v.is_null() { by_zero(cx) } else { Ok(v) }
}

/// -e
pub fn negated(b: &mut Build, e: Expr) -> Expr {
    if let Some(v) = e.known()
        && v.kind == Kind::Uint
    {
        if v.n == 1 << 63 {
            return Expr::literal(&Value::int(i64::MIN));
        }
        if v.n > 1 << 63 {
            let arena = Arena::new(1024);
            let n = decimal::Num::Small(-(v.n as i128));
            return Expr::literal(&decimal::decimal(&n, 0, &arena));
        }
    }
    let mut t = e.t;
    if t.is_integer() {
        t = Type {
            length: t.digits(),
            not_null: t.not_null,
            ..Type::of(Kind::Int)
        };
    } else if t.kind != Kind::Decimal {
        t = types::arithmetic(b'-', Type::of(Kind::Int).always(), t, 0);
    }
    let (uneven, long) = (e.is_uneven(), e.is_long());
    let e = b.exact(e);
    let e = b.as_number(e, false);
    let e = b.strict(t, negative, vec![e]);
    if uneven {
        with_all_digits(b, e, long)
    } else {
        e
    }
}

fn negative<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].kind == Kind::Uint {
        if a[0].n > 1 << 63 {
            return Err(out_of_range("BIGINT"));
        }
        return Ok(Value::int((a[0].n as i64).wrapping_neg()));
    }
    if a[0].is_text() || a[0].kind == Kind::Float {
        return Ok(Value::float(-a[0].as_float()));
    }
    value::arithmetic(b'-', &Value::int(0), &a[0], arena)
}

const ROUND: i64 = 0;
const CUT: i64 = 1;
const FLOOR: i64 = 2;
const CEIL: i64 = 3;

/// Beyond these places no DOUBLE changes when it is rounded.
const FLOAT_PLACES: i64 = 400;

const MOST_PLACES: i64 = decimal::MAX_SCALE as i64;
const LEAST_PLACES: i64 = -(decimal::MAX_DIGITS as i64);

/// ROUND(e, places)
pub fn round_to(b: &mut Build, e: Expr, places: i64) -> Expr {
    rounding(b, ROUND, vec![e, Expr::literal(&Value::int(places))])
}

/// ROUND, TRUNCATE, FLOOR and CEILING.
fn rounding(b: &mut Build, how: i64, mut args: Vec<Expr>) -> Expr {
    if args[0].t.kind == Kind::Json {
        args[0] = b.as_number(args[0].clone(), false);
    }
    let uneven = args[0].is_uneven();
    args[0] = b.exact(args[0].clone());
    let x = args[0].t;
    let mut t = x;
    (t.truth, t.fill) = (false, 0);
    if !t.is_number() {
        t = types::arithmetic(b'+', t, Type::of(Kind::Int).always(), 0);
    }
    if t.is_integer() && t.width.is_some() {
        t.width = Some(ColumnType::BigInt);
    }
    // The number of digits is part of the type if it is a constant.
    let places = match args.get(1) {
        None => Some(0),
        Some(p) => p
            .value()
            .filter(|v| !v.is_null())
            .map(|v| whole(&v, &Arena::new(1 << 10)).clamp(-FLOAT_PLACES, FLOAT_PLACES)),
    };
    let to_places = how == ROUND || how == CUT;
    if t.kind == Kind::Decimal
        && let Some(n) = places
    {
        if to_places {
            let n = n.clamp(0, MOST_PLACES) as u8;
            let scale = t.scale.min(n);
            let more = b.modes.is_maria() && n > t.scale;
            if more || uneven {
                // A DECIMAL gets zeros.
                let n = if more { n } else { scale };
                let n = n.min(decimal::MAX_SCALE);
                t.length = (t.length + n as u32 - t.scale as u32 + (how == ROUND && !more) as u32)
                    .min(decimal::MAX_DIGITS as u32);
                t.scale = n;
                args.truncate(1);
                args.extend([n as i64, how, t.packed()].map(Expr::info));
                let e = b.strict(t, round, args);
                let scale = Expr::info(t.scale as i64);
                return b.strict(t, all_digits, vec![e, scale]);
            }
            if scale < t.scale {
                t.length = t.length - (t.scale - scale) as u32 + (how == ROUND) as u32;
                t.scale = scale;
            }
        } else {
            let wide = x.length.saturating_sub(x.scale as u32) > 17;
            let kind = if wide { Kind::Decimal } else { Kind::Int };
            t = Type {
                not_null: t.not_null,
                length: if wide { x.length } else { 0 },
                ..Type::of(kind)
            };
        }
    }
    if t.kind == Kind::Float && places.is_some() && to_places {
        t.scale = match (x.kind, places) {
            (Kind::Float, Some(n)) => x.scale.min(n.clamp(0, MOST_PLACES) as u8),
            _ => 0,
        };
    }
    match places {
        Some(n) => {
            args.truncate(1);
            args.push(Expr::info(n));
            args.push(Expr::info(how));
        }
        None => args.push(Expr::info(how | COMPUTED)),
    }
    args.push(Expr::info(t.packed()));
    b.strict(t, round, args)
}

/// Cuts a number after so many places, or before the point if they are negative, with `cut`.
fn at_place(f: f64, places: i64, cut: fn(f64) -> f64) -> f64 {
    let unit = 10f64.powi(places.unsigned_abs().min(FLOAT_PLACES as u64) as i32);
    if places < 0 {
        return if unit.is_finite() {
            cut(f / unit) * unit
        } else {
            0.0
        };
    }
    let moved = f * unit;
    if moved.is_finite() {
        cut(moved) / unit
    } else {
        f
    }
}

/// Rounds a number to so many places after the point.
pub fn rounded(f: f64, places: u8) -> f64 {
    at_place(f, places as i64, f64::round_ties_even)
}

/// The number of digits is not a constant, so that a Decimal keeps its scale.
const COMPUTED: i64 = 8;

fn round<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let t = Type::unpacked(a[3].n);
    let computed = a[2].as_int() & COMPUTED != 0;
    let how = a[2].as_int() & 7;
    check_number(cx, &a[0])?;
    let mut v = to_number(&a[0], arena);
    let far = whole(&a[1], arena);
    let places = far.clamp(LEAST_PLACES, MOST_PLACES) as i32;
    if computed && t.kind == Kind::Decimal {
        let d = to_decimal(&v, arena).unwrap_or(Value::NULL);
        let d = round_decimal(&d, places, how == ROUND, arena);
        return Ok(decimal::rescale(&d, t.scale, arena));
    }
    if v.is_integer() && places >= 0 {
    } else if v.kind == Kind::Float {
        let f = v.as_float();
        v = Value::float(match how {
            FLOOR => f.floor(),
            CEIL => f.ceil(),
            ROUND => at_place(f, far, f64::round_ties_even),
            _ => at_place(f, far, f64::trunc),
        });
    } else if let Some(d) = to_decimal(&v, arena) {
        v = if how == ROUND || how == CUT {
            round_decimal(&d, places, how == ROUND, arena)
        } else {
            let (below, exact) = floor_decimal(&d, arena);
            if exact || how == FLOOR {
                below
            } else {
                decimal::add(&below, &Value::number_of(Kind::Decimal, 0, 1), arena)
            }
        };
    }
    let out = value::coerce(&v, &t, cx.front::<Front>()?.now, arena);
    if t.is_integer() && out.kind != t.kind && !out.is_null() {
        return Err(out_of_range(match t.kind {
            Kind::Uint => "BIGINT UNSIGNED",
            _ => "BIGINT",
        }));
    }
    Ok(out)
}

fn extreme(b: &mut Build, mut args: Vec<Expr>, largest: bool) -> Result<Expr> {
    if args.iter().any(|a| a.t.kind == Kind::Json) {
        b.incomparable("in the LEAST and GREATEST operators");
    }
    b.without_json(&mut args, false);
    let mut t = args[0].t;
    for a in &args[1..] {
        t = t.merge(a.t);
    }
    let f = if largest { most::<true> } else { most::<false> };
    let has = |k: Kind| args.iter().any(|a| a.t.kind == k);
    let dates = has(Kind::Date) || has(Kind::Datetime);
    let only_times = args
        .iter()
        .all(|a| a.t.is_time() || a.t.kind == Kind::Time || a.t.is_null());
    if dates && !only_times {
        // Other values are read as dates, and the result is the text of one. What is no date
        // is never the result.
        let t = match has(Kind::Datetime) {
            true => Type::of(Kind::Datetime).scale(args.iter().fold(0, |n, a| n.max(a.t.scale))),
            false => Type::of(Kind::Date),
        };
        let t = if args.iter().all(|a| a.t.not_null) {
            t.always()
        } else {
            t
        };
        let last = if largest { 0 } else { u64::MAX >> 1 };
        let last = Value::number_of(t.kind, t.scale, last);
        let args = args
            .into_iter()
            .map(|a| super::clock::as_date(b, a, t, false, Some(last)));
        let e = b.strict(t, f, args.collect());
        return Ok(b.as_text(e));
    }
    if has(Kind::Time) && !only_times {
        t = Type {
            collation: b.text,
            not_null: t.not_null,
            ..Type::of(Kind::String).length(t.chars())
        };
    }
    if t.kind == Kind::Decimal {
        let long = args.iter().any(Expr::is_long);
        let args = args.into_iter().map(|a| b.given(b.exact(a), t)).collect();
        let e = b.strict(t, f, args);
        return Ok(with_all_digits(b, e, long));
    }
    let args = args.into_iter().map(|a| b.given(a, t)).collect();
    Ok(b.strict(t, f, args))
}

/// A DECIMAL that is shown with as many digits after the point as its type has. With `long` it can
/// have more, which MySQL 9 rounds.
pub fn with_all_digits(b: &Build, e: Expr, long: bool) -> Expr {
    let (t, scale) = (e.t, Expr::info(e.t.scale as i64));
    if t.kind != Kind::Decimal {
        return e;
    }
    let e = b.exact(e);
    let e = match long && !b.carries() {
        true => b.settled(b.rounded(e)),
        false => e,
    };
    b.rounds(t, all_digits, vec![e, scale])
}

fn all_digits<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(at_scale(a[0], &a[1], arena))
}

fn most<'a, const LARGEST: bool>(
    _: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let op = if LARGEST { Cmp::Gt } else { Cmp::Lt };
    let mut best = a[0];
    for v in &a[1..] {
        if op.holds(value::compare(v, &best, arena)?) {
            best = *v;
        }
    }
    Ok(best)
}

macro_rules! bit_operations {
    ($($name:ident: |$x:ident, $y:ident| $of:expr;)*) => {$(
        pub fn $name<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
            let ($x, $y) = (integer(cx, &a[0], arena)?, integer(cx, &a[1], arena)?);
            Ok(Value::uint($of))
        }
    )*};
}

bit_operations! {
    bit_and: |x, y| x & y;
    bit_or: |x, y| x | y;
    bit_xor: |x, y| x ^ y;
    shift_left: |x, y| if y < 64 { x << y } else { 0 };
    shift_right: |x, y| if y < 64 { x >> y } else { 0 };
}

/// Binary strings of the same length, bit by bit.
macro_rules! byte_operations {
    ($($name:ident: $of:expr;)*) => {$(
        pub fn $name<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
            let (x, y) = (a[0].text(arena), a[1].text(arena));
            if x.len() != y.len() {
                return Err(crate::error::error(
                    3513,
                    "Binary operands of bitwise operators must be of equal length",
                ));
            }
            let out = arena.zeroed(x.len())?;
            for ((to, x), y) in out.iter_mut().zip(x).zip(y) {
                *to = $of(x, y);
            }
            Ok(Value::bytes(out))
        }
    )*};
}

byte_operations! {
    bytes_and: |x, y| x & y;
    bytes_or: |x, y| x | y;
    bytes_xor: |x, y| x ^ y;
}

/// A binary string moved by a number of bits, with zeros from the other side.
pub fn bytes_shifted<'a, const LEFT: bool>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let (s, n) = (a[0].text(arena), integer(cx, &a[1], arena)?);
    let out = arena.zeroed(s.len())?;
    let (bytes, rest) = ((n / 8).min(s.len() as u64) as usize, n as u32 % 8);
    let at = |i: Option<usize>| i.and_then(|i| s.get(i)).map_or(0, |&b| b as u32);
    for (i, to) in out.iter_mut().enumerate() {
        *to = if LEFT {
            let i = i + bytes;
            (at(Some(i)) << rest | at(Some(i + 1)) << rest >> 8) as u8
        } else {
            let i = i.checked_sub(bytes);
            let before = i.and_then(|i| i.checked_sub(1));
            (at(i) >> rest | at(before) << 8 >> rest) as u8
        };
    }
    Ok(Value::bytes(out))
}

pub fn bit_not<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::uint(!integer(cx, &a[0], arena)?))
}
