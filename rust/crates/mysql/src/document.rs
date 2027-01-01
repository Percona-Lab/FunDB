//! JSON documents beside other values: how each becomes the other where MySQL needs it.

use crate::error::error;
use crate::expr::{Build, Expr, Node, Origin};
use crate::front::{Cx, doubtful, first};
use crate::functions::Member;
use crate::types::Type;
use crate::value::{entire, number_in, to_number};
use fundb_engine::{Function, Ready, Result};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::json::{Doc, Item};
use fundb_store::{Arena, Kind, Value, datetime};

/// What a message calls a value that becomes something else.
fn called(e: &Expr) -> String {
    if let Origin::Function(name) = e.origin {
        return name.into();
    }
    match &e.node {
        Node::Column(c) => c.name.to_string(),
        Node::Call(c) => c.ready.as_ref().map_or("", |r| r.name()).into(),
        _ => String::new(),
    }
}

impl Build {
    /// The document that is equal to a value.
    pub fn as_json(&mut self, e: Expr) -> Expr {
        if e.t.kind == Kind::Json || e.t.is_null() && e.value().is_some() {
            return e;
        }
        let e = self.exact(e);
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Json)
        };
        let f = AsJson(Member::of(&e.t));
        self.ready(t, f, vec![e], true)
    }

    /// A document as a number or time. What is none gives a warning.
    pub fn from_json(&self, e: Expr, to: ColumnType) -> Expr {
        let t = match to {
            ColumnType::Double => Type::of(Kind::Float),
            ColumnType::Date => Type::of(Kind::Date),
            ColumnType::Datetime => Type::of(Kind::Datetime).scale(6),
            ColumnType::Time => Type::of(Kind::Time).scale(6),
            _ => Type::of(Kind::Json), // any number, which is to be converted further
        };
        let name = match called(&e) {
            n if n.is_empty() => "cast_as_json".into(),
            n => n,
        };
        self.ready(t, FromJson { to, name }, vec![e], true)
    }

    /// Of values that are compared with each other, documents become numbers if there is one and
    /// `numbers` is set, and texts otherwise, as in CASE, BETWEEN and GREATEST.
    pub fn without_json(&self, list: &mut [Expr], numbers: bool) {
        if !list.iter().any(|e| e.t.kind == Kind::Json) {
            return;
        }
        let numbers = numbers && list.iter().any(|e| e.t.is_number());
        for e in list.iter_mut().filter(|e| e.t.kind == Kind::Json) {
            let of = std::mem::replace(e, Expr::null());
            *e = match numbers {
                true => self.from_json(of, ColumnType::Double),
                false => self.as_text(of),
            };
        }
    }

    /// An item of ORDER BY, where there is a warning about arrays and objects.
    pub fn sorted(&mut self, e: Expr) -> Expr {
        if e.t.kind != Kind::Json {
            return e;
        }
        let once = self.once(&Expr::null());
        let f: Function = |cx, _, a| {
            let d = Doc(a[0].s);
            if (d.is_array() || d.is_object()) && first(cx, a[1].as_int())? {
                let text =
                    "This version of MySQL doesn't yet support 'sorting of non-scalar JSON values'";
                cx.warn(1235, text);
            }
            Ok(a[0])
        };
        self.strict(e.t, f, vec![e, once])
    }

    /// Warns that MySQL compares documents as other values somewhere.
    pub fn incomparable(&mut self, place: &str) {
        let text =
            format!("This version of MySQL doesn't yet support 'comparison of JSON {place}'");
        self.note(1235, text);
    }

    /// Whether a document is something else than the number 0.
    pub fn json_truth(&mut self, e: Expr) -> Expr {
        let t = Type {
            not_null: e.t.not_null,
            ..Type::TRUTH
        };
        self.note(3986, "Evaluating a JSON value in SQL boolean context does an implicit comparison against JSON integer 0; if this is not what you want, consider converting JSON to a SQL numeric type with JSON_VALUE RETURNING");
        let f: Function = |_, _, a| Ok(Value::int(!is_zero(Doc(a[0].s)) as i64));
        self.strict(t, f, vec![e])
    }

    /// A document that is stored in a column of another type.
    pub fn for_column(&self, e: Expr, to: ColumnType) -> Expr {
        match part_of(to) {
            Some(to) if e.t.kind == Kind::Json => self.from_json(e, to),
            _ => e,
        }
    }
}

/// What a document becomes first for a column. Nothing if it stays one or is stored as text.
fn part_of(to: ColumnType) -> Option<ColumnType> {
    Some(match to {
        ColumnType::Json
        | ColumnType::Char
        | ColumnType::Varchar
        | ColumnType::Text
        | ColumnType::Bit
        | ColumnType::Enum
        | ColumnType::Set => return None,
        ColumnType::Float => ColumnType::Double,
        ColumnType::Timestamp => ColumnType::Datetime,
        to => to,
    })
}

/// A document as what can be converted for a column.
pub fn part_for<'a>(c: &Column, v: &Value<'a>, row: u64, arena: &'a Arena) -> Result<Value<'a>> {
    match part_of(c.kind) {
        Some(to) => {
            let (v, fits) = part(Doc(v.s), to, arena);
            match fits {
                true => Ok(v),
                false => Err(error(3156, wrong(to, &c.name, row))),
            }
        }
        None if c.kind == ColumnType::Json => Ok(*v),
        None => Ok(Value::string(v.text(arena))),
    }
}

/// Whether a document is equal to the number 0.
pub fn is_zero(d: Doc) -> bool {
    matches!(
        d.item(),
        Item::Int(_) | Item::Uint(_) | Item::Double(_) | Item::Decimal(_)
    ) && d.as_float() == 0.0
}

#[derive(Debug)]
struct AsJson(Member);

impl Ready for AsJson {
    fn call<'a>(&self, _: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        crate::functions::made_json(arena, |b| {
            self.0.add(&a[0], b);
            Ok(())
        })
    }
}

#[derive(Debug)]
struct FromJson {
    to: ColumnType,
    /// What messages call the document.
    name: String,
}

impl Ready for FromJson {
    fn call<'a>(&self, cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let (v, fits) = part(Doc(a[0].s), self.to, arena);
        if !fits {
            doubtful(cx, 3156, wrong(self.to, &self.name, cx.row_number()))?;
        }
        Ok(v)
    }
}

/// A document as a number or time, and whether it is one.
fn part<'a>(d: Doc<'a>, to: ColumnType, arena: &'a Arena) -> (Value<'a>, bool) {
    if matches!(
        to,
        ColumnType::Date | ColumnType::Datetime | ColumnType::Time
    ) {
        let v = time_of(d, to);
        return (v.unwrap_or(Value::NULL), v.is_some());
    }
    let (n, fits) = match d.item() {
        Item::Text(s) => {
            let fraction = matches!(to, ColumnType::Double | ColumnType::Decimal);
            (number_in(&Value::string(s), arena), entire(s, fraction))
        }
        Item::Null | Item::Array(_) | Item::Object(_) | Item::Opaque(..) => (Value::int(0), false),
        _ => (d.scalar(arena).unwrap_or(Value::NULL), true),
    };
    let n = to_number(&n, arena);
    match to {
        ColumnType::Double => (Value::float(n.as_float()), fits),
        _ => (n, fits),
    }
}

fn wrong(to: ColumnType, name: &str, row: u64) -> String {
    let to = match to {
        ColumnType::Double => "DOUBLE",
        ColumnType::Decimal => "DECIMAL",
        ColumnType::Date => "DATE",
        ColumnType::Datetime => "DATETIME/TIMESTAMP",
        ColumnType::Time => "TIME",
        _ => "INTEGER",
    };
    format!("Invalid JSON value for CAST to {to} from column {name} at row {row}")
}

/// The time that a document is, or that its text has.
pub fn time_of(d: Doc, to: ColumnType) -> Option<Value<'static>> {
    let v = match d.item() {
        Item::Time(v, _) => v,
        Item::Text(s) => {
            let clock = s.contains(&b':') && !s.contains(&b'T');
            let date = |s| datetime::parse_loose_datetime(s, 6, false).map(|(v, _)| v);
            match to {
                ColumnType::Time if !clock => return None,
                ColumnType::Time => datetime::parse_clock(s, 6)
                    .map(|t| t.0)
                    .or_else(|| date(s))?,
                _ => date(s)?,
            }
        }
        _ => return None,
    };
    Some(match (to, v.kind) {
        (ColumnType::Time, Kind::Datetime) => datetime::time_of_day(&v),
        (ColumnType::Time, Kind::Time) => v,
        (_, Kind::Time) | (ColumnType::Time, _) => return None,
        (ColumnType::Date, _) => datetime::to_date(&v),
        _ => Value::number_of(Kind::Datetime, 6, v.n),
    })
}
