//! Functions that encode: digests, checksums and other bases.

use super::encode::integer;
use super::{Entry, Returns, entry, special};
use crate::error::error;
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front, truncated};
use crate::stats::{digest_text, hash};
use crate::types::{MAX_PACKET, Type};
use crate::value::{bits, trim};
use fundb_engine::Result;
use fundb_store::{Arena, Kind, Value};
use md5::Digest;
use std::fmt::Write;

const INT: Returns = Returns::Maybe(Type::of(Kind::Int));

pub const TABLE: &[Entry] = &[
    special("statement_digest", 1, 1, |b, args| {
        let t = Type::of(Kind::String).length(64);
        Ok(b.strict(
            Type {
                collation: b.text,
                ..t
            },
            digest::<true>,
            args,
        ))
    }),
    special("statement_digest_text", 1, 1, |b, args| {
        let t = Type::of(Kind::String).length(MAX_PACKET as u32);
        Ok(b.strict(
            Type {
                collation: b.text,
                ..t
            },
            digest::<false>,
            args,
        ))
    }),
    entry("md5", 1, 1, Returns::Ascii(32), |_, arena, a| {
        hexadecimal(&md5::Md5::digest(a[0].text(arena)), arena)
    }),
    entry("sha1", 1, 1, Returns::Ascii(40), |_, arena, a| {
        hexadecimal(&sha1::Sha1::digest(a[0].text(arena)), arena)
    }),
    special("sha2", 2, 2, |b, args| {
        let t = Type {
            collation: b.text,
            ..Type::of(Kind::String).length(128)
        };
        Ok(b.call(t, sha2, args))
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
        let from = integer(cx, &a[1], arena)? as i64;
        let to = integer(cx, &a[2], arena)? as i64;
        convert(cx, &a[0], from, to, arena)
    }),
    entry("bit_count", 1, 1, INT, |cx, arena, a| {
        let n = match a[0].kind {
            Kind::Bytes if a[0].scale == 0 => a[0].s.iter().map(|b| b.count_ones()).sum(),
            _ => integer(cx, &a[0], arena)?.count_ones(),
        };
        Ok(Value::int(n as i64))
    }),
];

fn sha2<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let size = match a[1].is_null() {
        true => -1,
        false => integer(cx, &a[1], arena)? as i64,
    };
    let s = a[0].text(arena);
    match size {
        0 | 224 | 256 | 384 | 512 if a[0].is_null() => Ok(Value::NULL),
        0 | 256 => hexadecimal(&sha2::Sha256::digest(s), arena),
        224 => hexadecimal(&sha2::Sha224::digest(s), arena),
        384 => hexadecimal(&sha2::Sha384::digest(s), arena),
        512 => hexadecimal(&sha2::Sha512::digest(s), arena),
        _ => {
            let text = "Incorrect parameters in the call to native function 'sha2'";
            cx.warn(1583, text);
            Ok(Value::NULL)
        }
    }
}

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
        |cx, arena, a| convert(cx, &a[0], 10, a[1].as_int(), arena),
        args,
    )
}

/// The digits of a number in another base. A negative base means numbers with a sign.
fn convert<'a>(
    cx: &mut Cx,
    v: &Value<'a>,
    from: i64,
    to: i64,
    arena: &'a Arena,
) -> Result<Value<'a>> {
    let good = |b: i64| (2..=36).contains(&b.unsigned_abs());
    let all = v.text(arena);
    if !good(from) || !good(to) || all.is_empty() {
        return Ok(Value::NULL);
    }
    let n = if v.kind == Kind::Bytes && v.scale == 1 {
        bits(v, arena) // a hexadecimal number
    } else {
        let text = trim(all);
        let (negative, digits) = match text.split_first() {
            Some((b'-', rest)) => (true, rest),
            Some((b'+', rest)) => (false, rest),
            _ => (false, text),
        };
        let base = from.unsigned_abs();
        let digit = |&b: &u8| (b as char).to_digit(base as u32);
        let any = digits.first().and_then(digit).is_some();
        let mut each = digits.iter().map_while(digit);
        let n = each.try_fold(0u64, |n, d| n.checked_mul(base)?.checked_add(d as u64));
        if n.is_none() || !any {
            truncated(cx, "DECIMAL", &Value::string(all))?;
        }
        match n {
            Some(n) if negative => n.wrapping_neg(),
            None if negative => 0,
            n => n.unwrap_or(u64::MAX),
        }
    };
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

/// What statements have in common that differ only in their values, or the hash of it.
fn digest<'a, const HASH: bool>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let (s, modes) = (a[0].text(arena), &cx.front::<Front>()?.modes);
    let mut p = fundb_parser::Parser::new();
    p.sql_mode = modes.flags;
    let wrong = match p.parse(s) {
        Ok(found) if found.is_empty() => Some("Query was empty".into()),
        Ok(_) => None,
        Err(e) => Some(match crate::statement::syntax(&e, false) {
            fundb_engine::Error::Raised(r) => r.text.to_string(),
            e => e.to_string(),
        }),
    };
    if let Some(wrong) = wrong {
        let text = format!("Could not parse argument to digest function: \"{wrong}\".");
        return Err(error(3676, text));
    }
    let text = digest_text(s, modes.reading());
    let out = if HASH { hash(&text) } else { text };
    Ok(Value::string(arena.copy(out.as_bytes())?))
}
