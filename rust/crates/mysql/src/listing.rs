//! Rows that the server makes itself: for SHOW, and the tables of `information_schema`.
//!
//! A new table of `information_schema` is an entry in `TABLES`.

use crate::accounts::show;
use crate::ddl::view;
use crate::describe::{
    self, CHARSET, ENGINE, KeyPart, escaped, has_collation, key_parts, type_name,
};
use crate::error::{error, no_such_table, unknown_schema, unsupported};
use crate::functions::local_value;
use crate::query::{Source, SourceColumn, What};
use crate::scope::Binder;
use crate::stats::tables;
use crate::types::Type;
use crate::variables::{DEFAULT_COLLATION, Vars, tables as settings};
use fundb_collate::Collation;
use fundb_engine::Result;
use fundb_parser::{ShowStmt, ShowStmtType};
use fundb_store::accounts::privilege;
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::table::Table;
use fundb_store::{Catalog, Kind, OwnedValue, Value, datetime};
use jiff::tz::TimeZone;
use std::borrow::Cow;
use std::sync::Arc;

pub const SCHEMA: &str = "information_schema";

/// A value of a listing.
pub(crate) enum Cell {
    Null,
    Text(String),
    Number(i64),
    Float(f64),
    Value(OwnedValue),
}

impl From<&str> for Cell {
    fn from(s: &str) -> Cell {
        Cell::Text(s.into())
    }
}

impl From<String> for Cell {
    fn from(s: String) -> Cell {
        Cell::Text(s)
    }
}

impl From<usize> for Cell {
    fn from(n: usize) -> Cell {
        Cell::Number(n as i64)
    }
}

impl From<u64> for Cell {
    fn from(n: u64) -> Cell {
        Cell::Number(n.min(i64::MAX as u64) as i64)
    }
}

impl From<u32> for Cell {
    fn from(n: u32) -> Cell {
        Cell::Number(n as i64)
    }
}

impl<T: Into<Cell>> From<Option<T>> for Cell {
    fn from(v: Option<T>) -> Cell {
        v.map_or(Cell::Null, Into::into)
    }
}

macro_rules! row {
    ($($v:expr),* $(,)?) => { vec![$(Cell::from($v)),*] };
}
pub(crate) use row;

/// Rows with their columns. The names of columns with integers end in `#`, those of floating
/// point numbers in `~`, those of times in `@`.
pub struct Listing {
    names: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

impl Listing {
    pub(crate) fn new(names: &str, rows: Vec<Vec<Cell>>) -> Listing {
        let names = names.split_whitespace().map(str::to_string).collect();
        Listing { names, rows }
    }

    /// Gives a column a name with spaces.
    pub(crate) fn rename(mut self, i: usize, name: impl Into<String>) -> Listing {
        self.names[i] = name.into();
        self
    }

    pub fn source(self, schema: &str, name: &str) -> Source {
        let mut columns: Vec<SourceColumn> = vec![];
        for (i, n) in self.names.iter().enumerate() {
            let longest = self.rows.iter().map(|r| match &r[i] {
                Cell::Text(t) => t.chars().count() as u32,
                _ => 0,
            });
            let t = match n.chars().last() {
                Some('#') => Type::of(Kind::Int),
                Some('~') => Type::of(Kind::Float),
                Some('@') => Type::of(Kind::Datetime),
                _ => Type::of(Kind::String).length(longest.max().unwrap_or(0).max(64)),
            };
            columns.push(SourceColumn::new(n.trim_end_matches(['#', '~', '@']), t));
        }
        let owned = |c: Cell| match c {
            Cell::Null => Value::NULL.to_owned(),
            Cell::Text(s) => Value::string(s.as_bytes())
                .collated(Collation::IgnoreCase)
                .to_owned(),
            Cell::Number(n) => Value::int(n).to_owned(),
            Cell::Float(n) => Value::float(n).to_owned(),
            Cell::Value(v) => v,
        };
        let rows = self.rows.into_iter();
        let rows = rows.map(|r| r.into_iter().map(owned).collect()).collect();
        Source::new(name, schema, What::Rows(rows), columns)
    }
}

fn yes_no(b: bool) -> &'static str {
    if b { "YES" } else { "NO" }
}

/// The tables of a database, or of all, in the order of their names.
pub(crate) fn tables_of<'c>(c: &'c Catalog, schema: Option<&str>) -> Vec<&'c Arc<Table>> {
    let wanted = |t: &&Arc<Table>| schema.is_none_or(|s| t.schema == s);
    let all = c.schemas.values().flat_map(|s| s.tables.values());
    let mut out: Vec<_> = all.filter(wanted).collect();
    out.sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
    out
}

type Make = fn(&Vars, &Catalog) -> Result<Listing>;

/// The tables of `information_schema`.
const TABLES: &[(&str, Make)] = &[
    ("SCHEMATA", schemata),
    ("TABLES", table_rows),
    ("COLUMNS", column_rows),
    ("VIEWS", views),
    ("STATISTICS", statistics),
    ("TABLE_CONSTRAINTS", constraints),
    ("CHECK_CONSTRAINTS", checks),
    ("KEY_COLUMN_USAGE", key_usage),
    ("REFERENTIAL_CONSTRAINTS", referential),
    ("ENGINES", engines),
    ("COLLATIONS", collations),
    ("CHARACTER_SETS", charsets),
    ("PROCESSLIST", tables::process_rows),
    ("GLOBAL_STATUS", tables::global_status),
    ("SESSION_STATUS", tables::session_status),
    ("FUNDB_STATEMENTS", tables::statements),
    ("FUNDB_LOCK_WAITS", tables::lock_waits),
    ("FUNDB_ACCOUNTS", crate::usage::accounts),
    ("FUNDB_ACCOUNT_USAGE", crate::usage::account_hours),
    ("USER_PRIVILEGES", show::user_privileges),
    ("SCHEMA_PRIVILEGES", show::schema_privileges),
    ("TABLE_PRIVILEGES", show::table_privileges),
    ("COLUMN_PRIVILEGES", show::column_privileges),
    ("USER_ATTRIBUTES", show::user_attributes),
    ("ENABLED_ROLES", show::enabled_roles),
    ("APPLICABLE_ROLES", show::applicable_roles),
    (
        "ADMINISTRABLE_ROLE_AUTHORIZATIONS",
        show::administrable_roles,
    ),
    ("ROLE_TABLE_GRANTS", show::role_table_grants),
    ("ROLE_COLUMN_GRANTS", show::role_column_grants),
    ("ROLE_ROUTINE_GRANTS", show::role_routine_grants),
];

/// The tables of `performance_schema`.
const PERFORMANCE: &[(&str, Make)] = &[
    ("global_variables", settings::global_variables),
    ("session_variables", settings::session_variables),
    ("variables_info", settings::info),
    ("variables_metadata", settings::metadata),
    ("persisted_variables", settings::persisted),
    (tables::DIGESTS, tables::digests),
    ("table_io_waits_summary_by_table", tables::table_uses),
    ("table_io_waits_summary_by_index_usage", tables::index_uses),
    ("processlist", tables::process_rows),
    ("global_status", tables::global_status),
    ("session_status", tables::session_status),
];

/// Whether the tables of a database are measured values.
pub fn is_measured(schema: &str) -> bool {
    schema.eq_ignore_ascii_case("performance_schema")
}

/// A table that is not stored, if `schema` has such tables.
pub fn table(vars: &Vars, b: &Binder, schema: &str, name: &str) -> Result<Option<Source>> {
    let rights = vars.access.rights();
    let shown = rights.visible(&b.catalog, vars.keyspace());
    if is_measured(schema) {
        let found = PERFORMANCE.iter().find(|t| t.0.eq_ignore_ascii_case(name));
        let Some((name, make)) = found else {
            return Err(unsupported(format!("the table {schema}.{name}")));
        };
        return Ok(Some(make(vars, &shown)?.source(schema, name)));
    }
    if schema == "mysql" && b.catalog.table(schema, name).is_none() {
        let name = name.to_lowercase();
        if let Some(g) = b.guard(schema, &name) {
            g.need(privilege::SELECT)?;
        }
        let found = show::table(vars, &b.catalog, &name);
        return Ok(found.map(|l| l.source(schema, &name)));
    }
    if !schema.eq_ignore_ascii_case(SCHEMA) {
        return Ok(None);
    }
    let upper = name.to_ascii_uppercase();
    let Some((_, make)) = TABLES.iter().find(|t| t.0 == upper) else {
        return Err(unsupported(format!("the table {SCHEMA}.{upper}")));
    };
    Ok(Some(make(vars, &shown)?.source(SCHEMA, &upper)))
}

fn schemata(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    let mut names: Vec<_> = c.schemas.iter().collect();
    names.sort_by_key(|(n, _)| n.to_string());
    let none = Option::<&str>::None;
    rows.push(row!["def", SCHEMA, CHARSET, DEFAULT_COLLATION, none, "NO"]);
    for (name, s) in names {
        let collation = s.def.collation.0.name();
        rows.push(row![
            "def",
            name.to_string(),
            CHARSET,
            collation,
            none,
            "NO"
        ]);
    }
    let names = "CATALOG_NAME SCHEMA_NAME DEFAULT_CHARACTER_SET_NAME DEFAULT_COLLATION_NAME \
        SQL_PATH DEFAULT_ENCRYPTION";
    Ok(Listing::new(names, rows))
}

/// What SHOW TABLE STATUS has from the engine to the comment. Sizes are not known yet.
fn status_of(t: &Table) -> Vec<Cell> {
    let none = || Cell::Null;
    if t.def.view.is_some() {
        let mut row: Vec<Cell> = (0..16).map(|_| none()).collect();
        row.push("VIEW".into());
        return row;
    }
    let created = Cell::Value(datetime::from_micros(t.def.created.0, 0).to_owned());
    let mut row = row![ENGINE, 10_u32, "Dynamic"];
    row.extend((0..5).map(|_| none())); // rows, average, data, limit, indexes
    row.push(Cell::Number(0));
    row.extend([none(), created, none(), none()]);
    row.extend(row![t.def.collation.0.name()]);
    row.extend([none(), "".into(), t.def.comment.clone().into()]);
    row
}

const STATUS: &str = "ENGINE VERSION# ROW_FORMAT TABLE_ROWS# AVG_ROW_LENGTH# DATA_LENGTH# \
    MAX_DATA_LENGTH# INDEX_LENGTH# DATA_FREE# AUTO_INCREMENT# CREATE_TIME@ UPDATE_TIME@ \
    CHECK_TIME@ TABLE_COLLATION CHECKSUM# CREATE_OPTIONS TABLE_COMMENT";

fn kind_of(t: &Table) -> &'static str {
    match t.def.view.is_some() {
        true => "VIEW",
        false => "BASE TABLE",
    }
}

fn table_rows(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        let mut row = row!["def", &t.schema[..], &t.name[..], kind_of(t)];
        row.extend(status_of(t));
        rows.push(row);
    }
    for (name, _) in TABLES {
        let mut row = row!["def", SCHEMA, *name, "SYSTEM VIEW"];
        row.extend((0..17).map(|_| Cell::Null));
        rows.push(row);
    }
    let names = format!("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME TABLE_TYPE {STATUS}");
    Ok(Listing::new(&names, rows))
}

/// From DATA_TYPE to COLLATION_NAME.
fn type_cells(c: &Column) -> Vec<Cell> {
    let none = || Option::<u32>::None;
    let full = type_name(c);
    let word = full.split(['(', ' ']).next().unwrap_or_default();
    let of = |chars: Option<u32>, bytes, digits, scale, fraction| {
        let collation = has_collation(c).then(|| c.collation.0.name());
        let charset = collation.map(|_| CHARSET);
        row![
            word, chars, bytes, digits, scale, fraction, charset, collation
        ]
    };
    let digits = |k: ColumnType| match k {
        ColumnType::TinyInt => 3,
        ColumnType::SmallInt => 5,
        ColumnType::MediumInt => 7,
        ColumnType::Int => 10,
        _ if c.unsigned => 20,
        _ => 19,
    };
    match c.kind {
        k if k.is_list() => {
            let n = Type::of_column(c).length;
            of(Some(n), Some(n * 4), none(), none(), none())
        }
        ColumnType::Bit => of(none(), none(), Some(c.length), none(), none()),
        ColumnType::Vector => {
            let bytes = Some(c.length * 4);
            of(bytes, bytes, none(), none(), none())
        }
        ColumnType::Text => of(Some(c.length), Some(c.length), none(), none(), none()),
        k if k.is_text() => {
            let bytes = c.length * if c.binary { 1 } else { 4 };
            of(Some(c.length), Some(bytes), none(), none(), none())
        }
        ColumnType::Decimal => of(none(), none(), Some(c.length), Some(c.scale as u32), none()),
        ColumnType::Float => of(none(), none(), Some(12), none(), none()),
        ColumnType::Double => of(none(), none(), Some(22), none(), none()),
        ColumnType::Time | ColumnType::Datetime | ColumnType::Timestamp => {
            of(none(), none(), none(), none(), Some(c.scale as u32))
        }
        ColumnType::Year => of(none(), none(), none(), none(), none()),
        k if k.is_integer() => of(none(), none(), Some(digits(k)), Some(0), none()),
        _ => of(none(), none(), none(), none(), none()),
    }
}

fn column_rows(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        let privileges = vars.access.rights().on_columns(t);
        let mut position = 0;
        for (i, col) in t.def.columns.iter().enumerate().filter(|(_, c)| !c.hidden) {
            position += 1;
            let mut row = row![
                "def",
                &t.schema[..],
                &t.name[..],
                &col.name[..],
                position as u32
            ];
            row.extend(row![describe::default_of(col), yes_no(!col.not_null)]);
            row.extend(type_cells(col));
            row.extend(row![
                type_name(col),
                describe::key_of(&t.def, i),
                describe::extra(col),
                privileges(&col.name),
                &col.comment[..],
                escaped(&col.generated),
                col.srid,
            ]);
            rows.push(row);
        }
    }
    let names = "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME ORDINAL_POSITION# \
        COLUMN_DEFAULT IS_NULLABLE DATA_TYPE CHARACTER_MAXIMUM_LENGTH# CHARACTER_OCTET_LENGTH# \
        NUMERIC_PRECISION# NUMERIC_SCALE# DATETIME_PRECISION# CHARACTER_SET_NAME COLLATION_NAME \
        COLUMN_TYPE COLUMN_KEY EXTRA PRIVILEGES COLUMN_COMMENT GENERATION_EXPRESSION SRS_ID#";
    Ok(Listing::new(names, rows))
}

/// From COLLATION to EXPRESSION.
fn key_cells(k: &KeyPart) -> Vec<Cell> {
    let none = Option::<u32>::None;
    row![
        match k.kind {
            "BTREE" if k.descends => Some("D"),
            "BTREE" | "SPATIAL" => Some("A"),
            _ => None,
        },
        none,
        k.prefix,
        none,
        if k.column.not_null { "" } else { "YES" },
        k.kind,
        "",
        k.comment,
        yes_no(k.visible),
        k.of().1,
    ]
}

fn statistics(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        for k in key_parts(&t.def) {
            let schema = &t.schema[..];
            let not_unique = !k.unique as u32;
            let mut row = row!["def", schema, &t.name[..], not_unique, schema, k.index];
            row.extend(row![k.number, k.of().0]);
            row.extend(key_cells(&k));
            rows.push(row);
        }
    }
    let names = "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME NON_UNIQUE# INDEX_SCHEMA INDEX_NAME \
        SEQ_IN_INDEX# COLUMN_NAME COLLATION CARDINALITY# SUB_PART# PACKED NULLABLE INDEX_TYPE \
        COMMENT INDEX_COMMENT IS_VISIBLE EXPRESSION";
    Ok(Listing::new(names, rows))
}

fn constraints(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        for k in key_parts(&t.def) {
            if k.unique && k.number == 1 {
                let kind = match k.index {
                    "PRIMARY" => "PRIMARY KEY",
                    _ => "UNIQUE",
                };
                let schema = &t.schema[..];
                rows.push(row![
                    "def",
                    schema,
                    k.index,
                    schema,
                    &t.name[..],
                    kind,
                    "YES"
                ]);
            }
        }
        for k in describe::foreign_keys(&t.def) {
            let (schema, name) = (&t.schema[..], &k.name[..]);
            let row = row![
                "def",
                schema,
                name,
                schema,
                &t.name[..],
                "FOREIGN KEY",
                "YES"
            ];
            rows.push(row);
        }
        for k in describe::checks(&t.def) {
            let schema = &t.schema[..];
            let mut row = row!["def", schema, &k.name[..], schema, &t.name[..], "CHECK"];
            row.push(yes_no(!k.not_enforced).into());
            rows.push(row);
        }
    }
    let names = "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME TABLE_SCHEMA TABLE_NAME \
        CONSTRAINT_TYPE ENFORCED";
    Ok(Listing::new(names, rows))
}

fn checks(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        for k in describe::checks(&t.def) {
            rows.push(row!["def", &t.schema[..], &k.name[..], escaped(&k.expr)]);
        }
    }
    let names = "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME CHECK_CLAUSE";
    Ok(Listing::new(names, rows))
}

fn key_usage(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    let none = || Option::<&str>::None;
    for t in tables_of(c, None) {
        for k in key_parts(&t.def).iter().filter(|k| k.unique) {
            let schema = &t.schema[..];
            let mut row = row!["def", schema, k.index, "def", schema, &t.name[..]];
            row.extend(row![k.of().0, k.number, none(), none(), none(), none()]);
            rows.push(row);
        }
        for k in describe::foreign_keys(&t.def) {
            let schema = &t.schema[..];
            for (i, (&c, parent)) in k.columns.iter().zip(&k.parent).enumerate() {
                let n = i as u64 + 1;
                let mut row = row!["def", schema, &k.name[..], "def", schema, &t.name[..]];
                row.extend(row![&t.def.columns[c].name[..], n, n]);
                row.extend(row![&k.schema[..], &k.table[..], &parent[..]]);
                rows.push(row);
            }
        }
    }
    let names = "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME TABLE_CATALOG TABLE_SCHEMA \
        TABLE_NAME COLUMN_NAME ORDINAL_POSITION# POSITION_IN_UNIQUE_CONSTRAINT# \
        REFERENCED_TABLE_SCHEMA REFERENCED_TABLE_NAME REFERENCED_COLUMN_NAME";
    Ok(Listing::new(names, rows))
}

fn referential(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        for k in describe::foreign_keys(&t.def) {
            let parent = c.table(&k.schema, &k.table);
            let unique = parent.and_then(|p| {
                let columns = crate::links::referred(k, &p.def)?;
                crate::links::unique_key(&p.def, &columns)
            });
            let rule = |on: &str| match on {
                "" => "NO ACTION".to_string(),
                on => on.to_string(),
            };
            let mut row = row![
                "def",
                &t.schema[..],
                &k.name[..],
                "def",
                &k.schema[..],
                unique
            ];
            row.extend(row!["NONE", rule(&k.on_update), rule(&k.on_delete)]);
            row.extend(row![&t.name[..], &k.table[..]]);
            rows.push(row);
        }
    }
    let names = "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME UNIQUE_CONSTRAINT_CATALOG \
        UNIQUE_CONSTRAINT_SCHEMA UNIQUE_CONSTRAINT_NAME MATCH_OPTION UPDATE_RULE DELETE_RULE \
        TABLE_NAME REFERENCED_TABLE_NAME";
    Ok(Listing::new(names, rows))
}

fn views(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        let Some(v) = &t.def.view else { continue };
        let check = if v.check.is_empty() { "NONE" } else { &v.check };
        rows.push(row![
            "def",
            &t.schema[..],
            &t.name[..],
            view::shown(&v.query, None),
            check,
            yes_no(view::can_change(t, v, c)),
            &v.definer[..],
            &v.security[..],
            CHARSET,
            &v.collation[..]
        ]);
    }
    let names = "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME VIEW_DEFINITION CHECK_OPTION \
        IS_UPDATABLE DEFINER SECURITY_TYPE CHARACTER_SET_CLIENT COLLATION_CONNECTION";
    Ok(Listing::new(names, rows))
}

fn engines(_: &Vars, _: &Catalog) -> Result<Listing> {
    let row = row![
        ENGINE,
        "DEFAULT",
        "Distributed key-value store",
        "YES",
        "YES",
        "YES"
    ];
    let names = "ENGINE SUPPORT COMMENT TRANSACTIONS XA SAVEPOINTS";
    Ok(Listing::new(names, vec![row]))
}

fn collations(_: &Vars, _: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for c in Collation::ALL {
        let default = if c.name() == DEFAULT_COLLATION {
            "Yes"
        } else {
            ""
        };
        let pads = matches!(c, Collation::BinaryPad | Collation::IgnoreCasePad);
        let pad = if pads { "PAD SPACE" } else { "NO PAD" };
        let id = crate::fields::collation_id(c) as u32;
        rows.push(row![c.name(), CHARSET, id, default, "Yes", 0_u32, pad]);
    }
    let names = "COLLATION_NAME CHARACTER_SET_NAME ID# IS_DEFAULT IS_COMPILED SORTLEN# \
        PAD_ATTRIBUTE";
    Ok(Listing::new(names, rows))
}

fn charsets(_: &Vars, _: &Catalog) -> Result<Listing> {
    let row = row![CHARSET, DEFAULT_COLLATION, "UTF-8 Unicode", 4_u32];
    let names = "CHARACTER_SET_NAME DEFAULT_COLLATE_NAME DESCRIPTION MAXLEN#";
    Ok(Listing::new(names, vec![row]))
}

/// The table of SHOW CREATE TABLE, if it has an AUTO_INCREMENT column.
pub fn auto_table<'c>(c: &'c Catalog, schema: &str, x: &ShowStmt) -> Option<&'c Arc<Table>> {
    let t = x
        .table
        .as_ref()
        .filter(|_| x.tp == ShowStmtType::CreateTable)?;
    let given = t.schema.o().as_str();
    let schema = if given.is_empty() { schema } else { &given };
    let t = c.table(schema, &t.name.o().as_str())?;
    let auto = t.auto.as_ref()?;
    (!t.def.columns[auto.0].hidden).then_some(t)
}

/// What a SHOW statement lists, before its LIKE and WHERE. LIKE is about the first column.
pub fn show(
    vars: &Vars,
    all: &Arc<Catalog>,
    schema: Option<&str>,
    x: &ShowStmt,
) -> Result<Listing> {
    use ShowStmtType as S;
    let rights = vars.access.rights();
    let c = &rights.visible(all, vars.keyspace());
    let given = x.db_name.as_str();
    let schema = if given.is_empty() {
        schema
    } else {
        Some(&*given)
    };
    let current = || schema.ok_or_else(|| error(1046, "No database selected"));
    let needed = || {
        let s = current()?;
        match all.schemas.contains_key(s) {
            true => rights.need_any(s).map(|()| s),
            false => Ok(s), // the error is that there is none
        }
    };
    let shown = || {
        let t = x
            .table
            .as_ref()
            .ok_or_else(|| unsupported("this SHOW statement"))?;
        let schema = match t.schema.is_empty() {
            true => current()?.to_string(),
            false => t.schema.o().as_str().into_owned(),
        };
        let name = t.name.o().as_str();
        if let Some(g) = rights.guard(&schema, &name) {
            let whole = x.tp == S::CreateTable;
            if !g.has(privilege::TABLE, whole) {
                let command = if whole { "SHOW" } else { "SELECT" };
                return Err(rights.denied_table(command, &schema, &name));
            }
        }
        match c.table(&schema, &name) {
            Some(t) => Ok(t),
            None if c.schemas.contains_key(&schema[..]) => Err(no_such_table(&schema, &name)),
            None => Err(unknown_schema(&schema)),
        }
    };
    Ok(match x.tp {
        S::Warnings | S::Errors => {
            let number = |e: &fundb_parser::Expr| match e {
                fundb_parser::Expr::Value(v) => {
                    let (v, _) = crate::bind::literal(v, Collation::Binary)?;
                    Ok(v.get().as_int() as usize)
                }
                _ => Err(unsupported("this LIMIT")),
            };
            let mut rows = vec![];
            for w in &vars.warnings {
                let level = match w.code & crate::convert::NOTE != 0 {
                    true => "Note",
                    false if w.code & ERROR != 0 => "Error",
                    false => "Warning",
                };
                if x.tp == S::Warnings || level == "Error" {
                    rows.push(row![level, w.code & 0xffff, &w.text[..]]);
                }
            }
            if x.count_warnings_or_errors {
                let of = if x.tp == S::Errors {
                    "error"
                } else {
                    "warning"
                };
                let n = if x.tp == S::Errors {
                    vars.last.1
                } else {
                    vars.last.0
                };
                let name = format!("@@session.{of}_count#");
                return Ok(Listing::new("n#", vec![row![n as usize]]).rename(0, name));
            }
            if let Some(l) = &x.show_profile_limit {
                let skip = l.offset.as_ref().map_or(Ok(0), number)?;
                let count = number(&l.count)?;
                rows = rows.into_iter().skip(skip).take(count).collect();
            }
            Listing::new("Level Code# Message", rows)
        }
        S::Variables => {
            let all = vars.all(x.global_scope)?;
            let rows = all.into_iter().map(|(n, v)| row![n, v]).collect();
            Listing::new("Variable_name Value", rows)
        }
        S::Status => tables::status_rows(vars, x.global_scope)?
            .rename(0, "Variable_name")
            .rename(1, "Value"),
        S::ProcessList => {
            tables::processes(vars, "Id# User Host db Command Time# State Info", x.full)?
        }
        S::Engines => Listing {
            names: "Engine Support Comment Transactions XA Savepoints"
                .split(' ')
                .map(str::to_string)
                .collect(),
            ..engines(vars, c)?
        },
        S::Collation => Listing {
            names: "Collation Charset Id# Default Compiled Sortlen# Pad_attribute"
                .split(' ')
                .map(str::to_string)
                .collect(),
            ..collations(vars, c)?
        },
        S::Charset => {
            let row = row![CHARSET, "UTF-8 Unicode", DEFAULT_COLLATION, 4_u32];
            Listing::new("Charset Description Default Maxlen#", vec![row])
                .rename(2, "Default collation")
        }
        S::Databases => {
            let mut names: Vec<&str> = c.schemas.keys().map(|n| &n[..]).collect();
            names.push(SCHEMA);
            names.sort();
            Listing::new("Database", names.into_iter().map(|n| row![n]).collect())
        }
        S::Tables | S::TableStatus => {
            let schema = needed()?;
            let own = schema.eq_ignore_ascii_case(SCHEMA);
            if !own && !c.schemas.contains_key(schema) {
                return Err(unknown_schema(schema));
            }
            let list = tables_of(c, Some(schema));
            if x.tp == S::TableStatus {
                let mut rows = vec![];
                for t in list {
                    let mut row = row![&t.name[..]];
                    row.extend(status_of(t));
                    rows.push(row);
                }
                let names = "Name Engine Version# Row_format Rows# Avg_row_length# Data_length# \
                    Max_data_length# Index_length# Data_free# Auto_increment# Create_time@ \
                    Update_time@ Check_time@ Collation Checksum# Create_options Comment";
                return Ok(Listing::new(names, rows));
            }
            let mut rows: Vec<(&str, &str)> =
                list.iter().map(|t| (&t.name[..], kind_of(t))).collect();
            if own {
                rows.extend(TABLES.iter().map(|t| (t.0, "SYSTEM VIEW")));
            }
            let mut title = format!("Tables_in_{schema}");
            if let Some(p) = pattern(x) {
                title += &format!(" ({p})");
            }
            let full = rows.iter().map(|(n, k)| row![*n, *k]);
            let l = match x.full {
                true => Listing::new("name Table_type", full.collect()),
                false => Listing::new("name", rows.iter().map(|(n, _)| row![*n]).collect()),
            };
            l.rename(0, title)
        }
        S::CreateDatabase => {
            if !rights.sees(&given) {
                return Err(rights.denied_here(&given));
            }
            let s = c
                .schemas
                .get(&*given)
                .ok_or_else(|| unknown_schema(&given))?;
            let text = format!(
                "CREATE DATABASE {} /*!40100 DEFAULT CHARACTER SET {CHARSET} COLLATE {} */ \
                 /*!80016 DEFAULT ENCRYPTION='N' */",
                describe::quote_name(&given),
                s.def.collation.0.name()
            );
            Listing::new("Database Create", vec![row![&*given, text]]).rename(1, "Create Database")
        }
        S::CreateView if shown()?.def.view.is_none() => {
            let t = shown()?;
            let text = format!("'{}.{}' is not VIEW", t.schema, t.name);
            return Err(error(1347, text));
        }
        S::CreateTable | S::CreateView if let Some(v) = &shown()?.def.view => {
            let t = shown()?;
            let text = view::create_view(&t.schema, &t.name, v, schema);
            let row = row![&t.name[..], text, CHARSET, &v.collation[..]];
            Listing::new(
                "View Create character_set_client collation_connection",
                vec![row],
            )
            .rename(1, "Create View")
        }
        S::CreateTable => {
            let t = shown()?;
            let mut def = Cow::Borrowed(&*t.def);
            if vars.zone != TimeZone::UTC {
                for c in &mut def.to_mut().columns {
                    if let (ColumnType::Timestamp, Some(v)) = (c.kind, &c.default) {
                        c.default = Some(local_value(&vars.zone, &v.get()).to_owned());
                    }
                }
            }
            let text = describe::create_table(&t.schema, &t.name, &def, vars.next_number);
            Listing::new("Table Create", vec![row![&t.name[..], text]]).rename(1, "Create Table")
        }
        S::Columns => columns(vars, shown()?, x),
        S::Index => {
            let t = shown()?;
            let mut rows = vec![];
            for k in key_parts(&t.def) {
                let mut row = row![&t.name[..], !k.unique as u32, k.index, k.number];
                row.push(k.of().0.into());
                row.extend(key_cells(&k));
                rows.push(row);
            }
            let names = "Table Non_unique# Key_name Seq_in_index# Column_name Collation \
                Cardinality# Sub_part# Packed Null Index_type Comment Index_comment Visible \
                Expression";
            Listing::new(names, rows)
        }
        S::ProcedureStatus | S::FunctionStatus => Listing::new(
            "Db Name Type Language Definer Modified@ Created@ Security_type Comment",
            vec![],
        ),
        S::Triggers => {
            needed()?;
            let names = "Trigger Event Table Statement Timing Created@ sql_mode Definer \
                character_set_client collation_connection Collation";
            Listing::new(names, vec![]).rename(10, "Database Collation")
        }
        S::Events => {
            let names = "Db Name Definer Zone Type At@ Value Field Starts@ Ends@ Status \
                Originator# character_set_client collation_connection Collation";
            Listing::new(names, vec![])
                .rename(3, "Time zone")
                .rename(5, "Execute at@")
                .rename(6, "Interval value")
                .rename(7, "Interval field")
                .rename(14, "Database Collation")
        }
        S::Grants | S::CreateUser | S::Privileges => {
            return show::show(vars, c, schema, x.text.original());
        }
        S::Plugins => Listing::new("Name Status Type Library License", vec![]),
        _ => return Err(unsupported("this SHOW statement")),
    })
}

/// The mark of an error among the warnings of a session.
pub const ERROR: u32 = 1 << 17;

/// Whether it shows the warnings of the statement before it.
pub fn is_about_warnings(x: &ShowStmt) -> bool {
    matches!(x.tp, ShowStmtType::Warnings | ShowStmtType::Errors)
}

/// The text of LIKE, if it is a constant.
pub fn pattern(x: &ShowStmt) -> Option<String> {
    let p = x.pattern.as_ref()?;
    match crate::bind::bare(&p.pattern) {
        fundb_parser::Expr::Value(v) => match v.value() {
            fundb_parser::Value::Str(s) => Some(s.as_str().into_owned()),
            _ => None,
        },
        _ => None,
    }
}

fn columns(vars: &Vars, t: &Table, x: &ShowStmt) -> Listing {
    let privileges = vars.access.rights().on_columns(t);
    let only = x.column.as_ref().map(|c| c.name.o().as_str());
    let mut rows = vec![];
    for (i, c) in t.def.columns.iter().enumerate() {
        let other = only
            .as_ref()
            .is_some_and(|n| !n.eq_ignore_ascii_case(&c.name));
        if c.hidden || other {
            continue;
        }
        let mut row = row![&c.name[..], type_name(c)];
        if x.full {
            row.push(has_collation(c).then(|| c.collation.0.name()).into());
        }
        let key = describe::key_of(&t.def, i);
        row.extend(row![
            yes_no(!c.not_null),
            key,
            describe::default_of(c),
            describe::extra(c)
        ]);
        if x.full {
            row.extend(row![privileges(&c.name), &c.comment[..]]);
        }
        rows.push(row);
    }
    match x.full {
        true => Listing::new(
            "Field Type Collation Null Key Default Extra Privileges Comment",
            rows,
        ),
        false => Listing::new("Field Type Null Key Default Extra", rows),
    }
}
