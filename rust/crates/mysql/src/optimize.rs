//! Chooses the order of joins and how each table is read, by cost.
//!
//! Costs are in microseconds of work of a FunDB server and FoundationDB together. What matters
//! most is that a row found through an index is a request of its own, which costs as much as
//! scanning a dozen rows.
//!
//! The search goes from sets of sources to larger ones. For each set it keeps the best way, and
//! the best of those whose rows come in an order that saves sorting. Each source is either looked
//! up for the rows before it or read once into a hash table.

use crate::compare::keys;
use crate::estimate::{Facts, Known};
use crate::expr::{AGGREGATE, Build, Deps, Expr, Node, PER_ROW, SOURCES, SUBQUERY};
use crate::path::{Equal, Path, key_columns, paths};
use crate::query::{Block, What};
use fundb_engine::Cmp;
use fundb_store::table::Table;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// What the parts of a plan cost, in microseconds.
#[derive(Clone, Debug)]
pub struct Costs {
    /// A round trip that everything after it waits for.
    pub trip: f64,
    /// One more range that is read beside others.
    pub range: f64,
    /// One more read of a row by its key.
    pub point: f64,
    /// A row that a range read returns, and each byte of it.
    pub row: f64,
    pub byte: f64,
    /// A row that is put into a hash table, and a lookup there.
    pub build: f64,
    pub probe: f64,
    /// Looking at the conditions for a pair of rows.
    pub check: f64,
    /// Sorting a row.
    pub sort: f64,
}

impl Default for Costs {
    fn default() -> Costs {
        Costs {
            trip: 300.0,
            range: 18.0,
            point: 11.0,
            row: 0.3,
            byte: 0.005,
            build: 0.5,
            probe: 0.4,
            check: 0.2,
            sort: 1.0,
        }
    }
}

/// How many sets of sources of one size are followed.
const BEAM: usize = 128;
/// The size of an entry of an index about which nothing is known, and of a row.
const ENTRY: f64 = 60.0;
const ROW: f64 = 150.0;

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
    /// Estimates: the rows that are there after it, and the cost up to there.
    pub rows: f64,
    pub cost: f64,
}

/// How a block is read.
#[derive(Clone, Default)]
pub struct Order<'e> {
    pub choices: Vec<Choice<'e>>,
    /// The rows come in the order of ORDER BY.
    pub sorted: bool,
    /// The rows of each group follow each other.
    pub grouped: bool,
}

/// How many rows a source that is no table has, and what it costs to read them.
pub type Size = (f64, f64);

pub struct Optimizer<'e> {
    pub build: &'e Build,
    pub block: &'e Block,
    /// Of which sources the rows can be missing.
    pub left: Vec<bool>,
    /// The conditions that hold for all rows.
    pub conditions: Vec<&'e Expr>,
    /// The columns that are read of each source.
    pub reads: &'e [BTreeSet<u32>],
    pub known: &'e Known<'e>,
    pub costs: &'e Costs,
    /// For those that are no tables.
    pub sizes: Vec<Size>,
    /// The order that is wanted, with whether it descends.
    pub order: &'e [(Expr, bool)],
    /// Only so many rows are wanted.
    pub limit: Option<&'e Expr>,
    /// The rows are grouped.
    pub grouped: bool,
    /// The number of rows matters.
    pub counted: bool,
    sources: Vec<OnceCell<Rc<About<'e>>>>,
    joins: RefCell<HashMap<(usize, Deps), Rc<Joined<'e>>>>,
}

/// What matters about a source on its own.
struct About<'e> {
    facts: Facts,
    /// The conditions on it, with their numbers. Those of an outer join belong to the source that
    /// may be missing.
    conditions: Vec<(usize, &'e Expr)>,
    /// The sources that these name.
    links: Deps,
    /// The rows that are left after its own conditions.
    kept: f64,
    /// The cheapest way to read it once.
    alone: (Option<Path<'e>>, f64),
}

/// What matters about a source after some others, whatever there is besides.
struct Joined<'e> {
    /// The part of the pairs of rows that belong together.
    share: f64,
    hashed: Vec<&'e Expr>,
    linked: bool,
    /// The ways to look its rows up, with the cost for one row.
    lookups: Vec<(Path<'e>, f64)>,
}

/// The best way to join some sources.
#[derive(Clone)]
struct Way {
    rows: f64,
    /// What has to be done before the first row comes, and what all rows take.
    start: f64,
    flow: f64,
    /// Where its last choice is in the list of all.
    last: usize,
    sorted: bool,
    grouped: bool,
}

/// Whether a condition can be checked where its sources are joined.
pub fn is_plain(e: &Expr) -> bool {
    e.deps & (SUBQUERY | PER_ROW | AGGREGATE) == 0
}

/// The numbers of the conditions of outer joins begin here, with so many for each source.
const ON: usize = 1 << 16;

impl<'e> Optimizer<'e> {
    pub fn new(
        (build, block): (&'e Build, &'e Block),
        left: Vec<bool>,
        conditions: Vec<&'e Expr>,
        reads: &'e [BTreeSet<u32>],
        (known, costs): (&'e Known<'e>, &'e Costs),
        sizes: Vec<Size>,
    ) -> Optimizer<'e> {
        Optimizer {
            build,
            block,
            sources: left.iter().map(|_| OnceCell::new()).collect(),
            left,
            conditions,
            reads,
            known,
            costs,
            sizes,
            order: &block.order,
            limit: None,
            grouped: block.grouped,
            counted: false,
            joins: RefCell::default(),
        }
    }

    pub fn choose(&self) -> Order<'e> {
        let n = self.block.sources.len();
        if n == 1 {
            if let Some(o) = self.obvious() {
                return o;
            }
            let o = self.search();
            // Nobody has to test values that make no difference.
            if self.known.has_tests() && self.is_always(&o) {
                self.known.drop_tests();
            }
            return o;
        }
        self.search()
    }

    /// The only table is read by a key, or there is only one way to read it.
    fn obvious(&self) -> Option<Order<'e>> {
        let What::Table(t) = &self.block.sources[0].what else {
            return None;
        };
        if self.counted {
            return None;
        }
        let conditions = self.about_conditions(0);
        let all = paths(0, t, &conditions, 0);
        let one = all.iter().filter(|p| p.unique && !has_list(p));
        let mut p = match one.max_by_key(|p| p.point) {
            Some(p) => p.clone(),
            None if all.len() == 1 => all[0].clone(),
            None => return None,
        };
        p.uses.clear();
        let (sorted, grouped, reverse) = self.brought(&p, t, 0);
        Some(Order {
            choices: vec![Choice {
                source: 0,
                path: Some(p),
                how: How::First,
                reverse,
                rows: 1.0,
                cost: 0.0,
            }],
            sorted,
            grouped,
        })
    }

    /// Whether the best way is the same for any values of the parameters.
    fn is_always(&self, o: &Order) -> bool {
        let index = |o: &Order| {
            let c = o.choices.first();
            c.and_then(|c| c.path.as_ref())
                .map(|p| (p.index, c.map(|c| c.reverse)))
        };
        [1.0, 1e-3, 0.0].into_iter().all(|share| {
            self.known.assuming(share, || {
                let other = Optimizer {
                    sources: vec![OnceCell::new()],
                    joins: RefCell::default(),
                    left: self.left.clone(),
                    conditions: self.conditions.clone(),
                    sizes: self.sizes.clone(),
                    ..*self
                };
                index(&other.search()) == index(o)
            })
        })
    }

    fn about_conditions(&self, n: usize) -> Vec<(usize, &'e Expr)> {
        if self.left[n] {
            let on = self.block.sources[n].on.iter();
            let on = on.enumerate().map(|(i, e)| (ON * (n + 1) + i, e));
            return on.filter(|(_, e)| is_plain(e)).collect();
        }
        let all = self.conditions.iter().copied().enumerate();
        all.filter(|(_, e)| is_plain(e) && e.deps & (1 << n) != 0)
            .collect()
    }

    fn about(&self, n: usize) -> Rc<About<'e>> {
        let make = || {
            let conditions = self.about_conditions(n);
            let own = |(_, e): &(usize, &Expr)| e.deps & SOURCES & !(1 << n) == 0;
            let only: Vec<_> = conditions.iter().copied().filter(own).collect();
            let links = conditions.iter().fold(0, |d, (_, e)| d | e.deps & SOURCES);
            let What::Table(t) = &self.block.sources[n].what else {
                let (rows, cost) = self.sizes[n];
                let shares = only.iter().map(|(_, e)| crate::estimate::guess(e));
                return Rc::new(About {
                    facts: Facts {
                        rows: rows.max(1.0),
                        ..Facts::default()
                    },
                    links: links & !(1 << n),
                    kept: (rows * shares.product::<f64>()).max(1.0),
                    alone: (None, cost),
                    conditions,
                });
            };
            let facts = self.known.facts(n as u32, t, &only);
            let every = paths(n as u32, t, &only, 0).into_iter();
            let every = every.map(|p| {
                let found = self.found(n, &facts, &p);
                let cost = self.costs.trip + self.read(n, &facts, &p, found);
                (Some(p), cost)
            });
            let alone = every.min_by(|a, b| a.1.total_cmp(&b.1));
            Rc::new(About {
                kept: facts.rows * facts.share(only.iter().map(|(i, _)| *i)),
                alone: alone.unwrap_or((None, 0.0)),
                links: links & !(1 << n),
                facts,
                conditions,
            })
        };
        self.sources[n].get_or_init(make).clone()
    }

    /// The rows that a path finds for one row of the sources before it.
    fn found(&self, n: usize, f: &Facts, p: &Path) -> f64 {
        let What::Table(t) = &self.block.sources[n].what else {
            return f.rows;
        };
        let mut found = f.rows * f.share(p.uses.iter().copied());
        let (columns, one) = key_columns(t, p.index);
        // What comes from other sources is one of the values that there are.
        let is_joined = |e: &Equal| match e {
            Equal::One(e) | Equal::Same(e) => e.deps & SOURCES != 0,
            _ => false,
        };
        let joined = p.equal.iter().filter(|e| is_joined(e)).count();
        if joined > 0 {
            let used = &columns[..p.equal.len()];
            let constant: Vec<usize> = used
                .iter()
                .zip(&p.equal)
                .filter(|(_, e)| !is_joined(e))
                .map(|(c, _)| *c)
                .collect();
            let all = if one.is_some_and(|n| used.len() >= n) {
                f.rows
            } else {
                self.different(t, f, p.index, used)
            };
            let constant = match constant.is_empty() {
                true => 1.0,
                false => self.different(t, f, None, &constant),
            };
            found /= (all / constant).max(1.0);
        }
        if p.unique && !has_list(p) {
            found = found.min(1.0);
        }
        found.max(1.0 / f.rows)
    }

    /// The number of different values of some columns, which can be the first ones of an index.
    fn different(&self, t: &Table, f: &Facts, index: Option<usize>, columns: &[usize]) -> f64 {
        let Some(s) = &f.statistics else {
            // The columns of a key tell rows apart, each about as much as the others.
            let all = key_columns(t, index).0.len().max(1);
            return f.rows.powf((columns.len() as f64 / all as f64).min(1.0));
        };
        let of_index = index.and_then(|i| s.indexes[i].get(columns.len() - 1));
        of_index.copied().unwrap_or_else(|| s.distinct(t, columns))
    }

    /// The cost of reading what a path finds for one row, without waiting.
    fn read(&self, n: usize, f: &Facts, p: &Path, found: f64) -> f64 {
        let What::Table(t) = &self.block.sources[n].what else {
            return 0.0;
        };
        let (c, s) = (self.costs, &f.statistics);
        let row_bytes = s.as_ref().map_or(ROW, |s| s.row_bytes);
        if p.point {
            let values: usize = p
                .equal
                .iter()
                .map(|e| if let Equal::List(l) = e { l.len() } else { 1 })
                .product();
            return c.point * values as f64 + found * row_bytes * c.byte;
        }
        let each = match p.index {
            None => c.row + row_bytes * c.byte,
            Some(i) => {
                let entry = s.as_ref().map_or(ENTRY, |s| s.entry_bytes[i]);
                let shape = &t.parts[0].indexes[i].shape;
                let covers = self.reads[n].iter().all(|c| shape.has(*c as usize));
                let row = if covers {
                    0.0
                } else {
                    c.point + row_bytes * c.byte
                };
                c.row + entry * c.byte + row
            }
        };
        let ranges = p
            .equal
            .iter()
            .map(|e| if let Equal::List(l) = e { l.len() } else { 1 });
        let ranges = ranges.product::<usize>() * p.limits.len().max(1) * t.parts.len();
        c.range * (ranges as f64).min(20_000.0) + found * each
    }

    /// What is known of source `n` after those of `bound` that it has to do with.
    fn joined(&self, n: usize, bound: Deps) -> Rc<Joined<'e>> {
        let a = self.about(n);
        let with = bound & a.links;
        if let Some(j) = self.joins.borrow().get(&(n, with)) {
            return j.clone();
        }
        let fits = |(_, e): &(usize, &Expr)| e.deps & SOURCES & !(with | 1 << n) == 0;
        let here: Vec<_> = a.conditions.iter().copied().filter(fits).collect();
        let linking = here.iter().filter(|(_, e)| e.deps & with != 0);
        let (mut hashed, mut share) = (vec![], 1.0);
        let (mut own, mut others): (Vec<&Expr>, Vec<(u32, &Expr)>) = (vec![], vec![]);
        for (_, e) in linking {
            let Some((mine, other)) = self.sides(e, n) else {
                share *= crate::estimate::guess(e);
                continue;
            };
            hashed.push(*e);
            own.push(mine);
            others.push((other.deps.trailing_zeros(), other));
        }
        if !own.is_empty() {
            let here = self.distinct(n, &own);
            let mut there = 1.0;
            others.sort_by_key(|o| o.0);
            for of in others.chunk_by(|a, b| a.0 == b.0) {
                let of_one: Vec<&Expr> = of.iter().map(|o| o.1).collect();
                there *= self.distinct(of[0].0 as usize, &of_one);
            }
            share /= here.max(there).max(1.0);
        }
        let mut lookups = vec![];
        if let What::Table(t) = &self.block.sources[n].what {
            for p in paths(n as u32, t, &here, with) {
                if p.deps & SOURCES != 0 {
                    let found = self.found(n, &a.facts, &p);
                    let cost = self.read(n, &a.facts, &p, found);
                    lookups.push((p, cost));
                }
            }
        }
        let j = Rc::new(Joined {
            share,
            linked: here.iter().any(|(_, e)| e.deps & with != 0),
            hashed,
            lookups,
        });
        self.joins.borrow_mut().insert((n, with), j.clone());
        j
    }

    /// The sides of a condition that a hash join can use: that of source `n`, and the other.
    fn sides(&self, e: &'e Expr, n: usize) -> Option<(&'e Expr, &'e Expr)> {
        let Node::Compare(c) = &e.node else {
            return None;
        };
        let [l, r] = &c.sides;
        let own = |e: &Expr| e.deps & SOURCES == 1 << n;
        let other = |e: &Expr| e.deps & SOURCES != 0 && e.deps & (1 << n) == 0;
        let (mine, others) = match (own(l) && other(r), other(l) && own(r)) {
            (true, _) => (l, r),
            (_, true) => (r, l),
            _ => return None,
        };
        let fits = c.op == Cmp::Eq && !c.null_safe && keys(self.build, l, r).is_some();
        fits.then_some((mine, others))
    }

    /// How many different values some expressions on a source have together.
    fn distinct(&self, n: usize, of: &[&Expr]) -> f64 {
        match &self.block.sources[n].what {
            What::Table(t) => self.known.distinct(n as u32, t, of),
            _ => self.sizes[n].0.max(1.0),
        }
    }

    /// How many different values some expressions can have together.
    pub fn combinations<'x>(&self, of: impl Iterator<Item = &'x Expr>) -> f64 {
        let (mut by_source, mut all) = (HashMap::<u32, Vec<&Expr>>::new(), 1.0);
        for e in of {
            match e.deps & SOURCES {
                0 => {}
                d if d.is_power_of_two() && is_plain(e) => {
                    by_source.entry(d.trailing_zeros()).or_default().push(e);
                }
                _ => all *= 100.0,
            }
        }
        let each = by_source
            .iter()
            .map(|(n, of)| self.distinct(*n as usize, of));
        all * each.product::<f64>()
    }

    fn search(&self) -> Order<'e> {
        let n = self.block.sources.len();
        let mut all: Vec<(Choice<'e>, usize)> = vec![];
        let mut ways: HashMap<(Deps, bool, bool), Way> = HashMap::new();
        // How many rows there are in the end, to know what a LIMIT saves.
        let mut total = 1.0;
        let mut bound = 0;
        for i in 0..n {
            let share = self.joined(i, bound).share;
            let rows = self.about(i).kept * share;
            total *= if self.left[i] { rows.max(1.0) } else { rows };
            bound |= 1 << i;
        }
        let limit = self.limit.map(|l| self.known.limit(l));
        let wanted = limit.map_or(1.0, |l| (l / total.max(1.0)).min(1.0));
        let cost = |w: &Way| {
            if self.limit.is_some() && w.sorted && !self.grouped && !self.block.distinct {
                w.start + w.flow * wanted
            } else {
                w.start + w.flow
            }
        };
        for first in 0..n {
            if self.left[first] || self.block.straight && first > 0 {
                continue;
            }
            self.first(first, &mut |choice, way| {
                let key = (1 << first, way.sorted, way.grouped);
                if ways.get(&key).is_none_or(|old| cost(&way) < cost(old)) {
                    let last = all.len();
                    all.push((choice, usize::MAX));
                    ways.insert(key, Way { last, ..way });
                }
            });
        }
        for _ in 1..n {
            let mut next: HashMap<(Deps, bool, bool), Way> = HashMap::new();
            let mut before: Vec<_> = ways.into_iter().collect();
            before.sort_by(|a, b| cost(&a.1).total_cmp(&cost(&b.1)).then(a.0.cmp(&b.0)));
            before.truncate(BEAM);
            for ((bound, sorted, grouped), w) in before {
                for i in self.next(bound) {
                    let (choice, way) = self.join(i, bound, &w);
                    let key = (bound | 1 << i, sorted, grouped);
                    if next.get(&key).is_none_or(|old| cost(&way) < cost(old)) {
                        let last = all.len();
                        all.push((choice, w.last));
                        next.insert(key, Way { last, ..way });
                    }
                }
            }
            ways = next;
        }
        let end = |w: &Way| {
            let grouping = self.grouped && !self.block.group.is_empty() && !w.grouped;
            let sorting = !w.sorted && !self.grouped || grouping;
            cost(w)
                + if sorting {
                    w.rows * self.costs.sort
                } else {
                    0.0
                }
        };
        let best = ways
            .into_values()
            .min_by(|a, b| end(a).total_cmp(&end(b)).then(a.last.cmp(&b.last)));
        let Some(best) = best else {
            return Order::default();
        };
        let (mut choices, mut at) = (vec![], best.last);
        while let Some((c, before)) = all.get(at) {
            choices.push(c.clone());
            at = *before;
        }
        choices.reverse();
        Order {
            choices,
            sorted: best.sorted,
            grouped: best.grouped,
        }
    }

    /// The sources that can come after those in `bound`.
    fn next(&self, bound: Deps) -> Vec<usize> {
        let n = self.block.sources.len();
        let ready = |i: &usize| {
            let on = self.block.sources[*i].on.iter();
            let needs = on.fold(0, |d, e| d | e.deps & SOURCES) & !(1 << i);
            bound & (1 << i) == 0 && (!self.left[*i] || needs & !bound == 0)
        };
        let mut next: Vec<usize> = (0..n).filter(ready).collect();
        if self.block.straight {
            next.truncate(1);
        }
        // Sources without a condition that links them come last.
        let linked = |i: &usize| self.joined(*i, bound).linked;
        if next.iter().any(linked) {
            next.retain(linked);
        }
        next
    }

    /// Calls `f` for the ways to begin with a source.
    fn first(&self, n: usize, f: &mut dyn FnMut(Choice<'e>, Way)) {
        let a = self.about(n);
        let choice = |path, reverse, cost| Choice {
            source: n,
            path,
            how: How::First,
            reverse,
            rows: a.kept,
            cost,
        };
        let way = |start, flow, sorted, grouped| Way {
            rows: a.kept,
            start,
            flow,
            last: 0,
            sorted,
            grouped,
        };
        let What::Table(t) = &self.block.sources[n].what else {
            let cost = self.sizes[n].1;
            return f(
                choice(None, false, cost),
                way(cost, 0.0, self.order.is_empty(), false),
            );
        };
        let own = |(_, e): &(usize, &Expr)| e.deps & SOURCES & !(1 << n) == 0;
        let only: Vec<_> = a.conditions.iter().copied().filter(own).collect();
        for p in paths(n as u32, t, &only, 0) {
            let found = self.found(n, &a.facts, &p);
            let cost = self.read(n, &a.facts, &p, found);
            let (sorted, grouped, reverse) = self.brought(&p, t, n as u32);
            let total = self.costs.trip + cost;
            f(
                choice(Some(p), reverse, total),
                way(self.costs.trip, cost, sorted, grouped),
            );
        }
    }

    /// The best way to join a source to those before it.
    fn join(&self, n: usize, bound: Deps, w: &Way) -> (Choice<'e>, Way) {
        let (a, j, c) = (self.about(n), self.joined(n, bound), self.costs);
        let matches = a.kept * j.share;
        let (path, once) = &a.alone;
        let (mut start, mut flow) = (
            once + a.kept * c.build,
            w.rows * (c.probe + matches * c.check),
        );
        if j.hashed.is_empty() {
            flow = w.rows * a.kept * c.check;
        }
        let mut choice = Choice {
            source: n,
            path: path.clone(),
            how: How::Once(j.hashed.clone()),
            reverse: false,
            rows: w.rows
                * if self.left[n] {
                    matches.max(1.0)
                } else {
                    matches
                },
            cost: 0.0,
        };
        for (p, each) in &j.lookups {
            let looked = (c.trip, w.rows * each);
            if looked.0 + looked.1 < start + flow {
                (start, flow) = looked;
                choice.path = Some(p.clone());
                choice.how = How::Lookup;
            }
        }
        let way = Way {
            rows: choice.rows,
            start: w.start + start,
            flow: w.flow + flow,
            ..*w
        };
        choice.cost = way.start + way.flow;
        (choice, way)
    }

    /// Whether the rows of a path come in the wanted order, whether those of a group follow each
    /// other, and whether it has to be read backwards for the first.
    fn brought(&self, p: &Path, t: &Table, n: u32) -> (bool, bool, bool) {
        let fixed = p.fixed(t);
        let group = &self.block.group;
        let columns: Option<BTreeSet<usize>> = group
            .iter()
            .map(|e| e.column().filter(|c| c.source == n))
            .map(|c| c.map(|c| c.column as usize))
            .collect();
        let grouped = self.grouped
            && !group.is_empty()
            && columns.is_some_and(|mut c| {
                c.retain(|c| !fixed.contains(c));
                p.order.len() >= c.len() && p.order[..c.len()].iter().all(|x| c.contains(x))
            });
        let way = direction(self.order, n, p, &fixed);
        let way = way.filter(|_| !self.grouped || grouped);
        (way.is_some(), grouped, way.unwrap_or(false))
    }
}

fn has_list(p: &Path) -> bool {
    p.equal.iter().any(|e| matches!(e, Equal::List(_)))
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
