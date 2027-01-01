//! Exact numbers.
//!
//! A Decimal is an unscaled number / 10^scale. The unscaled number is in `n` if it fits 64 bits,
//! and otherwise in `s`, in two's complement with the highest byte first and no more bytes than
//! needed. So it can be used where it is stored.

use crate::arena::Arena;
use crate::value::{Kind, Value, trim};
use num_bigint::{BigInt, Sign};
use std::cmp::Ordering;

pub const MAX_DIGITS: usize = 65;
pub const MAX_SCALE: u8 = 30;

/// An integer of any size.
#[derive(Clone, Debug)]
pub enum Num {
    Small(i128),
    Big(Box<BigInt>),
}

const POWERS: [i128; 39] = {
    let mut p = [1; 39];
    let mut i = 1;
    while i < 39 {
        p[i] = p[i - 1] * 10;
        i += 1;
    }
    p
};

fn big_power(n: u32) -> BigInt {
    BigInt::from(10).pow(n)
}

impl Num {
    fn big(&self) -> BigInt {
        match self {
            Num::Small(n) => (*n).into(),
            Num::Big(n) => (**n).clone(),
        }
    }

    fn from_big(n: BigInt) -> Num {
        match i128::try_from(&n) {
            Ok(n) => Num::Small(n),
            Err(_) => Num::Big(n.into()),
        }
    }

    /// Reads what `to_bytes` has made.
    pub fn from_bytes(b: &[u8]) -> Num {
        if b.len() > 16 {
            return Num::Big(BigInt::from_signed_bytes_be(b).into());
        }
        let mut all = [if b.first().is_some_and(|b| b & 0x80 != 0) {
            0xff
        } else {
            0
        }; 16];
        all[16 - b.len()..].copy_from_slice(b);
        Num::Small(i128::from_be_bytes(all))
    }

    /// Two's complement with the highest byte first, as short as possible.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Num::Small(n) => {
                let b = n.to_be_bytes();
                let bits = if *n < 0 {
                    n.leading_ones()
                } else {
                    n.leading_zeros()
                };
                b[(bits.saturating_sub(1) / 8) as usize..].to_vec()
            }
            Num::Big(n) => n.to_signed_bytes_be(),
        }
    }

    pub fn is_negative(&self) -> bool {
        match self {
            Num::Small(n) => *n < 0,
            Num::Big(n) => n.sign() == Sign::Minus,
        }
    }

    /// The bytes of the number without its sign, the highest first and not 0.
    pub fn magnitude(&self) -> Vec<u8> {
        match self {
            Num::Small(n) => {
                let n = n.unsigned_abs();
                n.to_be_bytes()[n.leading_zeros() as usize / 8..].to_vec()
            }
            Num::Big(n) => n.magnitude().to_bytes_be(),
        }
    }

    pub fn from_magnitude(negative: bool, b: &[u8]) -> Num {
        Num::from_big(BigInt::from_bytes_be(
            if negative { Sign::Minus } else { Sign::Plus },
            b,
        ))
    }

    fn times_power(&self, n: u32) -> Num {
        if let (Num::Small(x), Some(p)) = (self, POWERS.get(n as usize))
            && let Some(x) = x.checked_mul(*p)
        {
            return Num::Small(x);
        }
        Num::from_big(self.big() * big_power(n))
    }

    /// Divides by 10^n and rounds half away from zero.
    fn by_power(&self, n: u32) -> Num {
        if let (Num::Small(x), Some(&p)) = (self, POWERS.get(n as usize)) {
            let (q, r) = (x / p, x % p);
            return Num::Small(
                if r.unsigned_abs() >= p.unsigned_abs() - r.unsigned_abs() && r != 0 {
                    q + r.signum()
                } else {
                    q
                },
            );
        }
        let (x, p) = (self.big(), big_power(n));
        let half = &p / 2;
        Num::from_big(if x.sign() == Sign::Minus {
            (x - half) / p
        } else {
            (x + half) / p
        })
    }

    fn cmp(&self, o: &Num) -> Ordering {
        match (self, o) {
            (Num::Small(a), Num::Small(b)) => a.cmp(b),
            _ => self.big().cmp(&o.big()),
        }
    }
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Num::Small(n) => n.fmt(f),
            Num::Big(n) => n.fmt(f),
        }
    }
}

/// n / 10^scale.
pub fn decimal<'a>(n: &Num, scale: u8, arena: &'a Arena) -> Value<'a> {
    if let Num::Small(n) = n
        && let Ok(n) = i64::try_from(*n)
    {
        return small(n, scale);
    }
    Value {
        s: arena.short(&n.to_bytes()),
        ..small(0, scale)
    }
}

#[inline]
fn small(n: i64, scale: u8) -> Value<'static> {
    Value::number_of(Kind::Decimal, scale, n as u64)
}

/// The digits of a Decimal, or the value of an integer.
pub fn unscaled(v: &Value) -> Num {
    if v.kind == Kind::Uint {
        Num::Small(v.n as i128)
    } else if v.s.is_empty() {
        Num::Small(v.as_int() as i128)
    } else {
        Num::from_bytes(v.s)
    }
}

/// Converts text like -12.50. Exponents are no part of it.
pub fn parse<'a>(s: &[u8], arena: &'a Arena) -> Option<Value<'a>> {
    let s = trim(s);
    let (negative, digits) = match s {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, s),
    };
    let point = digits
        .iter()
        .position(|&c| c == b'.')
        .unwrap_or(digits.len());
    let (whole, mut frac) = (
        &digits[..point],
        digits.get(point + 1..).unwrap_or_default(),
    );
    if whole.len() + frac.len() == 0 || !whole.iter().chain(frac).all(u8::is_ascii_digit) {
        return None;
    }
    let up = frac.get(MAX_SCALE as usize).is_some_and(|&c| c >= b'5');
    frac = &frac[..frac.len().min(MAX_SCALE as usize)];
    let all = whole.iter().chain(frac);
    let n = if whole.len() + frac.len() <= 38 {
        let n = all.fold(0i128, |n, c| n * 10 + (c - b'0') as i128) + up as i128;
        Num::Small(if negative { -n } else { n })
    } else {
        let digits: Vec<u8> = all.map(|c| c - b'0').collect();
        let n = BigInt::from_radix_be(Sign::Plus, &digits, 10)? + up as i32;
        Num::from_big(if negative { -n } else { n })
    };
    Some(decimal(&n, frac.len() as u8, arena))
}

/// Converts any number.
pub fn from_number<'a>(v: &Value<'a>, arena: &'a Arena) -> Option<Value<'a>> {
    match v.kind {
        Kind::Decimal => Some(*v),
        Kind::Int => Some(small(v.as_int(), 0)),
        Kind::Uint => Some(decimal(&unscaled(v), 0, arena)),
        Kind::Float => {
            let f = f64::from_bits(v.n);
            if !f.is_finite() || f.abs() >= 1e65 {
                return None;
            }
            let mut s = vec![];
            crate::value::write_positional(f, &mut s);
            parse(&s, arena)
        }
        _ => None,
    }
}

/// Rounds a Decimal, half away from zero, to so many digits after the point.
pub fn rescale<'a>(v: &Value<'a>, scale: u8, arena: &'a Arena) -> Value<'a> {
    if v.scale == scale {
        *v
    } else {
        decimal(&scaled(v, scale), scale, arena)
    }
}

fn scaled(v: &Value, scale: u8) -> Num {
    let n = unscaled(v);
    match scale.cmp(&v.scale) {
        Ordering::Equal => n,
        Ordering::Greater => n.times_power((scale - v.scale) as u32),
        Ordering::Less => n.by_power((v.scale - scale) as u32),
    }
}

/// Orders two Decimals.
pub fn compare(a: &Value, b: &Value) -> Ordering {
    if a.scale == b.scale && a.s.is_empty() && b.s.is_empty() {
        return a.as_int().cmp(&b.as_int());
    }
    let s = a.scale.max(b.scale);
    scaled(a, s).cmp(&scaled(b, s))
}

/// a + b.
#[inline]
pub fn add<'a>(a: &Value, b: &Value, arena: &'a Arena) -> Value<'a> {
    if a.scale == b.scale
        && a.s.is_empty()
        && b.s.is_empty()
        && let Some(n) = a.as_int().checked_add(b.as_int())
    {
        return small(n, a.scale);
    }
    sum(a, b, false, arena)
}

/// a - b.
pub fn subtract<'a>(a: &Value, b: &Value, arena: &'a Arena) -> Value<'a> {
    sum(a, b, true, arena)
}

fn sum<'a>(a: &Value, b: &Value, minus: bool, arena: &'a Arena) -> Value<'a> {
    let s = a.scale.max(b.scale);
    let (x, y) = (scaled(a, s), scaled(b, s));
    let n = match (&x, &y) {
        (Num::Small(x), Num::Small(y)) => if minus {
            x.checked_sub(*y)
        } else {
            x.checked_add(*y)
        }
        .map(Num::Small),
        _ => None,
    };
    let n = n.unwrap_or_else(|| {
        Num::from_big(if minus {
            x.big() - y.big()
        } else {
            x.big() + y.big()
        })
    });
    decimal(&n, s, arena)
}

/// a * b.
#[inline]
pub fn multiply<'a>(a: &Value, b: &Value, arena: &'a Arena) -> Value<'a> {
    let s = a.scale.saturating_add(b.scale);
    if s <= MAX_SCALE
        && a.s.is_empty()
        && b.s.is_empty()
        && let Some(n) = a.as_int().checked_mul(b.as_int())
    {
        return small(n, s);
    }
    let (x, y) = (unscaled(a), unscaled(b));
    let n = match (&x, &y) {
        (Num::Small(x), Num::Small(y)) => x.checked_mul(*y).map(Num::Small),
        _ => None,
    };
    let n = n.unwrap_or_else(|| Num::from_big(x.big() * y.big()));
    if s <= MAX_SCALE {
        decimal(&n, s, arena)
    } else {
        decimal(&n.by_power((s - MAX_SCALE) as u32), MAX_SCALE, arena)
    }
}

/// a / b with at least so many digits `more` than a has, as MySQL does, or nothing if b is 0.
pub fn divide<'a>(a: &Value, b: &Value, more: u8, arena: &'a Arena) -> Option<Value<'a>> {
    let words = |digits: u32| digits.div_ceil(9) * 9;
    let (of_a, of_b) = (a.scale as u32, b.scale as u32);
    let (x, y) = (words(of_a), words(of_b));
    let more = (more as u32 + of_a + of_b).saturating_sub(x + y);
    let s = words(x + y + more).min(81);
    let n = unscaled(a).times_power((s + of_b).saturating_sub(of_a));
    let by = unscaled(b);
    let n = match (&n, &by) {
        (_, Num::Small(0)) => return None,
        (Num::Small(n), Num::Small(by)) => n.checked_div(*by).map(Num::Small),
        _ => None,
    };
    let n = match n {
        Some(n) => n,
        None => Num::from_big(
            unscaled(a)
                .times_power((s + of_b).saturating_sub(of_a))
                .big()
                / by.big(),
        ),
    };
    Some(decimal(&n, s as u8, arena))
}

/// The number of significant digits of a Decimal.
pub fn digits(v: &Value) -> usize {
    let s = unscaled(v).to_string();
    s.trim_start_matches('-').len()
}

pub(crate) fn write_text(v: &Value, out: &mut Vec<u8>) {
    let scale = v.scale as usize;
    let text;
    let (negative, mut small) = (
        if v.s.is_empty() {
            v.as_int() < 0
        } else {
            unscaled(v).is_negative()
        },
        [b'0'; 20],
    );
    let digits = if v.s.is_empty() {
        let (mut n, mut at) = (v.as_int().unsigned_abs(), small.len());
        while n > 0 || at == small.len() {
            at -= 1;
            small[at] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        &small[at..]
    } else {
        text = unscaled(v).to_string();
        text.as_bytes()
            .strip_prefix(b"-")
            .unwrap_or(text.as_bytes())
    };
    if negative {
        out.push(b'-');
    }
    let (whole, part) = digits.split_at(digits.len().saturating_sub(scale));
    out.extend_from_slice(if whole.is_empty() { b"0" } else { whole });
    if scale > 0 {
        out.push(b'.');
        out.resize(out.len() + scale - part.len(), b'0');
        out.extend_from_slice(part);
    }
}

pub(crate) fn to_float(v: &Value) -> f64 {
    // Both are exact as floating point numbers, so that their quotient is the nearest one.
    if v.s.is_empty() && v.as_int().unsigned_abs() < 1 << 53 && v.scale <= 22 {
        return v.as_int() as f64 / POWERS[v.scale as usize] as f64;
    }
    let mut s = vec![];
    write_text(v, &mut s);
    crate::value::numeric_prefix(&s)
}
