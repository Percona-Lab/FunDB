//! System variables, and what else a session keeps between statements.
//!
//! A variable is an entry in `table`. Most only keep what is set, since FunDB has no use for
//! them. What the others do is in `Vars::change`.

use crate::describe::{CHARSET, ENGINE, text_of};
use crate::error::{error, unsupported};
use crate::front::{Front, Settings, Shared, lock};
use crate::listing;
use crate::modes::{self, Modes, wrong_value};
use crate::query::Source;
use crate::scope::{Binder, Variables};
use crate::stats::{Own, Stats};
use crate::types::MAX_PACKET;
use fundb_collate::Collation;
use fundb_engine::{Raised, Result};
use fundb_store::catalog::Compat;
use fundb_store::{Kind, LockMode, OwnedValue, Value};
use fundb_wire::protocol::status;
use jiff::tz::TimeZone;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_COLLATION: &str = "utf8mb4_0900_ai_ci";

#[derive(Clone, Copy, PartialEq)]
enum Reach {
    Both,
    Session,
    Global,
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Text,
    /// ON or OFF.
    Flag,
    Number,
    Fraction,
}

/// A system variable.
struct Variable {
    default: OwnedValue,
    reach: Reach,
    form: Form,
    /// It cannot be changed in FunDB.
    fixed: bool,
    /// The limits of a number, which is set to the nearest.
    low: u64,
    high: u64,
    /// The only values, which numbers from 0 on stand for as well.
    one: &'static [&'static str],
}

type Table = HashMap<&'static str, Variable>;

static TABLE: LazyLock<Table> = LazyLock::new(table);

const MAX: u64 = u64::MAX;
const U32: u64 = u32::MAX as u64;
const YEAR: u64 = 31536000;

const LEVELS: [&str; 4] = [
    "READ-UNCOMMITTED",
    "READ-COMMITTED",
    "REPEATABLE-READ",
    "SERIALIZABLE",
];
const LOCK_MODES: [&str; 3] = ["LOCAL", "OPTIMISTIC", "PESSIMISTIC"];

fn text(s: &str) -> OwnedValue {
    Value::string(s.as_bytes()).to_owned()
}

fn number(n: u64) -> OwnedValue {
    let v = match i64::try_from(n) {
        Ok(n) => Value::int(n),
        Err(_) => Value::uint(n),
    };
    v.to_owned()
}

fn truth(b: bool) -> OwnedValue {
    Value::int(b as i64).to_owned()
}

/// Collects the variables of a kind.
struct Made(Table);

impl Made {
    fn add(
        &mut self,
        reach: Reach,
        form: Form,
        name: &'static str,
        v: OwnedValue,
    ) -> &mut Variable {
        self.0.entry(name).or_insert(Variable {
            default: v,
            reach,
            form,
            fixed: false,
            low: 0,
            high: MAX,
            one: &[],
        })
    }

    fn flags(&mut self, reach: Reach, on: bool, names: &'static str) {
        for name in names.split_whitespace() {
            self.add(reach, Form::Flag, name, truth(on));
        }
    }
}

const FIXED_GLOBAL: [(&str, &str); 12] = [
    ("version", crate::VERSION),
    (
        "version_comment",
        "FunDB, a MySQL-compatible layer on FoundationDB",
    ),
    ("version_compile_os", "Linux"),
    ("version_compile_machine", "x86_64"),
    ("system_time_zone", "UTC"),
    ("license", "Apache-2.0"),
    ("character_set_system", "utf8mb3"),
    ("have_ssl", "DISABLED"),
    ("thread_handling", "one-thread-per-connection"),
    ("tmpdir", "/tmp"),
    ("disabled_storage_engines", ""),
    ("gtid_mode", "ON"),
];

const FIXED: [(&str, &str); 4] = [
    ("init_connect", ""),
    ("character_set_database", CHARSET),
    ("lc_time_names", "en_US"),
    ("lc_messages", "en_US"),
];

const TEXTS: [(&str, &str); 22] = [
    ("character_set_server", CHARSET),
    ("collation_server", DEFAULT_COLLATION),
    ("sql_mode", modes::DEFAULT),
    ("time_zone", "SYSTEM"),
    ("transaction_isolation", "REPEATABLE-READ"),
    ("tx_isolation", "REPEATABLE-READ"),
    ("completion_type", "NO_CHAIN"),
    ("block_encryption_mode", "aes-128-ecb"),
    ("collation_connection", DEFAULT_COLLATION),
    ("collation_database", DEFAULT_COLLATION),
    ("default_collation_for_utf8mb4", DEFAULT_COLLATION),
    ("character_set_client", CHARSET),
    ("character_set_connection", CHARSET),
    ("character_set_results", CHARSET),
    ("default_storage_engine", ENGINE),
    ("default_tmp_storage_engine", ENGINE),
    ("internal_tmp_mem_storage_engine", "TempTable"),
    ("optimizer_switch", ""),
    ("optimizer_trace", "enabled=off,one_line=off"),
    ("character_set_filesystem", "binary"),
    ("session_track_transaction_info", "OFF"),
    (
        "session_track_system_variables",
        "time_zone,autocommit,character_set_client,character_set_results,character_set_connection",
    ),
];

/// Numbers with their defaults and limits.
const NUMBERS: [(&str, u64, u64, u64); 29] = [
    ("sort_buffer_size", 262144, 32768, MAX),
    ("join_buffer_size", 262144, 128, MAX),
    ("read_buffer_size", 131072, 8192, 2147479552),
    ("read_rnd_buffer_size", 262144, 1, 2147483647),
    ("max_heap_table_size", 16777216, 16384, 18446744073709550592),
    ("tmp_table_size", 16777216, 1024, MAX),
    ("bulk_insert_buffer_size", 8388608, 0, MAX),
    ("group_concat_max_len", 1024, 4, MAX),
    ("sql_select_limit", MAX, 0, MAX),
    ("div_precision_increment", 4, 0, 30),
    ("cte_max_recursion_depth", 1000, 0, U32),
    ("max_sort_length", 1024, 4, 8388608),
    ("max_join_size", MAX, 1, MAX),
    ("max_error_count", 1024, 0, 65535),
    ("lock_wait_timeout", YEAR, 1, YEAR),
    ("innodb_lock_wait_timeout", 50, 1, 1073741824),
    ("max_execution_time", 0, 0, U32),
    ("wait_timeout", 28800, 1, YEAR),
    ("interactive_timeout", 28800, 1, YEAR),
    ("net_write_timeout", 60, 1, YEAR),
    ("net_read_timeout", 30, 1, YEAR),
    ("net_buffer_length", 16384, 1024, 1048576),
    ("information_schema_stats_expiry", 0, 0, YEAR),
    ("default_week_format", 0, 0, 7),
    ("optimizer_search_depth", 62, 0, 62),
    ("optimizer_prune_level", 1, 0, 1),
    ("eq_range_index_dive_limit", 200, 0, U32),
    ("max_points_in_geometry", 65536, 3, 1048576),
    ("range_optimizer_max_mem_size", 8388608, 0, MAX),
];

const FIXED_NUMBERS: [(&str, u64, Reach); 7] = [
    ("protocol_version", 10, Reach::Global),
    ("lower_case_table_names", 0, Reach::Global),
    ("innodb_page_size", 16384, Reach::Global),
    ("port", 0, Reach::Global),
    ("max_allowed_packet", MAX_PACKET as u64, Reach::Both),
    ("auto_increment_increment", 1, Reach::Both),
    ("auto_increment_offset", 1, Reach::Both),
];

fn table() -> Table {
    use Reach::{Both, Global, Session};
    let mut t = Made(Table::new());
    for (name, v) in FIXED_GLOBAL {
        t.add(Global, Form::Text, name, text(v)).fixed = true;
    }
    for (name, v) in FIXED {
        t.add(Both, Form::Text, name, text(v)).fixed = true;
    }
    for (name, v) in TEXTS {
        t.add(Both, Form::Text, name, text(v));
    }
    if let Some(v) = t.0.get_mut("block_encryption_mode") {
        v.one = &crate::functions::BLOCK_MODES;
    }
    t.add(Both, Form::Text, LOCK_MODE, text("PESSIMISTIC")).one = &LOCK_MODES;
    t.flags(
        Both,
        true,
        "autocommit foreign_key_checks unique_checks sql_notes sql_quote_show_create \
         sql_big_selects windowing_use_high_precision explicit_defaults_for_timestamp \
         sql_log_bin session_track_schema innodb_table_locks fundb_index_texts",
    );
    t.flags(
        Both,
        false,
        "transaction_read_only tx_read_only big_tables sql_buffer_result sql_warnings \
         end_markers_in_json old_alter_table keep_files_on_create sql_auto_is_null \
         low_priority_updates sql_safe_updates new print_identified_with_as_hex \
         sql_require_primary_key profiling innodb_snapshot_isolation \
         session_track_state_change innodb_strict_mode sql_log_off",
    );
    t.flags(
        Global,
        false,
        "local_infile general_log slow_query_log read_only super_read_only offline_mode",
    );
    for (name, v, low, high) in NUMBERS {
        let v = t.add(Both, Form::Number, name, number(v));
        (v.low, v.high) = (low, high);
    }
    for (name, v, reach) in FIXED_NUMBERS {
        t.add(reach, Form::Number, name, number(v)).fixed = true;
    }
    for name in [
        "last_insert_id",
        "identity",
        "insert_id",
        "pseudo_thread_id",
        "rand_seed1",
        "rand_seed2",
    ] {
        t.add(Session, Form::Number, name, number(0));
    }
    for name in ["warning_count", "error_count"] {
        t.add(Session, Form::Number, name, number(0)).fixed = true;
    }
    t.add(Session, Form::Fraction, "timestamp", number(0));
    t.add(Both, Form::Fraction, "long_query_time", number(10));
    t.add(Both, Form::Fraction, "max_statement_time", number(0));
    t.0
}

pub const LOCK_MODE: &str = "fundb_lock_mode";

/// Variables that would change results but have no effect yet, so they stay as they are.
const NOT_YET: [&str; 6] = [
    "div_precision_increment",
    "sql_auto_is_null",
    "insert_id",
    "rand_seed1",
    "rand_seed2",
    "sql_require_primary_key",
];

fn unknown(name: &str) -> fundb_engine::Error {
    if name.starts_with("fundb_") {
        return unsupported(format!("the variable {name}"));
    }
    error(1193, format!("Unknown system variable '{name}'"))
}

fn find(name: &str) -> Result<(&'static str, &'static Variable)> {
    let (n, v) = TABLE.get_key_value(name).ok_or_else(|| unknown(name))?;
    Ok((n, v))
}

/// The collation for the name of a character set or collation. `utf8mb4_0900_ai_ci` stands in for
/// others that ignore case and accents too, and `utf8mb4_bin` for that of utf8mb3.
pub fn collation_for(name: &str) -> Option<Collation> {
    let name = name.to_ascii_lowercase();
    let (charset, rest) = name.split_once('_').unwrap_or((&name, ""));
    let utf8 = matches!(charset, "utf8mb4" | "utf8" | "utf8mb3");
    let like_default = matches!(
        rest,
        "" | "0900_ai_ci" | "unicode_520_ci" | "unicode_ci" | "general_ci"
    );
    match rest {
        _ if name.is_empty() => Some(Collation::IgnoreCase),
        _ if utf8 && like_default && !(charset != "utf8mb4" && rest == "0900_ai_ci") => {
            Some(Collation::IgnoreCase)
        }
        "bin" if utf8 => Some(Collation::BinaryPad),
        _ => Collation::named(&name),
    }
}

/// The global values, which all sessions begin with, and the server that they behave like.
#[derive(Default)]
pub struct Globals(
    Mutex<HashMap<&'static str, OwnedValue>>,
    std::sync::OnceLock<Compat>,
);

impl Globals {
    fn value(&self, name: &str) -> Result<OwnedValue> {
        let (name, v) = find(name)?;
        Ok(lock(&self.0).get(name).unwrap_or(&v.default).clone())
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.value(name).is_ok_and(|v| v.get().n != 0)
    }

    /// Has all sessions behave like this server, from the start.
    pub fn behave_like(&self, c: Compat) {
        self.1.get_or_init(|| c);
        if c == Compat::MariaDb {
            let modes = b"STRICT_TRANS_TABLES,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";
            self.begin_with("sql_mode", Value::string(modes).to_owned());
        }
    }

    /// Gives a variable another value from the start.
    pub fn begin_with(&self, name: &'static str, v: OwnedValue) {
        lock(&self.0).insert(name, v);
    }
}

/// The variables of a session, and the state behind them.
pub struct Vars {
    pub globals: Arc<Globals>,
    /// Those that were set and have no field of their own.
    settings: HashMap<&'static str, OwnedValue>,
    pub autocommit: bool,
    /// The isolation level, as a position in `LEVELS`.
    pub level: u8,
    /// That of the next transaction only.
    pub next_level: Option<u8>,
    pub read_only: bool,
    pub next_read_only: Option<bool>,
    /// The name of the collation of the connection, and what it means.
    collation: Box<str>,
    pub text: Collation,
    pub modes: Arc<Modes>,
    /// The time zone of the session.
    pub zone: TimeZone,
    /// What functions read of the variables.
    functions: Arc<Settings>,
    /// What SET timestamp has given, in microseconds.
    clock: Option<i64>,
    pub lock_mode: LockMode,
    pub select_limit: u64,
    /// Of warnings that are kept.
    pub most_warnings: usize,
    /// How often a part of a recursive query may run.
    pub most_rounds: u64,
    pub shared: Arc<Mutex<Shared>>,
    /// What SHOW WARNINGS shows.
    pub warnings: Vec<Raised>,
    /// How many there were, also those that are not kept.
    pub warned: u64,
    /// How many warnings and how many errors the last statement had.
    pub last: (u64, u64),
    /// Warnings of the present statement that come before those of its plan.
    pub notes: Vec<Raised>,
    /// Statements that take longer are slow.
    pub slow_after: Duration,
    /// How long a SELECT may take, and how long any statement, or 0.
    pub select_time: Duration,
    pub statement_time: Duration,
    /// The statistics of the server, which a session without a server has not.
    pub stats: Option<Arc<Stats>>,
    /// What the session has counted.
    pub own: Own,
    /// The cipher and the version of TLS.
    pub cipher: Option<(String, String)>,
}

static MODES: LazyLock<Arc<Modes>> =
    LazyLock::new(|| Arc::new(Modes::parse(modes::DEFAULT).unwrap_or_default()));

/// A number of seconds, at most a year.
fn seconds(v: &Value) -> Duration {
    Duration::from_secs_f64(v.as_float().clamp(0.0, YEAR as f64))
}

fn level_of(name: &str) -> Option<u8> {
    let at = LEVELS.iter().position(|l| l.eq_ignore_ascii_case(name))?;
    Some(at as u8)
}

fn lock_mode_of(name: &str) -> LockMode {
    match name {
        "LOCAL" => LockMode::Local,
        "OPTIMISTIC" => LockMode::Optimistic,
        _ => LockMode::Pessimistic,
    }
}

/// Microseconds since 1970.
pub fn clock() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_micros() as i64)
}

impl Variable {
    /// The value that a variable gets when it is set to `v`. `note` is called with a warning.
    fn convert(&self, name: &str, v: &Value, notes: &mut Vec<Raised>) -> Result<OwnedValue> {
        let bad = || match v.is_null() {
            true => wrong_value(name, "NULL"),
            false => wrong_value(name, &text_of(v)),
        };
        let wrong_type = || {
            error(
                1232,
                format!("Incorrect argument type to variable '{name}'"),
            )
        };
        match self.form {
            Form::Flag => match &text_of(v).to_ascii_uppercase()[..] {
                "1" | "ON" | "TRUE" => Ok(truth(true)),
                "0" | "OFF" | "FALSE" => Ok(truth(false)),
                _ => Err(bad()),
            },
            Form::Number => {
                if !v.is_integer() {
                    return Err(wrong_type());
                }
                let negative = v.kind == Kind::Int && v.as_int() < 0;
                let n = if negative { 0 } else { v.n };
                let fit = n.clamp(self.low, self.high);
                if fit != n || negative {
                    notes.push(Raised {
                        code: 1292,
                        text: format!("Truncated incorrect {name} value: '{}'", text_of(v)).into(),
                    });
                }
                Ok(number(fit))
            }
            Form::Fraction if v.is_null() || v.is_text() => Err(wrong_type()),
            Form::Fraction => Ok(v.to_owned()),
            Form::Text if v.is_null() => Err(bad()),
            Form::Text if !self.one.is_empty() => {
                let t = text_of(v);
                let named = self.one.iter().find(|o| o.eq_ignore_ascii_case(&t));
                let numbered = || {
                    let n = v.is_integer().then_some(v.n as usize)?;
                    self.one.get(n)
                };
                named.or_else(numbered).map(|o| text(o)).ok_or_else(bad)
            }
            Form::Text => Ok(v.to_owned()),
        }
    }
}

impl Vars {
    /// What clients are told of them, see `fundb_wire::protocol::status`.
    pub fn status(&self) -> u16 {
        let auto = if self.autocommit {
            status::AUTOCOMMIT
        } else {
            0
        };
        let plain = match self.modes.no_escapes {
            true => status::NO_BACKSLASH_ESCAPES,
            false => 0,
        };
        auto | plain
    }

    pub fn new(globals: &Arc<Globals>) -> Result<Vars> {
        let mut v = Vars {
            globals: globals.clone(),
            settings: HashMap::new(),
            autocommit: true,
            level: 2,
            next_level: None,
            read_only: false,
            next_read_only: None,
            collation: DEFAULT_COLLATION.into(),
            text: Collation::IgnoreCase,
            modes: match globals.1.get() {
                Some(c) => Arc::new(Modes::clone(&MODES).of(*c)),
                None => MODES.clone(),
            },
            zone: TimeZone::UTC,
            functions: Arc::default(),
            clock: None,
            lock_mode: LockMode::Pessimistic,
            select_limit: MAX,
            most_warnings: 1024,
            most_rounds: 1000,
            shared: Arc::default(),
            warnings: vec![],
            warned: 0,
            last: (0, 0),
            notes: vec![],
            slow_after: Duration::from_secs(10),
            select_time: Duration::ZERO,
            statement_time: Duration::ZERO,
            stats: None,
            own: Own::default(),
            cipher: None,
        };
        let changed: Vec<(&str, OwnedValue)> = {
            let g = lock(&globals.0);
            g.iter().map(|(n, v)| (*n, v.clone())).collect()
        };
        for (name, value) in changed {
            if find(name)?.1.reach == Reach::Both && name != "collation_server" {
                v.change(name, value)?;
            }
        }
        Ok(v)
    }

    pub fn stats(&self) -> Result<&Arc<Stats>> {
        let stats = self.stats.as_ref();
        stats.ok_or(fundb_engine::Error::Plan("no statistics"))
    }

    /// The time at which a statement that begins now begins.
    pub fn now(&self) -> i64 {
        self.clock.unwrap_or_else(clock)
    }

    /// What the functions of a statement get.
    pub fn front(&self, now: i64, changing: bool) -> Front {
        let mut front = Front::new(now, self.modes.clone(), changing, self.shared.clone());
        front.zone = self.zone.clone();
        front.settings = self.functions.clone();
        front
    }

    /// How many warnings and how many errors there are now.
    pub fn counted(&self) -> (u64, u64) {
        let errors = self
            .warnings
            .iter()
            .filter(|w| w.code & listing::ERROR != 0);
        (self.warned, errors.count() as u64)
    }

    pub fn note(&mut self, code: u32, text: impl Into<Box<str>>) {
        let text = text.into();
        self.notes.push(Raised { code, text });
    }

    fn setting(&self, name: &str) -> Result<OwnedValue> {
        match self.settings.get(name) {
            Some(v) => Ok(v.clone()),
            None => self.globals.value(name),
        }
    }

    pub fn number(&self, name: &str) -> u64 {
        self.setting(name).map_or(0, |v| v.get().n)
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.number(name) != 0
    }

    /// The collation that a statement means for what it stores. What latin1 and ascii have fits
    /// into utf8mb4, which stands in for them.
    pub fn stored_as(&mut self, name: &str) -> Result<Collation> {
        if let Some(c) = collation_for(name) {
            return Ok(c);
        }
        let (c, instead) = match &name.to_ascii_lowercase()[..] {
            "latin1" | "latin1_swedish_ci" | "latin1_general_ci" | "ascii" | "ascii_general_ci" => {
                (Collation::IgnoreCase, DEFAULT_COLLATION)
            }
            "latin1_bin" | "ascii_bin" => (Collation::BinaryPad, "utf8mb4_bin"),
            _ => {
                let what = format!("the character set or collation {name}");
                return Err(unsupported(what));
            }
        };
        self.note(
            crate::error::code::UNKNOWN,
            format!("FunDB uses {instead} instead of {name}"),
        );
        Ok(c)
    }

    /// SET NAMES.
    pub fn set_names(&mut self, charset: &str, collation: Option<&str>) -> Result<()> {
        let charset = charset.to_ascii_lowercase();
        if charset == "binary" && collation.is_none_or(|c| c.eq_ignore_ascii_case("binary")) {
            (self.collation, self.text) = ("binary".into(), Collation::IgnoreCase);
            return Ok(());
        }
        let plain = !charset.contains('_') && collation_for(&charset).is_some();
        if !plain && charset != "default" {
            return Err(unsupported(format!("the character set {charset}")));
        }
        self.set_collation(collation.unwrap_or(DEFAULT_COLLATION))
    }

    fn set_collation(&mut self, name: &str) -> Result<()> {
        let c = collation_for(name).ok_or_else(|| unsupported(format!("the collation {name}")))?;
        (self.collation, self.text) = (name.to_ascii_lowercase().into(), c);
        Ok(())
    }

    /// SET of a system variable. Without a value it gets the default. The caller ends an open
    /// transaction if this turns autocommit on.
    pub fn set(&mut self, name: &str, v: Option<&Value>, global: bool) -> Result<()> {
        let (name, of) = find(name)?;
        let say = |code, text: &str| Err(error(code, format!("Variable '{name}' is a {text}")));
        match of.reach {
            Reach::Session if global => {
                return say(1228, "SESSION variable and can't be used with SET GLOBAL");
            }
            Reach::Global if !global && !of.fixed => {
                return say(1229, "GLOBAL variable and should be set with SET GLOBAL");
            }
            Reach::Global | Reach::Session if of.fixed => return say(1238, "read only variable"),
            _ => {}
        }
        let value = match v {
            None if global => of.default.clone(),
            None => self.globals.value(name)?,
            Some(v) if v.is_null() && name == "character_set_results" => v.to_owned(),
            Some(v) => of.convert(name, v, &mut self.notes)?,
        };
        let same = |a: &OwnedValue| text_of(&a.get()).eq_ignore_ascii_case(&text_of(&value.get()));
        // Clients often set what is already the case.
        if (of.fixed || NOT_YET.contains(&name)) && !same(&of.default) {
            return Err(unsupported(format!("changing the variable {name}")));
        }
        if !global {
            return self.change(name, value);
        }
        // A session of its own tells whether the value is right.
        let mut other = Vars::new(&Arc::default())?;
        if of.reach == Reach::Both {
            other.change(name, value)?;
            let value = other.system(name, false)?;
            lock(&self.globals.0).insert(name, value);
        } else {
            lock(&self.globals.0).insert(name, value);
        }
        Ok(())
    }

    /// Gives a variable of the session a value that was converted.
    fn change(&mut self, name: &'static str, value: OwnedValue) -> Result<()> {
        let v = value.get();
        let words = text_of(&v);
        let upper = words.to_ascii_uppercase();
        Arc::make_mut(&mut self.functions).change(name, &v);
        match name {
            "sql_mode" => {
                let named = match v.is_integer() {
                    true => modes::names_of(v.n),
                    false => words,
                };
                self.modes = Arc::new(Modes::parse(&named)?.of(self.modes.compat));
                return Ok(());
            }
            "autocommit" => {
                self.autocommit = v.n != 0;
                return Ok(());
            }
            "transaction_isolation" | "tx_isolation" => {
                self.level = level_of(&words).ok_or_else(|| wrong_value(name, &words))?;
                return Ok(());
            }
            "transaction_read_only" | "tx_read_only" => {
                self.read_only = v.n != 0;
                return Ok(());
            }
            "timestamp" => {
                let f = v.as_float();
                if f < 0.0 || f > i32::MAX as f64 {
                    return Err(wrong_value(name, &words));
                }
                self.clock = (f != 0.0).then(|| (f * 1e6).round() as i64);
                return Ok(());
            }
            "last_insert_id" | "identity" => {
                lock(&self.shared).last_insert_id = v.n;
                return Ok(());
            }
            "long_query_time" => self.slow_after = seconds(&v),
            "max_statement_time" => self.statement_time = seconds(&v),
            "max_execution_time" => self.select_time = Duration::from_millis(v.n),
            LOCK_MODE => self.lock_mode = lock_mode_of(&upper),
            "sql_select_limit" => self.select_limit = v.n,
            "cte_max_recursion_depth" => self.most_rounds = v.n,
            "max_error_count" => self.most_warnings = v.n as usize,
            "collation_connection" => return self.set_collation(&words),
            "collation_database" | "default_collation_for_utf8mb4" => {
                if !words.eq_ignore_ascii_case(DEFAULT_COLLATION) {
                    return Err(unsupported(format!("changing the variable {name}")));
                }
                return Ok(());
            }
            "character_set_client" | "character_set_connection" | "character_set_results" => {
                let results = name == "character_set_results";
                if v.is_null() || upper.starts_with("UTF8") || results && upper == "BINARY" {
                    return Ok(());
                }
                return Err(unsupported(format!("the character set {words}")));
            }
            "character_set_server" | "collation_server" => {
                let c = self.stored_as(&words)?;
                self.settings.insert("collation_server", text(c.name()));
                return Ok(());
            }
            "completion_type" if !matches!(&upper[..], "NO_CHAIN" | "0") => {
                return Err(unsupported(format!("completion_type={words}")));
            }
            "time_zone" => {
                if !matches!(
                    &upper[..],
                    "SYSTEM" | "UTC" | "ETC/UTC" | "+00:00" | "-00:00" | "+0:00"
                ) {
                    return Err(unsupported(format!("the time zone {words}")));
                }
            }
            "default_storage_engine" | "default_tmp_storage_engine" => {
                crate::ddl::check_engine(&words)?;
                return Ok(());
            }
            _ => {}
        }
        self.settings.insert(name, value);
        Ok(())
    }

    /// SET TRANSACTION for the next transaction only.
    pub fn set_next(&mut self, name: &str, v: &Value) -> Result<()> {
        let words = text_of(v);
        if name.ends_with("read_only") {
            self.next_read_only = Some(matches!(&words[..], "1" | "ON" | "on"));
        } else {
            let level = level_of(&words).ok_or_else(|| wrong_value(name, &words))?;
            self.next_level = Some(level);
        }
        Ok(())
    }

    /// All variables in the order of their names, as SHOW VARIABLES has them.
    pub fn all(&self, global: bool) -> Result<Vec<(&'static str, String)>> {
        let hidden = if global {
            Reach::Session
        } else {
            Reach::Global
        };
        let mut out = vec![];
        for (name, v) in TABLE.iter() {
            if global && v.reach == hidden || *name == "identity" {
                continue;
            }
            let value = self.system(name, global || v.reach == Reach::Global)?;
            let shown = match v.form {
                Form::Flag if value.get().n != 0 => "ON".into(),
                Form::Flag => "OFF".into(),
                _ => text_of(&value.get()),
            };
            out.push((*name, shown));
        }
        out.sort();
        Ok(out)
    }
}

impl Variables for Vars {
    fn system(&self, name: &str, global: bool) -> Result<OwnedValue> {
        let (name, v) = find(name)?;
        if global {
            if v.reach == Reach::Session {
                let text = format!("Variable '{name}' is a SESSION variable");
                return Err(error(1238, text));
            }
            return self.globals.value(name);
        }
        Ok(match name {
            "autocommit" => truth(self.autocommit),
            "transaction_isolation" | "tx_isolation" => text(LEVELS[self.level as usize]),
            "transaction_read_only" | "tx_read_only" => truth(self.read_only),
            "collation_connection" => text(&self.collation),
            "sql_mode" => text(&self.modes.text),
            "timestamp" => {
                let now = self.now();
                let d = format!("{}.{:06}", now / 1_000_000, now % 1_000_000);
                let arena = fundb_store::Arena::new(1 << 10);
                let d = fundb_store::decimal::parse(d.as_bytes(), &arena);
                d.unwrap_or_default().to_owned()
            }
            "last_insert_id" | "identity" => {
                Value::uint(lock(&self.shared).last_insert_id).to_owned()
            }
            "warning_count" => number(self.last.0),
            "error_count" => number(self.last.1),
            _ => self.setting(name)?,
        })
    }

    fn rows_of(&self, b: &Binder, schema: &str, name: &str) -> Result<Option<Source>> {
        listing::table(self, b, schema, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(v: &Vars, name: &str) -> String {
        text_of(&v.system(name, false).unwrap().get())
    }

    #[test]
    fn sets_and_shows() {
        let globals = Arc::<Globals>::default();
        let mut v = Vars::new(&globals).unwrap();
        v.set("autocommit", Some(&Value::string(b"off")), false)
            .unwrap();
        assert!(!v.autocommit);
        assert_eq!(shown(&v, "autocommit"), "0");
        v.set("sort_buffer_size", Some(&Value::int(1)), false)
            .unwrap();
        assert_eq!(
            (shown(&v, "sort_buffer_size").as_str(), v.notes.len()),
            ("32768", 1)
        );
        v.set("sort_buffer_size", None, false).unwrap();
        assert_eq!(shown(&v, "sort_buffer_size"), "262144");
        v.set(
            "transaction_isolation",
            Some(&Value::string(b"read-committed")),
            true,
        )
        .unwrap();
        assert_eq!(shown(&v, "transaction_isolation"), "REPEATABLE-READ");
        assert_eq!(Vars::new(&globals).unwrap().level, 1);
        for (name, value, code) in [
            ("nothing", "1", "1193"),
            ("version", "1", "1238"),
            ("port", "1", "1238"),
            ("sql_mode", "x", "1231"),
            ("div_precision_increment", "1", "1232"),
            ("max_error_count", "x", "1232"),
        ] {
            let e = v
                .set(name, Some(&Value::string(value.as_bytes())), false)
                .unwrap_err();
            assert!(format!("{e:?}").contains(code), "{name}: {e:?}");
        }
        assert!(v.all(false).unwrap().len() > 100);
        assert!(v.all(true).unwrap().len() > 100);
    }
}
