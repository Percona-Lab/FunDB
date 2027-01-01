//! Rows, keys, index entries, definitions, values and compression beside Go, see
//! `rust/reference/store/bench_test.go`.

#[path = "../../collate/benches/meter.rs"]
mod meter;

use fundb_store::catalog::{self, Compression, Dictionary as Definition, Method};
use fundb_store::compress::{Dictionaries, Packing, pack, unpack};
use fundb_store::index::EntryProjection;
use fundb_store::keys::Keyspace;
use fundb_store::row::{Encoder, NoParts, Projection};
use fundb_store::table::Table;
use fundb_store::{Arena, OwnedValue, Value, datetime, decimal};
use meter::{Numbers, bench};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const N: usize = 1024;

fn word(r: &mut Numbers, alphabet: &str, n: usize) -> String {
    String::from_utf8(r.texts(1, alphabet, n).remove(0)).unwrap()
}

fn name(r: &mut Numbers) -> String {
    let first = word(r, &LOWER.to_uppercase(), 1);
    let n = 4 + r.next(5) as usize;
    first + &word(r, LOWER, n)
}

fn time(r: &mut Numbers) -> String {
    let [month, day, hour, minute, second] = [12, 28, 24, 60, 60].map(|n| r.next(n));
    format!(
        "2026-{:02}-{:02} {hour:02}:{minute:02}:{second:02}",
        1 + month,
        1 + day
    )
}

fn rows(t: &Table) -> Vec<Vec<OwnedValue>> {
    let (mut r, arena) = (Numbers(7), Arena::new(1 << 30));
    let row = |i: usize| {
        let r = &mut r;
        if t.def.id == 7 {
            let n = i as i64 + 1;
            let (c, pad) = (r.digits(119), r.digits(59));
            return [
                Value::int(n),
                Value::int(n * 7919 % 100003),
                Value::string(&c),
                Value::string(&pad),
            ]
            .map(|v| v.to_owned())
            .to_vec();
        }
        let at = datetime::parse_datetime(time(r).as_bytes(), 0).unwrap();
        let who = name(r) + " " + &name(r);
        let email = who.replace(' ', ".").to_lowercase() + "@example.com";
        let customer = Value::int(r.next(200000) as i64);
        let status = t.def.columns[2].member(1 + r.next(4));
        let total = decimal::decimal(&decimal::Num::Small(r.next(1000000) as i128), 2, &arena);
        let quantity = Value::int(1 + r.next(20) as i64);
        let price = Value::float(r.next(100000) as f64 / 100.0);
        let size = 40 + r.next(80) as usize;
        let note = word(r, &format!("{LOWER}    "), size);
        let gift = Value::int(r.next(2) as i64);
        let city = name(r);
        let delivery = if r.next(3) > 0 {
            datetime::to_date(&at)
        } else {
            Value::NULL
        };
        let note = if r.next(4) == 0 {
            Value::NULL
        } else {
            Value::string(note.as_bytes())
        };
        let (who, email, city) = (
            Value::string(who.as_bytes()),
            Value::string(email.as_bytes()),
            Value::string(city.as_bytes()),
        );
        let changed = Value { scale: 6, ..at };
        [
            Value::uint(1000000 + i as u64),
            customer,
            status,
            at,
            total,
            who,
            email,
            quantity,
            price,
            note,
            gift,
            changed,
            delivery,
            city,
        ]
        .map(|v| v.to_owned())
        .to_vec()
    };
    (0..N).map(row).collect()
}

fn main() {
    let defs: Vec<catalog::Table> =
        serde_json::from_str(include_str!("../../../reference/store/bench.json")).unwrap();
    for mut def in defs {
        let indexes = std::mem::take(&mut def.indexes);
        for mut ix in indexes {
            def.choose_holds(&mut ix);
            def.indexes.push(ix);
        }
        def.lay_out().unwrap();
        let (what, some, cover): (_, &[usize], _) = if def.id == 7 {
            ("sysbench", &[1], 0)
        } else {
            ("orders", &[1, 4], 1)
        };
        let t = Table::new(Arc::new(def), &Keyspace::new(""), "s", "t").unwrap();
        of_table(&t, what, some, cover);
    }
    values();
    compression();
}

fn of_table(t: &Table, what: &str, some: &[usize], cover: usize) {
    let (none, packing) = (Arc::new(Dictionaries::default()), Packing::default());
    let (part, all) = (&t.parts[0], rows(t));
    let all: Vec<Vec<Value>> = all
        .iter()
        .map(|r| r.iter().map(OwnedValue::get).collect())
        .collect();
    let mut encoder = Encoder::new();
    let stored: Vec<(Vec<u8>, Vec<u8>)> = all
        .iter()
        .map(|row| {
            let mut key = vec![];
            part.row_key(row, &mut key);
            part.encode(row, &packing, &none, &mut encoder).unwrap();
            (key, encoder.value.clone())
        })
        .collect();
    println!(
        "row bytes of {what}: {:.1}",
        stored.iter().map(|s| s.1.len()).sum::<usize>() as f64 / N as f64
    );
    let (mut key, mut value) = (vec![], vec![]);
    bench(&format!("encode/{what}"), N, || {
        all.iter()
            .map(|row| {
                part.encode(row, &packing, &none, &mut encoder)
                    .map_or(0, |_| encoder.value.len())
            })
            .sum::<usize>()
    });
    bench(&format!("rowkey/{what}"), N, || {
        for row in &all {
            part.row_key(row, &mut key);
        }
        key.len()
    });
    let every: Vec<usize> = (0..t.def.columns.len()).collect();
    let arena = Arena::new(1 << 20);
    for (name, wanted) in [("read", &every[..]), ("read_some", some)] {
        let p = Projection::new(&part.shape, part.rows.len(), wanted, &none);
        let mut out = vec![Value::NULL; p.slots()];
        bench(&format!("{name}/{what}"), N, || {
            let mut sum = 0;
            for (key, val) in &stored {
                p.read(key, val, &NoParts, &arena, &mut out).unwrap();
                sum += std::hint::black_box(&out)[0].n;
            }
            sum
        });
    }
    bench(&format!("entries/{what}"), N, || {
        let mut n = 0;
        for row in &all {
            for ix in &part.indexes {
                ix.shape
                    .encode(&part.shape, &ix.prefix, row, &mut key, &mut value);
                n += key.len() + value.len();
            }
        }
        n
    });
    for (i, ix) in part.indexes.iter().enumerate() {
        let entries: Vec<(Vec<u8>, Vec<u8>)> = all
            .iter()
            .map(|row| {
                let (mut k, mut v) = (vec![], vec![]);
                ix.shape
                    .encode(&part.shape, &ix.prefix, row, &mut k, &mut v);
                (k, v)
            })
            .collect();
        let size = |f: fn(&(Vec<u8>, Vec<u8>)) -> usize| {
            entries.iter().map(f).sum::<usize>() as f64 / N as f64
        };
        println!(
            "entry bytes of {what}.{}: key {:.1} value {:.1}",
            t.def.indexes[i].name,
            size(|e| e.0.len()),
            size(|e| e.1.len())
        );
        if i != cover {
            continue;
        }
        let wanted: Vec<usize> = every.iter().copied().filter(|&c| ix.shape.has(c)).collect();
        let p = EntryProjection::new(&part.shape, &ix.shape, ix.prefix.len(), &wanted).unwrap();
        let mut out = vec![Value::NULL; wanted.len()];
        let mut arena = Arena::new(1 << 20);
        bench(&format!("read_entry/{what}"), N, || {
            arena.reset();
            let mut out = out.clone();
            entries
                .iter()
                .for_each(|(k, v)| p.read(k, v, &arena, &mut out).unwrap());
            std::hint::black_box(&out)[0].n
        });
        out.clear();
        let mut owner = vec![];
        bench(&format!("owner/{what}"), N, || {
            for (k, v) in &entries {
                owner.clear();
                owner.extend_from_slice(&part.rows);
                ix.shape
                    .primary_key(&k[ix.prefix.len()..], v, &mut owner)
                    .unwrap();
            }
            owner.len()
        });
    }
    let def = catalog::encode(&*t.def).unwrap();
    println!("definition bytes of {what}: {}", def.len());
    bench(&format!("definition/{what}"), 1, || {
        let def: catalog::Table = catalog::decode(&def).unwrap();
        Table::new(Arc::new(def), &Keyspace::new(""), "s", "t").unwrap()
    });
    if t.def.id == 7 {
        scan(t, &stored);
    }
}

/// For numbers.
#[derive(Default)]
struct Mixed(u64);

impl Hasher for Mixed {
    fn write(&mut self, _: &[u8]) {}

    fn write_u64(&mut self, n: u64) {
        self.0 = n.wrapping_mul(0x9e3779b97f4a7c15).rotate_left(32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// WHERE k > 20000 AND pad LIKE '%77%' GROUP BY k % 1000 with COUNT(*), SUM(k) and
/// SUM(LENGTH(c)).
fn scan(t: &Table, stored: &[(Vec<u8>, Vec<u8>)]) {
    let none = Arc::new(Dictionaries::default());
    let part = &t.parts[0];
    let p = Projection::new(&part.shape, part.rows.len(), &[1, 2, 3], &none);
    let (finder, arena) = (memchr::memmem::Finder::new("77"), Arena::new(1 << 20));
    let mut groups: HashMap<u64, [u64; 3], BuildHasherDefault<Mixed>> = HashMap::default();
    bench("scan/sysbench", N, || {
        let mut out = [Value::NULL; 3];
        for (key, val) in stored {
            p.read(key, val, &NoParts, &arena, &mut out).unwrap();
            if out[0].as_int() <= 20000 || finder.find(out[2].s).is_none() {
                continue;
            }
            let g = groups.entry(out[0].n % 1000).or_default();
            (g[0], g[1], g[2]) = (
                g[0] + 1,
                g[1].wrapping_add(out[0].n),
                g[2].wrapping_add(out[1].s.len() as u64),
            );
        }
        groups.len()
    });
}

fn values() {
    let (mut r, mut arena) = (Numbers(3), Arena::new(1 << 20));
    let (mut nums, mut times) = (vec![], vec![]);
    for _ in 0..256 {
        let whole = r.next(1000000);
        nums.push(format!("{whole}.{:02}", r.next(100)));
        times.push(time(&mut r));
    }
    let decs: Vec<OwnedValue> = nums
        .iter()
        .map(|s| decimal::parse(s.as_bytes(), &arena).unwrap().to_owned())
        .collect();
    let decs: Vec<Value> = decs.iter().map(OwnedValue::get).collect();
    let ats: Vec<Value> = times
        .iter()
        .map(|s| datetime::parse_datetime(s.as_bytes(), 0).unwrap())
        .collect();
    bench("value/parse_decimal", 256, || {
        nums.iter()
            .map(|s| decimal::parse(s.as_bytes(), &arena).map_or(0, |v| v.n))
            .sum::<u64>()
    });
    bench("value/add_decimal", 255, || {
        decs.windows(2)
            .map(|w| decimal::add(&w[0], &w[1], &arena).n)
            .sum::<u64>()
    });
    bench("value/mul_decimal", 255, || {
        decs.windows(2)
            .map(|w| decimal::multiply(&w[0], &w[1], &arena).n)
            .sum::<u64>()
    });
    bench("value/decimal_text", 256, || {
        arena.reset();
        decs.iter().map(|v| v.text(&arena).len()).sum::<usize>()
    });
    bench("value/parse_datetime", 256, || {
        times
            .iter()
            .map(|s| datetime::parse_datetime(s.as_bytes(), 0).map_or(0, |v| v.n))
            .sum::<u64>()
    });
    bench("value/datetime_text", 256, || {
        arena.reset();
        ats.iter().map(|v| v.text(&arena).len()).sum::<usize>()
    });
}

fn compression() {
    let words: Vec<&str> =
        "customer order status delivered pending address street city country amount price quantity discount total currency shipping method payment card".split(' ').collect();
    let mut r = Numbers(11);
    let docs: Vec<String> = (0..256)
        .map(|_| {
            let word = |r: &mut Numbers| words[r.next(words.len() as u64) as usize];
            let fields = (0..60)
                .map(|_| format!("{:?}: \"{}{}\", ", word(&mut r), word(&mut r), r.next(1000)));
            format!("{{{}}}", fields.collect::<String>())
        })
        .collect();
    let size: usize = docs.iter().map(String::len).sum();
    let dictionary = Definition {
        id: 1,
        name: "d".into(),
        data: catalog::Base64((docs[0].clone() + &docs[1]).into_bytes()),
    };
    let (dictionaries, packing, mut arena) = (
        Dictionaries::new([&dictionary], &Dictionaries::default()),
        Packing::default(),
        Arena::new(1 << 24),
    );
    for method in [Method::Zlib, Method::Lz4, Method::Zstd] {
        for id in [0, 1] {
            let how = Compression {
                method,
                dictionary: id,
            };
            let name = format!(
                "{}{}",
                method as u8,
                if id > 0 { "_dictionary" } else { "" }
            );
            let make = |s: &String| {
                let mut out = vec![];
                assert!(pack(&how, s.as_bytes(), &packing, &dictionaries, &mut out).unwrap());
                out
            };
            let small: Vec<Vec<u8>> = docs.iter().map(make).collect();
            println!(
                "packed bytes with {name}: {:.1} of {:.1}",
                small.iter().map(Vec::len).sum::<usize>() as f64 / 256.0,
                size as f64 / 256.0
            );
            let mut out = vec![];
            bench(&format!("pack/{name}"), 256, || {
                for s in &docs {
                    out.clear();
                    pack(&how, s.as_bytes(), &packing, &dictionaries, &mut out).unwrap();
                }
                out.len()
            });
            bench(&format!("unpack/{name}"), 256, || {
                arena.reset();
                let with = dictionaries.get(id).unwrap();
                small
                    .iter()
                    .zip(&docs)
                    .map(|(s, d)| {
                        unpack(method as u8, s, d.len(), with, &arena)
                            .unwrap()
                            .len()
                    })
                    .sum::<usize>()
            });
        }
    }
}
