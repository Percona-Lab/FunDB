//! Functions that encode: digests, checksums and other bases.

use super::{Entry, Returns, entry, special};
use crate::expr::{Build, Expr};
use crate::front::{Cx, truncated};
use crate::types::Type;
use crate::value::{bits, trim, whole};
use fundb_engine::Result;
use fundb_store::{Arena, Kind, Value};
use md5::Digest;
use std::fmt::Write;

const INT: Returns = Returns::Maybe(Type::of(Kind::Int));

pub const TABLE: &[Entry] = &[
    entry("md5", 1, 1, Returns::Ascii(32), |_, arena, a| {
        hexadecimal(&md5::Md5::digest(a[0].text(arena)), arena)
    }),
    entry("sha1", 1, 1, Returns::Ascii(40), |_, arena, a| {
        hexadecimal(&sha1::Sha1::digest(a[0].text(arena)), arena)
    }),
    entry("sha2", 2, 2, Returns::Ascii(128), |_, arena, a| {
        let s = a[0].text(arena);
        match whole(&a[1], arena) {
            0 | 256 => hexadecimal(&sha2::Sha256::digest(s), arena),
            224 => hexadecimal(&sha2::Sha224::digest(s), arena),
            384 => hexadecimal(&sha2::Sha384::digest(s), arena),
            512 => hexadecimal(&sha2::Sha512::digest(s), arena),
            _ => Ok(Value::NULL),
        }
    }),
    special("crc32", 1, 2, |b, args| {
        let t = Type {
            not_null: args.iter().all(|a| a.t.not_null),
            length: 10,
            ..Type::of(Kind::Uint)
        };
        Ok(b.strict(t, checksum, args))
    }),
    special("bin", 1, 1, |b, args| Ok(in_base(b, args, 2))),
    special("oct", 1, 1, |b, args| Ok(in_base(b, args, 8))),
    entry("conv", 3, 3, Returns::Ascii(64), |cx, arena, a| {
        let (from, to) = (whole(&a[1], arena), whole(&a[2], arena));
        if a[0].kind == Kind::Bytes && a[0].scale == 1 {
            return convert(&Value::uint(bits(&a[0], arena)), 10, to, arena);
        }
        let v = convert(&a[0], from, to, arena)?;
        // 2^64 - 1 is also what larger numbers become.
        if !v.is_null() && is_too_large(a[0].text(arena), from) {
            truncated(cx, "DECIMAL", &Value::string(a[0].text(arena)))?;
        }
        Ok(v)
    }),
    entry("bit_count", 1, 1, INT, |_, arena, a| {
        let n = match a[0].kind {
            Kind::Bytes if a[0].scale == 0 => a[0].s.iter().map(|b| b.count_ones()).sum(),
            _ => bits(&a[0], arena).count_ones(),
        };
        Ok(Value::int(n as i64))
    }),
];

fn checksum<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (from, text) = super::maria::from_and_text(cx, arena, a)?;
    let mut sum = crc32fast::Hasher::new_with_initial(from);
    sum.update(text);
    Ok(Value::uint(sum.finalize() as u64))
}

fn hexadecimal<'a>(bytes: &[u8], arena: &'a Arena) -> Result<Value<'a>> {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}"); // writing to a String does not fail
    }
    Ok(Value::string(arena.copy(out.as_bytes())?))
}

fn in_base(b: &mut Build, args: Vec<Expr>, base: i64) -> Expr {
    let t = Type {
        length: 64,
        collation: b.text,
        ..Type::of(Kind::String)
    };
    let args = args.into_iter().chain([Expr::info(base)]).collect();
    b.strict(
        t,
        |_, arena, a| convert(&a[0], 10, a[1].as_int(), arena),
        args,
    )
}

fn is_too_large(text: &[u8], base: i64) -> bool {
    let digit = |&b: &u8| (b as char).to_digit(base.unsigned_abs() as u32);
    let text = trim(text);
    let text = text.strip_prefix(b"-").unwrap_or(text);
    let mut digits = text.iter().map_while(digit);
    text.len() > 12
        && digits
            .try_fold(0u64, |n, d| {
                n.checked_mul(base.unsigned_abs())?.checked_add(d as u64)
            })
            .is_none()
}

/// The digits of a number in another base. A negative base means numbers with a sign.
fn convert<'a>(v: &Value, from: i64, to: i64, arena: &'a Arena) -> Result<Value<'a>> {
    let good = |b: i64| (2..=36).contains(&b.abs());
    if !good(from) || !good(to) {
        return Ok(Value::NULL);
    }
    let text = trim(v.text(arena));
    let (negative, digits) = match text.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, text),
    };
    let base = from.unsigned_abs();
    let n = digits
        .iter()
        .map_while(|&b| (b as char).to_digit(base as u32))
        .fold(0u64, |n, d| n.saturating_mul(base).saturating_add(d as u64));
    let n = if negative { n.wrapping_neg() } else { n };
    let shown_negative = to < 0 && (n as i64) < 0;
    let mut n = if shown_negative { n.wrapping_neg() } else { n };
    let mut out = [0; 65];
    let mut at = out.len();
    loop {
        at -= 1;
        let digit = (n % to.unsigned_abs()) as u32;
        let digit = char::from_digit(digit, 36).unwrap_or('0');
        out[at] = digit.to_ascii_uppercase() as u8;
        n /= to.unsigned_abs();
        if n == 0 {
            break;
        }
    }
    if shown_negative {
        at -= 1;
        out[at] = b'-';
    }
    Ok(Value::string(arena.copy(&out[at..])?))
}
