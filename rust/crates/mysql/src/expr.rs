//! Expressions with their types: what the binder makes and the emitter turns into programs.

use crate::error::error;
use crate::front::{Cx, Front, first};
use crate::modes::Modes;
use crate::query::SourceColumn;
use crate::types::{Document, Firm, Type, mixed};
use crate::value::{self, check_number};
use fundb_collate::Collation;
use fundb_engine::{Cmp, Context, Function, Kernel, Raised, Ready, Result};
use fundb_parser::deep;
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, OwnedValue, Value, decimal};
use std::sync::Arc;

/// What an expression needs: a bit for each source of its block, and these.
pub type Deps = u64;
/// It can have another value for each row, even with the same columns.
pub const PER_ROW: Deps = 1 << 63;
/// A subquery.
pub const SUBQUERY: Deps = 1 << 62;
pub const AGGREGATE: Deps = 1 << 61;
/// A column of a query around this one.
pub const OUTER: Deps = 1 << 60;
/// It reads the session or the clock, so that it cannot be computed when the plan is made.
pub const SESSION: Deps = 1 << 59;
/// The bits for sources.
pub const SOURCES: Deps = SESSION - 1;
pub const MOST_SOURCES: usize = 59;

#[derive(Clone, Debug)]
pub struct Expr {
    pub t: Type,
    pub node: Node,
    pub deps: Deps,
    /// What it was in the statement.
    pub origin: Origin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    #[default]
    Computed,
    /// Written in the statement. Some rules are only for these.
    Literal,
    /// A parameter of a prepared statement.
    Parameter,
    /// A user variable.
    Variable,
    /// The result of the function with this name, which messages need.
    Function(&'static str),
    /// A text that counts as a number without a warning if it is none.
    Silent,
    /// A constant that was converted to the type of what is chosen from.
    Given,
}

#[derive(Clone, Debug)]
pub enum Node {
    Const(OwnedValue),
    /// A parameter of the statement, or a place for the value of a query around this one.
    Param(u32),
    Column(Column),
    /// The number of an aggregate of the block.
    Aggregate(u32),
    Call(Box<Call>),
    /// 1, 0 or NULL. With `Cmp::Eq` and `null_safe` it is `<=>`.
    Compare(Box<Compare>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    IsNull(Box<Expr>, bool),
    /// The value of the first arm whose condition holds.
    Case(Vec<Arm>, Box<Expr>),
    Like(Box<Like>),
    /// The number of a window function of the block.
    Windowed(u32),
    /// The result of a subquery of the block.
    Subquery(u32),
    /// Computes a value once for the places in `body` that use it, as the first thing.
    Let(Box<Let>),
    /// The value of the `Let` with this number.
    Held(u32),
}

#[derive(Clone, Debug)]
pub struct Let {
    pub number: u32,
    pub value: Expr,
    pub body: Expr,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub source: u32,
    pub column: u32,
    pub name: Arc<str>,
    /// The rows have it in UTC, and expressions see it in the time zone of the session.
    pub local: bool,
}

#[derive(Clone, Debug)]
pub struct Call {
    pub f: Function,
    pub args: Vec<Expr>,
    /// NULL if an argument is NULL, without calling the function.
    pub strict: bool,
    pub turns: Turns,
    pub kernel: Kernel,
    /// What takes the place of `f`.
    pub ready: Option<Arc<dyn Ready>>,
}

/// In which order the arguments of a function are computed. It shows in errors and warnings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Turns {
    /// One after the other. A strict function computes none after one that is NULL.
    #[default]
    InOrder,
    /// These ones first, and then the others, in the same way.
    First(&'static [usize]),
    /// All of them, also if one is NULL.
    All,
}

impl Turns {
    /// The numbers of `n` arguments in the order in which they are computed.
    pub fn of(self, n: usize) -> impl Iterator<Item = usize> {
        let first = match self {
            Turns::First(l) => l,
            _ => &[],
        };
        let early = first.iter().copied().filter(move |i| *i < n);
        early.chain((0..n).filter(move |i| !first.contains(i)))
    }
}

#[derive(Clone, Debug)]
pub struct Compare {
    pub op: Cmp,
    pub null_safe: bool,
    pub sides: [Expr; 2],
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub when: Expr,
    /// Nothing if the arm is for a `when` that is not NULL, and its value is that.
    pub then: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Like {
    pub of: Expr,
    pub pattern: Expr,
    pub escape: char,
    pub collation: Collation,
}

impl Expr {
    pub fn constant(v: &Value) -> Expr {
        Expr {
            t: Type::of_value(v),
            node: Node::Const(v.to_owned()),
            deps: 0,
            origin: Origin::Computed,
        }
    }

    /// Column `c` of source `s`.
    pub fn column_of(s: u32, c: u32, column: &SourceColumn) -> Expr {
        Expr {
            t: column.t,
            deps: 1 << s,
            node: Node::Column(Column {
                source: s,
                column: c,
                name: column.name.clone(),
                local: column.local,
            }),
            origin: Origin::Computed,
        }
    }

    pub fn literal(v: &Value) -> Expr {
        Expr {
            origin: Origin::Literal,
            ..Expr::constant(v)
        }
    }

    pub fn null() -> Expr {
        Expr::constant(&Value::NULL)
    }

    /// An integer that a function gets besides its arguments.
    pub fn info(n: i64) -> Expr {
        Expr::constant(&Value::int(n))
    }

    /// The value, if it is a constant.
    pub fn value(&self) -> Option<Value<'_>> {
        match &self.node {
            Node::Const(v) => Some(v.get()),
            _ => None,
        }
    }

    /// The value, if it is a literal.
    pub fn known(&self) -> Option<Value<'_>> {
        if self.origin == Origin::Literal {
            self.value()
        } else {
            None
        }
    }

    /// Whether the statement has it in no other way than as a column or something computed.
    pub fn is_computed(&self) -> bool {
        let given = [Origin::Literal, Origin::Parameter, Origin::Variable];
        !given.contains(&self.origin)
    }

    pub fn column(&self) -> Option<&Column> {
        match &self.node {
            Node::Column(c) => Some(c),
            _ => None,
        }
    }

    /// Whether it is the same for all rows.
    pub fn is_fixed(&self) -> bool {
        self.deps & !(OUTER | SESSION) == 0
    }

    /// The same call with its arguments computed in another order.
    pub fn turned(mut self, turns: Turns) -> Expr {
        if let Node::Call(c) = &mut self.node {
            c.turns = turns;
        }
        self
    }

    /// Whether nobody can tell if it was computed: it cannot fail, warn or change something, and
    /// takes no query.
    pub fn is_quiet(&self) -> bool {
        let mut quiet = self.deps & SUBQUERY == 0;
        self.walk(&mut |x| {
            if let Node::Call(c) = &x.node {
                let plain = [same as *const (), give as *const ()].contains(&(c.f as *const ()));
                quiet &= plain && c.ready.is_none();
            }
        });
        quiet
    }

    /// Calls `f` for the expressions in this one.
    pub fn children<'e>(&'e self, f: &mut dyn FnMut(&'e Expr)) {
        match &self.node {
            Node::Call(c) => c.args.iter().for_each(f),
            Node::Compare(c) => c.sides.iter().for_each(f),
            Node::And(l) | Node::Or(l) => l.iter().for_each(f),
            Node::Not(x) | Node::IsNull(x, _) => f(x),
            Node::Case(arms, other) => {
                for a in arms {
                    f(&a.when);
                    a.then.iter().for_each(&mut *f);
                }
                f(other);
            }
            Node::Like(l) => {
                f(&l.of);
                f(&l.pattern);
            }
            Node::Const(_)
            | Node::Param(_)
            | Node::Column(_)
            | Node::Aggregate(_)
            | Node::Windowed(_)
            | Node::Held(_)
            | Node::Subquery(_) => {}
            Node::Let(l) => {
                f(&l.value);
                f(&l.body);
            }
        }
    }

    /// Calls `f` for everything in it and then for it.
    pub fn change(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        let mut each = |e: &mut Expr| deep(|| e.change(f));
        match &mut self.node {
            Node::Call(c) => c.args.iter_mut().for_each(each),
            Node::Compare(c) => c.sides.iter_mut().for_each(each),
            Node::And(l) | Node::Or(l) => l.iter_mut().for_each(each),
            Node::Not(x) | Node::IsNull(x, _) => each(x),
            Node::Case(arms, other) => {
                for a in arms {
                    each(&mut a.when);
                    a.then.iter_mut().for_each(&mut each);
                }
                each(other);
            }
            Node::Like(l) => {
                each(&mut l.of);
                each(&mut l.pattern);
            }
            Node::Let(l) => {
                each(&mut l.value);
                each(&mut l.body);
            }
            Node::Const(_)
            | Node::Param(_)
            | Node::Column(_)
            | Node::Aggregate(_)
            | Node::Windowed(_)
            | Node::Held(_)
            | Node::Subquery(_) => {}
        }
        f(self);
    }

    /// Finds out again what it needs, after something in it was changed. `subqueries` has that for
    /// those of the block.
    pub fn renew(&mut self, subqueries: &[Deps]) {
        self.change(&mut |e| {
            let mut all = 0;
            e.children(&mut |x| all |= x.deps);
            e.deps = match &e.node {
                Node::Column(c) if c.source as usize <= MOST_SOURCES => 1 << c.source,
                Node::Subquery(n) => subqueries.get(*n as usize).copied().unwrap_or(e.deps),
                Node::Param(_)
                | Node::Aggregate(_)
                | Node::Windowed(_)
                | Node::Const(_)
                | Node::Column(_) => e.deps,
                // What is held comes with the value of the `Let` around it.
                Node::Held(_) => 0,
                // A function that reads the session may be one that differs from row to row.
                Node::Call(_) if e.deps & SESSION != 0 => all | e.deps & (SESSION | PER_ROW),
                _ => all,
            };
        });
    }

    /// Calls `f` for it and everything in it.
    pub fn walk<'e>(&'e self, f: &mut dyn FnMut(&'e Expr)) {
        f(self);
        self.children(&mut |x| deep(|| x.walk(f)));
    }
}

/// Makes expressions: it picks their types, and computes what only has constants.
pub struct Build {
    pub modes: Arc<Modes>,
    /// The collation of the connection, for texts that are computed.
    pub text: Collation,
    /// The time zone of the session is not UTC.
    pub zoned: bool,
    front: Front,
    /// The last number of a constant about which there can be a warning.
    warnings: i64,
    /// The last number of a value that is held.
    held: u32,
    /// Warnings about what is in the statement.
    pub notes: Vec<Raised>,
}

impl Build {
    pub fn new(modes: Arc<Modes>, text: Collation, zoned: bool) -> Build {
        Build {
            front: Front::new(0, modes.clone(), false, Arc::default()),
            modes,
            text,
            zoned,
            warnings: 0,
            held: 0,
            notes: vec![],
        }
    }

    /// The argument that tells a function whether it has warned before about `e`, which it does
    /// only once if that is the same for all rows.
    pub fn once(&mut self, e: &Expr) -> Expr {
        if !e.is_fixed() {
            return Expr::info(0);
        }
        self.warnings += 1;
        Expr::info(self.warnings)
    }

    /// Warns about something in the statement.
    pub fn note(&mut self, code: u32, text: impl Into<Box<str>>) {
        let text = text.into();
        self.notes.push(Raised { code, text });
    }

    pub fn call(&self, t: Type, f: Function, args: Vec<Expr>) -> Expr {
        self.made(t, f, args, false, Kernel::None)
    }

    /// A function that reads or changes the session, which is never called for a plan. `deps` has
    /// what else is to be known of it.
    pub fn session(&self, t: Type, f: Function, args: Vec<Expr>, deps: Deps) -> Expr {
        Expr {
            t,
            deps: args.iter().fold(deps | SESSION, |d, a| d | a.deps),
            origin: Origin::Computed,
            node: Node::Call(Box::new(Call {
                f,
                args,
                strict: false,
                turns: Turns::InOrder,
                kernel: Kernel::None,
                ready: None,
            })),
        }
    }

    /// Makes an expression that uses `e` in several places, where `e` is computed once.
    pub fn with(
        &mut self,
        e: Expr,
        body: impl FnOnce(&mut Build, Expr) -> Result<Expr>,
    ) -> Result<Expr> {
        if matches!(
            e.node,
            Node::Const(_) | Node::Column(_) | Node::Param(_) | Node::Held(_)
        ) {
            return body(self, e);
        }
        self.held += 1;
        let number = self.held;
        let value = e;
        let held = Expr {
            node: Node::Held(number),
            t: value.t,
            deps: value.deps,
            origin: value.origin,
        };
        let body = body(self, held)?;
        Ok(Expr {
            t: body.t,
            deps: value.deps | body.deps,
            origin: Origin::Computed,
            node: Node::Let(Box::new(Let {
                number,
                value,
                body,
            })),
        })
    }

    /// `call` for a function that is NULL if an argument is NULL.
    pub fn strict(&self, t: Type, f: Function, args: Vec<Expr>) -> Expr {
        self.made(t, f, args, true, Kernel::None)
    }

    /// A function of which a part was prepared from constant arguments. `args` are the others.
    pub fn ready(&self, t: Type, f: impl Ready + 'static, args: Vec<Expr>, strict: bool) -> Expr {
        let deps = args.iter().fold(0, |d, a| d | a.deps);
        self.folded(Expr {
            t,
            deps,
            origin: Origin::Computed,
            node: Node::Call(Box::new(Call {
                f: same,
                args,
                strict,
                turns: Turns::InOrder,
                kernel: Kernel::None,
                ready: Some(Arc::new(f)),
            })),
        })
    }

    /// A function of two values that is NULL if one is NULL.
    pub fn pair(&self, t: Type, f: Function, kernel: Kernel, l: Expr, r: Expr) -> Expr {
        self.made(t, f, vec![l, r], true, kernel)
    }

    fn made(&self, t: Type, f: Function, args: Vec<Expr>, strict: bool, kernel: Kernel) -> Expr {
        let deps = args.iter().fold(0, |d, a| d | a.deps);
        let e = Expr {
            t,
            deps,
            origin: Origin::Computed,
            node: Node::Call(Box::new(Call {
                f,
                args,
                strict,
                turns: Turns::InOrder,
                kernel,
                ready: None,
            })),
        };
        self.folded(e)
    }

    /// Computes a call whose arguments are constants, unless it fails or warns.
    fn folded(&self, e: Expr) -> Expr {
        let Node::Call(c) = &e.node else { return e };
        if e.deps != 0 {
            return e;
        }
        let Some(args) = c.args.iter().map(Expr::value).collect::<Option<Vec<_>>>() else {
            return e;
        };
        let mut cx = Context::new(&self.front, vec![]);
        let arena = Arena::new(1 << 20);
        let v = if c.strict && args.iter().any(Value::is_null) {
            Value::NULL
        } else {
            let copied: Result<Vec<_>, _> = args.iter().map(|a| a.copied_to(&arena)).collect();
            let value = copied.map(|a| match &c.ready {
                Some(r) => r.call(&mut cx, &arena, &a),
                None => (c.f)(&mut cx, &arena, &a),
            });
            match value {
                Ok(Ok(v)) if cx.warned == 0 => v,
                _ => return e,
            }
        };
        let v = match e.t.kind {
            Kind::String if v.is_text() => Value::string(v.s).collated(e.t.collation),
            Kind::Bytes if v.is_text() => Value::bytes(v.s),
            _ => v,
        };
        let node = Node::Const(v.to_owned());
        let origin = match c.ready.as_ref().map_or("", |r| r.name()) {
            name if e.t.kind == Kind::Json && !name.is_empty() => Origin::Function(name),
            _ => e.origin,
        };
        Expr { node, origin, ..e }
    }

    /// A value of 1 or 0 for what a condition is, or NULL.
    pub fn condition(&mut self, e: Expr) -> Expr {
        if e.t.is_integer() || e.t.is_null() && matches!(e.node, Node::Const(_)) {
            return e;
        }
        if e.t.kind == Kind::Json {
            return self.json_truth(e);
        }
        if e.t.document >= Document::Counted {
            let t = Type {
                not_null: e.t.not_null,
                ..Type::TRUTH
            };
            let f: Function = |_, _, a| Ok(Value::int((a[0].as_float().trunc() != 0.0) as i64));
            let e = self.counted(e);
            return self.strict(t, f, vec![e]);
        }
        let e = self.plain_number(e);
        if e.t.is_integer() {
            return e;
        }
        let once = self.once(&e);
        let t = Type {
            not_null: e.t.not_null,
            ..Type::TRUTH
        };
        self.call(t, truth, vec![e, once])
    }

    fn logic(&mut self, list: Vec<Expr>, or: bool) -> Expr {
        let mut flat = Vec::with_capacity(list.len());
        for e in list {
            let e = self.condition(e);
            match (or, e.node) {
                (false, Node::And(l)) | (true, Node::Or(l)) => flat.extend(l),
                (_, node) => flat.push(Expr { node, ..e }),
            }
        }
        let not_null = flat.iter().all(|e| e.t.not_null);
        Expr {
            t: Type {
                not_null,
                ..Type::TRUTH
            },
            deps: flat.iter().fold(0, |d, e| d | e.deps),
            node: if or { Node::Or(flat) } else { Node::And(flat) },
            origin: Origin::Computed,
        }
    }

    pub fn and(&mut self, list: Vec<Expr>) -> Expr {
        self.logic(list, false)
    }

    pub fn or(&mut self, list: Vec<Expr>) -> Expr {
        self.logic(list, true)
    }

    pub fn not(&mut self, e: Expr) -> Expr {
        let e = self.condition(e);
        let t = Type {
            not_null: e.t.not_null,
            ..Type::TRUTH
        };
        let deps = e.deps;
        let node = match e.node {
            Node::Const(v) if v.kind == Kind::Null => Node::Const(v),
            Node::Const(v) => Node::Const(Value::int((v.n == 0) as i64).to_owned()),
            Node::Compare(mut c) if !c.null_safe => {
                c.op = c.op.negated();
                Node::Compare(c)
            }
            Node::IsNull(of, not) => Node::IsNull(of, !not),
            node => Node::Not(Box::new(Expr { node, ..e })),
        };
        Expr {
            t,
            node,
            deps,
            origin: Origin::Computed,
        }
    }

    pub fn is_null(&self, e: Expr, not: bool) -> Expr {
        let deps = e.deps;
        let node = match e.value() {
            Some(v) => Node::Const(Value::int((v.is_null() != not) as i64).to_owned()),
            None => Node::IsNull(Box::new(e), not),
        };
        Expr {
            t: Type::TRUTH,
            node,
            deps,
            origin: Origin::Computed,
        }
    }

    /// The same text with another collation.
    pub fn recollated(&self, e: Expr, c: Collation) -> Expr {
        if e.t.collation == c && e.t.kind == Kind::String {
            return e;
        }
        let t = Type {
            collation: c,
            ..e.t
        };
        // Lists compare by the collation of the other side, and values have none themselves.
        let is_value = matches!(e.node, Node::Const(_) | Node::Param(_));
        if e.t.kind != Kind::String || is_value {
            return Expr { t, ..e };
        }
        let origin = e.origin;
        let e = self.call(t, same, vec![e]);
        Expr { origin, ..e }
    }

    /// Gives two texts that are compared the same collation.
    pub fn aligned(&self, op: &str, l: Expr, r: Expr) -> Result<(Expr, Expr)> {
        if !l.t.compares_as_text() || !r.t.compares_as_text() || l.t.collation == r.t.collation {
            return Ok((l, r));
        }
        let (c, _, ok) = mixed(&l.t, &r.t);
        if !ok {
            let name = |f| match f {
                Firm::Pliable => "COERCIBLE",
                Firm::Implicit => "IMPLICIT",
                Firm::Explicit => "EXPLICIT",
            };
            return Err(error(
                1267,
                format!(
                    "Illegal mix of collations ({},{}) and ({},{}) for operation '{op}'",
                    l.t.collation.name(),
                    name(l.t.firm),
                    r.t.collation.name(),
                    name(r.t.firm)
                ),
            ));
        }
        Ok((self.recollated(l, c), self.recollated(r, c)))
    }

    /// Converts what an expression picks from others to their common type.
    /// An arm whose value is its condition is converted by the emitter.
    pub fn given(&self, e: Expr, t: Type) -> Expr {
        if is_as(&e.t, &t) || e.t.is_null() && matches!(e.node, Node::Const(_)) {
            return e;
        }
        if t.kind == Kind::String && e.t.is_year() {
            return self.recollated(self.as_text(e), t.collation);
        }
        let origin = match e.node {
            Node::Const(_) => Origin::Given,
            _ => Origin::Computed,
        };
        // A time is one of the day on which the statement runs.
        let day = e.t.kind == Kind::Time && t.is_time();
        let args = vec![e, Expr::info(t.packed())];
        if day {
            return self.session(t, give, args, 0);
        }
        Expr {
            origin,
            ..self.call(t, give, args)
        }
    }

    /// What `given` was called for.
    fn ungiven(&self, e: Expr) -> Expr {
        match e.node {
            Node::Call(mut c) if [give as *const (), same as *const ()].contains(&(c.f as _)) => {
                self.ungiven(c.args.swap_remove(0))
            }
            _ if e.origin == Origin::Given && e.t.is_text() => {
                let arena = Arena::new(1 << 10);
                let n = e.value().and_then(|v| {
                    let n = decimal::parse(v.s, &arena);
                    n.or_else(|| crate::cast::number_of_time(v.s, &arena))
                });
                n.map_or(e, |n| Expr::constant(&n))
            }
            _ => e,
        }
    }

    /// An argument that is only computed for rows where `of` is not NULL.
    pub fn unless_null(&self, of: &Expr, e: Expr) -> Expr {
        if of.t.not_null || e.is_quiet() {
            return e;
        }
        let t = e.t.nullable();
        let arm = Arm {
            when: self.is_null(of.clone(), true),
            then: Some(e),
        };
        self.case(vec![arm], Expr::null(), t)
    }

    /// Marks a text that counts as a number without a warning, which MariaDB has for all.
    pub fn silent(&self, e: Expr) -> Expr {
        let text = e.t.is_text() || e.t.is_list();
        let plain = self.modes.is_maria() || !e.is_computed() || !text;
        let origin = if plain { e.origin } else { Origin::Silent };
        Expr { origin, ..e }
    }

    /// Whether it is a text that counts as a number without a warning. Long columns do, too.
    pub fn is_silent(&self, e: &Expr) -> bool {
        let long = e.t.width == Some(ColumnType::Text) || e.t.length > 16383;
        e.origin == Origin::Silent
            || e.column().is_some() && e.t.is_text() && long && !self.modes.is_maria()
    }

    /// The number of a text that counts as one without a warning, or that IF or CASE chose.
    pub fn plain_number(&self, e: Expr) -> Expr {
        if self.is_silent(&e) {
            return self.given(self.as_text(e), Type::of(Kind::Float));
        }
        if !e.t.is_text() {
            return e;
        }
        self.chosen(e, Kind::Float, &|b, e| b.as_number(e, false))
    }

    /// IF and CASE of texts or of integers with and without a sign count as the number that
    /// `count` finds for what they choose, as a value of kind `to`: a Float, or the bits of an
    /// integer. In MariaDB they count as the text or DECIMAL.
    pub fn chosen(&self, e: Expr, to: Kind, count: &dyn Fn(&Self, Expr) -> Expr) -> Expr {
        let mixed = e.t.is_text() || e.t.kind == Kind::Decimal;
        let Node::Case(arms, other) = e.node else {
            return e;
        };
        if !mixed || self.modes.is_maria() || arms.iter().any(|a| a.then.is_none()) {
            let node = Node::Case(arms, other);
            return Expr { node, ..e };
        }
        let number = |e: Expr| {
            let e = count(self, self.ungiven(e));
            let t = Type {
                not_null: e.t.not_null,
                ..Type::of(to)
            };
            let f: Function = match to {
                _ if e.t.kind == to || e.t.is_null() => return e,
                Kind::Float => {
                    |_, arena, a| Ok(Value::float(value::to_number(&a[0], arena).as_float()))
                }
                Kind::Uint => |_, arena, a| Ok(Value::uint(value::bits(&a[0], arena))),
                _ => |_, arena, a| Ok(Value::int(value::bits(&a[0], arena) as i64)),
            };
            self.strict(t, f, vec![e])
        };
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(to)
        };
        let arms = arms.into_iter().map(|a| Arm {
            then: a.then.map(number),
            ..a
        });
        self.case(arms.collect(), number(*other), t)
    }

    /// The value of the first arm whose condition holds.

    pub fn case(&self, arms: Vec<Arm>, other: Expr, t: Type) -> Expr {
        let of = |a: &Arm| a.when.deps | a.then.as_ref().map_or(0, |t| t.deps);
        let deps = arms.iter().fold(other.deps, |d, a| d | of(a));
        let arms = arms.into_iter().map(|a| match a.then {
            Some(then) => Arm {
                then: Some(self.given(then, t)),
                ..a
            },
            None => a,
        });
        Expr {
            node: Node::Case(arms.collect(), Box::new(self.given(other, t))),
            t,
            deps,
            origin: Origin::Computed,
        }
    }
}

/// Whether what `Build::given` makes of a value of type `from` is that value.
pub fn is_as(from: &Type, t: &Type) -> bool {
    from.kind == t.kind
        && match t.kind {
            Kind::String => from.collation == t.collation,
            Kind::Datetime | Kind::Time => from.scale >= t.scale,
            Kind::Float => from.short == t.short,
            _ => true,
        }
}

fn truth<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() {
        return Ok(Value::NULL);
    }
    if a[0].is_text() && first(cx, a[1].as_int())? {
        check_number(cx, &a[0])?;
    }
    Ok(Value::int(value::truth(&a[0]) as i64))
}

/// Returns its argument, for calls that only change a type.
pub fn same<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(a[0])
}

pub fn give<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let now = cx.front::<Front>()?.now;
    Ok(value::pass(&a[0], &Type::unpacked(a[1].n), now, arena))
}
