//! EXPLAIN: what the planner notes about its steps, and how that is shown.
//!
//! The planner puts a step of its own around each step that has a line in the plan, see
//! `Planner::note`. Otherwise the plan is the one that would run. `tree` finds these steps again,
//! with what was measured of them.

mod json;
mod listing;
mod paths;
mod run;
mod texts;
mod tree;

use crate::expr::Expr;
use crate::optimize::{Choice, How, Looked};
use crate::plan::Planner;
use crate::query::{Block, Combined, Part, Source, What};
use crate::stage::Stage;
use fundb_engine::steps::{JoinKind, Measured, Shown};
use fundb_engine::{Node as Plan, Result};
use json::Json;
pub use run::{RUNS, Traced, reworded};
use std::collections::BTreeSet;
pub use texts::{Params, Texts, looks};
pub use tree::Total;

/// What is done with a statement that is explained.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Explain {
    /// It does not run.
    #[default]
    Plan,
    /// It runs without its changes.
    Analyze,
    /// It runs.
    Run,
}

/// What is known of a plan besides its steps.
#[derive(Default)]
pub struct Explained {
    how: Explain,
    lines: Vec<Line>,
    queries: Vec<Query>,
    /// Those that are in no other one.
    tops: Vec<usize>,
    /// The texts of values that are computed before the plan runs, or come from a query around
    /// another one.
    pub params: Params,
    /// The queries around the present place.
    open: Vec<usize>,
    /// What the next query is.
    next: Role,
    /// Where the next subquery is.
    place: &'static str,
}

/// What a query is for the one around it.
#[derive(Clone, Copy)]
struct Role {
    kind: &'static str,
    dependent: bool,
    place: &'static str,
}

impl Default for Role {
    fn default() -> Role {
        Role {
            kind: "SIMPLE",
            dependent: false,
            place: "",
        }
    }
}

/// A line of the plan.
#[derive(Default)]
pub struct Line {
    text: String,
    /// It says what the line below it is for.
    heading: bool,
    /// For JSON.
    keys: Vec<(&'static str, Json)>,
    /// What is expected, with microseconds.
    rows: Option<f64>,
    cost: f64,
    /// It reads, so that requests are of interest.
    reads: bool,
    /// The steps below it run only if it cannot do without them.
    alone: bool,
}

/// A query, or several ones that UNION or the like combines.
#[derive(Default)]
pub struct Query {
    /// 0 for what combines others.
    number: u32,
    kind: &'static str,
    dependent: bool,
    /// Where it is, if it is a subquery.
    place: &'static str,
    tables: Vec<Read>,
    /// The subqueries in it.
    inner: Vec<usize>,
    /// What it combines, by what word, and whether it has to keep the rows for that.
    parts: Vec<usize>,
    word: &'static str,
    keeps: bool,
    message: &'static str,
    rows: f64,
    cost: f64,
    having: String,
    windows: Vec<String>,
    /// It keeps its rows for groups, and to find the same rows.
    grouped: bool,
    distinct: bool,
    /// It has an ORDER BY, and sorts by this.
    ordered: bool,
    sorted: Vec<String>,
}

/// A source of rows as the older formats have it.
#[derive(Default)]
struct Read {
    name: String,
    access: &'static str,
    possible: Vec<String>,
    key: String,
    key_length: String,
    /// The columns of the key that are used, and what they are compared with.
    parts: Vec<String>,
    refs: Vec<String>,
    used: Vec<String>,
    /// Each time it is read.
    rows: Option<f64>,
    /// How many percent are left.
    filtered: f64,
    cost: f64,
    /// Of the join up to here.
    joined: f64,
    total: f64,
    covering: bool,
    hashed: bool,
    /// There are conditions for its rows.
    checked: bool,
    union: String,
    condition: String,
    /// The query that it is.
    query: Option<usize>,
    /// The lines that read it and that check its rows.
    line: Option<u32>,
    filter: Option<u32>,
}

impl Line {
    pub fn new(text: impl Into<String>, access: &'static str) -> Line {
        Line {
            text: text.into(),
            keys: vec![("access_type", access.into())],
            ..Line::default()
        }
    }

    fn with(mut self, key: &'static str, value: impl Into<Json>) -> Line {
        self.keys.push((key, value.into()));
        self
    }

    pub fn expect(mut self, rows: f64, cost: f64) -> Line {
        (self.rows, self.cost) = (Some(rows), cost);
        self
    }

    fn expect_of(self, q: &Query) -> Line {
        self.expect(q.rows, q.cost)
    }
}

/// The line for the rows of a table that only the statement has.
pub fn table_scan(name: &str) -> Line {
    Line::new(format!("Table scan on {name}"), "table").with("table_name", name)
}

const TEMPORARY: &str = "<temporary>";

impl Planner<'_> {
    pub fn explains(&self) -> bool {
        self.explain.is_some()
    }

    /// Gives the last step of a stage a line.
    pub fn note(&mut self, stage: &mut Stage, line: impl FnOnce(&Query) -> Line) {
        if let Some(step) = self.line(line) {
            stage.measure(step);
        }
    }

    /// The same for a step that is complete.
    pub fn noted(
        &mut self,
        below: Box<dyn Plan>,
        line: impl FnOnce(&Query) -> Line,
    ) -> Box<dyn Plan> {
        match self.line(line) {
            Some(step) => Box::new(Measured { below, step }),
            None => below,
        }
    }

    /// Adds a line and returns its number.
    fn line(&mut self, line: impl FnOnce(&Query) -> Line) -> Option<u32> {
        let x = self.explain.as_mut()?;
        let none = Query::default();
        let line = line(x.open.last().map_or(&none, |i| &x.queries[*i]));
        x.lines.push(line);
        Some(x.lines.len() as u32 - 1)
    }

    fn open(&mut self) -> Option<&mut Query> {
        let x = self.explain.as_mut()?;
        x.queries.get_mut(*x.open.last()?)
    }

    fn tell(&mut self, f: impl FnOnce(&mut Query)) {
        if let Some(q) = self.open() {
            f(q);
        }
    }

    /// The text of something in a block.
    fn text<T: Default>(&self, b: &Block, f: impl FnOnce(&Texts) -> T) -> T {
        let texts = self.explain.as_ref().map(|x| Texts::of(b, &x.params));
        texts.map_or_else(T::default, |t| f(&t))
    }

    /// Notes what a parameter stands for.
    pub fn name_param(&mut self, param: u32, b: &Block, e: &Expr) {
        let text = self.text(b, |t| t.outer(e));
        if let Some(x) = &mut self.explain {
            x.params.insert(param, text);
        }
    }

    /// Says where subqueries are from now on. Returns where they were before.
    pub fn placed(&mut self, place: &'static str) -> &'static str {
        let x = self.explain.as_mut();
        x.map_or("", |x| std::mem::replace(&mut x.place, place))
    }

    /// Says what the next query is.
    pub fn comes(&mut self, kind: &'static str, b: &Block) {
        let Some(x) = &mut self.explain else { return };
        x.next = Role {
            kind,
            dependent: !b.outer.is_empty(),
            place: match kind {
                "SUBQUERY" if x.place.is_empty() => "projection",
                "SUBQUERY" => x.place,
                _ => "",
            },
        };
    }

    /// Begins to note things about a block. `end` has to follow.
    pub fn begin(&mut self, b: &Block) -> Result<()> {
        if !self.explains() {
            return Ok(());
        }
        let (rows, cost) = self.size(b)?;
        let around =
            |s: &Source| matches!(&s.what, What::Derived(p) if p.len() > 1) && s.alias.is_empty();
        let combines = b.number == 0 && matches!(&b.sources[..], [s] if around(s));
        self.opened(Query {
            number: b.number,
            word: if combines { "union" } else { "" },
            rows,
            cost,
            ordered: !b.order.is_empty(),
            ..Query::default()
        });
        Ok(())
    }

    /// Begins with a statement that stores rows.
    pub fn begin_insert(&mut self, kind: &'static str, table: &str) {
        self.comes(kind, &Block::default());
        self.opened(Query {
            number: 1,
            tables: vec![Read {
                name: table.into(),
                access: "ALL",
                ..Read::default()
            }],
            ..Query::default()
        });
        self.end();
    }

    fn opened(&mut self, mut q: Query) {
        let Some(x) = &mut self.explain else { return };
        let role = std::mem::take(&mut x.next);
        (q.kind, q.dependent, q.place) = (role.kind, role.dependent, role.place);
        let n = x.queries.len();
        match x.open.last().map(|i| &mut x.queries[*i]) {
            None => x.tops.push(n),
            Some(around) if role.kind == "SUBQUERY" => around.inner.push(n),
            Some(around) if !around.word.is_empty() => {
                if role.kind == FIRST {
                    q.kind = around.kind;
                }
                around.parts.push(n);
            }
            Some(around) => {
                if let Some(t) = around.tables.last_mut() {
                    t.query = Some(n);
                }
            }
        }
        x.queries.push(q);
        x.open.push(n);
        x.place = "";
    }

    pub fn end(&mut self) {
        if let Some(x) = &mut self.explain {
            x.open.pop();
        }
    }

    /// Begins with the queries that are combined for a source. Returns whether `end` has to
    /// follow.
    pub fn combines(&mut self, parts: &[Part], recursive: bool) -> bool {
        let Some(q) = self.open() else { return false };
        let new = q.word.is_empty();
        if new {
            self.comes("DERIVED", &parts[0].block);
            self.opened(Query::default());
        }
        let other = parts.iter().rev().find(|p| p.how != Combined::Union);
        let whole = |p: &Part| p.distinct || p.how != Combined::Union;
        let keeps = recursive || parts.iter().any(whole);
        self.tell(|q| {
            q.word = match other.map(|p| p.how) {
                Some(Combined::Except) => "except",
                Some(_) => "intersect",
                None => "union",
            };
            q.keeps = keeps || q.ordered;
        });
        new
    }

    /// Says what part `i` of such queries is.
    pub fn comes_part(&mut self, i: usize, b: &Block) {
        self.comes(if i == 0 { FIRST } else { "UNION" }, b);
    }

    /// The line for conditions that are checked. They belong to the last source that was read.
    pub fn note_filter(&mut self, stage: &mut Stage, b: &Block, of: &[&Expr], rows: Option<f64>) {
        if of.is_empty() || !self.explains() {
            return;
        }
        let (text, columns) = self.text(b, |t| (t.all(of), t.columns(of)));
        let condition = text.clone();
        let step = self.line(|q| {
            let line = Line::new(format!("Filter: {text}"), "filter")
                .with("condition", text)
                .with("filter_columns", columns);
            match rows {
                Some(rows) => line.expect(rows, q.tables.last().map_or(q.cost, |t| t.total)),
                None => line,
            }
        });
        if let Some(step) = step {
            stage.measure(step);
        }
        self.tell(|q| {
            if let Some(t) = q.tables.last_mut() {
                (t.checked, t.filter) = (true, step);
                t.condition = match t.condition.is_empty() {
                    true => condition,
                    false => format!("({} and {condition})", t.condition),
                };
            }
        });
    }

    pub fn note_having(&mut self, stage: &mut Stage, b: &Block) {
        let of: Vec<&Expr> = b.having.iter().collect();
        if of.is_empty() || !self.explains() {
            return;
        }
        let text = self.text(b, |t| t.all(&of));
        self.tell(|q| q.having = text.clone());
        self.note(stage, |q| {
            Line::new(format!("Filter: {text}"), "filter")
                .with("condition", text)
                .expect_of(q)
        });
    }

    /// Makes a place for a source whose query is planned before the source is noted.
    pub fn expect_read(&mut self, source: &Source) {
        if matches!(source.what, What::Derived(_) | What::Recursive(_)) {
            self.tell(|q| q.tables.push(Read::default()));
        }
    }

    /// Notes how a source is read. Returns the number of the line.
    pub fn note_read(
        &mut self,
        b: &Block,
        c: &Choice,
        looked: Looked,
        reads: &BTreeSet<u32>,
    ) -> Option<u32> {
        let x = self.explain.as_ref()?;
        let source = &b.sources[c.source];
        let names = reads.iter().map(|c| &source.columns[*c as usize]);
        let names = names.filter(|c| !c.hidden && !c.name.is_empty());
        let mut read = Read {
            name: match source.alias.is_empty() {
                true => "<subquery>".into(),
                false => source.alias.to_string(),
            },
            access: "ALL",
            possible: looked.possible,
            used: names.map(|c| c.name.to_string()).collect(),
            rows: Some(looked.rows),
            filtered: looked.filtered,
            cost: looked.cost,
            joined: c.rows,
            total: c.cost,
            hashed: matches!(c.how, How::Once(_)),
            ..Read::default()
        };
        let name = read.name.clone();
        let mut line = match (&source.what, &c.path) {
            (What::Table(t), Some(p)) => {
                read.covering = paths::is_covering(t, p, reads);
                let mut line = paths::line(&Texts::of(b, &x.params), t, p, &mut read);
                if c.reverse {
                    line.text += " (reverse)";
                    line = line.with("reverse", true);
                }
                line.with("covering", read.covering)
                    .with("schema_name", &*t.schema)
            }
            (What::Recent(_), _) => {
                Line::new(format!("Scan new records on {name}"), "scan_new_records")
            }
            (What::Derived(_), _) if source.with.as_ref().is_none_or(|w| !w.once) => {
                Line::new(format!("Stream results as {name}"), "stream")
            }
            (What::Function(..), _) => {
                Line::new(format!("Table function {name}"), "table_function")
            }
            _ => Line::new(format!("Table scan on {name}"), "table"),
        };
        line = line
            .with("table_name", name)
            .with("used_columns", read.used.clone())
            .expect(looked.rows, looked.cost);
        line.reads = source.table().is_some();
        let x = self.explain.as_mut()?;
        // Queries that are combined are there without a name.
        if !source.alias.is_empty() {
            read.line = Some(x.lines.len() as u32);
            x.lines.push(line);
        }
        let q = &mut x.queries[*x.open.last()?];
        if let Some(place) = q.tables.pop_if(|t| t.name.is_empty()) {
            read.query = place.query;
        }
        let number = read.line;
        q.tables.push(read);
        number
    }

    /// The line of a join. `rest` is checked besides what the join looks for.
    pub fn note_join(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        c: &Choice,
        (kind, rest): (JoinKind, &[&Expr]),
    ) {
        if !self.explains() {
            return;
        }
        let each = |t: &Texts, l: &[&Expr]| l.iter().map(|e| t.condition(e)).collect::<Vec<_>>();
        let extra = self.text(b, |t| each(t, rest));
        let word = match kind {
            JoinKind::Inner => "inner join",
            JoinKind::Left | JoinKind::First => "left join",
            JoinKind::Semi => "semijoin",
            JoinKind::Anti => "antijoin",
        };
        let (mut text, on, way) = match &c.how {
            How::Once(hashed) => {
                let on = self.text(b, |t| each(t, hashed));
                let keys = match on.is_empty() {
                    true => "(no condition)".into(),
                    false => on.join(", "),
                };
                let word = match kind {
                    JoinKind::Inner => "Inner hash join",
                    JoinKind::Left | JoinKind::First => "Left hash join",
                    JoinKind::Semi => "Hash semijoin",
                    JoinKind::Anti => "Hash antijoin",
                };
                (format!("{word} {keys}"), on, "hash")
            }
            _ => (format!("Nested loop {word}"), vec![], "nested_loop"),
        };
        if !extra.is_empty() {
            text += &format!(", extra conditions: {}", extra.join(" and "));
        }
        let all: Vec<String> = on.iter().chain(&extra).cloned().collect();
        self.tell(|q| {
            if let Some(t) = q.tables.last_mut().filter(|_| !all.is_empty()) {
                t.checked = true;
                t.condition = match &all[..] {
                    [one] if t.condition.is_empty() => one.clone(),
                    all => {
                        let before = Some(t.condition.clone()).filter(|c| !c.is_empty());
                        let all: Vec<String> = before.into_iter().chain(all.to_vec()).collect();
                        format!("({})", all.join(" and "))
                    }
                };
            }
        });
        let (rows, cost) = (c.rows, c.cost);
        self.note(stage, |_| {
            Line::new(text, "join")
                .with("join_type", word)
                .with("join_algorithm", way)
                .with("hash_condition", on)
                .with("extra_condition", extra)
                .expect(rows, cost)
        });
    }

    pub fn note_heading(&mut self, stage: &mut Stage, text: &str) {
        self.note(stage, |_| Line {
            text: text.into(),
            heading: true,
            ..Line::default()
        });
    }

    /// How many queries there are so far.
    pub fn queries(&self) -> usize {
        self.explain.as_ref().map_or(0, |x| x.queries.len())
    }

    /// The heading of the subquery that has become query `n`.
    pub fn note_subquery(&mut self, inner: &mut Stage, n: usize) {
        let Some(x) = &self.explain else { return };
        let q = &x.queries[n];
        let how = match q.dependent {
            true => "dependent",
            false => "run only once",
        };
        let (number, place, dependent) = (x.number(q), q.place, q.dependent);
        self.note(inner, |_| {
            let text = format!("Select #{number} (subquery in {place}; {how})");
            let line = Line {
                text,
                heading: true,
                ..Line::default()
            };
            line.with("subquery", true)
                .with("dependent", dependent)
                .with("cacheable", !dependent)
                .with("subquery_location", place)
        });
    }

    /// The two lines for rows that were kept in a table.
    pub fn note_kept(&mut self, below: Box<dyn Plan>, word: &str, text: String) -> Box<dyn Plan> {
        let name = word.to_lowercase();
        let made = self.noted(below, |q| {
            let line = Line::new(text, "materialize").with("temp_table", true);
            line.expect_of(q)
        });
        self.noted(made, |q| {
            table_scan(&format!("<{name} temporary>")).expect_of(q)
        })
    }

    /// The two lines for the rows of a query of WITH.
    pub fn note_made(&mut self, below: Box<dyn Plan>, text: String) -> Box<dyn Plan> {
        self.noted(below, |q| {
            let line = Line::new(text, "materialize").with("temp_table", true);
            line.expect_of(q)
        })
    }

    pub fn note_recursion(&mut self, stage: &mut Stage, name: &str) {
        let text = format!("Materialize recursive CTE {name}");
        self.note(stage, |_| {
            Line::new(text, "materialize")
                .with("recursive", true)
                .with("temp_table", true)
        });
    }

    pub fn note_append(&mut self, stage: &mut Stage) {
        self.note(stage, |_| Line::new("Append", "append"));
    }

    /// Gives the steps of a complete node a heading.
    pub fn headed(&mut self, below: Box<dyn Plan>, text: &str) -> Box<dyn Plan> {
        self.noted(below, |_| Line {
            text: text.into(),
            heading: true,
            ..Line::default()
        })
    }

    /// A row without columns.
    pub fn one_row(&mut self) -> Stage {
        let mut stage = crate::plan::one_row();
        self.note_rows(&mut stage, 1);
        stage
    }

    /// The line for rows that the statement has.
    pub fn note_rows(&mut self, stage: &mut Stage, count: usize) {
        self.note(stage, |_| {
            let text = "Rows fetched before execution";
            Line::new(text, "rows_fetched_before_execution").expect(count as f64, 0.0)
        });
    }

    /// The line for the first row of an index, which has the smallest or the largest value.
    pub fn note_first(&mut self, stage: &mut Stage) {
        self.note(stage, |_| {
            Line::new("Limit: 1 row(s)", "limit")
                .with("limit", 1u64)
                .expect(1.0, 0.0)
        });
    }

    /// The line for a step that changes rows of some sources.
    pub fn note_change(
        &mut self,
        node: Box<dyn Plan>,
        what: &str,
        access: &'static str,
        b: &Block,
        of: &[usize],
    ) -> Box<dyn Plan> {
        let names: Vec<String> = of.iter().map(|i| b.sources[*i].alias.to_string()).collect();
        let text = format!("{what} {} (buffered)", names.join(", "));
        let node = self.only_shown(node);
        let node = self.noted(node, |q| {
            Line::new(text, access).with("tables", names).expect_of(q)
        });
        self.end();
        node
    }

    /// The line for a step that stores rows.
    pub fn note_stored(&mut self, node: Box<dyn Plan>, replaces: bool, t: &str) -> Box<dyn Plan> {
        let (what, access) = match replaces {
            true => ("Replace", "replace"),
            false => ("Insert", "insert"),
        };
        let node = self.only_shown(node);
        self.noted(node, |_| {
            Line::new(format!("{what} into {t}"), access).with("table_name", t)
        })
    }

    /// Keeps a query from running if only its plan is wanted.
    pub fn only_planned(&self, plan: Box<dyn Plan>) -> Box<dyn Plan> {
        match self.explain.as_ref().map(|x| x.how) {
            Some(Explain::Plan) => Box::new(Shown { plan, finds: false }),
            _ => plan,
        }
    }

    /// Keeps a step from making its changes, unless these are wanted.
    fn only_shown(&mut self, plan: Box<dyn Plan>) -> Box<dyn Plan> {
        match self.explain.as_ref().map(|x| x.how) {
            None | Some(Explain::Run) => plan,
            Some(how) => Box::new(Shown {
                plan,
                finds: how == Explain::Analyze,
            }),
        }
    }

    pub fn note_distinct(&mut self, stage: &mut Stage) {
        self.tell(|q| q.distinct = true);
        self.note(stage, |q| {
            Line::new("Temporary table with deduplication", "materialize")
                .with("deduplication", true)
                .with("temp_table", true)
                .expect_of(q)
        });
        self.note(stage, |q| table_scan(TEMPORARY).expect_of(q));
    }

    pub fn note_windows(&mut self, stage: &mut Stage, b: &Block) {
        if !self.explains() {
            return;
        }
        let list = self.text(b, |t| t.windows());
        let text = format!("Window aggregate: {}", list.join(", "));
        self.tell(|q| q.windows = list.clone());
        self.note(stage, |_| {
            Line::new(text, "window")
                .with("functions", list)
                .with("buffering", true)
        });
    }

    pub fn note_groups(&mut self, stage: &mut Stage, b: &Block, ordered: bool) {
        if !self.explains() {
            return;
        }
        let functions = self.text(b, |t| t.aggregates());
        let by = self.text(b, |t| b.group.iter().map(|e| t.expr(e)).collect::<Vec<_>>());
        if !b.group.is_empty() && !ordered {
            self.tell(|q| q.grouped = true);
            self.note(stage, |q| {
                Line::new("Aggregate using temporary table", "temp_table_aggregate")
                    .with("functions", functions)
                    .with("group_by", by)
                    .expect_of(q)
            });
            return self.note(stage, |q| table_scan(TEMPORARY).expect_of(q));
        }
        let mut text = match b.group.is_empty() {
            true => "Aggregate".to_string(),
            false => "Group aggregate".to_string(),
        };
        if !functions.is_empty() {
            text += &format!(": {}", functions.join(", "));
        }
        self.note(stage, |q| {
            Line::new(text, "aggregate")
                .with("functions", functions)
                .with("group_by", by)
                .expect_of(q)
        });
    }

    /// The line for a number of rows that the store knows.
    pub fn note_count(&mut self, stage: &mut Stage, name: &str) {
        self.tell(|q| q.message = "Select tables optimized away");
        self.note(stage, |q| Line {
            alone: true,
            ..Line::new(format!("Count rows in {name}"), "count_rows")
                .with("table_name", name)
                .expect_of(q)
        });
    }

    /// The line for conditions that are the same for all rows, if none has to be read.
    pub fn note_gate(&mut self, stage: &mut Stage, closed: bool) {
        if !closed {
            return;
        }
        const WHY: &str = "Impossible WHERE";
        self.tell(|q| q.message = WHY);
        self.note(stage, |_| Line {
            alone: true,
            ..Line::new(format!("Zero rows ({WHY})"), "zero_rows")
                .with("zero_rows_cause", WHY)
                .expect(0.0, 0.0)
        });
    }

    pub fn note_sort(&mut self, stage: &mut Stage, b: &Block, limited: bool) {
        if !self.explains() {
            return;
        }
        let item = |t: &Texts, (e, d): &(Expr, bool)| t.expr(e) + if *d { " DESC" } else { "" };
        let fields = self.text(b, |t| {
            b.order.iter().map(|o| item(t, o)).collect::<Vec<_>>()
        });
        let mut text = format!("Sort: {}", fields.join(", "));
        let (skip, count) = self.limits(b);
        let most = limited.then_some(skip.saturating_add(count));
        if let Some(n) = most {
            text += &format!(", limit input to {n} row(s) per chunk");
        }
        self.tell(|q| q.sorted = fields.clone());
        self.note(stage, |q| {
            let line = Line::new(text, "sort").with("sort_fields", fields);
            let line = match most {
                Some(n) => line.with("per_chunk_limit", n),
                None => line,
            };
            line.expect_of(q)
        });
    }

    /// The rows that a LIMIT leaves out, and the most that are left.
    fn limits(&self, b: &Block) -> (u64, u64) {
        let of = |e: &Option<Expr>, other| e.as_ref().map_or(other, |e| self.known.limit(e) as u64);
        (of(&b.offset, 0), of(&b.limit, u64::MAX))
    }

    /// The line of a LIMIT. With `all` it reads the other rows too.
    pub fn note_limit(&mut self, stage: &mut Stage, b: &Block, all: bool) {
        if !self.explains() {
            return;
        }
        let (skip, count) = self.limits(b);
        let mut text = match skip {
            0 => format!("Limit: {count} row(s)"),
            skip => format!("Limit/Offset: {count}/{skip} row(s)"),
        };
        if all {
            text += " (no early end due to SQL_CALC_FOUND_ROWS)";
        }
        self.note(stage, |q| {
            Line::new(text, "limit")
                .with("limit", count.saturating_add(skip))
                .with("limit_offset", skip)
                .expect(q.rows.min(count as f64), q.cost)
        });
    }
}

/// The first one of several queries that are combined. It is shown as what all of them are.
const FIRST: &str = "";

impl Explained {
    /// For a statement whose parameters have these values.
    pub fn of(how: Explain, values: &[fundb_store::OwnedValue]) -> Explained {
        let text = |v: &fundb_store::OwnedValue| (texts::constant(&v.get()), None);
        Explained {
            how,
            params: (0..).zip(values.iter().map(text)).collect(),
            ..Explained::default()
        }
    }

    /// The number that is shown for a query, which is that of the first one if it combines
    /// several.
    fn number(&self, q: &Query) -> u32 {
        match q.parts.first() {
            Some(p) if q.number == 0 => self.number(&self.queries[*p]),
            _ => q.number.max(1),
        }
    }
}
