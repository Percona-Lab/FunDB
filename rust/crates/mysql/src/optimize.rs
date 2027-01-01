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
use crate::query::{Block, Role, Size, Stands, SubqueryKind, What};
use fundb_engine::Cmp;
use fundb_store::speed::{self, Speed};
use fundb_store::table::Table;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

/// What the parts of a plan cost, in microseconds.
#[derive(Clone, Debug)]
pub struct Costs {
    /// A round trip that everything after it waits for.
    pub trip: f64,
    /// One more range that is read beside others.
    pub range: f64,
    /// One more read of a row by its key.
    pub point: f64,
    /// A row to which an index leads.
    pub fetch: f64,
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

impl Costs {
    /// What they are on an installation with this speed.
    pub fn of(s: Speed) -> Costs {
        Costs {
            trip: s.trip,
            range: s.range,
            point: s.point,
            fetch: s.fetch,
            row: speed::ROW * s.scan,
            byte: speed::BYTE * s.scan,
            build: 0.5 * s.compute,
            probe: 0.4 * s.compute,
            check: 0.2 * s.compute,
            sort: s.compute,
        }
    }
}

impl Default for Costs {
    /// For as long as nothing was measured.
    fn default() -> Costs {
        Costs::of(Speed {
            trip: 300.0,
            range: 18.0,
            point: 11.0,
            fetch: 22.0,
            scan: 1.0,
            compute: 1.0,
        })
    }
}

/// How many sets of sources of one size are followed.
const BEAM: usize = 128;
/// How many rows a step collects to choose a join by their number.
const MOST_COLLECTED: f64 = 16_384.0;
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
    /// Its rows are made for each row.
    Expand,
    /// It stands for a subquery, and its different values are the first rows.
    Values,
    /// The subquery runs for each row.
    Each,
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
    /// Another way, if the number of rows before it decides which one is faster.
    pub other: Option<Other<'e>>,
}

/// A way to join a source besides the one that was chosen: one of them is `How::Once`, and is the
/// faster one for more than `most` rows.
#[derive(Clone)]
pub struct Other<'e> {
    pub path: Option<Path<'e>>,
    pub how: How<'e>,
    pub most: usize,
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

pub struct Optimizer<'e> {
    pub build: &'e Build,
    pub block: &'e Block,
    /// The conditions of sources that are not simply joined.
    pub on: &'e [Vec<Expr>],
    /// The conditions that hold for all rows.
    pub conditions: Vec<&'e Expr>,
    /// The columns that are read of each source.
    pub reads: &'e [BTreeSet<u32>],
    pub known: &'e Known<'e>,
    pub costs: &'e Costs,
    /// For those that are no tables.
    pub sizes: Vec<Size>,
    /// What one run of the subquery costs for which a source stands.
    pub each: Vec<f64>,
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
    /// Of the rows before it, the part that has one of its rows.
    found: f64,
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
    /// There is one row at most.
    single: bool,
}

/// A way to join a source to the rows before it.
struct Offer<'e> {
    start: f64,
    /// The cost for each row, which only so many rows have at most.
    each: f64,
    most: f64,
    path: Option<Path<'e>>,
    how: How<'e>,
}

impl Default for Offer<'_> {
    fn default() -> Self {
        Offer::new(0.0, 0.0, f64::INFINITY, None, How::Each)
    }
}

impl<'e> Offer<'e> {
    fn new(start: f64, each: f64, most: f64, path: Option<Path<'e>>, how: How<'e>) -> Offer<'e> {
        Offer {
            start,
            each,
            most,
            path,
            how,
        }
    }

    /// Makes this the other way besides the best one, if a number of rows that can be waited for
    /// tells which one is faster.
    fn beside(self, best: &Offer) -> Option<Other<'e>> {
        let (each, once) = match self.how {
            How::Once(_) => (best, &self),
            _ => (&self, best),
        };
        let most = (once.start - each.start) / (each.each - once.each);
        let fits = most >= 1.0 && most < each.most && most <= MOST_COLLECTED;
        (fits && matches!(&once.how, How::Once(keys) if !keys.is_empty())).then_some(Other {
            path: self.path,
            how: self.how,
            most: most as usize,
        })
    }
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
        (conditions, on): (Vec<&'e Expr>, &'e [Vec<Expr>]),
        reads: &'e [BTreeSet<u32>],
        (known, costs): (&'e Known<'e>, &'e Costs),
        (sizes, each): (Vec<Size>, Vec<f64>),
    ) -> Optimizer<'e> {
        Optimizer {
            build,
            block,
            sources: block.sources.iter().map(|_| OnceCell::new()).collect(),
            on,
            conditions,
            reads,
            known,
            costs,
            sizes,
            each,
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
        let all = paths(0, t, &conditions, 0, &self.block.sources[0].hinted);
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
                other: None,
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
                .map(|p| (p.index, p.others.len(), c.map(|c| c.reverse)))
        };
        [1.0, 1e-3, 0.0].into_iter().all(|share| {
            self.known.assuming(share, || {
                let other = Optimizer {
                    sources: vec![OnceCell::new()],
                    joins: RefCell::default(),
                    conditions: self.conditions.clone(),
                    sizes: self.sizes.clone(),
                    each: self.each.clone(),
                    ..*self
                };
                index(&other.search()) == index(o)
            })
        })
    }

    fn stands(&self, n: usize) -> Option<&'e Stands> {
        self.block.sources[n].stands.as_ref()
    }

    /// Whether a source has conditions of its own.
    fn is_apart(&self, n: usize) -> bool {
        self.block.sources[n].left || self.stands(n).is_some()
    }

    fn is_wanted(&self, n: usize) -> bool {
        self.stands(n)
            .is_some_and(|s| s.once && matches!(s.role, Role::Exists))
    }

    fn about_conditions(&self, n: usize) -> Vec<(usize, &'e Expr)> {
        let on = |n: usize| (0..).map(move |i| ON * (n + 1) + i).zip(&self.on[n]);
        if self.is_apart(n) {
            return on(n).filter(|(_, e)| is_plain(e)).collect();
        }
        let all = self.conditions.iter().copied().enumerate();
        // The values of a subquery can come first.
        let others = (0..self.on.len()).filter(|i| self.is_wanted(*i));
        all.chain(others.flat_map(on))
            .filter(|(_, e)| is_plain(e) && e.deps & (1 << n) != 0)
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
            let every = self.ways(n, t, &facts, &only).into_iter();
            let every = every.map(|(p, cost)| (Some(p), self.costs.trip + cost));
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

    /// The ways to read a table on its own, and what they cost without waiting.
    fn ways(
        &self,
        n: usize,
        t: &Arc<Table>,
        f: &Facts,
        conditions: &[(usize, &'e Expr)],
    ) -> Vec<(Path<'e>, f64)> {
        let with_cost = |p: Path<'e>, f: &Facts| {
            let mut cost = self.read(n, f, &p, self.found(n, f, &p));
            if p.index.is_some() && !p.is_narrow() {
                // The order of the rows is what people expect, unless another is really faster.
                cost += (self.costs.trip + cost) / 20.0;
            }
            (p, cost)
        };
        let hinted = &self.block.sources[n].hinted;
        let all = paths(n as u32, t, conditions, 0, hinted).into_iter();
        let mut all: Vec<_> = all.map(|p| with_cost(p, f)).collect();
        if all.len() == 1 {
            return all;
        }
        // Each part of an OR can have a path of its own.
        for (i, e) in conditions {
            let Node::Or(parts) = &e.node else { continue };
            let arms = parts.iter().map(|e| {
                let of: Vec<(usize, &Expr)> = match &e.node {
                    Node::And(l) => l.iter().enumerate().collect(),
                    _ => vec![(0, e)],
                };
                let f = self.known.facts(n as u32, t, &of);
                let all = paths(n as u32, t, &of, 0, hinted).into_iter();
                let narrow = all.filter(Path::is_narrow).map(|p| with_cost(p, &f));
                narrow.min_by(|a, b| a.1.total_cmp(&b.1))
            });
            if let Some(arms) = arms.collect::<Option<Vec<_>>>() {
                let cost = arms.iter().map(|a| a.1).sum();
                let arms = arms.into_iter().map(|a| a.0).collect();
                all.push((Path::union(arms, *i), cost));
            }
        }
        all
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
                    c.fetch + row_bytes * c.byte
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
        let mut own: Vec<&Expr> = vec![];
        // For each of `own`, what it is equal to.
        let mut others: Vec<Vec<&Expr>> = vec![];
        // A column that is equal to others, or to a constant, is so only once.
        let place = |e: &Expr| e.column().map(|c| (c.source, c.column));
        let constant = |e: &Expr| {
            here.iter().any(|(_, c)| match &c.node {
                Node::Compare(c) if c.op == Cmp::Eq => {
                    let [l, r] = &c.sides;
                    let is = |l: &Expr, r: &Expr| r.deps & SOURCES == 0 && place(l) == place(e);
                    place(e).is_some() && (is(l, r) || is(r, l))
                }
                _ => false,
            })
        };
        for (_, e) in linking {
            let Some((mine, other)) = self.sides(e, n) else {
                share *= crate::estimate::guess(e);
                continue;
            };
            let known = own.iter().position(|o| place(o) == place(mine));
            if let Some(i) = known.filter(|_| place(mine).is_some()) {
                others[i].push(other);
                continue;
            }
            hashed.push(*e);
            if !constant(mine) {
                own.push(mine);
                others.push(vec![other]);
            }
        }
        let rows = a.facts.rows.max(1.0);
        let kept = (a.kept * share / rows).min(1.0);
        let mut found = 1.0 - (1.0 - kept).powf(rows);
        if !own.is_empty() {
            let here = self.distinct(n, &own).max(1.0);
            let common = match (&own[..], &others[..]) {
                (&[mine], [other]) => self.common(mine, other[0]),
                _ => None,
            };
            let there = self.different_together(others);
            let [mine, other] = common.unwrap_or([(1.0, 1.0); 2]);
            let most = f64::max(here * mine.0, there * other.0).max(1.0);
            share *= mine.1 * other.1 / most;
            let kept = (kept * mine.1 / mine.0).min(1.0);
            let all = other.1 * (here * mine.0 / most).min(1.0);
            found = all * (1.0 - (1.0 - kept).powf(rows / here));
        }
        let mut lookups = vec![];
        if let What::Table(t) = &self.block.sources[n].what {
            for p in paths(n as u32, t, &here, with, &self.block.sources[n].hinted) {
                if p.deps & SOURCES != 0 {
                    let found = self.found(n, &a.facts, &p);
                    let cost = self.read(n, &a.facts, &p, found);
                    lookups.push((p, cost));
                }
            }
        }
        let j = Rc::new(Joined {
            share,
            found,
            linked: here.iter().any(|(_, e)| e.deps & with != 0),
            hashed,
            lookups,
        });
        self.joins.borrow_mut().insert((n, with), j.clone());
        j
    }

    /// For two columns that are equal: the share of the rows of each, and of those that its
    /// conditions leave, with a value that lies where those of the other one are.
    fn common(&self, l: &Expr, r: &Expr) -> Option<[(f64, f64); 2]> {
        let about = |e: &Expr| {
            let c = e.column()?;
            let a = self.about(c.source as usize);
            let ends = a.facts.statistics.as_ref()?.ends(c.column as usize)?;
            Some((a, c.column as usize, ends))
        };
        let (l, r) = (about(l)?, about(r)?);
        let part = |a: &About, c, other| {
            let (all, kept) = a.facts.within(c, other)?;
            let all = all.max(1.0 / a.facts.rows);
            Some((all, kept.min(all * a.facts.rows / a.kept.max(1.0))))
        };
        Some([part(&l.0, l.1, &r.2)?, part(&r.0, r.1, &l.2)?])
    }

    /// How many different values some keys have together. Each is one of several expressions that
    /// are equal; those of the same source tell more, since their values depend on each other.
    fn different_together(&self, mut keys: Vec<Vec<&'e Expr>>) -> f64 {
        let mut all = 1.0;
        while !keys.is_empty() {
            let sources = keys.iter().flatten().map(|e| e.deps & SOURCES);
            let count = |s: Deps| {
                let has = |k: &&Vec<&Expr>| k.iter().any(|e| e.deps & SOURCES == s);
                keys.iter().filter(has).count()
            };
            let Some(best) = sources.max_by_key(|s| (count(*s), std::cmp::Reverse(*s))) else {
                break;
            };
            let mut of_one = vec![];
            keys.retain(|k| match k.iter().find(|e| e.deps & SOURCES == best) {
                Some(e) => {
                    of_one.push(*e);
                    false
                }
                None => true,
            });
            all *= self.distinct(best.trailing_zeros() as usize, &of_one);
        }
        all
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
            total = self.rows_after(i, bound, total);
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
            let is_after = (0..first).any(|i| !self.is_apart(i));
            let source = &self.block.sources[first];
            if source.left || source.needs() != 0 || self.block.straight && is_after {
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

    /// The rows that are there after source `n` was joined to some.
    fn rows_after(&self, n: usize, bound: Deps, rows: f64) -> f64 {
        let stands = self.stands(n);
        if let Some(Stands {
            once: false, role, ..
        }) = stands
        {
            return if matches!(role, Role::Value(..)) {
                rows * self.with_value(n, bound)
            } else {
                rows / 2.0
            };
        }
        let j = self.joined(n, bound);
        let matches = self.about(n).kept * j.share;
        rows * match stands.map(|s| &s.role) {
            None if self.block.sources[n].left => matches.max(1.0),
            None => matches,
            Some(Role::Exists) => j.found,
            Some(Role::Missing) => (1.0 - j.found).max(0.01),
            Some(Role::Value(..)) => self.with_value(n, bound),
        }
    }

    /// The share of the rows that the conditions leave which the value of a subquery decides.
    fn with_value(&self, n: usize, bound: Deps) -> f64 {
        let here = |e: &&&Expr| {
            is_plain(e) && e.deps & 1 << n != 0 && e.deps & SOURCES & !(bound | 1 << n) == 0
        };
        let share = |e: &&Expr| {
            let of = e.deps & SOURCES & !(1 << n);
            let of = of.is_power_of_two().then(|| of.trailing_zeros());
            match of.map(|i| (i, &self.block.sources[i as usize].what)) {
                Some((i, What::Table(t))) => {
                    self.known.facts(i, t, &[(0, *e)]).share([0].into_iter())
                }
                _ => crate::estimate::guess(e),
            }
        };
        self.conditions.iter().filter(here).map(share).product()
    }

    /// The expressions of this block whose values a subquery gets.
    fn inputs(&self, s: &Stands) -> Vec<&'e Expr> {
        let (mut all, block): (Vec<&Expr>, &'e Block) = (vec![], self.block);
        let Some(each) = &s.each else { return all };
        each.walk(&mut |e| {
            if let Node::Subquery(n) = e.node {
                let q = &block.subqueries[n as usize];
                all.extend(q.block.outer.iter().map(|o| &o.e));
                if let SubqueryKind::Member { .. } = q.kind {
                    all.clear();
                }
            }
        });
        all
    }

    /// The sources that can come after those in `bound`.
    fn next(&self, bound: Deps) -> Vec<usize> {
        let n = self.block.sources.len();
        let ready = |i: &usize| {
            let each = self.stands(*i).and_then(|s| s.each.as_ref());
            let needs = self.on[*i].iter().chain(each);
            let needs = needs.fold(0, |d, e| d | e.deps & SOURCES) & !(1 << i);
            bound & (1 << i) == 0
                && self.block.sources[*i].needs() & !bound == 0
                && (!self.is_apart(*i) || needs & !bound == 0)
        };
        let mut next: Vec<usize> = (0..n).filter(ready).collect();
        if self.block.straight {
            let first = next.iter().copied().find(|i| self.stands(*i).is_none());
            next.retain(|i| self.stands(*i).is_some() || Some(*i) == first);
        }
        // Sources without a condition that links them come last.
        let linked = |i: &usize| {
            self.stands(*i).is_some()
                || self.block.sources[*i].needs() != 0
                || self.joined(*i, bound).linked
        };
        if next.iter().any(linked) {
            next.retain(linked);
        }
        next
    }

    /// Calls `f` for the ways to begin with a source.
    fn first(&self, n: usize, f: &mut dyn FnMut(Choice<'e>, Way)) {
        if let Some(s) = self.stands(n) {
            return self.first_values(n, s, f);
        }
        let a = self.about(n);
        let choice = |path, reverse, cost| Choice {
            source: n,
            path,
            how: How::First,
            reverse,
            rows: a.kept,
            cost,
            other: None,
        };
        let way = |single, start, flow, sorted, grouped| Way {
            rows: a.kept,
            start,
            flow,
            last: 0,
            sorted,
            grouped,
            single,
        };
        let What::Table(t) = &self.block.sources[n].what else {
            let cost = self.sizes[n].1;
            return f(
                choice(None, false, cost),
                way(false, cost, 0.0, self.order.is_empty(), false),
            );
        };
        let own = |(_, e): &(usize, &Expr)| e.deps & SOURCES & !(1 << n) == 0;
        let only: Vec<_> = a.conditions.iter().copied().filter(own).collect();
        for (p, cost) in self.ways(n, t, &a.facts, &only) {
            let (sorted, grouped, reverse) = self.brought(&p, t, n as u32);
            let total = self.costs.trip + cost;
            let single = p.unique && !has_list(&p);
            f(
                choice(Some(p), reverse, total),
                way(single, self.costs.trip, cost, sorted, grouped),
            );
        }
    }

    /// The same for one that stands for a subquery: with its value, or with the different values
    /// for which rows are wanted.
    fn first_values(&self, n: usize, s: &Stands, f: &mut dyn FnMut(Choice<'e>, Way)) {
        let begin = |rows, how, path, cost| {
            let choice = Choice {
                source: n,
                path,
                how,
                reverse: false,
                rows,
                cost,
                other: None,
            };
            let way = Way {
                rows,
                start: cost,
                flow: 0.0,
                last: 0,
                sorted: false,
                grouped: false,
                single: false,
            };
            (choice, way)
        };
        let alone = s.each.as_ref().is_some_and(|e| e.deps & SOURCES == 0);
        if matches!(s.role, Role::Value(..)) && alone {
            let (c, w) = begin(1.0, How::Each, None, self.each[n]);
            return f(c, w);
        }
        let own = |e: &Expr| e.deps & SOURCES & !(1 << n) == 0;
        let keys: Vec<&Expr> = self.on[n].iter().filter(|e| !own(e)).collect();
        let values: Vec<_> = keys.iter().filter_map(|e| self.sides(e, n)).collect();
        if !self.is_wanted(n) || keys.is_empty() || values.len() < keys.len() {
            return;
        }
        let values: Vec<&Expr> = values.iter().map(|v| v.0).collect();
        let (a, all) = (self.about(n), self.distinct(n, &values).max(1.0));
        let share = (a.kept / a.facts.rows.max(1.0)).min(1.0);
        let rows = all * (1.0 - (1.0 - share).powf(a.facts.rows / all));
        let (path, cost) = a.alone.clone();
        let (c, w) = begin(rows, How::Values, path, cost + a.kept * self.costs.build);
        f(c, w);
    }

    /// The best way to join a source to those before it.
    fn join(&self, n: usize, bound: Deps, w: &Way) -> (Choice<'e>, Way) {
        let (c, rows) = (self.costs, self.rows_after(n, bound, w.rows));
        let stands = self.stands(n);
        // The cheapest way that does something for each row, and reading the source once.
        let (mut each, mut once): (Option<Offer>, Option<Offer>) = (None, None);
        let runs = |o: &Offer| w.rows.min(o.most);
        let total = |o: &Offer| o.start + runs(o) * o.each;
        let mut offer = |o: Offer<'e>| {
            if each.as_ref().is_none_or(|old| total(&o) < total(old)) {
                each = Some(o);
            }
        };
        let all = f64::INFINITY;
        if self.block.sources[n].needs() != 0 {
            offer(Offer::new(0.0, self.sizes[n].1, all, None, How::Expand));
        } else if stands.is_none_or(|s| s.once) {
            let (a, j) = (self.about(n), self.joined(n, bound));
            let pairs = if j.hashed.is_empty() {
                a.kept
            } else {
                a.kept * j.share
            };
            let probe = if j.hashed.is_empty() { 0.0 } else { c.probe };
            let (own, cost) = &a.alone;
            let (start, one) = (cost + a.kept * c.build, probe + pairs * c.check);
            let how = How::Once(j.hashed.clone());
            once = Some(Offer::new(start, one, all, own.clone(), how));
            for (p, cost) in &j.lookups {
                offer(Offer::new(c.trip, *cost, all, Some(p.clone()), How::Lookup));
            }
        }
        if let Some(s) = stands.filter(|s| s.each.is_some()) {
            let inputs = self.inputs(s);
            let runs = match inputs.is_empty() {
                true => 1.0,
                false => self.combinations(inputs.into_iter()),
            };
            offer(Offer::new(0.0, self.each[n], runs, None, How::Each));
        }
        let (best, other) = match (each, once) {
            (Some(e), Some(o)) if total(&e) < total(&o) => (e, Some(o)),
            (e, Some(o)) => (o, e),
            (e, None) => (e.unwrap_or_default(), None),
        };
        let unique = |p: &Path| p.unique && !has_list(p);
        let way = Way {
            rows,
            start: w.start + best.start,
            flow: w.flow + runs(&best) * best.each,
            single: w.single && (stands.is_some() || best.path.as_ref().is_some_and(unique)),
            ..*w
        };
        let choice = Choice {
            source: n,
            rows,
            reverse: false,
            cost: way.start + way.flow,
            other: other.filter(|_| !w.single).and_then(|o| o.beside(&best)),
            path: best.path,
            how: best.how,
        };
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
