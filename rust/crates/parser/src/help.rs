//! Functions that the actions of the grammar call.

use std::str;

use crate::base::{Arg, Bytes, Error, Str, format_go, to_upper};
use crate::parse::Missing;
use crate::{
    FullTextNgramParserParams, FullTextParserSpec, FullTextParserType, MaskingPolicyRestrictOps,
    PrivElem, PrivilegeType, RoleIdentity, RoleOrPriv, Val,
};

/// Names of what a masking policy can restrict, in the order in which they are written.
pub(crate) const MASKING_OPS: [(MaskingPolicyRestrictOps, &str); 4] = [
    (
        MaskingPolicyRestrictOps::INSERT_INTO_SELECT,
        "INSERT_INTO_SELECT",
    ),
    (MaskingPolicyRestrictOps::UPDATE_SELECT, "UPDATE_SELECT"),
    (MaskingPolicyRestrictOps::DELETE_SELECT, "DELETE_SELECT"),
    (MaskingPolicyRestrictOps::CTAS, "CTAS"),
];

pub(crate) fn masking_policy_restrict_op(s: impl Bytes) -> Option<MaskingPolicyRestrictOps> {
    let s = to_upper(s);
    MASKING_OPS.iter().find(|x| s == x.1).map(|x| x.0)
}

pub(crate) fn full_text_parser_type(s: impl Bytes) -> FullTextParserType {
    match to_upper(s).as_bytes() {
        b"STANDARD" => FullTextParserType::StandardV1,
        b"MULTILINGUAL" => FullTextParserType::MultilingualV1,
        b"NGRAM" => FullTextParserType::NgramV1,
        b"EXACT" => FullTextParserType::ExactV1,
        b"PATH_HIERARCHY" => FullTextParserType::PathHierarchyV1,
        _ => FullTextParserType::Invalid,
    }
}

/// Puts parameters of a full-text parser together. Gives the name of one that was there before.
pub(crate) fn merge_full_text_parser_params(
    to: &mut FullTextParserSpec,
    from: FullTextParserSpec,
) -> &'static str {
    if let Some(from) = from.ngram {
        let from = from.into_inner();
        let to = &mut **to.ngram.get_or_insert_default();
        let FullTextNgramParserParams {
            min_gram,
            max_gram,
            granularity,
            lower_case,
        } = from;
        if !set(&mut to.min_gram, min_gram) {
            return "MIN_GRAM";
        }
        if !set(&mut to.max_gram, max_gram) {
            return "MAX_GRAM";
        }
        if !set(&mut to.granularity, granularity) {
            return "GRANULARITY";
        }
        if !set(&mut to.lower_case, lower_case) {
            return "LOWER_CASE";
        }
    }
    if !set(&mut to.path_hierarchy, from.path_hierarchy) {
        return "DELIMITER";
    }
    ""
}

fn set<T>(to: &mut Option<T>, from: Option<T>) -> bool {
    if from.is_some() {
        if to.is_some() {
            return false;
        }
        *to = from;
    }
    true
}

/// MySQL does not allow names that are empty or end with a space.
pub(crate) fn is_incorrect_identifier_name(s: impl Bytes) -> bool {
    s.view().last().is_none_or(|&b| b == b' ')
}

/// Cuts all kinds of spaces at both ends.
pub(crate) trait Trim {
    fn trim(&self) -> Self;
}

impl Trim for &[u8] {
    fn trim(&self) -> Self {
        let space = |b: &u8| matches!(b, b'\t'..=b'\r' | b' ');
        let mut s: &[u8] = self;
        loop {
            let old = s.len();
            s = &s[s.iter().position(|b| !space(b)).unwrap_or(s.len())..];
            s = &s[..s.iter().rposition(|b| !space(b)).map_or(0, |n| n + 1)];
            // Other spaces are rare.
            if s.first().is_some_and(|b| *b >= 0x80) {
                let head = &s[..s.len().min(3)];
                let c = head
                    .utf8_chunks()
                    .next()
                    .and_then(|c| c.valid().chars().next());
                if let Some(c) = c.filter(|c| c.is_whitespace()) {
                    s = &s[c.len_utf8()..];
                }
            }
            if s.last().is_some_and(|b| *b >= 0x80) {
                for n in 2..=3 {
                    let c = s
                        .len()
                        .checked_sub(n)
                        .and_then(|i| str::from_utf8(&s[i..]).ok())
                        .and_then(|t| t.chars().next());
                    if c.is_some_and(|c| c.len_utf8() == n && c.is_whitespace()) {
                        s = &s[..s.len() - n];
                        break;
                    }
                }
            }
            if s.len() == old {
                return s;
            }
        }
    }
}

/// The number of a literal. Others count as 0.
pub(crate) fn get_uint64_from_num(v: &Val<'_>) -> u64 {
    match v {
        Val::Int64(n) => *n as u64,
        Val::Uint64(n) => *n,
        _ => 0,
    }
}

/// The number of a literal, or -1 and the reason why it does not fit.
pub(crate) fn get_int64_from_num(v: &Val<'_>) -> (i64, Str) {
    match v {
        Val::Int64(n) => (*n, Str::new()),
        Val::Uint64(n) => (
            -1,
            format_go(
                "%d is out of range [–9223372036854775808,9223372036854775807]",
                &[Arg::U(*n)],
            ),
        ),
        _ => (
            -1,
            Str::from_static("out of range [–9223372036854775808,9223372036854775807]"),
        ),
    }
}

/// REVOKE ALL, GRANT OPTION.
pub(crate) fn is_revoke_all_grant(l: &[RoleOrPriv]) -> bool {
    let is = |x: &RoleOrPriv, p| matches!(&x.node, Some(RoleNode::Priv(e)) if e.priv_ == p);
    matches!(l, [a, b] if is(a, PrivilegeType::AllPriv) && is(b, PrivilegeType::GrantPriv))
}

/// What a name in GRANT was found to be.
#[derive(Debug, Clone, PartialEq)]
pub enum RoleNode {
    Role(RoleIdentity),
    Priv(PrivElem),
}

pub(crate) fn convert_to_role(l: Vec<RoleOrPriv>) -> Result<Vec<RoleIdentity>, Error> {
    l.into_iter()
        .map(|x| match x.node {
            Some(RoleNode::Role(r)) => Ok(r),
            Some(RoleNode::Priv(_)) => Err(Error::plain(
                "can't convert to RoleIdentity, type *ast.PrivElem",
            )),
            None => Ok(RoleIdentity {
                username: x.symbols,
                hostname: Str::from_static("%"),
            }),
        })
        .collect()
}

pub(crate) fn convert_to_priv(l: Vec<RoleOrPriv>) -> Result<Vec<PrivElem>, Error> {
    l.into_iter()
        .map(|x| match x.node {
            Some(RoleNode::Priv(p)) => Ok(p),
            Some(RoleNode::Role(_)) => Err(Error::plain(
                "can't convert to PrivElem, type *auth.RoleIdentity",
            )),
            None if x.symbols.is_empty() => Err(Error::plain("symbols should not be length 0")),
            None => Ok(PrivElem {
                priv_: PrivilegeType::ExtendedPriv,
                name: x.symbols,
                ..Default::default()
            }),
        })
        .collect()
}

/// Checks a duration with the units d, h and m.
pub(crate) fn parse_duration(s: impl Bytes) -> Result<(), Error> {
    let mut s = s.view();
    if s == b"0" {
        return Ok(());
    }
    while !s.is_empty() {
        let n = s
            .iter()
            .position(|b| !b.is_ascii_digit() && *b != b'.')
            .unwrap_or(0);
        if n == 0 {
            return Err(Error::plain("fail to read an integer"));
        }
        if str::from_utf8(&s[..n])
            .ok()
            .and_then(|x| x.parse::<f64>().ok())
            .is_none()
        {
            return Err(Error::plain(format_go(
                "strconv.ParseFloat: parsing \"%s\": invalid syntax",
                &[Arg::S(&s[..n])],
            )));
        }
        if !matches!(s[n], b'd' | b'h' | b'm') {
            return Err(Error::plain(format!("unknown unit {}", char::from(s[n]))));
        }
        s = &s[n + 1..];
    }
    Ok(())
}

/// Checks a duration as Go writes it, for example 1h15m30.5s.
pub(crate) fn parse_go_duration(s: impl Bytes) -> Result<(), Error> {
    let all = s.view();
    let invalid = || Error::plain(format!("time: invalid duration {}", quote(all)));
    let (neg, mut s) = match all {
        [c @ (b'-' | b'+'), rest @ ..] => (*c == b'-', rest),
        _ => (false, all),
    };
    if s == b"0" {
        return Ok(());
    }
    if s.is_empty() {
        return Err(invalid());
    }
    let limit = 1u64 << 63;
    let mut sum = 0u64;
    let digits = |s: &[u8]| {
        s.iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(s.len())
    };
    while !s.is_empty() {
        if s[0] != b'.' && !s[0].is_ascii_digit() {
            return Err(invalid());
        }
        let n = digits(s);
        let mut v = 0u64;
        for b in &s[..n] {
            v = v
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(b - b'0')))
                .filter(|v| *v <= limit)
                .ok_or_else(invalid)?;
        }
        s = &s[n..];
        let mut part = 0f64;
        let mut m = 0;
        if s.first() == Some(&b'.') {
            s = &s[1..];
            m = digits(s);
            let mut scale = 1f64;
            for b in s[..m].iter().take(18) {
                part = part * 10. + f64::from(b - b'0');
                scale *= 10.;
            }
            part /= scale;
            s = &s[m..];
        }
        if n == 0 && m == 0 {
            return Err(invalid());
        }
        let u = s
            .iter()
            .position(|b| *b == b'.' || b.is_ascii_digit())
            .unwrap_or(s.len());
        if u == 0 {
            return Err(Error::plain(format!(
                "time: missing unit in duration {}",
                quote(all)
            )));
        }
        let unit = match &s[..u] {
            b"ns" => 1,
            b"us" | b"\xc2\xb5s" | b"\xce\xbcs" => 1_000,
            b"ms" => 1_000_000,
            b"s" => 1_000_000_000,
            b"m" => 60_000_000_000,
            b"h" => 3_600_000_000_000,
            x => {
                return Err(Error::plain(format!(
                    "time: unknown unit {} in duration {}",
                    quote(x),
                    quote(all)
                )));
            }
        };
        s = &s[u..];
        let v = v
            .checked_mul(unit)
            .filter(|v| *v <= limit)
            .ok_or_else(invalid)?;
        sum = sum
            .checked_add(v + (part * unit as f64) as u64)
            .filter(|v| *v <= limit)
            .ok_or_else(invalid)?;
    }
    if !neg && sum == limit {
        return Err(invalid());
    }
    Ok(())
}

fn quote(s: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in s {
        match b {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(b.into());
            }
            b' '..0x7f => out.push(b.into()),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out.push('"');
    out
}

/// The node of an element of GRANT.
pub(crate) fn role_node(v: Val<'_>) -> Result<RoleNode, Missing> {
    match v {
        Val::PrivElem(p) => Ok(RoleNode::Priv(p.into_inner())),
        Val::RoleIdentity(r) => Ok(RoleNode::Role(r.into_inner())),
        _ => Err(Missing),
    }
}
