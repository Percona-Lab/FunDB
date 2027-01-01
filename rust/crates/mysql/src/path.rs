//! Ways to find the rows of a table: by its primary key or an index, with conditions that fix the
//! first columns and limit the next one.
//!
//! A path only has to find all rows that count. The conditions are checked on what it finds.

use crate::convert::{Fit, fit};
use crate::expr::{Deps, Expr, Node, OUTER, SESSION};
use crate::types::Type;
use fundb_engine::steps::{Place, Seek};
use fundb_engine::{Cmp, Context, Operand, Program, Result};
use fundb_store::catalog::{Column, IndexState};
use fundb_store::keys::Bound;
use fundb_store::table::Table;
use fundb_store::{Arena, Value};
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::sync::Arc;

/// The values that a column has to have.
#[derive(Clone, Debug)]
pub enum Equal<'e> {
    One(&'e Expr),
    /// The same with `<=>`.
    Same(&'e Expr),
    List(Vec<&'e Expr>),
    Null,
}

#[derive(Clone, Debug)]
pub struct Path<'e> {
    /// Nothing for the primary key.
    pub index: Option<usize>,
    /// For the first columns of the key.
    pub equal: Vec<Equal<'e>>,
    /// For the next one.
    pub limits: Vec<(Cmp, &'e Expr)>,
    /// `equal` is the whole primary key.
    pub point: bool,
    /// There is at most one row for each combination of values.
    pub unique: bool,
    /// The sources that the values are from.
    pub deps: Deps,
    /// The rows come in the order of these columns.
    pub order: Vec<usize>,
}

/// What a condition says about a column.
enum Says<'e> {
    Equal(Equal<'e>),
    Limit(Cmp, &'e Expr),
}

/// Whether values of a type can be looked up among those of a column.
fn comparable(c: &Column, t: &Type) -> bool {
    if c.kind.is_text() {
        return t.is_text();
    }
    !c.kind.is_list() && !t.is_text() || t.is_null()
}

/// The places of a table that a condition is about.
fn says<'e>(e: &'e Expr, n: u32, bound: Deps, t: &Table) -> Option<(usize, Says<'e>)> {
    let sides = |e: &'e Expr| {
        let Node::Compare(c) = &e.node else {
            return None;
        };
        let [l, r] = &c.sides;
        let of = |e: &Expr| {
            e.column()
                .filter(|c| c.source == n)
                .map(|c| c.column as usize)
        };
        let free = |e: &Expr| e.deps & !(bound | OUTER | SESSION) == 0;
        let (column, op, other) = match (of(l), of(r)) {
            (Some(c), _) if free(r) => (c, c_op(c_of(e), false), r),
            (_, Some(c)) if free(l) => (c, c_op(c_of(e), true), l),
            _ => return None,
        };
        comparable(&t.def.columns[column], &other.t).then_some((column, op, other))
    };
    match &e.node {
        Node::Compare(c) => {
            let (column, op, other) = sides(e)?;
            let says = match op {
                Cmp::Eq if c.null_safe => Says::Equal(Equal::Same(other)),
                Cmp::Eq => Says::Equal(Equal::One(other)),
                Cmp::Ne => return None,
                op => Says::Limit(op, other),
            };
            Some((column, says))
        }
        Node::IsNull(x, false) => {
            let c = x.column().filter(|c| c.source == n)?;
            Some((c.column as usize, Says::Equal(Equal::Null)))
        }
        Node::Or(l) => {
            let (mut list, mut of) = (vec![], None);
            for e in l {
                let Node::Compare(c) = &e.node else {
                    return None;
                };
                let (column, op, other) = sides(e)?;
                if op != Cmp::Eq || c.null_safe || of.is_some_and(|o| o != column) {
                    return None;
                }
                of = Some(column);
                list.push(other);
            }
            Some((of?, Says::Equal(Equal::List(list))))
        }
        _ => None,
    }
}

fn c_of(e: &Expr) -> Cmp {
    match &e.node {
        Node::Compare(c) => c.op,
        _ => Cmp::Ne,
    }
}

fn c_op(op: Cmp, turned: bool) -> Cmp {
    match op {
        op if !turned => op,
        Cmp::Lt => Cmp::Gt,
        Cmp::Le => Cmp::Ge,
        Cmp::Gt => Cmp::Lt,
        Cmp::Ge => Cmp::Le,
        op => op,
    }
}

/// The columns of a key, and after how many of them there is only one row.
pub fn key_columns(t: &Table, index: Option<usize>) -> (Vec<usize>, Option<usize>) {
    let primary = &t.def.primary_key;
    let Some(i) = index else {
        return (primary.clone(), Some(primary.len()));
    };
    let ix = &t.def.indexes[i];
    let mut columns = ix.columns.clone();
    let filled = columns.iter().all(|&c| t.def.columns[c].not_null);
    if ix.unique {
        // Only entries with a NULL have the primary key too.
        let one = filled.then_some(columns.len());
        return (columns, one);
    }
    columns.extend(primary.iter().filter(|c| !ix.columns.contains(c)));
    let all = columns.len();
    (columns, Some(all))
}

/// All ways to read source number `n`, for conditions that may use the sources in `bound`.
pub fn paths<'e>(n: u32, t: &Arc<Table>, conditions: &[&'e Expr], bound: Deps) -> Vec<Path<'e>> {
    let said: Vec<(usize, Says)> = conditions
        .iter()
        .filter_map(|e| says(e, n, bound, t))
        .collect();
    let usable = |i: &usize| {
        let ix = &t.def.indexes[*i];
        ix.state == IndexState::Public && !ix.invisible && ix.is_ordinary()
    };
    let indexes = (0..t.def.indexes.len()).filter(usable).map(Some);
    std::iter::once(None)
        .chain(indexes)
        .map(|i| path(t, i, &said))
        .collect()
}

fn path<'e>(t: &Table, index: Option<usize>, said: &[(usize, Says<'e>)]) -> Path<'e> {
    let (columns, one) = key_columns(t, index);
    let cut = |i: usize| index.is_some_and(|ix| t.def.indexes[ix].prefix(i) > 0);
    let mut p = Path {
        index,
        equal: vec![],
        limits: vec![],
        point: false,
        unique: false,
        deps: 0,
        order: vec![],
    };
    // Entries of unique indexes end after their columns, unless one of these is NULL.
    for &c in &columns {
        let about = said.iter().filter(|(of, _)| *of == c);
        let mut best: Option<&Equal> = None;
        for (_, s) in about {
            let Says::Equal(e) = s else { continue };
            if best.is_none()
                || matches!(best, Some(Equal::List(_))) && !matches!(e, Equal::List(_))
            {
                best = Some(e);
            }
        }
        let Some(e) = best else { break };
        match e {
            Equal::One(e) | Equal::Same(e) => p.deps |= e.deps,
            Equal::List(l) => p.deps |= l.iter().fold(0, |d, e| d | e.deps),
            Equal::Null => {}
        }
        p.equal.push(e.clone());
    }
    let used = p.equal.len();
    p.unique = one.is_some_and(|n| used >= n);
    p.point = index.is_none() && used == columns.len() && used > 0;
    if used < columns.len() && !cut(used) {
        for (c, s) in said {
            if let (true, Says::Limit(op, e)) = (*c == columns[used], s) {
                p.limits.push((*op, e));
                p.deps |= e.deps;
            }
        }
    }
    let first = p
        .equal
        .iter()
        .position(|e| matches!(e, Equal::List(_)))
        .unwrap_or(used);
    let whole = (first..columns.len()).take_while(|&i| !cut(i));
    if t.parts.len() == 1 {
        p.order = whole.map(|i| columns[i]).collect();
    }
    p
}

impl Path<'_> {
    /// The columns that have the same value in all rows that come for one row before.
    pub fn fixed(&self, t: &Table) -> Vec<usize> {
        let (columns, _) = key_columns(t, self.index);
        let one = self
            .equal
            .iter()
            .take_while(|e| !matches!(e, Equal::List(_)));
        columns.into_iter().take(one.count()).collect()
    }

    /// Whether it reads only a part of the table.
    pub fn is_narrow(&self) -> bool {
        !self.equal.is_empty() || !self.limits.is_empty()
    }
}

/// The values that one column has to have, or the limits for it.
pub enum Wanted {
    One(Operand),
    Same(Operand),
    List(Vec<Operand>),
    Null,
}

/// Finds the places for a path.
pub struct Places {
    pub table: Arc<Table>,
    /// The columns of the key.
    pub columns: Vec<usize>,
    pub equal: Vec<Wanted>,
    pub limits: Vec<(Cmp, Operand)>,
    pub point: bool,
    pub reverse: bool,
    /// Computes the values that are not there, in registers after those of the row.
    pub program: Program,
    pub width: usize,
}

/// The most places for lists of several columns. With more, the last lists are only checked.
const MOST: usize = 20_000;

/// What became of the value for a column.
enum Looked<'v> {
    Value(Value<'v>),
    /// No row can have it.
    None,
    Unknown,
}

fn equal<'v>(c: &Column, v: Value<'v>, null_safe: bool, arena: &'v Arena) -> Looked<'v> {
    if v.is_null() {
        return if null_safe {
            Looked::Value(v)
        } else {
            Looked::None
        };
    }
    match fit(c, &v, arena) {
        Fit::Value(v, Ordering::Equal) => Looked::Value(v),
        Fit::Value(..) | Fit::Beyond(_) => Looked::None,
        Fit::Unknown => Looked::Unknown,
    }
}

/// The limits on one column. Nothing if no value is within them.
struct Limits<'v> {
    low: Option<Bound<'v>>,
    high: Option<Bound<'v>>,
}

impl<'v> Limits<'v> {
    /// Narrows the range by a condition, and returns false if no row can fulfil it.
    fn add(&mut self, c: &Column, op: Cmp, v: Value<'v>, arena: &'v Arena) -> bool {
        if v.is_null() {
            return false;
        }
        let up = matches!(op, Cmp::Lt | Cmp::Le);
        let (v, inclusive) = match fit(c, &v, arena) {
            Fit::Unknown => return true,
            Fit::Beyond(Ordering::Less) => return up,
            Fit::Beyond(_) => return !up,
            Fit::Value(v, Ordering::Equal) => (v, matches!(op, Cmp::Le | Cmp::Ge)),
            Fit::Value(v, side) => (v, (side == Ordering::Less) == up),
        };
        let at = if up { &mut self.high } else { &mut self.low };
        let key = |v: &Value| {
            let mut k = vec![];
            fundb_store::keys::put_value(&mut k, v, 0);
            k
        };
        let narrower = match &at {
            None => true,
            Some(b) => match key(&v).cmp(&key(&b.value)) {
                Ordering::Equal => b.inclusive && !inclusive,
                o => o.is_lt() == up,
            },
        };
        if narrower {
            *at = Some(Bound {
                value: v,
                inclusive,
            });
        }
        true
    }
}

impl Places {
    fn find<'v>(
        &'v self,
        cx: &mut Context<'_>,
        arena: &'v Arena,
        row: &[Value<'v>],
        out: &mut Vec<Place<'v>>,
    ) -> Result<()> {
        let get = |o: &'v Operand| -> Result<Value<'v>> {
            Ok(match o {
                Operand::Param(_) => o.value(&cx.params, row).copied_to(arena)?,
                o => o.value(&[], row),
            })
        };
        let columns = &self.table.def.columns;
        let mut found: SmallVec<[SmallVec<[Value; 4]>; 1]> = SmallVec::new();
        found.push(SmallVec::new());
        let mut complete = true;
        for (w, &c) in self.equal.iter().zip(&self.columns) {
            let c = &columns[c];
            let one = match w {
                Wanted::Null => Looked::Value(Value::NULL),
                Wanted::One(o) => equal(c, get(o)?, false, arena),
                Wanted::Same(o) => equal(c, get(o)?, true, arena),
                Wanted::List(list) => {
                    let mut values = vec![];
                    let mut known = list.len() * found.len() <= MOST;
                    for o in list {
                        match equal(c, get(o)?, false, arena) {
                            Looked::Value(v) => {
                                let mut key = vec![];
                                fundb_store::keys::put_value(&mut key, &v, 0);
                                values.push((key, v));
                            }
                            Looked::None => {}
                            Looked::Unknown => known = false,
                        }
                    }
                    if !known {
                        complete = false;
                        break;
                    }
                    values.sort_by(|a, b| a.0.cmp(&b.0));
                    values.dedup_by(|a, b| a.0 == b.0);
                    let mut all = SmallVec::new();
                    for f in &found {
                        for (_, v) in &values {
                            let mut f = f.clone();
                            f.push(*v);
                            all.push(f);
                        }
                    }
                    found = all;
                    continue;
                }
            };
            match one {
                Looked::Value(v) => found.iter_mut().for_each(|f| f.push(v)),
                Looked::None => return Ok(()),
                Looked::Unknown => {
                    complete = false;
                    break;
                }
            }
        }
        let mut l = Limits {
            low: None,
            high: None,
        };
        if complete && let Some(&c) = self.columns.get(self.equal.len()) {
            for (op, o) in &self.limits {
                if !l.add(&columns[c], *op, get(o)?, arena) {
                    return Ok(());
                }
            }
        }
        let point = self.point && complete;
        for part in 0..self.table.parts.len() {
            out.extend(found.iter().map(|f| Place {
                part,
                equal: f.clone(),
                low: l.low,
                high: l.high,
                point,
            }));
        }
        if self.reverse {
            out.reverse();
        }
        Ok(())
    }
}

impl Seek for Places {
    fn seek<'v>(
        &'v self,
        cx: &mut Context<'_>,
        arena: &'v Arena,
        row: &[Value<'v>],
        out: &mut Vec<Place<'v>>,
    ) -> Result<()> {
        if self.program.is_empty() {
            return self.find(cx, arena, row, out);
        }
        let mut all = row.to_vec();
        all.resize(self.width, Value::NULL);
        let mut t = fundb_engine::chunk::Table {
            values: &mut all,
            width: self.width,
            end: u32::MAX,
            failed: None,
        };
        // Errors and warnings come when the conditions are checked.
        cx.quietly(|cx| self.program.run(cx, arena, &mut t, &[0]))?;
        if t.failed.is_some() {
            let parts = 0..self.table.parts.len();
            out.extend(parts.map(|part| Place {
                part,
                equal: SmallVec::new(),
                low: None,
                high: None,
                point: false,
            }));
            return Ok(());
        }
        self.find(cx, arena, &all, out)
    }
}
