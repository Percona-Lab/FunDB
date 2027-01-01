//! Names: which column of which query a name stands for, and the tables of FROM.

use crate::accounts::rights::{Guard, Rights};
use crate::error::{error, no_such_table, unknown_column, unsupported};
use crate::expr::{Build, Deps, Expr, MOST_SOURCES, Node, OUTER, Origin};
use crate::json_table::ARGUMENT;
use crate::query::{Block, Hinted, Loose, Outer, RESULT, Source, SourceColumn, What};
use crate::types::{Document, Type};
use crate::with::With;
use fundb_engine::{Raised, Result};
use fundb_parser::{
    ColumnName, IndexHint, IndexHintScope, IndexHintType, Join, JoinType, OnCondition, ResultSet,
    TableName, TableSource, WildCardField, deep,
};
use crate::query::Secret;
use crate::views::Inside;
use fundb_store::accounts::{Accounts, privilege};
use fundb_store::catalog::{ColumnType, Index};
use fundb_store::table::Table;
use fundb_store::{Catalog, OwnedValue, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// What the binder asks the session for.
pub trait Variables {
    /// @@name or @@global.name
    fn system(&self, name: &str, global: bool) -> Result<OwnedValue>;
    /// The type of a variable that has the value `v`.
    fn system_type(&self, name: &str, v: &Value) -> Type;
    /// @@session.name
    fn of_session(&self, name: &str) -> Result<OwnedValue>;
    /// A table of `information_schema` or the like, with its rows.
    fn rows_of(&self, binder: &Binder, schema: &str, name: &str) -> Result<Option<Source>>;
    /// Fails if the session has locked tables, but not this one under this name. Returns whether
    /// it has locked any.
    fn may_use(&self, t: &Table, alias: &str) -> Result<bool>;
    /// What whoever runs the statement may do, if not everything.
    fn rights(&self) -> Option<&Arc<Rights>> {
        None
    }
    /// The same for the definer of a view.
    fn definer(&self, _name: &str, _all: &Accounts) -> Result<Option<Arc<Rights>>> {
        Ok(None)
    }
}

/// A parameter of the statement.
#[derive(Clone, Debug)]
pub struct Given {
    pub t: Type,
    /// Set for a literal that stands at the place of the parameter in the text, see
    /// `statement`.
    pub literal: Option<OwnedValue>,
    /// The plan is right only for this value of the literal.
    pub fixed: bool,
}

/// Looks up names and types. It works on one statement.
pub struct Binder<'s> {
    pub build: Build,
    pub catalog: Arc<Catalog>,
    /// The current database.
    pub schema: Option<Arc<str>>,
    pub variables: &'s dyn Variables,
    /// The privileges of which the tables of FROM need one.
    pub need: u64,
    /// The types of user variables that have a value.
    pub user_types: HashMap<Box<str>, Type>,
    pub params: Vec<Given>,
    /// Parameters that LIMIT has.
    pub limits: Vec<u32>,
    /// Where the parameters are in the text.
    pub markers: Vec<u32>,
    /// The number of the next parameter for a value of a query around another one.
    pub next_param: u32,
    /// The tables that the plan depends on.
    pub uses: Vec<Arc<Table>>,
    /// The plan depends on something that can change at any time.
    pub volatile: bool,
    /// A table has columns that are computed, see `computed`.
    pub indexed: bool,
    /// The statement sets user variables.
    pub assigns: bool,
    /// The queries around the present place, innermost last.
    pub scopes: Vec<Scope>,
    pub with: Vec<With>,
    /// The next query may have SQL_CALC_FOUND_ROWS.
    pub may_count: bool,
    /// The statement had it.
    pub counted: bool,
    /// Warnings about the text of the statement.
    pub notes: Vec<Raised>,
    /// How many recursive queries there are.
    pub recursions: usize,
    /// What VALUES(column) stands for: the first register of the new row, as a source.
    pub new_row: Option<u32>,
    /// How many of them there are.
    /// The view around the present place.
    pub inside: Inside,
    /// The plan depends on what the definers of views may do.
    pub definers: bool,
    /// How many queries have INTO.
    pub intos: usize,
    /// The name without a table that was last found nowhere, and how deep it was.
    pub lost: Option<(String, usize)>,
    /// Set for the query of a view: what its names are.
    pub origins: Option<crate::origins::Origins>,
}

/// The names of one query.
#[derive(Default)]
pub struct Scope {
    pub block: Block,
    /// For messages.
    pub clause: &'static str,
    /// Names mean fields of the select list first.
    pub alias_first: bool,
    /// The select list can be named.
    pub aliases: bool,
    /// Aggregates are allowed.
    pub aggregates: bool,
    /// In the argument of an aggregate.
    pub inside: bool,
    /// The windows that have names.
    pub named: crate::window::Named,
    /// The columns outside of aggregates since somebody has cleared this.
    pub loose: Vec<Loose>,
    /// Where names without a table are found. Nothing for all columns.
    pub visible: Option<Vec<(u32, u32)>>,
    /// The first source that can be seen.
    pub low: usize,
    /// Its columns cannot be seen by what is in it: a derived table sees only what is around the
    /// query that has it.
    pub closed: bool,
    /// ORDER BY of a UNION.
    pub global: bool,
    /// It is the query of a view that may have fields that the view may not read.
    pub lax: bool,
}

/// What a name was found to be.
enum Found {
    Nothing,
    Column(u32, u32),
}

/// What a part of FROM consists of.
struct Operand {
    conditions: Vec<Expr>,
    straight: bool,
    /// What `*` stands for.
    columns: Vec<(u32, u32)>,
    /// Its first source.
    low: usize,
}

impl Scope {
    fn source(&self, i: u32) -> &Source {
        &self.block.sources[i as usize]
    }

    /// Looks a column up in this query only.
    fn find(&self, n: &ColumnName, schema: Option<&str>) -> Result<Found> {
        let mut found = Found::Nothing;
        let name = n.name.l().as_str();
        let (table, mut of) = (n.table.o().as_str(), n.schema.o().as_str());
        let mut note = |s: u32, c: u32| {
            if let Found::Column(..) = found {
                return Err(self.ambiguous(n));
            }
            found = Found::Column(s, c);
            Ok(())
        };
        if table.is_empty()
            && let Some(visible) = &self.visible
        {
            for &(s, c) in visible {
                let column = &self.source(s).columns[c as usize];
                if !column.hidden && column.name.to_lowercase() == name {
                    note(s, c)?;
                }
            }
            return Ok(found);
        }
        for (i, s) in self.block.sources.iter().enumerate().skip(self.low) {
            if s.schema.is_empty() && !s.joined && Some(&of[..]) == schema {
                of = "".into(); // derived tables seem to belong to the current database
            }
            if !s.joined && !table.is_empty() && !s.is_named(None, &table, &of) {
                continue;
            }
            for (c, column) in s.columns.iter().enumerate() {
                let same = !column.hidden
                    && (*column.name == *name || column.name.to_lowercase() == name)
                    && (table.is_empty() || s.is_named(Some(column), &table, &of));
                if same {
                    note(i as u32, c as u32)?;
                }
            }
        }
        Ok(found)
    }

    fn ambiguous(&self, n: &ColumnName) -> fundb_engine::Error {
        error(
            1052,
            format!("Column '{}' in {} is ambiguous", written(n), self.clause),
        )
    }

    /// Whether a column is in the select list or in GROUP BY.
    fn shows(&self, s: u32, c: u32) -> bool {
        let is = |e: &Expr| e.column().is_some_and(|x| (x.source, x.column) == (s, c));
        self.block.group.iter().any(is) || self.block.out.iter().any(|o| is(&o.e))
    }

    /// What a name stands for as a field of the select list.
    fn alias(&self, name: &str) -> Result<Option<Expr>> {
        let mut found: Option<&Expr> = None;
        for o in &self.block.out {
            if !o.name.eq_ignore_ascii_case(name) {
                continue;
            }
            if let Some(f) = found {
                let place = |e: &Expr| e.column().map(|c| (c.source, c.column));
                if place(f).is_none() || place(f) != place(&o.e) {
                    return Err(error(
                        1052,
                        format!("Column '{name}' in {} is ambiguous", self.clause),
                    ));
                }
            }
            if self.clause == HAVING && o.windowed {
                return Err(error(
                    3594,
                    format!(
                        "You cannot use the alias '{name}' of an expression containing a window function in this context.'"
                    ),
                ));
            }
            if (o.aggregates || o.windowed) && self.clause == GROUP {
                return Err(error(1056, format!("Can't group on '{name}'")));
            }
            if o.aggregates && self.inside {
                return Err(error(
                    1247,
                    format!("Reference '{name}' not supported (reference to group function)"),
                ));
            }
            found = Some(&o.e);
        }
        Ok(found.cloned())
    }

    /// A column of this query.
    pub fn take(&mut self, s: u32, c: u32) -> Expr {
        let source = &mut self.block.sources[s as usize];
        source.used[c as usize] = true;
        let column = &source.columns[c as usize];
        let mut t = column.t;
        t.not_null &= !source.left;
        Expr {
            t,
            ..Expr::column_of(s, c, column)
        }
    }
}

pub const WHERE: &str = "where clause";
pub const ON: &str = "on clause";
pub const GROUP: &str = "group statement";
pub const HAVING: &str = "having clause";
pub const ORDER: &str = "order clause";
pub const FIELDS: &str = "field list";

pub fn written(n: &ColumnName) -> String {
    let parts = [n.schema.o(), n.table.o(), n.name.o()];
    let parts: Vec<_> = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| p.as_str())
        .collect();
    parts.join(".")
}

impl Source {
    /// Whether `schema.table` is the name of the source, or of where a column of a join is from.
    pub fn is_named(&self, c: Option<&SourceColumn>, table: &str, schema: &str) -> bool {
        let (alias, of) = match c {
            Some(c) if self.joined => (&c.alias, &c.schema),
            _ => (&self.alias, &self.schema),
        };
        **alias == *table && (schema.is_empty() || **of == *schema)
    }
}

impl Binder<'_> {
    pub fn scope(&mut self) -> &mut Scope {
        let last = self.scopes.len() - 1;
        &mut self.scopes[last]
    }

    pub fn clause(&mut self, clause: &'static str) {
        self.scope().clause = clause;
    }

    /// Looks up a name from the innermost query outwards.
    pub fn column(&mut self, n: &ColumnName) -> Result<Expr> {
        let top = self.scopes.len() - 1;
        let bare = n.table.is_empty();
        let name = n.name.o().as_str();
        let here = &self.scopes[top];
        if bare
            && here.aliases
            && here.alias_first
            && let Some(e) = here.alias(&name)?
        {
            let loose = self.loose_of(&e);
            self.scopes[top].loose.extend(loose);
            return Ok(e);
        }
        let schema = self.schema.clone();
        for at in (0..=top).rev() {
            let s = &self.scopes[at];
            if at < top && s.closed {
                continue;
            }
            let mut found = match s.find(n, schema.as_deref()) {
                Ok(f) => f,
                Err(e) => {
                    if bare
                        && at == top
                        && s.clause == GROUP
                        && let Ok(Some(e)) = s.alias(&name)
                    {
                        return Ok(e);
                    }
                    return Err(e);
                }
            };
            if let Found::Column(src, c) = found
                && at == top
                && s.clause == HAVING
                && !s.inside
                && !s.shows(src, c)
            {
                found = Found::Nothing; // MySQL looks only at the select list and GROUP BY
            }
            if let Found::Nothing = found
                && bare
                && at == top
                && s.clause == GROUP
                && let Some(e) = s.alias(&name)?
            {
                return Ok(e);
            }
            if let Found::Column(src, c) = found
                && bare
                && at == top
                && s.clause == GROUP
                && let Ok(Some(e)) = s.alias(&name)
                && e.column().map(|x| (x.source, x.column)) != Some((src, c))
            {
                self.warn(1052, format!("Column '{name}' in {GROUP} is ambiguous"));
            }
            let Found::Column(src, c) = found else {
                if at < top
                    && let Some(e) = self.outer_alias(at, n)?
                {
                    return Ok(e);
                }
                continue;
            };
            if let Err(e) = self.scopes[at].source(src).columns[c as usize].readable() {
                let s = &self.scopes[at];
                if at < top || !s.lax || s.clause != FIELDS {
                    return Err(e);
                }
                self.inside.bar(s.block.out.len());
            }
            self.found(at, (src, c));
            let e = self.scopes[at].take(src, c);
            let s = &mut self.scopes[at];
            if !s.inside {
                s.loose.push(Loose {
                    source: src,
                    column: c,
                    name: written(n).into(),
                    nested: at < top,
                    listed: false,
                    item: None,
                });
            }
            return Ok(if at < top { self.brought_in(at, e) } else { e });
        }
        let here = &self.scopes[top];
        if bare
            && here.aliases
            && !here.alias_first
            && let Some(e) = here.alias(&name)?
        {
            return Ok(e);
        }
        if here.global && !bare {
            return Err(error(
                1250,
                format!(
                    "Table '{}' from one of the SELECTs cannot be used in global ORDER clause",
                    n.table.o().as_str()
                ),
            ));
        }
        let clause = here.clause;
        if bare {
            self.lost = Some((name.into_owned(), top));
        }
        if clause == ARGUMENT && !bare {
            let table = n.table.o().as_str();
            return Err(error(1109, format!("Unknown table '{table}' in {clause}")));
        }
        Err(unknown_column(&written(n), clause))
    }

    fn loose_of(&self, e: &Expr) -> Vec<Loose> {
        let mut out = vec![];
        e.walk(&mut |x| {
            if let Node::Column(c) = &x.node
                && c.source != RESULT
            {
                out.push(Loose {
                    source: c.source,
                    column: c.column,
                    name: (*c.name).into(),
                    nested: false,
                    listed: true,
                    item: None,
                });
            }
        });
        out
    }

    /// A name of the select list of a query around the present one.
    fn outer_alias(&mut self, at: usize, n: &ColumnName) -> Result<Option<Expr>> {
        let s = &self.scopes[at];
        if !n.table.is_empty() || matches!(s.clause, WHERE | ON) {
            return Ok(None);
        }
        let name = n.name.o().as_str();
        let inner = self.scopes[self.scopes.len() - 1].clause;
        let mut out = s.block.out.iter().enumerate();
        let Some((i, o)) = out.find(|o| o.1.name.eq_ignore_ascii_case(&name)) else {
            return Ok(None);
        };
        if s.lax && self.inside.barred.contains(&i) {
            return Err(unknown_column(&name, inner));
        }
        if o.aggregates && inner != HAVING {
            return Err(error(
                1247,
                format!("Reference '{name}' not supported (reference to group function)"),
            ));
        }
        let e = o.e.clone();
        Ok(Some(self.brought_in(at, e)))
    }

    /// Makes a value of the query number `at` available in the innermost one.
    pub fn brought_in(&mut self, at: usize, e: Expr) -> Expr {
        for s in &mut self.scopes[at + 2..] {
            s.block.deep = true;
        }
        let t = e.t;
        let place = |e: &Expr| e.column().map(|c| (c.source, c.column));
        let next = self.next_param;
        let outer = &mut self.scopes[at + 1].block.outer;
        let known = outer
            .iter()
            .find(|o| place(&e).is_some() && place(&o.e) == place(&e));
        let param = match known {
            Some(o) => o.param,
            None => {
                outer.push(Outer { e, param: next });
                self.next_param += 1;
                next
            }
        };
        Expr {
            t,
            node: Node::Param(param),
            deps: OUTER,
            origin: Origin::Computed,
        }
    }

    /// In which of the queries around here a name is, without using it.
    pub fn depth_of(&self, n: &ColumnName) -> Option<usize> {
        let top = self.scopes.len() - 1;
        for at in (0..=top).rev() {
            let s = &self.scopes[at];
            if at < top && s.closed {
                continue;
            }
            if let Ok(Found::Column(..)) | Err(_) = s.find(n, self.schema.as_deref()) {
                return Some(top - at);
            }
        }
        None
    }

    /// Where a column of this query is.
    pub fn place_of(&self, n: &ColumnName) -> Option<(u32, u32)> {
        let s = self.scopes.last()?;
        match s.find(n, self.schema.as_deref()) {
            Ok(Found::Column(s, c)) => Some((s, c)),
            _ => None,
        }
    }

    /// What is to be checked for a table, unless all is allowed.
    pub fn guard(&self, schema: &str, name: &str) -> Option<Guard> {
        self.rights()?.guard(schema, name)
    }

    /// Notes what may not be done with a source.
    fn protect(&self, s: &mut Source, t: &Table) {
        let Some(g) = self.guard(&t.schema, &t.name).map(Arc::new) else {
            return;
        };
        for c in s.columns.iter_mut().filter(|c| !c.hidden) {
            if g.need_column(privilege::SELECT, &c.name).is_err() {
                c.secret = Some(Secret::Column(g.clone()));
            }
        }
        s.guard = Some(g);
    }

    fn table(&mut self, n: &TableName) -> Result<Arc<Table>> {
        let schema = match (n.schema.is_empty(), &self.schema) {
            (true, None) => return Err(error(1046, "No database selected")),
            (true, Some(s)) => s.to_string(),
            (false, _) => n.schema.o().as_str().into_owned(),
        };
        if n.table_sample.is_some() || n.as_of.is_some() {
            return Err(unsupported("modifiers of tables"));
        }
        let name = n.name.o().as_str();
        if let Some(g) = self.guard(&schema, &name) {
            g.need(self.need)?; // also if there is no such table
        }
        let Some(t) = self.catalog.table(&schema, &name) else {
            if self.catalog.schemas.contains_key(&schema[..]) {
                return Err(no_such_table(&schema, &name));
            }
            return Err(error(1049, format!("Unknown database '{schema}'")));
        };
        let t = t.clone();
        if !n.partition_names.is_empty() {
            return Err(unsupported("PARTITION (...)"));
        }
        self.uses.push(t.clone());
        Ok(t)
    }

    /// A stored table as a source.
    pub fn source_of(&mut self, t: &Arc<Table>, alias: &str) -> Result<Source> {
        let hidden = t.hidden_key().map(|(c, _)| c);
        let mut columns = Vec::with_capacity(t.def.columns.len());
        for (i, c) in t.def.columns.iter().enumerate() {
            self.indexed |= !c.generated.is_empty();
            let strange = matches!(
                c.kind,
                ColumnType::Geometry
                    | ColumnType::Vector
                    | ColumnType::Uuid
                    | ColumnType::Inet4
                    | ColumnType::Inet6
            );
            if strange {
                return Err(unsupported(format!(
                    "the type of the column {}.{}",
                    t.name, c.name
                )));
            }
            columns.push(SourceColumn {
                hidden: Some(i) == hidden || c.hidden,
                invisible: c.invisible,
                ..SourceColumn::new(c.name.clone(), Type::of_column(c))
            });
        }
        if self.build.modes.is_maria() {
            // Which is how MariaDB marks columns with documents.
            for k in &t.def.checks {
                let name = k.expr.strip_prefix("json_valid(`");
                let name = name.and_then(|k| k.strip_suffix("`)"));
                let is = |c: &&mut SourceColumn| Some(&*c.name) == name && c.t.is_text();
                if let Some(c) = columns.iter_mut().find(is) {
                    c.t.document = Document::Whole;
                }
            }
        }
        let source = Source::new(alias, &t.schema, What::Table(t.clone()), columns);
        Ok(source.zoned(&t.def.columns, self.build.zoned))
    }

    /// Adds the sources of FROM.
    pub fn from(&mut self, join: &Join) -> Result<()> {
        self.clause(ON);
        let op = self.join(join)?;
        let s = self.scope();
        s.block.conditions.extend(op.conditions);
        s.block.straight |= op.straight;
        (s.visible, s.low) = (Some(op.columns), 0);
        Ok(())
    }

    fn operand(&mut self, r: &ResultSet) -> Result<Operand> {
        match r {
            ResultSet::Join(j) => deep(|| self.join(j)),
            ResultSet::TableSource(s) => match &s.source {
                ResultSet::Join(j) => deep(|| self.join(j)),
                _ => {
                    let source = self.source(s)?;
                    self.add(source)
                }
            },
            _ => Err(unsupported("this kind of table")),
        }
    }

    fn add(&mut self, source: Source) -> Result<Operand> {
        let block = &mut self.scope().block;
        let low = block.sources.len();
        let same = |s: &Source| {
            !s.joined && !source.joined && s.alias == source.alias && s.schema == source.schema
        };
        if block.sources.iter().any(same) {
            return Err(error(
                1066,
                format!("Not unique table/alias: '{}'", source.alias),
            ));
        }
        if low == MOST_SOURCES {
            return Err(error(
                1116,
                format!("Too many tables; MySQL can only use {MOST_SOURCES} tables in a join"),
            ));
        }
        let columns = (0..source.columns.len() as u32).map(|c| (low as u32, c));
        let columns = columns.collect();
        block.sources.push(source);
        Ok(Operand {
            conditions: vec![],
            straight: false,
            columns,
            low,
        })
    }

    fn source(&mut self, s: &TableSource) -> Result<Source> {
        let alias = s.as_name.o().as_str();
        match &s.source {
            ResultSet::TableName(n) => {
                let name = n.name.o().as_str();
                let alias = if alias.is_empty() {
                    name.clone()
                } else {
                    alias
                };
                if n.schema.is_empty() {
                    let with = self
                        .with
                        .iter()
                        .rposition(|w| *w.name == *n.name.l().as_str());
                    if let Some(i) = with {
                        return self.source_with(i, &alias);
                    }
                }
                let schema = if n.schema.is_empty() {
                    self.schema.as_deref().unwrap_or("").to_string()
                } else {
                    n.schema.o().as_str().into_owned()
                };
                if let Some(mut s) = self.variables.rows_of(self, &schema, &name)? {
                    self.volatile = true;
                    s.alias = alias.into();
                    return Ok(s);
                }
                let t = self.table(n)?;
                // A view, and what it reads, can have any name.
                let free = self.inside.nested > 0 || t.def.view.is_some();
                let name = if free { &t.name } else { &alias[..] };
                self.volatile |= self.variables.may_use(&t, name)?;
                if let Some(v) = &t.def.view {
                    // A view has no keys.
                    hinted(&n.index_hints, &t, &t.name)?;
                    let mut s = self.view(&t, v, &alias)?;
                    self.protect(&mut s, &t);
                    return Ok(s);
                }
                let hinted = hinted(&n.index_hints, &t, &alias)?;
                let mut s = self.source_of(&t, &alias)?;
                self.protect(&mut s, &t);
                Ok(Source { hinted, ..s })
            }
            _ if s.lateral
                && let Some(s) = self.json_table(s)? =>
            {
                Ok(s)
            }
            q @ (ResultSet::Select(_) | ResultSet::SetOpr(_) | ResultSet::Subquery(_)) => {
                if alias.is_empty() {
                    return Err(error(1248, "Every derived table must have its own alias"));
                }
                if s.lateral {
                    return Err(unsupported("LATERAL"));
                }
                let names: Vec<_> = s.column_names.iter().map(|n| n.o().as_str()).collect();
                let was = std::mem::replace(&mut self.scope().closed, true);
                let parts = self.query(q);
                self.scope().closed = was;
                derived(&alias, self.even(parts?), &names)
            }
            _ => Err(unsupported("this kind of table")),
        }
    }

    fn join(&mut self, j: &Join) -> Result<Operand> {
        let Some(left) = &j.left else {
            return Err(unsupported("this join"));
        };
        let Some(right) = &j.right else {
            return self.operand(left);
        };
        let turned = j.tp == JoinType::RightJoin;
        let outer = turned || j.tp == JoinType::LeftJoin;
        if j.tp == JoinType::FullJoin {
            return Err(unsupported("FULL OUTER JOIN"));
        }
        let l = if turned {
            self.single(left)?
        } else {
            self.operand(left)?
        };
        let r = if outer && !turned {
            self.single(right)?
        } else {
            self.operand(right)?
        };
        let mut op = Operand {
            conditions: l.conditions,
            straight: l.straight || r.straight || j.straight_join,
            columns: [&l.columns[..], &r.columns].concat(),
            low: l.low,
        };
        op.conditions.extend(r.conditions);
        let before = (self.scope().visible.take(), self.scope().low);
        self.scope().visible = Some(op.columns.clone());
        self.scope().low = op.low;
        self.clause(ON);
        let mut on = vec![];
        if let Some(c) = &j.on {
            let c: &OnCondition = c;
            on = self.conjuncts(&c.expr)?;
        }
        if j.natural_join || !j.using.is_empty() {
            on = self.using(j, &mut op, &l.columns, &r.columns)?;
        }
        (self.scope().visible, self.scope().low) = before;
        if outer {
            let at = if turned { l.low } else { r.low };
            let sources = &self.scope().block.sources;
            let needs = sources[r.low].needs();
            if turned && needs != 0 {
                let alias = &sources[needs.trailing_zeros() as usize].alias;
                return Err(error(
                    1109,
                    format!("Unknown table '{alias}' in {ARGUMENT}"),
                ));
            }
            let s = &mut self.scope().block.sources[at];
            (s.left, s.on) = (true, on);
        } else {
            op.conditions.extend(on);
        }
        Ok(op)
    }

    /// The side of an outer join that may be missing, which has to be one source.
    fn single(&mut self, r: &ResultSet) -> Result<Operand> {
        fn tables(r: &ResultSet) -> usize {
            deep(|| match r {
                ResultSet::Join(j) => {
                    j.left.as_ref().map_or(0, tables) + j.right.as_ref().map_or(0, tables)
                }
                ResultSet::TableSource(s) => tables(&s.source),
                _ => 1,
            })
        }
        if tables(r) < 2 {
            return self.operand(r);
        }
        self.scopes.push(Scope {
            clause: ON,
            ..Scope::default()
        });
        let op = self.operand(r);
        let Some(mut s) = self.scopes.pop() else {
            return op;
        };
        let op = op?;
        if !s.block.outer.is_empty() {
            return Err(unsupported(
                "values of a table before an outer join for a table in it",
            ));
        }
        s.block.conditions.extend(op.conditions);
        s.block.straight |= op.straight;
        let mut at = HashMap::new();
        let mut columns = vec![];
        for i in 0..s.block.sources.len() as u32 {
            for c in 0..s.source(i).columns.len() as u32 {
                at.insert((i, c), columns.len() as u32);
                let e = s.take(i, c);
                let source = s.source(i);
                let from = &source.columns[c as usize];
                let (alias, schema) = if source.joined {
                    (from.alias.clone(), from.schema.clone())
                } else {
                    (source.alias.clone(), source.schema.clone())
                };
                columns.push(SourceColumn {
                    name: from.name.clone(),
                    t: e.t,
                    invisible: from.invisible,
                    hidden: from.hidden,
                    alias,
                    schema,
                    secret: from.secret.clone(),
                    local: false,
                });
                s.block.out.push(crate::query::Output {
                    name: from.name.clone(),
                    e,
                    loose: vec![],
                    aggregates: false,
                    windowed: false,
                    text: String::new(),
                });
            }
        }
        let part = crate::query::Part::from(s.block);
        let mut source = Source::new("", "", What::Derived(vec![part]), columns);
        source.joined = true;
        let mut all = self.add(source)?;
        let low = all.low as u32;
        all.columns = op.columns.iter().map(|p| (low, at[p])).collect();
        Ok(all)
    }

    /// Joins by the columns that both sides have, or those listed. The result has each of them
    /// once, before all others.
    fn using(
        &mut self,
        j: &Join,
        op: &mut Operand,
        left: &[(u32, u32)],
        right: &[(u32, u32)],
    ) -> Result<Vec<Expr>> {
        self.clause("from clause");
        let of = |b: &Self, p: (u32, u32)| {
            let c = &b.scopes[b.scopes.len() - 1].source(p.0).columns[p.1 as usize];
            (c.name.to_lowercase(), c.hidden, c.invisible)
        };
        let find = |b: &Self, list: &[(u32, u32)], name: &str| {
            let mut found = None;
            for &p in list {
                let (n, hidden, _) = of(b, p);
                if n == name && !hidden {
                    if found.is_some() {
                        return Err(error(
                            1052,
                            format!("Column '{name}' in from clause is ambiguous"),
                        ));
                    }
                    found = Some(p);
                }
            }
            Ok(found)
        };
        let mut wanted = vec![];
        for c in &j.using {
            let n = c.name.l().as_str();
            if find(self, left, &n)?.is_none() || find(self, right, &n)?.is_none() {
                return Err(unknown_column(&c.name.o().as_str(), "from clause"));
            }
            wanted.push(n.into_owned());
        }
        let (mut on, mut common, mut taken, mut pairs) = (vec![], vec![], vec![], vec![]);
        for &l in left {
            let (n, hidden, invisible) = of(self, l);
            let skip = if j.natural_join {
                invisible
            } else {
                !wanted.contains(&n)
            };
            if hidden || skip {
                continue;
            }
            let Some(r) = find(self, right, &n)? else {
                continue;
            };
            if j.natural_join && of(self, r).2 {
                continue;
            }
            find(self, left, &n)?;
            for p in [l, r] {
                self.scope().source(p.0).columns[p.1 as usize].readable()?;
            }
            let (a, b) = (self.scope().take(l.0, l.1), self.scope().take(r.0, r.1));
            on.push(self.build.compare(
                "=",
                (fundb_engine::Cmp::Eq, false),
                a,
                b,
                Default::default(),
            )?);
            pairs.push([l, r]);
            taken.extend([l, r]);
            common.push(if j.tp == JoinType::RightJoin { r } else { l });
        }
        self.note_join(&pairs);
        let all = if j.tp == JoinType::RightJoin {
            [right, left].concat()
        } else {
            op.columns.clone()
        };
        common.extend(all.into_iter().filter(|p| !taken.contains(p)));
        op.columns = common;
        Ok(on)
    }

    /// The columns that `*` or `table.*` stands for.
    pub fn star(&mut self, w: &WildCardField) -> Result<Vec<(u32, u32)>> {
        let s = self.scope();
        if s.block.sources.is_empty() {
            return Err(error(1096, "No tables used"));
        }
        let (table, schema) = (w.table.o().as_str(), w.schema.o().as_str());
        let shown = |s: &Scope, p: &(u32, u32)| {
            let c = &s.source(p.0).columns[p.1 as usize];
            !c.hidden && !c.invisible
        };
        if table.is_empty() {
            let all = s.visible.clone().unwrap_or_default();
            return Ok(all.into_iter().filter(|p| shown(s, p)).collect());
        }
        let mut out = vec![];
        let mut found = false;
        for (i, source) in s.block.sources.iter().enumerate() {
            for (c, column) in source.columns.iter().enumerate() {
                if source.is_named(Some(column), &table, &schema) {
                    found = true;
                    let p = (i as u32, c as u32);
                    if shown(s, &p) {
                        out.push(p);
                    }
                }
            }
        }
        if !found {
            return Err(error(1051, format!("Unknown table '{table}'")));
        }
        Ok(out)
    }

    /// Gives all values of a DECIMAL column of a query in FROM the same number of digits. Keys
    /// made of them rely on it.
    pub fn even(&self, mut parts: Vec<crate::query::Part>) -> Vec<crate::query::Part> {
        for o in parts.iter_mut().flat_map(|p| &mut p.block.out) {
            if o.e.t.kind == fundb_store::Kind::Decimal {
                let scale = o.e.t.scale;
                let e = std::mem::replace(&mut o.e, Expr::null());
                o.e = crate::compare::scaled(&self.build, e, scale);
            }
        }
        parts
    }

    /// What a query in this one reads of it.
    pub fn deps_of(block: &Block) -> Deps {
        let own = block.outer.iter().fold(0, |d, o| d | o.e.deps);
        if block.deep { own | OUTER } else { own }
    }
}

/// A query in FROM, with other names for its columns if there are any.
pub fn derived(
    alias: &str,
    parts: Vec<crate::query::Part>,
    names: &[std::borrow::Cow<str>],
) -> Result<Source> {
    let first = &parts[0].block.out;
    if !names.is_empty() && names.len() != first.len() {
        return Err(other_names());
    }
    let mut columns: Vec<SourceColumn> = vec![];
    for (i, o) in first.iter().enumerate() {
        let name = names.get(i).map_or(&*o.name, |n| n);
        if columns.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
            return Err(error(1060, format!("Duplicate column name '{name}'")));
        }
        let mut t = o.e.t;
        if t.is_null() {
            t.kind = fundb_store::Kind::Bytes;
        }
        t.varying |= o.e.column().is_none();
        if t.compares_as_text() {
            t.firm = crate::types::Firm::Implicit;
        }
        columns.push(SourceColumn::new(name, t));
    }
    Ok(Source::new(alias, "", What::Derived(parts), columns))
}

/// The error for a list of names that does not have one for each column.
pub fn other_names() -> fundb_engine::Error {
    error(
        1353,
        "In definition of view, derived table or common table expression, SELECT list and column names list have different column counts",
    )
}

/// What the index hints of a table say. Those for ORDER BY or GROUP BY alone say nothing of how rows
/// are found.
fn hinted(hints: &[IndexHint], t: &Table, alias: &str) -> Result<Hinted> {
    let (mut listed, mut without, mut forced) = (None, vec![], false);
    for h in hints {
        let mut these = vec![];
        for n in &h.index_names {
            let name = n.o().as_str();
            let is = |i: &Index| i.name.eq_ignore_ascii_case(&name);
            match t.def.indexes.iter().position(is) {
                Some(i) => these.push(i),
                None if name.eq_ignore_ascii_case("PRIMARY")
                    && t.def.view.is_none()
                    && t.hidden_key().is_none() => {}
                None => {
                    return Err(error(
                        1176,
                        format!("Key '{name}' doesn't exist in table '{alias}'"),
                    ));
                }
            }
        }
        if matches!(
            h.hint_scope,
            IndexHintScope::OrderBy | IndexHintScope::GroupBy
        ) {
            continue;
        }
        match h.hint_type {
            IndexHintType::Ignore => without.extend(these),
            IndexHintType::Use | IndexHintType::Force => {
                forced |= h.hint_type == IndexHintType::Force;
                listed.get_or_insert_with(Vec::new).extend(these);
            }
            _ => {}
        }
    }
    if let Some(l) = listed {
        without.extend((0..t.def.indexes.len()).filter(|i| !l.contains(i)));
    }
    Ok(Hinted { without, forced })
}
