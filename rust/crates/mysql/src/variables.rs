//! System variables, and what else a session keeps between statements.
//!
//! Which variables there are, and what values they take, is in `table`. Most only keep what is
//! set, since FunDB has no use for them. What the others do is in `Vars::apply`.
//!
//! Global values are definitions of the instance, which all its servers see: SET GLOBAL stores
//! them. A session begins with them and keeps what it began with.

pub mod charset;
mod persist;
mod table;
pub mod tables;

pub use persist::{RESET, RESET_IF_EXISTS, reworded};
pub use table::{Form, Reach, Table, Variable};

use crate::accounts::rights::{Access, Rights};
use crate::describe::text_of;
use crate::error::{error, unsupported};
use crate::front::{Front, Settings, Shared, lock};
use crate::functions::zone_named;
use crate::listing;
use crate::modes::{Modes, wrong_value};
use crate::query::Source;
use crate::scope::{Binder, Variables};
use crate::stats::{Own, Stats};
use crate::types::Type;
use fundb_collate::Collation;
use fundb_engine::{Raised, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::catalog::{Compat, Long, Setting};
use fundb_store::ddl::IDENTITY;
use fundb_store::keys::Keyspace;
use fundb_store::{Catalog, Kind, LockMode, OwnedValue, Value};
use fundb_wire::protocol::status;
use jiff::tz::TimeZone;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_COLLATION: &str = "utf8mb4_0900_ai_ci";

/// The characters that MySQL says a text has at most.
const LONGEST: u32 = 21845;

const LEVELS: [&str; 4] = [
    "READ-UNCOMMITTED",
    "READ-COMMITTED",
    "REPEATABLE-READ",
    "SERIALIZABLE",
];

/// The mode of new sessions, a `Compat`.
pub const COMPATIBILITY: &str = "fundb_compatibility";

/// Clients have to use TLS or the socket.
pub const SECURE: &str = "require_secure_transport";

fn text(s: &str) -> OwnedValue {
    Value::string(s.as_bytes()).to_owned()
}

fn number(n: u64) -> OwnedValue {
    Value::uint(n).to_owned()
}

fn truth(b: bool) -> OwnedValue {
    Value::int(b as i64).to_owned()
}

fn unknown(name: &str) -> fundb_engine::Error {
    if name.starts_with("fundb_") {
        return unsupported(format!("the variable {name}"));
    }
    error(1193, format!("Unknown system variable '{name}'"))
}

/// Stored values by the names of the variables.
pub type Stored = BTreeMap<Arc<str>, Setting>;

/// The global values.
#[derive(Default)]
pub struct Globals {
    /// What only this server has, such as its port.
    own: Mutex<HashMap<&'static str, OwnedValue>>,
    last: Mutex<Seen>,
}

/// What the definitions of the instance say.
#[derive(Clone, Default)]
struct Seen {
    stored: Arc<Stored>,
    long: Long,
}

impl Globals {
    /// Takes over what the definitions say.
    pub fn follow(&self, c: &Catalog) {
        let mut last = lock(&self.last);
        if !Arc::ptr_eq(&last.stored, &c.settings) || last.long != c.long {
            *last = Seen {
                stored: c.settings.clone(),
                long: c.long.clone(),
            };
        }
    }

    /// Whether only this server has the value.
    fn is_own(&self, v: &Variable) -> bool {
        lock(&self.own).contains_key(v.base)
    }

    /// The stored values.
    fn stored(&self) -> Arc<Stored> {
        lock(&self.last).stored.clone()
    }

    /// Gives a variable a value that only this server has.
    pub fn begin_with(&self, name: &'static str, v: OwnedValue) {
        lock(&self.own).insert(name, v);
    }

    /// Says how clients reach this server.
    pub fn reached_at(&self, port: u16, address: &str, socket: &str, tls: bool) {
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        let have = if tls { "YES" } else { "DISABLED" };
        for (name, v) in [
            ("hostname", text(host.trim())),
            ("port", number(port as u64)),
            ("bind_address", text(address)),
            ("skip_networking", truth(port == 0)),
            ("socket", text(socket)),
            ("have_ssl", text(have)),
            ("have_openssl", text(have)),
        ] {
            self.begin_with(name, v);
        }
    }

    /// The mode of sessions that begin now.
    pub fn compat(&self) -> Compat {
        let last = lock(&self.last);
        let named = last.stored.get(COMPATIBILITY);
        named
            .and_then(|s| Compat::named(&s.value))
            .unwrap_or_default()
    }

    /// The present global value.
    fn value(&self, v: &Variable, compat: Compat) -> OwnedValue {
        let last = lock(&self.last).clone();
        match v.name {
            "fundb_long_transactions" => return truth(last.long.on),
            "fundb_long_transactions_max_history" => return number(last.long.max_history as u64),
            "server_id" if !last.stored.contains_key("server_id") => {
                // Unlike the small ones that people choose.
                let id = last.stored.get(IDENTITY).and_then(|s| s.value.get(..8));
                let id = id.and_then(|id| u64::from_str_radix(id, 16).ok());
                return number(id.map_or(1, |id| id >> 2 | 1 << 30));
            }
            "version" => return text(crate::version(compat)),
            "innodb_version" => {
                let version = crate::version(compat).split('-').next();
                return text(version.unwrap_or_default());
            }
            _ => {}
        }
        self.value_in(v, &last.stored)
    }

    /// The value that sessions have which began with what is in `stored`.
    fn value_in(&self, v: &Variable, stored: &Stored) -> OwnedValue {
        if let Some(own) = lock(&self.own).get(v.base) {
            return own.clone();
        }
        match stored.get(v.base) {
            Some(s) => v.form.stored(&s.value),
            None => v.default.clone(),
        }
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.number(name) != 0
    }

    pub fn number(&self, name: &str) -> u64 {
        let v = Table::of(Compat::default()).find(name);
        v.map_or(0, |v| self.value(v, Compat::default()).get().n)
    }
}

/// How many sessions an account can have. In a session it is the limit of its account, if that has
/// one.
const MOST_SESSIONS: &str = "max_user_connections";

/// Where SET changes a variable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    Session,
    Global,
    /// The server and its configuration, which FunDB keeps together.
    Persist,
}

/// The variables of a session, and the state behind them.
pub struct Vars {
    pub globals: Arc<Globals>,
    /// The stored global values when the session began.
    began: Arc<Stored>,
    /// Those that were set and have no field of their own.
    settings: HashMap<&'static str, OwnedValue>,
    pub autocommit: bool,
    /// The isolation level, as a position in `LEVELS`.
    pub level: u8,
    /// That of the next transaction only.
    pub next_level: Option<u8>,
    pub read_only: bool,
    pub next_read_only: Option<bool>,
    /// What COMMIT and ROLLBACK do afterwards: nothing, begin the next transaction, or end the
    /// connection.
    pub completion: u8,
    /// The collation of the connection, and what it means.
    collation: &'static str,
    pub text: Collation,
    /// The collation of the current database, if there is one.
    pub schema_collation: Option<&'static str>,
    pub modes: Arc<Modes>,
    /// The time zone of the session.
    pub zone: TimeZone,
    /// How many digits after the point a quotient has more than what is divided.
    pub more_digits: u8,
    /// What functions read of the variables.
    functions: Arc<Settings>,
    /// What SET timestamp has given, in microseconds.
    clock: Option<i64>,
    pub lock_mode: LockMode,
    /// How long a statement waits for the lock of a row.
    pub lock_wait: Duration,
    /// innodb_snapshot_isolation
    pub snapshot: bool,
    pub select_limit: u64,
    /// Of warnings that are kept.
    pub most_warnings: usize,
    /// Notes are kept.
    pub with_notes: bool,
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
    /// Of AUTO_INCREMENT for SHOW CREATE TABLE, 0 if the table has none.
    pub next_number: u64,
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
    /// What the session may do.
    pub access: Access,
}

/// The variables that have fields in `Vars`.
const FIELDS: [&str; 24] = [
    "div_precision_increment",
    "cte_max_recursion_depth",
    "max_recursive_iterations",
    "group_concat_max_len",
    "default_week_format",
    "block_encryption_mode",
    "long_query_time",
    "max_statement_time",
    "max_execution_time",
    "sql_mode",
    "autocommit",
    "transaction_isolation",
    "transaction_read_only",
    "completion_type",
    "collation_connection",
    "time_zone",
    "fundb_lock_mode",
    "innodb_lock_wait_timeout",
    "innodb_snapshot_isolation",
    "sql_select_limit",
    "max_error_count",
    "sql_notes",
    "timestamp",
    "last_insert_id",
];

/// A number of seconds.
fn seconds(v: &Value) -> Duration {
    Duration::from_secs_f64(v.as_float())
}

fn level_of(name: &str) -> Option<u8> {
    let at = LEVELS.iter().position(|l| l.eq_ignore_ascii_case(name))?;
    Some(at as u8)
}

/// Microseconds since 1970.
pub fn clock() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_micros() as i64)
}

/// A value for a variable that is right.
pub struct Change {
    variable: &'static Variable,
    value: OwnedValue,
    scope: Scope,
}

impl Vars {
    /// Fails if the definitions say that nobody may change anything.
    pub(crate) fn may_change(&self, c: &Catalog) -> Result<()> {
        let name = "super_read_only";
        if c.settings.get(name).is_some_and(|s| s.value == "1") && self.find(name).is_ok() {
            let text = "The MySQL server is running with the --super-read-only option so it cannot \
                execute this statement";
            return Err(error(1290, text));
        }
        Ok(())
    }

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
        let compat = globals.compat();
        let mut v = Vars {
            globals: globals.clone(),
            began: lock(&globals.last).stored.clone(),
            settings: HashMap::new(),
            autocommit: true,
            level: 2,
            next_level: None,
            read_only: false,
            next_read_only: None,
            completion: 0,
            collation: DEFAULT_COLLATION,
            text: Collation::IgnoreCase,
            schema_collation: None,
            modes: Arc::new(Modes::default().of(compat)),
            zone: TimeZone::UTC,
            more_digits: 4,
            functions: Arc::default(),
            clock: None,
            lock_mode: LockMode::Pessimistic,
            lock_wait: Duration::from_secs(50),
            snapshot: false,
            select_limit: u64::MAX,
            most_warnings: 1024,
            with_notes: true,
            most_rounds: 1000,
            shared: Arc::default(),
            warnings: vec![],
            warned: 0,
            last: (0, 0),
            notes: vec![],
            next_number: 0,
            slow_after: Duration::from_secs(10),
            select_time: Duration::ZERO,
            statement_time: Duration::ZERO,
            stats: None,
            own: Own::default(),
            cipher: None,
            access: Access::everything("", ""),
        };
        for name in FIELDS {
            if let Some(x) = v.table().find(name) {
                let value = v.globals.value_in(x, &v.began);
                v.apply(x, value)?;
            }
        }
        Ok(v)
    }

    fn table(&self) -> &'static Table {
        Table::of(self.modes.compat)
    }

    /// Finds a variable of the mode. Names are in lower case.
    pub fn find(&self, name: &str) -> Result<&'static Variable> {
        self.table().find(name).ok_or_else(|| unknown(name))
    }

    /// Where the tables of the server are.
    pub fn keyspace(&self) -> &Keyspace {
        static NONE: LazyLock<Keyspace> = LazyLock::new(|| Keyspace::new(""));
        self.stats.as_ref().map_or(&NONE, |s| s.db.keyspace())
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

    /// How many sessions the account can have, 0 without a limit of its own.
    pub fn limit_sessions(&mut self, most: i64) {
        if most > 0 {
            self.settings.insert(MOST_SESSIONS, number(most as u64));
        }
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

    /// The value of a variable that has no field.
    fn setting(&self, v: &Variable) -> OwnedValue {
        match self.settings.get(v.base) {
            Some(set) => set.clone(),
            None if v.base == MOST_SESSIONS => self.globals.value(v, self.modes.compat),
            None => self.globals.value_in(v, &self.began),
        }
    }

    pub fn number(&self, name: &str) -> u64 {
        self.system(name, false).map_or(0, |v| v.get().n)
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.number(name) != 0
    }

    /// The collation that a statement means for what it stores. What latin1 and ascii have fits
    /// into utf8mb4, which stands in for them.
    pub fn stored_as(&mut self, name: &str) -> Result<Collation> {
        let maria = self.modes.is_maria();
        let found = match name.contains('_') {
            true => charset::collation(name, maria).ok_or_else(|| charset::unknown_collation(name)),
            false => charset::charset(name, maria).ok_or_else(|| charset::unknown_charset(name)),
        }?;
        let (c, instead) = match found.name {
            "latin1_swedish_ci" | "latin1_general_ci" | "ascii_general_ci" => {
                (Collation::IgnoreCase, DEFAULT_COLLATION)
            }
            "latin1_bin" | "ascii_bin" => (Collation::BinaryPad, "utf8mb4_bin"),
            "binary" => {
                let what = format!("the character set or collation {name}");
                return Err(unsupported(what));
            }
            _ => return charset::used_for(found),
        };
        self.note(
            crate::error::code::UNKNOWN,
            format!("FunDB uses {instead} instead of {name}"),
        );
        Ok(c)
    }

    /// SET NAMES, and SET CHARACTER SET if `all` is not set.
    pub fn set_names(&mut self, charset: &str, collation: Option<&str>, all: bool) -> Result<()> {
        let maria = self.modes.is_maria();
        let default = charset.eq_ignore_ascii_case("default");
        let charset = if default { "utf8mb4" } else { charset };
        let of = charset::charset(charset, maria);
        let of = of.ok_or_else(|| charset::unknown_charset(charset))?;
        let of = match collation {
            None => of,
            Some(name) => {
                let c = charset::collation(name, maria);
                let c = c.ok_or_else(|| charset::unknown_collation(name))?;
                if c.charset() != of.charset() {
                    let (c, of) = (c.name, of.charset());
                    let text = format!("COLLATION '{c}' is not valid for CHARACTER SET '{of}'");
                    return Err(error(1253, text));
                }
                c
            }
        };
        if !matches!(of.charset(), "utf8mb4" | "utf8mb3" | "binary") {
            return Err(unsupported(format!("the character set {charset}")));
        }
        for name in ["character_set_client", "character_set_results"] {
            self.settings.insert(name, text(of.charset()));
        }
        match all {
            true => self.set_collation(of),
            false => {
                self.set_collation(charset::collation(self.schema_collation(), maria).unwrap_or(of))
            }
        }
    }

    fn set_collation(&mut self, c: &'static charset::Named) -> Result<()> {
        (self.text, self.collation) = (charset::used_for(c)?, c.name);
        Ok(())
    }

    /// The collation of the current database, or that of the server.
    fn schema_collation(&self) -> &'static str {
        self.schema_collation.unwrap_or_else(|| {
            let server = self.find("collation_server").map(|v| self.setting(v));
            let name = server.map(|v| text_of(&v.get())).unwrap_or_default();
            charset::collation(&name, self.modes.is_maria()).map_or(DEFAULT_COLLATION, |c| c.name)
        })
    }

    /// Finds out what SET to `v` means, or to the default without it. The caller applies it, or
    /// stores it if it is global.
    pub fn checked(&mut self, name: &str, v: Option<&Value>, scope: Scope) -> Result<Change> {
        let x = self.find(name)?;
        let global = scope != Scope::Session;
        let say = |code, text: &str| Err(error(code, format!("Variable '{name}' is a {text}")));
        match x.reach {
            _ if x.read_only => return say(1238, "read only variable"),
            Reach::Session if global => {
                return say(1228, "SESSION variable and can't be used with SET GLOBAL");
            }
            Reach::Global if !global => {
                return say(1229, "GLOBAL variable and should be set with SET GLOBAL");
            }
            _ => {}
        }
        if x.held && !global {
            let text = format!(
                "SESSION variable '{name}' is read-only. Use SET GLOBAL to assign the value"
            );
            return Err(error(1621, text));
        }
        if v.is_none() && x.no_default {
            let text = format!("Variable '{name}' doesn't have a default value");
            return Err(error(1230, text));
        }
        self.notes.extend(x.note());
        let maria = self.modes.is_maria();
        let value = match v {
            None if global => x.default.clone(),
            None => self.globals.value(x, self.modes.compat),
            Some(v) => match self.named(x, v)? {
                Some(v) => v,
                None => match x.form {
                    Form::Switches(list) => {
                        let now = self.system(name, global)?;
                        text(&x.switched_from(list, &text_of(&now.get()), v, x.name)?)
                    }
                    _ => x.convert(v, maria, &mut self.notes)?,
                },
            },
        };
        let same = |a: &OwnedValue| text_of(&a.get()).eq_ignore_ascii_case(&text_of(&value.get()));
        // Clients often set what is already the case.
        if x.stays && !same(&x.default) {
            return Err(unsupported(format!("changing the variable {name}")));
        }
        Ok(Change {
            variable: x,
            value,
            scope,
        })
    }

    /// The value for variables that take names which are not in the table.
    fn named(&mut self, x: &Variable, v: &Value) -> Result<Option<OwnedValue>> {
        let maria = self.modes.is_maria();
        let words = text_of(v);
        let by_name = v.is_text();
        if v.is_null() || !by_name && !v.is_integer() {
            return Ok(None);
        }
        Ok(Some(match x.base {
            "sql_mode" => {
                let compat = self.modes.compat;
                let m = match v.is_integer() {
                    true if words.starts_with('-') => return Err(wrong_value("sql_mode", &words)),
                    true => Modes::from_bits(v.n, compat)?,
                    false => Modes::parse(&words, compat)?,
                };
                if m.is_mixed() && !maria {
                    self.note(3135, MIXED);
                }
                text(&m.text)
            }
            "time_zone" if by_name => {
                if zone_named(words.as_bytes()).is_none() {
                    let text = format!("Unknown or incorrect time zone: '{words}'");
                    return Err(error(1298, text));
                }
                text(&words)
            }
            "default_storage_engine" | "default_tmp_storage_engine" if by_name => {
                crate::ddl::check_engine(&words)?;
                x.default.clone()
            }
            "character_set_client"
            | "character_set_connection"
            | "character_set_results"
            | "character_set_server" => {
                let found = match by_name {
                    true => charset::charset(&words, maria),
                    false => charset::collation_with(v.n, maria),
                };
                let c = found.ok_or_else(|| charset::unknown_charset(&words))?;
                match x.base {
                    "character_set_server" => _ = self.stored_as(c.charset())?,
                    _ if matches!(c.charset(), "utf8mb4" | "utf8mb3") => {}
                    "character_set_results" if c.charset() == "binary" => {}
                    _ => return Err(unsupported(format!("the character set {}", c.charset()))),
                }
                text(c.charset())
            }
            "collation_connection" | "collation_server" => {
                let found = match by_name {
                    true => charset::collation(&words, maria),
                    false => charset::collation_with(v.n, maria),
                };
                let c = found.ok_or_else(|| charset::unknown_collation(&words))?;
                match x.base {
                    "collation_server" => _ = self.stored_as(c.name)?,
                    _ => _ = charset::used_for(c)?,
                }
                text(c.name)
            }
            _ => return Ok(None),
        }))
    }

    /// Gives a variable of the session its new value, or returns what is to be stored for all.
    /// The caller ends an open transaction if this turns autocommit on.
    pub fn change(&mut self, c: Change) -> Result<Option<Vec<(&'static str, OwnedValue)>>> {
        if c.scope == Scope::Session {
            return self.apply(c.variable, c.value).map(|()| None);
        }
        let mut all = vec![];
        let maria = self.modes.is_maria();
        let words = text_of(&c.value.get());
        // Each of the two means the other.
        match c.variable.base {
            "character_set_server" => {
                let of = charset::charset(&words, maria).map_or(DEFAULT_COLLATION, |c| c.name);
                all.push(("collation_server", text(of)));
            }
            "collation_server" => {
                let of = words.split('_').next().unwrap_or_default();
                all.push(("character_set_server", text(of)));
            }
            _ => {}
        }
        all.push((c.variable.base, c.value));
        Ok(Some(all))
    }

    /// Gives a variable of the session a value that is right.
    fn apply(&mut self, x: &'static Variable, value: OwnedValue) -> Result<()> {
        let v = value.get();
        let words = text_of(&v);
        let maria = self.modes.is_maria();
        Arc::make_mut(&mut self.functions).change(x.base, &v);
        match x.base {
            "sql_mode" => {
                self.modes = Arc::new(Modes::parse(&words, self.modes.compat)?);
                return Ok(());
            }
            "autocommit" => {
                self.autocommit = v.n != 0;
                return Ok(());
            }
            "transaction_isolation" => {
                self.level = level_of(&words).ok_or_else(|| wrong_value(x.name, &words))?;
                return Ok(());
            }
            "transaction_read_only" => {
                self.read_only = v.n != 0;
                return Ok(());
            }
            "completion_type" => {
                let all = ["NO_CHAIN", "CHAIN", "RELEASE"];
                self.completion = all.iter().position(|c| *c == words).unwrap_or(0) as u8;
            }
            "timestamp" => {
                let f = v.as_float();
                if !maria && f > i32::MAX as f64 {
                    return Err(wrong_value(x.name, &words));
                }
                self.clock = (f != 0.0).then(|| (f * 1e6).round() as i64);
                return Ok(());
            }
            "last_insert_id" => {
                lock(&self.shared).last_insert_id = v.n;
                return Ok(());
            }
            "fundb_lock_mode" => {
                self.lock_mode = match &words[..] {
                    "LOCAL" => LockMode::Local,
                    "OPTIMISTIC" => LockMode::Optimistic,
                    _ => LockMode::Pessimistic,
                }
            }
            "innodb_lock_wait_timeout" => self.lock_wait = Duration::from_secs(v.n),
            "innodb_snapshot_isolation" => self.snapshot = v.n != 0,
            "long_query_time" => self.slow_after = seconds(&v),
            "max_statement_time" => self.statement_time = seconds(&v),
            "max_execution_time" => self.select_time = Duration::from_millis(v.n),
            "sql_select_limit" => self.select_limit = v.n,
            "cte_max_recursion_depth" | "max_recursive_iterations" => self.most_rounds = v.n,
            "div_precision_increment" => self.more_digits = v.n as u8,
            "max_error_count" => self.most_warnings = v.n as usize,
            "sql_notes" => self.with_notes = v.n != 0,
            "time_zone" => self.zone = zone_named(words.as_bytes()).unwrap_or(TimeZone::UTC),
            "character_set_connection" => {
                let c = charset::charset(&words, maria);
                return self.set_collation(c.ok_or_else(|| charset::unknown_charset(&words))?);
            }
            "collation_connection" => {
                let c = charset::collation(&words, maria);
                return self.set_collation(c.ok_or_else(|| charset::unknown_collation(&words))?);
            }
            "character_set_server" => {
                let c = charset::charset(&words, maria).map_or(DEFAULT_COLLATION, |c| c.name);
                self.settings.insert("collation_server", text(c));
            }
            "collation_server" => {
                let set = words.split('_').next().unwrap_or_default();
                self.settings.insert("character_set_server", text(set));
            }
            _ => {}
        }
        self.settings.insert(x.base, value);
        Ok(())
    }

    /// SET of a variable of the session, for the server itself and for tests.
    pub fn set(&mut self, name: &str, v: Option<&Value>) -> Result<()> {
        let c = self.checked(name, v, Scope::Session)?;
        self.change(c).map(|_| ())
    }

    /// What hints have to set again after the statement.
    pub fn keep(&self, name: &str) -> Result<Change> {
        let variable = self.find(name)?;
        Ok(Change {
            variable,
            value: self.system(name, false)?,
            scope: Scope::Session,
        })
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
        let all = self.table().all.iter();
        let all = all.filter(|v| !global || v.reach != Reach::Session);
        all.map(|v| Ok((v.name, v.form.shown(&self.value(v, global).get()))))
            .collect()
    }

    fn value(&self, v: &Variable, global: bool) -> OwnedValue {
        if global || v.reach == Reach::Global {
            return self.globals.value(v, self.modes.compat);
        }
        match v.base {
            "autocommit" => truth(self.autocommit),
            "transaction_isolation" => text(LEVELS[self.level as usize % LEVELS.len()]),
            "transaction_read_only" => truth(self.read_only),
            "collation_connection" => text(self.collation),
            "character_set_connection" => {
                text(self.collation.split('_').next().unwrap_or_default())
            }
            "collation_database" => text(self.schema_collation()),
            "character_set_database" => text(
                self.schema_collation()
                    .split('_')
                    .next()
                    .unwrap_or_default(),
            ),
            "sql_mode" => text(&self.modes.text),
            "timestamp" => Value::float(self.now() as f64 / 1e6).to_owned(),
            "last_insert_id" => Value::uint(lock(&self.shared).last_insert_id).to_owned(),
            "pseudo_thread_id" => number(lock(&self.shared).id),
            "warning_count" => number(self.last.0),
            "error_count" => number(self.last.1),
            _ => self.setting(v),
        }
    }
}

const MIXED: &str = "'NO_ZERO_DATE', 'NO_ZERO_IN_DATE' and 'ERROR_FOR_DIVISION_BY_ZERO' sql \
    modes should be used with strict mode. They will be merged with strict mode in a future release.";

impl Variables for Vars {
    fn system(&self, name: &str, global: bool) -> Result<OwnedValue> {
        let v = self.find(name)?;
        if global && v.reach == Reach::Session {
            let text = format!("Variable '{name}' is a SESSION variable");
            return Err(error(1238, text));
        }
        Ok(self.value(v, global))
    }

    fn system_type(&self, name: &str, v: &Value) -> Type {
        let maria = self.modes.is_maria();
        let t = Type::of_value(v);
        match self.find(name).map(|v| v.form) {
            Ok(Form::Flag) => t.length(1),
            Ok(Form::Int { .. }) => t.length(21),
            Ok(Form::Float { .. }) => Type { scale: 6, ..t }.length(if maria { 21 } else { 23 }),
            _ => {
                let length = if maria { t.length.max(1) } else { LONGEST };
                Type {
                    not_null: false,
                    width: Some(ColumnType::Varchar),
                    ..Type::of(Kind::String).length(length)
                }
            }
        }
    }

    fn of_session(&self, name: &str) -> Result<OwnedValue> {
        if self.find(name)?.reach == Reach::Global {
            let text = format!("Variable '{name}' is a GLOBAL variable");
            return Err(error(1238, text));
        }
        self.system(name, false)
    }

    fn rows_of(&self, b: &Binder, schema: &str, name: &str) -> Result<Option<Source>> {
        listing::table(self, b, schema, name)
    }

    fn rights(&self) -> Option<&Arc<Rights>> {
        Some(self.access.rights())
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
        v.set("autocommit", Some(&Value::string(b"off"))).unwrap();
        assert!(!v.autocommit);
        assert_eq!(shown(&v, "autocommit"), "0");
        v.set("sort_buffer_size", Some(&Value::int(1))).unwrap();
        assert_eq!(
            (shown(&v, "sort_buffer_size").as_str(), v.notes.len()),
            ("32768", 1)
        );
        v.set("sort_buffer_size", None).unwrap();
        assert_eq!(shown(&v, "sort_buffer_size"), "262144");
        v.set("sql_mode", Some(&Value::string(b"ansi"))).unwrap();
        assert!(v.modes.ansi_quotes);
        v.set("collation_connection", Some(&Value::int(46)))
            .unwrap();
        assert_eq!(shown(&v, "character_set_connection"), "utf8mb4");
        assert_eq!(v.text, Collation::BinaryPad);
        for (name, value, code) in [
            ("nothing", "1", "1193"),
            ("version", "1", "1238"),
            ("port", "1", "1238"),
            ("sql_mode", "x", "1231"),
            ("sort_buffer_size", "1", "1232"),
            ("time_zone", "+15:00", "1298"),
            ("character_set_client", "latin", "1115"),
            ("max_error_count", "x", "1232"),
            ("max_allowed_packet", "x", "1621"),
            ("max_connections", "x", "1229"),
            ("insert_id", "x", "1232"),
        ] {
            let e = v
                .set(name, Some(&Value::string(value.as_bytes())))
                .unwrap_err();
            assert!(format!("{e:?}").contains(code), "{name}: {e:?}");
        }
        assert!(v.all(false).unwrap().len() > 600);
        assert!(v.all(true).unwrap().len() > 600);
    }

    #[test]
    fn sessions_begin_with_global_values() {
        let globals = Arc::<Globals>::default();
        let mut c = Catalog::default();
        let mut stored = Stored::new();
        for (name, value) in [
            ("transaction_isolation", "READ-COMMITTED"),
            (COMPATIBILITY, "mariadb"),
            ("sort_buffer_size", "40960"),
        ] {
            let value = Setting {
                value: value.into(),
                ..Setting::default()
            };
            stored.insert(name.into(), value);
        }
        c.settings = Arc::new(stored);
        let before = Vars::new(&globals).unwrap();
        globals.follow(&c);
        let v = Vars::new(&globals).unwrap();
        assert_eq!((v.level, before.level), (1, 2));
        assert!(v.modes.is_maria() && v.snapshot && v.most_warnings == 64);
        assert_eq!(shown(&v, "sort_buffer_size"), "40960");
        assert_eq!(shown(&before, "sort_buffer_size"), "262144");
        assert_eq!(shown(&v, "tx_isolation"), "READ-COMMITTED");
        assert_eq!(shown(&v, "collation_connection"), "utf8mb4_uca1400_ai_ci");
    }

    #[test]
    fn zones() {
        let known = ["SYSTEM", "+05:30", "-3:00", "Europe/Paris", "utc", "+14:00"];
        assert!(known.iter().all(|z| zone_named(z.as_bytes()).is_some()));
        let unknown = [
            "+14:01",
            "-14:00",
            "Europe/Nowhere",
            "+5",
            "",
            "+05:60",
            "+ 5:00",
        ];
        assert!(unknown.iter().all(|z| zone_named(z.as_bytes()).is_none()));
    }
}
