//! The state of a session as functions see it while a statement runs.

use crate::error::{code, error};
use crate::modes::Modes;
use crate::value::in_warning;
use fundb_engine::{Context, Result};
use fundb_store::table::Table;
use fundb_store::{OwnedValue, Value};
use jiff::tz::TimeZone;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub type Cx<'r> = Context<'r>;

/// What functions may read and change of the session.
#[derive(Default)]
pub struct Shared {
    pub user_variables: HashMap<Box<str>, OwnedValue>,
    /// What LAST_INSERT_ID() returns.
    pub last_insert_id: u64,
    /// LAST_INSERT_ID(x) of the present statement.
    pub new_insert_id: Option<u64>,
    pub found_rows: u64,
    pub row_count: i64,
    pub schema: Option<Arc<str>>,
    pub user: String,
    pub host: String,
    pub id: u64,
}

/// What the functions of a statement get with their context.
pub struct Front {
    /// When the statement began: microseconds since 1970 in UTC.
    pub now: i64,
    pub modes: Arc<Modes>,
    /// The time zone of the session. It is not part of the keys of plans, so what reads it has to
    /// be made by `Build::session`.
    pub zone: TimeZone,
    /// The statement stores what it computes, for which strict mode has rules.
    pub changing: bool,
    pub shared: Arc<Mutex<Shared>>,
    /// The tables that the statement changes, which functions name by their numbers.
    pub tables: Vec<Arc<Table>>,
    /// The constants about which there was a warning.
    warned: Mutex<HashSet<i64>>,
}

impl Front {
    pub fn new(now: i64, modes: Arc<Modes>, changing: bool, shared: Arc<Mutex<Shared>>) -> Front {
        Front {
            now,
            modes,
            zone: TimeZone::UTC,
            changing,
            shared,
            tables: vec![],
            warned: Mutex::default(),
        }
    }

    pub fn shared(&self) -> MutexGuard<'_, Shared> {
        lock(&self.shared)
    }
}

/// Whether a warning about the constant with this number is new. 0 is for what is none.
pub fn first(cx: &Cx, constant: i64) -> Result<bool> {
    let f = cx.front::<Front>()?;
    Ok(constant == 0 || cx.is_quiet() || lock(&f.warned).insert(constant))
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reports that only a part of a value could be converted, or nothing. It is an error where the
/// result is stored in strict mode.
pub fn truncated(cx: &mut Cx, kind: &str, v: &Value) -> Result<()> {
    let text = format!("Truncated incorrect {kind} value: '{}'", in_warning(v));
    conversion(cx, text)
}

pub fn conversion(cx: &mut Cx, text: String) -> Result<()> {
    let f = cx.front::<Front>()?;
    if f.changing && f.modes.strict {
        return Err(error(code::TRUNCATED_WRONG, text));
    }
    cx.warn(code::TRUNCATED_WRONG, text);
    Ok(())
}

/// Tells why the result of an operation is NULL.
pub fn undefined(cx: &mut Cx, code: u32, text: &str) -> Result<Value<'static>> {
    let f = cx.front::<Front>()?;
    if f.modes.division_error {
        if f.changing && f.modes.strict {
            return Err(error(code, text));
        }
        cx.warn(code, text);
    }
    Ok(Value::NULL)
}

pub fn by_zero(cx: &mut Cx) -> Result<Value<'static>> {
    undefined(cx, code::DIVISION_BY_ZERO, "Division by 0")
}
