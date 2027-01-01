//! Functions that choose between their arguments, and those about the session.

use super::number::as_real;
use super::{Entry, MANY, Returns, entry, special};
use crate::compare::Place;
use crate::error::error;
use crate::expr::{Arm, Build, Expr, Origin, PER_ROW};
use crate::front::{Cx, Front};
use crate::types::{Document, Type};
use crate::value::bits;
use fundb_engine::{Cmp, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value};
use std::time::Duration;

const NAME: Type = Type::of(Kind::String).length(64);
const NUMBER: Type = Type::of(Kind::Int).always();
const ID: Type = Type::of(Kind::Uint).always();

pub const TABLE: &[Entry] = &[
    special("coalesce", 1, MANY, coalesce),
    special("ifnull", 2, 2, |b, args| {
        let mut e = coalesce(b, args)?;
        if e.t.is_integer() && e.t.width.is_none() {
            e.t.width = Some(ColumnType::BigInt);
        }
        Ok(e)
    }),
    special("if", 3, 3, choose),
    special("nullif", 2, 2, nullif),
    special(
        "any_value",
        1,
        1,
        |b, mut args| Ok(b.silent(args.remove(0))),
    ),
    special("isnull", 1, 1, |b, mut args| {
        Ok(b.is_null(args.remove(0), false))
    }),
    entry("database", 0, 0, Returns::Session(NAME), database),
    entry("user", 0, 0, Returns::Session(NAME.always()), user),
    entry(
        "current_user",
        0,
        0,
        Returns::Session(NAME.always()),
        current_user,
    ),
    entry(
        "current_role",
        0,
        0,
        Returns::Session(NAME),
        |cx, arena, _| {
            let roles = cx.front::<Front>()?.shared().roles.clone();
            Ok(match roles {
                Some(r) => Value::string(arena.copy(r.as_bytes())?),
                None => Value::NULL,
            })
        },
    ),
    entry("connection_id", 0, 0, Returns::Session(ID), |cx, _, _| {
        Ok(Value::uint(cx.front::<Front>()?.shared().id))
    }),
    entry(
        "version",
        0,
        0,
        Returns::Session(NAME.always()),
        |cx, _, _| {
            let compat = cx.front::<Front>()?.modes.compat;
            Ok(Value::string(crate::version(compat).as_bytes()))
        },
    ),
    entry("found_rows", 0, 0, Returns::Session(NUMBER), |cx, _, _| {
        Ok(Value::int(cx.front::<Front>()?.shared().found_rows as i64))
    }),
    entry("row_count", 0, 0, Returns::Session(NUMBER), |cx, _, _| {
        Ok(Value::int(cx.front::<Front>()?.shared().row_count))
    }),
    special("last_insert_id", 0, 1, |b, args| {
        Ok(if args.is_empty() {
            b.session(ID, last_insert_id, args, 0)
        } else {
            b.session(ID.nullable(), set_insert_id, args, PER_ROW)
        })
    }),
    special("sleep", 1, 1, |b, mut args| {
        let time = b.as_number(args.remove(0), false);
        Ok(b.session(NUMBER, sleep, vec![time], PER_ROW))
    }),
];

fn coalesce(b: &mut Build, mut args: Vec<Expr>) -> Result<Expr> {
    let mut t = args[0].t;
    for a in &args[1..] {
        t = t.merge(a.t);
    }
    t.truth &= b.modes.is_maria();
    t.not_null = args.iter().any(|a| a.t.not_null);
    let Some(last) = args.pop() else {
        return Ok(Expr::null());
    };
    let text = t.kind == Kind::String;
    let arms = args.into_iter().map(|a| Arm {
        when: if text && a.t.is_year() {
            b.as_text(a)
        } else {
            a
        },
        then: None,
    });
    let arms = arms.collect();
    let e = b.case(arms, last, t);
    if t.kind != Kind::Decimal {
        return Ok(b.silent(e));
    }
    let scale = Expr::info(t.scale as i64);
    Ok(b.strict(t, super::number::all_digits, vec![e, scale]))
}

fn choose(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let Ok([when, then, other]) = <[Expr; 3]>::try_from(args) else {
        return Ok(Expr::null());
    };
    let when = match when.t.kind {
        Kind::Json => b.as_number(when, false),
        _ => when,
    };
    let mut t = then.t.merge(other.t);
    t.truth &= b.modes.is_maria();
    let arm = Arm {
        when: b.condition(when),
        then: Some(then),
    };
    Ok(b.case(vec![arm], other, t))
}

fn nullif(b: &mut Build, args: Vec<Expr>) -> Result<Expr> {
    let Ok([l, r]) = <[Expr; 2]>::try_from(args) else {
        return Ok(Expr::null());
    };
    let year = l
        .known()
        .filter(|v| r.t.is_year() && v.is_integer() && (1..100).contains(&v.n));
    let l = match year.map(|v| v.as_int()) {
        Some(y) => Expr::literal(&Value::int(y + if y < 70 { 2000 } else { 1900 })),
        None => l,
    };
    let mut t = l.t.nullable();
    t.truth &= b.modes.is_maria();
    // MySQL computes it again for the result.
    let same = b.compare("nullif", (Cmp::Eq, false), l.clone(), r, Place::Lenient)?;
    let arm = Arm {
        when: same,
        then: Some(Expr::null()),
    };
    Ok(b.case(vec![arm], l, t))
}

impl Build {
    /// The user variable `name`, whose type is that of its present value.
    pub fn user_variable(&self, name: &str, t: Type) -> Expr {
        let name = Expr::constant(&Value::string(name.as_bytes()));
        Expr {
            origin: Origin::Variable,
            ..self.session(t, get_variable, vec![name], 0)
        }
    }

    /// @name := value
    pub fn set_user_variable(&self, name: &str, value: Expr) -> Expr {
        let name = Expr::constant(&Value::string(name.as_bytes()));
        let value = match value.t.kind {
            Kind::Json => self.as_text(value), // a variable has no such type
            _ => value,
        };
        let t = Type {
            document: Document::No,
            ..value.t
        };
        self.session(t, set_variable, vec![name, value], PER_ROW)
    }
}

fn get_variable<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = cx.front::<Front>()?.shared();
    let name = std::str::from_utf8(a[0].s).unwrap_or("");
    match s.user_variables.get(name) {
        Some(v) => Ok(v.get().copied_to(arena)?),
        None => Ok(Value::NULL),
    }
}

/// How many user variables a session can have.
const MOST_VARIABLES: usize = 10_000;

fn set_variable<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let mut s = cx.front::<Front>()?.shared();
    let name = std::str::from_utf8(a[0].s).unwrap_or("");
    if s.user_variables.len() >= MOST_VARIABLES && !s.user_variables.contains_key(name) {
        return Err(error(
            1041,
            "Out of memory; there are too many user variables",
        ));
    }
    s.user_variables.insert(name.into(), a[1].to_owned());
    Ok(a[1])
}

fn database<'a>(cx: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    match &cx.front::<Front>()?.shared().schema {
        Some(s) => Ok(Value::string(arena.copy(s.as_bytes())?)),
        None => Ok(Value::NULL),
    }
}

fn user<'a>(cx: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let s = cx.front::<Front>()?.shared();
    let name = format!("{}@{}", s.user, s.host);
    Ok(Value::string(arena.copy(name.as_bytes())?))
}

fn current_user<'a>(cx: &mut Cx, arena: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    let name = cx.front::<Front>()?.shared().account.clone();
    Ok(Value::string(arena.copy(name.as_bytes())?))
}

/// The statement waits when this chunk of rows is done.
fn sleep<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let time = as_real(&a[0], arena);
    if a[0].is_null() || time < 0.0 {
        return Err(error(1210, "Incorrect arguments to sleep."));
    }
    if !cx.cut {
        cx.pause += Duration::from_secs_f64(time.min(1e9));
    }
    Ok(Value::int(cx.cut as i64))
}

fn last_insert_id<'a>(cx: &mut Cx, _: &'a Arena, _: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::uint(cx.front::<Front>()?.shared().last_insert_id))
}

fn set_insert_id<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(a[0]);
    }
    let n = bits(&a[0], arena);
    let mut s = cx.front::<Front>()?.shared();
    (s.last_insert_id, s.new_insert_id) = (n, Some(n));
    Ok(Value::uint(n))
}
