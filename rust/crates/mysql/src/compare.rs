//! Comparisons: how the two sides are made comparable, as MySQL does it.

use crate::error::{code, error};
use crate::expr::{Build, Compare, Expr, Like, Node, Origin};
use crate::front::{Cx, Front, conversion, first, truncated};
use crate::types::{Document, Type, mixed};
use crate::value::{self, check_as, date_digits, of_whole, printable, to_number, trim};
use fundb_collate::Collation;
use fundb_engine::{Cmp, Function, Kernel, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value, datetime, decimal};
use std::cmp::Ordering;

/// The scale of a byte string that stands for a date that makes no sense. It is not equal to
/// anything, and neither before nor after it.
const NO_DATE: u8 = 255;

pub fn name_of(op: Cmp) -> &'static str {
    match op {
        Cmp::Eq => "=",
        Cmp::Ne => "<>",
        Cmp::Lt => "<",
        Cmp::Le => "<=",
        Cmp::Gt => ">",
        Cmp::Ge => ">=",
    }
}

/// Where a comparison is, for the rules about texts that are no dates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Alone,
    /// In BETWEEN or an IN with one value: no error, it just does not hold.
    Lenient,
    /// In a longer list.
    Listed,
}

impl Build {
    /// l op r, or `<=>` if `null_safe` is set. Errors call it `name`.
    pub fn compare(
        &mut self,
        name: &str,
        (op, null_safe): (Cmp, bool),
        l: Expr,
        r: Expr,
        place: Place,
    ) -> Result<Expr> {
        let (l, r) = match l.t.kind == Kind::Json || r.t.kind == Kind::Json {
            true => (self.as_json(l), self.as_json(r)),
            false => (l, r),
        };
        let of = (l.t, r.t);
        let (l, r) = (self.compared(l, &of.1), self.compared(r, &of.0));
        let (of_l, of_r) = (side(&l), side(&r));
        // Neither the values of a list nor what is compared with a range are short for a year.
        let (l, r) = match place {
            Place::Listed => (l, r),
            _ if name == "between" => (l, self.as_year(r, &of_l)),
            _ => (self.as_year(l, &of_r), self.as_year(r, &of_l)),
        };
        let (l, r) = self.aligned(name, l, r)?;
        let (l, r) = self.clocked(l, r);
        let (of_l, of_r) = (side(&l), side(&r));
        let (l, r) = (self.timed(l, &of_r, place), self.timed(r, &of_l, place));
        let (of_l, of_r) = (side(&l), side(&r));
        let (l, r) = (self.numbered(l, &of_r.t), self.numbered(r, &of_l.t));
        let not_null = null_safe || l.t.not_null && r.t.not_null;
        let t = Type {
            not_null,
            ..Type::TRUTH
        };
        let deps = l.deps | r.deps;
        let simple = |e: &Expr| matches!(e.node, Node::Const(_) | Node::Column(_) | Node::Param(_));
        let null = |e: &Expr| e.value().is_some_and(|v| v.is_null());
        let computed = |node| Expr {
            t,
            node,
            deps: 0,
            origin: Origin::Computed,
        };
        if !null_safe && simple(&l) && simple(&r) && (null(&l) || null(&r)) {
            return Ok(computed(Node::Const(Value::NULL.to_owned())));
        }
        if let (Some(a), Some(b)) = (l.value(), r.value()) {
            let arena = Arena::new(1 << 20);
            if null_safe && (a.is_null() || b.is_null()) {
                let same = Value::int((a.is_null() == b.is_null()) as i64);
                return Ok(computed(Node::Const(same.to_owned())));
            }
            if let (Ok(a), Ok(b)) = (a.copied_to(&arena), b.copied_to(&arena))
                && let Ok(o) = value::compare(&a, &b, &arena)
            {
                let v = Value::int(op.holds(o) as i64);
                return Ok(computed(Node::Const(v.to_owned())));
            }
        }
        Ok(Expr {
            t,
            deps,
            node: Node::Compare(Box::new(Compare {
                op,
                null_safe,
                sides: [l, r],
            })),
            origin: Origin::Computed,
        })
    }

    /// Gives the texts of `left IN (rows)` one collation, member by member.
    pub fn one_collation(&self, left: Vec<Expr>, rows: &mut [Vec<Expr>]) -> Result<Vec<Expr>> {
        let mut out = Vec::with_capacity(left.len());
        for (i, l) in left.into_iter().enumerate() {
            let mut t = l.t;
            for r in rows.iter() {
                let (collation, firm, known) = mixed(&t, &r[i].t);
                if !known {
                    return Err(error(
                        1271,
                        "Illegal mix of collations for operation ' IN '",
                    ));
                }
                if t.compares_as_text() || r[i].t.compares_as_text() {
                    t = Type {
                        kind: Kind::String,
                        collation,
                        firm,
                        ..t
                    };
                }
            }
            let fit = |e: Expr| match e.t.kind {
                Kind::String if e.t.collation != t.collation => self.recollated(e, t.collation),
                _ => e,
            };
            for r in rows.iter_mut() {
                r[i] = fit(r[i].clone());
            }
            out.push(fit(l));
        }
        Ok(out)
    }

    /// Compares rows by their first members, then the second and so on.
    pub fn compare_rows(
        &mut self,
        (op, null_safe): (Cmp, bool),
        l: &[Expr],
        r: &[Expr],
        place: Place,
    ) -> Result<Expr> {
        let name = if null_safe { "<=>" } else { name_of(op) };
        let last = l.len() - 1;
        let pair = |b: &mut Build, op, i: usize| {
            b.compare(name, (op, null_safe), l[i].clone(), r[i].clone(), place)
        };
        if last == 0 {
            return pair(self, op, 0);
        }
        if matches!(op, Cmp::Eq | Cmp::Ne) {
            let all: Result<Vec<_>> = (0..=last).map(|i| pair(self, op, i)).collect();
            return Ok(if op == Cmp::Eq {
                self.and(all?)
            } else {
                self.or(all?)
            });
        }
        let strict = match op {
            Cmp::Le => Cmp::Lt,
            Cmp::Ge => Cmp::Gt,
            op => op,
        };
        let mut e = pair(self, op, last)?;
        for i in (0..last).rev() {
            let (this, same) = (pair(self, strict, i)?, pair(self, Cmp::Eq, i)?);
            let rest = self.and(vec![same, e]);
            e = self.or(vec![this, rest]);
        }
        Ok(e)
    }

    /// A number like 20 that is compared with a YEAR column is 2020.
    fn as_year(&mut self, e: Expr, other: &Side) -> Expr {
        if other.t.width != Some(ColumnType::Year)
            || other.column.is_none()
            || e.origin == Origin::Computed
        {
            return e;
        }
        let origin = e.origin;
        let e = self.call(e.t, full_year, vec![e]);
        Expr { origin, ..e }
    }

    /// What a TIME and a value of another type are compared as: with a date it is a time of today,
    /// with a text that is no constant a text. A constant text is a TIME if it can be.
    fn clocked(&mut self, l: Expr, r: Expr) -> (Expr, Expr) {
        if r.t.kind == Kind::Time && l.t.kind != Kind::Time {
            let (r, l) = self.clocked(r, l);
            return (l, r);
        }
        if l.t.kind != Kind::Time || r.t.kind == Kind::Time {
            return (l, r);
        }
        if r.t.is_time() {
            let t = Type {
                not_null: l.t.not_null,
                ..Type::of(Kind::Datetime).scale(l.t.scale)
            };
            return (self.session(t, today, vec![l], 0), r);
        }
        if !r.t.is_text() && !r.t.is_list() {
            return (l, r);
        }
        if self.modes.is_maria() {
            let once = self.once(&r);
            let t = Type::of(Kind::Time).scale(6);
            return (l, self.strict(t, clock, vec![r, once]));
        }
        let Some(v) = r.value() else {
            if matches!(r.origin, Origin::Parameter | Origin::Variable) {
                return (l, r); // it is known when the values are compared
            }
            let (l, r) = (self.as_text(l), self.as_text(r));
            return (self.recollated(l, r.t.collation), r);
        };
        if let Some((t, true)) = datetime::parse_clock(v.s, 6) {
            return (l, Expr::constant(&t));
        }
        let name = l.column().map_or("", |c| &c.name);
        let name = Expr::constant(&Value::string(name.as_bytes()));
        let once = self.once(&r);
        let l = self.as_text(l);
        let l = self.recollated(l, r.t.collation);
        let r = self.call(r.t, no_clock, vec![r, name, once]);
        (l, r)
    }

    /// Converts a text that is compared with a date.
    fn timed(&mut self, e: Expr, other: &Side, place: Place) -> Expr {
        if !other.t.is_time() {
            return e;
        }
        let t = Type::of(Kind::Datetime).scale(6);
        if e.t.is_integer() && e.t.width == Some(ColumnType::Year) {
            return self.call(Type::of(Kind::Datetime), start_of_year, vec![e]); // 2026 is 2026-00-00
        }
        let number = e.t.is_integer() || e.t.kind == Kind::Decimal;
        if number {
            if other.column.is_none() || e.origin == Origin::Computed {
                return e;
            }
            if e.origin != Origin::Literal {
                return self.call(t, date_of_number, vec![e]);
            }
            let as_date = self.call(t, date_of_number, vec![e.clone()]); // like 20261228
            return match as_date.value() {
                Some(v) if v.is_time() => as_date,
                _ => e,
            };
        }
        let e = if e.t.is_list() { self.as_text(e) } else { e };
        if !e.t.is_text() {
            return e;
        }
        let how = (other.t.kind == Kind::Date) as i64
            | ((e.origin == Origin::Parameter) as i64 * PARAMETER)
            | ((e.origin == Origin::Variable) as i64 * VARIABLE)
            | (e.is_fixed() as i64 * FIXED)
            | ((place != Place::Alone) as i64 * LENIENT)
            | ((place == Place::Listed) as i64 * LISTED)
            | ((other.t.width == Some(ColumnType::Timestamp)) as i64 * STAMP)
            | (self.modes.is_maria() as i64 * MARIA);
        let once = self.once(&e);
        let name = other.column.as_deref().unwrap_or("");
        let args = vec![
            e,
            Expr::info(how),
            Expr::constant(&Value::string(name.as_bytes())),
            once,
        ];
        self.call(t, moment, args)
    }

    /// Converts the texts of x BETWEEN y AND z if y or z is a date, but x is not.
    pub fn range(&mut self, mut list: [Expr; 3]) -> [Expr; 3] {
        if list.iter().any(|e| e.t.kind == Kind::Json) {
            self.incomparable("in the BETWEEN operator");
        }
        self.without_json(&mut list, true);
        list[0].t.document = list[0].t.document.min(Document::Counted);
        if list[0].t.is_text()
            && let Some(when) = list.iter().find(|e| e.t.is_time()).map(side)
        {
            for e in &mut list {
                let text = std::mem::replace(e, Expr::null());
                *e = self.timed(text, &when, Place::Lenient);
            }
        } else if let Some(t) = list.iter().map(|e| e.t).find(Type::is_number) {
            list = list.map(|e| self.numbered(e, &t));
        }
        list
    }

    /// An integer as one with the bits of `e`, signed or not as `of`. So CASE, FIELD and IN with a
    /// list that has to be computed compare integers in MySQL: -1 is 18446744073709551615.
    pub fn same_bits(&self, e: Expr, of: &Type) -> Expr {
        let small = e.value().is_some_and(|v| v.as_int() >= 0);
        if e.t.kind == of.kind || small || !e.t.is_integer() || !of.is_integer() {
            return e;
        }
        let (t, f): (_, fundb_engine::Function) = match of.kind {
            Kind::Int => (Kind::Int, |_, _, a| Ok(Value::int(a[0].n as i64))),
            _ => (Kind::Uint, |_, _, a| Ok(Value::uint(a[0].n))),
        };
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(t)
        };
        self.strict(t, f, vec![e])
    }

    /// Has a text that is compared with a number warn if it is none.
    pub fn numbered(&mut self, e: Expr, other: &Type) -> Expr {
        if !other.is_number() || !e.t.is_text() {
            return e;
        }
        let e = self.counted(self.unwritten(e));
        if !e.t.is_text() {
            return e;
        }
        // A text that is compared with an integer is a DECIMAL in MariaDB.
        let exact = self.modes.is_maria() && other.is_integer();
        let once = if e.t.kind == Kind::Bytes && e.value().is_some() {
            Expr::info(-1)
        } else {
            self.once(&e)
        };
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Float)
        };
        let f = if exact {
            number::<true>
        } else {
            number::<false>
        };
        let n = self.call(t, f, vec![e, once]);
        match n.value() {
            Some(v) => Expr::constant(&v),
            None => n,
        }
    }

    /// of LIKE pattern.
    pub fn like(&mut self, of: Expr, pattern: Expr, escape: char) -> Result<Expr> {
        let text = |e: Expr| match e.t.is_year() || e.t.kind == Kind::Json {
            true => self.as_text(e),
            false => e,
        };
        let (of, pattern) = (text(of), text(pattern));
        let (of, pattern) = self.aligned("like", of, pattern)?;
        let collation = if of.t.kind == Kind::Bytes || pattern.t.kind == Kind::Bytes {
            Collation::Binary
        } else {
            mixed(&of.t, &pattern.t).0
        };
        let t = Type {
            not_null: of.t.not_null && pattern.t.not_null,
            ..Type::TRUTH
        };
        if !pattern.is_fixed() || of.value().is_some() && pattern.value().is_some() {
            let args = vec![
                of,
                pattern,
                Expr::info(escape as i64),
                Expr::info(collation as i64),
            ];
            return Ok(self.call(t, like, args));
        }
        Ok(Expr {
            t,
            deps: of.deps | pattern.deps,
            node: Node::Like(Box::new(Like {
                of,
                pattern,
                escape,
                collation,
            })),
            origin: Origin::Computed,
        })
    }
}

/// What one side needs to know of the other one.
struct Side {
    t: Type,
    column: Option<std::sync::Arc<str>>,
}

fn side(e: &Expr) -> Side {
    Side {
        t: e.t,
        column: e.column().map(|c| c.name.clone()),
    }
}

/// The fast path and the function for a comparison.
pub fn kernel_of(op: Cmp, l: &Type, r: &Type) -> Kernel {
    if l.is_integer() && r.is_integer() {
        Kernel::Ints(op)
    } else if l.is_time() && r.is_time() {
        Kernel::Numbers(op)
    } else if l.kind != r.kind {
        Kernel::None
    } else {
        match l.kind {
            Kind::Decimal => Kernel::Decimals(op),
            Kind::Float => Kernel::Floats(op),
            Kind::String if l.collation == r.collation => Kernel::Texts(op, l.collation),
            Kind::Bytes => Kernel::Bytes(op),
            _ => Kernel::None,
        }
    }
}

pub fn function_of(op: Cmp, null_safe: bool) -> Function {
    match op {
        _ if null_safe => equal_or_null,
        Cmp::Eq => compared::<0>,
        Cmp::Ne => compared::<1>,
        Cmp::Lt => compared::<2>,
        Cmp::Le => compared::<3>,
        Cmp::Gt => compared::<4>,
        Cmp::Ge => compared::<5>,
    }
}

const OPS: [Cmp; 6] = [Cmp::Eq, Cmp::Ne, Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge];

fn compared<'a, const OP: usize>(
    _: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    if a.iter().any(is_no_date) {
        return Ok(Value::int((OPS[OP] == Cmp::Ne) as i64));
    }
    let o = value::compare(&a[0], &a[1], arena)?;
    Ok(Value::int(OPS[OP].holds(o) as i64))
}

fn equal_or_null<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let same = if a[0].is_null() || a[1].is_null() {
        a[0].is_null() && a[1].is_null()
    } else if a.iter().any(is_no_date) {
        false
    } else {
        value::compare(&a[0], &a[1], arena)? == Ordering::Equal
    };
    Ok(Value::int(same as i64))
}

fn is_no_date(v: &Value) -> bool {
    v.kind == Kind::Bytes && v.scale == NO_DATE
}

fn today<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(a[0]);
    }
    Ok(value::today(&a[0], cx.front::<Front>()?.now, a[0].scale))
}

/// The TIME that a text is in a comparison in MariaDB.
fn clock<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let text = a[0].text(arena);
    let read = datetime::parse_clock(text, 6);
    if let Some((t, true)) = read {
        return Ok(t);
    }
    if a[1].as_int() == 0 {
        let text = format!("Incorrect time value: '{}'", printable(text));
        cx.warn(code::TRUNCATED_WRONG, text);
    } else if first(cx, a[1].as_int())? {
        truncated(cx, "time", &a[0])?;
    }
    Ok(read.map_or(Value::number_of(Kind::Time, 0, 0), |t| t.0))
}

/// Warns that a constant compared with a TIME is none.
fn no_clock<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if first(cx, a[2].as_int())? {
        let (text, name) = (printable(a[0].s), String::from_utf8_lossy(a[1].s));
        let text = format!("Incorrect time value: '{text}' for column '{name}' at row 1");
        cx.warn(code::TRUNCATED_WRONG, text);
    }
    Ok(a[0])
}

fn full_year<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(a[0]);
    }
    let f = to_number(&a[0], arena).as_float();
    Ok(match f.round() {
        f if f.round() == 0.0 => a[0],
        f if f > 0.0 && f < 70.0 => Value::int(f as i64 + 2000),
        f if (70.0..100.0).contains(&f) => Value::int(f as i64 + 1900),
        _ => a[0],
    })
}

fn start_of_year<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(a[0]);
    }
    let text = format!("{:04}-00-00", a[0].n);
    let d = datetime::parse_loose_datetime(text.as_bytes(), 0, true);
    Ok(d.map_or(Value::NULL, |d| d.0))
}

fn date_of_number<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_integer() || a[0].kind == Kind::Decimal {
        let d = datetime::parse_exact_datetime(&date_digits(&a[0]), 6);
        if let Some(d) = d.filter(|d| !datetime::is_zero_date(d)) {
            return Ok(d);
        }
    }
    Ok(a[0])
}

const PARAMETER: i64 = 2;
const VARIABLE: i64 = 4;
const FIXED: i64 = 8;
const LENIENT: i64 = 16;
const LISTED: i64 = 32;
const STAMP: i64 = 64;
const MARIA: i64 = 128;

/// Converts a text for a comparison with a DATE or DATETIME.
fn moment<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (v, how, name, once) = (&a[0], a[1].as_int(), a[2].s, a[3].as_int());
    if !v.is_text() {
        return Ok(*v);
    }
    let is = |flag| how & flag != 0;
    let f = cx.front::<Front>()?;
    let m = &f.modes;
    let kind = if is(1) { "DATE" } else { "DATETIME" };
    let any = m.invalid_dates || is(MARIA);
    let mut parsed = datetime::parse_loose_datetime(v.s, 6, any);
    if let Some((t, _)) = &parsed
        && !any
        && m.no_zero_in_date
        && !datetime::is_real_date(t)
        && !datetime::is_zero_date(t)
    {
        parsed = None;
    }
    let zero = Value::number_of(Kind::Datetime, 0, 0);
    let lower = kind.to_ascii_lowercase();
    let wrong_for = || {
        format!(
            "Incorrect {lower} value: '{}' for column '{}' at row 1",
            printable(v.s),
            String::from_utf8_lossy(name)
        )
    };
    let no_date = |cx: &mut Cx| {
        let what = if kind == "DATE" && !is(MARIA) {
            "Truncated incorrect date"
        } else {
            "Incorrect datetime"
        };
        let text = format!("{what} value: '{}'", printable(v.s));
        cx.warn(code::TRUNCATED_WRONG, text);
    };
    let given = is(PARAMETER) || is(VARIABLE);
    match parsed {
        None if is(PARAMETER) && !f.changing => {
            no_date(cx);
            Ok(Value::NULL)
        }
        Some((t, rest)) if trim(rest).is_empty() => Ok(t),
        parsed if given && !name.is_empty() => {
            conversion(cx, wrong_for())?;
            Ok(parsed.map_or(zero, |p| p.0))
        }
        parsed if is(MARIA) && is(FIXED) => {
            if first(cx, once)? {
                let what = match parsed.is_some() {
                    true => &lower,
                    false => "datetime",
                };
                truncated(cx, what, v)?;
            }
            Ok(parsed.map_or(zero, |p| p.0))
        }
        None if is(FIXED) && !is(VARIABLE) => {
            if first(cx, once)? && !name.is_empty() {
                cx.warn(code::TRUNCATED_WRONG, wrong_for());
            }
            if is(LENIENT) {
                return Ok(Value::number_of(Kind::Bytes, NO_DATE, 0));
            }
            let kind = if is(STAMP) { "TIMESTAMP" } else { kind };
            Err(error(
                code::WRONG_VALUE,
                format!("Incorrect {kind} value: '{}'", printable(v.s)),
            ))
        }
        Some((t, _)) if is(FIXED) => {
            if first(cx, once)? {
                if is(LISTED) {
                    truncated(cx, &lower, v)?;
                } else if !name.is_empty() {
                    conversion(cx, wrong_for())?;
                } else {
                    let text = format!("Truncated incorrect {lower} value: '{}'", printable(v.s));
                    cx.warn(code::TRUNCATED_WRONG, text);
                }
            }
            Ok(t)
        }
        None => {
            no_date(cx);
            Ok(zero)
        }
        Some((t, _)) => {
            let text = format!("Truncated incorrect {lower} value: '{}'", printable(v.s));
            cx.warn(code::TRUNCATED_WRONG, text);
            Ok(t)
        }
    }
}

/// The number that a text is in a comparison with one.
fn number<'a, const EXACT: bool>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let (v, once) = (&a[0], a[1].as_int());
    if !v.is_text() {
        return Ok(*v);
    }
    if once >= 0 && first(cx, once)? {
        check_as(cx, if EXACT { "DECIMAL" } else { "DOUBLE" }, v)?;
    }
    let n = to_number(v, arena);
    if n.kind == Kind::Decimal
        && n.scale == 0
        && let Some(n) = of_whole(&decimal::unscaled(&n))
    {
        return Ok(n);
    }
    Ok(n)
}

pub fn like<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() || a[1].is_null() {
        return Ok(Value::NULL);
    }
    let escape = char::from_u32(a[2].n as u32).unwrap_or('\0');
    let c = Collation::from_number(a[3].n as u8).unwrap_or_default();
    let like = fundb_collate::Like::new(a[1].text(arena), escape, c);
    Ok(Value::int(like.matches(a[0].text(arena)) as i64))
}

/// What is equal as the engine compares keys exactly if `l` and `r` are equal. Nothing if there is
/// no such thing.
pub fn keys(b: &Build, l: &Expr, r: &Expr) -> Option<(Expr, Expr)> {
    let whole = |t: &Type| t.is_integer() || t.kind == Kind::Decimal;
    let (l, r) = (l.clone(), r.clone());
    if whole(&l.t) && whole(&r.t) {
        if l.t.is_integer() && r.t.is_integer() {
            return Some((l, r));
        }
        let scale = l.t.scale.max(r.t.scale);
        return Some((scaled(b, l, scale), scaled(b, r, scale)));
    }
    let same = l.t.is_time() && r.t.is_time()
        || l.t.kind == r.t.kind
            && match l.t.kind {
                Kind::Time | Kind::Float | Kind::Bytes | Kind::Json => true,
                Kind::String => l.t.collation == r.t.collation,
                _ => false,
            };
    same.then_some((l, r))
}

/// A value whose key, as the engine makes it, is the same for equal values: decimals need the same
/// scale.
pub fn key(b: &Build, e: &Expr) -> Expr {
    if e.t.kind != Kind::Decimal || e.column().is_some() {
        return e.clone();
    }
    scaled(b, e.clone(), e.t.scale)
}

pub fn scaled(b: &Build, e: Expr, scale: u8) -> Expr {
    if e.t.kind == Kind::Decimal && e.t.scale == scale && e.column().is_some() {
        return e;
    }
    let t = Type {
        kind: Kind::Decimal,
        scale,
        ..e.t
    };
    b.strict(t, rescaled, vec![e, Expr::info(t.packed())])
}

/// A DECIMAL with all digits of its type.
pub fn rescaled<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let scale = Type::unpacked(a[1].n).scale;
    Ok(match value::to_decimal(&a[0], arena) {
        Some(d) => decimal::rescale(&d, scale, arena),
        None => a[0],
    })
}
