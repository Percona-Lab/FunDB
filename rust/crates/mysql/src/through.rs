//! Changes of rows through views: what a view reads takes its place in the statement, and the rows
//! that a statement makes have to be in the view if it has a CHECK OPTION.

use crate::emit::Leaf;
use crate::error::{error, unsupported};
use crate::expr::{Expr, MOST_SOURCES, Node, SUBQUERY};
use crate::front::Cx;
use crate::plan::Planner;
use crate::query::{Block, Output, Source, SourceColumn, What};
use crate::rewrite::{is_stored, take_in};
use crate::scope::Binder;
use crate::stage::Stage;
use crate::types::Type;
use crate::value::truth;
use fundb_engine::{Error, Operand, Reg, Result};
use fundb_parser::deep;
use crate::views::invalid;
use fundb_store::accounts::privilege as p;
use fundb_store::table::Table;
use fundb_store::{Arena, Value};
use std::sync::Arc;

/// What has to hold for rows that go through a view.
pub struct Checks {
    /// The view that the statement names, with its database.
    view: String,
    pub list: Vec<Expr>,
}

/// A table that a statement reads besides changing it, perhaps through a view.
pub enum Reader {
    Table(Arc<str>),
    View(Arc<Table>),
}

impl Reader {
    /// The error for it. `s` is what the statement changes.
    pub fn refused(&self, s: &Source, what: &str) -> Error {
        let view = match (self, &s.view) {
            (Reader::View(v), Some(own)) if v.def.id == own.def.id => None,
            (Reader::View(v), _) | (_, Some(v)) => Some(&v.name),
            _ => None,
        };
        let alias = &s.alias;
        let Some(v) = view else {
            let text = "You can't specify target table";
            return error(1093, format!("{text} '{alias}' for update in FROM clause"));
        };
        let text = "The definition of table";
        let text = format!("{text} '{v}' prevents operation {what} on table '{alias}'.");
        error(1443, text)
    }
}

/// A column of a table below views.
pub struct Base {
    pub table: Arc<Table>,
    pub column: usize,
    /// Which source it is of in the query of each view.
    path: Vec<u32>,
}

/// The query of a view that shows rows of tables, so that they can be changed.
fn open_block(s: &Source) -> Option<&Block> {
    let v = s.view.as_ref()?;
    let What::Derived(parts) = &s.what else {
        return None;
    };
    let [p] = &parts[..] else { return None };
    let d = &p.block;
    let rows = !d.grouped
        && !d.distinct
        && !d.counted
        && d.windows.is_empty()
        && d.having.is_empty()
        && d.limit.is_none()
        && !is_stored(v);
    let open = rows
        && d.sources.iter().all(|s| !s.left && !s.joined)
        && d.sources.iter().any(|s| deep(|| is_open(s)))
        && d.out.iter().any(|o| o.e.column().is_some())
        && !own_tables(d).iter().any(|t| reader(d, t).is_some());
    open.then_some(d)
}

/// Whether the rows of a source are those of tables.
pub fn is_open(s: &Source) -> bool {
    s.table().is_some() || open_block(s).is_some()
}

/// How many sources there are, in views too.
fn size(b: &Block) -> usize {
    let of = |s| open_block(s).map_or(1, |d| deep(|| size(d)));
    b.sources.iter().map(of).sum()
}

/// The tables that the rows of a query are of.
fn own_tables(b: &Block) -> Vec<&Arc<Table>> {
    let of = |s| match open_block(s) {
        Some(d) => deep(|| own_tables(d)),
        None => s.table().into_iter().collect(),
    };
    b.sources.iter().flat_map(of).collect()
}

/// Whether a subquery reads a table, itself or through a view. Other queries in FROM do not
/// count: MySQL stores their result first.
pub fn reader(b: &Block, t: &Table) -> Option<Reader> {
    let inside = |b: &Block| {
        let found = |s: &Source| match (s.table(), open_block(s)) {
            (Some(x), _) => (x.def.id == t.def.id).then(|| Reader::Table(s.alias.clone())),
            (_, Some(d)) => {
                let is = own_tables(d).iter().any(|x| x.def.id == t.def.id);
                (is || deep(|| reader(d, t)).is_some()).then(|| s.view.clone().map(Reader::View))?
            }
            _ => None,
        };
        let own = b.sources.iter().find_map(found);
        own.or_else(|| deep(|| reader(b, t)))
    };
    b.subqueries.iter().find_map(|q| inside(&q.block))
}

/// Adds the conditions of a query to its fields once more, with subqueries of their own.
fn repeat_conditions(d: &mut Block) {
    for mut e in d.conditions.clone() {
        let subqueries = &mut d.subqueries;
        e.change(&mut |e| {
            if let Node::Subquery(n) = &mut e.node {
                let copy = subqueries[*n as usize].clone();
                *n = subqueries.len() as u32;
                subqueries.push(copy);
            }
        });
        d.out.push(Output {
            e,
            name: "".into(),
            loose: vec![],
            aggregates: false,
            windowed: false,
            text: String::new(),
        });
    }
}

/// Puts what a view reads in its place, so that its first source has the number that the view
/// had. Returns what the columns of the view are now, and the conditions of its CHECK OPTION or,
/// with `cascaded`, of that of a view around it. `more` are other expressions about the rows.
fn open(
    b: &mut Block,
    i: usize,
    cascaded: bool,
    more: &mut [&mut Expr],
) -> Result<(Vec<Expr>, Vec<Expr>)> {
    let check = match &b.sources[i].view {
        Some(v) => v.def.view.as_ref().map_or("", |v| &v.check),
        None => "",
    };
    let (checked, below) = (
        cascaded || !check.is_empty(),
        cascaded || check.eq_ignore_ascii_case("cascaded"),
    );
    let (before, left) = (b.sources.len(), b.sources[i].left);
    let What::Derived(parts) = &mut b.sources[i].what else {
        return Err(Error::Plan("a view without a query"));
    };
    let d = &mut parts[0].block;
    if before + d.sources.len() > MOST_SOURCES || left && d.sources.len() > 1 {
        return Err(unsupported("changes of this join with a view"));
    }
    let shown = d.out.len();
    if checked {
        repeat_conditions(d);
    }
    let all = take_in(b, i, more);
    let mut columns: Vec<Expr> = all.into_iter().map(|o| o.e).collect();
    let mut checks = columns.split_off(shown);
    for n in std::iter::once(i).chain(before..b.sources.len()) {
        if open_block(&b.sources[n]).is_none() {
            continue;
        }
        let more = more.iter_mut().map(|e| &mut **e);
        let mut more: Vec<&mut Expr> = more.chain(&mut columns).chain(&mut checks).collect();
        let (_, inner) = deep(|| open(b, n, below, &mut more))?;
        checks.extend(inner);
    }
    Ok((columns, checks))
}

/// `open` for a view that a statement names.
pub fn open_view(
    b: &mut Block,
    i: usize,
    more: &mut [&mut Expr],
) -> Result<(Vec<Expr>, Option<Checks>)> {
    let view = name_of(&b.sources[i]);
    let (columns, list) = open(b, i, false, more)?;
    let inner = |q: &crate::query::Subquery| {
        let outer = q.block.outer.iter();
        outer.into_iter().any(|o| o.e.deps & SUBQUERY != 0)
    };
    if b.subqueries.iter().any(inner) {
        let what = "a subquery that reads the value of a subquery of a view that changes";
        return Err(unsupported(what));
    }
    let checks = (!list.is_empty()).then_some(Checks { view, list });
    Ok((columns, checks))
}

/// The name of a view for messages.
fn name_of(s: &Source) -> String {
    match &s.view {
        Some(v) => format!("{}.{}", v.schema, v.name),
        None => s.alias.to_string(),
    }
}

pub fn not_updatable(alias: &str, what: &str) -> Error {
    let text = format!("The target table {alias} of the {what} is not updatable");
    error(1288, text)
}

fn several_tables(s: &Source) -> Error {
    let view = name_of(s);
    let text = format!("Can not modify more than one base table through a join view '{view}'");
    error(1393, text)
}

impl Base {
    /// The column of a table that a column of a source is, or nothing if it is computed.
    pub fn of(s: &Source, column: u32) -> Option<Base> {
        if let Some(t) = s.table() {
            return Some(Base {
                table: t.clone(),
                column: column as usize,
                path: vec![],
            });
        }
        let d = open_block(s)?;
        let c = d.out.get(column as usize)?.e.column()?;
        let mut base = deep(|| Base::of(&d.sources[c.source as usize], c.column))?;
        base.path.push(c.source);
        Some(base)
    }

    /// The column that a statement changes. `others` are those of the same source before it.
    pub fn changed<'b>(
        s: &Source,
        (name, column): (&str, u32),
        mut others: impl Iterator<Item = &'b Base>,
    ) -> Result<Base> {
        if !is_open(s) {
            return Err(not_updatable(&s.alias, "UPDATE"));
        }
        let Some(base) = Base::of(s, column) else {
            let of = open_block(s).and_then(|d| d.out.get(column as usize));
            if of.is_some_and(|o| o.e.column().is_some()) {
                return Err(not_updatable(&s.alias, "UPDATE"));
            }
            return Err(error(1348, format!("Column '{name}' is not updatable")));
        };
        if others.any(|o| o.path != base.path) {
            return Err(several_tables(s));
        }
        Ok(base)
    }
}

/// The table whose rows a DELETE takes away.
pub fn deleted(s: &Source) -> Result<&Arc<Table>> {
    if let Some(t) = s.table() {
        return Ok(t);
    }
    let d = open_block(s).ok_or_else(|| not_updatable(&s.alias, "DELETE"))?;
    match own_tables(d)[..] {
        [t] if size(d) == 1 => Ok(t),
        _ => {
            let text = format!("Can not delete from join view '{}'", name_of(s));
            Err(error(1395, text))
        }
    }
}

/// The table that new rows of a view go to.
pub struct Inserted {
    /// It names the columns as the view does.
    pub source: Source,
    /// The columns of the view.
    pub columns: Vec<usize>,
    pub checks: Option<Checks>,
    /// What the checks read.
    pub block: Block,
    /// What the view may not do with these columns, see `barred_below`.
    pub barred: Vec<u64>,
    view: String,
}

impl Inserted {
    /// Fails if the view may not do this with a column of the table, or with none of them.
    pub fn may(&self, set: u64, column: Option<usize>) -> Result<()> {
        let mut all = self.columns.iter().zip(&self.barred);
        let free = all.any(|(c, b)| column.is_none_or(|n| n == *c) && b & set == 0);
        match &self.source.view {
            Some(v) if !free => Err(invalid(v)),
            _ => Ok(()),
        }
    }

    /// The error for a column of the table that gets no value and has no default.
    pub fn lacks(&self) -> Error {
        let view = &self.view;
        let text = format!("Field of view '{view}' underlying table doesn't have a default value");
        error(1423, text)
    }
}

/// Which of INSERT, UPDATE and DELETE the views under a source may not do with a column of it. For
/// DELETE there is no column: the source shows one table.
pub fn barred_below(s: &Source, column: Option<u32>) -> u64 {
    let Some(d) = open_block(s) else { return 0 };
    let (at, c) = match column {
        None => (0, None),
        Some(c) => match d.out.get(c as usize).and_then(|o| o.e.column()) {
            Some(c) => (c.source as usize, Some(c.column)),
            None => return 0, // it has no value that could be changed
        },
    };
    let inner = &d.sources[at];
    let own = inner.guard.as_ref().map_or(0, |g| {
        let whole = if g.has(p::DELETE, true) { 0 } else { p::DELETE };
        let name = c.map(|c| &inner.columns[c as usize].name);
        let may = |set| name.is_none_or(|n| g.need_column(set, n).is_ok());
        let lacks = [p::INSERT, p::UPDATE].into_iter().filter(|s| !may(*s));
        lacks.fold(whole, |all, s| all | s)
    });
    own | deep(|| barred_below(inner, c))
}

/// Whether what a view reads may be read, be it a single column.
pub fn may_read_below(s: &Source) -> bool {
    let What::Derived(parts) = &s.what else {
        return true;
    };
    let may = |s: &Source| {
        let own = s.guard.as_ref().is_none_or(|g| g.has(p::SELECT, false));
        own && deep(|| may_read_below(s))
    };
    s.view.is_none() || parts.iter().flat_map(|p| &p.block.sources).all(may)
}

impl Binder<'_> {
    /// Finds the table for rows that go into the view that is the only source of `b`. `given` are
    /// the columns of the view that get values, if the statement lists them.
    pub fn inserted(&mut self, mut b: Block, given: Option<&[u32]>) -> Result<Inserted> {
        let s = &b.sources[0];
        let (alias, schema, view) = (s.alias.clone(), s.schema.clone(), name_of(s));
        let whole = s.view.clone();
        let fixed = || {
            let text = format!("The target table {alias} of the INSERT is not insertable-into");
            error(1471, text)
        };
        if open_block(s).is_none() {
            return Err(fixed());
        }
        let below = (0..s.columns.len() as u32).map(|c| (barred_below(s, Some(c)), s.columns[c as usize].clone()));
        let below: Vec<_> = below.collect();
        let guard = s.guard.clone();
        let several = several_tables(s);
        let (all, checks) = open_view(&mut b, 0, &mut [])?;
        let mut places = vec![];
        for e in &all {
            let c = e.column().map(|c| (c.source, c.column));
            let c = c.filter(|c| b.sources[c.0 as usize].table().is_some());
            places.push(c.filter(|c| !places.contains(c)).ok_or_else(fixed)?);
        }
        let target = match given {
            None if b.sources.len() > 1 => {
                let text = format!("Can not insert into join view '{view}' without fields list");
                return Err(error(1394, text));
            }
            None | Some([]) => places[0].0,
            Some(list) => places[list[0] as usize].0,
        };
        if (given.into_iter().flatten()).any(|c| places[*c as usize].0 != target) {
            return Err(several);
        }
        let Some(t) = b.sources[target as usize].table().cloned() else {
            return Err(fixed());
        };
        let same = |s: &&Source| s.table().is_some_and(|o| o.def.id == t.def.id);
        if b.sources.iter().filter(same).count() > 1 {
            return Err(fixed());
        }
        let mut source = self.source_of(&t, &alias)?;
        (source.schema, source.view, source.guard) = (schema, whole, guard);
        source.columns.iter_mut().for_each(|c| c.hidden = true);
        let (mut columns, mut barred) = (vec![], vec![]);
        let shown = places.iter().zip(below).filter(|p| p.0.0 == target);
        for ((_, c), (bar, of)) in shown {
            let column: &mut SourceColumn = &mut source.columns[*c as usize];
            (column.name, column.hidden, column.secret) = (of.name, false, of.secret);
            columns.push(*c as usize);
            barred.push(bar);
        }
        // Other tables have no row for it.
        let mut put = |e: &mut Expr| {
            if let Node::Column(c) = &mut e.node {
                match c.source == target {
                    true => c.source = 0,
                    false => (e.node, e.deps) = (Expr::null().node, 0),
                }
            }
        };
        b.change(&mut put);
        let deps: Vec<_> = b.subqueries.iter().map(|q| q.deps).collect();
        let checks = checks.map(|mut c| {
            for e in &mut c.list {
                e.change(&mut put);
                e.renew(&deps);
            }
            c
        });
        let subqueries = match checks {
            Some(_) => b.subqueries,
            None => vec![],
        };
        let block = Block {
            subqueries,
            locking: b.locking,
            lock: b.lock,
            guard: b.guard,
            ..Block::default()
        };
        Ok(Inserted {
            source,
            columns,
            checks,
            block,
            barred,
            view,
        })
    }
}

/// Where the values of a row are.
pub struct Made<'r> {
    pub source: u32,
    pub columns: usize,
    pub first: Reg,
    /// Those of some columns that are elsewhere.
    pub stamps: &'r [(u32, Reg)],
    /// A row that is not in the view is left out with a warning.
    pub ignore: bool,
}

impl Planner<'_> {
    /// Checks a row that goes through a view.
    pub fn check_view(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        c: &Checks,
        row: &Made,
    ) -> Result<()> {
        let was = stage.layout.at.clone();
        let own = (0..row.columns as u32).map(|c| (c, row.first + c as Reg));
        for (c, r) in own.chain(row.stamps.iter().copied()) {
            let leaf = Leaf::Column(row.source, c);
            stage.layout.at.insert(leaf, Operand::Reg(r));
        }
        for e in &c.list {
            self.ready(stage, b, e)?;
            let view = Expr::constant(&Value::string(c.view.as_bytes()));
            let args = vec![e.clone(), view, Expr::info(row.ignore as i64)];
            let e = self.build.session(Type::TRUTH, missed, args, 0);
            match row.ignore {
                true => stage.filter(&e)?,
                false => drop(stage.compute(&e)?),
            }
        }
        stage.layout.at = was;
        Ok(())
    }
}

/// Whether a row is in a view: an error or a warning if it is not.
fn missed<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if !a[0].is_null() && truth(&a[0]) {
        return Ok(Value::int(1));
    }
    let text = format!("CHECK OPTION failed '{}'", String::from_utf8_lossy(a[1].s));
    if a[2].n == 0 {
        return Err(error(1369, text));
    }
    cx.warn(1369, text);
    Ok(Value::int(0))
}
