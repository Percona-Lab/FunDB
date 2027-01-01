//! Operations on two values that have a loop of their own.
//!
//! A kernel only knows the usual case: values of the expected types, and results that fit. For all
//! others the function of the front end is called, so that a kernel can make an expression faster
//! but never changes what it means.

use crate::program::Got;
use crate::{Context, Result, chunk::Table};
use fundb_collate::{self as collate, Collation};
use fundb_store::{Kind, Value, value::compare_int};
use std::cmp::Ordering;

/// A comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    #[inline]
    pub fn holds(self, o: Ordering) -> bool {
        match self {
            Cmp::Eq => o.is_eq(),
            Cmp::Ne => o.is_ne(),
            Cmp::Lt => o.is_lt(),
            Cmp::Le => o.is_le(),
            Cmp::Gt => o.is_gt(),
            Cmp::Ge => o.is_ge(),
        }
    }

    /// The same with the sides exchanged.
    pub fn turned(self) -> Cmp {
        match self {
            Cmp::Lt => Cmp::Gt,
            Cmp::Le => Cmp::Ge,
            Cmp::Gt => Cmp::Lt,
            Cmp::Ge => Cmp::Le,
            c => c,
        }
    }

    pub fn negated(self) -> Cmp {
        match self {
            Cmp::Eq => Cmp::Ne,
            Cmp::Ne => Cmp::Eq,
            Cmp::Lt => Cmp::Ge,
            Cmp::Le => Cmp::Gt,
            Cmp::Gt => Cmp::Le,
            Cmp::Ge => Cmp::Lt,
        }
    }
}

/// What a kernel computes. The result of a comparison is 1 or 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    /// Always the function.
    None,
    /// Integers, signed or not.
    Ints(Cmp),
    /// Values of the same type whose numbers are in order: dates and times.
    Numbers(Cmp),
    /// Decimals with the same scale.
    Decimals(Cmp),
    Floats(Cmp),
    /// Texts in a collation.
    Texts(Cmp, Collation),
    Bytes(Cmp),
    /// Signed integers.
    AddInts,
    SubtractInts,
    MultiplyInts,
    /// Decimals with the same scale.
    AddDecimals,
    SubtractDecimals,
    MultiplyDecimals,
}

/// Runs a comparison as a loop that knows which one it is.
macro_rules! each_cmp {
    ($cmp:expr, |$holds:ident| $run:expr) => {
        match $cmp {
            Cmp::Eq => {
                let $holds = |o: Ordering| o.is_eq();
                $run
            }
            Cmp::Ne => {
                let $holds = |o: Ordering| o.is_ne();
                $run
            }
            Cmp::Lt => {
                let $holds = |o: Ordering| o.is_lt();
                $run
            }
            Cmp::Le => {
                let $holds = |o: Ordering| o.is_le();
                $run
            }
            Cmp::Gt => {
                let $holds = |o: Ordering| o.is_gt();
                $run
            }
            Cmp::Ge => {
                let $holds = |o: Ordering| o.is_ge();
                $run
            }
        }
    };
}

#[inline]
fn flag(b: bool) -> Option<Value<'static>> {
    Some(Value::int(b as i64))
}

/// A decimal that fits into 64 bits.
#[inline]
fn small(v: &Value, scale: u8) -> Option<i64> {
    (v.kind == Kind::Decimal && v.scale == scale && v.s.is_empty()).then_some(v.n as i64)
}

/// More than 18 digits may not be a small decimal.
#[inline]
fn decimal(n: Option<i64>, scale: u8) -> Option<Value<'static>> {
    let n = n.filter(|n| n.unsigned_abs() < 1_000_000_000_000_000_000)?;
    Some(Value::number_of(Kind::Decimal, scale, n as u64))
}

#[inline]
fn ints(a: &Value, b: &Value) -> Option<(i64, i64)> {
    (a.kind == Kind::Int && b.kind == Kind::Int).then_some((a.n as i64, b.n as i64))
}

/// What a loop over pairs needs.
pub struct Pairs<'s> {
    pub selection: &'s [u32],
    /// NULL if one side is NULL, without calling the function.
    pub strict: bool,
    pub to: u32,
}

impl Kernel {
    /// Computes the pairs of the selected rows.
    pub fn run<'a>(
        self,
        cx: &mut Context<'_>,
        t: &mut Table<'_, 'a>,
        p: &Pairs<'_>,
        (l, r): (&Got<'a>, &Got<'a>),
        slow: impl FnMut(&mut Context<'_>, [Value<'a>; 2]) -> Result<Value<'a>>,
    ) {
        macro_rules! go {
            ($fast:expr) => {
                each(cx, t, p, (l, r), $fast, slow)
            };
        }
        match self {
            Kernel::None => go!(|_, _| None),
            Kernel::Ints(cmp) => each_cmp!(cmp, |holds| go!(|a: &Value, b: &Value| {
                if let Some((a, b)) = ints(a, b) {
                    return flag(holds(a.cmp(&b)));
                }
                let whole = a.is_integer() && b.is_integer();
                whole.then(|| Value::int(holds(compare_int(a, b)) as i64))
            })),
            Kernel::Numbers(cmp) => each_cmp!(cmp, |holds| go!(|a: &Value, b: &Value| {
                let same = a.is_time() && b.is_time();
                same.then(|| Value::int(holds(a.n.cmp(&b.n)) as i64))
            })),
            Kernel::Decimals(cmp) => each_cmp!(cmp, |holds| go!(|a: &Value, b: &Value| {
                flag(holds(small(a, a.scale)?.cmp(&small(b, a.scale)?)))
            })),
            Kernel::Floats(cmp) => each_cmp!(cmp, |holds| go!(|a: &Value, b: &Value| {
                let both = a.kind == Kind::Float && b.kind == Kind::Float;
                let o = f64::from_bits(a.n).partial_cmp(&f64::from_bits(b.n))?;
                both.then(|| Value::int(holds(o) as i64))
            })),
            Kernel::Bytes(cmp) => each_cmp!(cmp, |holds| go!(|a: &Value, b: &Value| {
                let both = a.kind == Kind::Bytes && b.kind == Kind::Bytes;
                both.then(|| Value::int(holds(a.s.cmp(b.s)) as i64))
            })),
            Kernel::Texts(Cmp::Eq, c) => go!(|a: &Value, b: &Value| {
                let both = a.kind == Kind::String && b.kind == Kind::String;
                both.then(|| Value::int((a.s == b.s || collate::equal(a.s, b.s, c)) as i64))
            }),
            Kernel::Texts(Cmp::Ne, c) => go!(|a: &Value, b: &Value| {
                let both = a.kind == Kind::String && b.kind == Kind::String;
                both.then(|| Value::int((a.s != b.s && !collate::equal(a.s, b.s, c)) as i64))
            }),
            Kernel::Texts(cmp, c) => go!(|a: &Value, b: &Value| {
                let both = a.kind == Kind::String && b.kind == Kind::String;
                both.then(|| Value::int(cmp.holds(collate::compare(a.s, b.s, c)) as i64))
            }),
            Kernel::AddInts => go!(|a: &Value, b: &Value| {
                let (a, b) = ints(a, b)?;
                a.checked_add(b).map(Value::int)
            }),
            Kernel::SubtractInts => go!(|a: &Value, b: &Value| {
                let (a, b) = ints(a, b)?;
                a.checked_sub(b).map(Value::int)
            }),
            Kernel::MultiplyInts => go!(|a: &Value, b: &Value| {
                let (a, b) = ints(a, b)?;
                a.checked_mul(b).map(Value::int)
            }),
            Kernel::AddDecimals => go!(|a: &Value, b: &Value| {
                let s = a.scale;
                decimal(small(a, s)?.checked_add(small(b, s)?), s)
            }),
            Kernel::SubtractDecimals => go!(|a: &Value, b: &Value| {
                let s = a.scale;
                decimal(small(a, s)?.checked_sub(small(b, s)?), s)
            }),
            Kernel::MultiplyDecimals => go!(|a: &Value, b: &Value| {
                let (s, t) = (a.scale, b.scale);
                let scale = s.checked_add(t).filter(|s| *s <= 18)?;
                decimal(small(a, s)?.checked_mul(small(b, t)?), scale)
            }),
        }
    }
}

#[inline]
fn each<'a>(
    cx: &mut Context<'_>,
    t: &mut Table<'_, 'a>,
    p: &Pairs<'_>,
    (l, r): (&Got<'a>, &Got<'a>),
    fast: impl Fn(&Value, &Value) -> Option<Value<'static>>,
    mut slow: impl FnMut(&mut Context<'_>, [Value<'a>; 2]) -> Result<Value<'a>>,
) {
    for &i in p.selection {
        if i >= t.end {
            break;
        }
        let row = t.row(i);
        let (a, b) = (l.of(row), r.of(row));
        let v = if p.strict && (a.is_null() || b.is_null()) {
            Value::NULL
        } else if let Some(v) = fast(a, b) {
            v
        } else {
            let both = [*a, *b];
            cx.row = i;
            match slow(cx, both) {
                Ok(v) => v,
                Err(e) => {
                    t.fail(i, e);
                    break;
                }
            }
        };
        t.row(i)[p.to as usize] = v;
    }
}
