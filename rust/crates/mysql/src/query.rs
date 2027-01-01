//! Queries after the names in them were looked up: what the binder makes and the planner reads.

use crate::expr::{Deps, Expr};
use crate::types::Type;
use fundb_store::table::Table;
use fundb_store::{OwnedValue, RowLock};
use std::sync::Arc;

/// A SELECT, or a part of FROM that is joined on its own.
#[derive(Default)]
pub struct Block {
    pub sources: Vec<Source>,
    /// The conditions of WHERE and of inner joins, which all have to hold.
    pub conditions: Vec<Expr>,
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
}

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
}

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
}

/// A part of a UNION.
pub struct Part {
    pub block: Block,
    /// No row comes twice, in this part and those before.
    pub distinct: bool,
}

/// The parts after the `first` ones read the result of all.
pub struct Recursion {
    pub parts: Vec<Part>,
    pub first: usize,
    pub slot: usize,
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
}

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
#[derive(Debug)]
pub struct Window {
    pub partition: Vec<Expr>,
    pub order: Vec<(Expr, bool)>,
}

/// A function of a window.
pub struct Windowed {
    pub over: Over,
    pub args: Vec<Expr>,
    pub frame: Frame,
    /// The number of the window.
    pub window: u32,
}

/// See `fundb_engine::steps::Over`.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggregateKind {
    Count,
    Sum,
    Min,
    Max,
}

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
    /// The text of what has it in the specification of a window.
    pub item: Option<Arc<str>>,
}

/// A value that a query gets from the one around it, and the parameter for it.
pub struct Outer {
    pub e: Expr,
    pub param: u32,
}

pub struct Subquery {
    pub block: Block,
    pub kind: SubqueryKind,
    /// What it reads of the block that it is in.
    pub deps: Deps,
}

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
        }
    }

    /// A source whose columns keep the names of their tables.
    pub fn joined(columns: Vec<SourceColumn>) -> Source {
        let mut s = Source::new("", "", What::Rows(vec![]), columns);
        s.joined = true;
        s
    }

    pub fn table(&self) -> Option<&Arc<Table>> {
        match &self.what {
            What::Table(t) => Some(t),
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
        }
    }
}
