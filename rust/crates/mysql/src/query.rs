//! Queries after the names in them were looked up: what the binder makes and the planner reads.

use crate::accounts::rights::Guard;
use crate::expr::{Deps, Expr, SOURCES};
use crate::types::Type;
use fundb_engine::steps::Rows;
use fundb_store::accounts::privilege;
use fundb_store::catalog::{Column, ColumnType, Table as Definition};
use fundb_store::table::Table;
use fundb_store::{OwnedValue, RowLock};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// A SELECT, or a part of FROM that is joined on its own.
#[derive(Clone, Default)]
pub struct Block {
    pub sources: Vec<Source>,
    /// The conditions of WHERE and of inner joins, which all have to hold.
    pub conditions: Vec<Expr>,
    /// Conditions that follow from the others. Nobody has to check them.
    pub implied: Vec<Expr>,
    /// The sources are joined in the order in which they are written.
    pub straight: bool,
    /// The rows are grouped, all together if `group` is empty.
    pub grouped: bool,
    pub group: Vec<Expr>,
    pub aggregates: Vec<Aggregate>,
    /// The functions of windows, and the windows that they name.
    pub windowed: Vec<Windowed>,
    pub windows: Vec<Window>,
    /// The conditions of HAVING.
    pub having: Vec<Expr>,
    pub out: Vec<Output>,
    pub distinct: bool,
    /// How many of the last fields DISTINCT does not compare.
    pub apart: usize,
    /// With whether it descends.
    pub order: Vec<(Expr, bool)>,
    pub limit: Option<Expr>,
    pub offset: Option<Expr>,
    /// The rows without the limit are counted, for FOUND_ROWS().
    pub counted: bool,
    pub lock: RowLock,
    /// FOR SHARE or FOR UPDATE.
    pub locking: bool,
    pub guard: bool,
    pub subqueries: Vec<Subquery>,
    /// What it reads of the queries around it.
    pub outer: Vec<Outer>,
    /// It or a query in it reads from further out than the next query around it.
    pub deep: bool,
    /// How many rows it has and what it costs, once that was estimated.
    pub size: Cell<Option<Size>>,
}

/// A number of rows, and the microseconds that it takes to find them.
pub type Size = (f64, f64);

#[derive(Clone)]
pub struct Source {
    pub alias: Arc<str>,
    /// The database, or nothing for a derived table.
    pub schema: Arc<str>,
    pub what: What,
    pub columns: Vec<SourceColumn>,
    /// Which columns are used.
    pub used: Vec<bool>,
    /// The side of an outer join that may have no row, and its condition.
    pub left: bool,
    pub on: Vec<Expr>,
    /// A join that is a source of its own. Its columns keep the names of their tables.
    pub joined: bool,
    /// Its rows are read without locks although the query locks others.
    pub plain: bool,
    pub stands: Option<Stands>,
    /// It is a query of WITH.
    pub with: Option<Shared>,
    /// The view whose query it is.
    pub view: Option<Arc<Table>>,
    /// What may be done with the table or view, unless everything.
    pub guard: Option<Arc<Guard>>,
    pub hinted: Hinted,
}

/// What hints say about the indexes of a table.
#[derive(Clone, Default)]
pub struct Hinted {
    /// These are not to be used.
    pub without: Vec<usize>,
    /// All rows are only to be read if no index leads to fewer.
    pub forced: bool,
}

/// A query of WITH that several sources can read.
#[derive(Clone)]
pub struct Shared {
    /// How many sources read it. It is the same for all of them.
    pub readers: Rc<Cell<usize>>,
    /// It runs once for all of them.
    pub once: bool,
    /// The query without the conditions that have moved into it, if some have, and these.
    pub whole: Vec<Part>,
    pub moved: Vec<Expr>,
}

/// What a source does that stands for a subquery. Its condition is that of `on`.
#[derive(Clone)]
pub struct Stands {
    /// The value or the condition with the subquery itself, which can run for each row instead.
    pub each: Option<Expr>,
    /// The source has rows that can be read once. Otherwise there is only `each`.
    pub once: bool,
    pub role: Role,
}

#[derive(Clone)]
pub enum Role {
    /// Rows stay if the source has one for them.
    Exists,
    /// Rows stay if the source has none for them.
    Missing,
    /// It gives the value of the subquery with this number, by this expression if it is read once.
    Value(u32, Expr),
}

#[derive(Clone)]
pub enum What {
    Table(Arc<Table>),
    /// The rows of one query after the other. All of them are different from each other up to the
    /// last one that says so.
    Derived(Vec<Part>),
    /// A query that reads its own result.
    Recursive(Recursion),
    /// The rows that came last of the recursive query with this number.
    Recent(usize),
    /// Rows that are known.
    Rows(Vec<Vec<OwnedValue>>),
    /// The rows that a function returns for these values.
    Function(Arc<dyn Rows>, Vec<Expr>),
    /// The row of a table that the expressions in its definition read.
    Row(Arc<Definition>),
}

/// A part of a UNION.
#[derive(Clone)]
pub struct Part {
    pub block: Block,
    /// No row comes twice, in this part and those before.
    pub distinct: bool,
    pub how: Combined,
}

/// What happens to the rows of a part and those of all parts before it.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Combined {
    #[default]
    Union,
    Except,
    Intersect,
}

/// The parts after the `first` ones read the result of all.
#[derive(Clone)]
pub struct Recursion {
    pub parts: Vec<Part>,
    pub first: usize,
    pub slot: usize,
}

/// Why a column must not be read.
#[derive(Clone)]
pub enum Secret {
    /// Whoever runs the statement may not read it.
    Column(Arc<Guard>),
    /// It is of this view and made of something that the view may not read.
    Inside(Arc<Table>),
}

impl Secret {
    /// The error for `*` with such a column.
    pub fn refused(&self) -> fundb_engine::Error {
        match self {
            Secret::Column(g) => g.denied(privilege::SELECT),
            Secret::Inside(v) => crate::views::invalid(v),
        }
    }
}

#[derive(Clone)]
pub struct SourceColumn {
    pub name: Arc<str>,
    pub t: Type,
    /// `*` leaves it out.
    pub invisible: bool,
    /// Nobody can name it.
    pub hidden: bool,
    /// The table that it comes from, if the source is a join.
    pub alias: Arc<str>,
    pub schema: Arc<str>,
    pub secret: Option<Secret>,
    /// As in `expr::Column`.
    pub local: bool,
}

#[derive(Clone)]
pub struct Aggregate {
    pub kind: AggregateKind,
    /// None for COUNT(*).
    pub args: Vec<Expr>,
    /// It has the arguments of this other one.
    pub same_as: Option<u32>,
    pub distinct: bool,
    pub t: Type,
}

/// How the rows of a window are divided and sorted.
#[derive(Clone, Debug)]
pub struct Window {
    pub partition: Vec<Expr>,
    pub order: Vec<(Expr, bool)>,
}

/// A function of a window.
#[derive(Clone)]
pub struct Windowed {
    pub over: Over,
    pub args: Vec<Expr>,
    pub frame: Frame,
    /// The number of the window.
    pub window: u32,
}

/// See `fundb_engine::steps::Over`.
#[derive(Clone)]
pub enum Over {
    RowNumber,
    Rank,
    DenseRank,
    CumulativeShare,
    PercentRank,
    Tile,
    Shifted {
        after: bool,
    },
    First,
    Last,
    Nth,
    /// The arguments are those of the function.
    Aggregate(Aggregate),
}

#[derive(Clone)]
pub struct Frame {
    pub first: Bound,
    pub last: Bound,
}

/// See `fundb_engine::steps::Bound`.
#[derive(Clone)]
pub enum Bound {
    Unbounded,
    /// This many rows before or after the present one.
    Rows(Expr, bool),
    Peers,
    /// The value that the order is by, and its limit.
    Value(Expr, Expr),
}

#[derive(Clone)]
pub enum AggregateKind {
    Count,
    Sum,
    Min,
    Max,
    /// One that only MySQL has.
    Own(Arc<dyn fundb_engine::steps::Aggregate>),
}

#[derive(Clone)]
pub struct Output {
    pub e: Expr,
    pub name: Arc<str>,
    /// Columns in it that are outside of aggregates.
    pub loose: Vec<Loose>,
    /// There are aggregates in it.
    pub aggregates: bool,
    /// There are window functions in it.
    pub windowed: bool,
    /// What other clauses can name it by: its text without regard to how columns are written.
    pub text: String,
}

/// A column outside of aggregates.
#[derive(Clone)]
pub struct Loose {
    pub source: u32,
    pub column: u32,
    /// As the statement has it.
    pub name: Box<str>,
    /// In a subquery.
    pub nested: bool,
    /// In something of the select list that is meant by its name, place or text.
    pub listed: bool,
    /// The text of what has it in the specification of a window.
    pub item: Option<Arc<str>>,
}

impl Loose {
    pub fn listed(self) -> Loose {
        Loose {
            listed: true,
            ..self
        }
    }
}

/// A value that a query gets from the one around it, and the parameter for it.
#[derive(Clone)]
pub struct Outer {
    pub e: Expr,
    pub param: u32,
}

#[derive(Clone)]
pub struct Subquery {
    pub block: Block,
    pub kind: SubqueryKind,
    /// What it reads of the block that it is in.
    pub deps: Deps,
}

#[derive(Clone)]
pub enum SubqueryKind {
    /// The value of its only row.
    Value,
    Exists,
    /// Whether the condition holds for one of its rows. It names their columns as columns of the
    /// source `RESULT`, and the values to compare with are parameters.
    Any(Expr),
    /// Whether these values are a row of the result. Both have the same types. The values to
    /// compare with are columns of the source `RESULT`.
    Member {
        of: Vec<Expr>,
        values: Vec<Expr>,
    },
}

/// The number of the source that stands for the result of a query itself.
pub const RESULT: u32 = u32::MAX;

impl From<Block> for Part {
    fn from(block: Block) -> Part {
        Part {
            block,
            distinct: false,
            how: Combined::Union,
        }
    }
}

impl Block {
    /// The columns of its tables that have a name.
    pub fn columns(&self) -> Vec<(Expr, SourceColumn)> {
        let mut found = vec![];
        for (i, s) in self.sources.iter().enumerate() {
            let named = |c: &&SourceColumn| !c.hidden && (s.joined || !s.alias.is_empty());
            for (n, c) in s.columns.iter().enumerate().filter(|c| named(&c.1)) {
                let mut shown = c.clone();
                shown.t.not_null &= !s.left;
                if !s.joined {
                    (shown.alias, shown.schema) = (s.alias.clone(), s.schema.clone());
                }
                found.push((Expr::column_of(i as u32, n as u32, &shown), shown));
            }
        }
        found
    }
}

impl Source {
    pub fn new(alias: &str, schema: &str, what: What, columns: Vec<SourceColumn>) -> Source {
        Source {
            alias: alias.into(),
            schema: schema.into(),
            what,
            used: vec![false; columns.len()],
            columns,
            left: false,
            on: vec![],
            joined: false,
            plain: false,
            stands: None,
            with: None,
            view: None,
            guard: None,
            hinted: Hinted::default(),
        }
    }

    /// A source whose columns keep the names of their tables.
    pub fn joined(mut columns: Vec<SourceColumn>) -> Source {
        columns.iter_mut().for_each(|c| c.local = false);
        let mut s = Source::new("", "", What::Rows(vec![]), columns);
        s.joined = true;
        s
    }

    /// Marks the columns that have UTC in the rows of a table and not in the session.
    pub fn zoned(mut self, of: &[Column], zoned: bool) -> Source {
        for (c, stored) in self.columns.iter_mut().zip(of) {
            c.local = zoned && stored.kind == ColumnType::Timestamp;
        }
        self
    }

    pub fn table(&self) -> Option<&Arc<Table>> {
        match &self.what {
            What::Table(t) => Some(t),
            _ => None,
        }
    }

    /// The values that the rows depend on.
    pub fn args(&self) -> &[Expr] {
        match &self.what {
            What::Function(_, args) => args,
            _ => &[],
        }
    }

    /// The sources that can only come before it, since its rows depend on theirs.
    pub fn needs(&self) -> Deps {
        self.args().iter().fold(0, |d, e| d | e.deps & SOURCES)
    }

    pub fn definition(&self) -> Option<&Definition> {
        match &self.what {
            What::Table(t) => Some(&t.def),
            What::Row(d) => Some(d),
            _ => None,
        }
    }
}

impl SourceColumn {
    pub fn new(name: impl Into<Arc<str>>, t: Type) -> SourceColumn {
        SourceColumn {
            name: name.into(),
            t,
            invisible: false,
            hidden: false,
            alias: "".into(),
            schema: "".into(),
            secret: None,
            local: false,
        }
    }

    /// Fails if it is secret.
    pub fn readable(&self) -> fundb_engine::Result<()> {
        match &self.secret {
            None => Ok(()),
            Some(Secret::Column(g)) => g.need_column(privilege::SELECT, &self.name),
            Some(s) => Err(s.refused()),
        }
    }
}

impl Block {
    /// Calls `f` for the expressions that are computed before rows are grouped.
    pub fn before_groups<'e>(&'e self, f: &mut dyn FnMut(&'e Expr)) {
        self.conditions.iter().for_each(&mut *f);
        for s in &self.sources {
            s.args().iter().chain(&s.on).for_each(&mut *f);
            if let Some(s) = &s.stands {
                s.each.iter().for_each(&mut *f);
                if let Role::Value(_, e) = &s.role {
                    f(e);
                }
            }
        }
        self.group.iter().for_each(&mut *f);
        for a in &self.aggregates {
            a.args.iter().for_each(&mut *f);
        }
    }

    /// Calls `f` for the others.
    pub fn after_groups<'e>(&'e self, f: &mut dyn FnMut(&'e Expr)) {
        self.having.iter().for_each(&mut *f);
        self.out.iter().for_each(|o| f(&o.e));
        self.order.iter().for_each(|o| f(&o.0));
        self.in_windows(0, f);
    }

    /// Calls `f` for all expressions of the block, which it can change. Those in its subqueries
    /// are not among them, but what these read of the block is.
    pub fn each(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        for q in &mut self.subqueries {
            q.each(f);
        }
        self.each_own(f);
    }

    fn each_own(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        for s in &mut self.sources {
            if let What::Function(_, args) = &mut s.what {
                args.iter_mut().for_each(&mut *f);
            }
            s.on.iter_mut().for_each(&mut *f);
        }
        self.conditions.iter_mut().for_each(&mut *f);
        self.implied.iter_mut().for_each(&mut *f);
        self.group.iter_mut().for_each(&mut *f);
        for a in &mut self.aggregates {
            a.args.iter_mut().for_each(&mut *f);
        }
        self.having.iter_mut().for_each(&mut *f);
        self.out.iter_mut().for_each(|o| f(&mut o.e));
        self.order.iter_mut().for_each(|o| f(&mut o.0));
        for w in &mut self.windows {
            w.partition.iter_mut().for_each(&mut *f);
            w.order.iter_mut().for_each(|o| f(&mut o.0));
        }
        for w in &mut self.windowed {
            w.args.iter_mut().for_each(&mut *f);
            for b in [&mut w.frame.first, &mut w.frame.last] {
                match b {
                    Bound::Value(value, limit) => {
                        f(value);
                        f(limit);
                    }
                    Bound::Rows(by, _) => f(by),
                    _ => {}
                }
            }
        }
    }

    /// Finds out again what its expressions need, after something about its subqueries changed.
    pub fn renew(&mut self) {
        let deps: Vec<Deps> = self.subqueries.iter().map(|q| q.deps).collect();
        self.each_own(&mut |e| e.renew(&deps));
    }

    /// Changes leaves in all its expressions.
    pub fn change(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        for q in &mut self.subqueries {
            q.each(&mut |e| {
                e.change(f);
                e.renew(&[]);
            });
            q.renew();
        }
        let deps: Vec<Deps> = self.subqueries.iter().map(|q| q.deps).collect();
        self.each_own(&mut |e| {
            e.change(f);
            e.renew(&deps);
        });
    }
}

impl Subquery {
    /// Calls `f` for what it reads of the block that it is in.
    fn each(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        self.block.outer.iter_mut().for_each(|o| f(&mut o.e));
        if let SubqueryKind::Member { of, .. } = &mut self.kind {
            of.iter_mut().for_each(f);
        }
    }

    /// What it reads of the block that it is in.
    pub fn inputs(&self) -> impl Iterator<Item = &Expr> {
        let of: &[Expr] = match &self.kind {
            SubqueryKind::Member { of, .. } => of,
            _ => &[],
        };
        self.block.outer.iter().map(|o| &o.e).chain(of)
    }

    /// Finds out again which sources it reads.
    fn renew(&mut self) {
        let sources = self.inputs().fold(0, |d, e| d | e.deps & SOURCES);
        self.deps = self.deps & !SOURCES | sources;
    }
}
