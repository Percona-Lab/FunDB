//! Chooses the order of joins and how each table is read, by cost.
//!
//! Costs are in microseconds of work of a FunDB server and FoundationDB together, as measured
//! for the Go version on small rows. What matters most is that a row found through an index is a
//! request of its own, which costs as much as scanning a dozen rows.

use crate::compare::keys;
use crate::expr::{AGGREGATE, Build, Deps, Expr, Node, PER_ROW, SOURCES, SUBQUERY};
use crate::path::{Equal, Path, key_columns, paths};
use crate::query::{Block, What};
use fundb_engine::Cmp;
use fundb_store::table::Table;
use std::collections::BTreeSet;
use std::sync::Arc;

/// A round trip that everything after it waits for.
const TRIP: f64 = 300.0;
/// One more range that is read beside others.
const RANGE: f64 = 18.0;
/// One more read of a row by its key.
const POINT: f64 = 11.0;
/// A row that a range read returns.
const ROW: f64 = 0.8;
/// An entry of an index.
const ENTRY: f64 = 1.0;
/// An index instead of the primary key.
const INDEX: f64 = 5.0;
/// A row that is put into a hash table, and a lookup there.
const BUILD: f64 = 0.5;
const PROBE: f64 = 0.4;
/// Looking at the conditions for a pair of rows.
const CHECK: f64 = 0.2;
/// Sorting a row.
const SORT: f64 = 1.0;

/// The rows of a table about which nothing is known.
const ROWS: f64 = 1000.0;
/// How many steps the search may take before it only looks at the best next one.
const STEPS: usize = 4000;

/// How many rows a table has. The store keeps no statistics yet.
pub trait Estimates {
    fn rows(&self, t: &Table) -> f64;
}

/// Knows nothing.
pub struct Unknown;

impl Estimates for Unknown {
    fn rows(&self, _: &Table) -> f64 {
        ROWS
    }
}

/// How the rows of a source are found for those of the sources before it.
#[derive(Clone)]
pub enum How<'e> {
    /// It is the first one.
    First,
    /// Looked up for each row.
    Lookup,
    /// Read once and kept. The sides of these conditions are its keys.
    Once(Vec<&'e Expr>),
}

#[derive(Clone)]
pub struct Choice<'e> {
    pub source: usize,
    /// Nothing for what is no table.
    pub path: Option<Path<'e>>,
    pub how: How<'e>,
    /// The path is read backwards.
    pub reverse: bool,
}

/// How a block is read.
#[derive(Clone)]
pub struct Order<'e> {
    pub choices: Vec<Choice<'e>>,
    /// The rows come in the order of ORDER BY.
    pub sorted: bool,
    /// The rows of each group follow each other.
    pub grouped: bool,
}

pub struct Optimizer<'e> {
    pub build: &'e Build,
    pub block: &'e Block,
    /// Of which sources the rows can be missing.
    pub left: Vec<bool>,
    /// The conditions that hold for all rows.
    pub conditions: Vec<&'e Expr>,
    /// The columns that are read of each source.
    pub reads: &'e [BTreeSet<u32>],
    pub estimates: &'e dyn Estimates,
    /// The order that is wanted, with whether it descends.
    pub order: &'e [(Expr, bool)],
    /// Only the first rows are wanted.
    pub limited: bool,
    /// The rows are grouped.
    pub grouped: bool,
    best: Option<(f64, Vec<Choice<'e>>, bool, bool)>,
    steps: usize,
}

/// Whether a condition can be checked where its sources are joined.
pub fn is_plain(e: &Expr) -> bool {
    e.deps & (SUBQUERY | PER_ROW | AGGREGATE) == 0
}

/// A guess at the part of the rows for which a condition holds.
fn share(e: &Expr) -> f64 {
    match &e.node {
        Node::Compare(c) => match c.op {
            Cmp::Eq => 0.1,
            Cmp::Ne => 0.9,
            _ => 1.0 / 3.0,
        },
        Node::IsNull(_, not) => {
            if *not {
                0.9
            } else {
                0.1
            }
        }
        Node::Or(l) => l.iter().map(share).sum::<f64>().min(0.9),
        Node::And(l) => l.iter().map(share).product(),
        _ => 0.5,
    }
}

impl<'e> Optimizer<'e> {
    pub fn new(
        build: &'e Build,
        block: &'e Block,
        left: Vec<bool>,
        conditions: Vec<&'e Expr>,
        reads: &'e [BTreeSet<u32>],
        estimates: &'e dyn Estimates,
    ) -> Optimizer<'e> {
        Optimizer {
            build,
            block,
            left,
            conditions,
            reads,
            estimates,
            order: &block.order,
            limited: block.limit.is_some(),
            grouped: block.grouped,
            best: None,
            steps: 0,
        }
    }

    pub fn choose(mut self) -> Order<'e> {
        let n = self.block.sources.len();
        for first in 0..n {
            if self.block.straight && first > 0 {
                break;
            }
            if self.left[first] {
                continue;
            }
            for (path, cost, rows) in self.ways(first, 0) {
                let choice = Choice {
                    source: first,
                    path,
                    how: How::First,
                    reverse: false,
                };
                self.extend(vec![choice], 1 << first, cost, rows);
            }
        }
        let (_, choices, sorted, grouped) = self.best.unwrap_or_default();
        Order {
            choices,
            sorted,
            grouped,
        }
    }

    /// The conditions that matter when source `n` comes after those in `bound`.
    pub fn about(&self, n: usize, bound: Deps) -> Vec<&'e Expr> {
        let all = bound | 1 << n;
        let fits = |e: &&Expr| {
            let deps = e.deps & SOURCES;
            is_plain(e) && deps & (1 << n) != 0 && deps & !all == 0
        };
        if self.left[n] {
            let on = self.block.sources[n].on.iter();
            return on.filter(|e| is_plain(e)).collect();
        }
        self.conditions.iter().copied().filter(fits).collect()
    }

    fn rows(&self, n: usize) -> f64 {
        match &self.block.sources[n].what {
            What::Table(t) => self.estimates.rows(t).max(1.0),
            What::Rows(r) => r.len() as f64,
            What::Derived(_) | What::Recursive(_) => ROWS / 10.0,
            What::Recent(_) | What::Row(_) => 1.0,
        }
    }

    /// The rows that a path finds for one row of the sources before it.
    fn found(&self, t: &Arc<Table>, p: &Path, rows: f64) -> f64 {
        let mut found = rows;
        let (columns, one) = key_columns(t, p.index);
        let all = one.unwrap_or(columns.len()).max(1) as i32;
        for e in &p.equal {
            let n = match e {
                Equal::List(l) => l.len() as f64,
                _ => 1.0,
            };
            // The columns of a key tell rows apart, each about as much as the others.
            found *= (n / rows.powf(1.0 / all as f64)).min(1.0);
        }
        if p.equal.is_empty() && !p.limits.is_empty() || p.equal.len() < columns.len() {
            found *= (1.0f64 / 3.0).powi(p.limits.len().min(2) as i32);
        }
        found.max(if p.unique { 1.0 } else { 0.1 })
    }

    fn covers(&self, t: &Table, p: &Path, n: usize) -> bool {
        let (columns, _) = key_columns(t, p.index);
        self.reads[n]
            .iter()
            .all(|c| columns.contains(&(*c as usize)) || t.def.primary_key.contains(&(*c as usize)))
    }

    /// The cost of reading what a path finds for one row, without waiting.
    fn read(&self, t: &Table, p: &Path, n: usize, found: f64) -> f64 {
        if p.point {
            return POINT * found;
        }
        let each = match p.index {
            None => ROW,
            Some(_) if self.covers(t, p, n) => ENTRY,
            Some(_) => ENTRY + POINT,
        };
        let index = if p.index.is_some() { INDEX } else { 0.0 };
        RANGE + index + found * each
    }

    /// The ways to read a source on its own, with their costs and rows.
    fn ways(&self, n: usize, bound: Deps) -> Vec<(Option<Path<'e>>, f64, f64)> {
        let about = self.about(n, bound);
        let rows = self.rows(n);
        let own: f64 = about.iter().map(|e| share(e)).product();
        let What::Table(t) = &self.block.sources[n].what else {
            return vec![(None, rows * ROW, (rows * own).max(1.0))];
        };
        let all = paths(n as u32, t, &about, 0);
        let least = all
            .iter()
            .map(|p| self.found(t, p, rows))
            .fold(rows * own, f64::min);
        let cost = |p: Path<'e>| {
            let found = self.found(t, &p, rows);
            let cost = TRIP + self.read(t, &p, n, found);
            (Some(p), cost, least.min(found))
        };
        all.into_iter().map(cost).collect()
    }

    /// The best way to join a source to those before it, with the cost and the rows after it.
    fn join(&self, n: usize, bound: Deps, before: f64) -> (Choice<'e>, f64, f64) {
        let about = self.about(n, bound);
        let rows = self.rows(n);
        let keyed = |e: &&'e Expr| {
            let Node::Compare(c) = &e.node else {
                return false;
            };
            let [l, r] = [&c.sides[0], &c.sides[1]];
            let own = |e: &Expr| e.deps & SOURCES == 1 << n;
            let other = |e: &Expr| e.deps & SOURCES != 0 && e.deps & (1 << n) == 0;
            let apart = own(l) && other(r) || other(l) && own(r);
            c.op == Cmp::Eq && !c.null_safe && apart && keys(self.build, l, r).is_some()
        };
        let hashed: Vec<&Expr> = about.iter().copied().filter(keyed).collect();
        let (path, once, kept) = self
            .ways(n, bound & !SOURCES)
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((None, 0.0, 1.0));
        let links = about.iter().filter(|e| e.deps & SOURCES & bound != 0);
        let links: f64 = links.map(|e| share(e)).product();
        let mut each = (kept * links).max(0.0);
        let mut cost = once + kept * BUILD;
        cost += if hashed.is_empty() {
            before * kept * CHECK
        } else {
            before * (PROBE + each * CHECK)
        };
        let mut choice = Choice {
            source: n,
            path,
            how: How::Once(hashed),
            reverse: false,
        };
        if let What::Table(t) = &self.block.sources[n].what {
            for p in paths(n as u32, t, &about, bound) {
                if p.deps & SOURCES == 0 {
                    continue;
                }
                let found = self.found(t, &p, rows);
                let looked = TRIP + before * self.read(t, &p, n, found);
                each = each.min(found);
                if looked < cost {
                    cost = looked;
                    choice.path = Some(p);
                    choice.how = How::Lookup;
                }
            }
        }
        if self.left[n] {
            each = each.max(1.0);
        }
        (choice, cost, (before * each).max(0.1))
    }

    fn extend(&mut self, choices: Vec<Choice<'e>>, bound: Deps, cost: f64, rows: f64) {
        let n = self.block.sources.len();
        if choices.len() == n {
            return self.finish(choices, cost, rows);
        }
        if self.best.as_ref().is_some_and(|b| b.0 <= cost) {
            return;
        }
        self.steps += 1;
        let ready = |i: &usize| {
            bound & (1 << i) == 0
                && (!self.left[*i]
                    || self.block.sources[*i]
                        .on
                        .iter()
                        .all(|e| e.deps & SOURCES & !(bound | 1 << i) == 0))
        };
        let mut next: Vec<usize> = (0..n).filter(ready).collect();
        if self.block.straight {
            next.truncate(1);
        }
        // Sources without a condition that links them come last.
        let linked = |i: &usize| {
            self.about(*i, bound)
                .iter()
                .any(|e| e.deps & SOURCES & bound != 0)
        };
        if next.iter().any(linked) {
            next.retain(linked);
        }
        let mut all: Vec<_> = next
            .into_iter()
            .map(|i| self.join(i, bound, rows))
            .collect();
        all.sort_by(|a, b| (a.1 + a.2).total_cmp(&(b.1 + b.2)));
        if self.steps > STEPS {
            all.truncate(1);
        }
        for (choice, more, rows) in all {
            let bound = bound | 1 << choice.source;
            let mut choices = choices.clone();
            choices.push(choice);
            self.extend(choices, bound, cost + more, rows);
        }
    }

    /// Takes sorting and LIMIT into account.
    fn finish(&mut self, mut choices: Vec<Choice<'e>>, mut cost: f64, rows: f64) {
        let b = self.block;
        let mut grouped = false;
        let mut sorted = self.order.is_empty();
        if let Some(c) = choices.first_mut()
            && let (Some(p), What::Table(t)) = (&c.path, &b.sources[c.source].what)
        {
            let fixed = p.fixed(t);
            let n = c.source as u32;
            grouped = !b.group.is_empty() && {
                let columns: Option<Vec<usize>> = b
                    .group
                    .iter()
                    .map(|e| e.column().filter(|c| c.source == n))
                    .map(|c| c.map(|c| c.column as usize))
                    .collect();
                columns.is_some_and(|c| {
                    let c: BTreeSet<usize> = c.into_iter().filter(|c| !fixed.contains(c)).collect();
                    p.order.len() >= c.len() && p.order[..c.len()].iter().all(|x| c.contains(x))
                })
            };
            let way = direction(self.order, n, p, &fixed);
            if let (true, Some(reverse)) = (!self.grouped || grouped, way) {
                sorted = true;
                c.reverse = reverse;
            }
        }
        if !sorted || self.grouped && !b.group.is_empty() && !grouped {
            cost += rows * SORT;
        } else if self.limited && !self.grouped && !b.distinct {
            let wanted = match b.limit.as_ref().and_then(Expr::value) {
                Some(v) => v.n as f64,
                None if b.limit.is_none() => 1.0,
                None => 10.0,
            };
            cost = cost.min(TRIP + (cost - TRIP) * (wanted / rows.max(1.0)).min(1.0));
        }
        if self.best.as_ref().is_none_or(|b| cost < b.0) {
            self.best = Some((cost, choices, sorted, grouped));
        }
    }
}

/// Whether the rows of a path, read forwards or backwards, are in this order. The result tells
/// whether it is backwards.
fn direction(order: &[(Expr, bool)], n: u32, p: &Path, fixed: &[usize]) -> Option<bool> {
    let (mut at, mut way) = (0, None);
    for (e, descends) in order {
        if e.deps == 0 {
            continue;
        }
        let c = e.column().filter(|c| c.source == n)?.column as usize;
        if fixed.contains(&c) || p.order[..at.min(p.order.len())].contains(&c) {
            continue;
        }
        if p.order.get(at) != Some(&c) || way.is_some_and(|w| w != *descends) {
            return None;
        }
        way = Some(*descends);
        at += 1;
    }
    Some(way.unwrap_or(false))
}
