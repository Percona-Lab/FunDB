//! The functions of MySQL.
//!
//! A new one is a Rust function of the type `fundb_engine::Function` and an entry in the table
//! of its module. The entry tells how many arguments it takes and which type it returns.

mod aes;
mod clock;
mod code;
mod control;
mod date;
mod encode;
mod interval;
mod json;
mod maria;
mod maria_json;
mod node;
mod number;
mod pattern;
mod regexp;
mod schema;
mod text;
mod value;
mod words;

pub use aes::BLOCK_MODES;
pub use clock::{
    at_start, get_format, limit_in_utc, local, local_value, to_session, to_utc, zone_named,
};
pub use date::format_time;
pub use encode::{as_bits, integer};
pub use interval::text_of_time;
pub use interval::{add_interval, difference, extract};
pub use json::{
    Json, Member, closed, from_bytes, made as made_json, no_json, parse_path, to_json,
    written as written_json,
};
pub use maria_json::{
    Member as MariaMember, cast as maria_cast, enclosed, member, message as maria_message,
    scalar_text,
};
pub use node::{Id, Reader, Tree, parse_path as maria_path};
pub use number::{
    arithmetic, bit_and, bit_not, bit_or, bit_xor, bytes_and, bytes_or, bytes_shifted, bytes_xor,
    integer_divide, negated, round_to, shift_left, shift_right,
};
pub use pattern::Pattern;
pub use regexp::matching;
pub use text::trimmed;
pub use value::{Otherwise, clauses};
pub use words::using;

use crate::error::wrong_arguments;
use crate::expr::{Build, Expr, Turns};
use crate::types::{Type, mixed};
use fundb_engine::{Function, Result};
use fundb_store::Kind;
use fundb_store::catalog::ColumnType;

/// What a function returns. Except for `Special`, it is NULL if an argument is NULL.
#[derive(Clone, Copy)]
pub enum Returns {
    /// Text made of the arguments: with their collation, bytes if one is bytes.
    Text,
    /// The same, but it can be NULL.
    TextOrNull,
    /// Text of letters and digits with up to so many characters, or as `length_of` has it if 0.
    Ascii(u32),
    /// An integer that is NULL only if an argument is.
    Count,
    /// 1 or 0.
    Truth,
    /// A value of this type that may be NULL.
    Maybe(Type),
    /// A value that reads the session or the clock.
    Session(Type),
    /// It makes the expression itself, and the function is not used.
    Special(fn(&mut Build, Vec<Expr>) -> Result<Expr>),
}

pub struct Entry {
    pub name: &'static str,
    /// The least and the largest number of arguments.
    pub low: usize,
    pub high: usize,
    pub returns: Returns,
    pub f: Function,
}

pub const MANY: usize = usize::MAX;

const fn entry(
    name: &'static str,
    low: usize,
    high: usize,
    returns: Returns,
    f: Function,
) -> Entry {
    Entry {
        name,
        low,
        high,
        returns,
        f,
    }
}

/// An entry that makes the expression itself.
const fn special(
    name: &'static str,
    low: usize,
    high: usize,
    build: fn(&mut Build, Vec<Expr>) -> Result<Expr>,
) -> Entry {
    entry(name, low, high, Returns::Special(build), crate::expr::same)
}

/// Other names.
const ALIASES: [(&str, &str); 16] = [
    ("sha", "sha1"),
    ("atan2", "atan"),
    ("lcase", "lower"),
    ("ucase", "upper"),
    ("substr", "substring"),
    ("mid", "substring"),
    ("day", "dayofmonth"),
    ("position", "locate"),
    ("octet_length", "length"),
    ("character_length", "char_length"),
    ("power", "pow"),
    ("ceiling", "ceil"),
    ("schema", "database"),
    ("session_user", "user"),
    ("system_user", "user"),
    ("current_timestamp", "now"),
];

/// Functions that are not there yet, in lower case. Other names do not exist.
const NOT_YET: &[&str] = &[
    "cast",
    "cast_as_inet4",
    "cast_as_inet6",
    "cast_as_uuid",
    "distance",
    "from_vector",
    "get_lock",
    "grouping",
    "gtid_subset",
    "gtid_subtract",
    "is_free_lock",
    "is_used_lock",
    "js_clear_console_log",
    "js_clear_last_error",
    "js_get_console_log",
    "js_get_console_log_json",
    "js_get_last_error",
    "js_get_last_error_info",
    "js_get_memory_usage_json",
    "mle_session_reset",
    "mle_session_state",
    "mle_set_session_state",
    "release_all_locks",
    "release_lock",
    "string_to_vector",
    "to_vector",
    "vec_distance",
    "vec_distance_cosine",
    "vec_distance_euclidean",
    "vec_fromtext",
    "vec_totext",
    "vector_dim",
    "vector_distance",
    "vector_to_string",
    "wait_for_executed_gtid_set",
];

/// What the names of functions for geometry, AES and JSON begin with.
const FAMILIES: [&str; 8] = [
    "st_",
    "mbr",
    "point",
    "linestring",
    "polygon",
    "multi",
    "geom",
    "json_",
];

/// Whether MySQL or FunDB in Go has a function of this name.
pub fn is_known(name: &str) -> bool {
    let begins = |p: &&str| name.starts_with(p);
    NOT_YET.contains(&name) || FAMILIES.iter().any(begins) || find(name).is_some()
}

/// Finds a function by its name in lower case. MariaDB has its own functions of documents.
pub fn find_in(name: &str, maria: bool) -> Option<&'static Entry> {
    let own = maria_json::TABLE.iter().find(|f| maria && f.name == name);
    own.or_else(|| find(name))
}

/// Finds a function by its name in lower case.
pub fn find(name: &str) -> Option<&'static Entry> {
    let name = ALIASES
        .iter()
        .find(|a| a.0 == name)
        .map_or(name, |alias| alias.1);
    let mut all = [
        text::TABLE,
        number::TABLE,
        date::TABLE,
        clock::TABLE,
        maria::TABLE,
        control::TABLE,
        code::TABLE,
        regexp::TABLE,
        words::TABLE,
        encode::TABLE,
        aes::TABLE,
        json::TABLE,
        schema::TABLE,
    ]
    .into_iter()
    .flatten();
    all.find(|f| f.name == name)
}

/// The type of text that is made of other values.
pub fn text_of(args: &[Expr]) -> Type {
    let mut t = Type::of(Kind::String);
    for a in args {
        if a.t.kind == Kind::Bytes {
            return Type::of(Kind::Bytes);
        }
        (t.collation, t.firm, _) = mixed(&t, &a.t);
    }
    t
}

/// Calls a function of the table. `shown` is its name as the statement has it.
fn year_as_text(b: &Build, e: Expr) -> Expr {
    if e.t.is_year() { b.as_text(e) } else { e }
}

/// How many digits the result of a function has at most, if it is known.
fn digits_of(name: &str) -> u32 {
    match name {
        "length"
        | "char_length"
        | "bit_length"
        | "locate"
        | "find_in_set"
        | "field"
        | "crc32"
        | "uncompressed_length" => 10,
        "time_to_sec" | "coercibility" => 9,
        "datediff" => 8,
        "to_days" => 7,
        "yearweek" => 6,
        "ascii" | "hour" | "dayofyear" => 3,
        "month" | "dayofmonth" | "week" | "weekofyear" | "minute" | "second" => 2,
        "dayofweek" | "weekday" | "quarter" | "strcmp" | "interval" => 1,
        _ => 0,
    }
}

pub fn call(b: &mut Build, f: &Entry, shown: &str, args: Vec<Expr>) -> Result<Expr> {
    let mut e = called(b, f, shown, args)?;
    if e.t.is_integer() && e.t.length == 0 && e.t.width.is_none() {
        e.t.length = digits_of(f.name);
    }
    Ok(e)
}

fn called(b: &mut Build, f: &Entry, shown: &str, args: Vec<Expr>) -> Result<Expr> {
    if args.len() < f.low || args.len() > f.high {
        return Err(wrong_arguments(shown));
    }
    let all = args.iter().all(|a| a.t.not_null);
    let is_in = |t: &[Entry]| t.iter().any(|e| std::ptr::eq(e, f));
    let in_numbers = is_in(number::TABLE);
    let of_json = [json::TABLE, schema::TABLE, maria_json::TABLE]
        .into_iter()
        .any(is_in);
    let of_value = [
        "charset",
        "collation",
        "coercibility",
        "weight_string",
        "format",
        "hex",
    ];
    let as_is = in_numbers
        || of_value.contains(&f.name)
        || [date::TABLE, clock::TABLE, control::TABLE]
            .into_iter()
            .any(is_in);
    let whole = whole_arguments(f.name);
    let args = args.into_iter().enumerate();
    let args: Vec<Expr> = args
        .map(|(i, a)| match () {
            _ if of_json || f.name == "coercibility" => a,
            _ if whole.contains(&i) => b.as_whole(a),
            _ if matches!(f.name, "hex" | "bit_count") => b.in_range(match a.t.is_number() {
                true => b.chosen(a, Kind::Uint, &encode::as_bits),
                false => a,
            }),
            _ if in_numbers && matches!(f.returns, Returns::Maybe(_)) => b.as_number(a, false),
            _ if in_numbers && !matches!(f.name, "greatest" | "least") => b.counted(a),
            _ if a.t.kind == Kind::Json && is_in(date::TABLE) => b.from_json(a, ColumnType::Date),
            _ if a.t.kind == Kind::Json && is_in(clock::TABLE) => {
                b.from_json(a, ColumnType::Datetime)
            }
            _ if as_is => a,
            _ if a.t.kind == Kind::Json => b.as_text(a),
            _ => year_as_text(b, a),
        })
        .collect();
    let t = match f.returns {
        Returns::Special(build) => {
            let e = build(b, args)?;
            return Ok(match turns_of(f.name) {
                Turns::InOrder => e, // or as `build` has it
                turns => e.turned(turns),
            });
        }
        Returns::Text | Returns::TextOrNull => {
            let mut t = text_of(&args);
            t.length = length_of(f.name, &args);
            t.not_null = all && matches!(f.returns, Returns::Text);
            if !args.iter().any(|a| a.t.compares_as_text()) && t.kind == Kind::String {
                t.collation = b.text;
            }
            t
        }
        Returns::Ascii(length) => Type {
            length: if length > 0 {
                length
            } else {
                length_of(f.name, &args)
            },
            collation: b.text,
            ..Type::of(Kind::String)
        },
        Returns::Count => Type {
            not_null: all,
            ..Type::of(Kind::Int)
        },
        Returns::Truth => Type {
            not_null: all,
            ..Type::TRUTH
        },
        Returns::Maybe(mut t) => {
            if f.name == "year" {
                t.width = Some(ColumnType::Year);
            }
            if t.kind == Kind::String {
                t.collation = b.text;
            }
            t
        }
        Returns::Session(mut t) => {
            if t.kind == Kind::String {
                t.collation = b.text;
            }
            return Ok(b.session(t, f.f, args, 0));
        }
    };
    let turns = turns_of(f.name);
    // A TIME is one of today for most functions of dates.
    if is_in(date::TABLE) {
        return Ok(clock::timed(b, t, f.f, args).turned(turns));
    }
    Ok(b.strict(t, f.f, args).turned(turns))
}

/// The arguments of a function that are whole numbers.
fn whole_arguments(name: &str) -> &'static [usize] {
    match name {
        "left" | "right" | "repeat" | "lpad" | "rpad" => &[1],
        "substring" | "insert_func" => &[1, 2],
        "substring_index" | "locate" => &[2],
        "export_set" => &[4],
        "space" | "elt" | "benchmark" | "random_bytes" | "rand" => &[0],
        "regexp_substr" => &[2, 3],
        "regexp_instr" => &[2, 3, 4],
        "regexp_replace" => &[3, 4],
        _ => &[],
    }
}

/// In which order MySQL computes the arguments of a function.
fn turns_of(name: &str) -> Turns {
    match name {
        "datediff" => Turns::All,
        "makedate" | "format" => Turns::First(&[1, 0]),
        "convert_tz" => Turns::First(&[1, 2, 0]),
        "lpad" | "rpad" | "substring_index" => Turns::First(&[0, 2, 1]),
        _ => Turns::InOrder,
    }
}

/// How long a text made by a function may be, as MySQL tells it.
fn length_of(name: &str, args: &[Expr]) -> u32 {
    let number = |i: usize| {
        let v = args.get(i)?.known()?;
        v.is_integer()
            .then(|| v.as_int().clamp(0, i32::MAX as i64) as u32)
    };
    let first = args.first().map_or(0, |a| a.t.chars());
    let least = |n: Option<u32>| n.map_or(first, |n| first.min(n));
    match name {
        "left" | "right" => least(number(1)),
        "substring" => {
            let from = number(1).filter(|&n| n > 0).unwrap_or(1);
            let rest = (first + 1).saturating_sub(from);
            number(2).map_or(rest, |n| rest.min(n))
        }
        "repeat" => number(1).map_or(1 << 16, |n| first.saturating_mul(n).min(i32::MAX as u32)),
        "lpad" | "rpad" => number(1).unwrap_or(1 << 16),
        "hex" => match args.first() {
            Some(a) if a.t.is_number() => 16,
            // A character has up to 4 bytes.
            Some(a) if a.t.compares_as_text() => first.saturating_mul(8),
            _ => first.saturating_mul(2),
        },
        "substring_index" | "trim" | "ltrim" | "rtrim" => first,
        _ => args.iter().fold(0, |n, a| n.saturating_add(a.t.chars())),
    }
}
