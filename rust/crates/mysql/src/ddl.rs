//! Definitions of databases, tables and everything in them, from statements.
//!
//! `design` has a definition while it is made or changed, `column` reads the definitions of
//! columns, `stored` the expressions, which `print` writes as MySQL does, and `spell`
//! whole queries, for `view`. `run` carries the statements out. `rewrite` changes what the grammar does not know before it is parsed.

mod column;
mod design;
pub mod print;
pub mod rewrite;
mod run;
mod spell;
pub mod stored;
pub mod view;

pub use column::column_alone;
pub use design::row_of;

use crate::convert::{NOTE, column_for};
use crate::describe::{quote_name, text_of};
use crate::error::{error, no_such_table, unknown_schema, unsupported};
use crate::expr::Node;
use crate::scope::Binder;
use crate::types::Type;
use crate::variables::Vars;
use column::{Also, column};
use design::{Design, Key, KeyKind, several_primary};
use fundb_collate::Collation;
use fundb_engine::{Error, Result};
use fundb_parser::{
    ConstraintType, CreateTableStmt, DatabaseOption, DatabaseOptionType, Expr as Ast,
    IndexPartSpecification, NodeRef, TableOption, TableOptionType, Text,
};
use fundb_store::Failure;
use fundb_store::catalog::{Check, Collated, Column, ColumnType, IndexState, Table as Definition};

fn too_long_name(n: &str) -> Error {
    error(1059, format!("Identifier name '{n}' is too long"))
}

fn is_too_long(n: &str) -> bool {
    n.len() > 64 && n.chars().count() > 64
}

/// Checks the name of a table, or of a database if `table` is not given.
pub fn check_name(schema: &str, table: Option<&str>) -> Result<()> {
    let bad = |n: &str| n.is_empty() || n.ends_with(' ');
    for n in [Some(schema), table].into_iter().flatten() {
        if is_too_long(n) {
            return Err(too_long_name(n));
        }
    }
    if bad(schema) {
        return Err(error(1102, format!("Incorrect database name '{schema}'")));
    }
    match table {
        Some(t) if bad(t) => Err(error(1103, format!("Incorrect table name '{t}'"))),
        _ => Ok(()),
    }
}

fn check_names(t: &Definition) -> Result<()> {
    let bad = |n: &str| n.is_empty() || n.ends_with(' ');
    for c in &t.columns {
        if bad(&c.name) {
            return Err(error(1166, format!("Incorrect column name '{}'", c.name)));
        }
        if is_too_long(&c.name) {
            return Err(too_long_name(&c.name));
        }
    }
    for ix in &t.indexes {
        if bad(&ix.name) {
            return Err(error(1280, format!("Incorrect index name '{}'", ix.name)));
        }
        if is_too_long(&ix.name) {
            return Err(too_long_name(&ix.name));
        }
    }
    Ok(())
}

/// The error of a change of definitions. `name` is what it is about.
pub fn explain(e: Failure, schema: &str, name: &str) -> Error {
    match e {
        Failure::SchemaExists => error(
            1007,
            format!("Can't create database '{name}'; database exists"),
        ),
        Failure::NoSchema => unknown_schema(schema),
        Failure::TableExists => error(1050, format!("Table '{name}' already exists")),
        Failure::NoTable => no_such_table(schema, name),
        Failure::IndexExists => error(1061, format!("Duplicate key name '{name}'")),
        Failure::NoIndex => error(
            1091,
            format!("Can't DROP '{name}'; check that column/key exists"),
        ),
        Failure::NotATable => error(1347, format!("'{schema}.{name}' is not BASE TABLE")),
        Failure::TableTooBig => unsupported("adding an index to a table that large"),
        e => e.into(),
    }
}

/// Storage engines of MySQL and its relatives. FunDB stores all tables itself.
const ENGINES: [&str; 19] = [
    "",
    "default",
    "innodb",
    "myisam",
    "memory",
    "heap",
    "merge",
    "mrg_myisam",
    "csv",
    "archive",
    "blackhole",
    "federated",
    "ndb",
    "ndbcluster",
    "rocksdb",
    "tokudb",
    "aria",
    "xtradb",
    "foundationdb",
];

pub fn check_engine(name: &str) -> Result<()> {
    match ENGINES.iter().any(|e| e.eq_ignore_ascii_case(name)) {
        true => Ok(()),
        false => Err(error(1286, format!("Unknown storage engine '{name}'"))),
    }
}

/// The collation of a new database.
pub fn database_collation(vars: &mut Vars, options: &[DatabaseOption]) -> Result<Collation> {
    use crate::scope::Variables;
    let server = vars.system("collation_server", false)?;
    let mut c = vars.stored_as(&text_of(&server.get()))?;
    for o in options {
        match o.tp {
            DatabaseOptionType::Charset | DatabaseOptionType::Collate => {
                c = vars.stored_as(&o.value.as_str())?;
            }
            _ => {} // encryption and the like
        }
    }
    Ok(c)
}

/// Options of tables in the order in which SHOW CREATE TABLE has them. All but COMMENT are hints
/// for storage engines: they are only kept.
const SHOWN: [(&str, TableOptionType); 13] = [
    ("MIN_ROWS", TableOptionType::MinRows),
    ("MAX_ROWS", TableOptionType::MaxRows),
    ("AVG_ROW_LENGTH", TableOptionType::AvgRowLength),
    ("PACK_KEYS", TableOptionType::PackKeys),
    ("STATS_PERSISTENT", TableOptionType::StatsPersistent),
    ("STATS_AUTO_RECALC", TableOptionType::StatsAutoRecalc),
    ("STATS_SAMPLE_PAGES", TableOptionType::StatsSamplePages),
    ("CHECKSUM", TableOptionType::CheckSum),
    ("DELAY_KEY_WRITE", TableOptionType::DelayKeyWrite),
    ("ROW_FORMAT", TableOptionType::RowFormat),
    ("KEY_BLOCK_SIZE", TableOptionType::KeyBlockSize),
    ("COMPRESSION", TableOptionType::Compression),
    ("COMMENT", TableOptionType::Comment),
];

/// What the options of a statement say about a table.
#[derive(Default)]
struct Options {
    /// The first number of AUTO_INCREMENT, or 0.
    first: u64,
    collation: Option<Collation>,
    /// CONVERT TO CHARACTER SET.
    convert: bool,
    comment: Option<String>,
    /// Hints as they are shown, nothing for those that get their default back.
    hints: Vec<(&'static str, Option<String>)>,
}

/// The value of a hint as it is shown, or nothing if it is the default.
fn hint(o: &TableOption, text: &Text) -> Option<String> {
    use TableOptionType as O;
    let n = o.uint_value;
    match o.tp {
        O::RowFormat => {
            let formats = ["DYNAMIC", "FIXED", "COMPRESSED", "REDUNDANT", "COMPACT"];
            formats
                .get((n as usize).checked_sub(2)?)
                .map(|f| f.to_string())
        }
        // The parser forgets these values.
        O::StatsPersistent => rewrite::number_after(&text.text(), "STATS_PERSISTENT"),
        O::PackKeys => rewrite::number_after(&text.text(), "PACK_KEYS"),
        O::StatsAutoRecalc | O::StatsSamplePages => (!o.default).then(|| n.to_string()),
        O::Compression => {
            let text = o.str_value.as_str();
            (!text.is_empty()).then(|| crate::describe::quote_text(&text))
        }
        _ => (n > 0).then(|| n.to_string()),
    }
}

impl Options {
    fn read(vars: &mut Vars, table: &str, options: &[TableOption], text: &Text) -> Result<Options> {
        use TableOptionType as O;
        let mut out = Options::default();
        let mut collated = false;
        for o in options {
            let value = o.str_value.as_str();
            match o.tp {
                O::Engine => {
                    if let Err(e) = check_engine(&value) {
                        if vars.modes.text.contains("NO_ENGINE_SUBSTITUTION") {
                            return Err(e);
                        }
                        vars.note(1286, format!("Unknown storage engine '{value}'"));
                        let text = format!("Using storage engine InnoDB for table '{table}'");
                        vars.note(1266, text);
                    }
                }
                O::Comment => {
                    if value.chars().count() > 2048 {
                        let text = format!("Comment for table '{table}' is too long (max = 2048)");
                        return Err(error(1628, text));
                    }
                    out.comment = Some(value.into_owned());
                }
                O::Charset | O::Collate => {
                    let c = vars.stored_as(&value)?;
                    if o.tp == O::Collate || !collated {
                        out.collation = Some(c);
                    }
                    collated |= o.tp == O::Collate;
                    out.convert |= o.uint_value == CONVERT;
                }
                O::AutoIncrement => out.first = o.uint_value,
                O::Encryption => match &value.to_ascii_uppercase()[..] {
                    "N" => {}
                    "Y" => return Err(unsupported("encrypted tables")),
                    _ => return Err(error(3184, "Invalid encryption option.")),
                },
                O::EngineAttribute => {
                    let text = "Storage engine 'InnoDB' does not support ENGINE_ATTRIBUTE.";
                    return Err(error(3981, text));
                }
                O::Tablespace
                | O::TableCheckSum
                | O::InsertMethod
                | O::AutoextendSize
                | O::SecondaryEngine
                | O::SecondaryEngineNull
                | O::SecondaryEngineAttribute
                | O::Union => {}
                kind => {
                    let Some((name, _)) = SHOWN.iter().find(|s| s.1 == kind) else {
                        return Err(unsupported("this table option"));
                    };
                    let known = ["", "NONE", "ZLIB", "LZ4"];
                    let fixed = kind == O::RowFormat && o.uint_value == FIXED;
                    let method = value.to_ascii_uppercase();
                    if fixed || kind == O::Compression && !known.contains(&&method[..]) {
                        let text =
                            format!("Table storage engine for '{table}' doesn't have this option");
                        return Err(error(1031, text));
                    }
                    out.hints.push((name, hint(o, text)));
                }
            }
        }
        Ok(out)
    }

    fn apply(&self, def: &mut Definition) {
        if let Some(c) = self.collation {
            def.collation = Collated(c);
        }
        if let Some(c) = &self.comment {
            def.comment = c.clone();
        }
        for (name, value) in &self.hints {
            def.options.retain(|(n, _)| n != name);
            if let Some(v) = value {
                def.options.push((name.to_string(), v.clone()));
            }
        }
        let place = |name: &str| SHOWN.iter().position(|s| s.0 == name);
        def.options.sort_by_key(|(n, _)| place(n));
    }
}

/// The number with which the parser marks CONVERT TO CHARACTER SET.
const CONVERT: u64 = 1;
/// That of ROW_FORMAT=FIXED.
const FIXED: u64 = 3;

/// A new table.
pub struct Created {
    pub def: Definition,
    /// The first number of AUTO_INCREMENT, or 0.
    pub first: u64,
}

/// Where an expression begins in the text of the statement.
fn place(e: &Ast) -> u32 {
    let mut first = u32::MAX;
    fn walk(n: NodeRef, first: &mut u32) {
        if let NodeRef::ColumnNameExpr(c) = n {
            *first = c.pos.min(*first);
        }
        n.children(&mut |c| fundb_parser::deep(|| walk(c, first)));
    }
    walk(e.into(), &mut first);
    first
}

/// The definition of a table from CREATE TABLE. `collation` is that of the database, `extra` has
/// the columns of a query.
fn table(
    vars: &mut Vars,
    x: &CreateTableStmt,
    collation: Collation,
    extra: Vec<Column>,
) -> Result<Created> {
    if x.partition.is_some() {
        return Err(unsupported("partitions"));
    }
    let name = x.table.as_ref().map(|t| t.name.o().as_str());
    let name = name.unwrap_or_default();
    let options = Options::read(vars, &name, &x.options, &x.text)?;
    let mut d = Design::new(&name);
    d.maria = vars.modes.is_maria();
    d.def.collation = Collated(collation);
    options.apply(&mut d.def);
    // Keys of columns come before those of the table.
    let (mut keys, mut checks) = (vec![], vec![]);
    let mut own: Vec<(KeyKind, IndexPartSpecification)> = vec![];
    for c in &x.cols {
        let (column, also) = column(vars, c, &d)?;
        let Also {
            primary, unique, ..
        } = also;
        let document = also.document.then(|| Check {
            name: column.name.clone(),
            expr: format!("json_valid({})", quote_name(&column.name)),
            column: column.name.clone(),
            ..Check::default()
        });
        d.def.checks.extend(document);
        d.add(column, None)?;
        if !also.references.is_empty() {
            return Err(unsupported("foreign keys"));
        }
        for (is, kind) in [(primary, KeyKind::Primary), (unique, KeyKind::Unique)] {
            if is {
                own.push((kind, design::whole(&c.name)));
            }
        }
        let of = c.name.name.o().as_str().into_owned();
        for o in also.checks {
            let Some(e) = &o.expr else { continue };
            checks.push((o.constraint_name.as_str(), e, o.enforced, Some(of.clone())));
        }
    }
    let mut seen = vec![];
    for c in extra {
        let name = c.name.to_lowercase();
        if seen.contains(&name) {
            return Err(design::duplicate_column(&c.name));
        }
        seen.push(name);
        if let Some(own) = d.find(&c.name) {
            // It goes to where the query has it, as the statement defines it.
            let id = own.id;
            let at = d.def.columns.iter().position(|c| c.id == id);
            let own = d.def.columns.remove(at.unwrap_or(0));
            d.place(own, None)?;
            continue;
        }
        d.add(c, None)?;
    }
    for (kind, part) in &own {
        keys.push(Key {
            name: "",
            kind: *kind,
            parts: std::slice::from_ref(part),
            option: None,
        });
    }
    let names: Vec<_> = x.constraints.iter().map(|k| k.name.as_str()).collect();
    for (k, name) in x.constraints.iter().zip(&names) {
        match (k.tp, &k.expr) {
            (ConstraintType::Check, Some(e)) => {
                checks.push((k.name.as_str(), e, k.enforced, None));
            }
            (ConstraintType::ForeignKey, _) => return Err(unsupported("foreign keys")),
            _ => keys.push(Key::of(k, name)?),
        }
    }
    checks.sort_by_key(|c| place(c.1));
    // Names are made up once those that the statement gives are known.
    let (named, unnamed): (Vec<_>, Vec<_>) = checks.into_iter().partition(|c| !c.0.is_empty());
    for (name, e, enforced, of) in named.into_iter().chain(unnamed) {
        d.add_check(&name, e, enforced, of.as_deref())?;
    }
    let (primary, others): (Vec<Key>, Vec<Key>) =
        keys.into_iter().partition(|k| k.kind == KeyKind::Primary);
    if primary.len() > 1 {
        return Err(several_primary());
    }
    for k in &primary {
        d.add_key(vars, k)?;
    }
    if !d.has_primary() && vars.is_on("sql_generate_invisible_primary_key") {
        d.generate_key()?;
    }
    if d.def.primary_key.is_empty() {
        d.hide_key()?;
    }
    for k in &others {
        d.add_key(vars, k)?;
    }
    Ok(Created {
        def: d.finish(vars)?,
        first: options.first,
    })
}

/// The definition of CREATE TABLE ... LIKE.
fn table_like(vars: &Vars, name: &str, of: &Definition) -> Result<Definition> {
    let mut d = Design::of(name, of);
    for c in &mut d.def.columns {
        c.initial = None;
    }
    let mut checks = std::mem::take(&mut d.def.checks);
    checks.sort_by_key(|c| c.name.to_lowercase());
    for (i, c) in checks.iter_mut().enumerate() {
        if vars.modes.is_maria() {
            break; // whose names are those of a table
        }
        c.name = format!("{name}_chk_{}", i + 1);
    }
    d.def.checks = checks;
    d.def.foreign_keys.clear();
    d.def.triggers.clear();
    d.def.rewrite = None;
    for ix in &mut d.def.indexes {
        ix.state = IndexState::Public; // there is nothing to build
    }
    d.finish(vars)
}

/// Whether the column of a derived table for an integer that is computed is a BIGINT.
fn is_wide(t: &Type) -> bool {
    t.is_integer() && t.width.is_none() && t.chars() > 10
}

/// The columns of a table that gets the result of a query, or of a view.
fn columns_of(b: &mut Binder, query: &fundb_parser::ResultSet, view: bool) -> Result<Vec<Column>> {
    let parts = b.query(query)?;
    let block = b.whole(parts)?;
    let mut out = vec![];
    for o in &block.out {
        let mut c = column_for(&o.name, &o.e.t);
        let place = o.e.column();
        let source = place.and_then(|p| block.sources.get(p.source as usize));
        if let (Some(p), Some(t)) = (place, source.and_then(|s| s.table().or(s.view.as_ref()))) {
            let from = &t.def.columns[p.column as usize];
            let not_null = c.not_null;
            c = Column {
                name: c.name,
                auto_increment: false,
                hidden: false,
                invisible: false,
                generated: String::new(),
                stored: false,
                initial: None,
                not_null,
                ..from.clone()
            };
            if !not_null && from.not_null {
                c.default = None; // of an outer join
            } else if from.auto_increment {
                c.default = Some(crate::convert::usual(&c)?);
            }
        } else {
            let small = matches!(
                c.kind,
                ColumnType::TinyInt | ColumnType::SmallInt | ColumnType::MediumInt
            );
            let as_is = place.is_some() || matches!(o.e.node, Node::Aggregate(_));
            if small && !as_is {
                c.kind = ColumnType::Int;
            } else if place.is_some() && is_wide(&o.e.t) {
                c.kind = ColumnType::BigInt; // as the table that holds the rows in between has it
            }
            if c.kind == ColumnType::Varchar && c.length > 512 {
                (c.kind, c.length) = (ColumnType::Text, u16::MAX as u32);
            }
            let timed = c.kind.is_time() && b.build.modes.no_zero_date && !view;
            let without = matches!(
                c.kind,
                ColumnType::Text | ColumnType::Json | ColumnType::Vector | ColumnType::Geometry
            );
            if c.not_null && !without && !timed {
                c.default = Some(crate::convert::usual(&c)?);
            }
        }
        out.push(c);
    }
    Ok(out)
}
