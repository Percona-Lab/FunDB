//! Columns from their definitions: types, options and defaults.

use super::design::Design;
use super::rewrite::{DEFAULT, INVISIBLE, VISIBLE};
use super::stored::{self, Of};
use crate::convert::assign;
use crate::describe::{TEXT_SIZES, text_of};
use crate::error::{error, unsupported};
use crate::scope::Scope;
use crate::variables::Vars;
use fundb_collate::Collation;
use fundb_engine::{Error, Raised, Result};
use fundb_parser::{
    self as parser, ColumnDef, ColumnOption, ColumnOptionType, Expr as Ast, FieldType, Parser,
    Stmt, mysql,
};
use fundb_store::catalog::{Collated, Column, ColumnType};
use fundb_store::{Arena, Catalog, OwnedValue, Value};
use std::sync::Arc;

/// The value of a constant in a definition.
pub fn constant(vars: &Vars, e: &Ast) -> Result<Option<OwnedValue>> {
    let mut b = crate::statement::binder(vars, None, &Arc::new(Catalog::default()));
    b.scopes.push(Scope::default());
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
const MAX_DIMENSIONS: i64 = 16383;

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
        mysql::TYPE_JSON => ColumnType::Json,
        mysql::TYPE_GEOMETRY => ColumnType::Geometry,
        mysql::TYPE_TIDB_VECTOR_FLOAT32 => ColumnType::Vector,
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
        ColumnType::Date | ColumnType::Json => {}
        ColumnType::Geometry => c.shape = t.get_geometry_type() as u8,
        ColumnType::Vector => {
            let n = if length < 0 { 2048 } else { length };
            if n > MAX_DIMENSIONS {
                let text = format!(
                    "Data size ({} Bytes, {n} dimensions) exceeds VECTOR max ({} Bytes, \
                     {MAX_DIMENSIONS} dimensions) for column: '{name}'",
                    4 * n,
                    4 * MAX_DIMENSIONS
                );
                return Err(error(6137, text));
            }
            c.length = n as u32;
        }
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

fn no_default_allowed(c: &Column) -> Error {
    let text = format!(
        "BLOB, TEXT, GEOMETRY or JSON column '{}' can't have a default value",
        c.name
    );
    error(1101, text)
}

fn default_expression(c: &mut Column, e: &Ast) -> Result<()> {
    stored::check(Of::Default, &c.name, e)?;
    c.default_expr = stored::text_of(e, &[])?;
    Ok(())
}

/// Gives a column the default that a statement has. `inside` is for one in parentheses.
pub fn set_default(vars: &Vars, c: &mut Column, e: &Ast, inside: bool) -> Result<()> {
    (c.default, c.default_now) = (None, false);
    c.default_expr.clear();
    if !c.generated.is_empty() {
        return Err(error(
            1221,
            "Incorrect usage of DEFAULT and generated column",
        ));
    }
    if inside {
        return default_expression(c, e);
    }
    if let Some(scale) = current_time(e) {
        let fits = c.kind.is_time() && c.kind != ColumnType::Date && scale == c.scale;
        if !fits {
            return Err(invalid_default(c));
        }
        c.default_now = true;
        return Ok(());
    }
    if !stored::is_literal(e) {
        return default_expression(c, e);
    }
    let Some(v) = constant(vars, e)? else {
        return Err(unsupported("this DEFAULT"));
    };
    let mut v = v.get();
    if v.is_null() {
        if c.not_null {
            return Err(invalid_default(c));
        }
        return Ok(()); // the same as no default
    }
    match c.kind {
        ColumnType::Text | ColumnType::Json if !vars.modes.is_maria() => {
            if vars.modes.strict || !text_of(&v).is_empty() {
                return Err(no_default_allowed(c));
            }
            return Ok(());
        }
        ColumnType::Vector | ColumnType::Geometry => return Err(no_default_allowed(c)),
        _ => {}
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
    let mut stored = v;
    if c.kind == ColumnType::Timestamp {
        let known;
        (stored, known) = crate::functions::to_utc(&vars.zone, &v);
        if !known {
            return Err(invalid_default(c));
        }
    }
    c.default = Some(stored.to_owned());
    Ok(())
}

/// The column with this name and type and nothing else, or nothing if that is no definition.
pub fn column_alone(
    text: &str,
    maria: bool,
    notes: &mut Vec<Raised>,
) -> Result<Option<(Column, bool)>> {
    let sql = format!("CREATE TABLE t ({text})");
    let Ok(Stmt::CreateTable(s)) = Parser::new().parse_one(sql.as_bytes()) else {
        return Ok(None);
    };
    let [d] = &s.cols[..] else { return Ok(None) };
    let mut c = Column {
        name: d.name.name.o().as_str().into_owned(),
        ..Column::default()
    };
    let Some(t) = d.tp.as_deref() else {
        return Ok(None);
    };
    column_type(&mut c, t)?;
    let document = c.kind == ColumnType::Json;
    let mut names = names_of(&mut c, t, maria);
    for o in &d.options {
        match o.tp {
            ColumnOptionType::Collate => names.push(o.str_value.as_str().into_owned()),
            _ => return Ok(None),
        }
    }
    for name in names.iter().filter(|n| !n.is_empty()) {
        if is_binary(name) {
            c.binary |= c.kind.is_text();
        } else if c.kind.is_text() && !c.binary || c.kind.is_list() {
            c.collation = Collated(crate::variables::charset::stored_as(name, maria, notes)?);
        }
    }
    Ok(Some((c, document)))
}

/// The names of the character set and collation of a type. A document is a text in MariaDB.
fn names_of(c: &mut Column, t: &FieldType, maria: bool) -> Vec<String> {
    if c.kind == ColumnType::Json && maria {
        (c.kind, c.length) = (ColumnType::Text, TEXT_SIZES[3].1);
        return vec![Collation::BinaryPad.name().into()];
    }
    let of = |n: &parser::Str| n.as_str().into_owned();
    vec![of(t.get_charset()), of(t.get_collate())]
}

/// What the definition of a column says besides.
#[derive(Default)]
pub struct Also<'s> {
    pub primary: bool,
    pub unique: bool,
    /// A column of MariaDB whose texts must be JSON.
    pub document: bool,
    pub checks: Vec<&'s ColumnOption>,
    pub references: Vec<&'s ColumnOption>,
}

/// The column of a definition. `of` is the table.
pub fn column<'s>(vars: &mut Vars, d: &'s ColumnDef, of: &Design) -> Result<(Column, Also<'s>)> {
    let mut c = Column {
        name: d.name.name.o().as_str().into_owned(),
        ..Column::default()
    };
    let t = d.tp.as_deref();
    let t = t.ok_or_else(|| unsupported(format!("the type of column '{}'", c.name)))?;
    column_type(&mut c, t)?;
    let maria = vars.modes.is_maria();
    let mut also = Also {
        document: maria && c.kind == ColumnType::Json,
        ..Also::default()
    };
    let mut names = names_of(&mut c, t, maria);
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
            O::DefaultValue => default = o.expr.as_ref().map(|e| (e, false)),
            O::Check => match &*o.constraint_name.as_str() {
                DEFAULT => default = o.expr.as_ref().map(|e| (e, true)),
                n @ (VISIBLE | INVISIBLE) => c.invisible = n == INVISIBLE,
                _ => also.checks.push(o),
            },
            O::Generated => {
                let Some(e) = &o.expr else { continue };
                stored::check(Of::Generated, &c.name, e)?;
                (c.generated, c.stored) = (stored::text_of(e, &[])?, o.stored);
            }
            O::Reference => also.references.push(o),
            O::SRID => {
                if c.kind != ColumnType::Geometry {
                    return Err(error(
                        1221,
                        "Incorrect usage of SRID and non-geometry column",
                    ));
                }
                c.srid = Some(o.srid);
            }
            O::SecondaryEngineAttribute => {}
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
        c.collation = of.def.collation;
        if t.has_flag(mysql::BINARY_FLAG) {
            c.collation = Collated(Collation::BinaryPad);
        }
        c.collated = names.iter().any(|n| !n.is_empty());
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
    if c.kind == ColumnType::Geometry
        && let Some(name) = names[2..].first()
    {
        let text = format!("COLLATION '{name}' is not valid for CHARACTER SET 'binary'");
        return Err(error(1253, text));
    }
    also.document &= also.checks.is_empty();
    check_members(vars, &c)?;
    if let Some(e) = default {
        set_default(vars, &mut c, e.0, e.1)?;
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
