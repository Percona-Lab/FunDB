//! INSERT, REPLACE, UPDATE and DELETE.

use crate::bind::bare;
use crate::convert::{assign_in, bad_null, default_in, largest, usual};
use crate::emit::{Layout, Leaf};
use crate::error::{code, error, unknown_column, unsupported};
use crate::expr::{Build, Expr, Node, SOURCES, SUBQUERY};
use crate::front::{Cx, Front, first};
use crate::functions::{at_start, to_session};
use crate::links::Does;
use crate::path::{Path, paths};
use crate::plan::{Aim, Needs, Planner, appended, one_row};
use crate::query::{Block, Hinted, Source, SourceColumn};
use crate::rules::{COMPUTED, Given, Row, Rules, computed, is_computed};
use crate::scope::{Binder, FIELDS, ORDER, Scope, WHERE, written};
use crate::stage::Stage;
use crate::statement::output;
use crate::through::{
    Base, Checks, Made, Reader, deleted, is_open, not_updatable, open_view, reader,
};
use crate::types::Type;
use crate::value::{number_in, truth};
use fundb_engine::steps::{self, Clash, Counts, OnDuplicate, Target};
use fundb_engine::{Error, Node as Plan, Op, Operand, Program, Raised, Reg, Result, Work};
use fundb_parser::{
    Assignment, ByItem, ColumnName, DefaultExpr, DeleteStmt, Expr as Ast, InsertStmt, Join, Limit,
    ResultSet, SelectStmtKind, TableRefsClause, UpdateStmt,
};
use fundb_store::accounts::privilege as p;
use fundb_store::catalog::{self, ColumnType};
use fundb_store::table::Table;
use fundb_store::{Access, Arena, Failure, Kind, RowLock, Value};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A statement that changes rows, with its names looked up.
pub enum Change {
    Insert(Box<Insert>),
    Update(Box<Update>),
    Delete(Box<Block>, Vec<usize>),
}

pub struct Insert {
    table: Arc<Table>,
    /// The columns that get values.
    columns: Vec<usize>,
    from: From,
    clash: How,
    /// Has the subqueries of the values. Its sources are the table, the new row and the columns
    /// of the query.
    block: Block,
    ignore: bool,
    rules: Rules,
    /// Of the view that it names.
    checks: Option<Checks>,
}

/// What the answer to an INSERT depends on besides the numbers of rows.
#[derive(Clone, Copy, Debug)]
pub struct Inserts {
    /// The table has a column with AUTO_INCREMENT that can be seen.
    pub numbered: bool,
    /// It was written with one row.
    pub single: bool,
    pub ignore: bool,
    pub replace: bool,
    /// ON DUPLICATE KEY UPDATE.
    pub update: bool,
}

enum From {
    Rows(Vec<Vec<Expr>>),
    Query(Box<Block>),
}

enum How {
    Fail,
    Ignore,
    Replace,
    /// What the columns get, with the row that is there as source 0, the new one as source 1, and
    /// the values that the query has behind those of the row as the columns of source 2.
    Update(Set, Vec<u32>),
}

/// Columns and their new values.
type Set = Vec<(usize, Expr)>;

pub struct Update {
    block: Block,
    ignore: bool,
    /// The source, the column and its value.
    set: Vec<(usize, usize, Expr)>,
    /// Of the sources that change.
    rules: BTreeMap<usize, Rules>,
    /// Of sources that were views.
    checks: BTreeMap<usize, Checks>,
}

/// Whether a row of a target can come several times.
fn repeats(b: &Block) -> bool {
    b.sources.iter().filter(|s| s.stands.is_none()).count() > 1
}

impl Change {
    /// Changes the queries in it into equal ones with better plans.
    pub fn rewrite(&mut self, build: &mut Build) {
        match self {
            Change::Insert(x) => {
                let mut values: Vec<&mut Expr> = vec![];
                match &mut x.from {
                    From::Query(b) => build.rewrite(b, &mut []),
                    From::Rows(rows) => values.extend(rows.iter_mut().flatten()),
                }
                if let How::Update(set, _) = &mut x.clash {
                    values.extend(set.iter_mut().map(|s| &mut s.1));
                }
                values.extend(x.checks.iter_mut().flat_map(|c| &mut c.list));
                if !x.block.subqueries.is_empty() {
                    build.rewrite(&mut x.block, &mut values);
                }
            }
            Change::Update(x) => {
                let mut values: Vec<&mut Expr> = x.set.iter_mut().map(|s| &mut s.2).collect();
                values.extend(x.checks.values_mut().flat_map(|c| &mut c.list));
                build.rewrite(&mut x.block, &mut values);
            }
            Change::Delete(b, _) => build.rewrite(b, &mut []),
        }
    }

    /// The query whose rows it works on.
    pub fn query(&mut self) -> Option<&mut Block> {
        match self {
            Change::Insert(x) => match &mut x.from {
                From::Rows(_) => None,
                From::Query(b) => Some(b),
            },
            Change::Update(x) => Some(&mut x.block),
            Change::Delete(b, _) => Some(b),
        }
    }

    pub fn inserts(&self) -> Option<Inserts> {
        let Change::Insert(x) = self else {
            return None;
        };
        let columns = &x.table.def.columns;
        Some(Inserts {
            numbered: columns.iter().any(|c| c.auto_increment && !c.hidden),
            single: matches!(&x.from, From::Rows(r) if r.len() == 1),
            ignore: x.ignore,
            replace: matches!(x.clash, How::Replace),
            update: matches!(x.clash, How::Update(..)),
        })
    }
}

/// What a function needs to know of a column that gets a value.
pub const ADJUST: i64 = 1;
const NUMBERED: i64 = 2;
/// The value comes unchanged from a VARCHAR column to another one.
const COPIED: i64 = 4;
/// It is of the only row of an INSERT, or of ON DUPLICATE KEY UPDATE after that or after a query.
/// MySQL never replaces a NULL there.
const ALONE: i64 = 8;

/// The scale of the NULL that stands for DEFAULT if the column has none. The error is that of the
/// column, after those of the columns before it.
const LACKING: u8 = 1;

pub fn about(table: usize, column: usize, flags: i64) -> Expr {
    Expr::info((table as i64) << 32 | (column as i64) << 8 | flags)
}

fn column_of<'f>(f: &'f Front, about: &Value) -> Result<&'f catalog::Column> {
    let (t, c) = (about.n as usize >> 32, (about.n as u32 >> 8) as usize);
    let t = f.tables.get(t);
    t.and_then(|t| t.def.columns.get(c))
        .ok_or(Error::Plan("no such column"))
}

/// Converts a value for a column.
pub fn store<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let c = column_of(cx.front::<Front>()?, &a[1])?;
    let flags = a[1].n as i64;
    let mut v = a[0];
    if v.is_null() && v.scale == LACKING {
        return lacking(cx, arena, &a[1..]);
    }
    if v.is_null() && v.scale == COMPUTED {
        return Ok(v);
    }
    if flags & NUMBERED != 0 {
        // NULL and 0 ask for the next number.
        if v.is_text() {
            v = number_in(&v, arena);
        }
        let zero = !v.is_text() && !truth(&v) && !cx.front::<Front>()?.modes.zero_id;
        if v.is_null() || zero {
            return Ok(Value::NULL);
        }
    }
    if v.is_null() && flags & ALONE != 0 && c.not_null {
        return Err(bad_null(c));
    }
    let row = cx.row_number();
    if flags & COPIED != 0
        && let Some(s) = cut(c, &v)
    {
        let text = format!("Data truncated for column '{}' at row {row}", c.name);
        if flags & ADJUST == 0 {
            return Err(error(1265, text));
        }
        cx.warn(1265, text);
        v.s = s;
    }
    assign_in(cx, c, &v, (row, flags & ADJUST != 0), arena).map_err(|e| match e {
        // Only this error names the table too.
        Error::Raised(e) if e.code == code::INVALID_JSON => {
            let table = table_of(cx, &a[1]);
            error(
                e.code,
                e.text.replace("column '", &format!("column '{table}.")),
            )
        }
        e => e,
    })
}

fn table_of(cx: &Cx, about: &Value) -> String {
    let f = cx.front::<Front>().ok();
    let table = f.and_then(|f| f.tables.get(about.n as usize >> 32));
    table.map_or(String::new(), |t| t.name.clone())
}

/// The part of a text that there is room for, if that is not all.
fn cut<'a>(c: &catalog::Column, v: &Value<'a>) -> Option<&'a [u8]> {
    let most = c.length as usize;
    if v.s.len() <= most {
        return None;
    }
    if c.binary {
        return Some(&v.s[..most]);
    }
    let (end, _) = std::str::from_utf8(v.s).ok()?.char_indices().nth(most)?;
    Some(&v.s[..end])
}

/// COPIED, if a value is one of a column like this one.
fn copies(c: &catalog::Column, e: &Expr) -> i64 {
    let kind = if c.binary { Kind::Bytes } else { Kind::String };
    let copied = c.kind == ColumnType::Varchar && e.t.varying && e.t.kind == kind;
    if copied && e.column().is_some() {
        COPIED
    } else {
        0
    }
}

/// The value of a column for which neither the statement nor the definition has one.
fn lacking<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let f = cx.front::<Front>()?;
    let c = column_of(f, &a[0])?;
    let text = format!("Field '{}' doesn't have a default value", c.name);
    if a[0].n as i64 & ADJUST == 0 {
        return Err(error(1364, text));
    }
    if first(cx, -1 - a[0].n as i64)? {
        cx.warn(1364, text);
    }
    default_in(c, arena)
}

fn left_out(cx: &mut Cx, e: &Failure) {
    if let Failure::Duplicate(d) = e {
        cx.warn(1062, crate::error::duplicate_row(d));
    }
}

/// Whether the store can change rows of a table as its definition wants it.
fn check_table(t: &Table, alias: &str, what: &str) -> Result<()> {
    let d = &t.def;
    if d.view.is_some() || d.sequence.is_some() {
        return Err(not_updatable(alias, what));
    }
    let lacks = [
        (!d.triggers.is_empty(), "triggers"),
        (d.versioning.is_some() || d.period.is_some(), "periods"),
        (!d.fulltext.is_empty(), "FULLTEXT indexes"),
    ];
    for (is, name) in lacks {
        if is {
            return Err(unsupported(format!("changes of tables with {name}")));
        }
    }
    Ok(())
}

fn is_default(e: &Ast) -> bool {
    matches!(bare(e), Ast::Default(d) if d.name.is_none())
}

/// A generated column gets no value but DEFAULT.
fn allow_generated(t: &Table, column: usize, default: bool) -> Result<()> {
    let c = &t.def.columns[column];
    if c.generated.is_empty() || default {
        return Ok(());
    }
    let (c, t) = (&c.name, &t.name);
    Err(error(
        3105,
        format!("The value specified for generated column '{c}' in table '{t}' is not allowed."),
    ))
}

/// The time of the statement as a column stores it.
fn now_for(b: &Build, c: &catalog::Column) -> Expr {
    at_start(b, c.scale, c.kind == ColumnType::Timestamp)
}

fn no_default(c: &catalog::Column) -> Error {
    error(
        1364,
        format!("Field '{}' doesn't have a default value", c.name),
    )
}

/// The DEFAULT of a column as expressions have it, or nothing if it has none.
fn default_value(b: &Build, c: &catalog::Column) -> Result<Option<Expr>> {
    let e = default_of(b, c)?;
    Ok(match e {
        Some(e)
            if b.zoned
                && c.kind == ColumnType::Timestamp
                && !e.value().is_some_and(|v| is_computed(&v)) =>
        {
            Some(b.session(e.t, to_session, vec![e], 0))
        }
        e => e,
    })
}

/// The DEFAULT of a column as it is stored, or nothing if it has none.
fn default_of(b: &Build, c: &catalog::Column) -> Result<Option<Expr>> {
    if !c.default_expr.is_empty() || !c.generated.is_empty() {
        return Ok(Some(computed()));
    }
    if c.default_now {
        return Ok(Some(now_for(b, c)));
    }
    Ok(match &c.default {
        Some(v) => Some(Expr::constant(&v.get())),
        None if c.not_null => None,
        None => Some(Expr::null()),
    })
}

impl Binder<'_> {
    /// DEFAULT(column).
    pub fn default_named(&mut self, x: &DefaultExpr) -> Result<Expr> {
        let Some(name) = &x.name else {
            return Err(unsupported("DEFAULT at this place"));
        };
        let place = self.place_of(name);
        let (s, c) = place.ok_or_else(|| unknown_column(&written(name), self.scope().clause))?;
        self.found(self.scopes.len() - 1, (s, c));
        self.note_name(x.pos);
        let source = &self.scope().block.sources[s as usize];
        let found = match source.definition() {
            Some(d) => Some(d.columns[c as usize].clone()),
            None => Base::of(source, c).map(|b| b.table.def.columns[b.column].clone()),
        };
        let Some(c) = &found else {
            return Err(unsupported("DEFAULT() for this column"));
        };
        if !c.default_expr.is_empty() {
            let text = "DEFAULT function cannot be used with default value expressions";
            return Err(error(3773, text));
        }
        if !c.generated.is_empty() {
            return Err(no_default(c));
        }
        default_value(&self.build, c)?.ok_or_else(|| no_default(c))
    }

    /// Adds the tables that a statement changes or reads to a new query.
    /// Each of these needs one of the privileges `need`.
    fn target(&mut self, refs: &TableRefsClause, need: u64) -> Result<()> {
        let mut s = Scope::default();
        (s.block.locking, s.block.lock, s.block.guard) = (true, RowLock::Wait, false);
        self.scopes.push(s);
        self.need = need;
        let done = match &refs.table_refs {
            Some(j) => self.from(j),
            None => Ok(()),
        };
        self.need = p::SELECT;
        self.clause(FIELDS);
        done
    }

    /// Checks the tables that a statement only reads, which those are not that `is` has.
    fn only_read(&self, is: impl Fn(usize) -> bool) -> Result<()> {
        let all = self
            .scopes
            .last()
            .into_iter()
            .flat_map(|s| &s.block.sources);
        for (i, s) in all.enumerate() {
            if !is(i)
                && let Some(g) = self.guard_of(s)
            {
                g.need(p::SELECT)?;
            }
        }
        Ok(())
    }

    fn popped(&mut self, done: Result<()>) -> Result<Block> {
        let s = self.scopes.pop().unwrap_or_default();
        done.map(|()| s.block)
    }

    fn which(
        &mut self,
        condition: &Option<Ast>,
        order: &[ByItem],
        limit: Option<&Limit>,
    ) -> Result<()> {
        if let Some(w) = condition {
            self.clause(WHERE);
            let list = self.conjuncts(w)?;
            self.scope().block.conditions.extend(list);
        }
        self.clause(ORDER);
        for o in order {
            let e = self.expr(&o.expr)?;
            self.scope().block.order.push((e, o.desc));
        }
        self.limits(limit)
    }

    /// The error for a table of `information_schema` if the account may not see all.
    fn is_stored(&self, s: &Source) -> Result<()> {
        match self.variables.rights() {
            Some(r) if *s.schema == *crate::listing::SCHEMA => Err(r.denied_schema(&s.schema)),
            _ => Ok(()),
        }
    }

    /// Whoever changes rows through a view needs the right for the table below it, too.
    fn may_below(&self, view: Option<&Arc<Table>>, t: &Table, set: u64) -> Result<()> {
        match (view, self.guard(&t.schema, &t.name)) {
            (Some(v), Some(g)) if !g.has(set, true) => Err(crate::views::invalid(v)),
            _ => Ok(()),
        }
    }

    /// The source and the column that a name in SET is for, and what that is of a table.
    fn assigned(
        &mut self,
        a: &Assignment,
        before: &[(usize, u32, Base)],
    ) -> Result<(usize, u32, Base)> {
        let Some((s, c)) = self.place_of(&a.column) else {
            self.column(&a.column)?; // for the error
            return Err(unknown_column(&written(&a.column), FIELDS));
        };
        let source = &self.scopes[self.scopes.len() - 1].block.sources[s as usize];
        self.is_stored(source)?;
        let same = before.iter().filter(|b| b.0 == s as usize).map(|b| &b.2);
        let name = a.column.name.o().as_str();
        let base = Base::changed(source, (&name, c), same)?;
        if let Some(g) = self.guard_of(source) {
            g.need_column(p::UPDATE, &source.columns[c as usize].name)?;
        }
        self.may_below(source.view.as_ref(), &base.table, p::UPDATE)?;
        Ok((s as usize, c, base))
    }

    fn value_for(&mut self, c: &catalog::Column, e: &Ast) -> Result<Expr> {
        if !is_default(e) {
            let e = self.stored(e)?;
            return Ok(self.build.for_column(e, c.kind));
        }
        match default_value(&self.build, c)? {
            Some(e) => Ok(e),
            None if self.build.modes.strict && c.kind != ColumnType::Enum => Err(no_default(c)),
            None => Ok(Expr::constant(&usual(c)?.get())),
        }
    }

    /// DEFAULT for a column of a new row. If there is none, it is an error of the row.
    fn default_in_row(&mut self, c: &catalog::Column) -> Result<Expr> {
        if c.auto_increment {
            return Ok(Expr::null());
        }
        match default_value(&self.build, c)? {
            Some(e) => Ok(e),
            None if self.build.modes.strict && c.kind != ColumnType::Enum => {
                let v = Value::number_of(Kind::Null, LACKING, 0);
                Ok(Expr::constant(&v))
            }
            None => Ok(Expr::constant(&usual(c)?.get())),
        }
    }

    pub fn update(&mut self, x: &UpdateStmt) -> Result<Change> {
        if !x.returning.is_empty() {
            return Err(unsupported("this form of UPDATE"));
        }
        let before = match &x.with {
            Some(w) => self.with(w)?,
            None => self.with.len(),
        };
        let (mut places, mut values, mut rules) = (vec![], vec![], BTreeMap::new());
        let several = |j: &Join| j.right.is_some();
        let several = x.table_refs.table_refs.as_deref().is_some_and(several);
        let need = p::UPDATE | if several { p::SELECT } else { 0 };
        let done = self.target(&x.table_refs, need).and_then(|()| {
            if let [s] = &self.scopes[self.scopes.len() - 1].block.sources[..]
                && !is_open(s)
            {
                self.is_stored(s)?;
                return Err(not_updatable(&s.alias, "UPDATE"));
            }
            for a in &x.list {
                let place = self.assigned(a, &places)?;
                let (s, t, c) = (place.0, &place.2.table, place.2.column);
                check_table(t, &t.name, "UPDATE")?;
                allow_generated(t, c, is_default(&a.expr))?;
                values.push(self.value_for(&t.def.columns[c], &a.expr)?);
                if let Entry::Vacant(v) = rules.entry(s) {
                    v.insert(self.rules(&t.name, &t.def)?);
                }
                places.push(place);
            }
            self.only_read(|s| rules.contains_key(&s))?;
            let order = x.order.as_ref().map_or(&[][..], |o| &o.items);
            self.which(&x.where_, order, x.limit.as_deref())
        });
        self.with.truncate(before);
        let mut block = self.popped(done)?;
        for p in &places {
            check_reads(&block, p.0, &p.2.table, "UPDATE")?;
        }
        // What the views read takes their place.
        let (mut now, mut checks) = (BTreeMap::new(), BTreeMap::<usize, Checks>::new());
        for &i in rules.keys() {
            if block.sources[i].view.is_none() {
                continue;
            }
            let others = checks.values_mut().flat_map(|c| &mut c.list);
            let mut more: Vec<&mut Expr> = values.iter_mut().chain(others).collect();
            let (columns, check) = open_view(&mut block, i, &mut more)?;
            let place = places.iter().find(|p| p.0 == i);
            let source = place.and_then(|p| columns[p.1 as usize].column());
            let source = source.ok_or(Error::Plan("a target that is no table"))?;
            now.insert(i, source.source as usize);
            if let Some(c) = check {
                checks.insert(source.source as usize, c);
            }
        }
        let source = |i: usize| now.get(&i).copied().unwrap_or(i);
        let rules = rules.into_iter().map(|(i, r)| (source(i), r)).collect();
        let places = places.iter().map(|p| (source(p.0), p.2.column));
        let set: Vec<_> = places.zip(values).map(|((s, c), e)| (s, c, e)).collect();
        let ignore = x.ignore_err;
        let rules: BTreeMap<usize, Rules> = rules;
        let mut own = vec![];
        for &i in rules.keys() {
            if let Some(t) = block.sources[i].table() {
                let columns = set.iter().filter(|s| s.0 == i).map(|s| s.1);
                own.push(Does::new(t, [false; 2], columns));
            }
        }
        self.link(own, ignore, rules.len())?;
        Ok(Change::Update(Box::new(Update {
            block,
            ignore,
            set,
            rules,
            checks,
        })))
    }

    pub fn delete(&mut self, x: &DeleteStmt) -> Result<Change> {
        if !x.returning.is_empty() {
            return Err(unsupported("this form of DELETE"));
        }
        let before = match &x.with {
            Some(w) => self.with(w)?,
            None => self.with.len(),
        };
        let mut from = vec![0];
        let need = p::DELETE | if x.is_multi_table { p::SELECT } else { 0 };
        let done = self.target(&x.table_refs, need).and_then(|()| {
            if let (true, Some(list)) = (x.is_multi_table, &x.tables) {
                from.clear();
                for n in &list.tables {
                    let (name, schema) = (n.name.o().as_str(), n.schema.o().as_str());
                    let is = |s: &Source| {
                        *s.alias == *name && (schema.is_empty() || *s.schema == *schema)
                    };
                    let Some(i) = self.scope().block.sources.iter().position(is) else {
                        let text = format!("Unknown table '{name}' in MULTI DELETE");
                        return Err(error(1109, text));
                    };
                    from.push(i);
                }
            }
            for &i in &from {
                let s = &self.scopes[self.scopes.len() - 1].block.sources[i];
                self.is_stored(s)?;
                let t = deleted(s)?;
                if let Some(g) = self.guard_of(s) {
                    g.need(p::DELETE)?;
                }
                self.may_below(s.view.as_ref(), t, p::DELETE)?;
                check_table(t, &s.alias, "DELETE")?;
            }
            self.only_read(|s| from.contains(&s))?;
            let order = x.order.as_ref().map_or(&[][..], |o| &o.items);
            self.which(&x.where_, order, x.limit.as_deref())
        });
        self.with.truncate(before);
        let mut block = self.popped(done)?;
        for &i in &from {
            let t = deleted(&block.sources[i])?.clone();
            check_reads(&block, i, &t, "DELETE")?;
        }
        for &i in &from {
            if block.sources[i].view.is_some() {
                open_view(&mut block, i, &mut [])?;
            }
        }
        let tables = from.iter().filter_map(|&i| block.sources[i].table());
        let own = tables.map(|t| Does::new(t, [false, true], []));
        self.link(own.collect(), x.ignore_err, 0)?;
        Ok(Change::Delete(Box::new(block), from))
    }

    pub fn insert(&mut self, x: &InsertStmt) -> Result<Change> {
        if !x.returning.is_empty() || !x.partition_names.is_empty() {
            return Err(unsupported("this form of INSERT"));
        }
        let Some(refs) = &x.table else {
            return Err(unsupported("this form of INSERT"));
        };
        let mut made = None;
        let need = p::INSERT | if x.is_replace { p::DELETE } else { 0 };
        let done = self
            .target(refs, need)
            .and_then(|()| self.insert_into(x).map(|i| made = Some(i)));
        let block = self.popped(done)?;
        let mut made = made.ok_or(Error::Plan("no INSERT"))?;
        let several = !matches!(&made.from, From::Rows(r) if r.len() == 1);
        check_own_reads(&block, &made.table, several)?;
        made.block = block;
        let set = match &made.clash {
            How::Update(set, _) => &set[..],
            _ => &[],
        };
        let columns = set.iter().map(|s| s.0);
        let own = Does::new(&made.table, [true, x.is_replace], columns);
        self.link(vec![own], x.ignore_err, 1)?;
        Ok(Change::Insert(Box::new(made)))
    }

    fn insert_into(&mut self, x: &InsertStmt) -> Result<Insert> {
        let source = &self.scopes[self.scopes.len() - 1].block.sources[0];
        self.is_stored(source)?;
        let mut view = None;
        let named = source.view.clone();
        if named.is_some() {
            let mut given = vec![];
            for n in &x.columns {
                let place = self.place_of(n);
                given.push(place.ok_or_else(|| unknown_column(&written(n), FIELDS))?.1);
            }
            let b = std::mem::take(&mut self.scope().block);
            let listed = !x.columns.is_empty() || x.lists.iter().any(|l| l.is_empty());
            let mut made = self.inserted(b, listed.then_some(&given))?;
            self.scope().block = std::mem::take(&mut made.block);
            self.scope().block.sources.push(made.source.clone());
            self.scope().visible = None;
            view = Some(made);
        }
        let source = self.scope().block.sources[0].clone();
        let Some(table) = source.table().cloned() else {
            return Err(not_updatable(&source.alias, "INSERT"));
        };
        let also = [
            (x.is_replace, p::DELETE),
            (!x.on_duplicate.is_empty(), p::UPDATE),
        ];
        let also = also.iter().filter(|m| m.0).map(|m| m.1);
        for set in also.chain([p::INSERT]) {
            self.may_below(named.as_ref(), &table, set)?;
        }
        check_table(&table, &table.name, "INSERT")?;
        if *x.row_alias.o().as_str() == *table.name {
            let text = format!("Not unique table/alias: '{}'", table.name);
            return Err(error(1066, text));
        }
        let mut columns = vec![];
        for n in &x.columns {
            let Some((_, c)) = self.place_of(n) else {
                return Err(unknown_column(&written(n), FIELDS));
            };
            if columns.contains(&(c as usize)) {
                let text = format!("Column '{}' specified twice", n.name.o().as_str());
                return Err(error(1110, text));
            }
            columns.push(c as usize);
        }
        if let (true, Some(v)) = (x.columns.is_empty(), &view) {
            columns.clone_from(&v.columns);
        } else if x.columns.is_empty() {
            let all = table.def.columns.iter().enumerate();
            columns.extend(
                all.filter(|(_, c)| !c.hidden && !c.invisible)
                    .map(|(i, _)| i),
            );
        }
        if let Some(g) = self.guard_of(&source) {
            for &c in &columns {
                let done = g.need_column(p::INSERT, &source.columns[c].name);
                done.map_err(|e| match x.columns.is_empty() {
                    true => g.denied(p::INSERT),
                    false => e,
                })?;
            }
            let more = [
                (x.is_replace, p::DELETE),
                (!x.on_duplicate.is_empty(), p::UPDATE),
            ];
            for (_, set) in more.iter().filter(|m| m.0) {
                g.need(*set)?;
            }
        }
        let names = &x.column_aliases;
        if !names.is_empty() && names.len() != columns.len() {
            return Err(crate::scope::other_names());
        }
        for (i, n) in names.iter().enumerate() {
            if let Some(first) = names[..i].iter().find(|o| o.l() == n.l()) {
                let text = format!("Duplicate column name '{}'", first.o().as_str());
                return Err(error(1060, text));
            }
        }
        let miscount = |row: usize| {
            let text = format!("Column count doesn't match value count at row {row}");
            error(1136, text)
        };
        // VALUES ROW(...) is the same as VALUES (...). MySQL takes no notice of ORDER BY and LIMIT.
        let rows = match &x.select {
            Some(ResultSet::Select(s)) if s.kind == SelectStmtKind::Values && s.with.is_none() => {
                Some(s.lists.iter().map(|r| &r.values[..]).collect::<Vec<_>>())
            }
            Some(_) => None,
            None => Some(x.lists.iter().map(|l| &l[..]).collect()),
        };
        let mut from = if let (Some(q), None) = (&x.select, &rows) {
            let parts = self.in_from(|b| b.query(q))?;
            let block = self.whole(parts)?;
            if block.out.len() != columns.len() {
                return Err(miscount(1));
            }
            for &c in &columns {
                allow_generated(&table, c, false)?;
            }
            From::Query(Box::new(block))
        } else {
            let lists = rows.unwrap_or_default();
            let mut rows = vec![];
            if lists.iter().all(|l| l.is_empty()) && x.columns.is_empty() {
                columns.clear();
            }
            for (i, list) in lists.iter().enumerate() {
                if list.len() != columns.len() {
                    return Err(miscount(i + 1));
                }
                let mut row = Vec::with_capacity(list.len());
                for (e, &c) in list.iter().zip(&columns) {
                    let column = &table.def.columns[c];
                    allow_generated(&table, c, is_default(e))?;
                    let e = match is_default(e) {
                        true => self.default_in_row(column)?,
                        false => {
                            let e = self.stored(e)?;
                            self.build.for_column(e, column.kind)
                        }
                    };
                    row.push(e);
                }
                rows.push(row);
            }
            From::Rows(rows)
        };
        let clash = if x.is_replace {
            How::Replace
        } else if !x.on_duplicate.is_empty() {
            let (set, more) = self.on_duplicate(x, &table, &columns, &mut from)?;
            How::Update(set, more)
        } else if x.ignore_err {
            How::Ignore
        } else {
            How::Fail
        };
        if x.ignore_err && matches!(clash, How::Update(..)) {
            return Err(unsupported("INSERT IGNORE ... ON DUPLICATE KEY UPDATE"));
        }
        if let Some(v) = view
            .as_ref()
            .filter(|_| self.build.modes.strict && !x.ignore_err)
        {
            for (i, c) in table.def.columns.iter().enumerate() {
                let given = columns.contains(&i) || c.auto_increment || c.hidden;
                let usual = c.kind == ColumnType::Enum;
                if !given && !usual && default_of(&self.build, c)?.is_none() {
                    return Err(v.lacks());
                }
            }
        }
        let rules = self.rules(&table.name, &table.def)?;
        Ok(Insert {
            checks: view.and_then(|v| v.checks),
            rules,
            table,
            columns,
            from,
            clash,
            block: Block::default(),
            ignore: x.ignore_err,
        })
    }

    /// Binds a query that does not see the present one.
    fn in_from<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let was = std::mem::replace(&mut self.scope().closed, true);
        let done = f(self);
        self.scope().closed = was;
        done
    }

    /// A column of the table that an INSERT changes.
    pub fn target_column(&mut self, n: &ColumnName) -> Result<usize> {
        let name = n.name.l().as_str();
        let (table, schema) = (n.table.o().as_str(), n.schema.o().as_str());
        let s = &self.scope().block.sources[0];
        let of = table.is_empty() || s.is_named(None, &table, &schema);
        let same = |c: &SourceColumn| of && !c.hidden && c.name.to_lowercase() == name;
        let found = s.columns.iter().position(same);
        found.ok_or_else(|| unknown_column(&written(n), FIELDS))
    }

    fn on_duplicate(
        &mut self,
        x: &InsertStmt,
        table: &Arc<Table>,
        given: &[usize],
        from: &mut From,
    ) -> Result<(Set, Vec<u32>)> {
        // Nobody can name the new row if it has no alias.
        let alias = match x.row_alias.is_empty() {
            true => "\0".into(),
            false => x.row_alias.o().as_str().into_owned(),
        };
        let mut added = self.source_of(table, &alias)?;
        added.schema = "".into();
        let own = added.columns.len() as u32;
        let mut visible: Vec<(u32, u32)> = (0..own).map(|c| (0, c)).collect();
        if !x.row_alias.is_empty() {
            for (c, n) in given.iter().zip(&x.column_aliases) {
                added.columns[*c].name = n.o().as_str().into();
            }
            visible.extend(given.iter().map(|c| (1, *c as u32)));
            for (c, column) in added.columns.iter_mut().enumerate() {
                column.hidden |= !given.contains(&c);
            }
        }
        // The columns of the query, if each row of it is one of its tables.
        let query = match from {
            From::Query(b) if !b.grouped => Some(b),
            _ => None,
        };
        let read: Vec<(Expr, SourceColumn)> = query.iter().flat_map(|b| b.columns()).collect();
        visible.extend((0..read.len() as u32).map(|c| (2, c)));
        let columns = read.iter().map(|r| r.1.clone()).collect();
        let s = self.scope();
        s.block.sources.push(added);
        s.block.sources.push(Source::joined(columns));
        s.visible = Some(visible);
        self.new_row = Some(1);
        let mut set = vec![];
        let source = self.scope().block.sources[0].clone();
        for a in &x.on_duplicate {
            let c = self.target_column(&a.column)?;
            if let Some(g) = self.guard_of(&source) {
                g.need_column(p::UPDATE, &source.columns[c].name)?;
            }
            allow_generated(table, c, is_default(&a.expr))?;
            set.push((c, self.value_for(&table.def.columns[c], &a.expr)?));
        }
        self.new_row = None;
        let used = &self.scope().block.sources[2].used;
        let used: Vec<u32> = (0..).zip(used).filter(|u| *u.1).map(|u| u.0).collect();
        if let Some(b) = query {
            for &c in &used {
                let (e, column) = &read[c as usize];
                if let Some(c) = e.column() {
                    b.sources[c.source as usize].used[c.column as usize] = true;
                }
                b.out.push(output(e.clone(), column.name.clone()));
                b.apart += 1;
            }
        }
        Ok((set, used))
    }
}

/// The columns that an UPDATE sets in source `i`, if it changes the same table under another name too.
fn twice(b: &Block, x: &Update, i: usize, t: &Arc<Table>) -> Result<Option<Vec<u32>>> {
    let is_other = |s: &usize| *s != i && b.sources[*s].table().is_some_and(|o| Arc::ptr_eq(o, t));
    let Some(other) = x.set.iter().map(|s| s.0).find(is_other) else {
        return Ok(None);
    };
    let own = |n: usize| x.set.iter().filter(move |s| s.0 == n).map(|s| s.1);
    let in_key = |c: usize| t.def.primary_key.contains(&c);
    if own(i).chain(own(other)).any(in_key) {
        let (first, second) = (i.min(other), i.max(other));
        let text = format!(
            "Primary key/partition key update is not allowed since the table is updated both as \
             '{}' and '{}'.",
            b.sources[first].alias, b.sources[second].alias
        );
        return Err(error(1706, text));
    }
    if t.def.columns.iter().any(|c| !c.generated.is_empty()) || !t.def.checks.is_empty() {
        return Err(unsupported(
            "an UPDATE of a table under two names, with generated columns or CHECK constraints",
        ));
    }
    Ok(Some(own(i).map(|c| c as u32).collect()))
}

/// MySQL does not let a statement read a table in a subquery that it changes.
fn check_reads(b: &Block, source: usize, t: &Table, what: &str) -> Result<()> {
    match reader(b, t) {
        Some(r) => Err(r.refused(&b.sources[source], what)),
        None => Ok(()),
    }
}

/// The same for the values of INSERT, where the table can be read with another name. Then each
/// row sees those before it in MySQL.
fn check_own_reads(b: &Block, t: &Table, several: bool) -> Result<()> {
    match reader(b, t) {
        None => Ok(()),
        Some(Reader::Table(alias)) if *alias != *t.name => match several {
            true => {
                let what = "values of several rows that are read from the table that they go to";
                Err(unsupported(what))
            }
            false => Ok(()),
        },
        Some(r) => Err(r.refused(&b.sources[0], "INSERT")),
    }
}

/// Whether all rows of a target have to be read to find those to change.
fn has_no_key(b: &Block, mut targets: impl Iterator<Item = usize>) -> bool {
    let conditions: Vec<(usize, &Expr)> = b.conditions.iter().enumerate().collect();
    let every = (1 << b.sources.len()) - 1;
    let keyed = |i: usize| {
        let Some(t) = b.sources[i].table() else {
            return false;
        };
        let all = paths(
            i as u32,
            t,
            &conditions,
            every & !(1 << i),
            &Hinted::default(),
        );
        all.iter().any(Path::is_narrow)
    };
    let never = |e: &Expr| e.known().is_some_and(|v| !crate::value::truth(&v));
    b.limit.is_none() && !b.conditions.iter().any(never) && !targets.all(keyed)
}

/// The plan of a change, and the tables that functions find in `Front::tables`.
pub struct Changing {
    pub node: Box<dyn Plan>,
    pub tables: Vec<Arc<Table>>,
    /// It has no LIMIT, and no condition finds the rows of a table with a key.
    pub unsafe_rows: bool,
}

impl Planner<'_> {
    pub fn change(&mut self, c: &Change) -> Result<Changing> {
        match c {
            Change::Insert(x) => self.plan_insert(x),
            Change::Update(x) => self.plan_update(x),
            Change::Delete(block, from) => self.plan_delete(block, from),
        }
    }

    /// The rows to change, with all columns of the targets.
    fn rows_to_change(
        &mut self,
        b: &Block,
        targets: &BTreeSet<usize>,
        values: &[&Expr],
    ) -> Result<Stage> {
        let conditions: Vec<Expr> = b.conditions.iter().map(|e| self.fixed(e)).collect();
        let mut every = vec![];
        for &i in targets {
            let source = &b.sources[i];
            for (c, column) in source.columns.iter().enumerate() {
                every.push(Expr::column_of(i as u32, c as u32, column));
            }
        }
        let kept: Vec<&Expr> = every.iter().chain(values.iter().copied()).collect();
        let mut needs = Needs::of(self.build, b);
        b.before_groups(&mut |e| needs.add(e, None));
        kept.iter().for_each(|e| needs.add(e, None));
        b.order.iter().for_each(|o| needs.add(&o.0, None));
        let aim = Aim {
            needs: &needs.leaves,
            order: &b.order,
            limit: b.limit.as_ref(),
            grouped: false,
        };
        let (mut stage, found) = self.joined(b, &conditions, &aim)?;
        let limit = match &b.limit {
            Some(l) => Some((self.rows(None)?, self.rows(Some(l))?)),
            None => None,
        };
        if !b.order.is_empty() && !found.sorted {
            (stage, _) = self.sorted(stage, b, &kept, vec![], limit.clone())?;
        }
        if let Some((skip, count)) = limit {
            stage = stage.wrap(|below| {
                Box::new(steps::Limit {
                    below,
                    skip,
                    count,
                    all: false,
                })
            });
        }
        Ok(stage)
    }

    fn plan_delete(&mut self, b: &Block, from: &[usize]) -> Result<Changing> {
        let stage = self.rows_to_change(b, &from.iter().copied().collect(), &[])?;
        let repeats = repeats(b);
        let unsafe_rows = has_no_key(b, from.iter().copied());
        let mut targets = vec![];
        for &i in from {
            let Some(table) = b.sources[i].table() else {
                return Err(Error::Plan("a target that is no table"));
            };
            targets.push(Target {
                link: self.links.as_ref().map_or(0, |l| l.place(table)),
                table: table.clone(),
                old: first_register(&stage.layout, i as u32, table)?,
                new: 0,
                stamps: vec![],
                repeats: repeats || from.len() > 1,
                leave_out: None,
                sets: None,
            });
        }
        let below = stage.finish().node;
        Ok(Changing {
            tables: self.linked(vec![]),
            node: Box::new(steps::Delete {
                below,
                targets,
                links: self.links.take(),
            }),
            unsafe_rows,
        })
    }

    fn plan_update(&mut self, x: &Update) -> Result<Changing> {
        let b = &x.block;
        let sources: BTreeSet<usize> = x.set.iter().map(|s| s.0).collect();
        let values: Vec<&Expr> = x.set.iter().map(|s| &s.2).collect();
        let mut stage = self.rows_to_change(b, &sources, &values)?;
        // MySQL counts what it reads, unless the rows were sorted or joined.
        let as_read = b.sources.len() == 1 && b.order.is_empty();
        stage.count(if as_read {
            Counts::Read
        } else {
            Counts::Selected
        });
        let repeats = repeats(b);
        let (mut targets, mut tables) = (vec![], vec![]);
        let adjust = if x.ignore || !self.build.modes.strict {
            ADJUST
        } else {
            0
        };
        for &i in &sources {
            let Some(table) = b.sources[i].table() else {
                return Err(Error::Plan("a target that is no table"));
            };
            let old = first_register(&stage.layout, i as u32, table)?;
            let set = x.set.iter().filter(|s| s.0 == i).map(|s| (s.1, &s.2));
            let set = set.collect::<Vec<_>>();
            let of = (i as u32, tables.len(), old);
            let on = (table, &x.rules[&i], x.ignore);
            let (new, stamps) = self.changed(&mut stage, b, on, of, &set, adjust)?;
            if let Some(c) = x.checks.get(&i) {
                let row = Made {
                    source: i as u32,
                    columns: table.def.columns.len(),
                    first: new,
                    stamps: &stamps,
                    ignore: x.ignore,
                };
                self.check_view(&mut stage, b, c, &row)?;
            }
            tables.push(table.clone());
            targets.push(Target {
                link: self.links.as_ref().map_or(0, |l| l.place(table)),
                table: table.clone(),
                old,
                new,
                stamps,
                repeats,
                leave_out: x
                    .ignore
                    .then(|| (self.all_columns(table), left_out as steps::Warn)),
                sets: twice(b, x, i, table)?,
            });
        }
        let below = stage.finish().node;
        Ok(Changing {
            tables: self.linked(tables),
            node: Box::new(steps::Update {
                below,
                targets,
                links: self.links.take(),
            }),
            unsafe_rows: has_no_key(b, sources.iter().copied()),
        })
    }

    /// Adds the tables that can change because of foreign keys, for functions.
    fn linked(&self, own: Vec<Arc<Table>>) -> Vec<Arc<Table>> {
        let more = self.links.iter().flat_map(|l| &l.tables);
        own.into_iter()
            .chain(more.map(|l| l.table.clone()))
            .collect()
    }

    fn all_columns(&self, t: &Arc<Table>) -> Arc<Access> {
        let every: Vec<usize> = (0..t.def.columns.len()).collect();
        Arc::new(Access::of_rows(t, &every, &self.catalog.packing))
    }

    fn plan_insert(&mut self, x: &Insert) -> Result<Changing> {
        let t = &x.table;
        let adjust = x.ignore || !self.build.modes.strict;
        let auto = t
            .def
            .columns
            .iter()
            .position(|c| c.auto_increment && !c.hidden);
        let single = matches!(&x.from, From::Rows(r) if r.len() == 1);
        let (mut stage, given) = match &x.from {
            From::Query(b) => {
                let wanted = vec![true; b.out.len()];
                self.depth += 1; // it may read what it has written in a transaction
                let made = self.block(b, &wanted);
                self.depth -= 1;
                let (mut stage, given) = made?;
                stage.count(Counts::Selected);
                (stage, given)
            }
            From::Rows(rows) => match rows
                .iter()
                .flatten()
                .any(|e| e.deps & (SUBQUERY | SOURCES) != 0)
            {
                true => self.values_read(x, rows)?,
                false => self.values(x, rows)?,
            },
        };
        let more = given.len() - x.columns.len();
        let row = stage.layout.registers(t.def.columns.len() + more);
        let mut ops = vec![];
        let behind = given[x.columns.len()..].iter().cloned();
        for (from, to) in behind.zip(row + t.def.columns.len() as Reg..) {
            ops.push(Op::Move { from, to });
        }
        for (c, column) in t.def.columns.iter().enumerate() {
            let to = row + c as Reg;
            if !column.generated.is_empty() {
                continue;
            }
            if let Some(i) = x.columns.iter().position(|o| *o == c) {
                let mut flags = 0;
                if auto == Some(c) {
                    flags |= NUMBERED;
                }
                if let From::Query(b) = &x.from {
                    flags |= copies(column, &b.out[i].e);
                }
                if adjust {
                    flags |= ADJUST;
                }
                if single && !x.ignore {
                    flags |= ALONE;
                }
                ops.push(storing(given[i].clone(), about(0, c, flags), to)?);
                continue;
            }
            if Some(c) == auto || t.hidden_key().is_some_and(|(h, _)| h == c) {
                let from = Operand::Const(Value::NULL.to_owned());
                ops.push(Op::Move { from, to });
                continue;
            }
            if !column.default_expr.is_empty() {
                continue;
            }
            let e = match default_of(self.build, column)? {
                Some(e) => e,
                None if column.kind == ColumnType::Enum => Expr::constant(&usual(column)?.get()),
                None => {
                    let about = about(0, c, if adjust { ADJUST } else { 0 });
                    let t = Type::of_column(column);
                    self.build.session(t, lacking, vec![about], 0)
                }
            };
            let from = stage.layout.emit(&e, &mut ops)?;
            ops.push(Op::Move { from, to });
        }
        let made = Row {
            table: t,
            number: 0,
            first: row,
            adjust,
            ignore: x.ignore,
        };
        let asks = |v: &Expr| v.value().is_some_and(|v| is_computed(&v));
        let given = |c: usize| match (x.columns.iter().position(|o| *o == c), &x.from) {
            (None, _) => Given::No,
            (Some(i), From::Rows(rows)) if rows.iter().any(|r| asks(&r[i])) => Given::Perhaps,
            _ => Given::Yes,
        };
        (x.rules).fill(self.build, &mut stage.layout, &mut ops, &made, given)?;
        stage.push(Work::Compute(Program(ops)));
        let none = BTreeMap::new();
        for w in (x.rules).check(self.build, &mut stage.layout, &made, None, &none)? {
            stage.push(w);
        }
        if let Some(c) = &x.checks {
            let row = Made {
                source: 0,
                columns: t.def.columns.len(),
                first: row,
                stamps: &[],
                ignore: x.ignore,
            };
            self.check_view(&mut stage, &x.block, c, &row)?;
        }
        let clash = match &x.clash {
            How::Fail => Clash::Fail,
            How::Ignore => Clash::LeaveOut(left_out),
            How::Replace => Clash::Replace,
            How::Update(set, more) => Clash::Update(Box::new(self.on_duplicate(
                x,
                set,
                more,
                single || matches!(x.from, From::Query(_)),
            )?)),
        };
        let auto = auto.map(|c| {
            let failed = Raised {
                code: 1467,
                text: "Failed to read auto-increment value from storage engine".into(),
            };
            (c as u32, largest(&t.def.columns[c]), failed)
        });
        let below = stage.finish().node;
        Ok(Changing {
            tables: self.linked(vec![t.clone()]),
            node: Box::new(steps::Insert {
                links: self.links.take(),
                below,
                table: t.clone(),
                row,
                auto,
                clash,
                access: self.all_columns(t),
            }),
            unsafe_rows: false,
        })
    }

    fn on_duplicate(
        &mut self,
        x: &Insert,
        set: &[(usize, Expr)],
        more: &[u32],
        single: bool,
    ) -> Result<OnDuplicate> {
        let t = &x.table;
        let n = t.def.columns.len();
        let mut layout = Layout::default();
        for s in 0..2 {
            layout = layout.with(s, &(0..n as u32).collect());
        }
        layout = layout.with(2, &more.iter().copied().collect());
        let set: Vec<(usize, &Expr)> = set.iter().map(|(c, e)| (*c, e)).collect();
        let adjust = if self.build.modes.strict { 0 } else { ADJUST };
        let adjust = adjust | if single { ALONE } else { 0 };
        let mut stage = Stage::new(layout, |_, pipe| Box::new(steps::Given { pipe }));
        let on = (t, &x.rules, false);
        let (new, stamps) = self.changed(&mut stage, &x.block, on, (0, 0, 0), &set, adjust)?;
        if let Some(c) = &x.checks {
            let row = Made {
                source: 0,
                columns: n,
                first: new,
                stamps: &stamps,
                ignore: false,
            };
            self.check_view(&mut stage, &x.block, c, &row)?;
        }
        let done = stage.finish();
        Ok(OnDuplicate {
            node: done.node,
            width: done.width,
            more: more.len(),
            new,
            stamps,
        })
    }

    /// The rows of VALUES, and where the values of their columns are.
    fn values(&mut self, x: &Insert, rows: &[Vec<Expr>]) -> Result<(Stage, Vec<Operand>)> {
        let columns = x.columns.len();
        let mut layout = Layout::after(columns);
        let free = layout.next();
        let (mut cells, mut programs) = (Vec::with_capacity(rows.len() * columns), vec![]);
        for (i, row) in rows.iter().enumerate() {
            let mut ops = vec![];
            for e in row {
                cells.push(layout.emit(e, &mut ops)?);
            }
            layout.back(free);
            if !ops.is_empty() {
                programs.push((i as u32, Program(ops)));
            }
        }
        let rows = rows.len();
        let given = (0..columns as u32).map(Operand::Reg).collect();
        let stage = Stage::new(layout, move |width, pipe| {
            Box::new(steps::Values {
                rows,
                columns,
                base: 0,
                width,
                cells,
                programs,
                pipe,
            })
        });
        Ok((stage, given))
    }

    /// The same for values with subqueries.
    fn values_read(&mut self, x: &Insert, rows: &[Vec<Expr>]) -> Result<(Stage, Vec<Operand>)> {
        let mut parts: Vec<Box<dyn Plan>> = vec![];
        let columns = &x.table.def.columns;
        let adjust = if x.ignore || !self.build.modes.strict {
            ADJUST
        } else {
            0
        };
        for (i, row) in rows.iter().enumerate() {
            let mut stage = one_row();
            stage.count(Counts::After(i as u64));
            let mut take = vec![];
            let refers = row.iter().any(|e| e.deps & SOURCES != 0);
            for (c, column) in columns.iter().enumerate().filter(|_| refers) {
                let first = match default_of(self.build, column)? {
                    Some(e) => e,
                    None => Expr::constant(&usual(column)?.get()),
                };
                let first = stage.compute(&first)?;
                stage.layout.at.insert(Leaf::Column(0, c as u32), first);
            }
            for (e, &c) in row.iter().zip(&x.columns) {
                self.ready(&mut stage, &x.block, e)?;
                let mut v = stage.compute(e)?;
                // A column has its new value for those after it. A number is given later.
                if refers && !columns[c].auto_increment {
                    let to = stage.layout.register();
                    let flags = adjust | copies(&columns[c], e);
                    let op = storing(v, about(0, c, flags), to)?;
                    stage.push(Work::Compute(Program(vec![op])));
                    v = Operand::Reg(to);
                }
                if refers && !(columns[c].auto_increment && e.t.is_null()) {
                    let leaf = Leaf::Column(0, c as u32);
                    stage.layout.at.insert(leaf, v.clone());
                }
                if refers && !columns[c].auto_increment {
                    let of = &x.block.sources[0].columns[c];
                    v = stage.compute(&Expr::column_of(0, c as u32, of))?;
                }
                take.push(v);
            }
            let below = stage.finish().node;
            parts.push(Box::new(steps::Project { below, take }));
        }
        let columns = x.columns.len();
        let mut stage = appended(Layout::after(columns), parts, columns as u32);
        stage.count(Counts::Selected);
        Ok((stage, (0..columns as u32).map(Operand::Reg).collect()))
    }

    /// Computes a changed row, and returns where it is and what `Target::stamps` has. Each value
    /// sees the effect of those before it. `of` has the source, the number of the table for
    /// functions, and the first register of the row.
    fn changed(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        (t, rules, ignore): (&Arc<Table>, &Rules, bool),
        (source, number, old): (u32, usize, Reg),
        set: &[(usize, &Expr)],
        flags: i64,
    ) -> Result<(Reg, Vec<(u32, Reg)>)> {
        let columns = &t.def.columns;
        let new = stage.layout.registers(columns.len());
        let mut ops = vec![];
        let given = |c: usize| set.iter().any(|s| s.0 == c);
        for c in (0..columns.len()).filter(|c| !given(*c)) {
            let (from, to) = (Operand::Reg(old + c as Reg), new + c as Reg);
            ops.push(Op::Move { from, to });
        }
        let before = stage.layout.at.clone();
        let mut defaults = BTreeSet::new();
        for (c, e) in set {
            if e.value().is_some_and(|v| is_computed(&v)) {
                defaults.insert(*c);
                continue;
            }
            if e.deps & SUBQUERY != 0 {
                stage.push(Work::Compute(Program(std::mem::take(&mut ops))));
                self.ready(stage, b, e)?;
            }
            let v = stage.layout.emit(e, &mut ops)?;
            let to = new + *c as Reg;
            let flags = flags | copies(&columns[*c], e);
            ops.push(storing(v, about(number, *c, flags), to)?);
            let leaf = Leaf::Column(source, *c as u32);
            stage.layout.at.insert(leaf, Operand::Reg(to));
        }
        stage.layout.at = before;
        let mut stamps = BTreeMap::new();
        for (c, column) in columns.iter().enumerate() {
            if column.update_now && !given(c) {
                let now = now_for(self.build, column);
                let from = stage.layout.emit(&now, &mut ops)?;
                let r = stage.layout.register();
                ops.push(Op::Move { from, to: r });
                stamps.insert(c, r);
            }
        }
        let row = Row {
            table: t,
            number,
            first: new,
            adjust: flags & ADJUST != 0,
            ignore,
        };
        let given = set.iter().map(|s| s.0).collect();
        let layout = &mut stage.layout;
        let (b, stamps_of) = (self.build, &mut stamps);
        let touched = rules.refresh(b, layout, &mut ops, &row, given, &defaults, stamps_of)?;
        let checks = rules.check(b, layout, &row, Some(&touched), &stamps)?;
        stage.push(Work::Compute(Program(ops)));
        checks.into_iter().for_each(|w| stage.push(w));
        let stamps = stamps.into_iter().map(|(c, r)| (c as u32, r));
        Ok((new, stamps.collect()))
    }
}

/// The operation that converts a value for a column.
fn storing(v: Operand, about: Expr, to: Reg) -> Result<Op> {
    let Node::Const(about) = about.node else {
        return Err(Error::Plan("no column"));
    };
    Ok(Op::Call {
        f: store,
        strict: false,
        args: [v, Operand::Const(about)].into(),
        text: None,
        to,
    })
}

/// Where the columns of a source begin, which have to follow each other.
fn first_register(l: &Layout, source: u32, t: &Table) -> Result<Reg> {
    let at = |c: usize| match l.at.get(&Leaf::Column(source, c as u32)) {
        Some(Operand::Reg(r)) => Some(*r),
        _ => None,
    };
    let first = at(0).ok_or(Error::Plan("no columns"))?;
    let every = 0..t.def.columns.len();
    if every.into_iter().all(|c| at(c) == Some(first + c as Reg)) {
        Ok(first)
    } else {
        Err(Error::Plan("columns in another order"))
    }
}
