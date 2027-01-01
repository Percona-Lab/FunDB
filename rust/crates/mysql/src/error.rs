//! MySQL's errors: their numbers and texts.

use fundb_engine::Error;
use fundb_store::catalog::Compat;
use fundb_store::{Failure, Value};
use fundb_wire::SqlError;

/// Numbers of errors and warnings, as MySQL has them.
pub mod code {
    pub const UNKNOWN: u32 = 1105;
    pub const UNSUPPORTED: u32 = 1235;
    pub const BAD_FIELD: u32 = 1054;
    pub const NO_SUCH_TABLE: u32 = 1146;
    pub const DUPLICATE_KEY: u32 = 1062;
    pub const OUT_OF_RANGE: u32 = 1690;
    pub const COLUMN_RANGE: u32 = 1264;
    pub const DATA_TRUNCATED: u32 = 1265;
    pub const TOO_LONG: u32 = 1406;
    pub const WRONG_VALUE: u32 = 1525;
    pub const TRUNCATED_WRONG: u32 = 1292;
    pub const WRONG_FOR_FIELD: u32 = 1366;
    pub const DIVISION_BY_ZERO: u32 = 1365;
    pub const BAD_NULL: u32 = 1048;
}

/// An error with this number and text.
pub fn error(code: u32, text: impl Into<Box<str>>) -> Error {
    Error::raised(code, text)
}

/// A client has taken some rows and was too slow for the others.
pub fn too_late() -> Error {
    error(
        3024,
        "Query execution was interrupted: the client took too long for the rows. FoundationDB \
         keeps what a statement reads for 5 seconds; fundb_long_transactions = ON allows more",
    )
}

/// What is not ported yet, or what FunDB does not have at all.
pub fn unsupported(what: impl AsRef<str>) -> Error {
    error(
        code::UNSUPPORTED,
        format!(
            "This version of FunDB doesn't yet support {}",
            what.as_ref()
        ),
    )
}

/// The error of a text that is not SQL. `near` is where it stops to be that.
pub fn syntax(c: Compat, near: Option<(&str, usize)>) -> Error {
    let of = if c.is_maria() { "MariaDB" } else { "MySQL" };
    let text = format!(
        "You have an error in your SQL syntax; check the manual that corresponds to your {of} \
         server version for the right syntax to use"
    );
    match near {
        Some((near, line)) => error(1064, format!("{text} near '{near}' at line {line}")),
        None => error(1149, text),
    }
}

pub fn unknown_column(name: &str, clause: &str) -> Error {
    error(
        code::BAD_FIELD,
        format!("Unknown column '{name}' in '{clause}'"),
    )
}

pub fn no_such_table(schema: &str, name: &str) -> Error {
    error(
        code::NO_SUCH_TABLE,
        format!("Table '{schema}.{name}' doesn't exist"),
    )
}

pub fn unknown_schema(name: &str) -> Error {
    error(1049, format!("Unknown database '{name}'"))
}

pub fn out_of_range(kind: &str) -> Error {
    error(
        code::OUT_OF_RANGE,
        format!("{kind} value is out of range in 'expression'"),
    )
}

pub fn operand_columns(n: usize) -> Error {
    error(1241, format!("Operand should contain {n} column(s)"))
}

pub fn wrong_arguments(name: &str) -> Error {
    error(
        1582,
        format!("Incorrect parameter count in the call to native function '{name}'"),
    )
}

/// The longest value in the text of a duplicate key.
const LONGEST_ENTRY: usize = 64;

/// The error of a value that a unique index has already.
pub fn duplicate(table: &str, index: &str, values: &[Value]) -> String {
    let mut text = vec![];
    for (i, v) in values.iter().enumerate() {
        if i > 0 {
            text.push(b'-');
        }
        v.write_text(&mut text);
    }
    if let Some(end) = text.iter().position(|&b| b == 0) {
        text.truncate(end);
    }
    let mut text = String::from_utf8_lossy(&text).into_owned();
    if text.len() > LONGEST_ENTRY {
        let end = (0..=LONGEST_ENTRY)
            .rev()
            .find(|&i| text.is_char_boundary(i));
        text.truncate(end.unwrap_or(0));
    }
    format!("Duplicate entry '{text}' for key '{table}.{index}'")
}

/// An error as the client gets it.
pub fn sent(e: &Error) -> SqlError {
    let at = |code: u16, text: &str| SqlError::new(code, text.to_string());
    match e {
        Error::Raised(r) => at(r.code as u16, &r.text),
        Error::Memory(of) => at(
            1041,
            &format!("Out of memory; the statement needs more than the limit of the {of} allows"),
        ),
        Error::Stopped => at(1317, "Query execution was interrupted"),
        Error::Plan(what) => at(1105, &format!("Internal error: {what}")),
        Error::Store(f) => failure(f),
    }
}

const DEADLOCK: &str = "Deadlock found when trying to get lock; try restarting transaction";

/// An error of the store. Those of definitions have got their names before.
fn failure(f: &Failure) -> SqlError {
    let at = |code: u16, text: &str| SqlError::new(code, text.to_string());
    match f {
        Failure::LockTimeout => at(
            1205,
            "Lock wait timeout exceeded; try restarting transaction",
        ),
        Failure::NoWait => at(
            3572,
            "Statement aborted because lock(s) could not be acquired immediately and NOWAIT is set.",
        ),
        Failure::Interrupted => at(1317, "Query execution was interrupted"),
        Failure::Deadlock => at(1213, DEADLOCK),
        Failure::Duplicate(d) => at(1062, &duplicate_row(d)),
        Failure::RecordChanged(t) => at(
            1020,
            &format!("Record has changed since last read in table '{}'", t.name),
        ),
        Failure::DefinitionChanged | Failure::TableChanged => at(
            1412,
            "Table definition has changed, please retry transaction",
        ),
        Failure::NoPartition => at(1526, "Table has no partition for value"),
        Failure::NoNumbers => at(
            1467,
            "Failed to read auto-increment value from storage engine",
        ),
        Failure::TooLarge => at(
            1197,
            "Transaction exceeds FoundationDB's 10 MB limit and was rolled back; see \
             fundb_large_transactions",
        ),
        Failure::OverLimit => at(
            1197,
            "Transaction exceeds fundb_large_transactions_max_size and was rolled back",
        ),
        Failure::Fdb(e) => match f.code() {
            Some(1020) => at(1213, DEADLOCK),
            Some(2101) => failure(&Failure::TooLarge),
            Some(c) => {
                let (code, text) = match c {
                    1007 | 1009 | 1037 => {
                        (1213, "Transaction rolled back; try restarting transaction")
                    }
                    1031 => (1205, "Transaction timed out and was rolled back"),
                    1021 => (
                        1180,
                        "Lost contact during COMMIT; the transaction may or may not have been applied",
                    ),
                    _ => (1105, "Storage error"),
                };
                at(code, &format!("{text} (FoundationDB error {c}: {e})"))
            }
            None => at(1105, &e.to_string()),
        },
        f => at(1105, &f.to_string()),
    }
}

/// The text for a row whose key exists.
pub fn duplicate_row(d: &fundb_store::Duplicate) -> String {
    let index = d.index.map_or("PRIMARY", |i| &d.table.def.indexes[i].name);
    let values: Vec<Value> = d.values.iter().map(|v| v.get()).collect();
    duplicate(&d.table.name, index, &values)
}
