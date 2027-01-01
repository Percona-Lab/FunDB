//! Compares with TiDB's parser. The statements come from the tests of TiDB's parser and of FunDB. For each there is a checksum
//! of what the Go program in `rust/reference/parser/dump` prints: syntax trees, warnings, error, two ways to write the
//! statement and its normal forms.

use fundb_parser::{Parser, SqlMode};

mod dump;

const MODES: &str = "ANSI_QUOTES,PIPES_AS_CONCAT,NO_BACKSLASH_ESCAPES,IGNORE_SPACE,HIGH_NOT_PRECEDENCE,REAL_AS_FLOAT";

fn parsers() -> [Parser; 4] {
    let mut p = [Parser::new(), Parser::new(), Parser::new(), Parser::new()];
    p[1].sql_mode = SqlMode::from_names(MODES).expect("known modes");
    p[2].maria_db = true;
    p[2].unsupported_syntax = true;
    p[2].strict_double = false;
    p[3].maria_db = true;
    p[3].window_functions = false;
    p
}

/// Where the result may be different, see README.md of the Go program.
fn known(sql: &[u8], maria: bool) -> bool {
    let s = String::from_utf8_lossy(sql).to_uppercase();
    // An argument of TABLESAMPLE that is not a number, the positions in {x 'text'}, and the options of
    // functions of JSON, which Go reads before the parser.
    let other = [
        "TABLESAMPLE",
        "{",
        "JSON_TABLE",
        "JSON_VALUE",
        "IS JSON",
        "IS NOT JSON",
    ];
    // MariaDB has other types, operators and clauses.
    let missing = [
        "AS JSON",
        "->",
        "MEMBER OF",
        "JSON_ARRAYAGG",
        "GROUP_CONCAT",
    ];
    other.iter().any(|o| s.contains(o)) || maria && missing.iter().any(|o| s.contains(o))
}

/// Gives the number of differences of a kind that is known.
fn agree(text: &[u8], sums: [&str; 4]) -> [usize; 4] {
    let all = dump::statements(text);
    let mut out = [0; 4];
    for (i, (mut p, sums)) in parsers().into_iter().zip(sums).enumerate() {
        assert_eq!(sums.lines().count(), all.len());
        for (s, want) in all.iter().zip(sums.lines()) {
            let r = dump::result(&mut p, s);
            if format!("{:08x}", dump::sum(&r)) != want {
                assert!(
                    known(s, i >= 2),
                    "mode {i}, not as in Go:\n{}",
                    String::from_utf8_lossy(&r)
                );
                out[i] += 1;
            }
        }
    }
    out
}

macro_rules! sums {
    ($name:literal) => {
        [
            include_str!(concat!("../testdata/", $name, ".default.sums")),
            include_str!(concat!("../testdata/", $name, ".ansi.sums")),
            include_str!(concat!("../testdata/", $name, ".maria.sums")),
            include_str!(concat!("../testdata/", $name, ".nowindow.sums")),
        ]
    };
}

#[test]
fn tidb() {
    let n = agree(include_bytes!("../testdata/tidb.sql"), sums!("tidb"));
    assert!(n.iter().all(|n| *n < 30), "{n:?}");
}

#[test]
fn fundb() {
    assert_eq!(
        agree(include_bytes!("../testdata/fundb.sql"), sums!("fundb")),
        [156, 156, 254, 254] // JSON_TABLE and the like
    );
}
