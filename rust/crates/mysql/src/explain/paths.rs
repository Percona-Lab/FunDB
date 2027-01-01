//! How tables are read, as MySQL says it.

use super::texts::{Texts, sign};
use super::{Line, Read};
use crate::expr::{OUTER, SOURCES};
use crate::path::{Equal, Limit, Path, key_columns};
use fundb_engine::Cmp;
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::table::Table;
use std::collections::BTreeSet;

pub fn key_name(t: &Table, index: Option<usize>) -> String {
    index.map_or("PRIMARY".into(), |i| t.def.indexes[i].name.to_string())
}

/// Whether an index has all columns that are read.
pub fn is_covering(t: &Table, p: &Path, reads: &BTreeSet<u32>) -> bool {
    p.index.is_some_and(|i| {
        let shape = &t.parts[0].indexes[i].shape;
        reads.iter().all(|c| shape.has(*c as usize))
    })
}

/// The columns of its key that a path uses.
fn used(t: &Table, p: &Path) -> Vec<usize> {
    let mut columns = key_columns(t, p.index).0;
    columns.truncate(match (p.is_narrow(), p.index) {
        (true, _) => p.equal.len() + !p.limits.is_empty() as usize,
        (_, Some(i)) => t.def.indexes[i].columns.len(),
        _ => usize::MAX,
    });
    columns
}

/// The line for a path. Also notes in `read` what the older formats have for it.
pub fn line(texts: &Texts, t: &Table, p: &Path, read: &mut Read) -> Line {
    let name = read.name.clone();
    if p.arms().len() > 1 {
        let arm = |p: &Path| format!("{} over {}", key_name(t, p.index), over(texts, t, p));
        let list = |f: &dyn Fn(&Path) -> String| p.arms().iter().map(f).collect::<Vec<_>>();
        read.access = "index_merge";
        read.key = list(&|p| key_name(t, p.index)).join(",");
        read.key_length = list(&|p| length(t, p).to_string()).join(",");
        read.checked = true;
        read.union = format!("Using union({})", read.key);
        let text = format!("Index lookups on {name} using {}", list(&arm).join(" or "));
        return Line::new(text, "index")
            .with("index_name", read.key.clone())
            .with("index_access_type", "index_merge");
    }
    if !p.is_narrow() && p.index.is_none() {
        return Line::new(format!("Table scan on {name}"), "table");
    }
    let key = key_name(t, p.index);
    let columns = used(t, p);
    let named = |c: &usize| t.def.columns[*c].name.to_string();
    read.parts = columns.iter().map(named).collect();
    (read.key, read.key_length) = (key.clone(), length(t, p).to_string());
    let what = |what: &str| match read.covering {
        true => format!("Covering index {what} on {name} using {key}"),
        false => format!("Index {what} on {name} using {key}"),
    };
    let index = |text: String, kind: &'static str| {
        Line::new(text, "index")
            .with("index_name", &*key)
            .with("index_access_type", kind)
            .with("key_columns", read.parts.clone())
    };
    if !p.is_narrow() {
        let line = index(what("scan"), "index_scan");
        read.access = "index";
        return line;
    }
    if !p.limits.is_empty() || p.equal.iter().any(|e| matches!(e, Equal::List(_))) {
        let over = over(texts, t, p);
        let text = format!("{} over {over}", what("range scan"));
        let line = index(text, "index_range_scan").with("ranges", vec![over]);
        (read.access, read.checked) = ("range", true);
        return line;
    }
    let on = columns.iter().zip(&p.equal);
    let on: Vec<String> = on.map(|(c, e)| equals(texts, &named(c), e)).collect();
    let on = on.join(", ");
    let refs: Vec<String> = p.equal.iter().map(|e| texts.reference(e)).collect();
    let mut text = format!("{} ({on})", what("lookup"));
    if p.unique {
        text = format!("Single-row {}{}", text[..1].to_lowercase(), &text[1..]);
    }
    let line = index(text, "index_lookup")
        .with("lookup_condition", on)
        .with("lookup_references", refs.clone());
    read.refs = refs;
    read.access = match (p.unique, p.deps & (SOURCES | OUTER) != 0) {
        (true, false) => "const",
        (true, true) => "eq_ref",
        _ => "ref",
    };
    line
}

fn equals(texts: &Texts, column: &str, e: &Equal) -> String {
    match e {
        Equal::One(e) => format!("{column} = {}", texts.expr(e)),
        Equal::Same(e) => format!("{column} <=> {}", texts.expr(e)),
        Equal::Null => format!("{column} = NULL"),
        Equal::List(l) => several(l, |e| format!("({column} = {})", texts.expr(e))),
    }
}

/// The first ones of a list, and how many there are besides.
fn several<T>(l: &[T], f: impl Fn(&T) -> String) -> String {
    const SHOWN: usize = 3;
    let mut each: Vec<String> = l.iter().take(SHOWN).map(f).collect();
    if l.len() > SHOWN {
        each.push(format!("({} more)", l.len() - SHOWN));
    }
    each.join(" OR ")
}

/// The ranges of a path.
fn over(texts: &Texts, t: &Table, p: &Path) -> String {
    let columns = key_columns(t, p.index).0;
    let name = |i: usize| &*t.def.columns[columns[i]].name;
    let parts = p.equal.len() + !p.limits.is_empty() as usize;
    let mut all = vec![];
    for (i, e) in p.equal.iter().enumerate() {
        let text = equals(texts, name(i), e);
        all.push(match e {
            Equal::List(l) if l.len() == 1 || parts == 1 => text,
            _ => format!("({text})"),
        });
    }
    if !p.limits.is_empty() {
        let c = name(p.equal.len());
        let limit = |l: &Limit| match l {
            Limit::Compare(Cmp::Gt, e) => format!("({} < {c})", texts.expr(e)),
            Limit::Compare(Cmp::Ge, e) => format!("({} <= {c})", texts.expr(e)),
            Limit::Compare(op, e) => format!("({c} {} {})", sign(*op), texts.expr(e)),
            Limit::Like(l) => format!("({c} like {})", texts.expr(&l.pattern)),
        };
        let text = several(&p.limits, |l| {
            let mut l: Vec<&Limit> = l.iter().collect();
            l.sort_by_key(|l| !matches!(l, Limit::Compare(Cmp::Gt | Cmp::Ge, _)));
            let each: Vec<String> = l.into_iter().map(limit).collect();
            each.join(" AND ")
        });
        all.push(match p.limits.len() > 1 && parts > 1 {
            true => format!("({text})"),
            false => text,
        });
    }
    all.join(" AND ")
}

/// How many bytes of its key a path uses, as MySQL counts them.
fn length(t: &Table, p: &Path) -> u64 {
    let prefix = |i| p.index.map_or(0, |x| t.def.indexes[x].prefix(i) as u64);
    let columns = used(t, p).into_iter().enumerate();
    columns
        .map(|(i, c)| bytes(&t.def.columns[c], prefix(i)))
        .sum()
}

/// How long MySQL says that a column is in an index.
fn bytes(c: &Column, prefix: u64) -> u64 {
    let (length, scale) = (c.length as u64, c.scale as u64);
    let fraction = scale.div_ceil(2);
    let digits = |n: u64| n / 9 * 4 + (n % 9).div_ceil(2);
    let n = match c.kind {
        ColumnType::TinyInt | ColumnType::Year => 1,
        ColumnType::SmallInt => 2,
        ColumnType::MediumInt | ColumnType::Date => 3,
        ColumnType::Int | ColumnType::Float | ColumnType::Inet4 => 4,
        ColumnType::BigInt | ColumnType::Double => 8,
        ColumnType::Datetime => 5 + fraction,
        ColumnType::Timestamp => 4 + fraction,
        ColumnType::Time => 3 + fraction,
        ColumnType::Decimal => digits(length.saturating_sub(scale)) + digits(scale),
        ColumnType::Enum => 1 + (c.members.len() > 255) as u64,
        ColumnType::Set => match c.members.len().div_ceil(8) as u64 {
            n if n > 4 => 8,
            n => n,
        },
        ColumnType::Bit => length.div_ceil(8),
        ColumnType::Uuid | ColumnType::Inet6 => 16,
        ColumnType::Char | ColumnType::Varchar | ColumnType::Text => {
            let n = if prefix > 0 { prefix } else { length };
            let wide = if c.binary { 1 } else { 4 };
            n * wide + 2 * (c.kind != ColumnType::Char || prefix > 0) as u64
        }
        ColumnType::Json | ColumnType::Vector | ColumnType::Geometry => length,
    };
    n + !c.not_null as u64
}
