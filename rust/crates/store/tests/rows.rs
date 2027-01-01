//! Rows, keys, index entries, definitions and compression compared with the Go version, and
//! damaged data.

mod common;

use common::*;
use fundb_store::catalog::{self, Method};
use fundb_store::compress::{Dictionaries, Dictionary, Packing, pack, unpack};
use fundb_store::index::EntryProjection;
use fundb_store::keys::{Bound, Keyspace, scan_range};
use fundb_store::row::{Encoder, PART_SIZE, PartsFrom, Projection, is_cut, join, parts_of};
use fundb_store::table::{Part, Table};
use fundb_store::{Arena, Error, OwnedValue, Value};
use std::sync::Arc;

fn table(json: &[u8], layouts: Vec<fundb_store::shape::Layout>) -> Table {
    let mut def: catalog::Table =
        catalog::decode(json).unwrap_or_else(|e| panic!("{e}: {}", show(json)));
    def.layouts = layouts;
    def.lay_out().unwrap();
    // As it would come from the database.
    let def = catalog::decode(&catalog::encode(&def).unwrap()).unwrap();
    Table::new(Arc::new(def), &Keyspace::new("fundb"), "s", "t").unwrap()
}

/// Reads a row as a transaction would: first its value, then the parts that it lacks.
fn read<'a>(
    part: &'a Part,
    wanted: &[usize],
    key: &'a [u8],
    encoder: &'a Encoder,
    arena: &'a Arena,
    none: &'a Arc<Dictionaries>,
) -> Result<Vec<Value<'a>>, Error> {
    // The values borrow it, and the test returns them.
    let p = Box::leak(Box::new(Projection::new(
        &part.shape,
        part.rows.len(),
        wanted,
        none,
    )));
    let mut out = vec![Value::int(12345); p.slots()];
    let list: Vec<&[u8]> = encoder.parts.iter().map(|p| &p[..]).collect();
    assert_eq!(parts_of(&encoder.value)?, list.len());
    let (mut first, mut last) = (usize::MAX, 0);
    let all = p.lacks(&encoder.value, |from, to| {
        (first, last) = (first.min(from), last.max(to))
    })?;
    assert!(
        all <= encoder.parts.len() * PART_SIZE,
        "{all} {}",
        encoder.parts.len()
    );
    if is_cut(&encoder.value) {
        let val = join(&encoder.value, &list, arena)?;
        p.read(
            key,
            val,
            &PartsFrom {
                first: 0,
                list: &[],
            },
            arena,
            &mut out,
        )?;
        return Ok(out);
    }
    let some = if first < last {
        &list[first..last]
    } else {
        &[]
    };
    p.read(
        key,
        &encoder.value,
        &PartsFrom {
            first: first.min(1 << 30),
            list: some,
        },
        arena,
        &mut out,
    )?;
    Ok(out)
}

fn check(got: &[Value], want: &[OwnedValue], what: impl Fn() -> String) {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert_eq!(*g, w.get(), "column {i} of {}", what());
    }
    assert_eq!(got.len(), want.len());
}

fn sign(o: std::cmp::Ordering) -> u8 {
    (o as i8 + 1) as u8
}

fn orders(keys: &[Vec<u8>]) -> Vec<u8> {
    keys.iter()
        .flat_map(|a| keys.iter().map(move |b| sign(a.cmp(b))))
        .collect()
}

#[test]
fn rows_are_like_in_go() {
    let (mut all, mut entries, mut scans, mut apart, mut bytes) = (0, 0, 0, 0, 0);
    for (number, r) in records("rows").iter().enumerate() {
        let (t, none, packing) = (
            table(&r[0], vec![]),
            Arc::new(Dictionaries::default()),
            Packing::default(),
        );
        let u = table(&r[1], t.def.layouts.clone());
        let (part, n, m) = (&t.parts[0], t.def.columns.len(), u.def.columns.len());
        let (rows, decoded, later, past) =
            (values(&r[2]), values(&r[3]), values(&r[4]), values(&r[5]));
        let what = || format!("table {number} {}", show(&r[0]));
        let mut keys = vec![vec![]];
        let mut encoder = Encoder::new();
        for (i, row) in rows.chunks(n).enumerate() {
            let row: Vec<Value> = row.iter().map(OwnedValue::get).collect();
            let mut key = vec![];
            part.row_key(&row, &mut key);
            part.encode(&row, &packing, &none, &mut encoder)
                .unwrap_or_else(|e| panic!("{e} {row:?} {}", what()));
            let arena = Arena::new(1 << 30);
            let every: Vec<usize> = (0..n).collect();
            check(
                &read(part, &every, &key, &encoder, &arena, &none)
                    .unwrap_or_else(|e| panic!("{e} {} {row:?} {key:?}", what())),
                &decoded[i * n..][..n],
                what,
            );
            // Each column alone, and every other one in the reverse order.
            for c in 0..n {
                check(
                    &read(part, &[c], &key, &encoder, &arena, &none).unwrap(),
                    &decoded[i * n + c..][..1],
                    what,
                );
            }
            let some: Vec<usize> = (0..n).rev().step_by(2).collect();
            let want: Vec<OwnedValue> = some.iter().map(|c| decoded[i * n + c].clone()).collect();
            check(
                &read(part, &some, &key, &encoder, &arena, &none).unwrap(),
                &want,
                what,
            );
            let every: Vec<usize> = (0..m).collect();
            check(
                &read(&u.parts[0], &every, &key, &encoder, &arena, &none).unwrap(),
                &later[i * m..][..m],
                || format!("{}\nchanged to {}", what(), show(&r[1])),
            );
            if let Some(p) = &t.past {
                let part = &p.parts[0];
                let (mut key, every) = (vec![], (0..n).collect::<Vec<_>>());
                part.row_key(&row, &mut key);
                part.encode(&row, &packing, &none, &mut encoder).unwrap();
                check(
                    &read(part, &every, &key, &encoder, &arena, &none).unwrap(),
                    &past[i * n..][..n],
                    what,
                );
            }
            apart += !encoder.parts.is_empty() as usize;
            bytes += encoder.value.len() + encoder.parts.iter().map(Vec::len).sum::<usize>();
            all += 1;
            keys[0].push(key);
        }
        assert_eq!(orders(&keys[0]), r[6], "{}", what());
        let mut f = 8;
        for (ix, at) in t.def.indexes.iter().zip(&part.indexes) {
            let mut own = ix.clone();
            t.def.choose_holds(&mut own);
            let holds: Option<Vec<usize>> = serde_json::from_slice(&r[f]).unwrap();
            assert_eq!(own.holds, holds.unwrap_or_default(), "{}", what());
            let has: Vec<u8> = (0..n).map(|c| at.shape.has(c) as u8).collect();
            assert_eq!(has, r[f + 1], "{} {}", ix.name, what());
            let wanted: Vec<usize> = (0..n).filter(|&c| at.shape.has(c)).collect();
            let want = values(&r[f + 4]);
            let p = EntryProjection::new(&part.shape, &at.shape, at.prefix.len(), &wanted).unwrap();
            let mut list = vec![];
            for (i, row) in rows.chunks(n).enumerate() {
                let row: Vec<Value> = row.iter().map(OwnedValue::get).collect();
                let (mut key, mut value) = (vec![], vec![]);
                let unique = at
                    .shape
                    .encode(&part.shape, &at.prefix, &row, &mut key, &mut value);
                assert_eq!(unique as u8, r[f + 2][i], "{} {}", ix.name, what());
                let arena = Arena::new(1 << 30);
                let mut out = vec![Value::int(12345); wanted.len()];
                p.read(&key, &value, &arena, &mut out).unwrap();
                let want: Vec<OwnedValue> =
                    wanted.iter().map(|c| want[i * n + c].clone()).collect();
                check(&out, &want, || {
                    format!("the entry of {} {}", ix.name, what())
                });
                let mut owner = part.rows.clone();
                at.shape
                    .primary_key(&key[at.prefix.len()..], &value, &mut owner)
                    .unwrap();
                assert_eq!(owner, keys[0][i]);
                entries += 1;
                list.push(key);
            }
            assert_eq!(orders(&list), r[f + 3], "{} {}", ix.name, what());
            keys.push(list);
            f += 5;
        }
        for s in r[f..].chunks(5) {
            let (at, equal, how, vals) = (
                (int(&s[0]) + 1) as usize,
                int(&s[1]) as usize,
                &s[2],
                values(&s[3]),
            );
            let vals: Vec<Value> = vals.iter().map(OwnedValue::get).collect();
            let bound = |i: usize| Bound {
                value: vals[equal + i],
                inclusive: how[i] == 2,
                begins: false,
            };
            let (low, high) = (bound(0), bound(1));
            let prefix = if at == 0 {
                &part.rows
            } else {
                &part.indexes[at - 1].prefix
            };
            let cut = |i| {
                if at == 0 {
                    0
                } else {
                    t.def.indexes[at - 1].prefix(i)
                }
            };
            let range = scan_range(
                prefix,
                cut,
                &vals[..equal],
                (how[0] > 0).then_some(&low),
                (how[1] > 0).then_some(&high),
            );
            let found: Vec<u8> = keys[at]
                .iter()
                .map(|k| (*k >= range.begin && *k < range.end) as u8)
                .collect();
            assert_eq!(
                found,
                s[4],
                "index {at}, {equal} of {vals:?}, {how:?} {}",
                what()
            );
            scans += 1;
        }
    }
    println!(
        "{all} rows, {apart} with values apart, {bytes} bytes; {entries} index entries, {scans} scans"
    );
}

#[test]
fn definitions_are_read_and_written() {
    fn same<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
        b: &[u8],
    ) {
        let x: T = catalog::decode(b).unwrap_or_else(|e| panic!("{e} {}", show(b)));
        let ours = catalog::encode(&x).unwrap();
        assert_eq!(catalog::decode::<T>(&ours).unwrap(), x);
        if b[0] == 1 {
            return println!("{} bytes, in Go {}", ours.len(), b.len());
        }
        // Go writes more fields that have their default value.
        fn bare(v: serde_json::Value) -> serde_json::Value {
            use serde_json::Value::*;
            let empty = |v: &serde_json::Value| match v {
                Null | Bool(false) => true,
                Number(n) => n.as_f64() == Some(0.0),
                String(s) => {
                    s.is_empty() || s == "building" || s == "RANGE" || s == "0001-01-01T00:00:00Z"
                }
                Array(a) => a.is_empty(),
                Object(o) => o.is_empty(),
                _ => false,
            };
            match v {
                Array(a) => Array(a.into_iter().map(bare).collect()),
                Object(o) => Object(
                    o.into_iter()
                        .map(|(k, v)| (k, bare(v)))
                        .filter(|(_, v)| !empty(v))
                        .collect(),
                ),
                v => v,
            }
        }
        let parse = |b: &[u8]| bare(serde_json::from_slice(b).unwrap());
        fn compare(at: &str, a: &serde_json::Value, b: &serde_json::Value) {
            match (a.as_object(), b.as_object(), a.as_array(), b.as_array()) {
                (Some(x), Some(y), ..) => x
                    .keys()
                    .chain(y.keys())
                    .for_each(|k| compare(&format!("{at}.{k}"), &a[k], &b[k])),
                (.., Some(x), Some(y)) if x.len() == y.len() => {
                    x.iter().zip(y).for_each(|(x, y)| compare(at, x, y))
                }
                _ if a.is_number() => assert_eq!(a.as_f64(), b.as_f64(), "{at}"),
                _ => assert_eq!(a, b, "{at}"),
            }
        }
        compare("", &parse(&ours), &parse(b));
    }
    for r in records("catalog") {
        match std::str::from_utf8(&r[0]).unwrap() {
            "table" => same::<catalog::Table>(&r[1]),
            "schema" => same::<catalog::Schema>(&r[1]),
            "routine" => same::<catalog::Routine>(&r[1]),
            "event" => same::<catalog::Event>(&r[1]),
            "account" => same::<catalog::Account>(&r[1]),
            "tenant" => same::<catalog::Tenant>(&r[1]),
            "binlog" => same::<catalog::Binlog>(&r[1]),
            "dictionary" => same::<catalog::Dictionary>(&r[1]),
            "system" => same::<catalog::SpatialSystem>(&r[1]),
            "snapshots" => same::<catalog::Snapshots>(&r[1]),
            "long" => same::<catalog::Long>(&r[1]),
            "pending" => same::<Vec<catalog::Pending>>(&r[1]),
            kind => panic!("{kind}"),
        }
    }
}

#[test]
fn compressed_values_come_back() {
    let (mut defs, mut list) = (vec![], vec![]);
    for r in records("blocks") {
        if r[0] == b"dictionary" {
            if int(&r[1]) > 0 {
                defs.push(catalog::Dictionary {
                    id: int(&r[1]),
                    name: "d".into(),
                    data: catalog::Base64(r[2].clone()),
                });
            }
        } else {
            list.push(r);
        }
    }
    let all = Dictionaries::new(&defs, &Dictionaries::default());
    let (mut ours, mut theirs, mut plain) = ([0; 3], [0; 3], 0);
    for r in &list {
        let (id, method, small, text) = (int(&r[0]), int(&r[1]) as u8, &r[2], &r[3]);
        let arena = Arena::new(1 << 24);
        let with = all.get(id).unwrap();
        assert_eq!(
            unpack(method, small, text.len(), with, &arena).unwrap(),
            text,
            "what Go has compressed"
        );
        theirs[method as usize] += small.len();
        for method in if method == 0 {
            &[Method::Zlib, Method::Zstd][..]
        } else {
            &[Method::Lz4]
        } {
            let (how, mut out) = (
                catalog::Compression {
                    method: *method,
                    dictionary: id,
                },
                vec![7],
            );
            let p = Packing {
                threshold: 0,
                ..Packing::default()
            };
            if pack(&how, text, &p, &all, &mut out).unwrap() {
                assert_eq!(
                    unpack(*method as u8, &out[1..], text.len(), with, &arena).unwrap(),
                    text,
                    "{how:?}"
                );
                ours[*method as usize] += out.len() - 1;
            } else {
                ours[*method as usize] += text.len();
            }
            // Damaged ones give an error or something else, but no more than that.
            for i in 0..out.len().min(20) {
                let mut bad = out.clone();
                bad[1 + i * 7 % (out.len() - 1).max(1)] ^= 1 << (i % 8);
                let _ = unpack(*method as u8, &bad[1..], text.len(), with, &arena);
                let _ = unpack(
                    *method as u8,
                    &out[1..out.len() - i],
                    text.len() + i,
                    with,
                    &arena,
                );
            }
        }
        plain += if method == 0 { text.len() } else { 0 };
    }
    println!(
        "{plain} bytes: zlib {} (Go {}), lz4 {} (Go {}), zstd {}",
        ours[0], theirs[0], ours[1], theirs[1], ours[2]
    );
    assert!(Dictionary::new(&defs[0]).usable());
}

/// Changes bytes of rows, keys and entries: whatever they are, there must be no panic and no
/// more memory than allowed.
#[test]
fn damaged_rows_are_errors() {
    let mut seed = 1u64;
    let mut random = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n.max(1)
    };
    let (mut tried, mut failed) = (0, 0);
    for r in records("rows") {
        let (t, none, packing) = (
            table(&r[0], vec![]),
            Arc::new(Dictionaries::default()),
            Packing::default(),
        );
        let (part, n) = (&t.parts[0], t.def.columns.len());
        let every: Vec<usize> = (0..n).collect();
        let p = Projection::new(&part.shape, part.rows.len(), &every, &none);
        for row in values(&r[2]).chunks(n) {
            let row: Vec<Value> = row.iter().map(OwnedValue::get).collect();
            let (mut key, mut encoder) = (vec![], Encoder::new());
            part.row_key(&row, &mut key);
            part.encode(&row, &packing, &none, &mut encoder).unwrap();
            let mut spoil = |b: &[u8], from: usize| {
                let mut b = b.to_vec();
                match random(4) {
                    0 => b.truncate(from + random(b.len() - from)),
                    1 => {
                        let at = from + random(b.len() - from);
                        b.splice(at..at, [random(256) as u8]);
                    }
                    _ if b.len() > from => {
                        let at = from + random((b.len() - from).min(40));
                        b[at] = random(256) as u8;
                    }
                    _ => {}
                }
                b
            };
            for i in 0..12 {
                let arena = Arena::new(1 << 22);
                let mut out = vec![Value::NULL; n];
                let (k, v) = if i % 3 == 0 {
                    (spoil(&key, part.rows.len()), encoder.value.clone())
                } else {
                    (key.clone(), spoil(&encoder.value, 0))
                };
                let list: Vec<&[u8]> = encoder.parts.iter().map(|p| &p[..]).collect();
                let whole;
                let v = if is_cut(&v) {
                    match join(&v, &list, &arena) {
                        Ok(v) => v,
                        Err(_) => continue,
                    }
                } else {
                    whole = v;
                    &whole
                };
                let _ = p.lacks(v, |_, _| {});
                tried += 1;
                failed += p
                    .read(
                        &k,
                        v,
                        &PartsFrom {
                            first: 0,
                            list: &list,
                        },
                        &arena,
                        &mut out,
                    )
                    .is_err() as usize;
                assert!(arena.size() < 1 << 24);
            }
            for at in &part.indexes {
                let (mut key, mut value) = (vec![], vec![]);
                at.shape
                    .encode(&part.shape, &at.prefix, &row, &mut key, &mut value);
                let wanted: Vec<usize> = (0..n).filter(|&c| at.shape.has(c)).collect();
                let p =
                    EntryProjection::new(&part.shape, &at.shape, at.prefix.len(), &wanted).unwrap();
                for i in 0..6 {
                    let arena = Arena::new(1 << 22);
                    let (k, v) = if i % 2 == 0 {
                        (spoil(&key, at.prefix.len()), value.clone())
                    } else {
                        (key.clone(), spoil(&value, 0))
                    };
                    let mut out = vec![Value::NULL; wanted.len()];
                    tried += 1;
                    failed += p.read(&k, &v, &arena, &mut out).is_err() as usize;
                    let _ = at.shape.primary_key(&k[at.prefix.len()..], &v, &mut vec![]);
                }
            }
        }
    }
    println!("{tried} damaged ones, {failed} refused");
}

/// EXCHANGE PARTITION makes a table a part of another one. Its rows stay as they are, though the
/// numbers of its columns and layouts are its own.
#[test]
fn exchanged_parts_have_their_own_columns() {
    let column = |id: u32, name: &str, kind: &str, more: &str| {
        format!(r#"{{"id": {id}, "name": "{name}", "type": "{kind}"{more}}}"#)
    };
    let not_null = r#", "not_null": true"#;
    let own = [
        column(1, "id", "int", not_null),
        column(7, "b", "varchar", r#", "length": 20"#),
        column(9, "c", "bigint", ""),
    ];
    let own = table(
        format!(
            r#"{{"id": 21, "primary_key": [0], "columns": [{}]}}"#,
            own.join(", ")
        )
        .as_bytes(),
        vec![],
    );
    let row = [
        Value::int(5),
        Value::string("Text".as_bytes()),
        Value::int(-3),
    ];
    let (none, packing, arena) = (
        Arc::new(Dictionaries::default()),
        Packing::default(),
        Arena::new(1 << 20),
    );
    let (mut key, mut encoder) = (vec![], Encoder::new());
    own.parts[0].row_key(&row, &mut key);
    own.parts[0]
        .encode(&row, &packing, &none, &mut encoder)
        .unwrap();

    // The third column got its number later than the rows of the part, which have another for it.
    let columns = [
        column(1, "id", "int", not_null),
        column(2, "b", "varchar", r#", "length": 20"#),
        column(3, "c", "bigint", ""),
        column(4, "d", "int", r#", "initial": {"k": 1, "n": 8}"#),
    ];
    let layouts = serde_json::to_string(&own.def.layouts).unwrap();
    let whole = format!(
        r#"{{"id": 20, "primary_key": [0], "columns": [{}], "partitioning": {{"by": {{"method": "RANGE", "expr": "id"}}, "parts": [
            {{"name": "p0", "id": 30}},
            {{"name": "p1", "id": 21, "layout": {{"columns": {{"2": 7, "3": 9}}, "layouts": {layouts}}}}}]}}}}"#,
        columns.join(", ")
    );
    let whole = table(whole.as_bytes(), vec![]);
    let part = &whole.parts[whole.part_with(21).unwrap()];
    assert!(key.starts_with(&part.rows));
    assert_eq!(whole.by_key, [1, 0]);
    let got = read(part, &[3, 2, 1, 0], &key, &encoder, &arena, &none).unwrap();
    assert_eq!(got, [Value::int(8), row[2], row[1], row[0]]);
}
