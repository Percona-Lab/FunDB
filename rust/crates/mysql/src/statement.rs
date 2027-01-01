//! Statements between their text and their run: syntax trees and plans, which all sessions share.
//!
//! A text has its literals taken out first, see `text`. What is left of it finds the syntax tree
//! (`Shape`), and the tree along with the types of the parameters and the settings that matter
//! finds the plan (`Planned`).

use crate::accounts;
use crate::ddl::rewrite::rewritten;
use crate::error::{error, unsupported};
use crate::estimate::{Known, Test};
use crate::explain::{self, Explain, Explained};
use crate::expr::{Build, Expr};
use crate::fields;
use crate::front::lock;
use crate::listing;
use crate::optimize::Costs;
use crate::plan::{Before, Planner};
use crate::query::{Block, Output};
use crate::scope::{Binder, FIELDS, Given, Scope, WHERE};
use crate::stats::Pattern;
use crate::text::{Normal, normalise};
use crate::types::{Firm, Type};
use crate::variables::{COMPATIBILITY, Vars, reworded};
use crate::write::{Change, Inserts};
use fundb_engine::{Cache, Context, Node, Operand, Result};
use fundb_parser::{
    self as parser, Expr as Ast, HintData, HintSetVar, NodeRef, Parser, SelectLockType, SetOprNode,
    ShowStmt, ShowStmtType, Stmt, TableOptimizerHint, deep,
};
use fundb_store::accounts::privilege;
use fundb_store::table::Table;
use fundb_store::{Catalog, Database, OwnedValue, Statistics, Value};
use fundb_wire::Columns;
use jiff::tz::TimeZone;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

/// The syntax tree of a text.
pub struct Shape {
    id: u64,
    pub statements: Vec<Stmt>,
    /// For statistics, if it is one statement without a plan.
    pub pattern: OnceLock<Arc<Pattern>>,
    /// How long the hint MAX_EXECUTION_TIME allows it to take. 0 is for ever.
    pub time: Option<Duration>,
    /// Where the parameters are in the text.
    pub markers: Vec<u32>,
    /// It names tables. Without them a statement needs no transaction.
    pub tables: bool,
    /// A query locks the rows that it reads for itself.
    pub locks: bool,
    /// A query shares the locks of the rows that it reads.
    pub shares: bool,
    /// The system variables that it reads, and whether it asks for the global values.
    pub system: Vec<(Box<str>, bool)>,
    /// The hints SET_VAR.
    pub hints: Vec<HintSetVar>,
    /// Parameters that stand for literals on which the plan depends.
    fixed: Mutex<Vec<u32>>,
    has_fixed: AtomicBool,
}

impl Shape {
    /// For statements that are not kept.
    pub fn of(statements: Vec<Stmt>) -> Shape {
        let mut shape = Shape::empty();
        for s in &statements {
            shape.note(s.into());
        }
        shape.markers.sort_unstable();
        shape.time = statements.first().and_then(time_of);
        shape.statements = statements;
        shape
    }

    /// For a single expression.
    pub fn of_expr(e: &Ast) -> Shape {
        let mut shape = Shape::empty();
        shape.note(e.into());
        shape
    }

    fn empty() -> Shape {
        Shape {
            id: 0,
            statements: vec![],
            pattern: OnceLock::new(),
            time: None,
            markers: vec![],
            tables: false,
            locks: false,
            shares: false,
            system: vec![],
            hints: vec![],
            fixed: Mutex::default(),
            has_fixed: AtomicBool::new(false),
        }
    }

    fn hint(&mut self, h: &TableOptimizerHint) {
        if let HintData::SetVar(v) = &h.hint_data {
            self.hints.push((**v).clone());
        }
    }

    /// Notes what matters about a part of the tree.
    fn note(&mut self, n: NodeRef) {
        walk(n, &mut |n| match n {
            NodeRef::ParamMarkerExpr(x) => self.markers.push(x.offset),
            NodeRef::TableName(x) => {
                self.tables = true;
                let name = x.name.l().as_str();
                if name.ends_with("variables") || name == "variables_info" {
                    // It has global values.
                    self.system.push((COMPATIBILITY.into(), true));
                }
            }
            NodeRef::VariableExpr(x) if x.is_system => {
                let name = x.name.as_str().to_ascii_lowercase();
                self.system.push((name.into(), x.is_global));
            }
            NodeRef::TableOptimizerHint(x) => self.hint(x),
            // The hints of a change are no children of it.
            NodeRef::InsertStmt(x) => x.table_hints.iter().for_each(|h| self.hint(h)),
            NodeRef::UpdateStmt(x) => x.table_hints.iter().for_each(|h| self.hint(h)),
            NodeRef::DeleteStmt(x) => x.table_hints.iter().for_each(|h| self.hint(h)),
            NodeRef::SelectStmt(x) => {
                let how = x.lock_info.as_ref().map(|l| l.lock_type);
                match how.unwrap_or_default() {
                    SelectLockType::None => {}
                    SelectLockType::ForShare
                    | SelectLockType::ForShareNoWait
                    | SelectLockType::ForShareSkipLocked => self.shares = true,
                    _ => self.locks = true,
                }
            }
            _ => {}
        });
    }
}

/// What is asked for in the terms of the planner.
#[derive(Clone, Copy)]
pub enum Task<'s> {
    Query(&'s Stmt),
    Change(&'s Stmt),
    /// One row with these values.
    Values(&'s [Ast]),
    Show(&'s ShowStmt),
    /// Something of the first two kinds.
    Explain(&'s Stmt, Explain),
}

/// What a plan is for.
#[derive(Clone, Copy, Debug)]
pub enum Purpose {
    Rows,
    Insert(Inserts),
    Update,
    Delete,
}

/// A plan with all that is needed to run it.
pub struct Planned {
    pub node: Box<dyn Node>,
    /// The values of a row of the result.
    pub out: Vec<Operand>,
    /// They are these registers, one after the other.
    pub range: Option<(usize, usize)>,
    pub fields: Columns,
    pub before: Vec<Before>,
    pub numbers: Vec<u32>,
    /// How many parameters there are, with those that the plan has added.
    pub params: usize,
    pub purpose: Purpose,
    /// The tables that it changes.
    pub tables: Vec<Arc<Table>>,
    /// The query has a LIMIT, so that `sql_select_limit` does not count.
    pub limited: bool,
    /// A change with IGNORE, for which what would be errors in strict mode are warnings.
    pub ignore: bool,
    /// See `Changing::unsafe_rows`.
    pub unsafe_rows: bool,
    /// Warnings about the text of the statement.
    pub notes: Vec<fundb_engine::Raised>,
    /// It can be used once only.
    volatile: bool,
    uses: Vec<Arc<Table>>,
    statistics: Vec<Weak<Statistics>>,
    /// The edition of the speed for which it was made.
    speed: u32,
    /// What tells whether it is right for other values, and what that says for its own.
    tests: Vec<Test>,
    buckets: Vec<u8>,
    /// Tests read values that are computed from those of the statement.
    computed: bool,
    /// Tables of which it was made without statistics.
    missing: Vec<Arc<Table>>,
    packing: Arc<fundb_store::compress::Dictionaries>,
    /// For statistics.
    pub pattern: OnceLock<Arc<Pattern>>,
    /// What its steps are, if it is to be shown.
    pub explained: Option<Explained>,
}

impl Planned {
    /// Whether the plan is right for these definitions.
    fn fits(&self, db: &Database, c: &Catalog) -> bool {
        let same = |t: &Arc<Table>| {
            c.table(&t.schema, &t.name)
                .is_some_and(|now| Arc::ptr_eq(now, t))
        };
        let fresh = |s: &Weak<Statistics>| s.upgrade().is_some_and(|s| !s.is_stale());
        self.uses.iter().all(same)
            && Arc::ptr_eq(&self.packing, &c.packing)
            && self.statistics.iter().all(fresh)
            && (self.statistics.is_empty() || self.speed == db.speed_edition())
    }

    /// The values of the parameters that the tests read.
    fn values<'v>(&self, vars: &Vars, given: &'v [OwnedValue]) -> Cow<'v, [OwnedValue]> {
        if !self.computed {
            return Cow::Borrowed(given);
        }
        let front = vars.front(vars.now(), false);
        let mut cx = Context::new(&front, given.to_vec());
        cx.params.resize(self.params, OwnedValue::default());
        for b in &self.before {
            if let Ok(v) = cx.quietly(|cx| b.compute(cx)) {
                cx.params[b.param as usize] = v;
            }
        }
        Cow::Owned(cx.params)
    }

    /// Tables whose statistics would make a better plan, if they can be had.
    pub fn missing(&self) -> &[Arc<Table>] {
        &self.missing
    }
}

/// What the last statement needed, to be used again.
#[derive(Default)]
pub struct Scratch {
    normal: Normal,
    pub key: Vec<u8>,
}

/// Trees and plans of a server.
pub struct Statements {
    shapes: Cache<Vec<u8>, Shape>,
    plans: Cache<Vec<u8>, Planned>,
    next: AtomicU64,
}

/// The values of the parameters of a statement.
#[derive(Clone, Copy)]
pub struct Values<'v> {
    pub values: &'v [OwnedValue],
    /// They stand for literals in the text, not for parameters that the user has written.
    pub literals: bool,
}

/// What a text takes as a syntax tree: some bytes, and more for each byte of its length. This and
/// `PLAN` were measured with SIZES=1 of the server's benchmark `statements`.
const TREE: (usize, usize) = (700, 24);
/// The same for a plan.
const PLAN: (usize, usize) = (1100, 48);
/// Longer texts are not worth keeping: what they take is large, and they hardly come again.
const LONGEST: usize = 64 << 10;

fn looks_up(s: &Stmt) -> bool {
    matches!(
        s,
        Stmt::Select(_)
            | Stmt::SetOpr(_)
            | Stmt::Insert(_)
            | Stmt::Update(_)
            | Stmt::Delete(_)
            | Stmt::Begin(_)
            | Stmt::Commit(_)
            | Stmt::Rollback(_)
    )
}

/// What the hint MAX_EXECUTION_TIME says in the first SELECT of a statement.
fn time_of(s: &Stmt) -> Option<Duration> {
    let hints = match s {
        Stmt::Select(x) => &x.table_hints,
        Stmt::SetOpr(x) => match x.select_list.selects.first()? {
            SetOprNode::Select(x) => &x.table_hints,
            _ => return None,
        },
        _ => return None,
    };
    hints.iter().find_map(|h| match h.hint_data {
        HintData::Uint(ms) if h.hint_name.l().as_bytes() == b"max_execution_time" => {
            Some(Duration::from_millis(ms.min(u32::MAX as u64)))
        }
        _ => None,
    })
}

/// Calls `f` for all parts of a tree.
pub(crate) fn walk(n: NodeRef, f: &mut dyn FnMut(NodeRef)) {
    f(n);
    n.children(&mut |c| deep(|| walk(c, f)));
}

/// Errors of the parser that MySQL reports with their own number, not as one of syntax.
const OWN: [u32; 20] = [
    1083, 1426, 1367, 1210, 1221, 1425, 1427, 1439, 1800, 1801, 1059, 1103, 1102, 1480, 1492, 1500,
    1504, 1653, 1657, 1818,
];

/// MySQL's words for what the parser writes as `line 1 column 2 near "text" `.
fn near(text: &str) -> Option<String> {
    let (line, rest) = text.strip_prefix("line ")?.split_once(" column ")?;
    let (_, rest) = rest.split_once(" near \"")?;
    let rest = match rest.strip_suffix("\" ") {
        Some(rest) => rest,
        None => rest.rsplit_once("\" (total length ")?.0,
    };
    let rest = &rest[..rest.floor_char_boundary(80)];
    let rest = rest.replace(|c| c > '\u{ffff}', "?");
    Some(format!(
        "check the manual that corresponds to your MySQL server version for the right syntax to \
         use near '{rest}' at line {line}"
    ))
}

/// An error of the parser with the number and text that MySQL has for it.
pub fn syntax(e: &parser::Error, maria: bool) -> fundb_engine::Error {
    let code = e.code() as u32;
    match code {
        1115 => unsupported(String::from_utf8_lossy(e.message())),
        c if OWN.contains(&c) => error(c, String::from_utf8_lossy(e.message())),
        _ => {
            let text = e.full();
            let text = String::from_utf8_lossy(&text);
            let mut text = near(&text).unwrap_or_else(|| text.into_owned());
            if maria {
                text = text.replacen("MySQL server version", "MariaDB server version", 1);
            }
            error(
                1064,
                format!("You have an error in your SQL syntax; {text}"),
            )
        }
    }
}

/// Objects that CREATE, ALTER, DROP and SHOW know in MySQL or FunDB, but the parser does not.
const OBJECTS: [&str; 16] = [
    "FUNCTION",
    "PROCEDURE",
    "TRIGGER",
    "TRIGGERS",
    "EVENT",
    "EVENTS",
    "TENANT",
    "TENANTS",
    "SNAPSHOT",
    "SNAPSHOTS",
    "BRANCH",
    "BRANCHES",
    "COMPRESSION_DICTIONARY",
    "SERVER",
    "TABLESPACE",
    "PACKAGE",
];

/// Statements that begin with a word that the parser does not know.
const COMMANDS: [&str; 9] = [
    "CALL", "HANDLER", "SIGNAL", "RESIGNAL", "XA", "INSTALL", "RESET", "STOP", "DECLARE",
];

/// What a text is that the parser cannot read, if it is something that is to be supported.
fn known_statement(sql: &[u8]) -> Option<String> {
    let start = String::from_utf8_lossy(&sql[..sql.len().min(200)]).to_ascii_uppercase();
    let mut words = start
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty());
    let first = words.next()?;
    if COMMANDS.contains(&first) {
        return Some(first.into());
    }
    if !matches!(first, "CREATE" | "ALTER" | "DROP" | "SHOW") {
        return None;
    }
    // Before it can be OR REPLACE, AGGREGATE or DEFINER = user@host.
    let object = words.take(7).find(|w| OBJECTS.contains(w))?;
    Some(format!("{first} {object}"))
}

/// Why a text cannot be run.
pub fn unread(sql: &[u8], e: &parser::Error, vars: &Vars) -> fundb_engine::Error {
    let own = OWN.contains(&(e.code() as u32));
    match known_statement(sql).filter(|_| !own) {
        Some(what) => unsupported(what),
        None => syntax(e, vars.modes.is_maria()),
    }
}

impl Statements {
    /// With limits in bytes for all trees and for all plans.
    pub fn new(trees: usize, plans: usize) -> Statements {
        Statements {
            shapes: Cache::new(trees),
            plans: Cache::new(plans),
            next: AtomicU64::new(1),
        }
    }

    /// The bytes of trees and plans, for statistics.
    pub fn size(&self) -> (usize, usize) {
        (self.shapes.size(), self.plans.size())
    }

    /// How often plans were there and were not.
    pub fn uses(&self) -> (u64, u64) {
        self.plans.uses()
    }

    fn parse(&self, sql: &[u8], vars: &Vars) -> Result<Shape> {
        let mut p = Parser::new();
        p.sql_mode = vars.modes.flags;
        let own = rewritten(sql, vars.modes.ansi_quotes, vars.modes.no_escapes);
        let mut tree = p.parse(own.as_deref().unwrap_or(sql));
        if tree.is_err()
            && !vars.modes.is_maria()
            && let Some(other) = reworded(sql)?
        {
            tree = p.parse(other.as_bytes());
        }
        let mut runs = false;
        if tree.is_err()
            && let Some(other) = explain::reworded(sql)?
        {
            tree = p.parse(other.as_bytes());
            runs = true;
        }
        let mut tree = match tree {
            Ok(t) => t,
            Err(e) => accounts::parsed(sql, vars, &mut p)?.ok_or_else(|| unread(sql, &e, vars))?,
        };
        for s in &mut tree {
            if let (true, Stmt::Explain(x)) = (runs, &mut *s) {
                x.column = explain::RUNS.into();
            }
            // DESCRIBE of a table is another name of SHOW COLUMNS.
            if let Stmt::Explain(x) = s
                && let Some(Stmt::Show(_)) = &x.stmt
                && let Some(show) = x.stmt.take()
            {
                *s = show;
            }
        }
        let mut shape = Shape::of(tree);
        shape.id = self.next.fetch_add(1, Relaxed);
        Ok(shape)
    }

    /// The tree of a statement that was not read from a text.
    pub fn prepared(&self, s: Stmt) -> Shape {
        Shape {
            id: self.next.fetch_add(1, Relaxed),
            ..Shape::of(vec![s])
        }
    }

    /// The tree of a text as it is. Trees of statements that come often are kept.
    pub fn shape(&self, sql: &[u8], vars: &Vars, s: &mut Scratch) -> Result<Arc<Shape>> {
        let key = &mut s.key;
        key.clear();
        key.extend_from_slice(&vars.modes.bits.to_le_bytes());
        key.extend_from_slice(sql);
        if sql.len() > LONGEST {
            return Ok(Arc::new(self.parse(sql, vars)?));
        }
        if let Some(s) = self.shapes.get(&*key) {
            return Ok(s);
        }
        let shape = Arc::new(self.parse(sql, vars)?);
        if shape.statements.iter().all(looks_up) {
            let size = TREE.0 + sql.len() * TREE.1;
            self.shapes.put(key.clone(), shape.clone(), size);
        }
        Ok(shape)
    }

    /// The tree of a text that a client has sent to be run, and the literals that were taken out.
    pub fn read(
        &self,
        sql: &[u8],
        vars: &Vars,
        s: &mut Scratch,
    ) -> Result<(Arc<Shape>, Vec<OwnedValue>)> {
        let plain = !vars.modes.ansi_quotes && !vars.modes.no_escapes;
        if plain && sql.len() <= LONGEST {
            let mut normal = std::mem::take(&mut s.normal);
            let shape = match normalise(sql, vars.text, &mut normal) {
                true => self.shape(&normal.text, vars, s).ok(),
                false => None,
            };
            let literals = std::mem::take(&mut normal.literals);
            s.normal = normal;
            if let Some(shape) = shape
                && shape.markers.len() == literals.len()
                && shape.statements.len() == 1
            {
                return Ok((shape, literals));
            }
        }
        let shape = self.shape(sql, vars, s)?;
        if !shape.markers.is_empty() {
            return Err(crate::error::syntax(vars.modes.compat, Some(("?", 1))));
        }
        Ok((shape, vec![]))
    }

    /// The plan of a statement: one that is kept, or a new one.
    #[expect(clippy::too_many_arguments)]
    pub fn plan(
        &self,
        db: &Database,
        shape: &Shape,
        task: Task,
        vars: &Vars,
        schema: Option<&Arc<str>>,
        serializable: bool,
        given: Values,
        catalog: &Arc<Catalog>,
        key: &mut Vec<u8>,
    ) -> Result<Arc<Planned>> {
        let kept = matches!(task, Task::Query(_) | Task::Change(_)) && shape.statements.len() == 1;
        if kept {
            self.key(shape, vars, schema, serializable, given, key);
            if let Some(p) = self.plans.get(&*key)
                && p.fits(db, catalog)
            {
                let values = p.values(vars, given.values);
                let bucket = |t: &Test| t.bucket(&values);
                if p.tests.iter().map(bucket).eq(p.buckets.iter().copied()) {
                    return Ok(p);
                }
                // These values want a plan of their own.
                key.push(u8::MAX);
                key.extend(p.tests.iter().map(bucket));
                if let Some(p) = self.plans.get(&*key)
                    && p.fits(db, catalog)
                {
                    return Ok(p);
                }
            }
        }
        let (planned, fixed) = make(db, shape, task, vars, schema, serializable, given, catalog)?;
        let planned = Arc::new(planned);
        if kept && !planned.volatile && planned.missing.is_empty() {
            let known = shape.has_fixed.load(Relaxed);
            if !fixed.is_empty() || known {
                let mut all = lock(&shape.fixed);
                let before = all.len();
                all.extend(fixed);
                all.sort_unstable();
                all.dedup();
                shape.has_fixed.store(true, Relaxed);
                let more = all.len() != before;
                drop(all);
                if more {
                    self.key(shape, vars, schema, serializable, given, key);
                }
            }
            let text: usize = shape.statements.iter().map(length).sum();
            let size = PLAN.0 + key.len() + text * PLAN.1;
            self.plans.put(key.clone(), planned.clone(), size);
        }
        Ok(planned)
    }

    /// What a plan depends on.
    fn key(
        &self,
        shape: &Shape,
        vars: &Vars,
        schema: Option<&Arc<str>>,
        serializable: bool,
        given: Values,
        key: &mut Vec<u8>,
    ) {
        key.clear();
        key.extend_from_slice(&shape.id.to_le_bytes());
        key.extend_from_slice(&vars.modes.bits.to_le_bytes());
        key.extend_from_slice(&vars.access.rights().id.to_le_bytes());
        key.push(crate::fields::collation_id(vars.text) as u8);
        let locked = !vars.locked.is_empty();
        let zoned = vars.zone != TimeZone::UTC;
        let literals = given.literals as u8;
        key.push(serializable as u8 | literals << 1 | (locked as u8) << 2 | (zoned as u8) << 3);
        for v in given.values {
            let v = v.get();
            key.extend_from_slice(&[v.kind as u8, v.scale]);
        }
        if shape.has_fixed.load(Relaxed) {
            for &n in lock(&shape.fixed).iter() {
                if let Some(v) = given.values.get(n as usize) {
                    let at = key.len();
                    key.extend_from_slice(&[0; 4]);
                    v.get().write_text(key);
                    let n = (key.len() - at) as u32;
                    key[at..at + 4].copy_from_slice(&n.to_le_bytes());
                }
            }
        }
        if let Some(s) = schema {
            key.extend_from_slice(s.as_bytes());
        }
    }
}

fn length(s: &Stmt) -> usize {
    let text = match s {
        Stmt::Select(x) => &x.text,
        Stmt::SetOpr(x) => &x.text,
        Stmt::Insert(x) => &x.text,
        Stmt::Update(x) => &x.text,
        Stmt::Delete(x) => &x.text,
        _ => return 0,
    };
    text.original().len()
}

/// The type of a parameter that the user has written.
fn type_of(v: &Value, vars: &Vars) -> Type {
    Type {
        not_null: !v.is_null(),
        scale: v.scale,
        firm: Firm::Implicit,
        collation: vars.text,
        ..Type::of(v.kind)
    }
}

/// A binder that is about to begin.
pub fn binder<'s>(vars: &'s Vars, schema: Option<&Arc<str>>, catalog: &Arc<Catalog>) -> Binder<'s> {
    let users = crate::front::lock(&vars.shared);
    let all = users.user_variables.iter();
    let user_types: HashMap<_, _> = all
        .map(|(n, v)| (n.clone(), Type::of_value(&v.get())))
        .collect();
    drop(users);
    Binder {
        build: Build::new(vars.modes.clone(), vars.text, vars.zone != TimeZone::UTC),
        catalog: catalog.clone(),
        schema: schema.cloned(),
        variables: vars,
        need: privilege::SELECT,
        user_types,
        limits: vec![],
        params: vec![],
        markers: vec![],
        next_param: 0,
        uses: vec![],
        volatile: false,
        assigns: false,
        scopes: vec![],
        with: vec![],
        indexed: false,
        may_count: false,
        counted: false,
        notes: vec![],
        recursions: 0,
        intos: 0,
        selects: 0,
        nested: 0,
        new_row: None,
        lost: None,
        origins: None,
    }
}

pub fn output(e: Expr, name: Arc<str>) -> Output {
    Output {
        e,
        name,
        loose: vec![],
        aggregates: false,
        windowed: false,
        text: String::new(),
    }
}

/// The query for one row of values.
fn values(b: &mut Binder, list: &[Ast]) -> Result<Block> {
    b.scopes.push(Scope::default());
    b.clause(FIELDS);
    for (i, e) in list.iter().enumerate() {
        let e = b.expr(e)?;
        let name = i.to_string().into();
        b.scope().block.out.push(output(e, name));
    }
    Ok(b.scopes.pop().unwrap_or_default().block)
}

/// The query for the rows of SHOW, with its LIKE and WHERE.
fn show(b: &mut Binder, vars: &Vars, schema: Option<&Arc<str>>, x: &ShowStmt) -> Result<Block> {
    let catalog = b.catalog.clone();
    if let (ShowStmtType::Columns, Some(t)) = (x.tp, &x.table) {
        let (given, name) = (t.schema.o().as_str(), t.name.o().as_str());
        let other = if given.is_empty() {
            x.db_name.as_str()
        } else {
            given
        };
        let own = schema.map_or("", |s| s);
        let of = if other.is_empty() { own } else { &other };
        if let Some(t) = catalog.table(of, &name) {
            b.check_view(t)?;
        }
    }
    let listing = listing::show(vars, &catalog, schema.map(|s| &**s), x)?;
    let source = listing.source("", "");
    let n = source.columns.len() as u32;
    let mut s = Scope::default();
    s.block.sources.push(source);
    b.scopes.push(s);
    b.clause(WHERE);
    let mut conditions = vec![];
    if let Some(w) = &x.where_ {
        conditions.extend(b.conjuncts(w)?);
    }
    if let Some(p) = listing::pattern(x) {
        let of = b.scope().take(0, 0);
        let p = Value::string(p.as_bytes());
        conditions.push(b.build.like(of, Expr::constant(&p), '\\')?);
    }
    let scope = b.scope();
    for c in 0..n {
        let e = scope.take(0, c);
        let name = scope.block.sources[0].columns[c as usize].name.clone();
        scope.block.out.push(output(e, name));
    }
    scope.block.conditions = conditions;
    Ok(b.scopes.pop().unwrap_or_default().block)
}

/// Looks the names of a statement up and plans it. Also returns which literals matter.
#[expect(clippy::too_many_arguments)]
fn make(
    db: &Database,
    shape: &Shape,
    task: Task,
    vars: &Vars,
    schema: Option<&Arc<str>>,
    serializable: bool,
    given: Values,
    catalog: &Arc<Catalog>,
) -> Result<(Planned, Vec<u32>)> {
    let mut b = binder(vars, schema, catalog);
    b.markers = shape.markers.clone();
    b.params = (given.values.iter())
        .map(|v| Given {
            t: type_of(&v.get(), vars),
            literal: given.literals.then(|| v.clone()),
            fixed: false,
        })
        .collect();
    b.next_param = b.params.len() as u32;
    let (task, explain) = match task {
        Task::Explain(s, how) if matches!(s, Stmt::Select(_) | Stmt::SetOpr(_)) => {
            (Task::Query(s), Some(how))
        }
        Task::Explain(s, how) => (Task::Change(s), Some(how)),
        task => (task, None),
    };
    b.build.explains = explain.is_some();
    let mut change = None;
    let mut block = match task {
        Task::Query(q) => {
            let block = b.statement(q)?;
            b.check_into(q, block.as_ref())?;
            Some(block.ok_or_else(|| unsupported("this statement"))?)
        }
        Task::Values(list) => Some(values(&mut b, list)?),
        Task::Show(x) => Some(show(&mut b, vars, schema, x)?),
        Task::Change(s) => {
            change = Some(match s {
                Stmt::Insert(x) => b.insert(x)?,
                Stmt::Update(x) => b.update(x)?,
                Stmt::Delete(x) => b.delete(x)?,
                _ => return Err(unsupported("this statement")),
            });
            b.check_into(s, None)?;
            None
        }
        Task::Explain(..) => None,
    };
    let ignore = match task {
        Task::Change(Stmt::Insert(x)) => x.ignore_err,
        Task::Change(Stmt::Update(x)) => x.ignore_err,
        Task::Change(Stmt::Delete(x)) => x.ignore_err,
        _ => false,
    };
    let fields = block.as_ref().map(fields::of_block);
    if let Some(block) = &mut block {
        b.build.rewrite(block, &mut []);
    }
    if let Some(change) = &mut change {
        change.rewrite(&mut b.build);
    }
    let front = vars.front(vars.now(), false);
    let known = Known::new(Some(db), &front, given.values);
    let speed = db.speed_edition();
    let costs = db.speed().map_or_else(Costs::default, Costs::of);
    let mut p = Planner {
        build: &b.build,
        catalog,
        known: &known,
        costs: &costs,
        next_param: b.next_param,
        before: vec![],
        numbers: vec![],
        serializable,
        depth: 0,
        shared: vec![],
        explain: explain.map(|how| Explained::of(how, given.values)),
    };
    let of_change = change.as_mut().and_then(Change::query);
    if let Some(block) = block.as_mut().or(of_change) {
        p.share(block)?;
    }
    let (mut tables, mut out, mut limited) = (vec![], vec![], false);
    let (mut purpose, mut unsafe_rows) = (Purpose::Rows, false);
    let node = match (&block, &change) {
        (Some(block), _) => {
            limited = block.limit.is_some();
            let q = p.query(block)?;
            out = q.out;
            p.only_planned(q.node)
        }
        (_, Some(c)) => {
            let made = p.change(c)?;
            purpose = match c {
                Change::Insert(_) => match c.inserts() {
                    Some(i) => Purpose::Insert(i),
                    None => Purpose::Delete,
                },
                Change::Update(_) => Purpose::Update,
                Change::Delete(..) => Purpose::Delete,
            };
            tables = made.tables;
            unsafe_rows = made.unsafe_rows;
            made.node
        }
        _ => return Err(fundb_engine::Error::Plan("nothing to plan")),
    };
    let fixed = (0..).zip(&b.params).filter(|(_, p)| p.fixed);
    let fixed = fixed.map(|(i, _)| i).collect();
    let (before, numbers, params) = (p.before, p.numbers, p.next_param as usize);
    let explained = p.explain;
    let missing = known.missing();
    let mut notes = b.notes;
    notes.append(&mut b.build.notes);
    let (statistics, tests, buckets) = known.used();
    let planned = Planned {
        node,
        range: registers(&out),
        out,
        fields: fields.unwrap_or_else(|| Columns::new([])),
        before,
        numbers,
        params,
        purpose,
        tables,
        limited,
        ignore,
        unsafe_rows,
        notes,
        volatile: b.volatile,
        uses: b.uses,
        statistics,
        speed,
        computed: tests.iter().any(|t| t.is_computed(given.values.len())),
        buckets,
        tests,
        missing,
        packing: catalog.packing.clone(),
        pattern: OnceLock::new(),
        explained,
    };
    Ok((planned, fixed))
}

fn registers(out: &[Operand]) -> Option<(usize, usize)> {
    let Some(Operand::Reg(first)) = out.first() else {
        return None;
    };
    let first = *first as usize;
    let next = |(i, o): (usize, &Operand)| matches!(o, Operand::Reg(r) if *r as usize == first + i);
    (out.iter().enumerate())
        .all(next)
        .then_some((first, first + out.len()))
}

/// What is known of a statement that is only prepared.
#[derive(Default)]
pub struct Described {
    /// Those of its result, if it has one.
    pub columns: Option<Columns>,
    /// The parameters that are numbers of rows.
    pub limits: Vec<u32>,
    /// Warnings about its text. They do not come again when it runs.
    pub notes: Vec<fundb_engine::Raised>,
}

pub fn describe(
    shape: &Shape,
    vars: &Vars,
    schema: Option<&Arc<str>>,
    catalog: &Arc<Catalog>,
) -> Result<Described> {
    let mut b = binder(vars, schema, catalog);
    b.markers = shape.markers.clone();
    let unknown = Given {
        t: type_of(&Value::NULL, vars),
        literal: None,
        fixed: false,
    };
    b.params = vec![unknown; shape.markers.len()];
    b.next_param = b.params.len() as u32;
    let Some(s) = shape.statements.first() else {
        return Ok(Described::default());
    };
    let block = match s {
        Stmt::Show(x) => Some(show(&mut b, vars, schema, x)?),
        Stmt::Insert(x) => {
            b.insert(x)?;
            None
        }
        Stmt::Update(x) => {
            b.update(x)?;
            None
        }
        Stmt::Delete(x) => {
            b.delete(x)?;
            None
        }
        s => b.statement(s)?,
    };
    b.check_into(s, block.as_ref())?;
    let shown = block.filter(|_| crate::into::of(s).is_none());
    Ok(Described {
        columns: shown.as_ref().map(fields::of_block),
        limits: b.limits,
        notes: b.notes,
    })
}
