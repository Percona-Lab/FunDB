//! Estimates of how many rows conditions leave.
//!
//! They come from the sample of a table that the store takes: a condition on one table is computed
//! for the rows of the sample, so that conditions which depend on each other are estimated right.
//! Conditions with parameters are estimated for the values of the present execution. A `Test` tells
//! whether those of another one lead to about as many rows; if not, the statement gets a plan of
//! its own for them.

use crate::convert::{Fit, fit};
use crate::emit::Layout;
use crate::expr::{AGGREGATE, Expr, Node, OUTER, PER_ROW, SESSION, SOURCES, SUBQUERY};
use crate::front::Front;
use crate::plan::Before;
use fundb_engine::{Cmp, Context, Operand, Program};
use fundb_store::keys::Bound;
use fundb_store::statistics::Ends;
use fundb_store::table::Table;
use fundb_store::{Arena, Database, OwnedValue, Statistics, Value};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

/// The rows of a table about which nothing is known.
const ROWS: f64 = 1000.0;
/// So many rows of a sample for which a condition holds tell about all rows.
const ENOUGH: u32 = 4;

/// What is known besides the statement when a plan is made.
pub struct Known<'a> {
    /// Without it nothing is known.
    db: Option<&'a Database>,
    front: &'a Front,
    params: RefCell<Vec<OwnedValue>>,
    /// The values of which parameters there are: of the first ones, and of those that are computed
    /// from them.
    given: usize,
    computed: RefCell<Vec<u32>>,
    found: RefCell<Vec<Found>>,
    tests: RefCell<Vec<Test>>,
    /// The share of rows for all conditions that have a test, instead of their own.
    assumed: Cell<Option<f64>>,
}

/// A table, and its statistics if there are any.
type Found = (Arc<Table>, Option<Arc<Statistics>>);

/// Something whose parameters decide how many rows there are.
pub enum Test {
    /// A condition on a column.
    Column {
        statistics: Weak<Statistics>,
        table: Arc<Table>,
        column: usize,
        of: Of,
    },
    /// The number of rows of a LIMIT.
    Number(u32),
}

pub enum Of {
    /// It is one of these.
    Equal(Vec<Given>),
    Between(Vec<To>),
}

/// A limit.
type To = (Cmp, Given);

#[derive(Clone)]
pub enum Given {
    Param(u32),
    Const(OwnedValue),
}

/// What is known of the rows of a table for some conditions on it.
#[derive(Default)]
pub struct Facts {
    pub rows: f64,
    pub statistics: Option<Arc<Statistics>>,
    /// For each condition the share of the rows, and for which of the sample it holds.
    pub shares: BTreeMap<usize, (f64, Option<Vec<bool>>)>,
}

impl Given {
    fn of(e: &Expr, has: &dyn Fn(u32) -> bool) -> Option<Given> {
        match &e.node {
            Node::Const(v) => Some(Given::Const(v.clone())),
            Node::Param(n) if e.deps == 0 && has(*n) => Some(Given::Param(*n)),
            _ => None,
        }
    }

    fn value<'v>(&'v self, params: &'v [OwnedValue]) -> Value<'v> {
        match self {
            Given::Const(v) => v.get(),
            Given::Param(n) => params.get(*n as usize).map_or(Value::NULL, OwnedValue::get),
        }
    }
}

impl Of {
    /// What a condition on a column says, if it is of a simple kind.
    fn new(e: &Expr, n: u32, has: &dyn Fn(u32) -> bool) -> Option<(usize, Of)> {
        let own = |e: &Expr| {
            e.column()
                .filter(|c| c.source == n)
                .map(|c| c.column as usize)
        };
        match &e.node {
            Node::Compare(c) if !c.null_safe && c.op != Cmp::Ne => {
                let [l, r] = &c.sides;
                let (column, op, other) = match (own(l), own(r)) {
                    (Some(column), _) => (column, c.op, r),
                    (_, Some(column)) => (column, c.op.turned(), l),
                    _ => return None,
                };
                let v = Given::of(other, has)?;
                Some((
                    column,
                    match op {
                        Cmp::Eq => Of::Equal(vec![v]),
                        op => Of::Between(vec![(op, v)]),
                    },
                ))
            }
            Node::Or(list) => {
                let (mut all, mut of) = (vec![], None);
                for e in list {
                    let (column, Of::Equal(v)) = Of::new(e, n, has)? else {
                        return None;
                    };
                    if of.is_some_and(|o| o != column) {
                        return None;
                    }
                    of = Some(column);
                    all.extend(v);
                }
                Some((of?, Of::Equal(all)))
            }
            _ => None,
        }
    }

    fn has_params(&self) -> bool {
        let is_param = |g: &Given| matches!(g, Given::Param(_));
        match self {
            Of::Equal(l) => l.iter().any(is_param),
            Of::Between(l) => l.iter().any(|(_, g)| is_param(g)),
        }
    }

    /// The share of the rows for which it holds.
    fn share(&self, s: &Statistics, t: &Table, c: usize, params: &[OwnedValue]) -> f64 {
        let (column, arena) = (&t.def.columns[c], Arena::new(1 << 16));
        match self {
            Of::Equal(list) => {
                let one = |g: &Given| match fit(column, &g.value(params), &arena) {
                    _ if g.value(params).is_null() => 0.0,
                    Fit::Value(v, Ordering::Equal) => s.equal(c, &v),
                    Fit::Unknown => 1.0 / s.distinct(t, &[c]),
                    _ => 0.0,
                };
                list.iter().map(one).sum::<f64>().min(1.0)
            }
            Of::Between(list) => {
                let (mut low, mut high, mut all) = (None, None, 1.0);
                for (op, g) in list {
                    let v = g.value(params);
                    if v.is_null() {
                        return 0.0;
                    }
                    let up = matches!(op, Cmp::Lt | Cmp::Le);
                    let bound = match fit(column, &v, &arena) {
                        Fit::Value(v, Ordering::Equal) => {
                            Bound::new(v, matches!(op, Cmp::Le | Cmp::Ge))
                        }
                        Fit::Value(v, side) => Bound::new(v, side.is_lt() == up),
                        Fit::Beyond(side) if side.is_lt() == up => continue,
                        Fit::Beyond(_) => return 0.0,
                        Fit::Unknown => {
                            all /= 3.0;
                            continue;
                        }
                    };
                    // Of several limits on one side, the first counts.
                    let at = if up { &mut high } else { &mut low };
                    at.get_or_insert(bound);
                }
                all * s.between(c, low.as_ref(), high.as_ref())
            }
        }
    }
}

impl Test {
    /// Whether it reads a parameter that is none of the first `given` ones.
    pub fn is_computed(&self, given: usize) -> bool {
        let of = |g: &Given| matches!(g, Given::Param(p) if *p as usize >= given);
        match self {
            Test::Column {
                of: Of::Equal(l), ..
            } => l.iter().any(of),
            Test::Column {
                of: Of::Between(l), ..
            } => l.iter().any(|(_, g)| of(g)),
            Test::Number(n) => *n as usize >= given,
        }
    }

    /// Values for which this is the same have about as many rows: the number differs by less than
    /// a factor of four.
    pub fn bucket(&self, params: &[OwnedValue]) -> u8 {
        let rows = match self {
            Test::Column {
                statistics: s,
                table,
                column,
                of,
            } => (s.upgrade()).map_or(0.0, |s| of.share(&s, table, *column, params) * s.rows),
            Test::Number(n) => params.get(*n as usize).map_or(0.0, |v| v.get().as_float()),
        };
        (rows.max(1.0).log2() / 2.0).round() as u8
    }
}

/// A guess at the share of the rows for which a condition holds.
pub fn guess(e: &Expr) -> f64 {
    match &e.node {
        Node::Compare(c) => match c.op {
            Cmp::Eq => 0.1,
            Cmp::Ne => 0.9,
            _ => 1.0 / 3.0,
        },
        Node::IsNull(_, true) => 0.9,
        Node::IsNull(_, false) => 0.1,
        Node::Or(l) => l.iter().map(guess).sum::<f64>().min(0.9),
        Node::And(l) => l.iter().map(guess).product(),
        Node::Not(e) => 1.0 - guess(e),
        Node::Const(v) => (v.n != 0) as u8 as f64,
        _ => 0.5,
    }
}

impl<'a> Known<'a> {
    pub fn new(db: Option<&'a Database>, front: &'a Front, values: &[OwnedValue]) -> Known<'a> {
        Known {
            db,
            front,
            params: RefCell::new(values.to_vec()),
            given: values.len(),
            computed: RefCell::default(),
            found: RefCell::default(),
            tests: RefCell::default(),
            assumed: Cell::new(None),
        }
    }

    /// Whether a condition without columns does not hold. Nobody knows that of one that cannot be
    /// computed.
    pub fn is_false(&self, (program, holds): (&Program, &Operand), width: usize) -> bool {
        let mut cx = Context::new(self.front, self.params.borrow().clone());
        let v = program.once(&mut cx, holds, width);
        v.is_ok_and(|v| v.get().is_null() || v.get().n == 0)
    }

    fn has(&self, param: u32) -> bool {
        (param as usize) < self.given || self.computed.borrow().contains(&param)
    }

    /// Computes the value of a parameter that comes from others, if that works.
    pub fn compute_param(&self, b: &Before) {
        let mut cx = Context::new(self.front, self.params.take());
        if let Ok(v) = cx.quietly(|cx| b.compute(cx)) {
            let at = b.param as usize;
            cx.params
                .resize(cx.params.len().max(at + 1), OwnedValue::default());
            cx.params[at] = v;
            self.computed.borrow_mut().push(b.param);
        }
        self.params.replace(cx.params);
    }

    fn statistics(&self, t: &Arc<Table>) -> Option<Arc<Statistics>> {
        let mut found = self.found.borrow_mut();
        if let Some((_, s)) = found.iter().find(|(o, _)| Arc::ptr_eq(o, t)) {
            return s.clone();
        }
        let s = self.db?.known_statistics(t);
        found.push((t.clone(), s.clone()));
        s
    }

    /// The tables whose statistics were wanted but are not there.
    pub fn missing(&self) -> Vec<Arc<Table>> {
        let found = self.found.borrow();
        let missing = found.iter().filter(|(_, s)| s.is_none());
        missing.map(|(t, _)| t.clone()).collect()
    }

    /// What the plan depends on: statistics, the tests for other values, and the results of these
    /// for the present ones. Plans do not keep the statistics from being replaced.
    pub fn used(self) -> (Vec<Weak<Statistics>>, Vec<Test>, Vec<u8>) {
        let found = self.found.into_inner();
        let found = found.iter().filter_map(|(_, s)| s.as_ref());
        let (params, tests) = (self.params.into_inner(), self.tests.into_inner());
        let buckets = tests.iter().map(|t| t.bucket(&params)).collect();
        (found.map(Arc::downgrade).collect(), tests, buckets)
    }

    /// Finds out what is known of a table for conditions on it, which have numbers.
    pub fn facts(&self, n: u32, t: &Arc<Table>, conditions: &[(usize, &Expr)]) -> Facts {
        let Some(s) = self.statistics(t) else {
            let shares = conditions.iter().map(|(i, e)| (*i, (guess(e), None)));
            return Facts {
                rows: ROWS,
                statistics: None,
                shares: shares.collect(),
            };
        };
        let mut f = Facts {
            rows: s.rows.max(1.0),
            statistics: Some(s.clone()),
            shares: BTreeMap::new(),
        };
        let mut limits: BTreeMap<usize, (Vec<usize>, Vec<To>)> = BTreeMap::new();
        let mut tested = vec![];
        for &(i, e) in conditions {
            let of = Of::new(e, n, &|p| self.has(p));
            let sampled = self.holds(n, e, &s);
            let params = of.as_ref().is_some_and(|(_, of)| of.has_params());
            let share = match (&of, &sampled) {
                (Some((c, of)), _) => of.share(&s, t, *c, &self.params.borrow()),
                (None, Some(all)) if found(all) >= ENOUGH => part(all, s.rows),
                (None, _) => self.by_parts(n, t, e, &s),
            };
            f.shares.insert(i, (share, sampled));
            match of {
                Some((c, Of::Between(l))) => {
                    let (numbers, all) = limits.entry(c).or_default();
                    numbers.push(i);
                    all.extend(l);
                }
                Some((c, of)) if params && s.varies(c) => tested.push((vec![i], c, of)),
                _ => {}
            }
        }
        // Both limits of a range count together.
        for (c, (numbers, l)) in limits {
            let of = Of::Between(l);
            if numbers.len() > 1 {
                let mut share = of.share(&s, t, c, &self.params.borrow());
                for i in &numbers {
                    f.shares.entry(*i).and_modify(|f| f.0 = share);
                    share = 1.0;
                }
            }
            if of.has_params() {
                tested.push((numbers, c, of));
            }
        }
        self.note_tests(&mut f, t, &s, tested);
        f
    }

    fn note_tests(
        &self,
        f: &mut Facts,
        t: &Arc<Table>,
        s: &Arc<Statistics>,
        tested: Vec<(Vec<usize>, usize, Of)>,
    ) {
        let mut tests = self.tests.borrow_mut();
        for (numbers, column, of) in tested {
            if let Some(assumed) = self.assumed.get() {
                for (i, n) in numbers.iter().enumerate() {
                    f.shares
                        .insert(*n, (if i == 0 { assumed } else { 1.0 }, None));
                }
                continue;
            }
            tests.push(Test::Column {
                statistics: Arc::downgrade(s),
                table: t.clone(),
                column,
                of,
            });
        }
    }

    /// How many rows a LIMIT lets through.
    pub fn limit(&self, e: &Expr) -> f64 {
        match &e.node {
            Node::Const(v) => v.get().as_float(),
            Node::Param(n) if self.has(*n) => {
                if let Some(assumed) = self.assumed.get() {
                    return assumed * 1e6;
                }
                self.tests.borrow_mut().push(Test::Number(*n));
                self.params.borrow()[*n as usize].get().as_float()
            }
            _ => 10.0,
        }
    }

    /// For which rows of the sample a condition holds. Nothing if that cannot be computed now.
    fn holds(&self, n: u32, e: &Expr, s: &Statistics) -> Option<Vec<bool>> {
        let mut all = vec![];
        let is_true = |v: &Value| !v.is_null() && v.n != 0;
        self.compute(n, e, s, &mut |v| all.push(is_true(v)))
            .then_some(all)
    }

    /// Computes an expression for the rows of the sample.
    fn compute(&self, n: u32, e: &Expr, s: &Statistics, f: &mut dyn FnMut(&Value)) -> bool {
        let others = SESSION | OUTER | SUBQUERY | AGGREGATE | PER_ROW | SOURCES & !(1 << n);
        let (mut columns, mut known) = (BTreeSet::new(), e.deps & others == 0);
        e.walk(&mut |e| match &e.node {
            Node::Column(c) => _ = columns.insert(c.column),
            Node::Param(p) => known &= self.has(*p),
            _ => {}
        });
        let rows = s.sample.first().map_or(0, Vec::len);
        let mut layout = Layout::default().with(n, &columns);
        let (true, Ok((program, of))) =
            (known && rows > 0 && !columns.is_empty(), layout.program(e))
        else {
            return false;
        };
        let width = layout.width();
        let mut values = vec![Value::NULL; width * rows];
        for (at, &c) in columns.iter().enumerate() {
            for (row, v) in s.sample[c as usize].iter().enumerate() {
                values[row * width + at] = v.get();
            }
        }
        let mut table = fundb_engine::chunk::Table {
            values: &mut values,
            width,
            end: u32::MAX,
            failed: None,
        };
        let arena = Arena::new(16 << 20);
        let selection: Vec<u32> = (0..rows as u32).collect();
        let mut cx = Context::new(self.front, self.params.take());
        let done = cx.quietly(|cx| program.run(cx, &arena, &mut table, &selection));
        let done = done.is_ok() && table.failed.is_none();
        for row in values.chunks(width.max(1)).filter(|_| done) {
            f(&of.value(&cx.params, row));
        }
        self.params.replace(cx.params);
        done
    }

    /// The share for a condition that holds for too few rows of the sample to tell, or that has
    /// values which are not known yet: from what its parts say on their own.
    fn by_parts(&self, n: u32, t: &Table, e: &Expr, s: &Statistics) -> f64 {
        let part_of = |e: &Expr| self.by_parts(n, t, e, s);
        match &e.node {
            Node::Or(l) => 1.0 - l.iter().map(|e| 1.0 - part_of(e)).product::<f64>(),
            Node::And(l) => l.iter().map(part_of).product(),
            Node::Not(e) => 1.0 - part_of(e),
            _ => {
                if let Some((c, of)) = Of::new(e, n, &|p| self.has(p)) {
                    return of.share(s, t, c, &self.params.borrow());
                }
                if let Some(all) = self.holds(n, e, s) {
                    return part(&all, s.rows);
                }
                let Node::Compare(c) = &e.node else {
                    return guess(e);
                };
                let own = |e: &&Expr| e.column().is_some_and(|c| c.source == n);
                match c.sides.iter().find(own).and_then(Expr::column) {
                    Some(own) if c.op == Cmp::Eq => {
                        let own = own.column as usize;
                        (1.0 - s.nulls(own)) / s.distinct(t, &[own])
                    }
                    _ => guess(e),
                }
            }
        }
    }

    /// Calls `f` while all conditions with tests are assumed to hold for this share of the rows.
    pub fn assuming<T>(&self, share: f64, f: impl FnOnce() -> T) -> T {
        let before = self.assumed.replace(Some(share));
        let t = f();
        self.assumed.set(before);
        t
    }

    pub fn has_tests(&self) -> bool {
        !self.tests.borrow().is_empty()
    }

    pub fn drop_tests(&self) {
        self.tests.borrow_mut().clear();
    }

    /// Estimates how many different values some expressions on a source have together.
    pub fn distinct(&self, n: u32, t: &Arc<Table>, of: &[&Expr]) -> f64 {
        let Some(s) = self.statistics(t) else {
            return (ROWS / 10.0).powf(1.0 + (of.len() as f64 - 1.0) / 10.0);
        };
        let columns: Option<Vec<usize>> = of
            .iter()
            .map(|e| e.column().map(|c| c.column as usize))
            .collect();
        if let Some(mut columns) = columns {
            columns.sort_unstable();
            columns.dedup();
            return s.distinct(t, &columns);
        }
        let mut keys = vec![vec![]; s.sample.first().map_or(0, Vec::len)];
        let all = of.iter().all(|e| {
            let mut row = keys.iter_mut();
            self.compute(n, e, &s, &mut |v| {
                if let Some(k) = row.next() {
                    fundb_engine::key::append(k, v);
                }
            })
        });
        if all {
            s.different(keys)
        } else {
            s.rows / 10.0
        }
    }
}

/// For how many rows of the sample something holds.
fn found(sample: &[bool]) -> u32 {
    sample.iter().filter(|b| **b).count() as u32
}

/// The share of all rows for which something holds, with what the sample says.
fn part(sample: &[bool], rows: f64) -> f64 {
    let n = found(sample) as f64;
    let least = if sample.len() as f64 >= rows {
        0.1
    } else {
        0.5
    };
    n.max(least) / sample.len().max(1) as f64
}

impl Facts {
    /// The share of the rows, and of those that all conditions leave, whose value in a column lies
    /// between the ends of another one. If too few rows of the sample are left to tell, these are
    /// taken to be there: people ask for what exists.
    pub fn within(&self, c: usize, other: &Ends) -> Option<(f64, f64)> {
        let s = self.statistics.as_ref()?;
        if self.shares.is_empty() {
            return s.within(c, other, None);
        }
        let mut left = vec![true; s.sample[c].len()];
        for (_, sampled) in self.shares.values() {
            match sampled {
                Some(s) => left.iter_mut().zip(s).for_each(|(a, b)| *a &= b),
                None => left.fill(false),
            }
        }
        let (all, kept) = s.within(c, other, Some(&left))?;
        Some((all, if found(&left) >= ENOUGH { kept } else { 1.0 }))
    }

    /// The share of the rows for which all of some conditions hold.
    pub fn share(&self, conditions: impl Iterator<Item = usize>) -> f64 {
        let (mut all, mut least) = (1.0, 1.0f64);
        let mut together: Option<Vec<bool>> = None;
        let mut others = 1.0;
        for i in conditions {
            let Some((share, sampled)) = self.shares.get(&i) else {
                continue;
            };
            all *= share;
            match sampled {
                Some(s) => {
                    least = least.min(*share);
                    match &mut together {
                        None => together = Some(s.clone()),
                        Some(t) => t.iter_mut().zip(s).for_each(|(a, b)| *a &= b),
                    }
                }
                None => others *= share,
            }
        }
        let Some(t) = together else {
            return all;
        };
        let found = found(&t);
        if found >= ENOUGH {
            return found as f64 / t.len() as f64 * others;
        }
        // Too few rows to rely on: what the conditions say on their own limits it.
        let most = (found as f64 + 0.5) / t.len() as f64;
        least.min(most.max(all / others)) * others
    }
}
