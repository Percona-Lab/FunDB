//! Reads the files that the Go version has made, see `rust/reference`.
//!
//! `FUNDB_VECTORS` names a directory with more of them than those in `testdata`.

#![allow(dead_code)]

use fundb_store::decimal::{self, Num};
use fundb_store::{Arena, Kind, OwnedValue, Value};

pub type Record = Vec<Vec<u8>>;

pub fn records(name: &str) -> Vec<Record> {
    let dir = std::env::var("FUNDB_VECTORS")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/testdata").into());
    let b = std::fs::read(format!("{dir}/{name}.vec")).unwrap();
    let mut at = 0;
    let number = |at: &mut usize| {
        *at += 4;
        u32::from_le_bytes(b[*at - 4..*at].try_into().unwrap()) as usize
    };
    let mut out = vec![];
    while at < b.len() {
        let n = number(&mut at);
        let fields = (0..n).map(|_| {
            let len = number(&mut at);
            at += len;
            b[at - len..at].to_vec()
        });
        out.push(fields.collect());
    }
    println!("{name}: {} vectors", out.len());
    assert!(!out.is_empty());
    out
}

pub fn int(b: &[u8]) -> i64 {
    i64::from_le_bytes(b.try_into().unwrap())
}

pub fn flag(b: &[u8]) -> bool {
    b[0] != 0
}

pub fn show(b: &[u8]) -> String {
    format!("{:?}", String::from_utf8_lossy(b))
}

/// Reads values. Go has the digits of large decimals as text.
pub fn values(mut b: &[u8]) -> Vec<OwnedValue> {
    let mut out = vec![];
    while let [kind, scale, rest @ ..] = b {
        let n = u64::from_le_bytes(rest[..8].try_into().unwrap());
        let len = u32::from_le_bytes(rest[8..12].try_into().unwrap()) as usize;
        let (s, rest) = rest[12..].split_at(len);
        b = rest;
        let kind = Kind::from_number(*kind).unwrap();
        out.push(if kind == Kind::Decimal && !s.is_empty() {
            let arena = Arena::new(1 << 20);
            let v = decimal::parse(s, &arena).unwrap();
            assert!(!v.s.is_empty());
            decimal::decimal(&Num::from_bytes(v.s), *scale, &arena).to_owned()
        } else {
            OwnedValue {
                kind,
                scale: *scale,
                typ: 0,
                n,
                s: s.into(),
            }
        });
    }
    out
}

pub fn value(b: &[u8]) -> OwnedValue {
    let mut v = values(b);
    assert_eq!(v.len(), 1);
    v.remove(0)
}

pub fn text(v: &Value) -> Vec<u8> {
    let mut s = vec![];
    v.write_text(&mut s);
    s
}
