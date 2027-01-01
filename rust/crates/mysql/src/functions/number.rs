//! Functions of numbers.

use super::{Entry, MANY, Returns, entry, special};
use crate::error::out_of_range;
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front, by_zero, undefined};
use crate::types::{self, Type};
use crate::value::{
    self, bits, check_number, floor_decimal, round_decimal, to_decimal, to_number, whole,
};
use fundb_engine::{Cmp, Kernel, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value, decimal};

const FLOAT: Returns = Returns::Maybe(Type::of(Kind::Float));

pub const TABLE: &[Entry] = &[
    special("abs", 1, 1, |b, args| {
        let mut t = args[0].t;
        (t.truth, t.fill) = (false, 0);
        if !t.is_number() {
            t = types::arithmetic(b'+', t, Type::of(Kind::Int).always());
            if t.kind != Kind::Decimal {
                t.scale = 0;
            }
        }
        Ok(b.strict(t, abs, args))
    }),
    special("pow", 2, 2, |b, args| {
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
    entry("sqrt", 1, 1, FLOAT, |_, _, a| {
        finite(a[0].as_float().sqrt())
    }),
    entry("exp", 1, 1, FLOAT, |_, _, a| finite(a[0].as_float().exp())),
    entry("sin", 1, 1, FLOAT, |_, _, a| finite(a[0].as_float().sin())),
    entry("cos", 1, 1, FLOAT, |_, _, a| finite(a[0].as_float().cos())),
    entry("tan", 1, 1, FLOAT, |_, _, a| finite(a[0].as_float().tan())),
    entry("cot", 1, 1, FLOAT, |_, _, a| {
        finite(1.0 / a[0].as_float().tan())
    }),
    entry("asin", 1, 1, FLOAT, |_, _, a| {
        finite(a[0].as_float().asin())
    }),
    entry("acos", 1, 1, FLOAT, |_, _, a| {
        finite(a[0].as_float().acos())
    }),
    entry("atan", 1, 2, FLOAT, |_, _, a| {
        finite(match a.get(1) {
            Some(x) => a[0].as_float().atan2(x.as_float()),
            None => a[0].as_float().atan(),
        })
    }),
    entry("log", 1, 2, FLOAT, |cx, _, a| {
        let Some(x) = a.get(1) else {
            return logarithm(cx, a, f64::ln);
        };
        let base = a[0].as_float();
        if base <= 0.0 || base == 1.0 || x.as_float() <= 0.0 {
            return undefined(cx, 3020, "Invalid argument for logarithm");
        }
        finite(x.as_float().ln() / base.ln())
    }),
    entry("radians", 1, 1, FLOAT, |_, _, a| {
        finite(a[0].as_float() * std::f64::consts::PI / 180.0)
    }),
    entry("degrees", 1, 1, FLOAT, |_, _, a| {
        finite(a[0].as_float() * 180.0 / std::f64::consts::PI)
    }),
    entry("ln", 1, 1, FLOAT, |cx, _, a| logarithm(cx, a, f64::ln)),
    entry("log2", 1, 1, FLOAT, |cx, _, a| logarithm(cx, a, f64::log2)),
    entry("log10", 1, 1, FLOAT, |cx, _, a| {
        logarithm(cx, a, f64::log10)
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

fn logarithm<'a>(cx: &mut Cx, a: &[Value<'a>], f: fn(f64) -> f64) -> Result<Value<'a>> {
    let x = a[0].as_float();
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
    let v = to_number(&a[0], arena);
    if v.as_float() >= 0.0 {
        return Ok(v);
    }
    value::arithmetic(b'-', &Value::int(0), &v, arena)
}

fn pow<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let f = a[0].as_float().powf(a[1].as_float());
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
    let t = types::arithmetic(op, l.t, r.t);
    let text = l.t.is_text() || r.t.is_text();
    if op == b'/' {
        // Since MySQL 9 a quotient has only the digits that its type tells.
        let args = vec![l, r, Expr::info(t.scale as i64)];
        return b.strict(t, if text { divide_texts } else { divide }, args);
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
    let f = match (op, text) {
        (b'+', false) => computed::<b'+'>,
        (b'-', false) => computed::<b'-'>,
        (b'*', false) => computed::<b'*'>,
        (_, false) => computed::<b'%'>,
        (b'+', true) => of_texts::<b'+'>,
        (b'-', true) => of_texts::<b'-'>,
        (b'*', true) => of_texts::<b'*'>,
        (_, true) => of_texts::<b'%'>,
    };
    b.pair(t, f, kernel, l, r)
}

fn computed<'a, const OP: u8>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = value::arithmetic(OP, &a[0], &a[1], arena)?;
    if v.is_null() && OP == b'%' {
        return by_zero(cx);
    }
    Ok(v)
}

fn of_texts<'a, const OP: u8>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    check_number(cx, &a[0])?;
    check_number(cx, &a[1])?;
    computed::<OP>(cx, arena, a)
}

fn divide<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = value::arithmetic(b'/', &a[0], &a[1], arena)?;
    if v.is_null() {
        return by_zero(cx);
    }
    let scale = a[2].n as u8;
    if v.kind == Kind::Decimal && v.scale > scale {
        return Ok(decimal::rescale(&v, scale, arena));
    }
    Ok(v)
}

fn divide_texts<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    check_number(cx, &a[0])?;
    check_number(cx, &a[1])?;
    divide(cx, arena, a)
}

/// l DIV r
pub fn integer_divide(b: &mut Build, l: Expr, r: Expr) -> Expr {
    let unsigned = l.t.kind == Kind::Uint || r.t.kind == Kind::Uint;
    let mut t = Type::of(if unsigned { Kind::Uint } else { Kind::Int });
    if l.t.is_integer() {
        t.length = l.t.digits();
    }
    b.strict(t, div, vec![l, r])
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
        t = types::arithmetic(b'-', Type::of(Kind::Int).always(), t);
    }
    b.strict(t, negative, vec![e])
}

fn negative<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].kind == Kind::Uint {
        if a[0].n > 1 << 63 {
            return Err(out_of_range("BIGINT"));
        }
        return Ok(Value::int((a[0].n as i64).wrapping_neg()));
    }
    value::arithmetic(b'-', &Value::int(0), &a[0], arena)
}

const ROUND: i64 = 0;
const CUT: i64 = 1;
const FLOOR: i64 = 2;
const CEIL: i64 = 3;

const MOST_PLACES: i64 = decimal::MAX_SCALE as i64;
const LEAST_PLACES: i64 = -(decimal::MAX_DIGITS as i64);

/// ROUND(e, places)
pub fn round_to(b: &mut Build, e: Expr, places: i64) -> Expr {
    rounding(b, ROUND, vec![e, Expr::literal(&Value::int(places))])
}

/// ROUND, TRUNCATE, FLOOR and CEILING.
fn rounding(b: &mut Build, how: i64, mut args: Vec<Expr>) -> Expr {
    let x = args[0].t;
    let mut t = x;
    (t.truth, t.fill) = (false, 0);
    if !t.is_number() {
        t = types::arithmetic(b'+', t, Type::of(Kind::Int).always());
    }
    if t.is_integer() && t.width.is_some() {
        t.width = Some(ColumnType::BigInt);
    }
    // The number of digits is part of the type if it is a constant.
    let places = match args.get(1) {
        None => Some(0),
        Some(p) => p.value().filter(Value::is_integer).map(|v| {
            let n = if v.kind == Kind::Uint {
                MOST_PLACES
            } else {
                v.as_int()
            };
            n.clamp(LEAST_PLACES, MOST_PLACES)
        }),
    };
    let to_places = how == ROUND || how == CUT;
    if t.kind == Kind::Decimal
        && let Some(n) = places
    {
        if to_places {
            let scale = t.scale.min(n.max(0) as u8);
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
            (Kind::Float, Some(n)) => x.scale.min(n.max(0) as u8),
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

/// The number of digits is not a constant, so that a Decimal keeps its scale.
const COMPUTED: i64 = 8;

fn round<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let t = Type::unpacked(a[3].n);
    let computed = a[2].as_int() & COMPUTED != 0;
    let how = a[2].as_int() & 7;
    check_number(cx, &a[0])?;
    let mut v = to_number(&a[0], arena);
    let places = match &a[1] {
        n if n.kind == Kind::Uint && n.n > 1000 => MOST_PLACES,
        n => whole(n, arena).clamp(LEAST_PLACES, MOST_PLACES),
    } as i32;
    if computed && t.kind == Kind::Decimal {
        let d = to_decimal(&v, arena).unwrap_or(Value::NULL);
        let d = round_decimal(&d, places, how == ROUND, arena);
        return Ok(decimal::rescale(&d, t.scale, arena));
    }
    if v.is_integer() && places >= 0 {
    } else if v.kind == Kind::Float {
        let f = v.as_float();
        let unit = 10f64.powi(places);
        let r = match how {
            FLOOR => f.floor(),
            CEIL => f.ceil(),
            ROUND => (f * unit).round_ties_even() / unit,
            _ => (f * unit).trunc() / unit,
        };
        v = Value::float(if r.is_finite() { r } else { f });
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
        return Err(crate::error::error(
            crate::error::code::OUT_OF_RANGE,
            "BIGINT value is out of range in 'expression'",
        ));
    }
    Ok(out)
}

fn extreme(b: &mut Build, args: Vec<Expr>, largest: bool) -> Result<Expr> {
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
        // Other values are read as dates, and the result is the text of one.
        let t = match has(Kind::Datetime) {
            true => Type::of(Kind::Datetime).scale(args.iter().fold(0, |n, a| n.max(a.t.scale))),
            false => Type::of(Kind::Date),
        };
        let t = if args.iter().all(|a| a.t.not_null) {
            t.always()
        } else {
            t
        };
        let args = args
            .into_iter()
            .map(|a| super::clock::as_date(b, a, t, false));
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
        let args = args.into_iter().map(|a| b.given(a, t)).collect();
        let e = b.strict(t, f, args);
        return Ok(b.strict(t, all_digits, vec![e, Expr::info(t.scale as i64)]));
    }
    let args = args.into_iter().map(|a| b.given(a, t)).collect();
    Ok(b.strict(t, f, args))
}

/// A DECIMAL with as many digits after the point as its type has.
pub fn all_digits<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(decimal::rescale(&a[0], a[1].n as u8, arena))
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
        pub fn $name<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
            let ($x, $y) = (bits(&a[0], arena), bits(&a[1], arena));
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
    _: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let (s, n) = (a[0].text(arena), bits(&a[1], arena));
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

pub fn bit_not<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::uint(!bits(&a[0], arena)))
}
