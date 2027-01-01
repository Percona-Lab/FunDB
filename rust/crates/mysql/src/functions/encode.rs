//! Functions that encode bytes and addresses: Base64, compression, UUIDs and network addresses.

use super::{Entry, Returns, entry, special};
use crate::error::{error, out_of_range};
use crate::expr::{Build, Expr, PER_ROW};
use crate::front::{Cx, Front, truncated};
use crate::types::{MAX_PACKET, Type};
use crate::value::{bits, in_warning, trim, truth, whole};
use fundb_engine::Result;
use fundb_store::{Arena, Kind, Value, address};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TABLE: &[Entry] = &[
    special("to_base64", 1, 1, |b, args| {
        let n = args[0].t.chars().saturating_mul(4).div_ceil(3) + 3;
        let t = Type {
            length: n + n / 76,
            collation: b.text,
            ..Type::of(Kind::String)
        };
        Ok(b.strict(t, to_base64, args))
    }),
    special("from_base64", 1, 1, |b, args| {
        let t = Type::of(Kind::Bytes).length(args[0].t.chars().div_ceil(4) * 3);
        Ok(b.strict(t, from_base64, args))
    }),
    special("compress", 1, 1, |b, args| {
        let t = Type::of(Kind::Bytes).length(args[0].t.chars().saturating_mul(4) + 120);
        Ok(b.strict(t, compress, args))
    }),
    entry(
        "uncompress",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Bytes).length(MAX_PACKET as u32)),
        uncompress,
    ),
    entry(
        "uncompressed_length",
        1,
        1,
        Returns::Count,
        |cx, arena, a| {
            let s = a[0].text(arena);
            let n = match size_of_compressed(s) {
                None if !s.is_empty() => {
                    corrupted(cx);
                    0
                }
                n => n.unwrap_or(0),
            };
            Ok(Value::int(n as i64))
        },
    ),
    entry(
        "inet_aton",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Uint).length(21)),
        inet_aton,
    ),
    entry("inet_ntoa", 1, 1, Returns::Ascii(15), inet_ntoa),
    entry(
        "inet6_aton",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Bytes).length(16)),
        |cx, arena, a| match inet6(a[0].text(arena)) {
            Some((s, n)) => Ok(Value::bytes(arena.copy(&s[..n])?)),
            None => wrong_text(cx, a[0].text(arena), "inet6_aton"),
        },
    ),
    entry("inet6_ntoa", 1, 1, Returns::Ascii(39), |cx, arena, a| {
        let s = a[0].text(arena);
        let kind = if s.len() == 4 {
            Kind::Inet4
        } else {
            Kind::Inet6
        };
        match address::from_bytes(kind, s, arena).filter(|_| a[0].kind == Kind::Bytes) {
            Some(v) => Ok(Value::string(v.text(arena))),
            None => wrong_text(cx, s, "inet6_ntoa"),
        }
    }),
    entry("is_ipv4", 1, 1, Returns::Truth, |_, arena, a| {
        let size = inet6(a[0].text(arena)).map(|p| p.1);
        Ok(Value::int((size == Some(4)) as i64))
    }),
    entry("is_ipv6", 1, 1, Returns::Truth, |_, arena, a| {
        let size = inet6(a[0].text(arena)).map(|p| p.1);
        Ok(Value::int((size == Some(16)) as i64))
    }),
    entry("is_ipv4_compat", 1, 1, Returns::Truth, |_, _, a| {
        let n = as_number(&a[0]);
        Ok(Value::int(n.is_some_and(|n| n > 1 && n >> 32 == 0) as i64))
    }),
    entry("is_ipv4_mapped", 1, 1, Returns::Truth, |_, _, a| {
        let n = as_number(&a[0]);
        Ok(Value::int(n.is_some_and(|n| n >> 32 == 0xffff) as i64))
    }),
    entry(
        "is_uuid",
        1,
        1,
        Returns::Maybe(Type::TRUTH.nullable()),
        |_, arena, a| Ok(Value::int(uuid_bytes(a[0].text(arena)).is_some() as i64)),
    ),
    special("uuid_to_bin", 1, 2, |b, args| {
        Ok(b.call(Type::of(Kind::Bytes).length(16), uuid_to_bin, args))
    }),
    special("bin_to_uuid", 1, 2, |b, args| {
        Ok(b.call(uuid_type(b).nullable(), bin_to_uuid, args))
    }),
    special("uuid", 0, 0, |b, args| {
        Ok(b.session(uuid_type(b), uuid, args, PER_ROW))
    }),
    special("uuid_short", 0, 0, |b, args| {
        let t = Type::of(Kind::Uint).length(21).always();
        Ok(b.session(t, uuid_short, args, PER_ROW))
    }),
    special("random_bytes", 1, 1, |b, args| {
        let t = Type::of(Kind::Bytes).length(1024);
        Ok(b.session(t, random_bytes, args, PER_ROW))
    }),
    special("rand", 0, 1, rand),
];

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 in lines of 76 characters.
fn to_base64<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let size = s.len().div_ceil(3) * 4;
    let size = size + size.saturating_sub(1) / 76;
    if size > MAX_PACKET {
        return super::text::too_long(cx, "to_base64");
    }
    let out = arena.zeroed(size)?;
    let mut at = 0;
    for (i, three) in s.chunks(3).enumerate() {
        if i > 0 && i % 19 == 0 {
            out[at] = b'\n';
            at += 1;
        }
        let byte = |i: usize| three.get(i).copied().unwrap_or(0) as u32;
        let n = byte(0) << 16 | byte(1) << 8 | byte(2);
        for j in 0..4 {
            out[at + j] = match j > three.len() {
                true => b'=',
                false => DIGITS[(n >> (18 - 6 * j)) as usize & 63],
            };
        }
        at += 4;
    }
    Ok(Value::string(out))
}

fn from_base64<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let out = arena.zeroed(s.len().div_ceil(4) * 3)?;
    let (mut n, mut count, mut padding, mut size) = (0u32, 0, 0, 0);
    for &c in s {
        let digit = match c {
            b' ' | b'\t' | b'\n' | b'\r' | 11 | 12 => continue,
            b'=' if count >= 2 => {
                padding += 1;
                0
            }
            _ if padding > 0 => return Ok(Value::NULL),
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Ok(Value::NULL),
        };
        (n, count) = (n << 6 | digit as u32, count + 1);
        if count == 4 {
            out[size..size + 3].copy_from_slice(&n.to_be_bytes()[1..]);
            (n, count, size) = (0, 0, size + 3);
        }
    }
    if count != 0 {
        return Ok(Value::NULL);
    }
    Ok(Value::bytes(&out[..size - padding]))
}

fn compress<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    if s.is_empty() {
        return Ok(Value::bytes(b""));
    }
    let failed = |e: std::io::Error| error(1105, e.to_string());
    let out = (s.len() as u32).to_le_bytes().to_vec();
    let mut w = flate2::write::ZlibEncoder::new(out, flate2::Compression::default());
    w.write_all(s).map_err(failed)?;
    let mut out = w.finish().map_err(failed)?;
    if out.last() == Some(&b' ') {
        out.push(b'.'); // columns that lose spaces at the end keep it
    }
    Ok(Value::bytes(arena.copy(&out)?))
}

fn corrupted<'a>(cx: &mut Cx) -> Value<'a> {
    cx.warn(1259, "ZLIB: Input data corrupted");
    Value::NULL
}

/// How long the text is from which this was made.
fn size_of_compressed(s: &[u8]) -> Option<usize> {
    let (n, _) = s.split_first_chunk::<4>().filter(|p| !p.1.is_empty())?;
    Some((u32::from_le_bytes(*n) & 0x3fff_ffff) as usize)
}

fn uncompress<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    if s.is_empty() {
        return Ok(Value::bytes(b""));
    }
    let Some(n) = size_of_compressed(s) else {
        return Ok(corrupted(cx));
    };
    let probably = "probably, length of uncompressed data was corrupted";
    if n > MAX_PACKET {
        cx.warn(
            1256,
            format!(
                "Uncompressed data size too large; the maximum size is {MAX_PACKET} ({probably})"
            ),
        );
        return Ok(Value::NULL);
    }
    let out = arena.zeroed(n)?;
    let mut from = flate2::read::ZlibDecoder::new(&s[4..]);
    let mut size = 0;
    while size < n {
        match from.read(&mut out[size..]) {
            Ok(0) => break,
            Ok(more) => size += more,
            Err(_) => return Ok(corrupted(cx)),
        }
    }
    if size == n && !matches!(from.read(&mut [0]), Ok(0)) {
        cx.warn(
            1258,
            format!("ZLIB: Not enough room in the output buffer ({probably})"),
        );
        return Ok(Value::NULL);
    }
    Ok(Value::bytes(&out[..size]))
}

pub fn wrong_text<'a>(cx: &mut Cx, s: &[u8], function: &str) -> Result<Value<'a>> {
    let s = in_warning(&Value::string(s)).replace(|c: char| c as u32 > 0xffff, "????");
    cx.warn(
        1411,
        format!("Incorrect string value: ''{s}'' for function {function}"),
    );
    Ok(Value::NULL)
}

/// The integer at the start of a text, and whether there is nothing else.
fn leading(s: &[u8]) -> (u64, bool) {
    let s = trim(s);
    let digits = s.strip_prefix(b"-").or(s.strip_prefix(b"+")).unwrap_or(s);
    let negative = s.first() == Some(&b'-');
    let size = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    let n = digits[..size].iter().try_fold(0u64, |n, c| {
        n.checked_mul(10)?.checked_add((c - b'0') as u64)
    });
    let most = if negative { 1 << 63 } else { u64::MAX };
    let fits = n.is_some_and(|n| n <= most);
    let n = n.unwrap_or(most).min(most);
    let n = if negative { n.wrapping_neg() } else { n };
    (n, fits && size > 0 && size == digits.len())
}

/// The whole number that a value is, with a warning about what of it is lost.
pub fn integer(cx: &mut Cx, v: &Value, arena: &Arena) -> Result<u64> {
    match v.kind {
        Kind::String | Kind::Bytes if v.scale == 0 || v.kind == Kind::String => {
            let (n, all) = leading(v.s);
            if !all {
                truncated(cx, "INTEGER", v)?;
            }
            Ok(n)
        }
        Kind::Float if v.as_float() < i64::MIN as f64 => Err(out_of_range("BIGINT")),
        Kind::Decimal => {
            let n = bits(v, arena);
            let negative = v.as_float() < 0.0;
            if negative == ((n as i64) < 0) || n == 0 {
                return Ok(n);
            }
            truncated(cx, "DECIMAL", v)?;
            Ok(if negative { i64::MIN } else { i64::MAX } as u64)
        }
        _ => Ok(bits(v, arena)),
    }
}

/// A value as an integer without a sign.
pub fn as_bits(b: &Build, e: Expr) -> Expr {
    let t = Type::of(Kind::Uint);
    if e.t.is_integer() {
        return e;
    }
    b.strict(
        t,
        |cx, arena, a| Ok(Value::uint(integer(cx, &a[0], arena)?)),
        vec![e],
    )
}

fn inet_aton<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let (mut n, mut part, mut dots, mut last) = (0u64, 0u64, 0, b'.');
    for &c in s {
        match c {
            b'0'..=b'9' => part = part * 10 + (c - b'0') as u64,
            b'.' => (n, part, dots) = (n << 8 | part, 0, dots + 1),
            _ => return wrong_text(cx, s, "inet_aton"),
        }
        if part > 255 || dots > 3 {
            return wrong_text(cx, s, "inet_aton");
        }
        last = c;
    }
    if last == b'.' {
        return wrong_text(cx, s, "inet_aton");
    }
    // 127.1 is 127.0.0.1
    let missing = if dots > 0 { 3 - dots } else { 0 };
    Ok(Value::uint((n << (8 * missing)) << 8 | part))
}

fn inet_ntoa<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let n = integer(cx, &a[0], arena)?;
    let Ok(n) = u32::try_from(n) else {
        let shown = match a[0].as_float() < 0.0 {
            true => format!("-({})", (n as i64).unsigned_abs()),
            false => n.to_string(),
        };
        cx.warn(
            1411,
            format!("Incorrect integer value: '{shown}' for function inet_ntoa"),
        );
        return Ok(Value::NULL);
    };
    let text = Ipv4Addr::from(n).to_string();
    Ok(Value::string(arena.copy(text.as_bytes())?))
}

/// The bytes of an address and how many there are, 4 or 16.
fn inet6(s: &[u8]) -> Option<([u8; 16], usize)> {
    let arena = Arena::new(0);
    if let Some(v) = address::parse(Kind::Inet4, s, &arena) {
        let mut out = [0; 16];
        out[..4].copy_from_slice(&address::bytes(&v));
        return Some((out, 4));
    }
    let v: Ipv6Addr = std::str::from_utf8(s).ok()?.parse().ok()?;
    Some((v.octets(), 16))
}

/// An IPv6 address in its bytes.
fn as_number(v: &Value) -> Option<u128> {
    let s = <[u8; 16]>::try_from(v.s).ok();
    s.filter(|_| v.kind == Kind::Bytes).map(u128::from_be_bytes)
}

/// The bytes of a UUID with all its dashes, maybe in braces, or with none.
fn uuid_bytes(s: &[u8]) -> Option<[u8; 16]> {
    let (s, dashes): (_, &[usize]) = match s.len() {
        32 => (s, &[]),
        36 => (s, &[8, 13, 18, 23]),
        38 => (s.strip_prefix(b"{")?.strip_suffix(b"}")?, &[8, 13, 18, 23]),
        _ => return None,
    };
    let (mut out, mut n) = ([0; 16], 0);
    for (i, &c) in s.iter().enumerate() {
        if dashes.contains(&i) {
            if c != b'-' {
                return None;
            }
            continue;
        }
        out[n / 2] = out[n / 2] << 4 | (c as char).to_digit(16)? as u8;
        n += 1;
    }
    Some(out)
}

fn uuid_text<'a>(b: &[u8; 16], arena: &'a Arena) -> Result<Value<'a>> {
    let out = arena.zeroed(36)?;
    let mut at = 0;
    for (i, b) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out[at] = b'-';
            at += 1;
        }
        for d in [b >> 4, b & 15] {
            out[at] = b"0123456789abcdef"[d as usize];
            at += 1;
        }
    }
    Ok(Value::string(out))
}

fn wrong_uuid(s: &[u8], function: &str) -> fundb_engine::Error {
    let s = in_warning(&Value::string(s));
    error(
        1411,
        format!("Incorrect string value: '{s}' for function {function}"),
    )
}

/// With a second argument that is true the time begins with its highest part.
fn uuid_to_bin<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let s = a[0].text(arena);
    let mut b = uuid_bytes(s).ok_or_else(|| wrong_uuid(s, "uuid_to_bin"))?;
    if a.get(1).is_some_and(truth) {
        b[..8].rotate_left(4);
        b[..4].rotate_left(2);
    }
    Ok(Value::bytes(arena.copy(&b)?))
}

fn bin_to_uuid<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let s = a[0].text(arena);
    let b = <[u8; 16]>::try_from(s);
    let mut b = b.map_err(|_| wrong_uuid(s, "bin_to_uuid"))?;
    if a.get(1).is_some_and(truth) {
        b[..4].rotate_left(2);
        b[..8].rotate_left(4);
    }
    uuid_text(&b, arena)
}

pub fn uuid_type(b: &Build) -> Type {
    Type {
        length: 36,
        collation: b.text,
        ..Type::of(Kind::String).always()
    }
}

/// Fills bytes with random ones.
fn random(out: &mut [u8]) -> Result<()> {
    getrandom::fill(out).map_err(|e| error(1105, format!("There are no random numbers: {e}")))
}

/// The time in units of 100 ns since 1970, each time a later one.
fn tick() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |d| (d.as_nanos() / 100) as u64);
    let next = |last: u64| now.max(last + 1);
    let last = LAST.try_update(Relaxed, Relaxed, |l| Some(next(l)));
    next(last.unwrap_or_default())
}

/// What tells the UUIDs of this process from those of others.
fn node() -> Result<[u8; 8]> {
    static NODE: OnceLock<[u8; 8]> = OnceLock::new();
    if let Some(n) = NODE.get() {
        return Ok(*n);
    }
    let mut n = [0; 8];
    random(&mut n)?;
    n[0] = n[0] & 0x3f | 0x80; // the variant
    n[2] |= 1; // not the address of a network card
    Ok(*NODE.get_or_init(|| n))
}

/// From 1582-10-15, the first day of the Gregorian calendar, to 1970, in units of 100 ns.
const GREGORIAN: u64 = 0x01b2_1dd2_1381_4000;

/// A UUID of version 1, which has the time in it.
fn uuid<'a>(_: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let time = tick() + GREGORIAN;
    let mut b = [0; 16];
    b[..4].copy_from_slice(&(time as u32).to_be_bytes());
    b[4..6].copy_from_slice(&((time >> 32) as u16).to_be_bytes());
    b[6..8].copy_from_slice(&((time >> 48) as u16 | 0x1000).to_be_bytes());
    b[8..].copy_from_slice(&node()?);
    uuid_text(&b, arena)
}

/// A UUID of version 7: milliseconds, and then the part of one, which keeps those of a process
/// in order, and random bits.
pub fn uuid_v7<'a>(_: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let mut b = [0; 16];
    random(&mut b)?;
    let tick = tick();
    b[..6].copy_from_slice(&(tick / 10_000).to_be_bytes()[2..]);
    let part = (tick % 10_000 * 4096 / 10_000) as u16;
    b[6..8].copy_from_slice(&(part | 0x7000).to_be_bytes());
    b[8] = b[8] & 0x3f | 0x80;
    uuid_text(&b, arena)
}

pub fn uuid_v4<'a>(_: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let mut b = [0; 16];
    random(&mut b)?;
    (b[6], b[8]) = (b[6] & 15 | 0x40, b[8] & 0x3f | 0x80);
    uuid_text(&b, arena)
}

/// The number of the server, the second in which it began, and a counter.
fn uuid_short<'a>(_: &mut Cx, _: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    static START: OnceLock<u64> = OnceLock::new();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let server = (node()?[7] & 0x7f) as u64;
    let start = START.get_or_init(|| server << 56 | (tick() / 10_000_000) << 24);
    Ok(Value::uint(start + COUNT.fetch_add(1, Relaxed)))
}

fn random_bytes<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let n = whole(&a[0], arena);
    if !(1..=1024).contains(&n) {
        return Err(error(
            1690,
            "length value is out of range in 'random_bytes'",
        ));
    }
    let out = arena.zeroed(n as usize)?;
    random(out)?;
    Ok(Value::bytes(out))
}

/// The checksum with the polynomial of Castagnoli.
pub fn crc32c(from: u32, s: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let (mut t, mut i) = ([0; 256], 0);
        while i < 256 {
            let (mut n, mut bit) = (i as u32, 0);
            while bit < 8 {
                n = n >> 1 ^ if n & 1 != 0 { 0x82f6_3b78 } else { 0 };
                bit += 1;
            }
            t[i] = n;
            i += 1;
        }
        t
    };
    !s.iter()
        .fold(!from, |n, &b| n >> 8 ^ TABLE[(n as u8 ^ b) as usize])
}

/// RAND(), and RAND(n), which continues its numbers from one row to the next if n is the same
/// for all rows.
fn rand(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let t = Type::of(Kind::Float).always();
    let Some(n) = args.into_iter().next() else {
        let f: fundb_engine::Function = |_, _, _| {
            let mut b = [0; 8];
            random(&mut b)?;
            let n = u64::from_le_bytes(b) >> 11;
            Ok(Value::float(n as f64 / (1u64 << 53) as f64))
        };
        return Ok(b.session(t, f, vec![], PER_ROW));
    };
    let t = if n.t.not_null { t } else { t.nullable() };
    let number = b.once(&n);
    Ok(b.session(t, seeded, vec![n, number], PER_ROW))
}

fn seeded<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    const MOST: u32 = 0x3fff_ffff;
    let start = || {
        let n = if a[0].is_null() {
            0
        } else {
            bits(&a[0], arena) as u32
        };
        let first = n.wrapping_mul(0x10001).wrapping_add(55_555_555);
        (first % MOST, n.wrapping_mul(0x1000_0001) % MOST)
    };
    let next = |(x, y): (u32, u32)| {
        let x = ((x as u64 * 3 + y as u64) % MOST as u64) as u32;
        (x, (x + y + 33) % MOST)
    };
    let (n, _) = match a[1].as_int() {
        0 => next(start()),
        number => {
            let mut all = crate::front::lock(&cx.front::<Front>()?.random);
            let state = all.entry(number).or_insert_with(start);
            *state = next(*state);
            *state
        }
    };
    Ok(Value::float(n as f64 / MOST as f64))
}
