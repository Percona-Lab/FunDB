//! Values of `sql_mode`, and the server that the session behaves like.

use crate::error::{error, unsupported};
use fundb_engine::Result;
use fundb_parser::SqlMode;
use fundb_store::catalog::Compat;
use std::collections::BTreeSet;

pub const DEFAULT: &str = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";

const TRADITIONAL: &str = "TRADITIONAL,STRICT_TRANS_TABLES,STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";
const ANSI: &str = "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ONLY_FULL_GROUP_BY,ANSI";

/// The modes in the order in which MySQL lists them.
const NAMES: [&str; 20] = [
    "REAL_AS_FLOAT",
    "PIPES_AS_CONCAT",
    "ANSI_QUOTES",
    "IGNORE_SPACE",
    "ONLY_FULL_GROUP_BY",
    "NO_UNSIGNED_SUBTRACTION",
    "NO_DIR_IN_CREATE",
    "ANSI",
    "NO_AUTO_VALUE_ON_ZERO",
    "NO_BACKSLASH_ESCAPES",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "NO_ZERO_IN_DATE",
    "NO_ZERO_DATE",
    "ALLOW_INVALID_DATES",
    "ERROR_FOR_DIVISION_BY_ZERO",
    "TRADITIONAL",
    "HIGH_NOT_PRECEDENCE",
    "NO_ENGINE_SUBSTITUTION",
    "TIME_TRUNCATE_FRACTIONAL",
];

/// Those that the parser has to know.
const PARSED: [&str; 6] = [
    "REAL_AS_FLOAT",
    "PIPES_AS_CONCAT",
    "ANSI_QUOTES",
    "IGNORE_SPACE",
    "NO_BACKSLASH_ESCAPES",
    "HIGH_NOT_PRECEDENCE",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modes {
    pub text: String,
    pub strict: bool,
    pub full_group_by: bool,
    pub no_zero_date: bool,
    pub no_zero_in_date: bool,
    pub invalid_dates: bool,
    /// ERROR_FOR_DIVISION_BY_ZERO
    pub division_error: bool,
    /// NO_AUTO_VALUE_ON_ZERO
    pub zero_id: bool,
    /// NO_UNSIGNED_SUBTRACTION
    pub signed: bool,
    /// TIME_TRUNCATE_FRACTIONAL
    pub truncate: bool,
    pub ansi_quotes: bool,
    /// NO_BACKSLASH_ESCAPES
    pub no_escapes: bool,
    /// For the parser.
    pub flags: SqlMode,
    /// A bit for each mode, in the order of `NAMES`, and behind them the number of `compat`.
    /// It is part of the keys of plans.
    pub bits: u32,
    pub compat: Compat,
}

impl Modes {
    /// How they change the way the digest of a statement is made.
    pub fn reading(&self) -> crate::stats::Reading {
        crate::stats::Reading {
            ansi_quotes: self.ansi_quotes,
            no_escapes: self.no_escapes,
        }
    }

    pub fn parse(text: &str) -> Result<Modes> {
        let text = if text.eq_ignore_ascii_case("DEFAULT") {
            DEFAULT.into()
        } else {
            text.to_ascii_uppercase().replace(' ', "")
        };
        let mut set = BTreeSet::new();
        for name in text.split(',').filter(|n| !n.is_empty()) {
            match name {
                "TRADITIONAL" => set.extend(TRADITIONAL.split(',')),
                "ANSI" => set.extend(ANSI.split(',')),
                "PAD_CHAR_TO_FULL_LENGTH" => {
                    return Err(unsupported(format!("the SQL mode {name}")));
                }
                _ if NAMES.contains(&name) => {
                    set.insert(name);
                }
                _ => return Err(wrong_value("sql_mode", name)),
            }
        }
        let has = |n: &str| set.contains(n);
        let names: Vec<&str> = NAMES.into_iter().filter(|n| has(n)).collect();
        let parsed: Vec<&str> = names
            .iter()
            .copied()
            .filter(|n| PARSED.contains(n))
            .collect();
        let on = NAMES.iter().enumerate().filter(|(_, n)| has(n));
        Ok(Modes {
            compat: Compat::default(),
            bits: on.fold(0, |bits, (i, _)| bits | 1 << i),
            text: names.join(","),
            strict: has("STRICT_TRANS_TABLES") || has("STRICT_ALL_TABLES"),
            full_group_by: has("ONLY_FULL_GROUP_BY"),
            no_zero_date: has("NO_ZERO_DATE"),
            no_zero_in_date: has("NO_ZERO_IN_DATE"),
            invalid_dates: has("ALLOW_INVALID_DATES"),
            division_error: has("ERROR_FOR_DIVISION_BY_ZERO"),
            zero_id: has("NO_AUTO_VALUE_ON_ZERO"),
            signed: has("NO_UNSIGNED_SUBTRACTION"),
            truncate: has("TIME_TRUNCATE_FRACTIONAL"),
            ansi_quotes: has("ANSI_QUOTES"),
            no_escapes: has("NO_BACKSLASH_ESCAPES"),
            flags: SqlMode::from_names(&parsed.join(",")).unwrap_or_default(),
        })
    }

    /// The same modes for a session that behaves like this server.
    pub fn of(self, compat: Compat) -> Modes {
        let modes = self.bits & ((1 << NAMES.len()) - 1);
        Modes {
            bits: modes | (compat as u32) << NAMES.len(),
            compat,
            ..self
        }
    }

    pub fn is_maria(&self) -> bool {
        self.compat == Compat::MariaDb
    }
}

/// The names of the modes that a number stands for.
pub fn names_of(n: u64) -> String {
    const PLACES: [(u32, &str); 21] = [
        (0, "REAL_AS_FLOAT"),
        (1, "PIPES_AS_CONCAT"),
        (2, "ANSI_QUOTES"),
        (3, "IGNORE_SPACE"),
        (5, "ONLY_FULL_GROUP_BY"),
        (6, "NO_UNSIGNED_SUBTRACTION"),
        (7, "NO_DIR_IN_CREATE"),
        (18, "ANSI"),
        (19, "NO_AUTO_VALUE_ON_ZERO"),
        (20, "NO_BACKSLASH_ESCAPES"),
        (21, "STRICT_TRANS_TABLES"),
        (22, "STRICT_ALL_TABLES"),
        (23, "NO_ZERO_IN_DATE"),
        (24, "NO_ZERO_DATE"),
        (25, "ALLOW_INVALID_DATES"),
        (26, "ERROR_FOR_DIVISION_BY_ZERO"),
        (27, "TRADITIONAL"),
        (29, "HIGH_NOT_PRECEDENCE"),
        (30, "NO_ENGINE_SUBSTITUTION"),
        (31, "PAD_CHAR_TO_FULL_LENGTH"),
        (32, "TIME_TRUNCATE_FRACTIONAL"),
    ];
    let set = PLACES.iter().filter(|(bit, _)| n >> bit & 1 == 1);
    set.map(|(_, name)| *name).collect::<Vec<_>>().join(",")
}

pub fn wrong_value(variable: &str, value: &str) -> fundb_engine::Error {
    error(
        1231,
        format!("Variable '{variable}' can't be set to the value of '{value}'"),
    )
}
