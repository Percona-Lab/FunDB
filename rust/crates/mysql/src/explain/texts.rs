//! Expressions as text.

use crate::expr::{Column, Expr, Node, SOURCES, Shown};
use crate::path::Equal;
use crate::query::{
    Aggregate, AggregateKind, Block, Over, RESULT, Source, SubqueryKind, What, Windowed,
};
use fundb_engine::Cmp;
use fundb_parser::{self as parser, Expr as Ast, NodeRef, deep};
use fundb_store::{Kind, Value};
use std::collections::HashMap;

/// What parameters stand for, with the full name if it is a column.
pub type Params = HashMap<u32, (String, Option<String>)>;

/// Writes the expressions of a block.
pub struct Texts<'x> {
    block: &'x Block,
    params: &'x Params,
}

pub fn sign(op: Cmp) -> &'static str {
    match op {
        Cmp::Eq => "=",
        Cmp::Ne => "<>",
        Cmp::Lt => "<",
        Cmp::Le => "<=",
        Cmp::Gt => ">",
        Cmp::Ge => ">=",
    }
}

/// A value as a literal.
pub fn constant(v: &Value) -> String {
    let mut text = vec![];
    if v.kind == Kind::Bytes && std::str::from_utf8(v.s).is_err() {
        let digits: String = v.s.iter().map(|b| format!("{b:02x}")).collect();
        return format!("0x{digits}");
    }
    v.write_text(&mut text);
    let text = String::from_utf8_lossy(&text);
    let bare = v.is_integer()
        || matches!(v.kind, Kind::Null | Kind::Decimal | Kind::Float)
        || text.is_empty() && !v.is_text();
    match bare {
        true => text.into_owned(),
        false => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
    }
}

fn join<T>(l: impl IntoIterator<Item = T>, f: impl Fn(T) -> String, between: &str) -> String {
    l.into_iter().map(f).collect::<Vec<_>>().join(between)
}

impl Texts<'_> {
    pub fn of<'x>(block: &'x Block, params: &'x Params) -> Texts<'x> {
        Texts { block, params }
    }

    pub fn expr(&self, e: &Expr) -> String {
        deep(|| self.write(e, &mut vec![]))
    }

    /// `held` has the values that are used in several places.
    fn write(&self, e: &Expr, held: &mut Vec<(u32, String)>) -> String {
        let mut of = |e: &Expr| deep(|| self.write(e, held));
        match &e.node {
            Node::Const(v) => constant(&v.get()),
            Node::Param(p) => self.params.get(p).map_or("?".into(), |p| p.0.clone()),
            Node::Column(c) => {
                let source = match c.source {
                    RESULT => None,
                    s => self.block.sources.get(s as usize),
                };
                let alias = source.map_or("", |s| match s.joined {
                    true => &s.columns[c.column as usize].alias,
                    false => &s.alias,
                });
                match alias {
                    "" if c.name.is_empty() => source.map_or("?".into(), |s| self.unnamed(s, c)),
                    "" => c.name.to_string(),
                    alias => format!("{alias}.{}", c.name),
                }
            }
            Node::Aggregate(n) => self.aggregate(&self.block.aggregates[*n as usize], None),
            Node::Windowed(n) => self.windowed(&self.block.windowed[*n as usize]),
            Node::Subquery(n) => self.subquery(*n),
            Node::Call(c) => match &c.shown {
                Some(s) => {
                    let mut text = String::new();
                    for (before, arg) in &s.0 {
                        text += before;
                        if let Some(a) = arg.and_then(|a| c.args.get(a)) {
                            text += &of(a);
                        }
                    }
                    text
                }
                // One that only converts.
                None => c.args.first().map_or("?".into(), of),
            },
            Node::Compare(c) => {
                let [l, r] = &c.sides;
                let sign = if c.null_safe { "<=>" } else { sign(c.op) };
                format!("({} {sign} {})", of(l), of(r))
            }
            Node::And(l) => {
                let each: Vec<String> = l.iter().map(of).collect();
                format!("({})", each.join(" and "))
            }
            Node::Or(l) => {
                let mut each: Vec<String> = vec![];
                // A list of values of the same thing.
                let mut same: Option<String> = None;
                for e in l {
                    let sides = match &e.node {
                        Node::Compare(c) if c.op == Cmp::Eq && !c.null_safe => Some(&c.sides),
                        _ => None,
                    };
                    let Some([left, right]) = sides else {
                        same = None;
                        break;
                    };
                    let left = of(left);
                    if same.as_ref().is_some_and(|s| *s != left) {
                        same = None;
                        break;
                    }
                    same = Some(left);
                    each.push(of(right));
                }
                match same {
                    Some(s) => format!("({s} in ({}))", each.join(",")),
                    None => format!("({})", l.iter().map(of).collect::<Vec<_>>().join(" or ")),
                }
            }
            Node::Not(x) => match of(x) {
                x if x.starts_with('(') => format!("(not{x})"),
                x => format!("(not({x}))"),
            },
            Node::IsNull(x, not) => {
                format!("({} is {}null)", of(x), if *not { "not " } else { "" })
            }
            Node::Case(arms, other) => {
                if arms.iter().all(|a| a.then.is_none()) {
                    let each: Vec<String> = arms
                        .iter()
                        .map(|a| &a.when)
                        .chain([&**other])
                        .map(of)
                        .collect();
                    return format!("coalesce({})", each.join(","));
                }
                let mut text = String::from("(case");
                for a in arms {
                    let when = of(&a.when);
                    let then = a.then.as_ref().map_or_else(|| when.clone(), &mut of);
                    text += &format!(" when {when} then {then}");
                }
                text + &format!(" else {} end)", of(other))
            }
            Node::Like(l) => format!("({} like {})", of(&l.of), of(&l.pattern)),
            Node::Let(l) => {
                let value = of(&l.value);
                held.push((l.number, value));
                let text = deep(|| self.write(&l.body, held));
                held.pop();
                text
            }
            Node::Held(n) => {
                let value = held.iter().rev().find(|h| h.0 == *n);
                value.map_or("?".into(), |h| h.1.clone())
            }
        }
    }

    /// A column of a subquery that became a source.
    fn unnamed(&self, s: &Source, c: &Column) -> String {
        let What::Derived(parts) = &s.what else {
            return "?".into();
        };
        let block = &parts[0].block;
        let value = &block.out[c.column as usize].e;
        let text = Texts::of(block, self.params).expr(value);
        format!("<subquery{}>.{text}", first_number(block))
    }

    fn subquery(&self, n: u32) -> String {
        let q = &self.block.subqueries[n as usize];
        let number = first_number(&q.block);
        match &q.kind {
            SubqueryKind::Value => format!("(select #{number})"),
            SubqueryKind::Exists => format!("exists(select #{number})"),
            SubqueryKind::Any(test) => {
                // The values to compare with are parameters of the subquery.
                let mut params = self.params.clone();
                let outer = q.block.outer.iter();
                params.extend(outer.map(|o| (o.param, self.outer(&o.e))));
                let inner = Texts::of(&q.block, &params);
                format!("any {} of (select #{number})", inner.expr(test))
            }
            SubqueryKind::Member { of, .. } => {
                let of = match &of[..] {
                    [one] => self.expr(one),
                    of => format!("({})", join(of, |e| self.expr(e), ",")),
                };
                format!("({of} in (select #{number}))")
            }
        }
    }

    /// A condition, in parentheses if it has none.
    pub fn condition(&self, e: &Expr) -> String {
        self.expr(e)
    }

    /// Conditions that all have to hold. Each comes once.
    pub fn all(&self, of: &[&Expr]) -> String {
        let mut list: Vec<String> = vec![];
        let mut add = |t: String| {
            if !list.contains(&t) {
                list.push(t);
            }
        };
        for e in of {
            match &e.node {
                Node::And(l) => l.iter().for_each(|e| add(self.expr(e))),
                _ => add(self.expr(e)),
            }
        }
        match &list[..] {
            [one] => one.clone(),
            list => format!("({})", list.join(" and ")),
        }
    }

    /// The columns in some expressions, with their databases.
    pub fn columns(&self, of: &[&Expr]) -> Vec<String> {
        let mut all = vec![];
        for e in of {
            e.walk(&mut |x| all.extend(self.full_name(x)));
        }
        all.sort_unstable();
        all.dedup();
        all
    }

    /// What a value from around a subquery is there.
    pub fn outer(&self, e: &Expr) -> (String, Option<String>) {
        (self.expr(e), self.full_name(e))
    }

    fn full_name(&self, e: &Expr) -> Option<String> {
        if let Node::Param(p) = &e.node {
            return self.params.get(p)?.1.clone();
        }
        let c = e.column()?;
        let s = self.block.sources.get(c.source as usize)?;
        let text = self.expr(e);
        Some(match &*s.schema {
            "" => text,
            schema => format!("{schema}.{text}"),
        })
    }

    /// What a column of a key is compared with, as MySQL says it.
    pub fn reference(&self, e: &Equal) -> String {
        match e {
            Equal::One(e) | Equal::Same(e) => match self.full_name(e) {
                Some(name) => name,
                None if e.deps & SOURCES != 0 => "func".into(),
                None => "const".into(),
            },
            _ => "const".into(),
        }
    }

    /// `over` has the arguments if the aggregate is one of a window.
    fn aggregate(&self, a: &Aggregate, over: Option<&[Expr]>) -> String {
        let args = match (over, a.same_as) {
            (Some(args), _) => args,
            (_, Some(n)) => &self.block.aggregates[n as usize].args,
            _ => &a.args,
        };
        let usual = match a.kind {
            AggregateKind::Count => "count",
            AggregateKind::Sum => "sum",
            AggregateKind::Min => "min",
            AggregateKind::Max => "max",
            AggregateKind::Own(_) => "aggregate",
        };
        let (name, count) = match &a.shown {
            Some((name, count)) => (&**name, *count),
            None => (usual, args.len()),
        };
        let distinct = if a.distinct { "distinct " } else { "" };
        match args.len() {
            0 => format!("{name}(0)"),
            _ => {
                let list = join(args.iter().take(count), |e| self.expr(e), ",");
                format!("{name}({distinct}{list})")
            }
        }
    }

    /// Those that the statement has, without what was added to compute them.
    pub fn aggregates(&self) -> Vec<String> {
        let all = self.block.aggregates.iter();
        let mut list: Vec<String> = vec![];
        for a in all.filter(|a| a.same_as.is_none()) {
            let text = self.aggregate(a, None);
            if !list.contains(&text) {
                list.push(text);
            }
        }
        list
    }

    fn windowed(&self, w: &Windowed) -> String {
        let name = match &w.over {
            Over::RowNumber => "row_number",
            Over::Rank => "rank",
            Over::DenseRank => "dense_rank",
            Over::CumulativeShare => "cume_dist",
            Over::PercentRank => "percent_rank",
            Over::Tile => "ntile",
            Over::Shifted { after: false } => "lag",
            Over::Shifted { after: true } => "lead",
            Over::First => "first_value",
            Over::Last => "last_value",
            Over::Nth => "nth_value",
            Over::Aggregate(_) => "",
        };
        let call = match &w.over {
            Over::Aggregate(a) => self.aggregate(a, Some(&w.args)),
            _ => format!("{name}({})", join(&w.args, |e| self.expr(e), ",")),
        };
        let window = &self.block.windows[w.window as usize];
        let mut parts = vec![];
        if !window.partition.is_empty() {
            let list = join(&window.partition, |e| self.expr(e), ",");
            parts.push(format!("partition by {list}"));
        }
        if !window.order.is_empty() {
            let item = |(e, d): &(Expr, bool)| self.expr(e) + if *d { " desc" } else { "" };
            parts.push(format!("order by {}", join(&window.order, item, ",")));
        }
        format!("{call} over ({})", parts.join(" "))
    }

    pub fn windows(&self) -> Vec<String> {
        let all = self.block.windowed.iter();
        // AVG has a count besides its sum.
        let own = all.filter(|w| !matches!(&w.over, Over::Aggregate(a) if a.second));
        own.map(|w| self.windowed(w)).collect()
    }
}

/// The number of a query, or of the first one that it combines.
fn first_number(b: &Block) -> u32 {
    match (b.number, b.sources.first().map(|s| &s.what)) {
        (0, Some(What::Derived(parts))) => first_number(&parts[0].block),
        (n, _) => n,
    }
}

/// How a call looks that was made from a part of a statement.
pub fn looks(e: &Ast, args: &[Expr]) -> Shown {
    let text = restored(e);
    let mut pieces = vec![];
    let mut rest = &text[..];
    let operands: Vec<&Ast> = match e {
        Ast::FuncCall(x) => x.args.iter().collect(),
        Ast::BinaryOperation(x) => vec![&x.l, &x.r],
        Ast::UnaryOperation(x) => vec![&x.v],
        Ast::FuncCast(x) => vec![&x.expr],
        _ => vec![],
    };
    let given = operands.into_iter().map(|e| {
        let (mut ctx, mut columns) = (parser::RestoreCtx::new(FLAGS), false);
        names_columns(e.into(), &mut columns);
        let _ = e.restore(&mut ctx);
        (ctx.into_string(), columns)
    });
    let given: Vec<(String, bool)> = given.collect();
    // Only if the arguments are those of the statement they can take their places.
    let is_same = given.len() <= args.len()
        && given
            .iter()
            .zip(args)
            .all(|(g, a)| g.1 == (a.deps & SOURCES != 0));
    for (i, (g, _)) in given.iter().enumerate().filter(|_| is_same) {
        if let Some(at) = rest.find(&**g).filter(|_| !g.is_empty()) {
            pieces.push((rest[..at].into(), Some(i)));
            rest = &rest[at + g.len()..];
        }
    }
    pieces.push((rest.into(), None));
    Shown(pieces)
}

fn names_columns(n: NodeRef, found: &mut bool) {
    if let NodeRef::ColumnName(_) = n {
        *found = true;
    }
    n.children(&mut |n| deep(|| names_columns(n, found)));
}

const FLAGS: parser::RestoreFlags = parser::RestoreFlags(1 | 1 << 2 | 1 << 4 | 1 << 9 | 1 << 12);

fn restored(e: &Ast) -> String {
    let mut ctx = parser::RestoreCtx::new(FLAGS);
    let done = match e {
        // Around one in another expression there are parentheses, as in MySQL.
        Ast::BinaryOperation(_) => e.restore(&mut ctx).map(|()| true),
        _ => e.restore(&mut ctx).map(|()| false),
    };
    match done {
        Ok(true) => format!("({})", ctx.into_string()),
        Ok(false) => lower_name(ctx.into_string()),
        Err(_) => "?".into(),
    }
}

/// The names of functions are written in small letters.
fn lower_name(text: String) -> String {
    let end = text.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let end = end.unwrap_or(0);
    text[..end].to_ascii_lowercase() + &text[end..]
}
