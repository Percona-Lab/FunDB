//! JSON_VALUE with its clauses.

use super::json::{Json, no_document, written};
use crate::clause::{Clause, marked, syntax};
use crate::convert::{assign, cut_fraction};
use crate::ddl::stored::{is_literal, parsed};
use crate::document::time_of;
use crate::error::{error, unsupported, wrong_arguments};
use crate::expr::{Build, Expr, Origin};
use crate::front::Cx;
use crate::scope::Binder;
use crate::types::Type;
use crate::value::{entire, number_in, to_number};
use fundb_collate::Collation;
use fundb_engine::{Error, Ready, Result};
use fundb_parser::{Expr as Ast, FieldType, P, mysql};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::json::{Builder, Doc, Item};
use fundb_store::{Arena, Kind, OwnedValue, Value};

/// What ON EMPTY or ON ERROR asks for.
pub enum Otherwise<T> {
    Unsaid,
    Null,
    Error,
    Default(T),
}

impl<T> Otherwise<T> {
    fn with<U>(&self, f: impl FnOnce(&T) -> Result<U>) -> Result<Otherwise<U>> {
        Ok(match self {
            Otherwise::Unsaid => Otherwise::Unsaid,
            Otherwise::Null => Otherwise::Null,
            Otherwise::Error => Otherwise::Error,
            Otherwise::Default(v) => Otherwise::Default(f(v)?),
        })
    }
}

/// What follows the path: RETURNING type, ... ON EMPTY, ... ON ERROR.
pub struct Clauses {
    pub to: Option<P<FieldType>>,
    pub empty: Otherwise<Ast>,
    pub wrong: Otherwise<Ast>,
}

pub fn clauses(text: &str) -> Result<Clauses> {
    let mut out = Clauses {
        to: None,
        empty: Otherwise::Unsaid,
        wrong: Otherwise::Unsaid,
    };
    let mut c = Clause::new(text);
    if c.accept(&["RETURNING"]) {
        let from = c.place();
        let to = c.until(&["NULL", "ERROR", "DEFAULT"]);
        let Ok(Ast::FuncCast(x)) = parsed(&format!("CAST(1 AS {to})")) else {
            c.back(from);
            return Err(c.syntax());
        };
        out.to = x.into_inner().tp;
    }
    for (word, place) in [("EMPTY", &mut out.empty), ("ERROR", &mut out.wrong)] {
        let from = c.place();
        let o = if c.accept(&["NULL"]) {
            Otherwise::Null
        } else if c.accept(&["ERROR"]) {
            Otherwise::Error
        } else if c.accept(&["DEFAULT"]) {
            let from = c.place();
            let text = c.until(&["ON"]);
            match parsed(text) {
                Ok(e) if is_constant(&e) => Otherwise::Default(e),
                _ => {
                    c.back(from);
                    return Err(c.syntax());
                }
            }
        } else {
            continue;
        };
        c.expect(&["ON"])?;
        if c.accept(&[word]) {
            *place = o;
        } else if word == "EMPTY" && c.accept(&["ERROR"]) {
            c.back(from); // there is only the other one
        } else {
            return Err(c.syntax());
        }
    }
    match c.is_done() {
        true => Ok(out),
        false => Err(c.syntax()),
    }
}

fn is_constant(e: &Ast) -> bool {
    let null = matches!(e, Ast::Value(v) if *v.value() == fundb_parser::Value::Null);
    is_literal(e) && !null
}

/// The type of the result and how errors name it.
#[derive(Debug)]
struct Target {
    column: Column,
    name: &'static str,
}

fn target(t: Option<&FieldType>) -> Result<Target> {
    let mut column = Column {
        kind: ColumnType::Varchar,
        length: 512,
        ..Column::default()
    };
    let Some(t) = t else {
        return Ok(Target {
            column,
            name: "STRING",
        });
    };
    let (length, scale) = (t.get_flen(), t.get_decimal().max(0));
    let c = &mut column;
    (c.length, c.scale) = (length.max(0) as u32, scale.min(255) as u8);
    let (kind, name) = match t.get_type() {
        mysql::TYPE_LONGLONG => {
            c.unsigned = t.has_flag(mysql::UNSIGNED_FLAG);
            let name = if c.unsigned { "UNSIGNED" } else { "SIGNED" };
            (ColumnType::BigInt, name)
        }
        mysql::TYPE_NEW_DECIMAL => {
            c.length = if c.length == 0 { 10 } else { c.length };
            (ColumnType::Decimal, "DECIMAL")
        }
        mysql::TYPE_FLOAT => (ColumnType::Float, "FLOAT"),
        mysql::TYPE_DOUBLE => (ColumnType::Double, "DOUBLE"),
        mysql::TYPE_DATE => (ColumnType::Date, "DATE"),
        mysql::TYPE_DATETIME => (ColumnType::Datetime, "DATETIME"),
        mysql::TYPE_DURATION => (ColumnType::Time, "TIME"),
        mysql::TYPE_YEAR => {
            c.unsigned = true;
            (ColumnType::Year, "YEAR")
        }
        mysql::TYPE_JSON => (ColumnType::Json, "JSON"),
        mysql::TYPE_VAR_STRING | mysql::TYPE_STRING => {
            c.binary = t.get_charset().as_str().eq_ignore_ascii_case("binary");
            if length < 0 {
                c.length = super::json::LONG;
            }
            (ColumnType::Varchar, "STRING")
        }
        _ => return Err(unsupported("JSON_VALUE with this type")),
    };
    c.kind = kind;
    if matches!(kind, ColumnType::Float | ColumnType::Double) {
        (c.length, c.scale) = (0, 0);
    }
    if matches!(kind, ColumnType::Datetime | ColumnType::Time) && scale > 6 {
        let text = format!("Too-big precision {scale} specified for 'CAST'. Maximum is 6.");
        return Err(error(1426, text));
    }
    Ok(Target { column, name })
}

impl Target {
    fn result(&self) -> Type {
        let c = &self.column;
        if c.kind == ColumnType::Varchar && c.binary {
            return Type::of(Kind::Bytes).length(c.length);
        }
        let mut t = Type::of_column(c).nullable();
        if c.kind != ColumnType::Year {
            t.width = None;
        }
        if t.kind == Kind::String {
            t.collation = Collation::BinaryPad;
        }
        t
    }

    /// A document as a value of the type, if it is one.
    fn convert<'a>(&self, d: Doc<'a>, arena: &'a Arena) -> Option<Value<'a>> {
        let c = &self.column;
        match c.kind {
            ColumnType::Json => return Some(Value::text_of(Kind::Json, d.0)),
            ColumnType::Varchar => {
                let s = match d.text() {
                    Some(s) => s,
                    None => written(arena, |out| d.write_unquoted(out)).ok()?.s,
                };
                let most = c.length as usize;
                let fits = s.len() <= most
                    || !c.binary && s.iter().filter(|&&b| b & 0xc0 != 0x80).count() <= most;
                let v = if c.binary {
                    Value::bytes(s)
                } else {
                    Value::string(s)
                };
                return fits.then_some(v);
            }
            k if k.is_time() || k == ColumnType::Time => {
                let v = time_of(d, k)?;
                let clock = |s: &[u8]| s.iter().any(|b| matches!(b, b' ' | b'T' | b':'));
                if k == ColumnType::Datetime && d.text().is_some_and(|s| !clock(s.trim_ascii())) {
                    return None;
                }
                return Some(cut_fraction(&v, c.scale, arena));
            }
            _ => {}
        }
        let fraction = !matches!(c.kind, ColumnType::BigInt | ColumnType::Year);
        let n = match d.item() {
            Item::Array(_) | Item::Object(_) | Item::Null | Item::Opaque(..) => return None,
            Item::Bool(_) if c.kind == ColumnType::Year => return None,
            Item::Text(s) if !entire(s, fraction) || s.ends_with(b" ") => return None,
            Item::Text(s) => number_in(&Value::string(s), arena),
            _ => to_number(&d.scalar(arena)?, arena),
        };
        if c.kind == ColumnType::Year {
            let year = n.as_float().round();
            let fits = year == 0.0 || (1901.0..=2155.0).contains(&year);
            return fits.then(|| Value::uint(year as u64));
        }
        assign(c, &n, 1, arena).ok()
    }

    /// The value of DEFAULT.
    fn default(&self, v: &Value, arena: &Arena) -> Result<OwnedValue> {
        let truncated = |name: &str, v: &Value| {
            let text = String::from_utf8_lossy(v.s);
            error(1292, format!("Truncated incorrect {name} value: '{text}'"))
        };
        let c = &self.column;
        let text = v.kind == Kind::String;
        if text && c.kind == ColumnType::BigInt && !entire(v.s, false) {
            return Err(truncated(&format!("INTEGER {}", self.name), v));
        }
        let mut b = Builder::default();
        if text && c.kind == ColumnType::Json {
            fundb_store::json::parse(v.s, &mut b).map_err(|e| no_document(e, 0, "json_value"))?;
        } else {
            b.value(v, 15, false);
        }
        if let Some(v) = self.convert(b.doc(), arena) {
            return Ok(v.to_owned());
        }
        let time = c.kind.is_time() || c.kind == ColumnType::Time;
        let is_one = match time {
            true => time_of(b.doc(), c.kind).is_some(),
            false => entire(v.s, true),
        };
        if text && c.kind != ColumnType::Varchar && !is_one {
            let name = match time {
                true => self.name.to_lowercase(),
                false => self.name.into(),
            };
            return Err(truncated(&name, v));
        }
        let name = match self.name {
            "STRING" => "CHAR",
            n => n,
        };
        Err(outside(&format!("{name} DEFAULT")))
    }
}

fn outside(name: &str) -> Error {
    error(
        1690,
        format!("{name} value is out of range in 'json_value'"),
    )
}

/// The function with what its clauses say.
#[derive(Debug)]
struct JsonValue {
    of: Json,
    to: Target,
    empty: Otherwise<OwnedValue>,
    wrong: Otherwise<OwnedValue>,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Otherwise<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Otherwise::Default(v) => v.fmt(f),
            Otherwise::Error => f.write_str("Error"),
            _ => f.write_str("Null"),
        }
    }
}

impl Otherwise<OwnedValue> {
    /// What takes the place of the error `e`.
    pub fn give<'a>(&self, e: Error, arena: &'a Arena) -> Result<Value<'a>> {
        match self {
            Otherwise::Error => Err(e),
            Otherwise::Default(v) => Ok(v.get().copied_to(arena)?),
            _ => Ok(Value::NULL),
        }
    }
}

impl Ready for JsonValue {
    fn call<'a>(&self, cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let c = self.of.with(a, arena);
        let path = c.path(1, true)?;
        let d = match c.doc(0) {
            Ok(d) => d,
            Err(Error::Raised(e)) if e.code == 3141 => {
                if !matches!(self.wrong, Otherwise::Error) {
                    cx.warn(e.code, e.text.clone());
                }
                return self.wrong.give(Error::Raised(e), arena);
            }
            Err(e) => return Err(e),
        };
        let (mut found, mut count) = (None, 0);
        match path.is_wild() {
            false => found = path.one(d),
            true => path.each(d, true, &mut |d, _| {
                (found, count) = (Some(d), count + 1);
                count < 2
            }),
        }
        let Some(d) = found else {
            let text = "No value was found by 'json_value' on the specified path.";
            return self.empty.give(error(3966, text), arena);
        };
        if count > 1 {
            let text = "More than one value was found by 'json_value' on the specified path.";
            return self.wrong.give(error(3967, text), arena);
        }
        if d.is_null() {
            return Ok(Value::NULL);
        }
        match self.to.convert(d, arena) {
            Some(v) => Ok(v),
            None => self.wrong.give(outside(self.to.name), arena),
        }
    }

    fn name(&self) -> &'static str {
        "json_value"
    }
}

impl Binder<'_> {
    /// `e IS JSON kind`, which only MariaDB has.
    pub fn is_json(&mut self, e: &Ast, kind: &str, not: bool) -> Result<Expr> {
        if !self.build.modes.is_maria() {
            return Err(syntax(kind));
        }
        let words = kind.to_ascii_uppercase();
        let words: Vec<&str> = words.split_ascii_whitespace().collect();
        let kind = match words.get(1) {
            Some(&"SCALAR") => b's',
            Some(&"ARRAY") => b'[',
            Some(&"OBJECT") => b'{',
            _ => 0,
        };
        let e = self.expr(e)?;
        let e = self.build.is_document(e, kind, words.contains(&"WITH"));
        Ok(if not { self.build.not(e) } else { e })
    }

    pub fn json_value(&mut self, shown: &str, args: &[Ast]) -> Result<Expr> {
        let (args, clause) = match args {
            [d, p, c] if marked(c).is_some() => (&args[..2], marked(c).map(|t| (t, d, p))),
            [_, _] => (args, None),
            [_] => return Err(syntax(")")),
            [_, _, more @ ..] => {
                let more: Vec<_> = more.iter().map(crate::bind::restored).collect();
                return Err(syntax(&format!(",{})", more.join(","))));
            }
            _ => return Err(wrong_arguments(shown)),
        };
        if !matches!(crate::bind::bare(&args[1]), Ast::ParamMarker(_)) && !is_constant(&args[1]) {
            return Err(syntax(&format!("{})", crate::bind::restored(&args[1]))));
        }
        let said = clauses(clause.map_or("", |c| c.0))?;
        let to = target(said.to.as_deref())?;
        let arena = Arena::new(1 << 24);
        let mut default = |e: &Ast| {
            let e = self.expr(e)?;
            let v = e.value().unwrap_or(Value::NULL);
            to.default(&v, &arena)
        };
        let empty = said.empty.with(&mut default)?;
        let wrong = said.wrong.with(&mut default)?;
        let args = self.all(args)?;
        Ok(made(&self.build, args, to, empty, wrong))
    }
}

fn made(
    b: &Build,
    args: Vec<Expr>,
    to: Target,
    empty: Otherwise<OwnedValue>,
    wrong: Otherwise<OwnedValue>,
) -> Expr {
    let t = to.result();
    let (of, args) = Json::new("json_value", args);
    let f = JsonValue {
        of,
        to,
        empty,
        wrong,
    };
    let mut e = b.ready(t, f, args, true);
    e.origin = Origin::Function("json_value");
    e
}
