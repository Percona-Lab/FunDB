//! Values of MariaDB's types UUID, INET6 and INET4. They have the bytes by which they are
//! ordered. For addresses these are the bytes of the address.

use crate::arena::Arena;
use crate::value::{Kind, Value};
use std::io::Write;
use std::net::Ipv6Addr;

/// How many bytes the values of a kind have.
pub fn size(kind: Kind) -> usize {
    if kind == Kind::Inet4 { 4 } else { 16 }
}

/// The bytes of a UUID in the order in which it is compared: if its version is one of those that
/// have the time in them, its parts are taken from the last to the first.
fn swapped(s: &[u8; 16]) -> [u8; 16] {
    let [a, b, c, d, e, f, g, h, rest @ ..] = *s;
    let [i, j, k, l, m, n, o, p] = rest;
    [k, l, m, n, o, p, i, j, g, h, e, f, a, b, c, d]
}

fn unswapped(s: &[u8; 16]) -> [u8; 16] {
    let [k, l, m, n, o, p, i, j, rest @ ..] = *s;
    let [g, h, e, f, a, b, c, d] = rest;
    [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p]
}

/// The value with these bytes, which are those of the text in their order.
pub fn from_bytes<'a>(kind: Kind, s: &[u8], arena: &'a Arena) -> Option<Value<'a>> {
    if s.len() != size(kind) {
        return None;
    }
    if kind == Kind::Uuid {
        let b: &[u8; 16] = s.try_into().ok()?;
        let (version, variant) = (b[6], b[8]);
        if variant & 0x80 != 0 && version > 0 && version < 0x60 {
            return Some(Value::text_of(kind, arena.short(&swapped(b))));
        }
        if version >= 0x80 && variant > 0 && variant <= 0x80 {
            return None; // it would be taken for one that is swapped
        }
    }
    Some(Value::text_of(kind, arena.short(s)))
}

/// The bytes of an address or UUID in the order of its text.
pub fn bytes(v: &Value) -> Vec<u8> {
    if v.kind == Kind::Uuid
        && let Ok(b) = <&[u8; 16]>::try_from(v.s)
        && b[6] & 0x80 != 0
        && b[8] > 0
        && b[8] < 0x60
    {
        return unswapped(b).to_vec();
    }
    v.s.to_vec()
}

/// Reads the text of an address or UUID.
pub fn parse<'a>(kind: Kind, s: &[u8], arena: &'a Arena) -> Option<Value<'a>> {
    match kind {
        Kind::Inet4 => from_bytes(kind, &parse_inet4(s)?, arena),
        Kind::Inet6 => {
            let b = match parse_inet4(s) {
                Some([a, b, c, d]) => [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, a, b, c, d], // as MariaDB maps it
                None => std::str::from_utf8(s)
                    .ok()?
                    .parse::<Ipv6Addr>()
                    .ok()?
                    .octets(),
            };
            from_bytes(kind, &b, arena)
        }
        _ => {
            let mut b = [0u8; 16];
            let mut n = 0;
            for &c in s {
                if c == b'-' && n > 0 {
                    continue;
                }
                let digit = (c as char).to_digit(16)? as u8;
                let to = b.get_mut(n / 2)?;
                *to = *to << 4 | digit;
                n += 1;
            }
            if n < 32 || s.last() == Some(&b'-') {
                return None;
            }
            from_bytes(kind, &b, arena)
        }
    }
}

/// Reads four numbers of up to three digits each.
fn parse_inet4(s: &[u8]) -> Option<[u8; 4]> {
    let mut out = [0; 4];
    let mut parts = s.split(|&c| c == b'.');
    for o in &mut out {
        let p = parts
            .next()
            .filter(|p| (1..=3).contains(&p.len()) && p.iter().all(u8::is_ascii_digit))?;
        *o = p
            .iter()
            .fold(0u32, |n, c| n * 10 + (c - b'0') as u32)
            .try_into()
            .ok()?;
    }
    parts.next().is_none().then_some(out)
}

pub(crate) fn write_text(v: &Value, out: &mut Vec<u8>) -> std::io::Result<()> {
    if v.kind == Kind::Uuid {
        for (i, b) in bytes(v).iter().enumerate() {
            write!(
                out,
                "{}{b:02x}",
                if matches!(i, 4 | 6 | 8 | 10) { "-" } else { "" }
            )?;
        }
        return Ok(());
    }
    if let Ok([a, b, c, d]) = <[u8; 4]>::try_from(v.s) {
        return write!(out, "{a}.{b}.{c}.{d}");
    }
    let Ok(b) = <[u8; 16]>::try_from(v.s) else {
        return Ok(());
    };
    // The longest sequence of zeros is left out, even if it is only one group.
    let groups = Ipv6Addr::from(b).segments();
    let (mut from, mut zeros, mut i) = (0, 0, 0);
    while i < 8 {
        let n = groups[i..].iter().take_while(|&&g| g == 0).count();
        if n > zeros {
            (from, zeros) = (i, n);
        }
        i += n + 1;
    }
    let mut colon = true;
    i = 0;
    while i < 8 {
        if i == from && zeros > 0 {
            out.extend_from_slice(b"::");
            (i, colon) = (i + zeros, true);
            continue;
        }
        if !colon {
            out.push(b':');
        }
        if i == 6 && from == 0 && (zeros == 6 || zeros == 5 && groups[5] == 0xffff) {
            return write!(out, "{}.{}.{}.{}", b[12], b[13], b[14], b[15]);
        }
        write!(out, "{:x}", groups[i])?;
        (i, colon) = (i + 1, false);
    }
    Ok(())
}
