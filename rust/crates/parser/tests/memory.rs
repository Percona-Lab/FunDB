//! Memory has limits: deep statements give an error, long ones need a small multiple of their text, and nothing stays behind.

use std::sync::Arc;

use fundb_parser::{NodeRef, Parser, RestoreCtx, RestoreFlags, SqlMode, digest};

#[path = "../benches/meter/mod.rs"]
mod meter;

#[path = "dump/mod.rs"]
#[allow(dead_code)]
mod dump;

#[global_allocator]
static COUNTING: meter::Counting = meter::Counting;

/// The error for a text, or nothing. All that is made must be dropped without using much stack.
fn error(sql: &str) -> Option<String> {
    Parser::new()
        .parse(sql.as_bytes())
        .err()
        .map(|e| e.to_string())
}

fn walk(n: NodeRef<'_>) -> usize {
    let mut all = 1;
    n.children(&mut |x| all += fundb_parser::deep(|| walk(x)));
    all
}

/// One test, as the numbers are for the whole program.
#[test]
fn memory() {
    // The parser itself needs little stack.
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(all)
        .expect("a thread")
        .join()
        .expect("no panic");
}

fn all() {
    nesting();
    kept();
    long();
    rounds();
}

fn nesting() {
    let too_deep = "[parser:1064]AST nesting depth exceeds maximum 10064 ";
    let parentheses = "[parser:1064]parentheses nesting depth exceeds maximum 10000 ";
    for n in [100, 3000, 9000, 20_000, 200_000] {
        // Parentheses, operators that lean to the left and to the right, functions, subqueries, CASE and joins.
        let s = [
            format!("SELECT {}1{}", "(".repeat(n), ")".repeat(n)),
            format!("SELECT 1{}", "+1".repeat(n)),
            format!("SELECT {}1", "NOT ".repeat(n)),
            format!("SELECT {}1", "- ".repeat(n)),
            format!("SELECT {}1{}", "ABS(".repeat(n), ")".repeat(n)),
            format!("SELECT {}1{}", "(SELECT ".repeat(n), ")".repeat(n)),
            format!(
                "SELECT {}1{}",
                "CASE WHEN ".repeat(n),
                " THEN 1 END".repeat(n)
            ),
            format!("SELECT 1 FROM t{}", " JOIN t".repeat(n)),
            format!("SELECT 1 WHERE a{}", " AND a".repeat(n)),
        ];
        for s in s {
            let what = &s[..s.len().min(30)];
            match error(&s) {
                None => {
                    assert!(n < 10_000, "{what} {n} is accepted");
                    let tree = Parser::new()
                        .parse_one(s.as_bytes())
                        .expect("accepted before");
                    let copy = tree.clone();
                    assert!(copy == tree);
                    assert!(walk(NodeRef::from(&tree)) > n);
                    let mut c = RestoreCtx::new(RestoreFlags::DEFAULT);
                    tree.restore(&mut c).expect("SQL");
                    assert!(c.out.len() > n);
                }
                Some(e) => {
                    assert!(n >= 3000, "{what} {n}: {e}");
                    assert!(
                        e.starts_with(too_deep.trim_end()) || e.starts_with(parentheses.trim_end()),
                        "{what} {n}: {e}"
                    );
                }
            }
            digest::normalize_digest(s.as_bytes());
        }
        // Errors in the middle of something deep, and hints.
        assert!(error(&format!("SELECT {}1 FROM", "(".repeat(n))).is_some());
        assert!(
            error(&format!(
                "SELECT /*+ LEADING({}t{}) */ 1",
                "(".repeat(n),
                ")".repeat(n)
            ))
            .is_none()
        );
    }
    // A long expression stops early and does not take memory for all of it.
    let s = format!("SELECT 1{}", "+1".repeat(2_000_000));
    meter::reset_peak();
    let before = meter::live();
    assert!(error(&s).is_some());
    let peak = meter::peak() - before;
    assert!(peak < 30 << 20, "{peak} bytes for a text of {}", s.len());
}

/// A tree keeps only what it needs.
fn kept() {
    let held = |sql: &[u8], shared: bool| {
        let text: Arc<[u8]> = sql.into();
        let mut p = Parser::new();
        // The parser keeps its small stacks.
        drop(p.parse(&text));
        let before = meter::live();
        let mut s = if shared {
            p.parse_shared(&text)
        } else {
            p.parse(&text)
        }
        .expect("statements");
        let one = s.pop();
        drop(s);
        let n = meter::live() - before;
        drop(one);
        assert_eq!(meter::live(), before, "nothing stays");
        n
    };
    let small = held(b"SELECT c FROM sbtest1 WHERE id=5", false);
    assert!(small < 1500, "{small}");
    // The last of many statements, one that is long, does not hold the text of the others.
    let mut many = b"INSERT INTO t VALUES (1, 'some text');".repeat(20_000);
    many.extend_from_slice(b"SELECT c FROM sbtest1 WHERE id=5");
    assert!(held(&many, false) < 2000);
    assert!(held(&many, true) < 2000);
}

/// An INSERT of 16 MB. With 64 MB it is the same, see benches/speed.rs.
fn long() {
    let mut s = String::from("INSERT INTO sbtest1 (id, k, c) VALUES (0, 0, 'x')");
    for i in 0.. {
        if s.len() > 16 << 20 {
            break;
        }
        s.push_str(&format!(
            ", ({i}, {}, 'row {i} of a long statement')",
            i * 7 % 1000
        ));
    }
    let mut p = Parser::new();
    meter::reset_peak();
    let before = meter::live();
    let tree = p.parse_one(s.as_bytes()).expect("a statement");
    let (peak, held) = (meter::peak() - before, meter::live() - before);
    let size = s.len() as u64;
    assert!(peak < 7 * size, "{peak} bytes for a text of {size}");
    assert!(held < 7 * size, "{held} bytes for a text of {size}");
    drop(tree);
    assert!(
        meter::live() - before < 64 << 10,
        "the parser keeps {} bytes",
        meter::live() - before
    );
}

/// The same work again and again: live memory stays the same.
fn rounds() {
    let text = include_bytes!("../testdata/tidb.sql");
    let all: Vec<&[u8]> = dump::statements(text);
    let mut p = Parser::new();
    let mut round = || {
        for (i, s) in all.iter().enumerate() {
            p.sql_mode = if i % 2 == 0 {
                SqlMode::DEFAULT
            } else {
                SqlMode(0)
            };
            if let Ok(trees) = p.parse(s) {
                for t in &trees {
                    let _ = t.restore(&mut RestoreCtx::new(RestoreFlags::DEFAULT));
                }
            }
            digest::normalize_digest(s);
        }
        drop(p.parse(b"SELECT 1"));
        meter::live()
    };
    let first = round();
    for _ in 0..5 {
        assert_eq!(round(), first, "live memory changes from round to round");
    }
}
