//! Collations beside Go, see `rust/reference/collate/bench_test.go`.

mod meter;

use fundb_collate::*;
use meter::{Numbers, bench};

const NAMES: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -_.";

fn main() {
    let mut r = Numbers(1);
    let names = r.texts(256, NAMES, 12);
    let accents = r.texts(256, "aáàâäãåæéèêëçñöøßÿÀÉsSbcdefgh", 12);
    let han = r.texts(256, "日本語漢字東京都大阪市名古屋", 12);
    let long: Vec<Vec<u8>> = (0..256).map(|_| r.digits(119)).collect();
    let mut key = Vec::with_capacity(4096);
    for (what, texts) in [
        ("names", &names),
        ("accents", &accents),
        ("han", &han),
        ("sysbench", &long),
    ] {
        for c in [Collation::IgnoreCase, Collation::CaseSensitive] {
            bench(&format!("sortkey/{what}/{}", c as u8), 256, || {
                for s in texts {
                    key.clear();
                    append_sort_key(&mut key, s, c);
                }
                key.len()
            });
            bench(&format!("compare/{what}/{}", c as u8), 256, || {
                texts
                    .iter()
                    .zip(&texts[1..])
                    .filter(|(a, b)| compare(a, b, c).is_lt())
                    .count()
            });
            bench(&format!("equal/{what}/{}", c as u8), 256, || {
                texts.iter().filter(|s| equal(s, &texts[0], c)).count()
            });
            let other: Vec<Vec<u8>> = texts
                .iter()
                .map(|s| {
                    if c == Collation::IgnoreCase {
                        s.to_ascii_uppercase()
                    } else {
                        s.clone()
                    }
                })
                .collect();
            bench(&format!("same/{what}/{}", c as u8), 256, || {
                texts
                    .iter()
                    .zip(&other)
                    .filter(|(a, b)| compare(a, b, c).is_eq())
                    .count()
            });
        }
    }
    for (what, pattern) in [
        ("contains", "%77-1%"),
        ("begins", "77%"),
        ("middle", "1%2_3%4"),
    ] {
        let like = Like::new(pattern.as_bytes(), '\\', Collation::IgnoreCase);
        bench(&format!("like/{what}"), 256, || {
            long.iter().filter(|s| like.matches(s)).count()
        });
    }
    let size: [usize; 2] = [&names, &long].map(|l| {
        l.iter()
            .map(|s| {
                let mut k = vec![];
                append_sort_key(&mut k, s, Collation::CaseSensitive);
                k.len()
            })
            .sum()
    });
    println!(
        "bytes of sort keys with case: names {}, sysbench {}",
        size[0] as f64 / 256.0,
        size[1] as f64 / 256.0
    );
}
