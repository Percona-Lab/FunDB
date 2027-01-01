//! Definitions of databases, tables and indexes from statements.

use crate::bind::bare;
use crate::convert::assign;
use crate::describe::{TEXT_SIZES, text_of};
use crate::error::{error, no_such_table, unknown_schema, unsupported};
use crate::expr::Build;
use crate::scope::{Binder, Scope};
use crate::variables::Vars;
use fundb_collate::Collation;
use fundb_engine::{Error, Result};
use fundb_parser::{
    self as parser, ColumnDef, ColumnOption, ColumnOptionType, ConstraintType, CreateTableStmt,
    DatabaseOption, DatabaseOptionType, Expr as Ast, FieldType, IndexOption,
    IndexPartSpecification, IndexVisibility, TableOption, TableOptionType, mysql,
};
use fundb_store::catalog::{Collated, Column, ColumnType, Index, IndexState, Table as Definition};
use fundb_store::{Arena, Catalog, Failure, OwnedValue, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// The generated primary key of a table declared without one.
const HIDDEN_KEY: &str = "(row id)";

/// MySQL's limit for the size of an index entry.
const MAX_KEY_BYTES: u64 = 3072;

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

/// The value of a constant in a definition.
fn constant(vars: &Vars, e: &Ast) -> Result<Option<OwnedValue>> {
    let mut b = Binder {
        build: Build::new(vars.modes.clone(), vars.text),
        catalog: Arc::new(Catalog::default()),
        schema: None,
        variables: vars,
        user_types: HashMap::new(),
        limits: vec![],
        params: vec![],
        markers: vec![],
        next_param: 0,
        uses: vec![],
        volatile: false,
        assigns: false,
        scopes: vec![Scope::default()],
        with: vec![],
        may_count: false,
        counted: false,
        notes: vec![],
        recursions: 0,
        new_row: None,
        lost: None,
        old_values: 0,
    };
    let e = b.expr(e)?;
    Ok(e.known().map(|v| v.to_owned()))
}

/// Whether `e` is CURRENT_TIMESTAMP, and its precision.
fn current_time(e: &Ast) -> Option<u8> {
    let Ast::FuncCall(f) = e else { return None };
    if !matches!(
        &f.fn_name.l().as_str()[..],
        "current_timestamp" | "now" | "localtime" | "localtimestamp"
    ) {
        return None;
    }
    match f.args.first() {
        None => Some(0),
        Some(Ast::Value(v)) => match v.value() {
            parser::Value::Int(n) => Some(*n as u8),
            parser::Value::Uint(n) => Some(*n as u8),
            _ => None,
        },
        _ => None,
    }
}

fn big_scale(scale: i64, name: &str, most: u32) -> Error {
    let text = format!("Too big scale {scale} specified for column '{name}'. Maximum is {most}.");
    error(1425, text)
}

fn big_precision(precision: i64, name: &str, most: u32) -> Error {
    let text = format!("Too-big precision {precision} specified for '{name}'. Maximum is {most}.");
    error(1426, text)
}

fn scale_above_length(name: &str) -> Error {
    let text =
        format!("For float(M,D), double(M,D) or decimal(M,D), M must be >= D (column '{name}').");
    error(1427, text)
}

fn wide(name: &str, most: u32) -> Error {
    let text = format!("Display width out of range for column '{name}' (max = {most})");
    error(1439, text)
}

const MAX_DIGITS: u32 = 65;
const MAX_SCALE: u32 = 30;

/// The type of a column, without its collation.
fn column_type(c: &mut Column, t: &FieldType) -> Result<()> {
    let name = c.name.clone();
    c.kind = match t.get_type() {
        mysql::TYPE_TINY => ColumnType::TinyInt,
        mysql::TYPE_SHORT => ColumnType::SmallInt,
        mysql::TYPE_INT24 => ColumnType::MediumInt,
        mysql::TYPE_LONG => ColumnType::Int,
        mysql::TYPE_LONGLONG => ColumnType::BigInt,
        mysql::TYPE_STRING => ColumnType::Char,
        mysql::TYPE_VARCHAR => ColumnType::Varchar,
        mysql::TYPE_TINY_BLOB
        | mysql::TYPE_BLOB
        | mysql::TYPE_MEDIUM_BLOB
        | mysql::TYPE_LONG_BLOB => ColumnType::Text,
        mysql::TYPE_NEW_DECIMAL => ColumnType::Decimal,
        mysql::TYPE_DATETIME => ColumnType::Datetime,
        mysql::TYPE_TIMESTAMP => ColumnType::Timestamp,
        mysql::TYPE_DURATION => ColumnType::Time,
        mysql::TYPE_YEAR => ColumnType::Year,
        mysql::TYPE_BIT => ColumnType::Bit,
        mysql::TYPE_ENUM => ColumnType::Enum,
        mysql::TYPE_SET => ColumnType::Set,
        mysql::TYPE_DATE => ColumnType::Date,
        mysql::TYPE_FLOAT => ColumnType::Float,
        mysql::TYPE_DOUBLE => ColumnType::Double,
        _ => return Err(unsupported(format!("the type of column '{name}'"))),
    };
    c.zerofill = t.has_flag(mysql::ZEROFILL_FLAG);
    c.unsigned = t.has_flag(mysql::UNSIGNED_FLAG) || c.zerofill;
    let (length, scale) = (t.get_flen(), t.get_decimal());
    match c.kind {
        ColumnType::Bit => {
            (c.unsigned, c.length) = (true, length.max(1) as u32);
            if c.length > 64 {
                return Err(wide(&name, 64));
            }
        }
        ColumnType::Year => (c.unsigned, c.zerofill) = (true, false),
        k if k.is_integer() => {
            if length > 255 {
                return Err(wide(&name, 255));
            }
            if c.zerofill {
                let digits = match k {
                    ColumnType::TinyInt => 3,
                    ColumnType::SmallInt => 5,
                    ColumnType::MediumInt => 7,
                    ColumnType::Int => 10,
                    _ => 20,
                };
                c.display = if length < 0 { digits } else { length as u32 };
            } else if k == ColumnType::TinyInt && length == 1 && !c.unsigned {
                c.display = 1;
            }
        }
        k if k.is_float() => {
            if scale < 0 && length > 53 {
                let text = format!("Incorrect column specifier for column '{name}'");
                return Err(error(1063, text));
            }
            if scale > 0 && length == 0 {
                return Err(scale_above_length(&name));
            }
            if scale >= 0 && length > 0 {
                if scale > MAX_SCALE as i64 {
                    return Err(big_scale(scale, &name, MAX_SCALE));
                } else if length > 255 {
                    return Err(wide(&name, 255));
                } else if scale > length {
                    return Err(scale_above_length(&name));
                }
                (c.length, c.scale) = (length as u32, scale as u8);
            }
            if c.zerofill {
                let usual = if k == ColumnType::Double { 22 } else { 12 };
                c.display = if c.length == 0 { usual } else { c.length };
            }
        }
        ColumnType::Decimal => {
            let scale = scale.max(0);
            if length == 0 && scale > 0 {
                return Err(scale_above_length(&name));
            }
            let length = if length <= 0 { 10 } else { length };
            if length > MAX_DIGITS as i64 {
                return Err(big_precision(length, &name, MAX_DIGITS));
            } else if scale > MAX_SCALE as i64 {
                return Err(big_scale(scale, &name, MAX_SCALE));
            } else if scale > length {
                return Err(scale_above_length(&name));
            }
            (c.length, c.scale) = (length as u32, scale as u8);
            if c.zerofill {
                c.display = c.length + (c.scale > 0) as u32;
            }
        }
        ColumnType::Date => {}
        ColumnType::Time | ColumnType::Datetime | ColumnType::Timestamp => {
            if scale > 6 {
                return Err(big_precision(scale, &name, 6));
            }
            c.scale = scale.max(0) as u8;
        }
        ColumnType::Enum | ColumnType::Set => {
            if c.kind == ColumnType::Set && t.get_elems().len() > 64 {
                let text = format!("Too many strings for column {name} and SET");
                return Err(error(1097, text));
            }
            for m in t.get_elems() {
                let m = m.as_str();
                if c.kind == ColumnType::Set && m.contains(',') {
                    let text = format!("Illegal set '{m}' value found during parsing");
                    return Err(error(1367, text));
                }
                c.members.push(m.trim_end_matches(' ').into());
            }
        }
        ColumnType::Text => {
            c.binary = is_binary(&t.get_charset().as_str());
            // TEXT(n) is the smallest type that holds n characters.
            let bytes = length.max(0) as u64 * if c.binary { 1 } else { 4 };
            let least = match t.get_type() {
                mysql::TYPE_TINY_BLOB => 0,
                mysql::TYPE_BLOB if length > 0 => {
                    let fits = TEXT_SIZES.iter().position(|s| bytes <= s.1 as u64);
                    fits.unwrap_or(3)
                }
                mysql::TYPE_BLOB => 1,
                mysql::TYPE_MEDIUM_BLOB => 2,
                _ => 3,
            };
            c.length = TEXT_SIZES[least].1;
        }
        _ => {
            c.binary = is_binary(&t.get_charset().as_str());
            let most = match (c.kind, c.binary) {
                (ColumnType::Varchar, false) => 16383,
                (ColumnType::Varchar, true) => 65535,
                _ => 255,
            };
            let length = if length < 0 { 1 } else { length };
            if length > most as i64 {
                let text = format!(
                    "Column length too big for column '{name}' (max = {most}); use BLOB or TEXT instead"
                );
                return Err(error(1074, text));
            }
            c.length = length as u32;
        }
    }
    Ok(())
}

fn is_binary(charset: &str) -> bool {
    charset.eq_ignore_ascii_case("binary")
}

fn invalid_default(c: &Column) -> Error {
    error(1067, format!("Invalid default value for '{}'", c.name))
}

fn set_default(vars: &Vars, c: &mut Column, e: &Ast) -> Result<()> {
    if let Some(scale) = current_time(e) {
        let fits = c.kind.is_time() && c.kind != ColumnType::Date && scale == c.scale;
        if !fits {
            return Err(invalid_default(c));
        }
        c.default_now = true;
        return Ok(());
    }
    let simple = match bare(e) {
        Ast::Value(_) | Ast::UnaryOperation(_) => true,
        Ast::FuncCall(f) => f.fn_name.l().as_str().ends_with("literal"),
        _ => false,
    };
    let v = match simple && !matches!(e, Ast::Parentheses(_)) {
        true => constant(vars, e)?,
        false => None,
    };
    let Some(v) = v else {
        return Err(unsupported("DEFAULT with an expression"));
    };
    let mut v = v.get();
    if v.is_null() {
        if c.not_null {
            return Err(invalid_default(c));
        }
        return Ok(()); // the same as no default
    }
    if c.kind == ColumnType::Text {
        if vars.modes.strict || !text_of(&v).is_empty() {
            let text = format!(
                "BLOB, TEXT, GEOMETRY or JSON column '{}' can't have a default value",
                c.name
            );
            return Err(error(1101, text));
        }
        return Ok(());
    }
    if c.kind == ColumnType::Enum && !v.is_text() {
        return Err(invalid_default(c));
    }
    if c.kind.is_time() && !v.is_text() && text_of(&v) == "0" {
        v = Value::string(b"0000-00-00");
    }
    // Constants must fit in any mode; only the zero date depends on it.
    let given_as_text = v.is_text() && c.kind.is_time();
    let arena = Arena::new(1 << 30);
    let v = assign(c, &v, 1, &arena).map_err(|_| invalid_default(c))?;
    let zero = given_as_text && fundb_store::datetime::is_zero_date(&v);
    if zero && vars.modes.no_zero_date && vars.modes.strict {
        return Err(invalid_default(c));
    }
    c.default = Some(v.to_owned());
    Ok(())
}

/// What the definition of a column says besides.
#[derive(Default)]
struct Also {
    primary: bool,
    unique: bool,
}

fn column(vars: &mut Vars, d: &ColumnDef, collation: Collation) -> Result<(Column, Also)> {
    let mut c = Column {
        name: d.name.name.o().as_str().into_owned(),
        ..Column::default()
    };
    let t = d.tp.as_deref();
    let t = t.ok_or_else(|| unsupported(format!("the type of column '{}'", c.name)))?;
    column_type(&mut c, t)?;
    let mut also = Also::default();
    let mut names = vec![
        t.get_charset().as_str().into_owned(),
        t.get_collate().as_str().into_owned(),
    ];
    let mut default = None;
    for o in &d.options {
        use ColumnOptionType as O;
        match o.tp {
            O::PrimaryKey => also.primary = true,
            O::UniqKey => also.unique = true,
            O::NotNull => c.not_null = true,
            O::Null => c.not_null = false,
            O::AutoIncrement => (c.auto_increment, c.not_null) = (true, true),
            O::Comment => {
                c.comment = comment(vars, o)?;
                if c.comment.chars().count() > 1024 {
                    let text = format!("Comment for field '{}' is too long (max = 1024)", c.name);
                    return Err(error(1629, text));
                }
            }
            O::Collate => names.push(o.str_value.as_str().into_owned()),
            O::DefaultValue => default = o.expr.as_ref(),
            O::OnUpdate => {
                let scale = o.expr.as_ref().and_then(current_time);
                let timed = c.kind.is_time() && c.kind != ColumnType::Date;
                if scale != Some(c.scale) || !timed {
                    let text = format!("Invalid ON UPDATE clause for '{}' column", c.name);
                    return Err(error(1294, text));
                }
                c.update_now = true;
            }
            O::ColumnFormat | O::Storage => {}
            _ => return Err(unsupported(format!("an option of column '{}'", c.name))),
        }
    }
    if c.kind.is_text() && !c.binary || c.kind.is_list() {
        c.collation = Collated(collation);
        if t.has_flag(mysql::BINARY_FLAG) {
            c.collation = Collated(Collation::BinaryPad);
        }
        for name in names.iter().filter(|n| !n.is_empty()) {
            if is_binary(name) {
                if c.kind.is_list() {
                    c.collation = Collated(Collation::Binary);
                    continue;
                }
                (c.binary, c.collation) = (true, Collated::default());
                break;
            }
            c.collation = Collated(vars.stored_as(name)?);
        }
    }
    check_members(vars, &c)?;
    if let Some(e) = default {
        set_default(vars, &mut c, e)?;
    }
    Ok((c, also))
}

fn comment(vars: &Vars, o: &ColumnOption) -> Result<String> {
    let v = match &o.expr {
        Some(e) => constant(vars, e)?,
        None => None,
    };
    Ok(v.map_or_else(String::new, |v| text_of(&v.get())))
}

fn check_members(vars: &mut Vars, c: &Column) -> Result<()> {
    for (i, m) in c.members.iter().enumerate() {
        let same =
            |o: &String| fundb_collate::compare(o.as_bytes(), m.as_bytes(), c.collation.0).is_eq();
        if !c.members[..i].iter().any(same) {
            continue;
        }
        let kind = c.kind.name().to_uppercase();
        let text = format!("Column '{}' has duplicated value '{m}' in {kind}", c.name);
        if vars.modes.strict {
            return Err(error(1291, text));
        }
        vars.note(1291 | crate::convert::NOTE, text);
    }
    Ok(())
}

/// A key as it is written in a statement.
pub struct Key<'s> {
    pub name: String,
    pub unique: bool,
    pub parts: &'s [IndexPartSpecification],
    pub option: Option<&'s IndexOption>,
}

/// The columns of a key, and how many characters it has of each, 0 for all.
fn key_columns(
    t: &Definition,
    parts: &[IndexPartSpecification],
) -> Result<(Vec<usize>, Vec<usize>)> {
    let (mut columns, mut prefixes) = (vec![], vec![]);
    for p in parts {
        let (None, Some(name)) = (&p.expr, &p.column) else {
            return Err(unsupported("indexes on expressions"));
        };
        let name = name.name.o().as_str();
        if p.length == 0 {
            return Err(error(1391, format!("Key part '{name}' length cannot be 0")));
        }
        let Some(at) = t.column(&name) else {
            let text = format!("Key column '{name}' doesn't exist in table");
            return Err(error(1072, text));
        };
        if columns.contains(&at) {
            return Err(error(1060, format!("Duplicate column name '{name}'")));
        }
        let c = &t.columns[at];
        let length = p.length.max(0) as usize;
        let whole = c.kind != ColumnType::Text && length == c.length as usize;
        if length > 0 {
            let longer = c.kind != ColumnType::Text && length > c.length as usize;
            if !c.kind.is_text() || longer {
                let text = "Incorrect prefix key; the used key part isn't a string, the used \
                    length is longer than the key part, or the storage engine doesn't support \
                    unique prefix keys";
                return Err(error(1089, text));
            }
        }
        columns.push(at);
        prefixes.push(if whole { 0 } else { length });
    }
    if prefixes.iter().all(|n| *n == 0) {
        prefixes.clear();
    }
    check_size(t, &columns, &prefixes)?;
    Ok((columns, prefixes))
}

fn check_size(t: &Definition, columns: &[usize], prefixes: &[usize]) -> Result<()> {
    let mut size = 0;
    for (i, &at) in columns.iter().enumerate() {
        let c = &t.columns[at];
        let wide = if c.binary { 1 } else { 4 };
        let prefix = prefixes.get(i).copied().unwrap_or(0) as u64;
        size += match c.kind {
            _ if prefix > 0 => prefix * wide,
            ColumnType::Text => {
                let text = format!(
                    "BLOB/TEXT column '{}' used in key specification without a key length",
                    c.name
                );
                return Err(error(1170, text));
            }
            k if k.is_text() && c.length == 0 => {
                let text = format!("The used storage engine can't index column '{}'", c.name);
                return Err(error(1167, text));
            }
            k if k.is_text() => c.length as u64 * wide,
            _ => 8,
        };
    }
    if size > MAX_KEY_BYTES {
        let text = format!("Specified key was too long; max key length is {MAX_KEY_BYTES} bytes");
        return Err(error(1071, text));
    }
    Ok(())
}

/// Makes an index for a table, with a name if it has none.
pub fn index(vars: &Vars, t: &Definition, k: &Key) -> Result<Index> {
    let (columns, prefixes) = key_columns(t, k.parts)?;
    let taken = |n: &str| n.eq_ignore_ascii_case("PRIMARY") || t.index(n).is_some();
    let mut name = k.name.clone();
    if name.is_empty() {
        let first = &t.columns[columns[0]].name;
        name = first.clone();
        let mut n = 1;
        while taken(&name) {
            n += 1;
            name = format!("{first}_{n}");
        }
    }
    if name.eq_ignore_ascii_case("PRIMARY") {
        return Err(error(1280, format!("Incorrect index name '{name}'")));
    }
    if t.index(&name).is_some() {
        return Err(error(1061, format!("Duplicate key name '{name}'")));
    }
    let mut ix = Index {
        name,
        unique: k.unique,
        columns,
        prefixes,
        bare: !vars.is_on("fundb_index_texts"),
        state: IndexState::Public,
        ..Index::default()
    };
    if k.parts.iter().any(|p| p.desc) {
        ix.desc = k.parts.iter().map(|p| p.desc).collect();
    }
    if let Some(o) = k.option {
        if o.full_text_parser.is_some()
            || !o.parser_name.is_empty()
            || !o.secondary_engine_attr.is_empty()
        {
            return Err(unsupported("this option of an index"));
        }
        ix.comment = o.comment.as_str().into_owned();
        ix.invisible = o.visibility == IndexVisibility::Invisible;
    }
    Ok(ix)
}

/// A new table.
pub struct Created {
    pub def: Definition,
    /// The first number of AUTO_INCREMENT, or 0.
    pub first: u64,
}

fn table_options(
    vars: &mut Vars,
    t: &mut Definition,
    name: &str,
    options: &[TableOption],
) -> Result<u64> {
    use TableOptionType as O;
    let (mut first, mut collated) = (0, false);
    for o in options {
        let value = o.str_value.as_str();
        match o.tp {
            O::Engine => {
                if let Err(e) = check_engine(&value) {
                    if vars.modes.text.contains("NO_ENGINE_SUBSTITUTION") {
                        return Err(e);
                    }
                    vars.note(1286, format!("Unknown storage engine '{value}'"));
                    let text = format!("Using storage engine InnoDB for table '{name}'");
                    vars.note(1266, text);
                }
            }
            O::Comment => {
                if value.len() > 2048 {
                    return Err(error(1628, "Comment for table is too long (max = 2048)"));
                }
                t.comment = value.into_owned();
            }
            O::Charset | O::Collate => {
                let c = vars.stored_as(&value)?;
                if o.tp == O::Collate || !collated {
                    (t.collation, collated) = (Collated(c), true);
                }
            }
            O::AutoIncrement => first = o.uint_value,
            // Hints for other storage engines.
            O::RowFormat
            | O::StatsPersistent
            | O::StatsAutoRecalc
            | O::StatsSamplePages
            | O::AvgRowLength
            | O::MaxRows
            | O::MinRows
            | O::CheckSum
            | O::TableCheckSum
            | O::PackKeys
            | O::DelayKeyWrite
            | O::KeyBlockSize
            | O::InsertMethod
            | O::Compression
            | O::AutoextendSize => {}
            _ => return Err(unsupported("this table option")),
        }
    }
    Ok(first)
}

fn several_primary() -> Error {
    error(1068, "Multiple primary key defined")
}

/// The definition of a table from CREATE TABLE. `collation` is that of the database.
pub fn table(vars: &mut Vars, x: &CreateTableStmt, collation: Collation) -> Result<Created> {
    if x.temporary_keyword != Default::default() {
        return Err(unsupported("temporary tables"));
    }
    if x.select.is_some() || x.refer_table.is_some() {
        return Err(unsupported("CREATE TABLE from another table or a query"));
    }
    if x.partition.is_some() {
        return Err(unsupported("partitions"));
    }
    let name = x.table.as_ref().map(|t| t.name.o().as_str());
    let name = name.unwrap_or_default();
    let mut t = Definition {
        collation: Collated(collation),
        ..Definition::default()
    };
    let first = table_options(vars, &mut t, &name, &x.options)?;
    let mut primary: Option<(Vec<usize>, Vec<usize>)> = None;
    // Keys of columns come before those of the table.
    let mut unique = vec![];
    for d in &x.cols {
        let (mut c, also) = column(vars, d, t.collation.0)?;
        if t.column(&c.name).is_some() {
            return Err(error(1060, format!("Duplicate column name '{}'", c.name)));
        }
        let at = t.columns.len();
        c.id = at as u32 + 1;
        if also.primary {
            if primary.is_some() {
                return Err(several_primary());
            }
            primary = Some((vec![at], vec![]));
        }
        if also.unique {
            unique.push(IndexPartSpecification {
                column: Some(d.name.clone()),
                length: parser::UNSPECIFIED_LENGTH,
                desc: false,
                expr: None,
            });
        }
        t.columns.push(c);
    }
    let mut keys: Vec<Key> = unique
        .iter()
        .map(|part| Key {
            name: String::new(),
            unique: true,
            parts: std::slice::from_ref(part),
            option: None,
        })
        .collect();
    for k in &x.constraints {
        use ConstraintType as C;
        let is_unique = match k.tp {
            C::PrimaryKey => {
                if primary.is_some() {
                    return Err(several_primary());
                }
                primary = Some(key_columns(&t, &k.keys)?);
                continue;
            }
            C::Key | C::Index => false,
            C::Uniq | C::UniqKey | C::UniqIndex => true,
            C::ForeignKey => return Err(unsupported("foreign keys")),
            C::Check => return Err(unsupported("CHECK constraints")),
            _ => return Err(unsupported("this kind of index")),
        };
        if k.is_empty_index {
            return Err(error(1280, "Incorrect index name ''"));
        }
        keys.push(Key {
            name: k.name.as_str().into_owned(),
            unique: is_unique,
            parts: &k.keys,
            option: k.option.as_deref(),
        });
    }
    if let Some((columns, prefixes)) = primary {
        for &c in &columns {
            t.columns[c].not_null = true;
        }
        if prefixes.is_empty() {
            check_size(&t, &columns, &[])?;
            t.primary_key = columns;
        } else {
            // Prefixes do not tell rows apart for the store, so a hidden key does.
            t.indexes.push(Index {
                name: "PRIMARY".into(),
                unique: true,
                columns,
                prefixes,
                bare: !vars.is_on("fundb_index_texts"),
                state: IndexState::Public,
                ..Index::default()
            });
        }
    }
    if t.primary_key.is_empty() {
        t.primary_key = vec![t.columns.len()];
        t.columns.push(Column {
            id: t.columns.len() as u32 + 1,
            name: HIDDEN_KEY.into(),
            kind: ColumnType::BigInt,
            unsigned: true,
            not_null: true,
            auto_increment: true,
            hidden: true,
            ..Column::default()
        });
    }
    t.next_column_id = t.columns.len() as u32 + 1;
    for k in &keys {
        let ix = index(vars, &t, k)?;
        t.indexes.push(ix);
    }
    check_names(&t)?;
    check_auto(&t)?;
    Ok(Created { def: t, first })
}

/// There can be one AUTO_INCREMENT column, and it has to be the first of a key.
fn check_auto(t: &Definition) -> Result<()> {
    let autos: Vec<usize> = (0..t.columns.len())
        .filter(|&i| t.columns[i].auto_increment && !t.columns[i].hidden)
        .collect();
    let Some(&auto) = autos.first() else {
        return Ok(());
    };
    let c = &t.columns[auto];
    let keyed = t.primary_key[0] == auto || t.indexes.iter().any(|ix| ix.columns[0] == auto);
    let number = c.kind.is_integer() || c.kind.is_float();
    if autos.len() > 1 || !number || c.default.is_some() || !keyed {
        let text = "Incorrect table definition; there can be only one auto column and it must be \
            defined as a key";
        return Err(error(1075, text));
    }
    if c.kind.is_float() {
        return Err(unsupported("AUTO_INCREMENT for a FLOAT or DOUBLE column"));
    }
    Ok(())
}
