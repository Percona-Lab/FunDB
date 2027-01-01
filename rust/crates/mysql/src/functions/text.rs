//! Functions of texts.

use super::encode::{integer, wrong_text};
use super::{Entry, MANY, Returns, entry, length_of, special, text_of, year_as_text};
use crate::compare::Place;
use crate::expr::{Arm, Build, Expr};
use crate::front::Cx;
use crate::types::{MAX_PACKET, Type};
use crate::value::{self, to_number, whole};
use fundb_collate::{self as collate, Collation};
use fundb_engine::{Cmp, Result};
use fundb_store::{Arena, Kind, Value};

const INT: Returns = Returns::Maybe(Type::of(Kind::Int));

pub const TABLE: &[Entry] = &[
    special("concat", 1, MANY, |b, args| {
        let t = joined(b, &args, 0);
        Ok(b.strict(t, concat, args))
    }),
    special("concat_ws", 2, MANY, |b, args| {
        let separators = (args.len() - 2) as u32;
        let t = joined(b, &args[1..], args[0].t.chars().saturating_mul(separators));
        let mut args = args.into_iter();
        let separator = args.next().unwrap_or_else(Expr::null);
        b.with(separator, |b, separator| {
            let rest = args
                .map(|a| b.unless_null(&separator, a))
                .collect::<Vec<_>>();
            let args = [vec![separator.clone()], rest].concat();
            Ok(b.call(t.nullable(), concat_ws, args))
        })
    }),
    entry("lower", 1, 1, Returns::Text, |_, arena, a| {
        changed(&a[0], arena, collate::append_lower)
    }),
    entry("upper", 1, 1, Returns::Text, |_, arena, a| {
        changed(&a[0], arena, collate::append_upper)
    }),
    entry("ltrim", 1, 1, Returns::Text, |_, arena, a| {
        Ok(Value::string(cut(a[0].text(arena), b" ", true, false)))
    }),
    entry("rtrim", 1, 1, Returns::Text, |_, arena, a| {
        Ok(Value::string(cut(a[0].text(arena), b" ", false, true)))
    }),
    entry("trim", 1, 1, Returns::Text, |_, arena, a| {
        Ok(Value::string(cut(a[0].text(arena), b" ", true, true)))
    }),
    entry("left", 2, 2, Returns::Text, |_, arena, a| {
        Ok(Value::string(part(&a[0], 1, whole(&a[1], arena), arena)))
    }),
    entry("right", 2, 2, Returns::Text, |_, arena, a| {
        let n = whole(&a[1], arena);
        if n >= characters(&a[0], arena) as i64 {
            return Ok(Value::string(a[0].text(arena)));
        }
        Ok(Value::string(part(&a[0], n.saturating_neg(), n, arena)))
    }),
    entry("substring", 2, 3, Returns::Text, |_, arena, a| {
        let n = a.get(2).map_or(i64::MAX, |n| whole(n, arena));
        Ok(Value::string(part(&a[0], whole(&a[1], arena), n, arena)))
    }),
    special("substring_index", 3, 3, |b, args| {
        let n = args[0].t.chars();
        Ok(of_subject(b, args, &[1], n, substring_index))
    }),
    special("replace", 3, 3, |b, args| {
        let n = args
            .iter()
            .fold(0, |n: u32, a| n.saturating_add(a.t.chars()));
        Ok(of_subject(b, args, &[1, 2], n, replace))
    }),
    entry("reverse", 1, 1, Returns::Text, |_, arena, a| {
        let s = a[0].text(arena);
        let out: Vec<u8> = if a[0].kind == Kind::Bytes {
            s.iter().rev().copied().collect()
        } else {
            let s: String = String::from_utf8_lossy(s).chars().rev().collect();
            s.into_bytes()
        };
        Ok(Value::string(arena.copy(&out)?))
    }),
    entry("repeat", 2, 2, Returns::TextOrNull, |cx, arena, a| {
        let (s, n) = (a[0].text(arena), whole(&a[1], arena).max(0) as usize);
        if s.len().saturating_mul(n) > MAX_PACKET {
            return too_long(cx, "repeat");
        }
        let out = arena.zeroed(s.len() * n)?;
        for to in out.chunks_mut(s.len().max(1)) {
            to.copy_from_slice(s);
        }
        Ok(Value::string(out))
    }),
    special("lpad", 3, 3, |b, args| {
        let n = length_of("lpad", &args);
        Ok(of_subject(b, args, &[2], n, pad::<true>))
    }),
    special("rpad", 3, 3, |b, args| {
        let n = length_of("rpad", &args);
        Ok(of_subject(b, args, &[2], n, pad::<false>))
    }),
    entry("hex", 1, 1, Returns::Ascii(1 << 10), |cx, arena, a| {
        let number = a[0].is_integer() || matches!(a[0].kind, Kind::Decimal | Kind::Float);
        let text = if number {
            format!("{:X}", integer(cx, &a[0], arena)?)
        } else {
            let s = a[0].text(arena);
            if s.len() * 2 > MAX_PACKET {
                return too_long(cx, "hex");
            }
            let out = arena.zeroed(s.len() * 2)?;
            for (to, b) in out.as_chunks_mut::<2>().0.iter_mut().zip(s) {
                let digit = |n: u8| b"0123456789ABCDEF"[n as usize];
                *to = [digit(b >> 4), digit(b & 15)];
            }
            return Ok(Value::string(out));
        };
        Ok(Value::string(arena.copy(text.as_bytes())?))
    }),
    entry(
        "unhex",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Bytes).length(64)),
        unhex,
    ),
    entry("length", 1, 1, Returns::Count, |_, arena, a| {
        Ok(Value::int(a[0].text(arena).len() as i64))
    }),
    entry("char_length", 1, 1, Returns::Count, |_, arena, a| {
        Ok(Value::int(characters(&a[0], arena) as i64))
    }),
    entry("bit_length", 1, 1, Returns::Count, |_, arena, a| {
        Ok(Value::int(a[0].text(arena).len() as i64 * 8))
    }),
    entry("space", 1, 1, Returns::Ascii(1 << 10), |cx, arena, a| {
        let n = whole(&a[0], arena).max(0) as usize;
        if n > MAX_PACKET {
            return too_long(cx, "space");
        }
        let out = arena.zeroed(n)?;
        out.fill(b' ');
        Ok(Value::string(out))
    }),
    entry("ord", 1, 1, INT, |_, arena, a| {
        // The bytes of the first character as a number.
        let s = a[0].text(arena);
        let n = if a[0].kind == Kind::Bytes {
            1.min(s.len())
        } else {
            start_of(s, 1)
        };
        Ok(Value::int(s[..n].iter().fold(0, |n, &b| n << 8 | b as i64)))
    }),
    entry("ascii", 1, 1, INT, |_, arena, a| {
        Ok(Value::int(
            a[0].text(arena).first().map_or(0, |&b| b as i64),
        ))
    }),
    special("locate", 2, 3, |b, mut args| {
        args.swap(0, 1);
        located_in(b, args)
    }),
    special("instr", 2, 2, located_in),
    special("strcmp", 2, 2, |b, args| {
        let mut e = searching(b, args, strcmp)?;
        e.t.width = None;
        Ok(e)
    }),
    special("find_in_set", 2, 2, |b, args| {
        searching(b, args, find_in_set)
    }),
    special("field", 2, MANY, |b, args| {
        let text = args.iter().all(|a| !a.t.is_number() && !a.t.is_null());
        let args = match text {
            true => {
                let others: Vec<usize> = (1..args.len()).collect();
                let args = args.into_iter().map(|a| {
                    if a.t.is_text() || a.t.is_list() {
                        a
                    } else {
                        b.as_text(a)
                    }
                });
                for_subject(b, args.collect(), &others)
            }
            false => {
                let mut args: Vec<Expr> = args.into_iter().map(|a| b.as_number(a, false)).collect();
                let of = args[0].t;
                for a in &mut args[1..] {
                    *a = b.same_bits(a.clone(), &of);
                }
                args
            }
        };
        let t = Type::of(Kind::Int).always();
        let f = if text { field::<true> } else { field::<false> };
        if args[1..].iter().all(Expr::is_quiet) {
            return Ok(b.call(t, f, args));
        }
        // Those after one that is equal are not computed.
        let mut rest = args.into_iter();
        let of = rest.next().unwrap_or_else(Expr::null);
        b.with(of, |b, of| {
            let arms = rest.enumerate().map(|(i, a)| {
                let a = b.unless_null(&of, a);
                Arm {
                    when: b.call(t, f, vec![of.clone(), a]),
                    then: Some(Expr::info(i as i64 + 1)),
                }
            });
            Ok(b.case(arms.collect(), Expr::info(0), t))
        })
    }),
    special("elt", 2, MANY, |b, args| {
        let mut t = text_of(&args[1..]);
        t.length = args[1..].iter().map(|a| a.t.chars()).max().unwrap_or(0);
        if args[1..].iter().all(Expr::is_quiet) {
            return Ok(b.call(t, elt, args));
        }
        let mut args = args.into_iter();
        let index = args.next().unwrap_or_else(Expr::null);
        let index = b.strict(Type::of(Kind::Int), number_of, vec![index]);
        b.with(index, |b, n| {
            let arms = args.enumerate().map(|(i, a)| {
                let i = Expr::info(i as i64 + 1);
                let when = b.compare("elt", (Cmp::Eq, false), n.clone(), i, Place::Alone)?;
                Ok(Arm {
                    when,
                    then: Some(b.strict(t, chosen, vec![a])),
                })
            });
            let arms = arms.collect::<Result<_>>()?;
            Ok(b.case(arms, Expr::null(), t))
        })
    }),
];

/// The type of several texts after each other.
fn joined(b: &Build, args: &[Expr], more: u32) -> Type {
    let mut t = text_of(args);
    t.length = args.iter().fold(more, |n, a| n.saturating_add(a.t.chars()));
    t.not_null = args.iter().all(|a| a.t.not_null);
    if t.kind == Kind::String && !args.iter().any(|a| a.t.compares_as_text()) {
        t.collation = b.text;
    }
    t
}

pub fn too_long<'a>(cx: &mut Cx, name: &str) -> Result<Value<'a>> {
    cx.warn(
        1301,
        format!("Result of {name}() was larger than max_allowed_packet ({MAX_PACKET}) - truncated"),
    );
    Ok(Value::NULL)
}

pub fn together<'a>(
    cx: &mut Cx,
    name: &str,
    arena: &'a Arena,
    parts: impl Iterator<Item = &'a [u8]> + Clone,
) -> Result<Value<'a>> {
    let size: usize = parts.clone().map(<[u8]>::len).sum();
    if size > MAX_PACKET {
        return too_long(cx, name);
    }
    let out = arena.zeroed(size)?;
    let mut at = 0;
    for p in parts {
        out[at..at + p.len()].copy_from_slice(p);
        at += p.len();
    }
    Ok(Value::string(out))
}

fn concat<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    together(cx, "concat", arena, a.iter().map(|v| v.text(arena)))
}

fn concat_ws<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let separator = a[0].text(arena);
    let values = a[1..].iter().filter(|v| !v.is_null()).enumerate();
    let parts = values.flat_map(|(i, v)| {
        let before: &[u8] = if i > 0 { separator } else { b"" };
        [before, v.text(arena)]
    });
    together(cx, "concat_ws", arena, parts)
}

fn changed<'a>(
    v: &Value<'a>,
    arena: &'a Arena,
    change: fn(&mut Vec<u8>, &[u8]),
) -> Result<Value<'a>> {
    let s = v.text(arena);
    if v.kind == Kind::Bytes {
        return Ok(Value::bytes(s));
    }
    let mut out = Vec::with_capacity(s.len());
    change(&mut out, s);
    Ok(Value::string(arena.copy(&out)?))
}

/// Takes a text away at the start and the end as often as it is there.
fn cut<'a>(mut s: &'a [u8], what: &[u8], start: bool, end: bool) -> &'a [u8] {
    if what.is_empty() {
        return s;
    }
    while start && let Some(rest) = s.strip_prefix(what) {
        s = rest;
    }
    while end && let Some(rest) = s.strip_suffix(what) {
        s = rest;
    }
    s
}

/// Arguments of a function whose result is in the character set and collation of the first one.
/// Bytes among the others become texts, which is an error if they are none.
fn for_subject(b: &Build, mut args: Vec<Expr>, others: &[usize]) -> Vec<Expr> {
    args[0] = year_as_text(b, args[0].clone());
    for &i in others {
        let bytes = args[i].t.kind == Kind::Bytes && args[0].t.kind != Kind::Bytes;
        args[i] = match bytes {
            true => b.must_be_text(args[i].clone()),
            false => year_as_text(b, args[i].clone()),
        };
    }
    args
}

pub fn of_subject(
    b: &Build,
    args: Vec<Expr>,
    others: &[usize],
    length: u32,
    f: fundb_engine::Function,
) -> Expr {
    let args = for_subject(b, args, others);
    let mut t = text_of(&args[..1]);
    if t.kind == Kind::String && !args[0].t.compares_as_text() {
        t.collation = b.text;
    }
    b.strict(t.length(length), f, args)
}

/// TRIM with a direction: from the start, the end or both.
pub fn trimmed(b: &mut Build, of: Expr, what: Expr, start: bool, end: bool) -> Expr {
    let sides = Expr::info(start as i64 | (end as i64) << 1);
    let n = of.t.chars();
    of_subject(b, vec![of, what, sides], &[1], n, |_, arena, a| {
        let (start, end) = (a[2].n & 1 != 0, a[2].n & 2 != 0);
        let (s, what) = (a[0].text(arena), a[1].text(arena));
        Ok(Value::string(cut(s, what, start, end)))
    })
}

pub fn characters(v: &Value, arena: &Arena) -> usize {
    let s = v.text(arena);
    if v.kind == Kind::Bytes {
        s.len()
    } else {
        s.iter().filter(|&&b| b & 0xc0 != 0x80).count()
    }
}

/// Where the i-th character of a text begins, or its end.
pub fn start_of(s: &[u8], i: usize) -> usize {
    let mut starts = (0..s.len()).filter(|&at| s[at] & 0xc0 != 0x80);
    starts.nth(i).unwrap_or(s.len())
}

/// Up to n characters from a position, which counts from 1, or from the end if it is negative.
fn part<'a>(v: &Value<'a>, from: i64, n: i64, arena: &'a Arena) -> &'a [u8] {
    let s = v.text(arena);
    let size = characters(v, arena) as i64;
    let from = if from < 0 { from + size + 1 } else { from };
    if from < 1 || from > size || n < 1 {
        return b"";
    }
    let (from, n) = ((from - 1) as usize, n.min(size - from + 1) as usize);
    if v.kind == Kind::Bytes || size == s.len() as i64 {
        return &s[from..from + n];
    }
    let rest = &s[start_of(s, from)..];
    &rest[..start_of(rest, n)]
}

/// The positions at which a text is found, without overlaps.
fn places<'s>(s: &'s [u8], what: &'s [u8]) -> impl Iterator<Item = usize> + 's {
    let mut at = 0;
    std::iter::from_fn(move || {
        let found = find(&s[at..], what)?;
        at += found + what.len();
        Some(at - what.len())
    })
}

fn find(s: &[u8], what: &[u8]) -> Option<usize> {
    if what.is_empty() || what.len() > s.len() {
        return None;
    }
    let most = s.len() - what.len();
    let mut at = 0;
    while at <= most {
        at += s[at..=most].iter().position(|&b| b == what[0])?;
        if s[at..].starts_with(what) {
            return Some(at);
        }
        at += 1;
    }
    None
}

fn substring_index<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (s, what, n) = (a[0].text(arena), a[1].text(arena), whole(&a[2], arena));
    if what.is_empty() || n == 0 {
        return Ok(Value::string(b""));
    }
    let count = places(s, what).count() as i64;
    let out = if n > 0 {
        places(s, what)
            .nth(n as usize - 1)
            .map_or(s, |end| &s[..end])
    } else if n.saturating_neg() > count {
        s
    } else {
        let from = places(s, what).nth((count + n) as usize);
        from.map_or(s, |at| &s[at + what.len()..])
    };
    Ok(Value::string(out))
}

fn replace<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (s, from, to) = (a[0].text(arena), a[1].text(arena), a[2].text(arena));
    let count = places(s, from).count();
    if count == 0 {
        return Ok(Value::string(s));
    }
    let size = s.len() - count * from.len() + count.saturating_mul(to.len());
    if size > MAX_PACKET {
        return too_long(cx, "replace");
    }
    let mut out = Vec::with_capacity(size);
    let mut at = 0;
    for p in places(s, from) {
        out.extend_from_slice(&s[at..p]);
        out.extend_from_slice(to);
        at = p + from.len();
    }
    out.extend_from_slice(&s[at..]);
    Ok(Value::string(arena.copy(&out)?))
}

fn pad<'a, const LEFT: bool>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let name = if LEFT { "lpad" } else { "rpad" };
    let (s, n, fill) = (a[0].text(arena), whole(&a[1], arena), a[2].text(arena));
    let have = characters(&a[0], arena) as i64;
    if n < 0 {
        return Ok(Value::NULL);
    }
    if n <= have {
        return Ok(Value::string(part(&a[0], 1, n, arena)));
    }
    // A character counts as if it was the longest one.
    let widest = if a[0].kind == Kind::Bytes { 1 } else { 4 };
    if (n as usize).saturating_mul(widest) > MAX_PACKET {
        return too_long(cx, name);
    }
    if fill.is_empty() {
        return Ok(Value::string(s));
    }
    // What fills is counted as the text is, in bytes or in characters.
    let filler = match a[0].kind {
        Kind::Bytes => Value::bytes(fill),
        _ => Value::string(fill),
    };
    let each = characters(&filler, arena) as i64;
    let missing = n - have;
    let times = (missing / each) as usize;
    if times.saturating_mul(fill.len()) > MAX_PACKET {
        return too_long(cx, name);
    }
    let rest = part(&filler, 1, missing % each, arena);
    let more = arena.zeroed(fill.len() * times + rest.len())?;
    for part in more.chunks_mut(fill.len()) {
        part.copy_from_slice(&fill[..part.len()]);
    }
    let more: &[u8] = more;
    let parts = if LEFT { [more, s] } else { [s, more] };
    together(cx, name, arena, parts.into_iter())
}

fn unhex<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let out = arena.zeroed(s.len().div_ceil(2))?;
    let odd = s.len() % 2;
    for (i, &b) in s.iter().enumerate() {
        let Some(d) = digit(b) else {
            return wrong_text(cx, s, "unhex");
        };
        let at = (i + odd) / 2;
        out[at] = out[at] << 4 | d;
    }
    Ok(Value::bytes(out))
}

/// A function that compares texts by the collation that its first two arguments share.
fn searching(b: &mut Build, mut args: Vec<Expr>, f: fundb_engine::Function) -> Result<Expr> {
    let t = text_of(&args[..2]);
    let c = if t.kind == Kind::Bytes {
        Collation::Binary
    } else {
        t.collation
    };
    let not_null = args.iter().all(|a| a.t.not_null);
    args.push(Expr::info(c as i64));
    let t = Type {
        not_null,
        length: 10,
        ..Type::of(Kind::Int)
    };
    Ok(b.strict(t, f, args))
}

fn collation_of(v: &Value) -> Collation {
    Collation::from_number(v.n as u8).unwrap_or_default()
}

/// The place of a text in another one from the character `from` on, counted from 1; 0: nowhere.
fn located(s: &[u8], what: &[u8], from: i64, c: Collation) -> i64 {
    let next = |i: usize| {
        let more = s[i..].iter().skip(1).take_while(|&&b| b & 0xc0 == 0x80);
        i + 1 + more.count()
    };
    let want = what.iter().filter(|&&b| b & 0xc0 != 0x80).count();
    let (mut start, mut at) = (0, 1);
    while at < from && start < s.len() {
        (start, at) = (next(start), at + 1);
    }
    if at != from {
        return 0;
    }
    let mut end = start;
    for _ in 0..want {
        if end == s.len() {
            return 0;
        }
        end = next(end);
    }
    loop {
        let of = &s[start..end];
        if of == what || collate::equal(of, what, c) {
            return at;
        }
        if end == s.len() {
            return 0;
        }
        (start, end, at) = (next(start), next(end), at + 1);
    }
}

/// The same in bytes.
fn located_bytes(s: &[u8], what: &[u8], from: i64) -> i64 {
    let skipped = usize::try_from(from - 1).ok().and_then(|n| s.get(n..));
    let Some(rest) = skipped else {
        return 0;
    };
    let mut at = (0..rest.len() + 1).take_while(|i| i + what.len() <= rest.len());
    at.find(|&i| rest[i..].starts_with(what))
        .map_or(0, |i| from + i as i64)
}

/// LOCATE and INSTR: a text, what is looked for, maybe from where on.
fn located_in(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let mut args = for_subject(b, args, &[1]);
    let t = text_of(&args[..1]);
    let c = match t.kind {
        Kind::Bytes => Collation::Binary,
        _ if args[0].t.compares_as_text() => t.collation,
        _ => b.text,
    };
    let t = Type {
        not_null: args.iter().all(|a| a.t.not_null),
        length: 10,
        ..Type::of(Kind::Int)
    };
    args.push(Expr::info(c as i64));
    Ok(b.strict(t, locate, args))
}

fn locate<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let from = if a.len() == 4 { whole(&a[2], arena) } else { 1 };
    let c = collation_of(&a[a.len() - 1]);
    let (s, what) = (a[0].text(arena), a[1].text(arena));
    Ok(Value::int(match a[0].kind {
        Kind::Bytes => located_bytes(s, what, from),
        _ => located(s, what, from, c),
    }))
}

fn strcmp<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let o = collate::compare(a[0].text(arena), a[1].text(arena), collation_of(&a[2]));
    Ok(Value::int(o as i64))
}

fn find_in_set<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (what, set, c) = (a[0].text(arena), a[1].text(arena), collation_of(&a[2]));
    if set.is_empty() {
        return Ok(Value::int(0));
    }
    let same = |s: &[u8]| s == what || collate::equal(s, what, c);
    let at = set.split(|&b| b == b',').position(same);
    Ok(Value::int(at.map_or(0, |i| i as i64 + 1)))
}

fn field<'a, const TEXT: bool>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let as_compared = |v: &Value<'a>| if TEXT { *v } else { to_number(v, arena) };
    if a[0].is_null() {
        return Ok(Value::int(0));
    }
    let x = as_compared(&a[0]);
    for (i, v) in a[1..].iter().enumerate() {
        if !v.is_null() && value::compare(&x, &as_compared(v), arena)?.is_eq() {
            return Ok(Value::int(i as i64 + 1));
        }
    }
    Ok(Value::int(0))
}

fn number_of<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::int(whole(&a[0], arena)))
}

fn chosen<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::string(a[0].text(arena)))
}

fn elt<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let n = whole(&a[0], arena);
    match usize::try_from(n)
        .ok()
        .filter(|&n| n > 0)
        .and_then(|n| a.get(n))
    {
        Some(v) if !v.is_null() => Ok(Value::string(v.text(arena))),
        _ => Ok(Value::NULL),
    }
}
