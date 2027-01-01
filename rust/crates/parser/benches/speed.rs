//! Time and memory per statement. The Go program in `rust/reference/parser/dump` measures the same with `-memory bench`
//! and `-memory 64`.

use std::hint::black_box;
use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use fundb_parser::Parser;

mod meter;

#[global_allocator]
static COUNTING: meter::Counting = meter::Counting;

const LONG: &str = include_str!("long.sql");

const STATEMENTS: [(&str, &str); 4] = [
    ("point select", "SELECT c FROM sbtest1 WHERE id=5"),
    ("update", "UPDATE sbtest1 SET k=k+1 WHERE id=4711"),
    (
        "insert",
        "INSERT INTO sbtest1 (id, k, c, pad) VALUES (4711, 5023, '68487932199-96439406143-93774651418-41631865787-96406072701-20604855487-25459966574-28203206787-41238978918-19503783441', '22195207048-70116052123-74140395089-76317954521-98694025897')",
    ),
    ("long query", LONG),
];

fn main() {
    let mut what = std::env::args().skip(1).filter(|a| !a.starts_with("--"));
    match what.next().and_then(|n| n.parse().ok()) {
        Some(mb) => long_statement(mb),
        None => statements(),
    }
}

fn statements() {
    let mut p = Parser::new();
    for (name, sql) in STATEMENTS {
        for _ in 0..20_000 {
            black_box(p.parse(sql.as_bytes()).expect("a statement"));
        }
        let (count, bytes) = meter::allocated();
        let start = Instant::now();
        let mut n = 0u32;
        while start.elapsed().as_secs() < 3 {
            for _ in 0..1000 {
                black_box(p.parse(sql.as_bytes()).expect("a statement"));
            }
            n += 1000;
        }
        let time = start.elapsed().as_nanos() as f64 / f64::from(n);
        let (count2, bytes2) = meter::allocated();
        let before = meter::live();
        let kept: Vec<_> = (0..10_000)
            .map(|_| p.parse_one(sql.as_bytes()).expect("a statement"))
            .collect();
        let held = (meter::live() - before) / kept.len() as u64;
        println!(
            "{name:<13} {:5} bytes: {time:7.0} ns, {:4} allocations, {:6} bytes; a kept tree with its text has {held} bytes",
            sql.len(),
            (count2 - count) / u64::from(n),
            (bytes2 - bytes) / u64::from(n)
        );
    }
}

/// An INSERT with many short rows.
fn long_statement(mb: usize) {
    let mut s = b"INSERT INTO sbtest1 (id, k, c) VALUES ".to_vec();
    let mut i = 1;
    while s.len() < mb << 20 {
        if i > 1 {
            s.extend_from_slice(b", ");
        }
        write!(s, "({i}, {}, 'row {i} of a long statement')", i * 7 % 1000).expect("memory");
        i += 1;
    }
    let s: Arc<[u8]> = s.into();
    for shared in [false, true] {
        let mut p = Parser::new();
        meter::reset_peak();
        let (base, resident) = (meter::live(), meter::status("VmRSS"));
        let start = Instant::now();
        let n = if shared {
            p.parse_shared(&s)
        } else {
            p.parse(&s)
        }
        .expect("a statement");
        let time = start.elapsed();
        let f = |x: u64| x as f64 / s.len() as f64;
        println!(
            "INSERT with {} bytes{}: {time:?}, at most {:.1} x the text, resident memory grew by {:.1} x at the peak, the tree holds {:.1} x",
            s.len(),
            if shared { ", text shared" } else { "" },
            f(meter::peak() - base),
            f(meter::status("VmHWM").saturating_sub(resident)),
            f(meter::live() - base)
        );
        let start = Instant::now();
        drop(n);
        println!("  dropped in {:?}", start.elapsed());
    }
}
