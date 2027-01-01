//! Turns queries into plans of the engine.

use crate::compare::{key, keys};
use crate::emit::{Layout, Leaf};
use crate::error::unsupported;
use crate::estimate::{Known, guess};
use crate::explain::Explained;
use crate::expr::{Build, Deps, Expr, Node, PER_ROW, SESSION, SOURCES, SUBQUERY};
use crate::guard::subqueries;
use crate::optimize::{Choice, Costs, How, Looked, ON, Optimizer, Order, is_plain};
use crate::path::{Equal, Limit, Path, Places, To, Wanted, key_columns};
use crate::query::{
    Aggregate, AggregateKind, Block, Combined, Part, Recursion, Role, Size, Source, Stands,
    Subquery, SubqueryKind, What,
};
use crate::rewrite::mentions;
use crate::stage::Stage;
use fundb_engine::steps::{self, JoinKind, Reduce, Seek};
use fundb_engine::{Context, Error, Node as Plan, Operand, Pipe, Program, Raised, Result, Work};
use fundb_parser::deep;
use fundb_store::table::Table;
use fundb_store::{Access, Catalog, Kind, OwnedValue, ReadOptions, RowLock, Value};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

/// A value that is the same for all rows, and the parameter that gets it before the plan runs.
pub struct Before {
    pub program: Program,
    pub value: Operand,
    pub param: u32,
    pub width: usize,
}

impl Before {
    pub fn compute(&self, cx: &mut Context<'_>) -> Result<OwnedValue> {
        self.program.once(cx, &self.value, self.width)
    }
}

pub struct Planner<'a> {
    pub build: &'a Build,
    pub catalog: &'a Arc<Catalog>,
    pub known: &'a Known<'a>,
    pub costs: &'a Costs,
    /// The number of the next parameter that is free.
    pub next_param: u32,
    pub before: Vec<Before>,
    /// Parameters that have to be numbers of rows.
    pub numbers: Vec<u32>,
    /// Plain reads are to conflict with changes too, as SERIALIZABLE wants it.
    pub serializable: bool,
    /// How many queries there are around the present one.
    pub depth: usize,
    /// The queries of WITH that run once for all sources that read them.
    pub shared: Vec<Common>,
    /// What is noted of the plan if it is to be shown.
    pub explain: Option<Explained>,
}

/// A query that is ready to run.
pub struct Query {
    pub node: Box<dyn Plan>,
    pub out: Vec<Operand>,
}

/// A planned query and what is kept of its rows.
type Runs = (Arc<dyn Plan>, Arc<[Operand]>);

/// A query of WITH that runs once.
pub struct Common {
    readers: Rc<Cell<usize>>,
    /// The columns that somebody reads.
    used: BTreeSet<u32>,
    /// What it is once it was planned, and the values of these columns.
    made: Option<Runs>,
}

/// How the rows of a join come.
#[derive(Clone, Copy, Default)]
pub struct Found {
    /// In the order that was wanted.
    pub sorted: bool,
    /// The rows of a group follow each other.
    pub grouped: bool,
}

/// What the rows of a join are for.
pub struct Aim<'e> {
    /// The leaves that are read, also by the conditions.
    pub needs: &'e BTreeSet<Leaf>,
    pub order: &'e [(Expr, bool)],
    /// Only so many are wanted.
    pub limit: Option<&'e Expr>,
    pub grouped: bool,
}

/// What the expressions of a block need.
pub struct Needs<'e> {
    build: &'e Build,
    block: &'e Block,
    pub leaves: BTreeSet<Leaf>,
}

impl<'e> Needs<'e> {
    pub fn of(build: &'e Build, block: &'e Block) -> Needs<'e> {
        Needs {
            build,
            block,
            leaves: BTreeSet::new(),
        }
    }

    /// Adds what an expression reads. `have` has the subqueries that were computed.
    pub fn add(&mut self, e: &Expr, have: Option<&Layout>) {
        let has = |l: Leaf| have.is_some_and(|h| h.at.contains_key(&l));
        e.walk(&mut |x| match &x.node {
            Node::Column(c) if c.source != crate::query::RESULT => {
                self.leaves.insert(Leaf::Column(c.source, c.column));
            }
            Node::Aggregate(n) => {
                self.leaves.insert(Leaf::Aggregate(*n));
            }
            Node::Windowed(n) if has(Leaf::Windowed(*n)) => {
                self.leaves.insert(Leaf::Windowed(*n));
            }
            // One that a source stands for.
            Node::Subquery(n) if x.deps & SUBQUERY == 0 && has(Leaf::Subquery(*n)) => {
                self.leaves.insert(Leaf::Subquery(*n));
            }
            _ => {}
        });
        let (build, block) = (self.build, self.block);
        let found = subqueries(build, e, None, &mut |n, guard| {
            if have.is_some_and(|l| l.answers(n, guard)) {
                self.leaves.insert(Leaf::Subquery(n));
            } else {
                inputs(block, n).for_each(|e| deep(|| self.add(e, have)));
            }
            Ok(())
        });
        debug_assert!(found.is_ok());
    }
}

/// What a subquery needs of the block that it is in.
fn inputs(b: &Block, n: u32) -> impl Iterator<Item = &Expr> {
    b.subqueries[n as usize].inputs()
}

/// What has to be copied so that other rows have these leaves from register `base` on, and the
/// layout of the other rows.
fn moved(from: &Layout, leaves: &BTreeSet<Leaf>, base: usize) -> Result<(Vec<Operand>, Layout)> {
    let (mut take, mut to) = (vec![], Layout::after(base).guarded_as(from));
    for l in leaves {
        let Some(o) = from.at.get(l) else {
            return Err(Error::Plan("a value is not there any more"));
        };
        let at = match o {
            Operand::Reg(_) => {
                take.push(o.clone());
                Operand::Reg(to.register())
            }
            o => o.clone(),
        };
        to.at.insert(*l, at);
    }
    Ok((take, to))
}

/// Goes through the sources that are queries of WITH, those around others first. The last argument
/// of `f` says whether they are in a subquery that can run several times.
fn each_with(
    b: &mut Block,
    inside: bool,
    f: &mut dyn FnMut(&mut Block, usize, bool) -> Result<()>,
) -> Result<()> {
    for i in 0..b.sources.len() {
        if b.sources[i].with.is_some() {
            f(b, i, inside)?;
        }
        if let What::Derived(parts) | What::Recursive(Recursion { parts, .. }) =
            &mut b.sources[i].what
        {
            for p in parts {
                deep(|| each_with(&mut p.block, inside, f))?;
            }
        }
    }
    for q in &mut b.subqueries {
        let inside = inside || !q.block.outer.is_empty();
        deep(|| each_with(&mut q.block, inside, f))?;
    }
    Ok(())
}

/// What a call of a function that returns rows is taken to give and to cost.
const FUNCTION: Size = (10.0, 5.0);

fn int(n: i64) -> OwnedValue {
    Value::int(n).to_owned()
}

impl Planner<'_> {
    /// Plans a whole query.
    pub fn query(&mut self, b: &Block) -> Result<Query> {
        let wanted = vec![true; b.out.len()];
        let (stage, out) = self.block(b, &wanted)?;
        let node = stage.finish().node;
        Ok(Query { node, out })
    }

    /// Plans a block. The result has the values of those fields that are wanted.
    pub fn block(&mut self, b: &Block, wanted: &[bool]) -> Result<(Stage, Vec<Operand>)> {
        self.begin(b)?;
        let made = deep(|| self.make_block(b, wanted));
        self.end();
        made
    }

    fn make_block(&mut self, b: &Block, wanted: &[bool]) -> Result<(Stage, Vec<Operand>)> {
        let conditions: Vec<Expr> = b.conditions.iter().map(|e| self.fixed(b, e)).collect();
        let every = b.distinct || wanted.iter().all(|w| *w);
        let outs = b.out.iter().zip(wanted).filter(|(_, w)| every || **w);
        let outs: Vec<&Expr> = outs.map(|(o, _)| &o.e).collect();
        let after = outs.iter().copied().chain(b.order.iter().map(|o| &o.0));
        let last: Vec<&Expr> = after.collect();
        let mut after: Vec<&Expr> = b.having.iter().chain(last.iter().copied()).collect();
        b.in_windows(0, &mut |e| after.push(e));
        let of_window = b.windows.first().filter(|_| !b.grouped);
        let of_window = of_window.map(|w| w.sorted_by()).unwrap_or_default();
        let first = first_value(b).filter(|_| conditions.iter().all(is_plain));
        let of_first: Vec<(Expr, bool)> = first.iter().cloned().collect();
        let mut needs = Needs::of(self.build, b);
        b.before_groups(&mut |e| needs.add(e, None));
        after.iter().for_each(|e| needs.add(e, None));
        let one = Expr::constant(&Value::int(1));
        let aim = Aim {
            needs: &needs.leaves,
            order: match first {
                Some(_) => &of_first,
                None if !b.windows.is_empty() => &of_window,
                None => &b.order,
            },
            limit: match first {
                Some(_) => Some(&one),
                None if b.counted || !b.windows.is_empty() => None,
                None => b.limit.as_ref(),
            },
            grouped: b.grouped && first.is_none(),
        };
        let (mut stage, found) = self.joined(b, &conditions, &aim)?;
        if b.grouped {
            if let (Some((of, _)), true) = (&first, found.sorted) {
                stage.filter(&self.build.is_null(of.clone(), true))?;
                stage = stage.wrap(|below| {
                    Box::new(steps::Limit {
                        below,
                        skip: Operand::Const(int(0)),
                        count: Operand::Const(int(1)),
                        all: false,
                    })
                });
                self.note_first(&mut stage);
            }
            stage = self.grouped(stage, b, &after, found.grouped)?;
            match self.only_counts(b) {
                Some(t) => {
                    let name = b.sources[0].alias.clone();
                    stage = counted(stage, t);
                    self.note_count(&mut stage, &name);
                }
                None => self.note_groups(&mut stage, b, found.grouped),
            }
            let before = self.placed("condition");
            for e in &b.having {
                self.ready(&mut stage, b, e)?;
                stage.filter(e)?;
            }
            self.placed(before);
            self.note_having(&mut stage, b);
        }
        if !b.windows.is_empty() {
            stage = self.windows(stage, b, &last, found.sorted && !b.grouped)?;
        }
        let limit = match &b.limit {
            Some(l) => Some((self.rows(b.offset.as_ref())?, self.rows(Some(l))?)),
            None => None,
        };
        let mut out = vec![];
        if b.distinct {
            let mut of = vec![];
            for (i, e) in outs.iter().enumerate() {
                self.ready(&mut stage, b, e)?;
                out.push(stage.compute(e)?);
                if i + b.apart >= outs.len() {
                    continue;
                }
                of.push(stage.compute(&key(self.build, e))?);
            }
            stage = stage.wrap(|below| Box::new(steps::Distinct { below, of }));
            self.note_distinct(&mut stage);
        }
        let all = b.counted && limit.is_some();
        if all {
            stage = stage.wrap(|below| Box::new(steps::Tally { below }));
        }
        if !b.order.is_empty() && !(found.sorted && first.is_none() && b.windows.is_empty()) {
            (stage, out) = self.sorted(stage, b, &outs, out, limit.clone())?;
        }
        if let Some((skip, count)) = limit {
            stage = stage.wrap(move |below| {
                Box::new(steps::Limit {
                    below,
                    skip,
                    count,
                    all,
                })
            });
            self.note_limit(&mut stage, b, all);
        }
        if !b.distinct {
            for e in &outs {
                self.ready(&mut stage, b, e)?;
                out.push(stage.compute(e)?);
            }
        }
        if every {
            return Ok((stage, out));
        }
        let mut out = out.into_iter();
        let every = wanted.iter().map(|w| {
            let o = if *w { out.next() } else { None };
            o.unwrap_or_else(Operand::null)
        });
        let every = every.collect();
        Ok((stage, every))
    }

    /// The table of a query that wants nothing but the number of its rows.
    fn only_counts(&self, b: &Block) -> Option<Arc<Table>> {
        let [s] = &b.sources[..] else { return None };
        let every = |a: &Aggregate| {
            matches!(a.kind, AggregateKind::Count)
                && !a.distinct
                && a.same_as.is_none()
                && (a.args.iter()).all(|e| e.column().is_some() && e.t.not_null)
        };
        let all = b.group.is_empty() && b.conditions.is_empty() && !b.aggregates.is_empty();
        let plain = !b.locking && !self.serializable;
        let mut loose = false;
        b.after_groups(&mut |e| loose |= e.deps & SOURCES != 0);
        let fits = all && plain && !loose && b.aggregates.iter().all(every);
        s.table().filter(|_| fits).cloned()
    }

    /// A number of rows of LIMIT.
    pub fn rows(&mut self, e: Option<&Expr>) -> Result<Operand> {
        match e.map(|e| &e.node) {
            None => Ok(Operand::Const(int(0))),
            Some(Node::Const(v)) => Ok(Operand::Const(v.clone())),
            Some(Node::Param(p)) => {
                self.numbers.push(*p);
                Ok(Operand::Param(*p))
            }
            _ => Err(unsupported("this LIMIT")),
        }
    }

    /// Replaces what is the same for all rows by parameters that are computed before.
    pub fn fixed(&mut self, b: &Block, e: &Expr) -> Expr {
        let mut e = e.clone();
        self.fix(b, &mut e);
        e
    }

    fn fix(&mut self, b: &Block, e: &mut Expr) {
        match &mut e.node {
            Node::And(l) | Node::Or(l) => l.iter_mut().for_each(|e| deep(|| self.fix(b, e))),
            Node::Not(e) => deep(|| self.fix(b, e)),
            Node::Compare(c) => c.sides.iter_mut().for_each(|e| self.fix_value(b, e)),
            Node::Like(l) => self.fix_value(b, &mut l.pattern),
            Node::Let(l) => {
                self.fix_value(b, &mut l.value);
                deep(|| self.fix(b, &mut l.body));
            }
            _ => {}
        }
    }

    fn fix_value(&mut self, b: &Block, e: &mut Expr) {
        let mut held = false;
        e.walk(&mut |x| held |= matches!(x.node, Node::Held(_)));
        let simple = matches!(e.node, Node::Const(_) | Node::Param(_));
        if simple || held || e.deps & !SESSION != 0 {
            return;
        }
        let mut layout = Layout::default();
        let Ok((program, value)) = layout.program(e) else {
            return;
        };
        let param = self.next_param;
        self.next_param += 1;
        let before = Before {
            program,
            value,
            param,
            width: layout.width(),
        };
        if e.deps == 0 {
            self.known.compute_param(&before);
        }
        self.before.push(before);
        self.name_param(param, b, e);
        e.node = Node::Param(param);
        e.deps = 0;
    }

    /// Joins the sources and checks the conditions.
    pub fn joined(&mut self, b: &Block, conditions: &[Expr], aim: &Aim) -> Result<(Stage, Found)> {
        let mut all: Vec<&Expr> = conditions.iter().collect();
        let mut done = vec![];
        if b.sources.is_empty() {
            let mut stage = self.one_row();
            self.checked(&mut stage, b, &all, &mut done, 0, true)?;
            return Ok((stage, Found::default()));
        }
        let mut reads = vec![BTreeSet::new(); b.sources.len()];
        for l in aim.needs {
            if let Leaf::Column(s, c) = l {
                reads[*s as usize].insert(*c);
            }
        }
        let has_subquery = |e: &Expr| e.deps & SUBQUERY != 0;
        if b.sources.iter().any(|s| s.on.iter().any(has_subquery)) {
            return Err(unsupported("subqueries in the condition of an outer join"));
        }
        let mut fixed = |l: &[Expr]| l.iter().map(|e| self.fixed(b, e)).collect::<Vec<_>>();
        let implied = fixed(&b.implied);
        let on: Vec<Vec<Expr>> = b.sources.iter().map(|s| fixed(&s.on)).collect();
        // What follows for a single source makes it smaller before it is joined.
        let single = |e: &&Expr| (e.deps & SOURCES).is_power_of_two();
        all.extend(implied.iter().filter(single));
        let known = all
            .iter()
            .copied()
            .chain(implied.iter().filter(|e| !single(e)));
        let conditions = (known.collect(), &on[..]);
        let sizes = self.sizes(b)?;
        let (known, costs) = (self.known, self.costs);
        let mut o = Optimizer::new((self.build, b), conditions, &reads, (known, costs), sizes);
        (o.order, o.limit, o.grouped) = (aim.order, aim.limit, aim.grouped);
        o.shown = self.explains();
        let Order {
            choices,
            sorted,
            grouped,
        } = o.choose();
        let mut looks = vec![];
        if o.shown {
            let mut before = 0;
            for c in &choices {
                looks.push(o.look(c, before));
                before |= 1 << c.source;
            }
        }
        let mut looks = looks.into_iter();
        if choices.len() != b.sources.len() {
            return Err(Error::Plan("no order of joins"));
        }
        let early = aim.limit.is_some() && sorted && !aim.grouped;
        let mut bound: Deps = 0;
        let mut stage: Option<Stage> = None;
        let last = choices.len() - 1;
        // Conditions that the path of a source fulfils are not shown.
        let (mut hidden, count) = (vec![], all.len());
        for (i, c) in choices.into_iter().enumerate() {
            let (n, reads) = (c.source, &reads[c.source]);
            let look = looks.next().unwrap_or_default();
            if let (Some(p), Some(t)) = (&c.path, b.sources[n].table())
                && p.is_exact(t)
            {
                hidden.extend(p.uses.iter().copied().filter(|u| *u < count));
            }
            if !matches!(c.how, How::Each) {
                self.expect_read(&b.sources[n]);
            }
            let mut next = match (stage, &c.how) {
                (stage, How::Each) => self.each(stage, b, n)?,
                (None, How::Values) => {
                    all.extend(&on[n]);
                    self.first_values(b, (&c, look), &on[n], reads)?
                }
                (None, _) => {
                    let mut s = self.first(b, &c, reads, early)?;
                    if let Some(step) = self.note_read(b, &c, look, reads) {
                        s.measure(step);
                    }
                    s
                }
                (Some(s), How::Expand) => {
                    let mut s = self.expand(s, b, n, Some(&on[n]), reads)?;
                    if let Some(step) = self.note_read(b, &c, look, reads) {
                        s.measure(step);
                    }
                    s
                }
                (Some(s), _) => self.join(s, b, (&c, look), (&all, &mut done, &on[n]), reads)?,
            };
            bound |= 1 << n;
            let checked = self.checked(&mut next, b, &all, &mut done, bound, i == last)?;
            let shown = checked
                .iter()
                .filter(|i| !hidden.contains(i))
                .map(|i| all[*i]);
            let shown: Vec<&Expr> = shown.collect();
            self.note_filter(&mut next, b, &shown, Some(c.rows));
            stage = Some(next);
        }
        let stage = stage.ok_or(Error::Plan("no sources"))?;
        let stage = self.gated(stage, b, &all[..count])?;
        Ok((stage, Found { sorted, grouped }))
    }

    /// The sizes of the sources that are no tables, and what the subqueries cost for which some
    /// stand.
    fn sizes(&mut self, b: &Block) -> Result<(Vec<Size>, Vec<f64>)> {
        let (mut sizes, mut each) = (
            vec![(0.0, 0.0); b.sources.len()],
            vec![0.0; b.sources.len()],
        );
        for (i, s) in b.sources.iter().enumerate() {
            match &s.what {
                What::Table(_) => {}
                What::Rows(rows) => sizes[i].0 = rows.len() as f64,
                What::Recent(_) | What::Row(_) => sizes[i].0 = 1.0,
                What::Function(..) => sizes[i] = FUNCTION,
                What::Derived(parts) | What::Recursive(Recursion { parts, .. }) => {
                    let once = s.with.as_ref().is_some_and(|w| w.once);
                    for p in parts {
                        let (rows, cost) = deep(|| self.size(&p.block))?;
                        let cost = if once { rows * self.costs.row } else { cost };
                        sizes[i] = (sizes[i].0 + rows, sizes[i].1 + cost);
                    }
                }
            }
            let mut of = vec![];
            if let Some(e) = s.stands.as_ref().and_then(|s| s.each.as_ref()) {
                e.walk(&mut |e| {
                    if let Node::Subquery(n) = e.node {
                        of.push(n as usize);
                    }
                });
            }
            for n in of {
                each[i] += deep(|| self.size(&b.subqueries[n].block))?.1;
            }
        }
        Ok((sizes, each))
    }

    /// Estimates how many rows a query has, and what it costs.
    pub fn size(&mut self, b: &Block) -> Result<Size> {
        if let Some(s) = b.size.get() {
            return Ok(s);
        }
        let (mut rows, mut cost) = (1.0, 0.0);
        if !b.sources.is_empty() {
            let mut needs = Needs::of(self.build, b);
            b.before_groups(&mut |e| needs.add(e, None));
            b.after_groups(&mut |e| needs.add(e, None));
            let mut reads = vec![BTreeSet::new(); b.sources.len()];
            for l in &needs.leaves {
                if let Leaf::Column(s, c) = l {
                    reads[*s as usize].insert(*c);
                }
            }
            let sizes = self.sizes(b)?;
            let (known, costs) = (self.known, self.costs);
            let on: Vec<Vec<Expr>> = b.sources.iter().map(|s| s.on.clone()).collect();
            let conditions = (b.conditions.iter().chain(&b.implied).collect(), &on[..]);
            let mut o = Optimizer::new((self.build, b), conditions, &reads, (known, costs), sizes);
            o.counted = true;
            if !b.grouped && !b.counted && b.windows.is_empty() {
                o.limit = b.limit.as_ref();
            }
            let order = o.choose();
            if let Some(c) = order.choices.last() {
                (rows, cost) = (c.rows, c.cost);
            }
            let out = b.out.iter().map(|o| &o.e);
            if b.grouped {
                rows = rows.min(o.combinations(b.group.iter()));
                rows *= b.having.iter().map(guess).product::<f64>();
            } else if b.distinct {
                rows = rows.min(o.combinations(out));
            }
        }
        if let Some(l) = b.limit.as_ref().filter(|_| !b.counted) {
            rows = rows.min(self.known.limit(l));
        }
        b.size.set(Some((rows, cost)));
        Ok((rows, cost))
    }

    /// Has the steps run only if the conditions hold that are the same for all rows.
    fn gated(&mut self, stage: Stage, b: &Block, all: &[&Expr]) -> Result<Stage> {
        let fixed = |e: &&Expr| is_plain(e) && e.deps & !SESSION == 0;
        let now: Vec<Expr> = all.iter().copied().filter(fixed).cloned().collect();
        if now.is_empty() {
            return Ok(stage);
        }
        let mut layout = Layout::default();
        let (program, holds) = layout.program(&Expr::every(now))?;
        let width = layout.width();
        let closed = self.explains() && {
            let fixed = b.conditions.iter().filter(fixed).cloned().collect();
            let mut layout = Layout::default();
            let (program, holds) = layout.program(&Expr::every(fixed))?;
            self.known.is_false((&program, &holds), layout.width())
        };
        let mut stage = stage.wrap(move |below| {
            Box::new(steps::Gate {
                below,
                program,
                holds,
                width,
            })
        });
        self.note_gate(&mut stage, closed);
        Ok(stage)
    }

    /// Adds the conditions that can be checked now, and with `last` all others. Returns which.
    fn checked(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        all: &[&Expr],
        done: &mut Vec<usize>,
        bound: Deps,
        last: bool,
    ) -> Result<Vec<usize>> {
        let first = done.len();
        for (i, e) in all.iter().enumerate() {
            if is_plain(e) && e.deps & SOURCES & !bound == 0 && !done.contains(&i) {
                stage.filter(e)?;
                done.push(i);
            }
        }
        if last {
            let before = self.placed("condition");
            for (i, e) in all.iter().enumerate() {
                if !done.contains(&i) {
                    self.ready(stage, b, e)?;
                    stage.filter(e)?;
                    done.push(i);
                }
            }
            self.placed(before);
        }
        Ok(done[first..].to_vec())
    }

    fn options(&self, b: &Block, c: &Choice, early: bool) -> ReadOptions {
        let locks = b.locking && !b.sources[c.source].plain;
        let locking = locks || self.serializable;
        ReadOptions {
            locking,
            lock: match (locks, self.serializable) {
                (true, _) => b.lock,
                (false, true) => RowLock::Share,
                (false, false) => RowLock::None,
            },
            guard: b.guard,
            reverse: c.reverse,
            limit: 0,
            partial: early,
            once: !locking,
        }
    }

    pub fn access(&self, t: &Arc<Table>, p: &Path, reads: &BTreeSet<u32>) -> Arc<Access> {
        let wanted: Vec<usize> = reads.iter().map(|c| *c as usize).collect();
        let packing = &self.catalog.packing;
        Arc::new(match p.index {
            None => Access::of_rows(t, &wanted, packing),
            Some(i) => Access::of_index(t, i, &wanted, packing),
        })
    }

    /// Where a path finds rows, for rows with this layout before it.
    fn seek(
        &self,
        t: &Arc<Table>,
        p: &Path,
        layout: &Layout,
        reverse: bool,
    ) -> Result<Option<Box<dyn Seek>>> {
        if !p.is_narrow() {
            return Ok(None);
        }
        let mut layout = layout.clone();
        layout.back(layout.width() as u32);
        let mut ops = vec![];
        let mut emit = |e: &Expr| layout.emit(e, &mut ops);
        let mut equal = vec![];
        for e in &p.equal {
            equal.push(match e {
                Equal::One(e) => Wanted::One(emit(e)?),
                Equal::Same(e) => Wanted::Same(emit(e)?),
                Equal::List(l) => Wanted::List(l.iter().map(|e| emit(e)).collect::<Result<_>>()?),
                Equal::Null => Wanted::Null,
            });
        }
        let mut limits = vec![];
        for arm in &p.limits {
            let to = arm.iter().map(|l| {
                Ok(match l {
                    Limit::Compare(op, e) => To::Compare(*op, emit(e)?),
                    Limit::Like(l) => To::Like(emit(&l.pattern)?, l.escape),
                })
            });
            limits.push(to.collect::<Result<_>>()?);
        }
        Ok(Some(Box::new(Places {
            table: t.clone(),
            columns: key_columns(t, p.index).0,
            equal,
            limits,
            point: p.point,
            reverse,
            program: Program(ops),
            width: layout.width(),
        })))
    }

    /// Reads the first source, or one that is read on its own.
    fn first(
        &mut self,
        b: &Block,
        c: &Choice,
        reads: &BTreeSet<u32>,
        early: bool,
    ) -> Result<Stage> {
        let source = &b.sources[c.source];
        let n = c.source as u32;
        let rows = match (&source.what, &c.path) {
            (What::Table(t), Some(p)) => {
                let mut reads = Cow::Borrowed(reads);
                if p.arms().len() > 1 {
                    let key = t.def.primary_key.iter().map(|c| *c as u32);
                    reads.to_mut().extend(key);
                }
                let layout = Layout::default().with(n, &reads);
                let mut arms = vec![];
                for p in p.arms() {
                    let access = self.access(t, p, &reads);
                    let seek = self.seek(t, p, &Layout::default(), c.reverse)?;
                    let options = self.options(b, c, early);
                    arms.push(move |width, pipe| {
                        Box::new(steps::Scan {
                            access,
                            seek,
                            options,
                            base: 0,
                            width,
                            pipe,
                            step: None,
                        })
                    });
                }
                if p.arms().len() == 1
                    && let Some(one) = arms.pop()
                {
                    return Ok(Stage::new(layout, move |width, pipe| one(width, pipe)));
                }
                // A row that several of them find comes once.
                let key = t.def.primary_key.iter();
                let key = key.map(|c| layout.at.get(&Leaf::Column(n, *c as u32)).cloned());
                let of: Option<Vec<Operand>> = key.collect();
                let of = of.ok_or(Error::Plan("rows without their keys"))?;
                return Ok(Stage::new(layout, move |width, pipe| {
                    let arms = arms.into_iter();
                    let arms = arms.map(|a| a(width, Pipe::default()) as Box<dyn Plan>);
                    let below = Box::new(steps::Append(arms.collect()));
                    Box::new(steps::Through {
                        below: Box::new(steps::Distinct { below, of }),
                        pipe,
                        counts: steps::Counts::No,
                    })
                }));
            }
            _ if source.with.as_ref().is_some_and(|w| w.once) => {
                return self.common(source, n, reads);
            }
            (What::Derived(parts), _) => return self.derived(source, n, parts, reads),
            (What::Recursive(r), _) => return self.recursive(source, n, r, reads),
            (What::Recent(slot), _) => {
                let (slot, take) = (*slot, reads.iter().copied().collect());
                let layout = Layout::default().with(n, reads);
                return Ok(Stage::new(layout, move |width, pipe| {
                    Box::new(steps::Recent {
                        slot,
                        take,
                        width,
                        pipe,
                    })
                }));
            }
            (What::Rows(rows), _) => rows,
            (What::Function(..), _) => return self.expand(one_row(), b, c.source, None, reads),
            _ => return Err(Error::Plan("a table without a path")),
        };
        let cell = |r: &[OwnedValue], c: u32| Operand::Const(r[c as usize].clone());
        let cells = rows.iter().flat_map(|r| reads.iter().map(|c| cell(r, *c)));
        let cells = cells.collect();
        let (rows, columns) = (rows.len(), reads.len());
        let layout = Layout::default().with(n, reads);
        Ok(Stage::new(layout, move |width, pipe| {
            Box::new(steps::Values {
                rows,
                columns,
                base: 0,
                width,
                cells,
                programs: vec![],
                pipe,
            })
        }))
    }

    /// Chooses which queries of WITH run once for all sources that read them: those for which that
    /// costs less than running them for each with its conditions, and those that return something
    /// else each time.
    pub fn share(&mut self, b: &mut Block) -> Result<()> {
        let is_random = |e: &Expr| e.deps & PER_ROW != 0;
        loop {
            let mut next: Option<Common> = None;
            let (mut apart, mut whole, mut count, mut often) = (0.0, 0.0, 0, false);
            each_with(b, false, &mut |b, i, inside| {
                let s = &b.sources[i];
                let Some(w) = &s.with else { return Ok(()) };
                if next.is_none()
                    && self
                        .shared
                        .iter()
                        .all(|c| !Rc::ptr_eq(&c.readers, &w.readers))
                {
                    next = Some(Common {
                        readers: w.readers.clone(),
                        used: BTreeSet::new(),
                        made: None,
                    });
                }
                let Some(c) = next.as_mut().filter(|c| Rc::ptr_eq(&c.readers, &w.readers)) else {
                    return Ok(());
                };
                let (What::Derived(parts) | What::Recursive(Recursion { parts, .. })) = &s.what
                else {
                    return Ok(());
                };
                c.used
                    .extend((0..).zip(&s.used).filter(|(_, u)| **u).map(|(i, _)| i));
                let mut cost = |of: &[Part]| {
                    of.iter().try_fold(0.0, |n, p| {
                        Ok::<_, Error>(n + deep(|| self.size(&p.block))?.1)
                    })
                };
                apart += cost(parts)?;
                whole = cost(if w.whole.is_empty() { parts } else { &w.whole })?;
                count += 1;
                often |= inside || parts.iter().any(|p| mentions(&p.block, &is_random));
                Ok(())
            })?;
            let Some(c) = next else { return Ok(()) };
            let once = count > 1 && (often || whole < apart);
            each_with(b, false, &mut |b, i, _| {
                let s = &mut b.sources[i];
                let Some(w) = s
                    .with
                    .as_mut()
                    .filter(|w| Rc::ptr_eq(&w.readers, &c.readers))
                else {
                    return Ok(());
                };
                w.once = once;
                let moved = std::mem::take(&mut w.moved);
                let whole = std::mem::take(&mut w.whole);
                if once && !whole.is_empty() {
                    s.what = What::Derived(whole);
                    match s.left || s.stands.is_some() {
                        true => s.on.extend(moved),
                        false => b.conditions.extend(moved),
                    }
                }
                Ok(())
            })?;
            self.shared.push(c);
        }
    }

    /// The rows of a query that runs once for several sources.
    fn common(&mut self, source: &Source, n: u32, reads: &BTreeSet<u32>) -> Result<Stage> {
        let is_it = |c: &Common| {
            source
                .with
                .as_ref()
                .is_some_and(|w| Rc::ptr_eq(&c.readers, &w.readers))
        };
        let slot = self
            .shared
            .iter()
            .position(is_it)
            .ok_or(Error::Plan("a query that nobody has counted"))?;
        let used = self.shared[slot].used.clone();
        let (below, of) = match &self.shared[slot].made {
            Some(m) => m.clone(),
            None => {
                let depth = std::mem::take(&mut self.depth);
                let stage = match &source.what {
                    What::Derived(parts) => self.derived(source, n, parts, &used),
                    What::Recursive(r) => self.recursive(source, n, r, &used),
                    _ => Err(Error::Plan("no query")),
                }?;
                self.depth = depth;
                let mut below = stage.finish();
                if let (What::Derived(_), Some(w)) = (&source.what, &source.with) {
                    let text = format!("Materialize CTE {}", w.name);
                    below.node = self.note_made(below.node, text);
                }
                let of = used
                    .iter()
                    .map(|c| below.layout.at.get(&Leaf::Column(n, *c)).cloned());
                let of: Option<Arc<[Operand]>> = of.collect();
                let of = of.ok_or(Error::Plan("a column that is not there"))?;
                let made = (Arc::from(below.node), of);
                self.shared[slot].made = Some(made.clone());
                made
            }
        };
        let take = reads
            .iter()
            .map(|c| used.range(..c).count() as u32)
            .collect();
        Ok(Stage::new(
            Layout::default().with(n, reads),
            move |width, pipe| {
                Box::new(steps::Shared {
                    slot,
                    below,
                    of,
                    take,
                    width,
                    pipe,
                })
            },
        ))
    }

    /// The rows of a query in FROM.
    fn derived(
        &mut self,
        source: &Source,
        n: u32,
        parts: &[Part],
        reads: &BTreeSet<u32>,
    ) -> Result<Stage> {
        let whole = parts.iter().any(|p| p.distinct || p.how != Combined::Union);
        let columns = source.columns.len() as u32;
        let is_wanted = |c| whole || reads.contains(&c);
        let wanted: Vec<bool> = (0..columns).map(is_wanted).collect();
        if let [one] = parts {
            self.comes("DERIVED", &one.block);
            let (mut stage, out) = self.block(&one.block, &wanted)?;
            let at = (0..).map(|c| Leaf::Column(n, c)).zip(out);
            stage.layout.at = at.collect();
            return Ok(stage);
        }
        // The steps whose rows follow each other. Those of the first `distinct` come once.
        let (mut list, mut distinct) = (vec![], 0);
        let of = || (0..columns).map(Operand::Reg).collect();
        let once = |x: &mut Self, list: &mut Vec<Box<dyn Plan>>, distinct: usize| {
            if distinct > 0 {
                let below = Box::new(steps::Append(list.drain(..distinct).collect()));
                let node = Box::new(steps::Distinct { below, of: of() });
                let text = "Union materialize with deduplication".into();
                list.insert(0, x.note_kept(node, "union", text));
            }
        };
        let new = self.combines(parts, false);
        for (i, p) in parts.iter().enumerate() {
            self.comes_part(i, &p.block);
            let (stage, take) = self.block(&p.block, &wanted)?;
            let below = stage.finish().node;
            let node: Box<dyn Plan> = Box::new(steps::Project { below, take });
            if p.how == Combined::Union {
                list.push(node);
                if p.distinct {
                    distinct = list.len();
                }
                continue;
            }
            once(self, &mut list, std::mem::take(&mut distinct));
            let left = Box::new(steps::Append(std::mem::take(&mut list)));
            let node = Box::new(steps::Sets {
                left,
                right: node,
                of: of(),
                except: p.how == Combined::Except,
                all: !p.distinct,
            });
            let word = match p.how {
                Combined::Except => "Except",
                _ => "Intersect",
            };
            let how = if p.distinct {
                " with deduplication"
            } else {
                ""
            };
            let text = format!("{word} materialize{how}");
            list.push(self.note_kept(node, word, text));
        }
        once(self, &mut list, distinct);
        let all = (0..columns).collect();
        let several = list.len() > 1;
        let mut stage = appended(Layout::default().with(n, &all), list, columns);
        if several {
            self.note_append(&mut stage);
        }
        if new {
            self.end();
        }
        Ok(stage)
    }

    fn recursive(
        &mut self,
        source: &Source,
        n: u32,
        r: &Recursion,
        reads: &BTreeSet<u32>,
    ) -> Result<Stage> {
        let columns = source.columns.len();
        let mut parts: Vec<Box<dyn Plan>> = vec![];
        let new = self.combines(&r.parts, true);
        for (i, p) in r.parts.iter().enumerate() {
            self.comes_part(i, &p.block);
            let Query { mut node, out } = self.query(&p.block)?;
            if i >= r.first {
                node = self.headed(node, "Repeat until convergence");
            }
            parts.push(Box::new(steps::Project {
                below: node,
                take: out,
            }));
        }
        let distinct = r.parts.iter().rposition(|p| p.distinct);
        let (first, slot) = (r.first, r.slot);
        let take = reads.iter().copied().collect();
        if new {
            self.end();
        }
        let layout = Layout::default().with(n, reads);
        let mut stage = Stage::new(layout, move |width, pipe| {
            Box::new(steps::Recursive {
                parts,
                first,
                distinct: distinct.map_or(0, |d| d + 1),
                columns,
                slot,
                too_often: crate::with::too_often,
                take,
                width,
                pipe,
            })
        });
        self.note_recursion(&mut stage, &source.alias);
        Ok(stage)
    }

    /// Runs the subquery for which source `n` stands for each row.
    fn each(&mut self, stage: Option<Stage>, b: &Block, n: usize) -> Result<Stage> {
        let Some(Stands {
            each: Some(e),
            role,
            ..
        }) = &b.sources[n].stands
        else {
            return Err(Error::Plan("no subquery"));
        };
        let mut stage = stage.unwrap_or_else(|| self.one_row());
        let place = match role {
            Role::Value(..) => "projection",
            _ => "condition",
        };
        let before = self.placed(place);
        self.ready(&mut stage, b, e)?;
        self.placed(before);
        if !matches!(role, Role::Value(..)) {
            stage.filter(e)?;
            self.note_filter(&mut stage, b, &[e], None);
        }
        Ok(stage)
    }

    /// The different values of a source that has to have some for the other rows.
    fn first_values(
        &mut self,
        b: &Block,
        (c, look): (&Choice, Looked),
        on: &[Expr],
        reads: &BTreeSet<u32>,
    ) -> Result<Stage> {
        let mut stage = self.first(b, c, reads, false)?;
        if let Some(step) = self.note_read(b, c, look, reads) {
            stage.measure(step);
        }
        let own = |e: &&Expr| e.deps & SOURCES == 1 << c.source;
        for e in on.iter().filter(own) {
            stage.filter(e)?;
        }
        let shown: Vec<&Expr> = on.iter().filter(own).collect();
        self.note_filter(&mut stage, b, &shown, None);
        let mut of = vec![];
        for e in on.iter().filter(|e| !own(e)) {
            let Node::Compare(x) = &e.node else { continue };
            let [l, r] = &x.sides;
            let Some((l, r)) = keys(self.build, l, r) else {
                return Err(Error::Plan("values without keys"));
            };
            of.push(stage.compute(if l.deps & 1 << c.source != 0 { &l } else { &r })?);
        }
        let mut stage = stage.wrap(|below| Box::new(steps::Distinct { below, of }));
        self.note_distinct(&mut stage);
        Ok(stage)
    }

    /// Joins a source to the rows of those before it. `on` is its own condition.
    fn join(
        &mut self,
        mut stage: Stage,
        b: &Block,
        (c, look): (&Choice, Looked),
        (all, done, on): (&[&Expr], &mut Vec<usize>, &[Expr]),
        reads: &BTreeSet<u32>,
    ) -> Result<Stage> {
        let (n, source) = (c.source, &b.sources[c.source]);
        let kind = kind_of(source);
        let How::Once(hashed) = &c.how else {
            let (Some(p), What::Table(t)) = (&c.path, &b.sources[n].what) else {
                return Err(Error::Plan("a join without a table"));
            };
            let access = self.access(t, p, reads);
            let seek = self.seek(t, p, &stage.layout, false)?;
            let options = self.options(b, c, false);
            let left = stage.finish();
            let mut layout = Layout::after(left.width);
            layout.at = left.layout.at;
            let rest = rest_of_lookup(t, c, kind, on);
            let (on, layout) = on_pipe(layout.with(n as u32, reads), on.iter())?;
            let (below, base) = (left.node, left.width as u32);
            let step = self.note_read(b, c, look, reads);
            let mut stage = Stage::new(layout, move |width, pipe| {
                let right = steps::Scan {
                    access,
                    seek,
                    options,
                    base,
                    width,
                    pipe: Pipe::default(),
                    step,
                };
                Box::new(steps::LookupJoin {
                    left: below,
                    right,
                    kind,
                    on,
                    pipe,
                })
            });
            self.note_join(&mut stage, b, c, (kind, &rest));
            return value_of(stage, source);
        };
        let mut right = self.first(b, c, reads, false)?;
        if let Some(step) = self.note_read(b, c, look, reads) {
            right.measure(step);
        }
        let only = |e: &Expr| is_plain(e) && e.deps & SOURCES == 1 << n;
        let own: Vec<&Expr> = match kind {
            JoinKind::Inner => {
                let now = |e: &Expr| only(e) || hashed.iter().any(|h| std::ptr::eq(*h, e));
                done.extend((0..all.len()).filter(|i| now(all[*i])));
                all.iter().copied().filter(|e| only(e)).collect()
            }
            _ => on.iter().filter(|e| only(e)).collect(),
        };
        for e in &own {
            right.filter(e)?;
        }
        self.note_filter(&mut right, b, &own, None);
        let (mut left_keys, mut right_keys) = (vec![], vec![]);
        for e in hashed {
            let Node::Compare(c) = &e.node else { continue };
            let [l, r] = &c.sides;
            let turned = l.deps & (1 << n) != 0;
            let (l, r) = if turned { (r, l) } else { (l, r) };
            let Some((l, r)) = keys(self.build, l, r) else {
                return Err(Error::Plan("a join without keys"));
            };
            left_keys.push(stage.compute(&l)?);
            right_keys.push(right.compute(&r)?);
        }
        self.note_heading(&mut right, "Hash");
        let (left, right) = (stage.finish(), right.finish());
        let leaves = reads.iter().map(|c| Leaf::Column(n as u32, *c)).collect();
        let (mut take, mut layout) = moved(&right.layout, &leaves, left.width)?;
        if matches!(kind, JoinKind::Left | JoinKind::First) {
            // What is the same in all rows of the right side is missing with them.
            for (l, o) in &right.layout.at {
                if leaves.contains(l) && !matches!(o, Operand::Reg(_)) {
                    take.push(o.clone());
                    let r = Operand::Reg(layout.register());
                    layout.at.insert(*l, r);
                }
            }
        }
        layout.at.extend(left.layout.at);
        let rest = on
            .iter()
            .filter(|e| !only(e) && !hashed.iter().any(|h| std::ptr::eq(*h, *e)));
        let rest: Vec<&Expr> = rest.collect();
        let (on, layout) = on_pipe(layout, rest.iter().copied())?;
        let (base, left, right) = (left.width as u32, left.node, right.node);
        let mut stage = Stage::new(layout, move |width, pipe| {
            Box::new(steps::HashJoin {
                left,
                right,
                left_keys,
                right_keys,
                take,
                base,
                width,
                kind,
                on,
                pipe,
            })
        });
        self.note_join(&mut stage, b, c, (kind, &rest));
        value_of(stage, source)
    }

    /// Joins the rows that a function returns for each row. `on` is nothing if there are no
    /// others that the source is joined to.
    fn expand(
        &mut self,
        mut stage: Stage,
        b: &Block,
        n: usize,
        on: Option<&[Expr]>,
        reads: &BTreeSet<u32>,
    ) -> Result<Stage> {
        let source = &b.sources[n];
        let What::Function(function, args) = &source.what else {
            return Err(Error::Plan("no function"));
        };
        let mut of = vec![];
        for e in args {
            self.ready(&mut stage, b, e)?;
            of.push(stage.compute(e)?);
        }
        let left = stage.finish();
        let mut layout = Layout::after(left.width);
        layout.at = left.layout.at;
        let kind = on.map_or(JoinKind::Inner, |_| kind_of(source));
        let on = on.unwrap_or_default().iter();
        let (on, layout) = on_pipe(layout.with(n as u32, reads), on)?;
        let (below, base, function) = (left.node, left.width as u32, function.clone());
        let take = reads.iter().copied().collect();
        let stage = Stage::new(layout, move |width, pipe| {
            Box::new(steps::Expand {
                left: below,
                function,
                args: of,
                take,
                base,
                width,
                kind,
                on,
                pipe,
            })
        });
        value_of(stage, source)
    }

    /// Runs the subqueries that an expression needs.
    pub fn ready(&mut self, stage: &mut Stage, b: &Block, e: &Expr) -> Result<()> {
        self.ready_for(stage, b, e, None)
    }

    /// `ready` for an expression that is only read for rows for which `guard` holds.
    fn ready_for(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        e: &Expr,
        guard: Option<&Expr>,
    ) -> Result<()> {
        subqueries(self.build, e, guard, &mut |n, guard| {
            if stage.layout.answers(n, guard) {
                return Ok(());
            }
            for e in inputs(b, n) {
                deep(|| self.ready_for(stage, b, e, guard))?;
            }
            let when = guard.map(|g| stage.test(g)).transpose()?;
            self.depth += 1;
            let made = self.subquery(stage, b, &b.subqueries[n as usize], when.as_ref());
            self.depth -= 1;
            let made = made?;
            let to = stage.layout.register();
            stage.layout.answer(n, Operand::Reg(to), guard);
            stage.attach(move |below, pipe| match made {
                Made::Apply(outer, inner, reduce) => Box::new(steps::Apply {
                    below,
                    when,
                    outer,
                    inner,
                    reduce,
                    to,
                    pipe,
                }),
                Made::Member(of, inner, values) => Box::new(steps::Member {
                    below,
                    when,
                    of,
                    inner,
                    values,
                    to,
                    pipe,
                }),
            });
            Ok(())
        })
    }

    fn subquery(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        q: &Subquery,
        when: Option<&Operand>,
    ) -> Result<Made> {
        let mut outer = vec![];
        for o in &q.block.outer {
            outer.push((stage.compute_for(when, &o.e)?, o.param));
            self.name_param(o.param, b, &o.e);
        }
        let wanted = vec![!matches!(q.kind, SubqueryKind::Exists); q.block.out.len()];
        let number = self.queries();
        self.comes("SUBQUERY", &q.block);
        let (mut inner, out) = self.block(&q.block, &wanted)?;
        self.note_subquery(&mut inner, number);
        Ok(match &q.kind {
            SubqueryKind::Value => {
                let many = Raised {
                    code: 1242,
                    text: "Subquery returns more than 1 row".into(),
                };
                let reduce = Reduce::Value(out[0].clone(), many);
                Made::Apply(outer, inner.finish().node, reduce)
            }
            SubqueryKind::Exists => Made::Apply(outer, inner.finish().node, Reduce::Exists),
            SubqueryKind::Any(test) => {
                inner.layout.result = out;
                let o = inner.compute(test)?;
                Made::Apply(outer, inner.finish().node, Reduce::Any(o))
            }
            SubqueryKind::Member { of, values } => {
                let of: Result<Vec<_>> = of.iter().map(|e| stage.compute_for(when, e)).collect();
                inner.layout.result = out;
                let values: Result<Vec<_>> = values.iter().map(|e| inner.compute(e)).collect();
                Made::Member(of?, inner.finish().node, values?)
            }
        })
    }

    fn grouped(
        &mut self,
        mut stage: Stage,
        b: &Block,
        after: &[&Expr],
        ordered: bool,
    ) -> Result<Stage> {
        let mut keys = vec![];
        for e in &b.group {
            if e.deps & PER_ROW != 0 && e.deps & SUBQUERY == 0 {
                return Err(unsupported(
                    "GROUP BY of a value that is different each time",
                ));
            }
            self.ready(&mut stage, b, e)?;
            keys.push(stage.compute(&key(self.build, e))?);
        }
        let mut outputs = vec![];
        for a in &b.aggregates {
            let args = match a.same_as {
                Some(n) => &b.aggregates[n as usize].args,
                None => &a.args,
            };
            let mut of = vec![];
            for e in args {
                self.ready(&mut stage, b, e)?;
                // The largest and the smallest DECIMAL have all digits of their type.
                let extreme = matches!(a.kind, AggregateKind::Min | AggregateKind::Max);
                of.push(if a.distinct || extreme {
                    stage.compute(&key(self.build, e))?
                } else {
                    stage.compute(e)?
                });
            }
            outputs.push(steps::Output {
                of,
                aggregate: aggregate_of(a),
                distinct: a.distinct,
            });
        }
        let mut needs = Needs::of(self.build, b);
        after.iter().for_each(|e| needs.add(e, Some(&stage.layout)));
        needs.leaves.retain(|l| !matches!(l, Leaf::Aggregate(_)));
        let below = stage.finish();
        let (first, mut layout) = moved(&below.layout, &needs.leaves, 0)?;
        for n in 0..outputs.len() as u32 {
            let r = Operand::Reg(layout.register());
            layout.at.insert(Leaf::Aggregate(n), r);
        }
        let below = below.node;
        Ok(Stage::new(layout, move |width, pipe| {
            Box::new(steps::Group {
                below,
                keys,
                first,
                outputs,
                ordered,
                width,
                pipe,
            })
        }))
    }

    /// Sorts the rows and keeps what the fields need, or the fields themselves if these were
    /// computed.
    pub fn sorted(
        &mut self,
        mut stage: Stage,
        b: &Block,
        outs: &[&Expr],
        out: Vec<Operand>,
        most: Option<(Operand, Operand)>,
    ) -> Result<(Stage, Vec<Operand>)> {
        let mut by = vec![];
        for (e, descends) in &b.order {
            if e.is_fixed() {
                continue;
            }
            self.ready(&mut stage, b, e)?;
            by.push(steps::SortKey {
                of: stage.compute(&key(self.build, e))?,
                descends: *descends,
            });
        }
        if by.is_empty() {
            return Ok((stage, out));
        }
        let after = if b.distinct { &[] } else { outs };
        let limited = most.is_some();
        let (mut stage, out) = self.resorted(stage, b, by, after, out, most)?;
        self.note_sort(&mut stage, b, limited);
        Ok((stage, out))
    }

    /// Sorts the rows and keeps what `after` needs and the values `out`.
    pub fn resorted(
        &mut self,
        stage: Stage,
        b: &Block,
        by: Vec<steps::SortKey>,
        after: &[&Expr],
        out: Vec<Operand>,
        most: Option<(Operand, Operand)>,
    ) -> Result<(Stage, Vec<Operand>)> {
        let mut needs = Needs::of(self.build, b);
        after.iter().for_each(|e| needs.add(e, Some(&stage.layout)));
        let below = stage.finish();
        let (mut take, mut layout) = moved(&below.layout, &needs.leaves, 0)?;
        let mut after = vec![];
        for o in out {
            after.push(match o {
                Operand::Reg(_) => {
                    take.push(o);
                    Operand::Reg(layout.register())
                }
                o => o,
            });
        }
        let below = below.node;
        let stage = Stage::new(layout, move |width, pipe| {
            let sort = Box::new(steps::Sort {
                below,
                by,
                take,
                width,
                most,
            });
            if pipe.is_empty() {
                return sort;
            }
            Box::new(steps::Through {
                below: sort,
                pipe,
                counts: steps::Counts::No,
            })
        });
        Ok((stage, after))
    }
}

/// The rows of several steps, which have this many values each.
pub fn appended(layout: Layout, parts: Vec<Box<dyn Plan>>, columns: u32) -> Stage {
    let node = Box::new(steps::Append(parts));
    let mut take: Vec<Operand> = (0..columns).map(Operand::Reg).collect();
    Stage::new(layout, move |width, pipe| {
        let below: Box<dyn Plan> = if width > take.len() {
            take.resize(width, Operand::null());
            Box::new(steps::Project { below: node, take })
        } else {
            node
        };
        if pipe.is_empty() {
            return below;
        }
        Box::new(steps::Through {
            below,
            pipe,
            counts: steps::Counts::No,
        })
    })
}

/// A row without columns.
pub fn one_row() -> Stage {
    Stage::new(Layout::default(), |width, pipe| {
        Box::new(steps::Values {
            rows: 1,
            width,
            pipe,
            ..steps::Values::default()
        })
    })
}

/// Takes the number of rows from the store instead of counting them.
fn counted(stage: Stage, table: Arc<Table>) -> Stage {
    let below = stage.finish();
    let mut layout = Layout::after(below.width);
    layout.at = below.layout.at;
    let (columns, below) = (below.width as u32, below.node);
    Stage::new(layout, move |width, pipe| {
        Box::new(steps::RowCount {
            table,
            below,
            columns,
            width,
            pipe,
        })
    })
}

/// How an aggregate is computed.
pub fn aggregate_of(a: &Aggregate) -> Box<dyn steps::Aggregate> {
    match &a.kind {
        AggregateKind::Own(a) => Box::new(a.clone()),
        AggregateKind::Count => Box::new(steps::Count),
        AggregateKind::Sum => Box::new(steps::Sum {
            scale: (a.t.kind == Kind::Decimal).then_some(a.t.scale),
        }),
        AggregateKind::Min => Box::new(steps::Extreme { largest: false }),
        AggregateKind::Max => Box::new(steps::Extreme { largest: true }),
    }
}

enum Made {
    Apply(Vec<(Operand, u32)>, Box<dyn Plan>, Reduce),
    Member(Vec<Operand>, Box<dyn Plan>, Vec<Operand>),
}

/// The column of which a query wants nothing but the smallest or the largest value, which can be
/// the first one of an index, and whether it is the largest.
fn first_value(b: &Block) -> Option<(Expr, bool)> {
    let ([a], true, [_]) = (&b.aggregates[..], b.group.is_empty(), &b.sources[..]) else {
        return None;
    };
    let max = match a.kind {
        AggregateKind::Min => false,
        AggregateKind::Max => true,
        _ => return None,
    };
    let of = a.args.first().filter(|e| e.column().is_some())?;
    Some((of.clone(), max))
}

/// Adds the value of the subquery for which a source stands that was joined.
fn value_of(mut stage: Stage, s: &Source) -> Result<Stage> {
    if let Some(Role::Value(n, e)) = s.stands.as_ref().map(|s| &s.role) {
        let o = stage.compute(e)?;
        stage.layout.at.insert(Leaf::Subquery(*n), o);
    }
    Ok(stage)
}

/// The conditions of an outer join that a lookup does not fulfil.
fn rest_of_lookup<'e>(t: &Table, c: &Choice, kind: JoinKind, on: &'e [Expr]) -> Vec<&'e Expr> {
    let exact = c.path.as_ref().filter(|p| p.is_exact(t));
    let uses = exact.map_or(&[][..], |p| &p.uses);
    let shown = |i: &usize| kind != JoinKind::Inner && !uses.contains(&(ON * (c.source + 1) + i));
    (0..on.len()).filter(shown).map(|i| &on[i]).collect()
}

fn kind_of(s: &Source) -> JoinKind {
    match s.stands.as_ref().map(|s| &s.role) {
        Some(Role::Exists) => JoinKind::Semi,
        Some(Role::Missing) => JoinKind::Anti,
        Some(Role::Value(..)) => JoinKind::First,
        _ if s.left => JoinKind::Left,
        _ => JoinKind::Inner,
    }
}

/// The program that checks the condition of an outer join.
fn on_pipe<'e>(mut layout: Layout, on: impl Iterator<Item = &'e Expr>) -> Result<(Pipe, Layout)> {
    let mut work = vec![];
    for e in on {
        let free = layout.next();
        let (p, o) = layout.program(e)?;
        work.push(Work::Filter(p, o));
        layout.back(free);
    }
    Ok((Pipe(work), layout))
}
