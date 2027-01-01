//! Writes documents in the format in which MySQL stores them and has them in its binary log.

use super::*;
use crate::datetime;

const SMALL_OBJECT: u8 = 0;
const SMALL_ARRAY: u8 = 2;
const LITERAL: u8 = 4;
const INT16: u8 = 5;
const INT32: u8 = 7;
const INT64: u8 = 9;
const UINT16: u8 = 6;
const UINT32: u8 = 8;
const UINT64: u8 = 10;
const FLOAT: u8 = 11;
const STRING: u8 = 12;
const CUSTOM: u8 = 15;

/// Appends a document with its type.
pub fn write_mysql(d: Doc, out: &mut Vec<u8>) {
    out.push(0);
    let at = out.len() - 1;
    out[at] = value(d, out);
}

fn size(mut n: usize, out: &mut Vec<u8>) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn custom(typ: u8, out: &mut Vec<u8>, s: &[u8]) -> u8 {
    out.push(typ);
    size(s.len(), out);
    out.extend_from_slice(s);
    CUSTOM
}

/// Appends a value and returns its type.
fn value(d: Doc, out: &mut Vec<u8>) -> u8 {
    let literal = |out: &mut Vec<u8>, n| {
        out.push(n);
        LITERAL
    };
    match d.item() {
        Item::Null => literal(out, 0),
        Item::Bool(b) => literal(out, if b { 1 } else { 2 }),
        Item::Int(n) => {
            let (typ, size) = match n {
                _ if n == n as i16 as i64 => (INT16, 2),
                _ if n == n as i32 as i64 => (INT32, 4),
                _ => (INT64, 8),
            };
            out.extend_from_slice(&n.to_le_bytes()[..size]);
            typ
        }
        Item::Uint(n) => {
            let (typ, size) = match n {
                0..=0xffff => (UINT16, 2),
                0x1_0000..=0xffff_ffff => (UINT32, 4),
                _ => (UINT64, 8),
            };
            out.extend_from_slice(&n.to_le_bytes()[..size]);
            typ
        }
        Item::Double(f) => {
            out.extend_from_slice(&f.to_le_bytes());
            FLOAT
        }
        Item::Text(s) => {
            size(s.len(), out);
            out.extend_from_slice(s);
            STRING
        }
        Item::Decimal(s) => custom(246, out, &packed_decimal(s)),
        Item::Opaque(t, s) => custom(t, out, s),
        Item::Time(v, stamp) => {
            let typ = match v.kind {
                Kind::Date => 10,
                Kind::Time => 11,
                _ if stamp => 7,
                _ => 12,
            };
            custom(typ, out, &packed_time(&v).to_le_bytes())
        }
        Item::Array(l) => list(l, false, out),
        Item::Object(l) => list(l, true, out),
    }
}

/// A time as MySQL packs it in 64 bits.
fn packed_time(v: &Value) -> i64 {
    if v.kind == Kind::Time {
        let us = v.as_int().unsigned_abs() as i64;
        let (s, fraction) = (us / 1_000_000, us % 1_000_000);
        let n = (s / 3600) << 12 | (s / 60 % 60) << 6 | (s % 60);
        return (n << 24 | fraction) * v.as_int().signum();
    }
    let f = datetime::fields(v);
    let day = (f[0] * 13 + f[1]) << 5 | f[2];
    let time = f[3] << 12 | f[4] << 6 | f[5];
    (day << 17 | time) << 24 | f[6]
}

/// Precision, scale and digits of an exact number, nine digits in four bytes.
fn packed_decimal(s: &[u8]) -> Vec<u8> {
    let negative = s.first() == Some(&b'-');
    let s = &s[negative as usize..];
    let point = s.iter().position(|&c| c == b'.').unwrap_or(s.len());
    let whole = &s[s.iter().take_while(|&&c| c == b'0').count().min(point)..point];
    let fraction = s.get(point + 1..).unwrap_or_default();
    let mut out = vec![
        (whole.len() + fraction.len()).max(1) as u8,
        fraction.len() as u8,
    ];
    let mut put = |digits: &[u8], filled: usize| {
        let n = digits
            .iter()
            .fold(0u32, |n, c| n.wrapping_mul(10).wrapping_add(*c as u32 & 15));
        let size = [0, 1, 1, 2, 2, 3, 3, 4, 4, 4][filled];
        out.extend_from_slice(&n.to_be_bytes()[4 - size..]);
    };
    let (first, rest) = whole.split_at(whole.len() % 9);
    put(first, first.len());
    rest.chunks(9)
        .chain(fraction.chunks(9))
        .for_each(|c| put(c, c.len()));
    if out.len() == 2 {
        out.push(0); // the number 0 has a digit
    }
    if negative {
        out[2..].iter_mut().for_each(|b| *b = !*b);
    }
    out[2] ^= 0x80;
    out
}

fn list(l: List, object: bool, out: &mut Vec<u8>) -> u8 {
    let from = out.len();
    for wide in [2, 4] {
        let entry = 1 + wide + if object { wide + 2 } else { 0 };
        out.resize(from + 2 * wide + l.len() * entry, 0);
        let mut at = from + 2 * wide;
        let mut put = |out: &mut Vec<u8>, n: usize, size: usize| {
            out[at..at + size].copy_from_slice(&n.to_le_bytes()[..size]);
            at += size;
        };
        for i in (0..l.len()).filter(|_| object) {
            let n = out.len() - from;
            put(out, n, wide);
            put(out, l.key(i).len(), 2);
            out.extend_from_slice(l.key(i));
        }
        for d in l.iter() {
            let start = out.len();
            let typ = value(d, out);
            put(out, typ as usize, 1);
            let short = matches!(typ, LITERAL | INT16 | UINT16);
            if short || wide == 4 && matches!(typ, INT32 | UINT32) {
                let mut n = [0; 8];
                let size = out.len() - start;
                n[..size].copy_from_slice(&out[start..]);
                out.truncate(start);
                put(out, u64::from_le_bytes(n) as usize, wide);
            } else {
                put(out, start - from, wide);
            }
        }
        let all = out.len() - from;
        if wide == 4 || all < 1 << 16 {
            out[from..from + wide].copy_from_slice(&l.len().to_le_bytes()[..wide]);
            out[from + wide..from + 2 * wide].copy_from_slice(&all.to_le_bytes()[..wide]);
            let small = if object { SMALL_OBJECT } else { SMALL_ARRAY };
            return small + (wide == 4) as u8;
        }
        out.truncate(from);
    }
    unreachable!("the wide format always fits")
}
