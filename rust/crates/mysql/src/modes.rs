//! Values of `sql_mode`, and the server that the session behaves like.

use crate::error::{error, unsupported};
use fundb_engine::Result;
use fundb_parser::SqlMode;
use fundb_store::catalog::Compat;
use fundb_store::{Value, datetime};

pub const DEFAULT: &str = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";

/// The default in MariaDB.
pub const MARIA: &str =
    "STRICT_TRANS_TABLES,ERROR_FOR_DIVISION_BY_ZERO,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION";

/// The modes by their bits in MySQL, which also is the order in which they are listed. Those that
/// have only a number are unknown.
const MYSQL: &str = "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,NOT_USED,\
    ONLY_FULL_GROUP_BY,NO_UNSIGNED_SUBTRACTION,NO_DIR_IN_CREATE,8,9,10,11,12,13,14,15,16,17,ANSI,\
    NO_AUTO_VALUE_ON_ZERO,NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES,STRICT_ALL_TABLES,\
    NO_ZERO_IN_DATE,NO_ZERO_DATE,ALLOW_INVALID_DATES,ERROR_FOR_DIVISION_BY_ZERO,TRADITIONAL,28,\
    HIGH_NOT_PRECEDENCE,NO_ENGINE_SUBSTITUTION,PAD_CHAR_TO_FULL_LENGTH,TIME_TRUNCATE_FRACTIONAL,\
    INTERPRET_UTF8_AS_UTF8MB4";

/// The same of MariaDB.
const MARIADB: &str = "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,\
    IGNORE_BAD_TABLE_OPTIONS,ONLY_FULL_GROUP_BY,NO_UNSIGNED_SUBTRACTION,NO_DIR_IN_CREATE,\
    POSTGRESQL,ORACLE,MSSQL,DB2,MAXDB,NO_KEY_OPTIONS,NO_TABLE_OPTIONS,NO_FIELD_OPTIONS,MYSQL323,\
    MYSQL40,ANSI,NO_AUTO_VALUE_ON_ZERO,NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES,\
    STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ALLOW_INVALID_DATES,\
    ERROR_FOR_DIVISION_BY_ZERO,TRADITIONAL,NO_AUTO_CREATE_USER,HIGH_NOT_PRECEDENCE,\
    NO_ENGINE_SUBSTITUTION,PAD_CHAR_TO_FULL_LENGTH,EMPTY_STRING_IS_NULL,SIMULTANEOUS_ASSIGNMENT,\
    TIME_ROUND_FRACTIONAL";

const FOREIGN: &str = "PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,NO_KEY_OPTIONS,NO_TABLE_OPTIONS,\
    NO_FIELD_OPTIONS";

/// Modes that turn others on.
const GROUPS: [(&str, &str); 9] = [
    (
        "TRADITIONAL",
        "STRICT_TRANS_TABLES,STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,\
        ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION,NO_AUTO_CREATE_USER",
    ),
    (
        "ANSI",
        "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE",
    ),
    ("POSTGRESQL", FOREIGN),
    ("ORACLE", FOREIGN),
    ("MSSQL", FOREIGN),
    ("DB2", FOREIGN),
    ("MAXDB", FOREIGN),
    ("MYSQL323", "HIGH_NOT_PRECEDENCE"),
    ("MYSQL40", "HIGH_NOT_PRECEDENCE"),
];

/// Modes that would change results.
const NOT_YET: [&str; 5] = [
    "PAD_CHAR_TO_FULL_LENGTH",
    "INTERPRET_UTF8_AS_UTF8MB4",
    "ORACLE",
    "EMPTY_STRING_IS_NULL",
    "SIMULTANEOUS_ASSIGNMENT",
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

/// Where `Modes::bits` has the number of `compat`.
const COMPAT: u32 = 40;

fn names(compat: Compat) -> &'static str {
    match compat {
        Compat::MariaDb => MARIADB,
        _ => MYSQL,
    }
}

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
    /// The modes, and from `COMPAT` on the number of `compat`. It is part of the keys of plans.
    pub bits: u64,
    pub compat: Compat,
}

impl Modes {
    /// Whether a date made by DATE() or CAST() is NULL instead, for it has zeros that the modes do
    /// not allow.
    pub fn refuse(&self, d: &Value) -> bool {
        if datetime::is_zero_date(d) {
            return self.no_zero_date;
        }
        self.no_zero_in_date && !self.invalid_dates && !datetime::is_real_date(d)
    }

    /// How they change the way the digest of a statement is made.
    pub fn reading(&self) -> crate::stats::Reading {
        crate::stats::Reading {
            ansi_quotes: self.ansi_quotes,
            no_escapes: self.no_escapes,
        }
    }

    /// Reads a list of names as SET takes it.
    pub fn parse(text: &str, compat: Compat) -> Result<Modes> {
        let mut bits = 0;
        for name in text.split(',').filter(|n| !n.is_empty()) {
            let known = || names(compat).split(',').filter(|n| !is_number(n));
            if !known().any(|n| n.eq_ignore_ascii_case(name)) {
                return Err(wrong_value("sql_mode", name));
            }
            bits |= bits_of(compat, |n| n.eq_ignore_ascii_case(name));
        }
        Self::from_bits(bits, compat)
    }

    /// The modes that a number stands for.
    pub fn from_bits(mut bits: u64, compat: Compat) -> Result<Modes> {
        if bits >> names(compat).split(',').count() != 0 {
            return Err(wrong_value("sql_mode", &bits.to_string()));
        }
        let unknown = bits & bits_of(compat, is_number);
        if unknown != 0 {
            let text = format!("sql_mode=0x{unknown:08x} is not supported.");
            return Err(error(3899, text));
        }
        for (name, more) in GROUPS {
            if bits & bits_of(compat, |n| n == name) != 0 {
                bits |= bits_of(compat, |n| more.split(',').any(|m| m == n));
                if name == "ANSI" && compat != Compat::MariaDb {
                    bits |= bits_of(compat, |n| n == "ONLY_FULL_GROUP_BY");
                }
                if matches!(name, "ORACLE" | "MAXDB") {
                    bits |= bits_of(compat, |n| n == "NO_AUTO_CREATE_USER");
                }
            }
        }
        let set = || {
            let all = names(compat).split(',').enumerate();
            all.filter(|(i, _)| bits >> i & 1 == 1).map(|(_, n)| n)
        };
        if let Some(n) = set().find(|n| NOT_YET.contains(n)) {
            return Err(unsupported(format!("the SQL mode {n}")));
        }
        let has = |n: &str| set().any(|s| s == n);
        let parsed: Vec<&str> = set().filter(|n| PARSED.contains(n)).collect();
        Ok(Modes {
            compat,
            bits: bits | (compat as u64) << COMPAT,
            text: set().collect::<Vec<_>>().join(","),
            strict: has("STRICT_TRANS_TABLES") || has("STRICT_ALL_TABLES"),
            full_group_by: has("ONLY_FULL_GROUP_BY"),
            no_zero_date: has("NO_ZERO_DATE"),
            no_zero_in_date: has("NO_ZERO_IN_DATE"),
            invalid_dates: has("ALLOW_INVALID_DATES"),
            division_error: has("ERROR_FOR_DIVISION_BY_ZERO"),
            zero_id: has("NO_AUTO_VALUE_ON_ZERO"),
            signed: has("NO_UNSIGNED_SUBTRACTION"),
            truncate: match compat {
                Compat::MariaDb => !has("TIME_ROUND_FRACTIONAL"),
                _ => has("TIME_TRUNCATE_FRACTIONAL"),
            },
            ansi_quotes: has("ANSI_QUOTES"),
            no_escapes: has("NO_BACKSLASH_ESCAPES"),
            flags: SqlMode::from_names(&parsed.join(",")).unwrap_or_default(),
        })
    }

    /// The same modes for a session that behaves like this server.
    pub fn of(self, compat: Compat) -> Modes {
        Modes {
            bits: self.bits & ((1 << COMPAT) - 1) | (compat as u64) << COMPAT,
            compat,
            ..self
        }
    }

    /// The modes about zeros should all be there in strict mode, and none of them otherwise.
    pub fn is_mixed(&self) -> bool {
        let zeros = [self.no_zero_date, self.no_zero_in_date, self.division_error];
        zeros.iter().any(|z| *z != self.strict)
    }

    pub fn is_maria(&self) -> bool {
        self.compat == Compat::MariaDb
    }
}

fn is_number(name: &str) -> bool {
    name.as_bytes()[0].is_ascii_digit()
}

fn bits_of(compat: Compat, wanted: impl Fn(&str) -> bool) -> u64 {
    let all = names(compat).split(',').enumerate();
    all.fold(0, |bits, (i, n)| bits | (wanted(n) as u64) << i)
}

pub fn wrong_value(variable: &str, value: &str) -> fundb_engine::Error {
    error(
        1231,
        format!("Variable '{variable}' can't be set to the value of '{value}'"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_numbers() {
        let of = |text, compat| Modes::parse(text, compat).map(|m| m.text);
        let (mysql, maria) = (Compat::MySql97, Compat::MariaDb);
        for (default, compat) in [(DEFAULT, mysql), (MARIA, maria)] {
            assert_eq!(of(default, compat).unwrap(), default);
        }
        let all = "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ONLY_FULL_GROUP_BY,ANSI";
        assert_eq!(of("ansi,", mysql).unwrap(), all);
        let maria_all = all.replace("ONLY_FULL_GROUP_BY,", "");
        assert_eq!(of("ansi", maria).unwrap(), maria_all);
        assert_eq!(Modes::from_bits(100, mysql).unwrap().bits, 100);
        for bad in ["NO_AUTO_CREATE_USER", "ANSI, ANSI", "8", "x"] {
            assert!(of(bad, mysql).is_err(), "{bad}");
        }
        for bad in [1 << 8, 1 << 34, u64::MAX] {
            assert!(Modes::from_bits(bad, mysql).is_err(), "{bad}");
        }
    }
}
