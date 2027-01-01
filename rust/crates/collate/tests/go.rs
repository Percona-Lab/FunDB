//! Compares with what the Go version says, see `rust/reference`.
//!
//! `FUNDB_VECTORS` names a directory with more vectors than those in `testdata`.

use fundb_collate::*;
use std::cmp::Ordering;

fn records(name: &str) -> Vec<Vec<Vec<u8>>> {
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
    out
}

fn int(b: &[u8]) -> i64 {
    i64::from_le_bytes(b.try_into().unwrap())
}

fn collation(b: &[u8]) -> Collation {
    Collation::from_number(int(b) as u8).unwrap()
}

fn key(s: &[u8], c: Collation) -> Vec<u8> {
    let mut out = vec![];
    append_sort_key(&mut out, s, c);
    out
}

#[test]
fn compares_and_sorts_like_go() {
    for r in records("compare") {
        let (c, a, b) = (collation(&r[0]), &r[1], &r[2]);
        let want = int(&r[3]).cmp(&0);
        let what = || {
            format!(
                "{c:?} {:?} {:?}",
                String::from_utf8_lossy(a),
                String::from_utf8_lossy(b)
            )
        };
        assert_eq!(compare(a, b, c), want, "{}", what());
        assert_eq!(compare(b, a, c), want.reverse(), "{}", what());
        assert_eq!(equal(a, b, c), want == Ordering::Equal, "{}", what());
        assert_eq!(key(a, c).cmp(&key(b, c)), want, "sort keys of {}", what());
        let prefix = |s: &[u8]| {
            let mut out = vec![];
            append_sort_key_prefix(&mut out, s, c, int(&r[4]) as usize);
            out
        };
        assert_eq!(
            prefix(a).cmp(&prefix(b)),
            int(&r[5]).cmp(&0),
            "the first {} of {}",
            int(&r[4]),
            what()
        );
    }
}

/// Every weight has to be one that sort keys can have.
#[test]
fn characters_have_the_weights_of_go() {
    use Collation::*;
    let mut all: [Vec<(Vec<u8>, Vec<u8>)>; 3] = Default::default();
    for r in records("characters") {
        for (i, c) in [CaseSensitive, IgnoreCaseOnly, IgnoreCase]
            .into_iter()
            .enumerate()
        {
            all[i].push((r[i + 1].clone(), key(&r[0], c)));
        }
    }
    // No weight is missing, as the keys would not tell.
    for (i, list) in all.iter_mut().enumerate() {
        list.sort();
        for w in list.windows(2) {
            assert_eq!(w[0].0 == w[1].0, w[0].1 == w[1].1, "{i} {w:x?}");
            assert!(w[0].1 <= w[1].1, "{i} {w:x?}");
        }
    }
}

#[test]
fn text_follows_from_sort_keys() {
    for c in [Collation::IgnoreCase, Collation::IgnoreCasePad] {
        for i in 0..=255u8 {
            for s in [vec![i], vec![b'x', i, b'y'], vec![b'a', i]] {
                let k = key(&s, c);
                let mut back = vec![0; k.len()];
                let ok = text_of_sort_key(&mut back, &k);
                match folds_to_sort_key(&s, c) {
                    Folding::Same => assert!(ok && back == s, "{s:?}"),
                    Folding::Small => {
                        assert!(ok && back != s && back == s.to_ascii_lowercase(), "{s:?}")
                    }
                    Folding::Other => assert!(!ok || back != s, "{s:?}"),
                }
            }
        }
    }
}

#[test]
fn like_matches_as_in_go() {
    let mut yes = 0;
    for r in records("like") {
        let escape = char::from_u32(int(&r[2]) as u32).unwrap();
        let (c, want) = (collation(&r[0]), r[4][0] == 1);
        yes += want as usize;
        let what = || {
            format!(
                "{c:?} {:?} LIKE {:?} ESCAPE {escape:?}",
                String::from_utf8_lossy(&r[3]),
                String::from_utf8_lossy(&r[1])
            )
        };
        assert_eq!(
            Like::new(&r[1], escape, c).matches(&r[3]),
            want,
            "{}",
            what()
        );
    }
    println!("{yes} matches");
}

#[test]
fn many_wildcards_take_no_time() {
    let text = [b'a'; 3000];
    for (pieces, want) in [(31, true), (32, false)] {
        let p = "%a".repeat(pieces);
        assert_eq!(
            Like::new(p.as_bytes(), '\\', Collation::IgnoreCase).matches(&text),
            want
        );
        assert!(!Like::new((p + "b").as_bytes(), '\\', Collation::IgnoreCase).matches(&text));
    }
}

#[test]
fn case_changes_like_in_go() {
    for r in records("case") {
        let (mut low, mut up) = (vec![], vec![]);
        append_lower(&mut low, &r[0]);
        append_upper(&mut up, &r[0]);
        assert_eq!(
            (low, up),
            (r[1].clone(), r[2].clone()),
            "{:?}",
            String::from_utf8_lossy(&r[0])
        );
    }
}
