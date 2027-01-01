//! WITH, also RECURSIVE.

use crate::convert::{assign_in, column_for};
use crate::error::{error, unsupported};
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front};
use crate::query::{Block, Combined, Part, Recursion, Shared, Source, SourceColumn, What};
use crate::scope::{Binder, derived};
use crate::types::{Firm, Type};
use fundb_engine::{Raised, Ready, Result};
use fundb_parser::{
    CommonTableExpression, NodeRef, ResultSet, SetOprNode, SetOprStmt, SetOprType, WithClause, deep,
};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::{Arena, Kind, Value};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// A query of WITH.
#[derive(Clone)]
pub struct With {
    pub name: Box<str>,
    query: Arc<CommonTableExpression>,
    /// How many of them it can see itself.
    sees: usize,
    /// How many queries there are around it.
    depth: usize,
    /// How many sources read it.
    readers: Rc<Cell<usize>>,
    /// Set while its parts are looked up that read its own result.
    own: Option<Own>,
}

/// The result of a recursive query as one of its parts sees it.
#[derive(Clone)]
struct Own {
    slot: usize,
    columns: Vec<SourceColumn>,
    /// The number of the query that may read it, which it may do once.
    at: usize,
    read: bool,
}

/// Whether the query with this name is read somewhere in it.
fn reads(n: NodeRef, name: &str) -> bool {
    if let NodeRef::TableName(t) = n {
        return t.schema.is_empty() && *t.name.l().as_str() == *name;
    }
    let mut found = false;
    n.children(&mut |c| found = found || deep(|| reads(c, name)));
    found
}

fn is_all(how: Option<&SetOprType>) -> bool {
    matches!(how, Some(SetOprType::UnionAll))
}

/// Takes the parts of a UNION ALL in parentheses out of them, so that each one can recur.
fn flat<'q>(
    of: &'q [SetOprNode],
    first: Option<&'q SetOprType>,
    out: &mut Vec<(&'q SetOprNode, Option<&'q SetOprType>)>,
) {
    for (i, n) in of.iter().enumerate() {
        let (how, inner) = match n {
            SetOprNode::Select(s) => (s.after_set_operator.as_ref(), None),
            SetOprNode::SetOprSelectList(l) => (l.after_set_operator.as_ref(), Some(l)),
            _ => (None, None),
        };
        let how = if i == 0 { first } else { how };
        let simple = inner.filter(|l| {
            l.with.is_none()
                && l.order_by.is_none()
                && l.limit.is_none()
                && is_all(how)
                && l.selects[1..].iter().all(|n| match n {
                    SetOprNode::Select(s) => is_all(s.after_set_operator.as_ref()),
                    _ => false,
                })
        });
        match simple {
            Some(l) => deep(|| flat(&l.selects, how, out)),
            None => out.push((n, how)),
        }
    }
}

impl Binder<'_> {
    /// Adds the queries of a WITH and returns how many there were before.
    pub fn with(&mut self, w: &WithClause) -> Result<usize> {
        let before = self.with.len();
        for c in &w.ct_es {
            let name: Box<str> = c.name.l().as_str().into();
            if self.with[before..].iter().any(|w| w.name == name) {
                return Err(error(
                    1066,
                    format!("Not unique table/alias: '{}'", c.name.o().as_str()),
                ));
            }
            self.with.push(With {
                name,
                query: Arc::new(c.clone()),
                sees: self.with.len(),
                depth: self.scopes.len(),
                readers: Rc::default(),
                own: None,
            });
        }
        Ok(before)
    }

    /// The query number `i` of WITH as a source.
    pub fn source_with(&mut self, i: usize, alias: &str) -> Result<Source> {
        let w = self.with[i].clone();
        if let Some(own) = w.own {
            if own.read || self.scopes.len() != own.at {
                return Err(recursive(3577, &w.query));
            }
            if let Some(o) = &mut self.with[i].own {
                o.read = true;
            }
            return Ok(Source::new(alias, "", What::Recent(own.slot), own.columns));
        }
        let q = match &w.query.query {
            Some(q) => &q.query,
            None => return Err(unsupported("this WITH")),
        };
        // It sees neither the queries after it nor those that read it.
        let hidden = self.with.split_off(w.sees);
        let inner = self.scopes.iter_mut().skip(w.depth);
        let closed: Vec<bool> = inner
            .map(|s| std::mem::replace(&mut s.closed, true))
            .collect();
        let names = w.query.col_name_list.iter().map(|n| n.o().as_str());
        let names: Vec<_> = names.collect();
        let own = w.query.is_recursive && reads(q.into(), &w.name);
        let done = match (own, unwrapped(q)) {
            (false, _) => self
                .query(q)
                .map(|p| self.even(p))
                .and_then(|p| derived(alias, p, &names)),
            (true, ResultSet::SetOpr(x)) => self.recursive(&w, x, alias, &names),
            (true, _) => Err(recursive(3573, &w.query)),
        };
        for (s, c) in self.scopes.iter_mut().skip(w.depth).zip(closed) {
            s.closed = c;
        }
        self.with.truncate(w.sees);
        self.with.extend(hidden);
        let mut done = done?;
        w.readers.set(w.readers.get() + 1);
        done.with = Some(Shared {
            name: (&*w.name).into(),
            readers: w.readers,
            once: false,
            whole: vec![],
            moved: vec![],
        });
        Ok(done)
    }

    fn recursive(
        &mut self,
        w: &With,
        x: &SetOprStmt,
        alias: &str,
        names: &[std::borrow::Cow<str>],
    ) -> Result<Source> {
        let about = &w.query;
        let list = &x.select_list;
        if x.order_by.is_some() || list.order_by.is_some() {
            return Err(unsupported(
                "ORDER BY over UNION in recursive Common Table Expression",
            ));
        }
        if x.with.is_some() || list.with.is_some() || list.limit.is_some() {
            return Err(unsupported("this form of a recursive query"));
        }
        let mut nodes = vec![];
        flat(&list.selects, None, &mut nodes);
        let recurs: Vec<bool> = nodes
            .iter()
            .map(|(n, _)| reads((*n).into(), &w.name))
            .collect();
        let first = recurs.iter().position(|r| *r).unwrap_or(nodes.len());
        if first == 0 || !recurs[first..].iter().all(|r| *r) {
            return Err(recursive(3574, about));
        }
        let mut parts: Vec<Part> = vec![];
        for (n, how) in &nodes[..first] {
            let mut p = self.union_part(n, parts.first())?;
            p.distinct &= !is_all(*how);
            only_unions(&p)?;
            parts.push(p);
        }
        self.even_types(&mut parts);
        let mut parts = self.even(parts);
        let own: Vec<Column> = (parts[0].block.out.iter())
            .map(|o| column_of(&o.name, &o.e.t))
            .collect::<Result<_>>()?;
        for p in &mut parts {
            for (o, c) in p.block.out.iter_mut().zip(&own) {
                o.e.t = type_of(&o.e.t, c);
            }
        }
        let mut source = derived(alias, parts, names)?;
        let What::Derived(parts) = &mut source.what else {
            return Err(fundb_engine::Error::Plan("a query without parts"));
        };
        let mut parts = std::mem::take(parts);
        let slot = self.recursions;
        self.recursions += 1;
        for (n, how) in &nodes[first..] {
            self.with.push(With {
                own: Some(Own {
                    slot,
                    columns: source.columns.clone(),
                    at: self.scopes.len() + 1,
                    read: false,
                }),
                ..w.clone()
            });
            let p = self.union_part(n, parts.first());
            let read = self.with.pop().and_then(|w| w.own).is_some_and(|o| o.read);
            let mut p = p?;
            if !read {
                return Err(recursive(3574, about));
            }
            check(&p.block, about)?;
            p.distinct &= !is_all(*how);
            only_unions(&p)?;
            for ((o, c), s) in p.block.out.iter_mut().zip(&own).zip(&source.columns) {
                let e = std::mem::replace(&mut o.e, Expr::null());
                o.e = kept(&self.build, e, c, &s.name, s.t)?;
            }
            parts.push(p);
        }
        let distinct = parts.iter().rposition(|p| p.distinct);
        if distinct.is_some_and(|d| d >= first && d + 1 < parts.len()) {
            return Err(unsupported(
                "recursive query blocks with UNION DISTINCT then UNION ALL, in recursive Common Table Expression",
            ));
        }
        source.what = What::Recursive(Recursion { parts, first, slot });
        if x.limit.is_none() {
            return Ok(source);
        }
        let block = self.sorted(Block::of(source), &[], x.limit.as_deref())?;
        derived(alias, vec![block.into()], &[])
    }
}

/// The query in parentheses.
fn unwrapped(q: &ResultSet) -> &ResultSet {
    match q {
        ResultSet::Subquery(s) => unwrapped(&s.query),
        q => q,
    }
}

fn recursive(code: u32, c: &CommonTableExpression) -> fundb_engine::Error {
    let name = c.name.o();
    let name = name.as_str();
    let text = match code {
        3573 => format!("Recursive Common Table Expression '{name}' should contain a UNION"),
        3574 => format!(
            "Recursive Common Table Expression '{name}' should have one or more non-recursive query blocks followed by one or more recursive ones"
        ),
        3575 => format!(
            "Recursive Common Table Expression '{name}' can contain neither aggregation nor window functions in recursive query block"
        ),
        3576 => format!(
            "In recursive query block of Recursive Common Table Expression '{name}', the recursive table must neither be in the right argument of a LEFT JOIN, nor be forced to be non-first with join order hints"
        ),
        _ => format!(
            "In recursive query block of Recursive Common Table Expression '{name}', the recursive table must be referenced only once, and not in any subquery"
        ),
    };
    error(code, text)
}

/// What a part may not have that reads the result of its own query.
fn check(b: &Block, about: &CommonTableExpression) -> Result<()> {
    if b.distinct || !b.order.is_empty() || b.limit.is_some() {
        return Err(unsupported(
            "ORDER BY / LIMIT / SELECT DISTINCT in recursive query block of Common Table Expression",
        ));
    }
    if b.grouped || !b.windowed.is_empty() {
        return Err(recursive(3575, about));
    }
    let own = |s: &Source| matches!(s.what, What::Recent(_));
    let Some(n) = b.sources.iter().position(own) else {
        return Ok(()); // it is in a join of its own
    };
    let needed = |e: &Expr| e.deps & (1 << n) != 0;
    if b.sources[n].left && !b.conditions.iter().any(needed) {
        return Err(recursive(3576, about));
    }
    Ok(())
}

fn only_unions(p: &Part) -> Result<()> {
    match p.how {
        Combined::Union => Ok(()),
        _ => Err(unsupported("EXCEPT and INTERSECT in a recursive query")),
    }
}

/// The column that holds what the first parts return.
fn column_of(name: &str, t: &Type) -> Result<Column> {
    let mut c = column_for(name, t);
    c.not_null = false;
    if t.width.is_none() && t.is_integer() {
        c.kind = ColumnType::BigInt;
    }
    Ok(c)
}

fn type_of(t: &Type, c: &Column) -> Type {
    let mut t = t.nullable();
    t.truth = false;
    if t.is_integer() && t.width.is_none() {
        (t.width, t.length) = (Some(c.kind), 0);
    }
    if t.compares_as_text() {
        t.firm = Firm::Implicit;
    }
    t
}

/// Converts a value as if it were stored in the column. `t` is the type of its values.
fn kept(build: &Build, e: Expr, c: &Column, name: &str, t: Type) -> Result<Expr> {
    let from = &e.t;
    let fits = from.kind == t.kind
        && match t.kind {
            Kind::Int | Kind::Uint => c.kind == ColumnType::BigInt || from.width == t.width,
            Kind::Decimal => from.scale == t.scale && from.length <= t.length,
            Kind::String | Kind::Bytes => (1..=t.length).contains(&from.length),
            Kind::Float => !t.short || from.short,
            Kind::Datetime | Kind::Time => from.scale == t.scale && from.width == t.width,
            _ => true,
        };
    if fits || from.is_null() {
        return Ok(Expr { t, ..e });
    }
    if matches!(t.kind, Kind::Enum | Kind::Set | Kind::Json) {
        return Err(unsupported(
            "other types than ENUM, SET or JSON in a recursive query",
        ));
    }
    let mut column = Column {
        name: name.into(),
        ..c.clone()
    };
    if column.kind == ColumnType::Timestamp {
        column.kind = ColumnType::Datetime; // it is not stored, and so not converted to UTC
    }
    let e = build.ready(t, Stored(column), vec![e], true);
    Ok(Expr { t, ..e })
}

#[derive(Debug)]
struct Stored(Column);

impl Ready for Stored {
    fn call<'a>(&self, cx: &mut Cx<'_>, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let strict = cx.front::<Front>()?.modes.strict;
        // MySQL calls every row the first one, and is silent about what it changes.
        let store = |cx: &mut Cx<'_>| assign_in(cx, &self.0, &a[0], (1, !strict), arena);
        if strict { store(cx) } else { cx.quietly(store) }
    }
}

/// The error for a query that does not end.
pub fn too_often(rounds: u64) -> Raised {
    let text = format!(
        "Recursive query aborted after {rounds} iterations. Try increasing @@cte_max_recursion_depth to a larger value."
    );
    Raised {
        code: 3636,
        text: text.into(),
    }
}
