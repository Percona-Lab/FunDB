//! Ways to find the rows of a table: by its primary key or an index, with conditions that fix the
//! first columns and limit the next one.
//!
//! A path only has to find all rows that count. The conditions are checked on what it finds.

use crate::convert::{Fit, fit};
use crate::expr::{Deps, Expr, Like, Node, OUTER, SESSION};
use crate::front::Front;
use crate::functions::limit_in_utc;
use crate::query::Hinted;
use crate::types::Type;
use fundb_engine::steps::{Place, Seek};
use fundb_engine::{Cmp, Context, Operand, Program, Result};
use fundb_store::catalog::{Column, ColumnType, IndexState};
use fundb_store::keys::Bound;
use fundb_store::table::Table;
use fundb_store::{Arena, Kind, Value};
use jiff::tz::TimeZone;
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

/// How a condition limits a column.
#[derive(Clone, Copy, Debug)]
pub enum Limit<'e> {
    Compare(Cmp, &'e Expr),
    /// The column is LIKE this.
    Like(&'e Like),
}

/// Limits that all have to hold.
type Limited<'e> = Vec<Limit<'e>>;

#[derive(Clone, Debug, Default)]
pub struct Path<'e> {
    /// Nothing for the primary key.
    pub index: Option<usize>,
    /// For the first columns of the key.
    pub equal: Vec<Equal<'e>>,
    /// For the next one. One of them has to hold, unless there are none.
    pub limits: Vec<Limited<'e>>,
    /// The numbers of the conditions that it fulfils.
    pub uses: Vec<usize>,
    /// `equal` is the whole primary key.
    pub point: bool,
    /// There is at most one row for each combination of values.
    pub unique: bool,
    /// The sources that the values are from.
    pub deps: Deps,
    /// The rows come in the order of these columns.
    pub order: Vec<usize>,
    /// If it has the rows of several paths, these.
    pub others: Vec<Path<'e>>,
}

/// What a condition says about a column.
enum Says<'e> {
    Equal(Equal<'e>),
    Limits(Vec<Limited<'e>>),
}

/// Whether values of a type can be looked up among those of a column.
fn comparable(c: &Column, t: &Type) -> bool {
    if c.kind.is_text() {
        return t.is_text();
    }
    !c.kind.is_list() && !t.is_text() || t.is_null()
}

/// Whether texts that begin with the same one lie together in an index.
fn is_ordered_by_beginning(t: &Type) -> bool {
    t.kind == Kind::Bytes
        || t.kind == Kind::String && (t.collation.folds() || t.collation.by_code())
}

/// What a condition says about a column of a table.
fn says<'e>(e: &'e Expr, n: u32, bound: Deps, t: &Table) -> Option<(usize, Says<'e>)> {
    let own = |e: &Expr| {
        e.column()
            .filter(|c| c.source == n)
            .map(|c| c.column as usize)
    };
    let free = |e: &Expr| e.deps & !(bound | OUTER | SESSION) == 0;
    match &e.node {
        Node::Compare(c) => {
            let [l, r] = &c.sides;
            let (column, op, other) = match (own(l), own(r)) {
                (Some(column), _) if free(r) => (column, c.op, r),
                (_, Some(column)) if free(l) => (column, c.op.turned(), l),
                _ => return None,
            };
            if !comparable(&t.def.columns[column], &other.t) {
                return None;
            }
            let says = match op {
                Cmp::Eq if c.null_safe => Says::Equal(Equal::Same(other)),
                Cmp::Eq => Says::Equal(Equal::One(other)),
                Cmp::Ne => return None,
                op => Says::Limits(vec![vec![Limit::Compare(op, other)]]),
            };
            Some((column, says))
        }
        Node::IsNull(x, false) => Some((own(x)?, Says::Equal(Equal::Null))),
        Node::Like(l) => {
            let column = own(&l.of)?;
            let known = free(&l.pattern) && is_ordered_by_beginning(&l.of.t);
            (known && l.of.t.collation == l.collation && !t.def.columns[column].kind.is_list())
                .then(|| (column, Says::Limits(vec![vec![Limit::Like(l)]])))
        }
        // Limits on a column that all have to hold.
        Node::And(l) => {
            let (mut all, mut of) = (vec![], None);
            for e in l {
                let (column, says) = match says(e, n, bound, t) {
                    Some((c, Says::Equal(Equal::One(e)))) => (c, vec![Limit::Compare(Cmp::Eq, e)]),
                    Some((c, Says::Limits(mut l))) if l.len() == 1 => (c, l.remove(0)),
                    _ => continue, // it is checked on the rows
                };
                if of.is_none_or(|of| of == column) {
                    of = Some(column);
                    all.extend(says);
                }
            }
            Some((of?, Says::Limits(vec![all])))
        }
        Node::Or(l) => {
            let (mut list, mut all, mut of) = (vec![], vec![], None);
            for e in l {
                let (column, says) = says(e, n, bound, t)?;
                if of.is_some_and(|of| of != column) {
                    return None;
                }
                of = Some(column);
                match says {
                    Says::Equal(Equal::One(e)) => {
                        list.push(e);
                        all.push(vec![Limit::Compare(Cmp::Eq, e)]);
                    }
                    Says::Limits(l) => all.extend(l),
                    _ => return None,
                }
            }
            let says = if list.len() == all.len() {
                Says::Equal(Equal::List(list))
            } else {
                Says::Limits(all)
            };
            Some((of?, says))
        }
        _ => None,
    }
}

impl<'e> Limit<'e> {
    fn of(&self) -> &'e Expr {
        match self {
            Limit::Compare(_, e) => e,
            Limit::Like(l) => &l.pattern,
        }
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
    if ix.unique {
        // Only entries with a NULL have the primary key too, and there can be several of these.
        let all = columns.len();
        return (columns, Some(all));
    }
    columns.extend(primary.iter().filter(|c| !ix.columns.contains(c)));
    let all = columns.len();
    (columns, Some(all))
}

/// All ways to read source number `n`, for conditions that may use the sources in `bound`. The
/// conditions have numbers.
pub fn paths<'e>(
    n: u32,
    t: &Arc<Table>,
    conditions: &[(usize, &'e Expr)],
    bound: Deps,
    hinted: &Hinted,
) -> Vec<Path<'e>> {
    let said: Vec<Said> = conditions
        .iter()
        .filter_map(|&(i, e)| says(e, n, bound, t).map(|(c, s)| (i, c, s)))
        .collect();
    let usable = |i: &usize| {
        let ix = &t.def.indexes[*i];
        ix.state == IndexState::Public
            && !ix.invisible
            && ix.is_ordinary()
            && !hinted.without.contains(i)
    };
    let indexes = (0..t.def.indexes.len()).filter(usable).map(Some);
    let all = std::iter::once(None).chain(indexes);
    let mut all: Vec<Path> = all.map(|i| path(t, i, &said)).collect();
    if hinted.forced && all.iter().any(Path::is_narrow) {
        all.retain(|p| p.index.is_some() || p.is_narrow());
    }
    all
}

/// The number of a condition, a column, and what the one says about the other.
type Said<'e> = (usize, usize, Says<'e>);

fn path<'e>(t: &Table, index: Option<usize>, said: &[Said<'e>]) -> Path<'e> {
    let (columns, one) = key_columns(t, index);
    let cut = |i: usize| index.is_some_and(|ix| t.def.indexes[ix].prefix(i) > 0);
    let mut p = Path {
        index,
        ..Path::default()
    };
    for (i, &c) in columns.iter().enumerate() {
        let equal = said.iter().filter_map(|(n, of, s)| match s {
            Says::Equal(e) if *of == c => Some((*n, e)),
            _ => None,
        });
        // One value is better than several, and a constant better than what depends on others.
        let Some((n, e)) = equal.min_by_key(|(_, e)| (matches!(e, Equal::List(_)), e.deps() != 0))
        else {
            break;
        };
        p.deps |= e.deps();
        p.equal.push(e.clone());
        // A value of an index that is cut leaves the condition to be checked.
        if !cut(i) {
            p.uses.push(n);
        }
    }
    let used = p.equal.len();
    let filled = |(e, &c): (&Equal, &usize)| {
        matches!(e, Equal::One(_) | Equal::List(_)) || t.def.columns[c].not_null
    };
    p.unique = one.is_some_and(|n| used >= n)
        && p.equal.iter().zip(&columns).all(filled)
        && (0..used).all(|i| !cut(i));
    p.point = index.is_none() && used == columns.len() && used > 0;
    if used < columns.len() {
        for (n, c, s) in said {
            let Says::Limits(l) = s else { continue };
            if *c != columns[used] || l.len() > 1 && !p.limits.is_empty() {
                continue;
            }
            if let ([one], Some(all)) = (&l[..], p.limits.first_mut()) {
                all.extend(one);
            } else {
                p.limits = l.clone();
            }
            p.uses.push(*n);
            p.deps |= l.iter().flatten().fold(0, |d, l| d | l.of().deps);
        }
    }
    let list = |e: &Equal| matches!(e, Equal::List(_));
    let first = p.equal.iter().position(list).unwrap_or(used);
    let whole = (first..columns.len()).take_while(|&i| !cut(i));
    if t.parts.len() == 1 {
        p.order = whole.map(|i| columns[i]).collect();
    }
    p
}

impl Equal<'_> {
    fn deps(&self) -> Deps {
        match self {
            Equal::One(e) | Equal::Same(e) => e.deps,
            Equal::List(l) => l.iter().fold(0, |d, e| d | e.deps),
            Equal::Null => 0,
        }
    }
}

impl<'e> Path<'e> {
    /// One that finds all rows that these find.
    pub fn union(arms: Vec<Path<'e>>, condition: usize) -> Path<'e> {
        Path {
            uses: vec![condition],
            others: arms,
            ..Path::default()
        }
    }

    /// The paths whose rows it has, which is mostly the path itself.
    pub fn arms(&self) -> &[Path<'e>] {
        if self.others.is_empty() {
            return std::slice::from_ref(self);
        }
        &self.others
    }

    /// The columns that have the same value in all rows that come for one row before.
    pub fn fixed(&self, t: &Table) -> Vec<usize> {
        let (columns, _) = key_columns(t, self.index);
        let one = self
            .equal
            .iter()
            .take_while(|e| !matches!(e, Equal::List(_)));
        columns.into_iter().take(one.count()).collect()
    }

    /// Whether all rows that it finds fulfil the conditions that it uses.
    pub fn is_exact(&self, t: &Table) -> bool {
        let whole = |i: usize| self.index.is_none_or(|x| t.def.indexes[x].prefix(i) == 0);
        let limits = || self.limits.iter().flat_map(|l| l.iter());
        self.others.is_empty()
            && (0..self.equal.len() + 1).all(whole)
            && !limits().any(|l| matches!(l, Limit::Like(_)))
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

/// A limit for a column, as `Limit`.
pub enum To {
    Compare(Cmp, Operand),
    /// With the character that takes the meaning from the next one.
    Like(Operand, char),
}

/// Finds the places for a path.
pub struct Places {
    pub table: Arc<Table>,
    /// The columns of the key.
    pub columns: Vec<usize>,
    pub equal: Vec<Wanted>,
    /// One of them has to hold, unless there are none.
    pub limits: Vec<Vec<To>>,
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

/// Whether the values of a column are in UTC and the session has another time zone.
fn is_apart(c: &Column, zone: &TimeZone) -> bool {
    c.kind == ColumnType::Timestamp && *zone != TimeZone::UTC
}

fn equal<'v>(
    c: &Column,
    mut v: Value<'v>,
    null_safe: bool,
    zone: &TimeZone,
    arena: &'v Arena,
) -> Looked<'v> {
    if v.is_null() {
        return if null_safe {
            Looked::Value(v)
        } else {
            Looked::None
        };
    }
    if is_apart(c, zone) {
        let last = limit_in_utc(zone, &v, true);
        v = limit_in_utc(zone, &v, false);
        if v.n != last.n {
            return Looked::Unknown; // the clocks showed it twice, or never
        }
    }
    match fit(c, &v, arena) {
        Fit::Value(v, Ordering::Equal) => Looked::Value(v),
        Fit::Value(..) | Fit::Beyond(_) => Looked::None,
        Fit::Unknown => Looked::Unknown,
    }
}

/// The limits on one column. Nothing if no value is within them.
#[derive(Clone, Copy, Default)]
struct Limits<'v> {
    low: Option<Bound<'v>>,
    high: Option<Bound<'v>>,
}

impl<'v> Limits<'v> {
    /// Narrows the range by a condition, and returns false if no row can fulfil it.
    fn add(
        &mut self,
        c: &Column,
        op: Cmp,
        mut v: Value<'v>,
        zone: &TimeZone,
        arena: &'v Arena,
    ) -> bool {
        if v.is_null() {
            return false;
        }
        let up = matches!(op, Cmp::Lt | Cmp::Le);
        if is_apart(c, zone) {
            if op == Cmp::Eq {
                return self.add(c, Cmp::Le, v, zone, arena)
                    && self.add(c, Cmp::Ge, v, zone, arena);
            }
            v = limit_in_utc(zone, &v, up);
        }
        let (v, inclusive) = match fit(c, &v, arena) {
            Fit::Unknown => return true,
            Fit::Value(v, Ordering::Equal) if op == Cmp::Eq => {
                self.narrow(Bound::new(v, true), false);
                self.narrow(Bound::new(v, true), true);
                return true;
            }
            _ if op == Cmp::Eq => return false,
            Fit::Beyond(Ordering::Less) => return up,
            Fit::Beyond(_) => return !up,
            Fit::Value(v, Ordering::Equal) => (v, matches!(op, Cmp::Le | Cmp::Ge)),
            Fit::Value(v, side) => (v, (side == Ordering::Less) == up),
        };
        self.narrow(Bound::new(v, inclusive), up);
        true
    }

    fn narrow(&mut self, b: Bound<'v>, up: bool) {
        let at = if up { &mut self.high } else { &mut self.low };
        let narrower = match &at {
            None => true,
            Some(old) => match b.place().cmp(&old.place()) {
                Ordering::Equal => old.inclusive && !b.inclusive,
                o => o.is_lt() == up,
            },
        };
        if narrower {
            *at = Some(b);
        }
    }

    /// Narrows it to the texts that are LIKE a pattern, as far as it has no wildcards.
    fn add_like(&mut self, pattern: Value<'v>, escape: char, arena: &'v Arena) -> Result<bool> {
        if pattern.is_null() {
            return Ok(false);
        }
        let Some(s) = beginning(pattern.s, escape).filter(|s| !s.is_empty()) else {
            return Ok(true);
        };
        let b = Bound {
            value: Value {
                s: arena.copy(&s)?,
                ..pattern
            },
            inclusive: true,
            begins: true,
        };
        self.narrow(b, false);
        self.narrow(b, true);
        Ok(true)
    }

    fn from(&self) -> Vec<u8> {
        self.low.map_or(vec![], |b| b.place())
    }

    fn to(&self) -> Vec<u8> {
        let mut key = self.high.map_or(vec![0xff], |b| b.place());
        key.push(0xff);
        key
    }
}

/// The text before the first wildcard of a pattern.
fn beginning(pattern: &[u8], escape: char) -> Option<Vec<u8>> {
    let escape = u8::try_from(escape as u32).ok()?;
    let escape = if escape == 0 { b'\\' } else { escape };
    if matches!(escape, b'%' | b'_') || escape >= 0x80 {
        return None;
    }
    let (mut out, mut rest) = (vec![], pattern.iter().copied().peekable());
    while let Some(c) = rest.next() {
        match c {
            b'%' | b'_' => break,
            c if c == escape && rest.peek().is_some() => out.extend(rest.next()),
            c => out.push(c),
        }
    }
    Some(out)
}

/// Brings ranges in order and joins those that overlap.
fn apart(mut all: Vec<Limits>) -> Vec<Limits> {
    if all.len() < 2 {
        return all;
    }
    all.sort_by_cached_key(Limits::from);
    let mut out: Vec<Limits> = vec![];
    for l in all {
        match out.last_mut() {
            Some(last) if last.to() >= l.from() => {
                if l.to() > last.to() {
                    last.high = l.high;
                }
            }
            _ => out.push(l),
        }
    }
    out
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
        let zone = &cx.front::<Front>()?.zone;
        let mut found: SmallVec<[SmallVec<[Value; 4]>; 1]> = SmallVec::new();
        found.push(SmallVec::new());
        let mut complete = true;
        for (w, &c) in self.equal.iter().zip(&self.columns) {
            let c = &columns[c];
            let one = match w {
                Wanted::Null => Looked::Value(Value::NULL),
                Wanted::One(o) => equal(c, get(o)?, false, zone, arena),
                Wanted::Same(o) => equal(c, get(o)?, true, zone, arena),
                Wanted::List(list) => {
                    let mut values = vec![];
                    let mut known = list.len() * found.len() <= MOST;
                    for o in list {
                        match equal(c, get(o)?, false, zone, arena) {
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
        let mut limits = vec![Limits::default()];
        if let (true, Some(&c)) = (
            complete && !self.limits.is_empty(),
            self.columns.get(self.equal.len()),
        ) {
            limits.clear();
            'arms: for arm in &self.limits {
                let mut l = Limits::default();
                for to in arm {
                    let any = match to {
                        To::Compare(op, o) => l.add(&columns[c], *op, get(o)?, zone, arena),
                        To::Like(o, escape) => l.add_like(get(o)?, *escape, arena)?,
                    };
                    if !any {
                        continue 'arms;
                    }
                }
                limits.push(l);
            }
            limits = apart(limits);
        }
        let point = self.point && complete;
        for part in 0..self.table.parts.len() {
            for f in &found {
                out.extend(limits.iter().map(|l| Place {
                    part,
                    equal: f.clone(),
                    low: l.low,
                    high: l.high,
                    point,
                }));
            }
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
