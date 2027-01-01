//! Expressions of the syntax tree become typed ones.

use crate::aggregates::{BitOp, Bits, Gathered, Joined, Masks, Spread};
use crate::compare::{Place, name_of};
use crate::error::{error, operand_columns, unsupported};
use crate::expr::{Arm, Build, Deps, Expr, Node, OUTER, Origin, PER_ROW, SUBQUERY};
use crate::functions::{self, Entry};
use crate::query::{Aggregate, AggregateKind, RESULT, Subquery, SubqueryKind};
use crate::scope::{Binder, ON, Scope, WHERE};
use crate::types::{Document, Firm, Type};
use crate::value;
use fundb_collate::Collation;
use fundb_engine::{Cmp, Result};
use fundb_parser::{
    self as parser, AggregateFuncExpr, BinaryOperationExpr, CaseExpr, CastFunctionType, ColumnName,
    CompareSubqueryExpr, Expr as Ast, FuncCallExpr, NodeRef, Op, PatternInExpr, TimeUnitType,
    TrimDirectionType, UnaryOperationExpr, VariableExpr, deep,
};
use fundb_store::catalog::ColumnType;
use fundb_store::catalog::Compat;
use fundb_store::{Arena, Kind, OwnedValue, Value, decimal};
use std::sync::Arc;

/// The comparison that an operator stands for, and whether it treats NULL as a value.
fn comparison(op: Op) -> Option<(Cmp, bool)> {
    Some(match op {
        Op::EQ => (Cmp::Eq, false),
        Op::NullEQ => (Cmp::Eq, true),
        Op::NE => (Cmp::Ne, false),
        Op::LT => (Cmp::Lt, false),
        Op::LE => (Cmp::Le, false),
        Op::GT => (Cmp::Gt, false),
        Op::GE => (Cmp::Ge, false),
        _ => return None,
    })
}

/// The expression without parentheses around it.
pub fn bare(mut e: &Ast) -> &Ast {
    while let Ast::Parentheses(p) = e {
        e = &p.expr;
    }
    e
}

/// The members of a row, or the expression itself.
fn members(e: &Ast) -> Vec<&Ast> {
    match bare(e) {
        Ast::Row(r) => r.values.iter().collect(),
        e => vec![e],
    }
}

/// The value of a literal and whether it is TRUE or FALSE.
pub fn literal(x: &parser::ValueExpr, text: Collation) -> Result<(OwnedValue, bool)> {
    let arena = Arena::new(1 << 30);
    let v = match x.value() {
        parser::Value::Null => Value::NULL,
        parser::Value::Bool(b) => return Ok((Value::int(*b as i64).to_owned(), true)),
        parser::Value::Int(n) => Value::int(*n),
        parser::Value::Uint(n) => Value::uint(*n),
        parser::Value::Float(f) => Value::float(*f),
        parser::Value::Decimal(d) => decimal::parse(d.as_bytes(), &arena)
            .ok_or_else(|| unsupported("this kind of literal"))?,
        parser::Value::Str(s) => {
            if x.field_type()
                .get_charset()
                .as_str()
                .eq_ignore_ascii_case("binary")
            {
                return Ok((Value::bytes(s.as_bytes()).to_owned(), false));
            }
            return Ok((Value::string(s.as_bytes()).collated(text).to_owned(), false));
        }
        parser::Value::Hex(s) | parser::Value::Bit(s) => {
            let mut v = Value::bytes(s);
            v.scale = 1;
            return Ok((v.to_owned(), false));
        }
    };
    Ok((v.to_owned(), false))
}

const ASSIGNED: &str = "Setting user variables within expressions is deprecated and will be removed in a future release. Consider alternatives: 'SET variable=expression, ...', or 'SELECT expression(s) INTO variables(s)'.";

const OLD_VALUES: &str = "'VALUES function' is deprecated and will be removed in a future \
    release. Please use an alias (INSERT INTO ... VALUES (...) AS alias) and replace VALUES(col) \
    in the ON DUPLICATE KEY UPDATE clause with alias.col instead";

const OLD_VALUES_INSIDE: &str = "The VALUES function is deprecated and will be removed in a future release. It always returns NULL in this context. If you meant to access a value from the VALUES clause of the INSERT statement, consider using an alias (INSERT INTO ... VALUES (...) AS alias) and reference alias.col instead of VALUES(col) in the ON DUPLICATE KEY UPDATE clause.";

/// ORDER BY and LIMIT of an aggregate.
#[derive(Default)]
struct Ordered {
    keys: Vec<Expr>,
    /// For each of them.
    descends: Vec<bool>,
    limit: Option<(u64, u64)>,
}

impl Binder<'_> {
    pub fn expr(&mut self, e: &Ast) -> Result<Expr> {
        deep(|| self.bind(e))
    }

    pub fn all(&mut self, list: &[Ast]) -> Result<Vec<Expr>> {
        list.iter().map(|e| self.expr(e)).collect()
    }

    fn bind(&mut self, e: &Ast) -> Result<Expr> {
        if self.indexed
            && let Some(e) = self.stored_value(e)?
        {
            return Ok(e);
        }
        match e {
            Ast::Parentheses(x) => self.expr(&x.expr),
            Ast::ColumnName(x) => self.column_named(x),
            Ast::ParamMarker(x) => Ok(self.parameter(x.offset, |_| false)),
            Ast::Value(x) => {
                let (v, truth) = literal(x, self.build.text)?;
                let mut e = Expr::literal(&v.get());
                e.t.truth = truth;
                Ok(e)
            }
            Ast::Variable(x) => self.variable(x),
            Ast::UnaryOperation(x) => self.unary(x),
            Ast::BinaryOperation(x) => self.binary(x),
            Ast::Between(x) => {
                let of = self.expr(&x.expr)?;
                let (low, high) = (self.beside(&x.left, &of)?, self.beside(&x.right, &of)?);
                let e = self.between(of, low, high)?;
                Ok(if x.not { self.build.not(e) } else { e })
            }
            Ast::IsNull(x) => {
                let e = self.expr(&x.expr)?;
                let clause = self.scope().clause;
                let zeros = e.column().is_some()
                    && e.t.is_time()
                    && e.t.not_null
                    && !x.not
                    && matches!(clause, WHERE | ON);
                if zeros {
                    // MySQL finds zero dates this way, for ODBC programs.
                    let t = Type::TRUTH;
                    return Ok(self.build.call(t, is_zero, vec![e]));
                }
                Ok(self.build.is_null(e, x.not))
            }
            Ast::IsTruth(x) => {
                let e = self.expr(&x.expr)?;
                let e = self.build.condition(e);
                let how = Expr::info((x.true_ != 0) as i64 | (x.not as i64) << 1);
                Ok(self.build.call(Type::TRUTH, is_truth, vec![e, how]))
            }
            Ast::PatternIn(x) => self.within(x),
            Ast::ExistsSubquery(x) => {
                let e = self.subquery(&x.sel, |b| {
                    b.build_exists();
                    Ok(SubqueryKind::Exists)
                })?;
                Ok(if x.not { self.build.not(e) } else { e })
            }
            Ast::Subquery(_) => self.subquery(e, |b| {
                let n = b.scope().block.out.len();
                if n != 1 {
                    return Err(operand_columns(1));
                }
                Ok(SubqueryKind::Value)
            }),
            Ast::CompareSubquery(x) => self.quantified(x),
            Ast::Case(x) => self.case(x),
            Ast::AggregateFunc(x) => self.aggregate(x),
            Ast::FuncCall(x) => self.function(x),
            Ast::PatternLikeOrIlike(x) => {
                let (Some(of), true) = (&x.expr, x.is_like) else {
                    return Err(unsupported("this form of LIKE"));
                };
                let (of, pattern) = (self.expr(of)?, self.expr(&x.pattern)?);
                let escape = if !x.escape_explicit && self.build.modes.no_escapes {
                    '\0'
                } else {
                    x.escape as char
                };
                let e = self.build.like(of, pattern, escape)?;
                Ok(if x.not { self.build.not(e) } else { e })
            }
            Ast::FuncCast(x) => {
                if x.function_type == CastFunctionType::BinaryOperator {
                    self.old_word("BINARY expr", "CAST");
                }
                let e = self.expr(&x.expr)?;
                let Some(to) = &x.tp else {
                    return Err(unsupported("this CAST"));
                };
                let text = restored(&x.expr);
                self.build.cast(e, to, &text)
            }
            Ast::SetCollation(x) => {
                let e = self.expr(&x.expr)?;
                self.build.collate(e, &x.collate.as_str())
            }
            Ast::Values(x) => self.new_value(&x.column.name),
            Ast::Row(_) => Err(operand_columns(1)),
            Ast::Default(x) => self.default_named(x),
            Ast::WindowFunc(x) => self.window_function(x),
            Ast::PatternRegexp(x) => {
                let (of, pattern) = (self.expr(&x.expr)?, self.expr(&x.pattern)?);
                let e = functions::matching(&mut self.build, of, pattern)?;
                Ok(if x.not { self.build.not(e) } else { e })
            }
            Ast::MatchAgainst(_) => Err(unsupported("MATCH ... AGAINST")),
            _ => Err(unsupported("this expression")),
        }
    }

    /// A parameter. `free` tells for a literal at its place whether the plan is right for all
    /// literals of the same type.
    fn parameter(&mut self, offset: u32, free: impl Fn(&Value) -> bool) -> Expr {
        let n = self.markers.partition_point(|&m| m < offset);
        let Some(p) = self.params.get_mut(n) else {
            return Expr::null(); // the statement is only being prepared
        };
        if let Some(v) = &p.literal {
            if !free(&v.get()) {
                p.fixed = true;
                return Expr::literal(&v.get());
            }
            let t = Type {
                not_null: true,
                collation: self.build.text,
                ..Type::of(v.kind)
            };
            return Expr {
                t,
                node: Node::Param(n as u32),
                deps: 0,
                origin: Origin::Literal,
            };
        }
        Expr {
            t: p.t,
            node: Node::Param(n as u32),
            deps: 0,
            origin: Origin::Parameter,
        }
    }

    /// An operand that is compared with `other`. Most literals beside a column of the same kind
    /// have no influence on the plan.
    fn beside(&mut self, e: &Ast, other: &Expr) -> Result<Expr> {
        let Ast::ParamMarker(x) = bare(e) else {
            return self.expr(e);
        };
        let t = other.t;
        let free = other.column().is_some();
        Ok(self.parameter(x.offset, |v| free && is_like(&t, v)))
    }

    /// A value that is stored in a column as it is.
    pub fn stored(&mut self, e: &Ast) -> Result<Expr> {
        match bare(e) {
            Ast::ParamMarker(x) => Ok(self.parameter(x.offset, |_| true)),
            _ => {
                let e = self.expr(e)?;
                let read = matches!(e.node, Node::Subquery(_));
                // Times and the names of ENUM and SET come as texts from a query.
                Ok(
                    match read
                        && (e.t.is_time() || e.t.kind == Kind::Time || e.t.compares_as_text())
                    {
                        true => self.build.as_text(e),
                        false => e,
                    },
                )
            }
        }
    }

    fn between(&mut self, of: Expr, low: Expr, high: Expr) -> Result<Expr> {
        let b = &mut self.build;
        let [of, low, high] = b.range([of, low, high]);
        b.with(of, |b, of| {
            let low = b.compare("between", (Cmp::Ge, false), of.clone(), low, Place::Lenient)?;
            let high = b.compare("between", (Cmp::Le, false), of, high, Place::Lenient)?;
            Ok(b.and(vec![low, high]))
        })
    }

    /// The parts of a condition that all have to hold.
    pub fn conjuncts(&mut self, e: &Ast) -> Result<Vec<Expr>> {
        let e = self.expr(e)?;
        let e = self.build.condition(e);
        Ok(match e.node {
            Node::And(l) => l,
            _ => vec![e],
        })
    }

    fn unary(&mut self, x: &UnaryOperationExpr) -> Result<Expr> {
        let e = self.expr(&x.v)?;
        match x.op {
            Op::Not => Ok(self.build.not(e)),
            Op::Not2 => {
                self.old_word("!", "NOT");
                Ok(self.build.not(e))
            }
            Op::Plus => Ok(e),
            Op::Minus => Ok(functions::negated(&mut self.build, e)),
            Op::BitNeg if e.t.kind == Kind::Bytes && e.known().is_none_or(|v| v.scale == 0) => {
                let t = e.t;
                Ok(self.build.strict(t, inverted, vec![e]))
            }
            Op::BitNeg => {
                let t = Type {
                    not_null: e.t.not_null,
                    ..Type::of(Kind::Uint)
                };
                let e = self.build.as_whole(e);
                Ok(self.build.strict(t, functions::bit_not, vec![e]))
            }
            _ => Err(unsupported("this operator")),
        }
    }

    fn binary(&mut self, x: &BinaryOperationExpr) -> Result<Expr> {
        if let Some(kind) = crate::clause::marked(bare(&x.r)) {
            return self.is_json(&x.l, kind, x.op == Op::NE);
        }
        if let Some(op) = comparison(x.op) {
            let (l, r) = (members(&x.l), members(&x.r));
            if l.len() != r.len() {
                return Err(operand_columns(l.len()));
            }
            if let ([l], [r]) = (&l[..], &r[..]) {
                let (a, b) = if let Ast::ParamMarker(_) = bare(l) {
                    let b = self.expr(r)?;
                    (self.beside(l, &b)?, b)
                } else {
                    let a = self.expr(l)?;
                    let b = self.beside(r, &a)?;
                    (a, b)
                };
                return self.build.compare(
                    if op.1 { "<=>" } else { name_of(op.0) },
                    op,
                    a,
                    b,
                    Place::Alone,
                );
            }
            let (mut a, mut b) = (vec![], vec![]);
            for (l, r) in l.into_iter().zip(r) {
                let l = self.expr(l)?;
                b.push(self.beside(r, &l)?);
                a.push(l);
            }
            return self.build.compare_rows(op, &a, &b, Place::Alone);
        }
        if let Op::LogicAnd | Op::LogicOr = x.op {
            let list = vec![self.expr(&x.l)?, self.expr(&x.r)?];
            return Ok(if x.op == Op::LogicAnd {
                self.build.and(list)
            } else {
                self.build.or(list)
            });
        }
        let (l, r) = (self.expr(&x.l)?, self.expr(&x.r)?);
        let b = &mut self.build;
        let arithmetic = match x.op {
            Op::Plus => b'+',
            Op::Minus => b'-',
            Op::Mul => b'*',
            Op::Div => b'/',
            Op::Mod => b'%',
            Op::IntDiv => return Ok(functions::integer_divide(b, l, r)),
            Op::LogicXor => {
                let (l, r) = (b.condition(l), b.condition(r));
                let t = Type {
                    not_null: l.t.not_null && r.t.not_null,
                    ..Type::TRUTH
                };
                return Ok(b.strict(t, either, vec![l, r]));
            }
            Op::And | Op::Or | Op::Xor | Op::LeftShift | Op::RightShift => {
                // Numbers written in hex count as binary strings beside another one only.
                let bytes = |e: &Expr| e.t.kind == Kind::Bytes;
                let plain = |e: &Expr| bytes(e) && e.known().is_none_or(|v| v.scale == 0);
                let shifts = matches!(x.op, Op::LeftShift | Op::RightShift);
                if shifts && plain(&l) || bytes(&l) && bytes(&r) && (plain(&l) || plain(&r)) {
                    let t = Type {
                        not_null: l.t.not_null && r.t.not_null,
                        ..l.t
                    };
                    let f = match x.op {
                        Op::And => functions::bytes_and,
                        Op::Or => functions::bytes_or,
                        Op::Xor => functions::bytes_xor,
                        Op::LeftShift => functions::bytes_shifted::<true>,
                        _ => functions::bytes_shifted::<false>,
                    };
                    return Ok(b.strict(t, f, vec![l, r]));
                }
                let t = Type {
                    not_null: l.t.not_null && r.t.not_null,
                    ..Type::of(Kind::Uint)
                };
                let f = match x.op {
                    Op::And => functions::bit_and,
                    Op::Or => functions::bit_or,
                    Op::Xor => functions::bit_xor,
                    Op::LeftShift => functions::shift_left,
                    _ => functions::shift_right,
                };
                return Ok(b.strict(t, f, vec![b.as_whole(l), b.as_whole(r)]));
            }
            _ => return Err(unsupported("this operator")),
        };
        Ok(functions::arithmetic(b, arithmetic, l, r))
    }

    /// IN with a list or a subquery.
    fn within(&mut self, x: &PatternInExpr) -> Result<Expr> {
        let e = match (&x.sel, &x.list[..]) {
            (Some(q), _) => self.in_subquery(&x.expr, q)?,
            (None, [one]) if matches!(bare(one), Ast::Subquery(_)) => {
                self.in_subquery(&x.expr, bare(one))?
            }
            _ => self.in_list(x)?,
        };
        Ok(if x.not { self.build.not(e) } else { e })
    }

    fn in_list(&mut self, x: &PatternInExpr) -> Result<Expr> {
        let left: Result<Vec<Expr>> = members(&x.expr).into_iter().map(|e| self.expr(e)).collect();
        let left = left?;
        let mut rows = vec![];
        for item in &x.list {
            let item = members(item);
            if item.len() != left.len() {
                return Err(operand_columns(left.len()));
            }
            let row: Result<Vec<Expr>> = item
                .into_iter()
                .zip(&left)
                .map(|(e, l)| self.beside(e, l))
                .collect();
            rows.push(row?);
        }
        let mut left = self.build.one_collation(left, &mut rows)?;
        if rows.len() > 1 {
            left[0].t.document = left[0].t.document.min(Document::Counted); // as in `range`
        }
        let place = if rows.len() > 1 {
            Place::Listed
        } else {
            Place::Lenient
        };
        let b = &mut self.build;
        let listed = rows.iter().flatten().all(|e| e.value().is_some());
        if rows.len() > 1 && !listed {
            for row in &mut rows {
                for (e, l) in row.iter_mut().zip(&left) {
                    *e = b.same_bits(e.clone(), &l.t);
                }
            }
        }
        let left = match (
            <[Expr; 1]>::try_from(left),
            rows.iter().all(|r| r[0].t.is_number()),
        ) {
            (Ok([l]), true) => vec![b.numbered(l, &rows[0][0].t)],
            (Ok(l), _) => l.into(),
            (Err(l), _) => l,
        };
        let tests = |b: &mut Build, left: &[Expr]| {
            let tests: Result<Vec<Expr>> = rows
                .iter()
                .map(|r| b.compare_rows((Cmp::Eq, false), left, r, place))
                .collect();
            Ok(b.or(tests?))
        };
        match &left[..] {
            [l] => b.with(l.clone(), |b, l| tests(b, &[l])),
            _ => tests(b, &left),
        }
    }

    fn case(&mut self, x: &CaseExpr) -> Result<Expr> {
        let value = x.value.as_ref().map(|v| self.expr(v)).transpose()?;
        let other = match &x.else_clause {
            Some(e) => self.expr(e)?,
            None => Expr::null(),
        };
        let arms: Result<Vec<(Expr, Expr)>> = x
            .when_clauses
            .iter()
            .map(|w| {
                let when = match &value {
                    Some(v) => self.beside(&w.expr, v)?,
                    None => self.expr(&w.expr)?,
                };
                Ok((when, self.expr(&w.result)?))
            })
            .collect();
        let arms = arms?;
        let mut t = other.t;
        for (_, then) in &arms {
            t = then.t.merge(t);
        }
        t.truth &= self.build.modes.is_maria();
        let make = |b: &mut Build, value: Option<Expr>| {
            let mut out = vec![];
            for (when, then) in arms {
                let when = match &value {
                    Some(v) => {
                        let mut sides = [v.clone(), b.same_bits(when, &v.t)];
                        sides[0].t.document = v.t.document.min(Document::Counted);
                        b.without_json(&mut sides, true);
                        let [v, when] = sides;
                        b.compare("case..when", (Cmp::Eq, false), v, when, Place::Alone)?
                    }
                    None if when.t.kind == Kind::Json => {
                        let n = b.as_number(when, false);
                        b.condition(n)
                    }
                    None => b.condition(when),
                };
                out.push(Arm {
                    when,
                    then: Some(then),
                });
            }
            Ok(b.case(out, other, t))
        };
        match value {
            Some(v) => self.build.with(v, |b, v| make(b, Some(v))),
            None => make(&mut self.build, None),
        }
    }

    fn variable(&mut self, x: &VariableExpr) -> Result<Expr> {
        let name = x.name.as_str();
        if x.is_system {
            self.volatile = true;
            let name = name.to_ascii_lowercase();
            let v = match x.explicit_scope && !x.is_global {
                true => self.variables.of_session(&name)?,
                false => self.variables.system(&name, x.is_global)?,
            };
            return Ok(Expr {
                t: self.variables.system_type(&name, &v.get()),
                ..Expr::constant(&v.get())
            });
        }
        let name = name.to_lowercase();
        if let Some(v) = &x.value {
            self.warn(1287, ASSIGNED);
            let v = self.expr(v)?;
            self.volatile = true;
            return Ok(self.build.set_user_variable(&name, v));
        }
        let known = self.user_types.get(&name[..]);
        let mut t = known.copied().unwrap_or_default();
        (t.not_null, t.firm) = (false, Firm::Implicit);
        if t.is_null() {
            t = Type {
                collation: self.build.text,
                ..Type::of(Kind::String).length(64)
            };
        }
        self.volatile = true;
        let mut e = self.build.user_variable(&name, t);
        if self.assigns {
            e.deps |= PER_ROW;
        }
        Ok(e)
    }

    fn function(&mut self, x: &FuncCallExpr) -> Result<Expr> {
        let name = x.fn_name.l().as_str();
        let name = name.trim_start_matches("'tidb`.("); // the parser marks literals so
        if !x.schema.is_empty() {
            return Err(unsupported("stored functions"));
        }
        let interval = |args: &[Ast]| match args.get(2) {
            Some(Ast::TimeUnit(u)) => Ok(u.unit),
            _ => Ok::<_, fundb_engine::Error>(TimeUnitType::Invalid),
        };
        match name {
            "found_rows" => self.deprecated("FOUND_ROWS()", "COUNT(*)"),
            "date_add" | "adddate" | "date_sub" | "subdate" if x.args.len() == 3 => {
                let (e, n) = (self.expr(&x.args[0])?, self.expr(&x.args[1])?);
                let unit = interval(&x.args)?;
                let negative = name.contains("sub");
                return functions::add_interval(&mut self.build, e, n, unit, negative);
            }
            "adddate" | "subdate" if x.args.len() == 2 => {
                let (e, n) = (self.expr(&x.args[0])?, self.expr(&x.args[1])?);
                let (unit, negative) = (TimeUnitType::Day, name == "subdate");
                return functions::add_interval(&mut self.build, e, n, unit, negative);
            }
            "timestampadd" => {
                if let [Ast::TimeUnit(u), n, e] = &x.args[..] {
                    let (n, e) = (self.expr(n)?, self.expr(e)?);
                    return functions::add_interval(&mut self.build, e, n, u.unit, false);
                }
            }
            "get_format" => {
                if let [Ast::GetFormatSelector(s), e] = &x.args[..] {
                    let e = self.expr(e)?;
                    return Ok(functions::get_format(&mut self.build, s.selector, e));
                }
            }
            "extract" => {
                if let [Ast::TimeUnit(u), e] = &x.args[..] {
                    let e = self.expr(e)?;
                    return functions::extract(&mut self.build, u.unit, e);
                }
            }
            "timestampdiff" => {
                if let [Ast::TimeUnit(u), from, to] = &x.args[..] {
                    let (from, to) = (self.expr(from)?, self.expr(to)?);
                    return functions::difference(&mut self.build, u.unit, from, to);
                }
            }
            "trim" if x.args.len() > 1 => {
                let (of, what) = (self.expr(&x.args[0])?, &x.args[1]);
                let what = self.expr(what)?;
                let direction = match x.args.get(2) {
                    Some(Ast::TrimDirection(d)) => d.direction,
                    _ => TrimDirectionType::Both,
                };
                let start = direction != TrimDirectionType::Trailing;
                let end = direction != TrimDirectionType::Leading;
                return Ok(functions::trimmed(&mut self.build, of, what, start, end));
            }
            "dateliteral" | "timestampliteral" | "timeliteral" => {
                return self.time_literal(name, x);
            }
            "json_value" if self.build.modes.compat != Compat::MariaDb => {
                return self.json_value(&x.fn_name.o().as_str(), &x.args);
            }
            "values" if x.args.len() == 1 => {
                if let Ast::ColumnName(c) = &x.args[0] {
                    return self.new_value(&c.name);
                }
            }
            _ => {}
        }
        let Some(f) =
            functions::find_in(name, self.build.modes.is_maria()).filter(|_| !self.is_gone(name))
        else {
            return Err(self.no_function(name, &x.fn_name.o().as_str()));
        };
        let loose = self.scope().loose.len();
        let args = self.all(&x.args)?;
        if name == "any_value" {
            self.scope().loose.truncate(loose); // it need not be the same in a group
        }
        self.call(f, &x.fn_name.o().as_str(), args)
    }

    /// Whether the server that the session behaves like does not have a function.
    fn is_gone(&self, name: &str) -> bool {
        const NOT_IN_MARIADB: [&str; 10] = [
            "bin_to_uuid",
            "icu_version",
            "is_uuid",
            "json_schema_validation_report",
            "json_storage_free",
            "json_storage_size",
            "regexp_like",
            "statement_digest",
            "statement_digest_text",
            "uuid_to_bin",
        ];
        const ONLY_IN_MARIADB: [&str; 11] = [
            "json_array_intersect",
            "json_compact",
            "json_detailed",
            "json_equals",
            "json_exists",
            "json_key_value",
            "json_loose",
            "json_normalize",
            "json_object_filter_keys",
            "json_object_to_array",
            "json_query",
        ];
        match self.build.modes.is_maria() {
            true => NOT_IN_MARIADB.contains(&name),
            false => ONLY_IN_MARIADB.contains(&name),
        }
    }

    /// The error for a function that is not in the tables.
    fn no_function(&self, name: &str, shown: &str) -> fundb_engine::Error {
        if functions::is_known(name) && !self.is_gone(name) {
            return unsupported(format!("the function {name}()"));
        }
        match &self.schema {
            Some(s) => error(1305, format!("FUNCTION {s}.{shown} does not exist")),
            None => error(1046, "No database selected"),
        }
    }

    fn call(&mut self, f: &Entry, name: &str, args: Vec<Expr>) -> Result<Expr> {
        functions::call(&mut self.build, f, name, args)
    }

    /// DATE'2026-01-01' and its like.
    fn time_literal(&mut self, name: &str, x: &FuncCallExpr) -> Result<Expr> {
        use fundb_store::datetime;
        let Some(Ast::Value(v)) = x.args.first() else {
            return Err(unsupported("this literal"));
        };
        let (v, _) = literal(v, self.build.text)?;
        let fraction = v.s.iter().rposition(|&b| b == b'.');
        let scale = fraction.map_or(0, |p| (v.s.len() - p - 1).min(6) as u8);
        let (kind, parsed) = match name {
            "timeliteral" => (
                "TIME",
                datetime::parse_clock(&v.s, scale)
                    .filter(|p| p.1)
                    .map(|p| p.0),
            ),
            name => {
                let parsed = datetime::parse_exact_datetime(&v.s, scale);
                if name == "dateliteral" {
                    ("DATE", parsed.map(|v| datetime::to_date(&v)))
                } else {
                    ("DATETIME", parsed)
                }
            }
        };
        match parsed {
            Some(v) => Ok(Expr::constant(&v)),
            None => Err(value::wrong_time(kind, &v.s)),
        }
    }

    /// VALUES(column) in ON DUPLICATE KEY UPDATE.
    fn new_value(&mut self, n: &ColumnName) -> Result<Expr> {
        let Some(source) = self.new_row else {
            return Err(unsupported("VALUES() at this place"));
        };
        if self.scopes.len() > 1 {
            self.warn(1287, OLD_VALUES_INSIDE);
            return Ok(Expr::null());
        }
        let c = self.target_column(n)? as u32;
        self.warn(1287, OLD_VALUES);
        let mut e = self.scope().take(source, c);
        e.t.not_null = false;
        Ok(e)
    }

    /// Binds a subquery and adds it to the query that it is in. `kind` is called when the
    /// subquery is the innermost one, and returns what is wanted of it.
    fn subquery(
        &mut self,
        e: &Ast,
        kind: impl FnOnce(&mut Self) -> Result<SubqueryKind>,
    ) -> Result<Expr> {
        let Ast::Subquery(q) = bare(e) else {
            return Err(unsupported("this kind of subquery"));
        };
        let parts = self.query(&q.query)?;
        let block = self.whole(parts)?;
        self.scopes.push(Scope {
            block,
            ..Scope::default()
        });
        let kind = kind(self);
        let Some(s) = self.scopes.pop() else {
            return Err(unsupported("this kind of subquery"));
        };
        self.add_subquery(s, kind?)
    }

    fn add_subquery(&mut self, mut s: Scope, kind: SubqueryKind) -> Result<Expr> {
        // That EXISTS wants at least one row says nothing, if the plan knows that it says so.
        if matches!(kind, SubqueryKind::Exists)
            && let Some(l) = &mut s.block.limit
            && let Node::Param(n) = l.node
            && let Some(p) = self.params.get_mut(n as usize)
            && let Some(v) = &p.literal
        {
            p.fixed = true;
            *l = Expr::literal(&v.get());
        }
        let mut t = match &kind {
            SubqueryKind::Value => s.block.out[0].e.t,
            SubqueryKind::Exists => Type::TRUTH,
            _ => Type::TRUTH.nullable(),
        };
        if let SubqueryKind::Value = kind {
            let b = &s.block;
            let always = b.sources.is_empty()
                && b.conditions.is_empty()
                && b.having.is_empty()
                && b.limit.is_none()
                && b.offset.is_none();
            t.not_null &= always;
            t.truth &= b.sources.is_empty();
        }
        let mut deps: Deps = Self::deps_of(&s.block) | SUBQUERY;
        if let SubqueryKind::Member { of, .. } = &kind {
            deps = of.iter().fold(deps, |d, e| d | e.deps);
        }
        if !s.block.outer.is_empty() {
            deps |= PER_ROW;
        }
        // What the query around it needs of its own rows was looked up in this one.
        let list = &mut self.scope().block.subqueries;
        list.push(Subquery {
            block: s.block,
            kind,
            deps,
        });
        let n = list.len() as u32 - 1;
        Ok(self.build.silent(Expr {
            t,
            node: Node::Subquery(n),
            deps,
            origin: Origin::Computed,
        }))
    }

    /// The columns of the result of the innermost query, as expressions about it.
    fn result(&mut self) -> Vec<Expr> {
        let out = &self.scope().block.out;
        let column = |(i, o): (usize, &crate::query::Output)| Expr {
            t: o.e.t,
            node: Node::Column(crate::expr::Column {
                source: RESULT,
                column: i as u32,
                name: o.name.clone(),
                local: false,
            }),
            deps: 0,
            origin: Origin::Computed,
        };
        out.iter().enumerate().map(column).collect()
    }

    /// Nothing but whether there are rows matters.
    fn build_exists(&mut self) {
        let b = &mut self.scope().block;
        if b.limit.is_none() && !b.grouped {
            b.limit = Some(Expr::constant(&Value::int(1)));
            b.order.clear();
        }
    }

    fn in_subquery(&mut self, left: &Ast, q: &Ast) -> Result<Expr> {
        let left: Result<Vec<Expr>> = members(left).into_iter().map(|e| self.expr(e)).collect();
        let mut left = left?;
        self.subquery(q, |b| {
            let right = b.result();
            if right.len() != left.len() {
                return Err(operand_columns(left.len()));
            }
            for (l, r) in left.iter_mut().zip(&right) {
                let e = std::mem::replace(l, Expr::null());
                *l = match r.t.is_number() {
                    true => b.build.counted(e),
                    false => b.build.compared(e, &r.t),
                };
            }
            let simple = b.scope().block.outer.is_empty() && !b.scope().block.deep;
            let (mut of, mut values) = (vec![], vec![]);
            for (l, r) in left.iter().zip(&right) {
                let (l, r) = b.build.aligned("in", l.clone(), r.clone())?;
                if let Some((l, r)) = crate::compare::keys(&b.build, &l, &r) {
                    of.push(l);
                    values.push(r);
                }
            }
            // A row with a NULL can still differ from all others by its other values.
            let known = |e: &Expr| e.t.not_null;
            let exact = left.len() == 1 || of.iter().chain(&values).all(known);
            if simple && exact && of.len() == left.len() {
                return Ok(SubqueryKind::Member { of, values });
            }
            let at = b.scopes.len() - 2;
            let left: Vec<Expr> = left.into_iter().map(|e| b.given_from(at, e)).collect();
            let test = b
                .build
                .compare_rows((Cmp::Eq, false), &left, &right, Place::Lenient)?;
            Ok(SubqueryKind::Any(test))
        })
    }

    /// A value of the query number `at`, which is a constant or the same for all queries.
    fn given_from(&mut self, at: usize, e: Expr) -> Expr {
        match e.node {
            Node::Const(_) => e,
            Node::Param(_) if e.deps & OUTER == 0 => e,
            _ => self.brought_in(at, e),
        }
    }

    /// x op ANY (subquery) and x op ALL (subquery)
    fn quantified(&mut self, x: &CompareSubqueryExpr) -> Result<Expr> {
        let Some((op, false)) = comparison(x.op) else {
            return Err(unsupported("this operator"));
        };
        if op == Cmp::Eq && !x.all {
            return self.in_subquery(&x.l, &x.r);
        }
        if op == Cmp::Ne && x.all {
            let e = self.in_subquery(&x.l, &x.r)?;
            return Ok(self.build.not(e));
        }
        let left = self.expr(&x.l)?;
        // It holds for all if the opposite does not hold for any.
        let test = if x.all { op.negated() } else { op };
        let e = self.subquery(&x.r, |b| {
            let right = b.result();
            let [right] = &right[..] else {
                return Err(operand_columns(1));
            };
            let at = b.scopes.len() - 2;
            let left = b.given_from(at, left);
            let e = b.build.compare(
                name_of(op),
                (test, false),
                left,
                right.clone(),
                Place::Lenient,
            )?;
            Ok(SubqueryKind::Any(e))
        })?;
        Ok(if x.all { self.build.not(e) } else { e })
    }

    fn aggregate(&mut self, x: &AggregateFuncExpr) -> Result<Expr> {
        let s = self.scope();
        if s.global {
            let text = format!(
                "Expression #{} of ORDER BY contains aggregate function and applies to a UNION, EXCEPT or INTERSECT",
                s.block.order.len() + 1
            );
            return Err(error(3028, text));
        }
        // It belongs to the query that its columns are from.
        let mut depth = None;
        for a in &x.args {
            nearest(self, a.into(), &mut depth);
        }
        let top = self.scopes.len() - 1;
        let mut up = depth.unwrap_or(0);
        if depth.is_none() && (self.scopes[top].inside || !self.scopes[top].aggregates) {
            let allowed = |s: &Scope| s.aggregates && !s.inside;
            up = (0..=top)
                .find(|d| allowed(&self.scopes[top - d]))
                .unwrap_or(0);
        }
        if up > 0 && self.scopes[top - up].aggregates {
            let inner = self.scopes.split_off(top - up + 1);
            let e = self.own_aggregate(x);
            self.scopes.extend(inner);
            return Ok(self.brought_in(top - up, e?));
        }
        self.own_aggregate(x)
    }

    fn own_aggregate(&mut self, x: &AggregateFuncExpr) -> Result<Expr> {
        if self.scope().inside || !self.scope().aggregates {
            return Err(error(1111, "Invalid use of group function"));
        }
        let name = x.f.as_str().to_ascii_lowercase();
        self.scope().inside = true;
        let args = self.all(&x.args);
        self.scope().inside = false;
        let args = args?;
        let maria = self.build.modes.is_maria();
        if let "json_arrayagg" | "json_objectagg" = &name[..]
            && maria
        {
            return self.joined_json(x, args);
        }
        if name == "group_concat" {
            return self.group_concat(x, args);
        }
        if x.distinct && !matches!(&name[..], "count" | "sum" | "avg" | "min" | "max") {
            let text = format!("You have an error in your SQL syntax; {name}() has no DISTINCT");
            return Err(error(1064, text));
        }
        self.made_aggregate(&name, args, x.distinct)
    }

    pub fn made_aggregate(&mut self, name: &str, args: Vec<Expr>, distinct: bool) -> Result<Expr> {
        if !matches!(name, "count" | "sum" | "avg" | "min" | "max") {
            return self.other_aggregate(name, args);
        }
        let many = args.len() != 1 && !(name == "count" && distinct);
        if many {
            return Err(unsupported(format!("the aggregate function {name}()")));
        }
        let of = Type {
            truth: args.len() == 1 && args[0].t.truth && self.build.modes.is_maria(),
            document: Document::No,
            fill: 0,
            not_null: false,
            ..args[0].t
        };
        match name {
            "count" => {
                let t = Type::of(Kind::Int).length(21).always();
                // COUNT(*) is COUNT(1) to the parser.
                let args = if args.iter().all(|a| a.t.not_null) && !distinct {
                    vec![]
                } else {
                    args
                };
                Ok(self.add_aggregate(AggregateKind::Count, args, distinct, t))
            }
            "min" | "max" => {
                let kind = if name == "min" {
                    AggregateKind::Min
                } else {
                    AggregateKind::Max
                };
                if of.is_list() {
                    // They compare as texts here.
                    let args = args.into_iter().map(|a| self.build.as_text(a)).collect();
                    let t = Type {
                        kind: Kind::String,
                        width: Some(ColumnType::Char),
                        ..of
                    };
                    let e = self.add_aggregate(kind, args, false, t);
                    return Ok(self.build.silent(e));
                }
                let e = self.add_aggregate(kind, args, false, of);
                Ok(self.build.silent(e))
            }
            _ => self.sum(args, distinct, name == "avg"),
        }
    }

    /// Aggregates of bits and variances.
    fn other_aggregate(&mut self, name: &str, mut args: Vec<Expr>) -> Result<Expr> {
        let bits = match name {
            "bit_and" => Some(BitOp::And),
            "bit_or" => Some(BitOp::Or),
            "bit_xor" => Some(BitOp::Xor),
            _ => None,
        };
        if let (Some(op), Some(t)) = (bits, args.first().map(|a| a.t)) {
            let hex = args[0].known().is_some_and(|v| v.scale == 1);
            if t.kind == Kind::Bytes && !hex && t.width != Some(ColumnType::Bit) {
                if t.length > 511 {
                    let text = "Aggregate bitwise functions cannot accept arguments longer than \
                                511 bytes; consider using the SUBSTRING() function";
                    return Err(error(3514, text));
                }
                let length = t.length as usize;
                let kind = AggregateKind::Own(Arc::new(Masks { op, length }));
                let t = Type::of(Kind::Bytes).length(t.length).always();
                return Ok(self.add_aggregate(kind, args, false, t));
            }
            let t = Type::of(Kind::Uint).always();
            let args = args.into_iter().map(|a| functions::as_bits(&self.build, a));
            let args = args.collect();
            let kind = AggregateKind::Own(Arc::new(Bits(op)));
            return Ok(self.add_aggregate(kind, args, false, t));
        }
        if let "json_arrayagg" | "json_objectagg" = name {
            let object = args.len() == 2;
            if let Some(v) = args.pop() {
                args.push(self.build.as_json(v));
            }
            if object && args[0].t.kind != Kind::Null {
                args[0] = self
                    .build
                    .as_text(std::mem::replace(&mut args[0], Expr::null()));
            }
            args.insert(0, Expr::info(1));
            let kind = AggregateKind::Own(Arc::new(Gathered { object }));
            return Ok(self.add_aggregate(kind, args, false, Type::of(Kind::Json)));
        }
        let spread = match name {
            "std" | "stddev" | "stddev_pop" => Some((false, true)),
            "stddev_samp" => Some((true, true)),
            "var_pop" | "variance" => Some((false, false)),
            "var_samp" => Some((true, false)),
            _ => None,
        };
        if let (Some((sample, root)), Some(e)) = (spread, args.first()) {
            let t = Type::of(Kind::Float);
            let once = self.build.once(e);
            let silent = e.origin == Origin::Silent;
            if e.t.kind == Kind::Json || e.t.document >= Document::Counted || silent {
                args = args
                    .into_iter()
                    .map(|a| self.build.as_number(a, false))
                    .collect();
            }
            args.extend([once, Expr::info(0)]);
            let e = self.build.strict(t, as_number, args);
            let kind = AggregateKind::Own(Arc::new(Spread { sample, root }));
            return Ok(self.add_aggregate(kind, vec![e], false, t));
        }
        Err(unsupported(format!("the aggregate function {name}()")))
    }

    /// What ORDER BY and LIMIT in an aggregate say about its rows.
    fn ordered(&mut self, x: &AggregateFuncExpr, args: &[Expr]) -> Result<Ordered> {
        let mut out = Ordered::default();
        for item in x.order.iter().flat_map(|o| &o.items) {
            if let Some(text) = crate::clause::marked(&item.expr) {
                out.limit = Some(crate::clause::limit(text)?);
                continue;
            }
            let e = match &item.expr {
                Ast::Position(p) if p.p.is_none() => {
                    let place = usize::try_from(p.n - 1).ok();
                    place.and_then(|i| args.get(i)).cloned().ok_or_else(|| {
                        let text = format!("Unknown column '{}' in 'order clause'", p.n);
                        error(1054, text)
                    })?
                }
                e => {
                    self.scope().inside = true;
                    let e = self.expr(e);
                    self.scope().inside = false;
                    e?
                }
            };
            if e.deps == 0 {
                continue; // it is the same for all rows
            }
            out.keys.push(crate::compare::key(&self.build, &e));
            out.descends.push(item.desc);
        }
        // MariaDB sorts the values to find equal ones.
        if x.distinct && self.build.modes.is_maria() && out.keys.is_empty() {
            let keys = args.iter().map(|a| crate::compare::key(&self.build, a));
            out.keys = keys.collect();
            out.descends = vec![false; args.len()];
        }
        Ok(out)
    }

    /// JSON_ARRAYAGG and JSON_OBJECTAGG of MariaDB, whose results are texts.
    fn joined_json(&mut self, x: &AggregateFuncExpr, mut args: Vec<Expr>) -> Result<Expr> {
        let object = x.f.as_str().eq_ignore_ascii_case("json_objectagg");
        if !object {
            args.truncate(1); // without the separator of GROUP_CONCAT
        }
        let Ordered {
            keys,
            descends,
            limit,
        } = self.ordered(x, &args)?;
        let mut t = functions::text_of(&args);
        if !args.iter().any(|a| a.t.compares_as_text()) {
            t = Type {
                collation: self.build.text,
                ..Type::of(Kind::String)
            };
        }
        t.length = (1 << 22) - 1;
        t.width = Some(ColumnType::Text);
        t.document = Document::Whole;
        let values: Vec<Expr> = match x.distinct {
            true => vec![crate::compare::key(&self.build, &args[0])],
            false => vec![],
        };
        let how = Joined {
            name: if object {
                "json_objectagg"
            } else {
                "json_arrayagg"
            },
            parts: 1,
            values: values.len(),
            descends: descends.into(),
            distinct: x.distinct,
            limit,
            separator: if object { &b", "[..] } else { b"," }.into(),
            long: object,
            collation: t.collation,
            binary: false,
        };
        let mut of = vec![functions::member(&self.build, args, t)];
        of.extend(values);
        of.extend(keys);
        let all = self.add_aggregate(AggregateKind::Own(Arc::new(how)), of, false, t);
        Ok(functions::enclosed(&self.build, all, object))
    }

    fn group_concat(&mut self, x: &AggregateFuncExpr, mut args: Vec<Expr>) -> Result<Expr> {
        // The parser has the separator behind the other arguments.
        let separator = args.pop().unwrap_or_else(Expr::null);
        let Some(separator) = separator.value().map(|v| v.s.into()) else {
            return Err(unsupported("a SEPARATOR that is not constant"));
        };
        let parts = args.len();
        let args_of_years = |a: Expr| {
            if a.t.is_year() || a.t.kind == Kind::Json {
                self.build.as_text(a)
            } else {
                a
            }
        };
        let mut args: Vec<Expr> = args.into_iter().map(args_of_years).collect();
        let Ordered {
            mut keys,
            descends,
            limit,
        } = self.ordered(x, &args)?;
        let mut t = functions::text_of(&args);
        if !args.iter().any(|a| a.t.compares_as_text()) && t.kind == Kind::String {
            t.collation = self.build.text;
        }
        if args.iter().all(|a| a.t.is_null()) {
            t.kind = Kind::Bytes;
        }
        t.length = 1024;
        t.width = Some(ColumnType::Text);
        t.not_null = false;
        let how = Joined {
            name: "GROUP_CONCAT",
            parts,
            values: 0,
            long: false,
            limit,
            descends: descends.into(),
            distinct: x.distinct,
            separator,
            collation: t.collation,
            binary: t.kind == Kind::Bytes,
        };
        if x.distinct {
            args = args
                .iter()
                .map(|a| crate::compare::key(&self.build, a))
                .collect();
        }
        args.append(&mut keys);
        Ok(self.add_aggregate(AggregateKind::Own(Arc::new(how)), args, false, t))
    }

    fn sum(&mut self, args: Vec<Expr>, distinct: bool, average: bool) -> Result<Expr> {
        let Ok([mut e]) = <[Expr; 1]>::try_from(args) else {
            return Err(unsupported("this aggregate"));
        };
        if e.t.kind == Kind::Json || e.t.document >= Document::Counted {
            e = self.build.as_number(e, false);
        }
        e = self.build.plain_number(e);
        let of = e.t;
        let time = of.is_time() || of.kind == Kind::Time;
        let exact = of.is_integer() || time || of.kind == Kind::Decimal;
        let sum = if exact {
            let (digits, scale) = match of.kind {
                _ if of.is_integer() => (of.digits(), 0),
                Kind::Decimal => (of.length, of.scale),
                _ => (20, of.scale),
            };
            Type::of(Kind::Decimal)
                .length((digits + 22).min(decimal::MAX_DIGITS as u32))
                .scale(scale)
        } else {
            let scale = if of.kind == Kind::Float { of.scale } else { 0 };
            Type::of(Kind::Float).scale(scale)
        };
        if time || !of.is_number() {
            let once = self.build.once(&e);
            let to = if time { sum } else { Type::of(Kind::Float) };
            e = self
                .build
                .strict(to, as_number, vec![e, once, Expr::info(to.scale as i64)]);
        }
        let total = self.add_aggregate(AggregateKind::Sum, vec![e], distinct, sum);
        if !average {
            return Ok(if sum.kind == Kind::Float && sum.scale > 0 {
                functions::round_to(&mut self.build, total, sum.scale as i64)
            } else {
                total
            });
        }
        let n = Type::of(Kind::Int).length(21).always();
        let sum_number = self.scope().block.aggregates.len() as u32 - 1;
        let count = self.add_aggregate(AggregateKind::Count, vec![], distinct, n);
        if let Some(a) = self.scope().block.aggregates.last_mut() {
            a.same_as = Some(sum_number);
        }
        let mut t = sum;
        t.scale = match sum.kind {
            Kind::Float if sum.scale == 0 => 0,
            _ => (sum.scale + 4).min(decimal::MAX_SCALE),
        };
        if sum.kind == Kind::Decimal {
            t.length = sum.length - 18;
        }
        let args = vec![total, count, Expr::info(t.scale as i64)];
        Ok(self.build.strict(t, average_of, args))
    }

    fn add_aggregate(
        &mut self,
        kind: AggregateKind,
        args: Vec<Expr>,
        distinct: bool,
        t: Type,
    ) -> Expr {
        let list = &mut self.scope().block.aggregates;
        list.push(Aggregate {
            kind,
            args,
            same_as: None,
            distinct,
            t,
        });
        Expr {
            t,
            node: Node::Aggregate(list.len() as u32 - 1),
            deps: crate::expr::AGGREGATE,
            origin: Origin::Computed,
        }
    }
}

/// The distance to the closest query that has a column in `n`.
fn nearest(b: &Binder, n: NodeRef, depth: &mut Option<usize>) {
    if let NodeRef::AggregateFuncExpr(x) = n {
        // What belongs to a query further out is a value like others here.
        let mut own = None;
        x.args.iter().for_each(|a| nearest(b, a.into(), &mut own));
        if own.is_some_and(|d| d > 0) {
            return;
        }
    }
    if let NodeRef::ColumnName(c) = n
        && let Some(d) = b.depth_of(c)
    {
        *depth = Some(depth.map_or(d, |x| x.min(d)));
    }
    n.children(&mut |n| deep(|| nearest(b, n, depth)));
}

/// Whether a literal has the type of a column, so that the comparison is the same for each.
fn is_like(t: &Type, v: &Value) -> bool {
    match v.kind {
        Kind::Int => t.is_integer() && !matches!(t.width, Some(ColumnType::Year | ColumnType::Bit)),
        Kind::String => t.kind == Kind::String,
        _ => false,
    }
}

/// The text of an expression as MySQL would show it.
pub fn restored(e: &Ast) -> String {
    let mut ctx = parser::RestoreCtx::new(parser::RestoreFlags::DEFAULT);
    match e.restore(&mut ctx) {
        Ok(()) => ctx.into_string(),
        Err(_) => String::new(),
    }
}

type Cx<'r> = fundb_engine::Context<'r>;

fn is_zero<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = &a[0];
    Ok(Value::int(
        (v.is_null() || fundb_store::datetime::is_zero_date(v)) as i64,
    ))
}

fn is_truth<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (want, not) = (a[1].n & 1 != 0, a[1].n & 2 != 0);
    let is = !a[0].is_null() && (a[0].n != 0) == want;
    Ok(Value::int((is != not) as i64))
}

fn either<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::int(((a[0].n != 0) != (a[1].n != 0)) as i64))
}

fn inverted<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s: Vec<u8> = a[0].s.iter().map(|b| !b).collect();
    Ok(Value::bytes(arena.copy(&s)?))
}

/// What SUM and AVG add up for values that are no numbers.
fn as_number<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = &a[0];
    if v.is_text() {
        if crate::front::first(cx, a[1].as_int())? {
            value::check_number(cx, v)?;
        }
        return Ok(Value::float(v.as_float()));
    }
    let n = value::to_number(v, arena);
    if matches!(v.kind, Kind::Date | Kind::Datetime | Kind::Time) {
        return Ok(n);
    }
    Ok(Value::float(n.as_float()))
}

fn average_of<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let scale = a[2].n as u8;
    let q = value::arithmetic(b'/', &a[0], &a[1], arena)?;
    Ok(match q.kind {
        Kind::Float if scale > 0 => {
            let text = format!("{:.*}", scale as usize, q.as_float());
            Value::float(text.parse().unwrap_or(q.as_float()))
        }
        Kind::Decimal => decimal::rescale(&q, scale, arena),
        _ => q,
    })
}
