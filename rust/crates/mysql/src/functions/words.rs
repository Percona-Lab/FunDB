//! Functions that write values in other forms, and those about character sets.

use super::encode::integer;
use super::text::too_long;
use super::{Entry, MANY, Returns, entry, special, text_of};
use crate::error::{error, unsupported};
use crate::expr::{Build, Expr, Origin};
use crate::front::Cx;
use crate::types::{Firm, MAX_PACKET, Type};
use crate::value::{check_number, compare, printable, to_number, whole};
use encoding_rs::Encoding;
use fundb_collate::{self as collate, Collation};
use fundb_engine::{Ready, Result};
use fundb_store::{Arena, Kind, Value, decimal};
use std::cmp::Ordering;

pub const TABLE: &[Entry] = &[
    special("format", 2, 3, |b, mut args| {
        args[0] = b.plain_number(std::mem::replace(&mut args[0], Expr::null()));
        let t = Type {
            length: 64,
            collation: b.text,
            ..Type::of(Kind::String)
        };
        Ok(b.call(t, format_number, args))
    }),
    entry("format_bytes", 1, 1, Returns::Ascii(11), |cx, arena, a| {
        check_number(cx, &a[0])?;
        with_unit(&a[0], " bytes", 4, &BYTES, arena)
    }),
    entry(
        "format_pico_time",
        1,
        1,
        Returns::Ascii(11),
        |cx, arena, a| {
            check_number(cx, &a[0])?;
            with_unit(&a[0], " ps", 3, &TIMES, arena)
        },
    ),
    special("quote", 1, 1, |b, args| {
        let as_text = |a: Expr| match a.t.kind {
            Kind::Bytes => b.must_be_text(a),
            _ => a,
        };
        let args: Vec<_> = args.into_iter().map(as_text).collect();
        let mut t = text_of(&args);
        (t.length, t.not_null) = (args[0].t.chars().saturating_mul(2) + 2, false);
        Ok(b.call(t, quote, args))
    }),
    special("soundex", 1, 1, |b, args| {
        let mut t = text_of(&args);
        t.length = args[0].t.chars().max(4);
        Ok(b.strict(t, soundex, args))
    }),
    special("insert_func", 4, 4, |b, args| {
        let n = args[0].t.chars().saturating_add(args[3].t.chars());
        Ok(super::text::of_subject(b, args, &[3], n, insert))
    }),
    special("export_set", 3, 5, |b, args| {
        let mut t = text_of(&args[1..args.len().min(4)]);
        let each = args[1].t.chars().max(args[2].t.chars());
        let between = args.get(3).map_or(1, |a| a.t.chars());
        t.length = each.saturating_add(between).saturating_mul(64);
        Ok(b.strict(t, export_set, args))
    }),
    special("make_set", 2, MANY, |b, args| {
        let mut t = text_of(&args[1..]);
        t.length = args[1..].iter().map(|a| a.t.chars() + 1).sum::<u32>() - 1;
        t.not_null = args.iter().all(|a| a.t.not_null);
        Ok(b.call(t, make_set, args))
    }),
    special("interval", 2, MANY, |b, args| {
        let args = args.into_iter().map(|a| b.counted(a)).collect();
        Ok(b.call(Type::of(Kind::Int).always(), interval, args))
    }),
    special("benchmark", 2, 2, |b, args| {
        Ok(b.call(Type::of(Kind::Int), benchmark, args))
    }),
    special("name_const", 2, 2, |_, mut args| Ok(args.remove(1))),
    special("charset", 1, 1, |b, args| {
        let name = if args[0].t.compares_as_text() {
            "utf8mb4"
        } else {
            "binary"
        };
        Ok(named(b, name))
    }),
    special("collation", 1, 1, |b, args| {
        let t = args[0].t;
        let name = if t.compares_as_text() {
            t.collation.name()
        } else {
            "binary"
        };
        Ok(named(b, name))
    }),
    special("coercibility", 1, 1, |b, args| {
        let t = args[0].t;
        // MariaDB has two more steps.
        let more = if b.modes.is_maria() { 2 } else { 0 };
        Ok(Expr::info(match t.firm {
            _ if t.kind == Kind::Null => 6 + more,
            _ if more > 0 && args[0].origin == Origin::Variable => 5,
            _ if t.kind == Kind::Bytes && args[0].deps != 0 => 2,
            _ if !t.is_text() && !t.is_list() => 5 + more,
            Firm::Explicit => 0,
            Firm::Implicit => 2,
            Firm::Pliable => 4 + more,
        }))
    }),
    special("char_func", 2, MANY, |b, mut args| {
        let set = args.pop().unwrap_or_else(Expr::null);
        let t = Type::of(Kind::Bytes).length(args.len() as u32 * 4);
        let args = args.into_iter().map(|a| match a.origin {
            Origin::Silent => b.as_whole(a),
            _ => a,
        });
        let e = b.call(t, char_of, args.collect());
        match set.value() {
            Some(v) if v.is_null() => Ok(e),
            _ => using(b, e, set),
        }
    }),
    special("convert", 2, 2, |b, mut args| {
        let set = args.pop().unwrap_or_else(Expr::null);
        let e = args.pop().unwrap_or_else(Expr::null);
        using(b, e, set)
    }),
    special("weight_string", 1, 3, weight_string),
    entry(
        "validate_password_strength",
        1,
        1,
        Returns::Maybe(Type::of(Kind::Int)),
        // There are no rules for passwords.
        |_, _, _| Ok(Value::int(0)),
    ),
    special("load_file", 1, 1, |_, _| {
        // There are no files to read.
        let t = Type::of(Kind::Bytes).length(MAX_PACKET as u32);
        Ok(Expr { t, ..Expr::null() })
    }),
    special("icu_version", 0, 0, |b, _| {
        let e = named(b, "77.1");
        Ok(Expr {
            t: e.t.always(),
            ..e
        })
    }),
];

fn named(b: &Build, name: &str) -> Expr {
    let mut e = Expr::constant(&Value::string(name.as_bytes()));
    (e.t.length, e.t.collation, e.t.not_null) = (64, b.text, false);
    e
}

/// How a locale writes numbers. Without a mark between groups there are none.
struct Style {
    point: char,
    group: Option<char>,
    /// Groups of two digits, but for the last one.
    pairs: bool,
    names: &'static str,
}

const fn style(point: char, group: Option<char>, pairs: bool, names: &'static str) -> Style {
    Style {
        point,
        group,
        pairs,
        names,
    }
}

const ENGLISH: Style = style(
    '.',
    Some(','),
    false,
    "ar_ae ar_bh ar_dz ar_eg ar_in ar_iq ar_jo ar_kw ar_lb ar_ly ar_ma ar_om ar_qa ar_sd ar_sy \
     ar_tn ar_ye en_au en_ca en_gb en_nz en_ph en_us en_za en_zw es_do es_gt es_hn es_mx es_ni \
     es_pa es_pe es_pr es_sv es_us gu_in he_il hi_in ja_jp ko_kr ms_my th_th ur_pk zh_cn zh_hk \
     zh_tw",
);

/// The locales of MySQL.
const STYLES: [Style; 9] = [
    ENGLISH,
    style(
        ',',
        Some('.'),
        false,
        "be_by da_dk de_be de_de de_lu es_ar es_bo es_cl es_co es_ec es_es es_py es_uy es_ve \
         fo_fo hu_hu id_id is_is lt_lt mn_mn nb_no no_no ro_ro ru_ua sq_al tr_tr uk_ua vi_vn",
    ),
    style(
        ',',
        None,
        false,
        "ca_es de_at el_gr eu_es fr_be fr_ca fr_ch fr_fr fr_lu gl_es hr_hr it_it nl_be nl_nl \
         pl_pl pt_br pt_pt sl_si",
    ),
    style(
        ',',
        Some(' '),
        false,
        "cs_cz es_cr et_ee fi_fi lv_lv mk_mk ru_ru sk_sk sv_fi sv_se",
    ),
    style(',', Some('\''), false, "it_ch rm_ch"),
    style(',', Some('\0'), false, "bg_bg"),
    style('.', Some('\''), false, "de_ch"),
    style('.', None, false, "ar_sa sr_rs"),
    style('.', Some(','), true, "en_in ta_in te_in"),
];

fn format_number<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[1].is_null() || a[0].is_null() {
        return Ok(Value::NULL);
    }
    let mut style = &ENGLISH;
    if let Some(l) = a.get(2) {
        let name = printable(l.text(arena));
        let lower = name.to_ascii_lowercase();
        let of = |s: &&Style| s.names.split_whitespace().any(|n| n == lower);
        match STYLES.iter().find(of) {
            Some(s) => style = s,
            None => cx.warn(1649, format!("Unknown locale: '{name}'")),
        }
    }
    check_number(cx, &a[0])?;
    let places = integer(cx, &a[1], arena)? as i64;
    let places = places.clamp(0, decimal::MAX_SCALE as i64) as u8;
    let n = match a[0].is_text() && a[0].scale == 0 {
        true => Value::float(a[0].as_float()),
        false => to_number(&a[0], arena),
    };
    let text = match n.kind {
        // Only the digits that tell a number from others are shown, and then zeros.
        Kind::Float => {
            let s = format!("{}", super::number::rounded(n.as_float(), places));
            let (whole, fraction) = s.split_once('.').unwrap_or((&s, ""));
            match places as usize {
                0 => whole.into(),
                n => format!("{whole}.{:0<n$}", &fraction[..fraction.len().min(n)]),
            }
        }
        _ => {
            let d = decimal::from_number(&n, arena).unwrap_or(n);
            let d = decimal::rescale(&d, places, arena);
            String::from_utf8_lossy(d.text(arena)).into_owned()
        }
    };
    let (sign, text) = match text.strip_prefix('-') {
        Some(t) if n.kind == Kind::Float || t.bytes().any(|b| matches!(b, b'1'..=b'9')) => ("-", t),
        Some(t) => ("", t),
        None => ("", &text[..]),
    };
    let (digits, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut out = String::with_capacity(text.len() * 2);
    out.push_str(sign);
    for (i, d) in digits.chars().enumerate() {
        let left = digits.len() - i;
        let each = if style.pairs && left > 3 { 2 } else { 3 };
        let begins = if style.pairs && left > 3 {
            (left - 3).is_multiple_of(each)
        } else {
            left.is_multiple_of(each)
        };
        if i > 0 && begins {
            out.extend(style.group);
        }
        out.push(d);
    }
    if !fraction.is_empty() {
        out.push(style.point);
        out.push_str(fraction);
    }
    Ok(Value::string(arena.copy(out.as_bytes())?))
}

type Unit = (f64, &'static str);

const BYTES: [Unit; 6] = [
    ((1u64 << 60) as f64, "EiB"),
    ((1u64 << 50) as f64, "PiB"),
    ((1u64 << 40) as f64, "TiB"),
    ((1u64 << 30) as f64, "GiB"),
    ((1u64 << 20) as f64, "MiB"),
    ((1u64 << 10) as f64, "KiB"),
];

const TIMES: [Unit; 7] = [
    (864e14, "d"),
    (36e14, "h"),
    (6e13, "min"),
    (1e12, "s"),
    (1e9, "ms"),
    (1e6, "us"),
    (1e3, "ns"),
];

/// A number in the largest unit that fits, or else a whole number with so many places.
fn with_unit<'a>(
    v: &Value<'a>,
    smallest: &str,
    width: usize,
    units: &[Unit],
    arena: &'a Arena,
) -> Result<Value<'a>> {
    let n = to_number(v, arena).as_float();
    let text = match units.iter().find(|u| n.abs() >= u.0) {
        None => format!("{:width$}{smallest}", n as i64),
        Some((size, name)) => {
            let n = n / size;
            if n.abs() >= 100_000.0 {
                let text = format!("{n:.2e}");
                let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
                format!("{digits}e+{power:0>2} {name}")
            } else {
                format!("{n:.2} {name}")
            }
        }
    };
    Ok(Value::string(arena.copy(text.as_bytes())?))
}

fn quote<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::string(b"NULL"));
    }
    let s = a[0].text(arena);
    let escaped = s.iter().filter(|c| matches!(c, b'\'' | b'\\' | 0 | 0x1a));
    let length = s.len() + escaped.count() + 2;
    if length > MAX_PACKET {
        return too_long(cx, "quote");
    }
    let mut out = Vec::with_capacity(length);
    out.push(b'\'');
    for &c in s {
        match c {
            b'\'' | b'\\' => out.extend([b'\\', c]),
            0 => out.extend(b"\\0"),
            0x1a => out.extend(b"\\Z"),
            c => out.push(c),
        }
    }
    out.push(b'\'');
    Ok(Value::string(arena.copy(&out)?))
}

/// Letters that sound alike have the same digit, and those with 0 do not count.
fn soundex<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let code = |c: char| match c.is_ascii_alphabetic() {
        true => b"01230120022455012623010202"[(c.to_ascii_uppercase() as u8 - b'A') as usize],
        false => b'0',
    };
    let binary = a[0].kind == Kind::Bytes;
    let s = String::from_utf8_lossy(a[0].text(arena));
    let mut letters = s
        .chars()
        .filter(|c| c.is_ascii_alphabetic() || !binary && !c.is_ascii());
    let Some(first) = letters.next() else {
        return Ok(Value::string(b""));
    };
    let mut out = String::from(first.to_ascii_uppercase());
    let (mut last, mut count) = (code(first), 1);
    for c in letters.map(code) {
        if c != b'0' && c != last {
            out.push(c as char);
            (last, count) = (c, count + 1);
        }
    }
    (count..4).for_each(|_| out.push('0'));
    Ok(Value::string(arena.copy(out.as_bytes())?))
}

/// Puts a text in the place of some characters.
fn insert<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (s, at, n, by) = (
        a[0].text(arena),
        whole(&a[1], arena),
        whole(&a[2], arena),
        a[3].text(arena),
    );
    let size = super::text::characters(&a[0], arena) as i64;
    if at < 1 || at > size {
        return Ok(a[0]);
    }
    let n = if n < 0 { size } else { n }.min(size - at + 1);
    let place = |i: i64| match a[0].kind {
        Kind::Bytes => i as usize,
        _ => super::text::start_of(s, i as usize),
    };
    let parts = [&s[..place(at - 1)], by, &s[place(at - 1 + n)..]];
    super::text::together(cx, "insert", arena, parts.into_iter())
}

fn export_set<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let set = integer(cx, &a[0], arena)?;
    let [on, off] = [&a[1], &a[2]].map(|v| v.text(arena));
    let between = a.get(3).map_or(&b","[..], |v| v.text(arena));
    let count = a.get(4).map_or(64, |v| whole(v, arena));
    let count = if (0..=64).contains(&count) { count } else { 64 };
    // MySQL counts as if the longer text was there for each bit.
    let longest = (count as usize).saturating_mul(on.len().max(off.len()) + between.len());
    if longest.saturating_sub(between.len()) > MAX_PACKET {
        return too_long(cx, "export_set");
    }
    let parts = (0..count).flat_map(|i| {
        let before: &[u8] = if i > 0 { between } else { b"" };
        [before, if set >> i & 1 != 0 { on } else { off }]
    });
    super::text::together(cx, "export_set", arena, parts)
}

fn make_set<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let set = integer(cx, &a[0], arena)?;
    let chosen = a[1..].iter().take(64).enumerate();
    let chosen = chosen.filter(|(i, v)| set >> i & 1 != 0 && !v.is_null());
    let parts = chosen.enumerate().flat_map(|(i, (_, v))| {
        let before: &[u8] = if i > 0 { b"," } else { b"" };
        [before, v.text(arena)]
    });
    super::text::together(cx, "make_set", arena, parts)
}

/// How many of the numbers after the first one are not larger than it. They are in order.
fn interval<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::int(-1));
    }
    check_number(cx, &a[0])?;
    let n = to_number(&a[0], arena);
    for (i, v) in a[1..].iter().enumerate() {
        check_number(cx, v)?;
        if !v.is_null() && compare(&n, &to_number(v, arena), arena)? == Ordering::Less {
            return Ok(Value::int(i as i64));
        }
    }
    Ok(Value::int(a.len() as i64 - 1))
}

fn benchmark<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    let n = whole(&a[0], arena);
    if n < 0 {
        cx.warn(
            1411,
            format!("Incorrect count value: '{n}' for function benchmark"),
        );
        return Ok(Value::NULL);
    }
    Ok(Value::int(0))
}

/// The bytes of numbers, each without zeros at its start.
fn char_of<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let mut out = Vec::with_capacity(a.len() * 4);
    for v in a.iter().filter(|v| !v.is_null()) {
        let b = (integer(cx, v, arena)? as u32).to_be_bytes();
        let zeros = b[..3].iter().take_while(|&&b| b == 0).count();
        out.extend_from_slice(&b[zeros..]);
    }
    Ok(Value::bytes(arena.copy(&out)?))
}

/// A character set of MySQL in which texts are not stored here.
#[derive(Clone, Copy, Debug)]
enum Set {
    Ascii,
    /// It has the first 65536 characters.
    Basic,
    /// That of this name, if it has all 256 bytes.
    Other(&'static Encoding, bool),
}

fn set_named(name: &str) -> Option<Set> {
    let other = |e: &'static Encoding| Some(Set::Other(e, false));
    match name {
        "ascii" => Some(Set::Ascii),
        "utf8" | "utf8mb3" | "ucs2" => Some(Set::Basic),
        "latin1" => Some(Set::Other(encoding_rs::WINDOWS_1252, true)),
        "latin2" => other(encoding_rs::ISO_8859_2),
        "latin5" => other(encoding_rs::WINDOWS_1254),
        "latin7" => other(encoding_rs::ISO_8859_13),
        "greek" => other(encoding_rs::ISO_8859_7),
        "hebrew" => other(encoding_rs::ISO_8859_8),
        "cp1250" => other(encoding_rs::WINDOWS_1250),
        "cp1251" => other(encoding_rs::WINDOWS_1251),
        "cp1256" => other(encoding_rs::WINDOWS_1256),
        "cp1257" => other(encoding_rs::WINDOWS_1257),
        "cp866" => other(encoding_rs::IBM866),
        "koi8r" => other(encoding_rs::KOI8_R),
        "koi8u" => other(encoding_rs::KOI8_U),
        "macroman" => other(encoding_rs::MACINTOSH),
        "big5" => other(encoding_rs::BIG5),
        "gbk" | "gb2312" => other(encoding_rs::GBK),
        "euckr" => other(encoding_rs::EUC_KR),
        "sjis" | "cp932" => other(encoding_rs::SHIFT_JIS),
        "ujis" | "eucjpms" => other(encoding_rs::EUC_JP),
        "tis620" => other(encoding_rs::WINDOWS_874),
        _ => None,
    }
}

/// CONVERT(e USING set). Texts stay in utf8mb4, where question marks take the place of what the
/// set does not have.
pub fn using(b: &mut Build, e: Expr, set: Expr) -> Result<Expr> {
    let name = set.value().map_or(String::new(), |v| printable(v.s));
    let name = name.to_ascii_lowercase();
    if name == "binary" {
        let e = b.as_bytes(e);
        return Ok(Expr {
            t: e.t.nullable(),
            ..e
        });
    }
    let bytes = e.t.kind == Kind::Bytes;
    let full = matches!(
        &name[..],
        "utf8mb4" | "utf16" | "utf16le" | "utf32" | "gb18030"
    );
    let set = set_named(&name);
    if set.is_none() && !full || bytes && name.starts_with(['g', 'u']) && !name.starts_with("utf8")
    {
        return Err(match set.is_some() || full {
            true => unsupported(format!("bytes as text in {name}")),
            false => error(1115, format!("Unknown character set: '{name}'")),
        });
    }
    let t = Type {
        kind: Kind::String,
        collation: b.text,
        firm: Firm::Implicit,
        not_null: false,
        ..e.t
    };
    let e = match (set, bytes) {
        (Some(set @ (Set::Ascii | Set::Other(..))), _) => b.ready(t, InSet(set), vec![e], true),
        (_, true) => b.valid_text(e),
        (Some(set), false) if e.t.is_text() => b.ready(t, InSet(set), vec![e], true),
        (_, false) => b.as_text(e),
    };
    let mut e = b.recollated(e, t.collation);
    e.t.firm = Firm::Implicit;
    e.t.not_null = false;
    Ok(e)
}

#[derive(Debug)]
struct InSet(Set);

impl Ready for InSet {
    fn call<'a>(&self, _: &mut Cx<'_>, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let s = a[0].text(arena);
        if s.is_ascii() {
            return Ok(Value::string(s));
        }
        if a[0].kind == Kind::Bytes {
            let text = match self.0 {
                Set::Other(e, _) => e.decode_without_bom_handling(s).0.into_owned(),
                _ => s
                    .iter()
                    .map(|&b| if b < 128 { b as char } else { '?' })
                    .collect(),
            };
            return Ok(Value::string(arena.copy(text.as_bytes())?));
        }
        let mut buffer = [0; 4];
        let mut has = |c: char| match self.0 {
            _ if c.is_ascii() => true,
            Set::Ascii => false,
            Set::Basic => c as u32 <= 0xffff,
            Set::Other(_, true) if (c as u32) < 0xa0 => true,
            Set::Other(e, _) => !e.encode(c.encode_utf8(&mut buffer)).2,
        };
        let text = String::from_utf8_lossy(s);
        let text: String = text.chars().map(|c| if has(c) { c } else { '?' }).collect();
        Ok(Value::string(arena.copy(text.as_bytes())?))
    }
}

/// What a text is compared by.
fn weight_string(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let mut args = args.into_iter();
    let (Some(mut e), to, n) = (args.next(), args.next(), args.next()) else {
        return Ok(Expr::null());
    };
    let (mut pad, mut size) = (false, 0);
    if let Some((to, n)) = to.as_ref().and_then(Expr::value).zip(n.and_then(|n| {
        let n = n.value()?;
        Some(n.as_int())
    })) {
        if to.s == b"BINARY" {
            e = b.fixed_bytes(e, n as u32);
        } else {
            (pad, size) = (e.t.collation.pads(), n);
        }
    }
    let c = e.t.collation;
    let length = e.t.chars().max(size as u32).saturating_mul(8).max(8);
    let t = Type::of(Kind::Bytes).length(length);
    let args = vec![
        e,
        Expr::info(c as i64),
        Expr::info(size),
        Expr::info(pad as i64),
    ];
    Ok(b.strict(t, weights, args))
}

fn weights<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let mut s = a[0].text(arena);
    let mut out = vec![];
    match a[0].kind {
        Kind::Int | Kind::Uint => {
            let sign = if a[0].kind == Kind::Int { 1 << 63 } else { 0 };
            out.extend_from_slice(&(a[0].n ^ sign).to_be_bytes());
        }
        Kind::Enum | Kind::Set => out.extend_from_slice(&(a[0].n ^ 1 << 63).to_be_bytes()),
        Kind::Bytes => {
            let size = if a[2].n > 0 { a[2].n as usize } else { s.len() };
            out.extend_from_slice(&s[..size.min(s.len())]);
        }
        Kind::String => {
            let c = Collation::from_number(a[1].n as u8).unwrap_or_default();
            let size = a[2].n as usize;
            let mut padded: Vec<u8>;
            if size > 0 {
                let have = super::text::characters(&a[0], arena);
                if have > size {
                    s = &s[..super::text::start_of(s, size)];
                } else if a[3].n != 0 {
                    padded = s.to_vec();
                    padded.resize(s.len() + size - have, b' ');
                    s = &padded;
                }
            }
            collate::append_weights(&mut out, s, c);
        }
        _ => return Ok(Value::NULL),
    }
    if out.len() > MAX_PACKET {
        return too_long(cx, "weight_string");
    }
    Ok(Value::bytes(arena.copy(&out)?))
}
