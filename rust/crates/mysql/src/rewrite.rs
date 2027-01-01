//! Changes queries into equal ones that have more or cheaper plans: queries in FROM and
//! subqueries become parts of the join, conditions move to where they can use an index, and what
//! follows from conditions is added.

use crate::compare::keys;
use crate::expr::{Arm, Build, Column, Compare, Expr, MOST_SOURCES, Node, Origin};
use crate::expr::{OUTER, PER_ROW, SESSION, SOURCES, SUBQUERY};
use crate::grouping::{is_same, rejected};
use crate::optimize::is_plain;
use crate::query::{AggregateKind, Block, Outer, Output, Part, RESULT, Recursion, Role};
use crate::query::{Source, SourceColumn, Stands, Subquery, SubqueryKind, What};
use crate::types::Type;
use fundb_engine::Cmp;
use fundb_parser::deep;
use fundb_store::Value;
use fundb_store::table::Table;
use std::collections::HashSet;
use std::sync::Arc;

/// More sources than this are not brought together in one join.
const MOST_MERGED: usize = MOST_SOURCES / 2;
/// Of more columns that are equal, not every pair becomes a condition.
const MOST_EQUAL: usize = 12;

/// A subquery on its own, without what it gets from the query around it.
struct Apart {
    block: Block,
    kind: SubqueryKind,
    outer: Vec<Outer>,
}

impl Build {
    /// Changes a query and those in it. `more` are expressions about its rows besides its own.
    pub fn rewrite(&mut self, b: &mut Block, more: &mut [&mut Expr]) {
        self.rewrite_all(b, more, true);
    }

    /// Without `inward`, queries in FROM get no conditions with values of the queries around `b`.
    fn rewrite_all(&mut self, b: &mut Block, more: &mut [&mut Expr], inward: bool) {
        inner_joins(b);
        let before = b.sources.len();
        merge(b, more);
        if b.sources.len() != before {
            inner_joins(b); // the conditions of the queries in FROM count too
        }
        if b.sources.len() > 1 || b.conditions.iter().any(|c| matches!(c.node, Node::Or(_))) {
            self.factor(b);
            if more.is_empty() {
                missing(b);
            }
            self.imply(b);
        }
        for i in 0..b.sources.len() {
            push_down(b, i, inward);
            let s = &mut b.sources[i];
            let whole = s.with.iter_mut().flat_map(|w| &mut w.whole);
            if let What::Derived(parts) | What::Recursive(Recursion { parts, .. }) = &mut s.what {
                for p in parts.iter_mut().chain(whole) {
                    deep(|| self.rewrite_all(&mut p.block, &mut [], inward));
                }
            }
        }
        if b.conditions.iter().any(|c| c.deps & SUBQUERY != 0) {
            self.join_subqueries(b);
        }
        if !b.subqueries.is_empty() && !b.sources.is_empty() {
            self.join_answers(b);
        }
        for q in &mut b.subqueries {
            deep(|| self.rewrite_all(&mut q.block, &mut [], inward));
        }
    }

    /// Takes conditions out of an OR that all of its parts have, and adds what it says about
    /// single sources.
    fn factor(&mut self, b: &mut Block) {
        for mut c in std::mem::take(&mut b.conditions) {
            let parts = match &mut c.node {
                Node::Or(l) if l.iter().any(|e| matches!(e.node, Node::And(_))) => {
                    std::mem::take(l)
                }
                _ => {
                    b.conditions.push(c);
                    continue;
                }
            };
            let parts = parts.into_iter().map(|e| match e.node {
                Node::And(l) => l,
                _ => vec![e],
            });
            let mut parts: Vec<Vec<Expr>> = parts.collect();
            let mut i = 0;
            while let Some(e) = parts[0].get(i).cloned() {
                let has = |p: &Vec<Expr>| p.iter().any(|o| is_same(o, &e));
                if !is_plain(&e) || !parts[1..].iter().all(has) {
                    i += 1;
                    continue;
                }
                parts.iter_mut().for_each(|p| p.retain(|o| !is_same(o, &e)));
                b.conditions.push(e);
            }
            if parts.iter().any(Vec::is_empty) {
                continue;
            }
            let sources = c.deps & SOURCES;
            for s in (0..b.sources.len()).filter(|s| sources & 1 << s != 0) {
                let only = |e: &&Expr| is_plain(e) && e.deps & SOURCES == 1 << s;
                let own = |p: &Vec<Expr>| -> Vec<Expr> { p.iter().filter(only).cloned().collect() };
                let own: Vec<Vec<Expr>> = parts.iter().map(own).collect();
                if !sources.is_power_of_two() && !own.iter().any(Vec::is_empty) {
                    let e = self.any_of(own);
                    b.implied.push(e);
                }
            }
            let e = self.any_of(parts);
            b.conditions.push(e);
        }
    }

    /// An OR of conditions that each have several parts.
    fn any_of(&mut self, parts: Vec<Vec<Expr>>) -> Expr {
        let mut all = |mut p: Vec<Expr>| match p.len() {
            1 => p.remove(0),
            _ => self.and(p),
        };
        let parts = parts.into_iter().map(&mut all).collect();
        self.or(parts)
    }

    /// Finds columns that are equal, and adds the conditions that follow for each of them.
    fn imply(&self, b: &mut Block) {
        let mut classes: Vec<Vec<Expr>> = vec![];
        for c in &b.conditions {
            let Node::Compare(c) = &c.node else { continue };
            let [l, r] = &c.sides;
            let columns = l.column().is_some() && r.column().is_some();
            let same = l.t.kind == r.t.kind && l.t.is_integer() == r.t.is_integer();
            if c.op != Cmp::Eq || !columns || !same || keys(self, l, r).is_none() {
                continue;
            }
            let mut class = vec![];
            for e in [l, r] {
                match classes
                    .iter()
                    .position(|k| k.iter().any(|o| place(o) == place(e)))
                {
                    Some(i) => class.extend(classes.swap_remove(i)),
                    None => class.push(e.clone()),
                }
            }
            classes.push(class);
        }
        let mut implied = vec![];
        for class in classes.iter().filter(|c| c.len() <= MOST_EQUAL) {
            for (i, l) in class.iter().enumerate() {
                for r in &class[i + 1..] {
                    let is = |c: &Expr| match &c.node {
                        Node::Compare(c) => {
                            let [a, b] = [place(&c.sides[0]), place(&c.sides[1])];
                            [a, b] == [place(l), place(r)] || [b, a] == [place(l), place(r)]
                        }
                        _ => false,
                    };
                    if l.deps != r.deps && !b.conditions.iter().any(is) {
                        implied.push(equal(l.clone(), r.clone()));
                    }
                }
            }
            for c in b.conditions.iter().chain(&b.implied) {
                if !is_plain(c) || !(c.deps & SOURCES).is_power_of_two() {
                    continue;
                }
                let of = class
                    .iter()
                    .find(|o| o.deps == c.deps & SOURCES && is_about(c, o));
                for other in class
                    .iter()
                    .filter(|o| of.is_some_and(|of| of.deps != o.deps))
                {
                    let mut c = c.clone();
                    c.change(&mut |e| {
                        if e.column().is_some() {
                            *e = other.clone();
                        }
                    });
                    c.renew(&[]);
                    implied.push(c);
                }
            }
        }
        b.implied.extend(implied);
    }

    /// Makes sources of the subqueries in the conditions of a block.
    fn join_subqueries(&mut self, b: &mut Block) {
        if b.sources.is_empty() {
            return; // there is nothing to join them with
        }
        for mut c in std::mem::take(&mut b.conditions) {
            if c.deps & SUBQUERY == 0 || b.sources.len() >= MOST_MERGED {
                b.conditions.push(c);
                continue;
            }
            let (of, missing) = match &c.node {
                Node::Subquery(n) => (Some(*n), false),
                Node::Not(e) => match e.node {
                    Node::Subquery(n) => (Some(n), true),
                    _ => (None, true),
                },
                _ => (None, false),
            };
            let is_value = |n: u32| matches!(b.subqueries[n as usize].kind, SubqueryKind::Value);
            if let Some(n) = of.filter(|n| !is_value(*n)) {
                let made = self.joined_rows(&b.subqueries[n as usize], b.sources.len(), missing);
                let once = made.is_some();
                let mut s = made.unwrap_or_else(nothing);
                s.stands = Some(Stands {
                    each: Some(c),
                    once,
                    role: if missing { Role::Missing } else { Role::Exists },
                });
                s.plain = true;
                b.sources.push(s);
                continue;
            }
            let mut list = vec![];
            if let Node::Compare(x) = &c.node
                && x.sides.iter().all(|e| values(e, &mut list))
                && list.iter().all(|n| is_value(*n))
            {
                for n in list {
                    if !self.join_value(b, n) {
                        // It is found out for each row, when it is best.
                        let each = answer(b, n);
                        let s = nothing();
                        add_answer(b, n, s, each, false);
                    }
                }
                let deps: Vec<_> = b.subqueries.iter().map(|q| q.deps).collect();
                c.renew(&deps);
            }
            b.conditions.push(c);
        }
    }

    /// Makes sources of the other subqueries that are needed for most rows, where one run can have
    /// the answers for all of them.
    fn join_answers(&mut self, b: &mut Block) {
        let mut list = vec![];
        let mut find = |e: &Expr| {
            e.walk(&mut |e| {
                if let Node::Subquery(n) = e.node {
                    list.push(n);
                }
            })
        };
        b.conditions.iter().for_each(&mut find);
        if b.grouped {
            b.aggregates.iter().flat_map(|a| &a.args).for_each(find);
        } else if b.limit.is_none() && b.windows.is_empty() {
            b.out.iter().map(|o| &o.e).for_each(&mut find);
            b.order.iter().map(|o| &o.0).for_each(&mut find);
        }
        list.sort_unstable();
        list.dedup();
        let before = b.sources.len();
        for n in list {
            let q = &b.subqueries[n as usize];
            let same = q.deps & SOURCES == 0; // it runs once anyway
            let joined = q.deps & SUBQUERY == 0;
            // Another part of the expression can tell that a value which fails is not needed.
            let fails = q.inputs().any(|e| !e.is_quiet());
            if same || joined || fails || b.sources.len() >= MOST_MERGED || reads(b, n) {
                continue;
            }
            if !matches!(q.kind, SubqueryKind::Value) {
                self.join_answer(b, n);
            } else {
                self.join_value(b, n);
            }
        }
        if b.sources.len() > before {
            b.renew();
        }
    }

    /// Makes a source that tells for each row whether a subquery has a row that fits.
    fn join_answer(&mut self, b: &mut Block, n: u32) {
        let (to, q) = (b.sources.len(), &b.subqueries[n as usize]);
        if q.block.outer.is_empty() && matches!(q.kind, SubqueryKind::Exists) {
            return;
        }
        let Some(mut s) = self.joined_rows(q, to, true) else {
            return;
        };
        // A column that is never NULL.
        let (at, t) = match &mut s.what {
            What::Table(t) => {
                let c = t.def.primary_key[0];
                (c, s.columns[c].t)
            }
            What::Derived(parts) => {
                let one = Expr::constant(&Value::int(1));
                let t = one.t;
                parts[0].block.out.push(output(one));
                s.columns.push(SourceColumn::new("", t));
                s.used.push(true);
                (s.columns.len() - 1, t)
            }
            _ => return,
        };
        let value = self.is_null(column(to as u32, at as u32, t.nullable()), true);
        s.left = true;
        add_answer(b, n, s, value, true);
    }

    /// The source, with the number `to`, whose rows tell whether the condition with a subquery
    /// holds.
    fn joined_rows(&mut self, q: &Subquery, to: usize, missing: bool) -> Option<Source> {
        let can_be_null = match &q.kind {
            SubqueryKind::Any(test) => !test.t.not_null,
            SubqueryKind::Member { of, values } => of.iter().chain(values).any(|e| !e.t.not_null),
            _ => false,
        };
        if missing && can_be_null {
            return None;
        }
        let Apart {
            mut block,
            kind,
            mut outer,
        } = self.apart(q)?;
        if let (SubqueryKind::Exists, Some(l)) = (&kind, &block.limit) {
            let some = l.value().is_some_and(|v| v.is_integer() && v.n != 0);
            if some && block.offset.is_none() {
                block.limit = None;
            }
        }
        if block.limit.is_some() {
            return None;
        }
        block.order.clear();
        let on = split(&mut block, &outer)?;
        let tests = match kind {
            SubqueryKind::Any(test) => match test.node {
                Node::And(l) => l,
                _ => vec![test],
            },
            SubqueryKind::Member { of, values } => {
                // What is compared belongs to the query around it, like the values in `outer`.
                let pairs = (0..).zip(of.into_iter().zip(values));
                let pair = |(i, (e, value)): (u32, (Expr, Expr))| {
                    let param = u32::MAX - i;
                    let (t, node) = (e.t, Node::Param(param));
                    outer.push(Outer { e, param });
                    let held = Expr {
                        t,
                        node,
                        deps: OUTER,
                        origin: Origin::Computed,
                    };
                    equal(held, value)
                };
                pairs.map(pair).collect()
            }
            _ => vec![],
        };
        // A subquery without any of both runs only once.
        if on.is_empty() && tests.is_empty()
            || (block.grouped || !block.windows.is_empty()) && !on.is_empty()
        {
            return None;
        }
        let mut conditions = Conditions {
            on,
            tests,
            to: to as u32,
        };
        let mut source = match whole_table(&mut block) {
            Some(s) => {
                conditions.of_table(&mut block)?;
                s
            }
            None => {
                conditions.of_query(&mut block);
                derived(block)
            }
        };
        source.on = conditions.finish(&outer);
        Some(source)
    }

    /// Makes a source with the values of a subquery for all rows, if that works.
    fn join_value(&mut self, b: &mut Block, n: u32) -> bool {
        let to = b.sources.len() as u32;
        let made = self.joined_value(&b.subqueries[n as usize], to);
        let works = made.is_some();
        if let Some((s, value)) = made {
            add_answer(b, n, s, value, true);
        }
        works
    }

    /// The source with the values of a subquery for all rows, and the value for one.
    fn joined_value(&mut self, q: &Subquery, to: u32) -> Option<(Source, Expr)> {
        if q.block.outer.is_empty() {
            return None;
        }
        let Apart {
            mut block, outer, ..
        } = self.apart(q)?;
        let b = &mut block;
        if b.limit.is_some()
            || !b.windows.is_empty()
            || b.distinct
            || !b.group.is_empty()
            || !b.having.is_empty()
        {
            return None;
        }
        b.order.clear();
        let on = split(b, &outer)?;
        let value = b.out[0].e.clone();
        let t = value.t.nullable();
        let mut conditions = Conditions {
            on,
            tests: vec![],
            to,
        };
        let (mut source, value) = if b.grouped {
            self.group_by(b, &mut conditions)?;
            let value = self.or_empty(b, value, to)?;
            (derived(block), value)
        } else {
            let s = whole_table(b)?;
            let c = value.column()?.clone();
            conditions.of_table(b)?;
            if !s.determines(&self.fixed_columns(&conditions.on), &mut |_| true) {
                return None; // there can be several rows
            }
            let mut at = column(to, c.column, t);
            if let Node::Column(at) = &mut at.node {
                at.local = c.local;
            }
            (s, at)
        };
        source.left = true;
        source.on = conditions.finish(&outer);
        Some((source, value))
    }

    /// Groups a query by what its conditions compare with values of the query around it.
    fn group_by(&self, b: &mut Block, conditions: &mut Conditions) -> Option<()> {
        if conditions.on.is_empty() {
            return None;
        }
        for e in &mut conditions.on {
            let Node::Compare(c) = &mut e.node else {
                return None;
            };
            let [l, r] = &mut c.sides;
            let inner = |e: &Expr| e.deps & SOURCES != 0 && e.deps & OUTER == 0;
            let (own, other) = match (inner(l), inner(r)) {
                (true, _) if r.deps & SOURCES == 0 => (l, r),
                (_, true) if l.deps & SOURCES == 0 => (r, l),
                _ => return None,
            };
            let exact = own.t.kind == other.t.kind && own.t.scale == other.t.scale;
            if c.op != Cmp::Eq || c.null_safe || !exact || keys(self, own, other).is_none() {
                return None;
            }
            let at = column(conditions.to, b.out.len() as u32, own.t);
            let own = std::mem::replace(own, at);
            b.group.push(own.clone());
            b.out.push(output(own));
        }
        Some(())
    }

    /// The value of a grouped query, which is column 0 of source `to`, or what it has without
    /// rows if there is no group. Column 1 is never NULL.
    fn or_empty(&self, b: &Block, mut value: Expr, to: u32) -> Option<Expr> {
        if value.deps & (SOURCES | PER_ROW | SUBQUERY | SESSION) != 0 {
            return None;
        }
        let t = value.t.nullable();
        let found = column(to, 0, t);
        let is_count = |n: u32| matches!(b.aggregates[n as usize].kind, AggregateKind::Count);
        if matches!(value.node, Node::Aggregate(n) if !is_count(n)) {
            return Some(found);
        }
        value.change(&mut |e| {
            if let Node::Aggregate(n) = e.node {
                let v = if is_count(n) {
                    Value::int(0)
                } else {
                    Value::NULL
                };
                e.node = Node::Const(v.to_owned());
                e.deps = 0;
            }
        });
        value.renew(&[]);
        let arm = Arm {
            when: self.is_null(column(to, 1, b.out[1].e.t.nullable()), false),
            then: Some(value),
        };
        Some(self.case(vec![arm], found, t))
    }

    /// The columns that have one value because of these conditions.
    fn fixed_columns(&self, on: &[Expr]) -> HashSet<u32> {
        let mut fixed = HashSet::new();
        for e in on {
            let Node::Compare(c) = &e.node else { continue };
            for [l, r] in [[0, 1], [1, 0]] {
                let (own, other) = (&c.sides[l], &c.sides[r]);
                if let Some(x) = own.column()
                    && c.op == Cmp::Eq
                    && other.deps & SOURCES == 0
                    && keys(self, own, other).is_some()
                {
                    fixed.insert(x.column);
                }
            }
        }
        fixed
    }

    /// Nothing if it cannot run anywhere else.
    fn apart(&mut self, q: &Subquery) -> Option<Apart> {
        if reads_recent(&q.block) {
            return None;
        }
        let Subquery {
            mut block, kind, ..
        } = q.clone();
        let outer = std::mem::take(&mut block.outer);
        deep(|| self.rewrite_all(&mut block, &mut [], false));
        Some(Apart { block, kind, outer })
    }
}

/// The conditions of a subquery on their way to the query around it.
struct Conditions {
    /// Those that were in the subquery.
    on: Vec<Expr>,
    /// Those on its result.
    tests: Vec<Expr>,
    /// The number of its source.
    to: u32,
}

impl Conditions {
    /// The source is the only table of the subquery, whose conditions all come along.
    fn of_table(&mut self, b: &mut Block) -> Option<()> {
        self.on.append(&mut b.conditions);
        for t in &mut self.tests {
            t.change(&mut |e| {
                if let Some(c) = e.column().filter(|c| c.source == RESULT) {
                    *e = b.out[c.column as usize].e.clone();
                }
            });
            t.renew(&[]);
        }
        self.on.append(&mut self.tests);
        for e in &mut self.on {
            e.change(&mut |e| {
                if let Node::Column(c) = &mut e.node {
                    c.source = self.to;
                }
            });
            e.renew(&[]);
        }
        self.on.iter().all(is_plain).then_some(())
    }

    /// The source is the whole subquery, which has to return what the conditions read.
    fn of_query(&mut self, b: &mut Block) {
        if self.tests.is_empty() {
            b.out.clear();
        }
        let first = b.out.len();
        for e in &mut self.on {
            e.change(&mut |e| {
                if e.column().is_none() {
                    return;
                }
                let has = b.out[first..].iter().position(|o| place(&o.e) == place(e));
                let at = has.map_or(b.out.len(), |i| first + i);
                let t = e.t;
                if at == b.out.len() {
                    b.out.push(output(e.clone()));
                }
                *e = column(self.to, at as u32, t);
            });
        }
        for t in &mut self.tests {
            t.change(&mut |e| {
                if let Some(c) = e.column().filter(|c| c.source == RESULT) {
                    *e = column(self.to, c.column, e.t);
                }
            });
        }
        self.on.append(&mut self.tests);
    }

    /// Puts the values of the query around it in.
    fn finish(mut self, outer: &[Outer]) -> Vec<Expr> {
        for e in &mut self.on {
            e.change(&mut |e| {
                if let Some(o) = of_outer(e, outer) {
                    *e = o.e.clone();
                }
            });
            e.renew(&[]);
        }
        self.on
    }
}

/// A column, unless it is one of a result.
fn place(e: &Expr) -> Option<(u32, u32)> {
    e.column().map(|c| (c.source, c.column))
}

fn column(source: u32, column: u32, t: Type) -> Expr {
    Expr {
        t,
        node: Node::Column(Column {
            source,
            column,
            name: "".into(),
            local: false,
        }),
        deps: 1 << source,
        origin: Origin::Computed,
    }
}

fn equal(l: Expr, r: Expr) -> Expr {
    Expr {
        t: Type::TRUTH.nullable(),
        deps: l.deps | r.deps,
        origin: Origin::Computed,
        node: Node::Compare(Box::new(Compare {
            op: Cmp::Eq,
            null_safe: false,
            sides: [l, r],
        })),
    }
}

fn output(e: Expr) -> Output {
    Output {
        e,
        name: "".into(),
        loose: vec![],
        aggregates: false,
        windowed: false,
        text: String::new(),
    }
}

/// The value of a subquery.
fn answer(b: &Block, n: u32) -> Expr {
    let q = &b.subqueries[n as usize];
    let t = match q.kind {
        SubqueryKind::Value => q.block.out[0].e.t,
        _ => Type::TRUTH,
    };
    Expr {
        t: t.nullable(),
        node: Node::Subquery(n),
        deps: q.deps,
        origin: Origin::Computed,
    }
}

/// Adds the source that `value` gets the value of a subquery from. `once` tells whether it has that
/// for all rows.
fn add_answer(b: &mut Block, n: u32, mut s: Source, value: Expr, once: bool) {
    s.stands = Some(Stands {
        each: Some(answer(b, n)),
        once,
        role: Role::Value(n, value),
    });
    s.plain = true;
    b.subqueries[n as usize].deps = 1 << b.sources.len();
    b.sources.push(s);
}

/// Whether another subquery needs the value of this one.
fn reads(b: &Block, n: u32) -> bool {
    let mut found = false;
    let find = |e: &Expr| e.walk(&mut |e| found |= matches!(e.node, Node::Subquery(m) if m == n));
    b.subqueries
        .iter()
        .flat_map(Subquery::inputs)
        .for_each(find);
    found
}

/// A source without rows, for a subquery that only runs for each row.
fn nothing() -> Source {
    Source::new("", "", What::Rows(vec![]), vec![])
}

fn derived(block: Block) -> Source {
    let columns = block.out.iter().map(|o| SourceColumn::new("", o.e.t));
    let columns = columns.collect();
    Source::new("", "", What::Derived(vec![block.into()]), columns)
}

fn of_outer<'o>(e: &Expr, outer: &'o [Outer]) -> Option<&'o Outer> {
    match e.node {
        Node::Param(p) => outer.iter().find(|o| o.param == p),
        _ => None,
    }
}

/// Whether a condition compares nothing but this column, in a way that holds for equal values.
fn is_about(e: &Expr, c: &Expr) -> bool {
    match &e.node {
        Node::Compare(x) => {
            let [l, r] = &x.sides;
            let is = |e: &Expr, other: &Expr| place(e) == place(c) && other.deps & SOURCES == 0;
            is(l, r) || is(r, l)
        }
        Node::Or(l) => l.iter().all(|e| is_about(e, c)),
        _ => false,
    }
}

/// Collects the subqueries in a value. The result is false if it may not need all of them.
fn values(e: &Expr, list: &mut Vec<u32>) -> bool {
    match &e.node {
        Node::Subquery(n) => list.push(*n),
        Node::And(_) | Node::Or(_) | Node::Case(..) => return e.deps & SUBQUERY == 0,
        _ => {}
    }
    let mut all = true;
    e.children(&mut |e| all &= deep(|| values(e, list)));
    all
}

/// Whether a query reads what came last of a recursive one.
fn reads_recent(b: &Block) -> bool {
    b.sources.iter().any(|s| match &s.what {
        What::Recent(_) => true,
        What::Derived(parts) => parts.iter().any(|p| deep(|| reads_recent(&p.block))),
        _ => false,
    })
}

/// Takes the conditions with values of the query around a subquery out of it. Nothing if it needs
/// these values for something else.
fn split(b: &mut Block, outer: &[Outer]) -> Option<Vec<Expr>> {
    let needs = |e: &Expr| {
        let mut found = false;
        e.walk(&mut |e| found |= of_outer(e, outer).is_some());
        found
    };
    b.implied.retain(|e| !needs(e));
    let (on, rest): (Vec<_>, _) = std::mem::take(&mut b.conditions)
        .into_iter()
        .partition(&needs);
    b.conditions = rest;
    (on.iter().all(is_plain) && !mentions(b, &needs)).then_some(on)
}

/// Whether something in a query fulfils a condition.
pub fn mentions(b: &Block, is: &dyn Fn(&Expr) -> bool) -> bool {
    let mut found = false;
    b.before_groups(&mut |e| found |= is(e));
    b.after_groups(&mut |e| found |= is(e));
    b.implied.iter().for_each(|e| found |= is(e));
    found
        || b.sources.iter().any(|s| match &s.what {
            What::Derived(parts) | What::Recursive(Recursion { parts, .. }) => {
                parts.iter().any(|p| deep(|| mentions(&p.block, is)))
            }
            _ => false,
        })
        || b.subqueries
            .iter()
            .any(|q| q.block.outer.iter().any(|o| is(&o.e)) || deep(|| mentions(&q.block, is)))
}

/// The table of a query that has nothing else but conditions.
fn whole_table(b: &mut Block) -> Option<Source> {
    let [s] = &b.sources[..] else { return None };
    let simple = s.table().is_some() && s.stands.is_none() && !s.left;
    let plain = b.conditions.iter().all(is_plain) && b.out.iter().all(|o| is_plain(&o.e));
    (simple && plain && !b.grouped && !b.distinct && !b.locking && b.windows.is_empty())
        .then(|| b.sources.remove(0))
}

/// Makes inner joins of outer ones if a condition rejects rows that were not found.
fn inner_joins(b: &mut Block) {
    while b.sources.iter().any(|s| s.left) {
        let mut found = HashSet::new();
        b.conditions.iter().for_each(|c| rejected(c, &mut found));
        let is = |(i, s): (usize, &Source)| s.left && found.iter().any(|c| c.0 as usize == i);
        let Some(i) = b.sources.iter().enumerate().position(is) else {
            return;
        };
        b.sources[i].left = false;
        let on = std::mem::take(&mut b.sources[i].on);
        b.conditions.extend(on);
    }
}

/// Finds outer joins of which only the rows without a match are wanted.
fn missing(b: &mut Block) {
    for i in 0..b.sources.len() {
        let s = &b.sources[i];
        if !s.left || b.locking {
            continue;
        }
        let tells = |e: &Expr| match &e.node {
            Node::IsNull(e, false) => e
                .column()
                .is_some_and(|c| c.source as usize == i && s.columns[c.column as usize].t.not_null),
            _ => false,
        };
        let Some(at) = b.conditions.iter().position(tells) else {
            continue;
        };
        b.conditions.remove(at);
        let on = std::mem::take(&mut b.sources[i].on);
        b.change(&mut |e| {
            if e.column().is_some_and(|c| c.source as usize == i) {
                (e.node, e.deps) = (Node::Const(Value::NULL.to_owned()), 0);
            }
        });
        let s = &mut b.sources[i];
        (s.left, s.on) = (false, on);
        s.stands = Some(Stands {
            each: None,
            once: true,
            role: Role::Missing,
        });
    }
}

/// Brings the sources of simple queries in FROM into the query.
fn merge(b: &mut Block, more: &mut [&mut Expr]) {
    let mut i = 0;
    while i < b.sources.len() {
        match is_simple(b, i) {
            true => drop(take_in(b, i, more)),
            false => i += 1,
        }
    }
}

/// Puts the tables of a query in FROM in its place. Its first source gets its number, and the
/// others come last. Returns the fields that the query had, as expressions about them.
pub fn take_in(b: &mut Block, i: usize, more: &mut [&mut Expr]) -> Vec<Output> {
    let What::Derived(parts) = &mut b.sources[i].what else {
        return vec![];
    };
    let mut d = parts.remove(0).block;
    let (sources, subqueries) = (b.sources.len() as u32, b.subqueries.len() as u32);
    let to = |n: u32| if n == 0 { i as u32 } else { sources + n - 1 };
    d.change(&mut |e| {
        if let Node::Column(c) = &mut e.node {
            c.source = to(c.source);
        }
    });
    d.each(&mut |e| {
        e.change(&mut |e| {
            if let Node::Subquery(n) = &mut e.node {
                *n += subqueries;
            }
        });
    });
    let mut put = |e: &mut Expr| {
        if let Some(c) = e.column().filter(|c| c.source as usize == i) {
            let of = &d.out[c.column as usize].e;
            (e.node, e.deps, e.origin) = (of.node.clone(), of.deps, Origin::Computed);
        }
    };
    b.change(&mut put);
    for e in more.iter_mut() {
        e.change(&mut put);
        let deps: Vec<_> = b.subqueries.iter().map(|q| q.deps).collect();
        e.renew(&deps);
    }
    let bare = !b.grouped
        && !b.distinct
        && b.order.is_empty()
        && b.windows.is_empty()
        && b.sources.len() == 1;
    if bare && !b.out.iter().any(|o| o.aggregates) {
        b.order = d.order;
    }
    for s in &mut d.sources {
        s.plain |= b.locking && !d.locking;
    }
    let mut rest = d.sources.into_iter();
    if let Some(mut first) = rest.next() {
        let old = &mut b.sources[i];
        if old.left {
            first.left = true;
            first.on = std::mem::take(&mut old.on);
            first.on.append(&mut d.conditions);
        }
        *old = first;
    }
    b.sources.extend(rest);
    b.conditions.append(&mut d.conditions);
    b.subqueries.append(&mut d.subqueries);
    b.deep |= d.deep;
    d.out
}

/// Whether the definition of a view says that its rows are stored first.
pub fn is_stored(t: &Arc<Table>) -> bool {
    let algorithm = t.def.view.as_ref().map(|v| &v.algorithm);
    algorithm.is_some_and(|a| a.eq_ignore_ascii_case("temptable"))
}

/// Whether a source is a query that the one around it can take in.
fn is_simple(b: &Block, i: usize) -> bool {
    let s = &b.sources[i];
    let What::Derived(parts) = &s.what else {
        return false;
    };
    let [Part { block: d, .. }] = &parts[..] else {
        return false;
    };
    let simple = |o: &Output| is_plain(&o.e) && o.e.deps & SESSION == 0;
    !d.grouped
        && d.windows.is_empty()
        && !d.counted
        && !reads_recent(d)
        && !d.distinct
        && (!d.locking || b.locking && s.view.is_some())
        && !s.view.as_ref().is_some_and(is_stored)
        && !d.straight
        && !b.straight
        && d.limit.is_none()
        && d.having.is_empty()
        && d.outer.is_empty()
        && !d.sources.is_empty()
        && d.out.iter().all(simple)
        && b.sources.len() + d.sources.len() <= MOST_MERGED
        && (!s.left || d.sources.len() == 1 && d.out.iter().all(|o| o.e.column().is_some()))
}

/// Moves conditions on a query in FROM into it.
fn push_down(b: &mut Block, i: usize, inward: bool) {
    let s = &mut b.sources[i];
    let What::Derived(parts) = &mut s.what else {
        return;
    };
    let with = s.with.as_mut().filter(|w| w.readers.get() > 1);
    let whole = with.as_ref().map(|_| parts.clone());
    let is_own =
        |e: &Expr| is_plain(e) && e.deps & SOURCES == 1 << i && (inward || e.deps & OUTER == 0);
    let (mut gone, mut some) = (vec![], false);
    let mut push = |e: &Expr| {
        let mut all = is_own(e);
        for p in parts.iter_mut().filter(|_| is_own(e)) {
            match moved(&p.block, e) {
                Some(e) => {
                    p.block.conditions.push(e);
                    some = true;
                }
                None => all = false,
            }
        }
        if all {
            gone.push(e.clone());
        }
        all
    };
    if s.left || s.stands.is_some() {
        s.on.retain(|e| !push(e));
    } else {
        b.conditions.retain(|e| !push(e));
        b.implied.retain(|e| !push(e));
    }
    if let (Some(w), Some(whole), true) = (with, whole, some) {
        (w.whole, w.moved) = (whole, gone);
    }
}

/// A condition on the result of a query as one on its rows.
fn moved(b: &Block, e: &Expr) -> Option<Expr> {
    if b.limit.is_some() || b.sources.is_empty() || b.grouped && b.group.is_empty() {
        return None;
    }
    let (mut e, mut fits) = (e.clone(), true);
    e.change(&mut |e| {
        let Some(c) = e.column() else { return };
        let of = &b.out[c.column as usize].e;
        let same = (of.t.kind, of.t.collation, of.t.scale) == (e.t.kind, e.t.collation, e.t.scale);
        let whole = (!b.grouped || b.group.iter().any(|g| is_same(g, of)))
            && (b.windows.iter()).all(|w| w.partition.iter().any(|p| is_same(p, of)));
        fits &= same && whole && is_plain(of) && of.deps & SESSION == 0;
        (e.node, e.deps) = (of.node.clone(), of.deps);
    });
    e.renew(&[]);
    fits.then_some(e)
}
