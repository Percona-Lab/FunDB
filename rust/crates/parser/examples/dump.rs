//! Prints what the parser makes of a list of statements, as the program in `rust/reference/parser/dump` does.

use std::io::{Read, Write};

use fundb_parser::{Parser, SqlMode};

#[path = "../tests/dump/mod.rs"]
mod dump;

fn main() {
    let mut p = Parser::new();
    let mut sums = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-mode" => {
                p.sql_mode =
                    SqlMode::from_names(&args.next().expect("a mode")).expect("known modes")
            }
            "-maria" => p.maria_db = true,
            "-more" => p.unsupported_syntax = true,
            "-nowindow" => p.window_functions = false,
            "-lax" => p.strict_double = false,
            "-sums" => sums = true,
            _ => panic!("unknown option {a}"),
        }
    }
    let mut text = Vec::new();
    std::io::stdin().read_to_end(&mut text).expect("statements");
    let mut out = std::io::BufWriter::new(std::io::stdout());
    for s in dump::statements(&text) {
        let r = dump::result(&mut p, s);
        if sums {
            writeln!(out, "{:08x}", dump::sum(&r)).expect("output");
        } else {
            out.write_all(&r).expect("output");
        }
    }
}
