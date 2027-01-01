//! A little SQL on top of the crate, for tests: sessions that run statements as a server would.

#![allow(dead_code)]

use fundb_fdb as fdb;
use fundb_store::access::RowBatch;
use fundb_store::batch::duplicate_of;
use fundb_store::catalog::{self, ColumnType};
use fundb_store::ids::Counter;
use fundb_store::keys::{Bound, KeyRange};
use fundb_store::locks::{Hold, Holder, Latest, Locks, SharedLocks, Stop, Who};
use fundb_store::scan::{ReadOptions, RowLock};
use fundb_store::table::Table;
use fundb_store::{
    Access, Arena, Catalog, Database, Done, Failure, Kind, Level, Locate, LockMode, Mark, Options,
    OwnedValue, Settings, StatementKind, Txn, Value,
};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

pub type Row = Vec<OwnedValue>;

/// Finds the part for a row by `HASH(column)`.
struct Hash;

impl Locate for Hash {
    fn part(&self, t: &Table, row: &[Value]) -> Option<usize> {
        let by = &t.def.partitioning.as_ref()?.by.expr;
        Some(row[t.column(by)?].n as usize % t.parts.len())
    }
}

/// An instance that nobody else uses. They all share the connections.
pub fn database(name: &str) -> Database {
    static NEXT: Mutex<u32> = Mutex::new(0);
    let mut next = NEXT.lock().unwrap();
    *next += 1;
    database_at(&format!("test/{}/{name}{next}", std::process::id()))
}

/// The one with a name that is known, which can be of another process.
pub fn database_at(keyspace: &str) -> Database {
    static ALL: OnceLock<Database> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let library = std::env::var("FDB_LIB_DIR").ok();
        let connect = fdb::Connect {
            threads: std::env::var("FDB_THREADS").map_or(1, |n| n.parse().unwrap()),
            library: library.map(|d| format!("{d}/libfdb_c.so").into()),
            ..Default::default()
        };
        let options = Options {
            connect,
            locate: Some(Arc::new(Hash)),
            ..Options::default()
        };
        // In another thread, as this one belongs to the runtime of a test.
        let run = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(Database::open(options))
                .unwrap()
        };
        std::thread::scope(|s| s.spawn(run).join().unwrap())
    });
    all.other(keyspace)
}

/// Threads that keep processors busy until it is dropped.
pub struct Load(Arc<AtomicBool>, Vec<std::thread::JoinHandle<()>>);

impl Load {
    pub fn new(threads: usize) -> Load {
        let over = Arc::new(AtomicBool::new(false));
        let burn = |_| {
            let over = over.clone();
            std::thread::spawn(move || while !over.load(Relaxed) {})
        };
        let threads = (0..threads).map(burn).collect();
        Load(over, threads)
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
        for t in self.1.drain(..) {
            let _ = t.join();
        }
    }
}

/// Whether all transactions are to read by means of the history, with FUNDB_TEST_LONG.
pub fn early() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("FUNDB_TEST_LONG").is_ok();
        fdb::EARLY_PAST.store(on, std::sync::atomic::Ordering::Relaxed);
        on
    })
}

/// Whether transactions commit in steps from so many bytes on, with FUNDB_TEST_LARGE.
pub fn large() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let bytes = std::env::var("FUNDB_TEST_LARGE").ok();
        let bytes = bytes.map(|b| b.parse().unwrap());
        bytes.inspect(|&b| fundb_store::txn::LARGEST.store(b, Relaxed));
        bytes.is_some()
    })
}

/// Is for random numbers that are the same each time. SEED changes them.
pub struct Random(u64);

impl Random {
    pub fn new(n: u64) -> Random {
        let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
        Random(((seed << 20) | (n + 1)).wrapping_mul(0x9E3779B97F4A7C15))
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 33) as usize % n
    }
}

/// An expression.
#[derive(Debug)]
enum Expr {
    Value(OwnedValue),
    Column(String),
    Op(char, Box<(Expr, Expr)>),
    Concat(Vec<Expr>),
}

#[derive(Debug)]
enum Cond {
    Compare(Expr, String, Expr),
    In(Expr, Vec<Expr>),
}

struct Parser<'a> {
    rest: &'a str,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl<'a> Parser<'a> {
    /// The next word, number or sign.
    fn peek(&self) -> &'a str {
        let s = self.rest.trim_start();
        let Some(c) = s.chars().next() else { return "" };
        let n = if is_word(c) {
            s.find(|c| !is_word(c)).unwrap_or(s.len())
        } else if c == '\'' {
            s[1..].find('\'').unwrap() + 2
        } else if s.starts_with("<=") || s.starts_with(">=") {
            2
        } else {
            1
        };
        &s[..n]
    }

    fn next(&mut self) -> &'a str {
        let w = self.peek();
        self.rest = &self.rest.trim_start()[w.len()..];
        w
    }

    /// Takes the words if they come next.
    fn take(&mut self, words: &str) -> bool {
        let before = self.rest;
        for w in words.split(' ') {
            if !self.next().eq_ignore_ascii_case(w) {
                self.rest = before;
                return false;
            }
        }
        true
    }

    fn expect(&mut self, words: &str) {
        assert!(self.take(words), "{words} expected at {}", self.rest);
    }

    fn list<T>(&mut self, mut one: impl FnMut(&mut Self) -> T) -> Vec<T> {
        let mut out = vec![one(self)];
        while self.take(",") {
            out.push(one(self));
        }
        out
    }

    fn expr(&mut self) -> Expr {
        let w = self.next();
        let mut e = if w.eq_ignore_ascii_case("NULL") {
            Expr::Value(Value::NULL.to_owned())
        } else if w == "-" {
            Expr::Value(int(-self.next().parse::<i64>().unwrap()))
        } else if let Ok(n) = w.parse() {
            Expr::Value(int(n))
        } else if let Some(s) = w.strip_prefix('\'') {
            Expr::Value(text(&s[..s.len() - 1]))
        } else if w.eq_ignore_ascii_case("CONCAT") {
            self.expect("(");
            let list = self.list(Self::expr);
            self.expect(")");
            Expr::Concat(list)
        } else {
            Expr::Column(w.into())
        };
        while matches!(self.peek(), "+" | "-" | "*") {
            let op = self.next().chars().next().unwrap();
            e = Expr::Op(op, Box::new((e, self.term())));
        }
        e
    }

    fn term(&mut self) -> Expr {
        let w = self.next();
        match w.parse() {
            Ok(n) => Expr::Value(int(n)),
            Err(_) => Expr::Column(w.into()),
        }
    }

    fn conditions(&mut self) -> Vec<Cond> {
        let mut out = vec![];
        if !self.take("WHERE") {
            return out;
        }
        loop {
            let a = self.expr();
            if self.take("IN (") {
                out.push(Cond::In(a, self.list(Self::expr)));
                self.expect(")");
            } else if self.take("BETWEEN") {
                let Expr::Column(c) = &a else { panic!() };
                let (c, low) = (Expr::Column(c.clone()), self.expr());
                self.expect("AND");
                out.push(Cond::Compare(a, ">=".into(), low));
                out.push(Cond::Compare(c, "<=".into(), self.expr()));
            } else {
                let op = self.next().into();
                out.push(Cond::Compare(a, op, self.expr()));
            }
            if !self.take("AND") {
                return out;
            }
        }
    }

    fn sets(&mut self) -> Vec<(String, Expr)> {
        self.list(|p| {
            let c = p.next().to_string();
            p.expect("=");
            (c, p.expr())
        })
    }
}

pub fn int(n: i64) -> OwnedValue {
    Value::int(n).to_owned()
}

pub fn text(s: &str) -> OwnedValue {
    Value::string(s.as_bytes()).to_owned()
}

fn eval(e: &Expr, t: &Table, row: &[OwnedValue]) -> OwnedValue {
    match e {
        Expr::Value(v) => v.clone(),
        Expr::Column(c) => row[t.column(c).unwrap_or_else(|| panic!("no column {c}"))].clone(),
        Expr::Op(op, x) => {
            let (a, b) = (eval(&x.0, t, row), eval(&x.1, t, row));
            if a.kind == Kind::Null || b.kind == Kind::Null {
                return Value::NULL.to_owned();
            }
            let (a, b) = (a.n as i64, b.n as i64);
            int(match op {
                '+' => a + b,
                '-' => a - b,
                _ => a * b,
            })
        }
        Expr::Concat(list) => {
            let all: Vec<String> = list.iter().map(|e| show(&eval(e, t, row))).collect();
            text(&all.concat())
        }
    }
}

pub fn show(v: &OwnedValue) -> String {
    match v.kind {
        Kind::Null => "NULL".into(),
        Kind::String => String::from_utf8_lossy(&v.s).into(),
        _ => (v.n as i64).to_string(),
    }
}

pub fn show_rows(rows: &[Row]) -> String {
    let rows = rows.iter().map(|r| {
        let all: Vec<String> = r.iter().map(show).collect();
        all.join(" ")
    });
    rows.collect::<Vec<_>>().join("; ")
}

fn order(a: &OwnedValue, b: &OwnedValue) -> std::cmp::Ordering {
    match (a.kind, b.kind) {
        (Kind::String, Kind::String) => a.s.cmp(&b.s),
        (Kind::Null, _) | (_, Kind::Null) => (a.kind != Kind::Null).cmp(&(b.kind != Kind::Null)),
        _ => (a.n as i64).cmp(&(b.n as i64)),
    }
}

fn holds(c: &Cond, t: &Table, row: &[OwnedValue]) -> bool {
    match c {
        Cond::In(a, list) => list.iter().any(|b| eval(a, t, row) == eval(b, t, row)),
        Cond::Compare(a, op, b) => {
            let (a, b) = (eval(a, t, row), eval(b, t, row));
            let o = order(&a, &b);
            a.kind != Kind::Null
                && b.kind != Kind::Null
                && match &op[..] {
                    "=" if a.kind == Kind::String => a.s.eq_ignore_ascii_case(&b.s),
                    "=" => o.is_eq(),
                    "<" => o.is_lt(),
                    ">" => o.is_gt(),
                    "<=" => o.is_le(),
                    ">=" => o.is_ge(),
                    op => panic!("{op}"),
                }
        }
    }
}

/// How to get at rows, from conditions.
struct Path {
    index: Option<usize>,
    equal: Vec<Vec<OwnedValue>>,
    low: Option<(OwnedValue, bool)>,
    high: Option<(OwnedValue, bool)>,
    /// The columns of the key.
    key: Vec<usize>,
}

fn paths(t: &Table, conditions: &[Cond]) -> Path {
    let mut best: Option<(usize, Path)> = None;
    let mut ways = vec![(None, t.def.primary_key.clone())];
    for (i, ix) in t.def.indexes.iter().enumerate() {
        if ix.state == catalog::IndexState::Public {
            ways.push((Some(i), ix.columns.clone()));
        }
    }
    for (index, key) in ways {
        let mut p = Path {
            index,
            equal: vec![vec![]],
            low: None,
            high: None,
            key,
        };
        let mut score = 0;
        for &c in &p.key {
            let of = |e: &Expr| matches!(e, Expr::Column(x) if t.column(x) == Some(c));
            let same = conditions.iter().find_map(|x| match x {
                Cond::In(a, list) if of(a) => Some(list.iter().collect::<Vec<_>>()),
                Cond::Compare(a, op, b) if op == "=" && of(a) => Some(vec![b]),
                _ => None,
            });
            if let Some(list) = same {
                let list: Vec<OwnedValue> = list.iter().map(|e| eval(e, t, &[])).collect();
                let old = std::mem::take(&mut p.equal);
                for e in old {
                    p.equal.extend(
                        list.iter()
                            .map(|v| [&e[..], std::slice::from_ref(v)].concat()),
                    );
                }
                score += 10;
                continue;
            }
            for x in conditions {
                let Cond::Compare(a, op, b) = x else { continue };
                if !of(a) {
                    continue;
                }
                let limit = Some((eval(b, t, &[]), op.ends_with('=')));
                if op.starts_with('>') {
                    (p.low, score) = (limit, score + 1);
                } else {
                    (p.high, score) = (limit, score + 1);
                }
            }
            break;
        }
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, p));
        }
    }
    best.unwrap().1
}

fn limit_of(b: &Option<(OwnedValue, bool)>) -> Option<Bound<'_>> {
    b.as_ref().map(|(v, inclusive)| Bound {
        value: v.get(),
        inclusive: *inclusive,
        begins: false,
    })
}

/// Reads the rows of a batch.
pub fn rows_of(batch: &RowBatch, access: &Access) -> Result<Vec<Row>, Failure> {
    let arena = Arena::new(usize::MAX);
    let mut out = vec![];
    for i in 0..batch.len() {
        let mut row = vec![Value::NULL; access.columns()];
        batch.read(access, i, &arena, &mut row)?;
        out.push(row.iter().map(Value::to_owned).collect());
    }
    Ok(out)
}

/// Reads the rows that fulfil the conditions, with all their columns.
async fn find(
    t: &mut Txn,
    c: &Catalog,
    table: &Arc<Table>,
    conditions: &[Cond],
    order_by: &[(usize, bool)],
    limit: usize,
    mut o: ReadOptions,
) -> Result<Vec<Row>, Failure> {
    let p = paths(table, conditions);
    let every: Vec<usize> = (0..table.def.columns.len()).collect();
    let access = match p.index {
        Some(ix) => Access::of_index(table, ix, &every, &c.packing),
        None => Access::of_rows(table, &every, &c.packing),
    };
    let fixed = p.equal[0].len();
    let sorted = match order_by {
        [] => true,
        [(c, _)] => p.key.get(fixed) == Some(c) && p.equal.len() == 1 && table.parts.len() == 1,
        _ => false,
    };
    o.reverse = sorted && order_by.first().is_some_and(|c| c.1);
    let covered = conditions.len() <= fixed;
    if limit > 0 && sorted {
        (o.partial, o.limit) = (true, if covered { limit } else { 0 });
    }
    let mut out: Vec<Row> = vec![];
    let complete = p.index.is_none() && fixed == table.def.primary_key.len();
    if complete && table.parts.len() == 1 {
        // All reads are under way before the first is awaited.
        let mut points = vec![];
        for key in &p.equal {
            let key: Vec<Value> = key.iter().map(OwnedValue::get).collect();
            points.push(t.point(&access, 0, &key, &o).await?);
        }
        for point in points {
            let batch = point.row(t, &access).await?;
            out.extend(rows_of(&batch, &access)?);
        }
        out.retain(|r| conditions.iter().all(|c| holds(c, table, r)));
    } else {
        let mut ranges: Vec<(usize, KeyRange)> = vec![];
        for part in 0..table.parts.len() {
            for key in &p.equal {
                let key: Vec<Value> = key.iter().map(OwnedValue::get).collect();
                let (low, high) = (limit_of(&p.low), limit_of(&p.high));
                ranges.push((part, access.range(part, &key, low.as_ref(), high.as_ref())));
            }
        }
        let mut scan = t.scan(&access, ranges, &o).await?;
        while let Some(batch) = scan.next_batch(t).await? {
            let mut used = None;
            for (i, r) in rows_of(&batch, &access)?.into_iter().enumerate() {
                if conditions.iter().all(|c| holds(c, table, &r)) {
                    out.push(r);
                    if limit > 0 && sorted && out.len() == limit {
                        used = Some(i + 1);
                        break;
                    }
                }
            }
            if let Some(used) = used {
                scan.stop(t, used);
                break;
            }
        }
    }
    if !sorted {
        out.sort_by(|a, b| {
            order_by
                .iter()
                .fold(std::cmp::Ordering::Equal, |o, &(c, down)| {
                    let x = order(&a[c], &b[c]);
                    o.then(if down { x.reverse() } else { x })
                })
        });
    }
    if limit > 0 {
        out.truncate(limit);
    }
    Ok(out)
}

/// What a statement returns.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Rows(Vec<Row>),
    Changed(usize),
}

pub struct Session {
    pub db: Database,
    /// In use while `open`.
    t: Option<Txn>,
    pub open: bool,
    pub autocommit: bool,
    pub level: Level,
    next: Option<Level>,
    pub settings: Settings,
    savepoints: Vec<(String, Mark)>,
    /// How often a statement had to run again.
    pub again: usize,
}

pub fn level(words: &str) -> Level {
    match words.trim() {
        "READ UNCOMMITTED" => Level::ReadUncommitted,
        "READ COMMITTED" => Level::ReadCommitted,
        "REPEATABLE READ" => Level::RepeatableRead,
        "SERIALIZABLE" => Level::Serializable,
        w => panic!("{w}"),
    }
}

/// As MySQL would call it, without the text if that is always the same.
pub fn error_text(e: &Failure) -> String {
    match e {
        Failure::Duplicate(d) => {
            let values: Vec<String> = d.values.iter().map(show).collect();
            let index = d.index.map_or("PRIMARY", |i| &d.table.def.indexes[i].name);
            format!("1062 {} {}.{index}", values.join("-"), d.table.name)
        }
        Failure::RecordChanged(_) => "1020".into(),
        Failure::NoWait => "3572".into(),
        Failure::LockTimeout => "1205".into(),
        Failure::Interrupted => "1317".into(),
        Failure::DefinitionChanged => "1412".into(),
        Failure::NoTable => "1146".into(),
        e if e.code() == Some(fdb::Error::NOT_COMMITTED) => "1213".into(),
        e => format!("{e:?}"),
    }
}

impl Session {
    pub fn new(db: &Database) -> Session {
        Session {
            db: db.clone(),
            t: None,
            open: false,
            autocommit: true,
            level: Level::RepeatableRead,
            next: None,
            settings: Settings {
                long: early() || large(),
                ..Settings::default()
            },
            savepoints: vec![],
            again: 0,
        }
    }

    pub fn with_mode(mut self, mode: LockMode) -> Session {
        self.settings.lock_mode = mode;
        self
    }

    pub async fn txn(&mut self) -> Result<&mut Txn, Failure> {
        if !self.open {
            self.begin().await?;
        }
        Ok(self.t.as_mut().unwrap())
    }

    async fn renewed(&mut self) -> Result<&mut Txn, Failure> {
        match &mut self.t {
            Some(t) => {
                t.settings = self.settings.clone();
                t.renew().await?;
            }
            None => {
                let mut t = self.db.begin().await?;
                t.settings = self.settings.clone();
                self.t = Some(t);
            }
        }
        Ok(self.t.as_mut().unwrap())
    }

    pub async fn begin(&mut self) -> Result<(), Failure> {
        let level = self.next.take().unwrap_or(self.level);
        self.settings.pinned &= level == Level::RepeatableRead;
        let t = self.renewed().await?;
        t.several();
        self.level = level;
        self.open = true;
        self.savepoints.clear();
        Ok(())
    }

    pub async fn commit(&mut self) -> Result<(), Failure> {
        if !std::mem::take(&mut self.open) {
            return Ok(());
        }
        let t = self.t.as_mut().unwrap();
        let done = t.commit().await;
        if done.is_err() {
            t.rollback();
        }
        done
    }

    pub fn rollback(&mut self) {
        if std::mem::take(&mut self.open) {
            self.t.as_mut().unwrap().rollback();
        }
    }

    /// Runs a statement, and panics if it fails.
    pub async fn ok(&mut self, sql: &str) -> Answer {
        match self.run(sql).await {
            Ok(a) => a,
            Err(e) => panic!("{sql}: {e:?}"),
        }
    }

    pub async fn rows(&mut self, sql: &str) -> Vec<Row> {
        match self.ok(sql).await {
            Answer::Rows(r) => r,
            a => panic!("{sql}: {a:?}"),
        }
    }

    pub async fn run(&mut self, sql: &str) -> Result<Answer, Failure> {
        let mut p = Parser { rest: sql };
        let none = Ok(Answer::Changed(0));
        if p.take("COMMIT") {
            return self.commit().await.map(|()| Answer::Changed(0));
        } else if p.take("ROLLBACK TO") {
            let name = p.next();
            let at = self.savepoints.iter().position(|(n, _)| n == name);
            let Some(at) = at.filter(|_| self.open) else {
                return Err(Failure::NoIndex);
            };
            let mark = self.savepoints[at].1;
            self.savepoints.truncate(at + 1);
            self.t.as_mut().unwrap().rollback_to(mark).await?;
            return none;
        } else if p.take("ROLLBACK") {
            self.rollback();
            return none;
        } else if p.take("START TRANSACTION") {
            self.commit().await?;
            self.begin().await?;
            if p.take("WITH CONSISTENT SNAPSHOT") {
                self.t.as_mut().unwrap().fix_snapshot().await?;
            }
            return none;
        } else if p.take("SAVEPOINT") {
            let mark = self.txn().await?.mark();
            let name = p.next().to_string();
            self.savepoints.retain(|(n, _)| *n != name);
            self.savepoints.push((name, mark));
            return none;
        } else if p.take("RELEASE SAVEPOINT") {
            let name = p.next();
            let at = self.savepoints.iter().position(|(n, _)| n == name);
            self.savepoints.truncate(at.unwrap());
            return none;
        } else if p.take("SET SESSION TRANSACTION ISOLATION LEVEL") {
            self.level = level(p.rest);
            return none;
        } else if p.take("SET TRANSACTION ISOLATION LEVEL") {
            self.next = Some(level(p.rest));
            return none;
        } else if p.take("SET SESSION innodb_snapshot_isolation =") {
            self.settings.pinned = p.take("ON");
            return none;
        } else if p.take("DROP TABLE IF EXISTS") {
            self.db.drop_tables(&[("s", p.next())], true).await?;
            return none;
        } else if p.take("CREATE TABLE") {
            let name = p.next();
            create(&self.db, name, p.rest).await?;
            return none;
        }
        let change = !matches!(p.peek(), "SELECT");
        let (writes, exact) = (
            change || sql.contains(" FOR ") || sql.contains(" LOCK IN "),
            sql.starts_with("INSERT"),
        );
        if !self.open && !self.autocommit {
            self.begin().await?;
        }
        let (open, mut level) = (self.open, self.level);
        if !open {
            level = Level::Alone;
            self.renewed().await?;
        }
        let t = self.t.as_mut().unwrap();
        let done: Result<Answer, Failure> = async {
            let mut ids = vec![];
            let mut r = t.enter(level, StatementKind { writes, exact }).await?;
            loop {
                let c = r.catalog().clone();
                let done = execute(t, &c, Parser { rest: sql }, level, &mut ids).await;
                if let Some(v) = t.leave(&mut r, done).await? {
                    return Ok(v);
                }
                self.again += 1;
            }
        }
        .await;
        if let Err(e) = &done
            && (!open || e.code().is_some())
        {
            t.rollback();
            self.open = false;
        }
        done
    }
}

fn values(r: &[OwnedValue]) -> Vec<Value<'_>> {
    r.iter().map(OwnedValue::get).collect()
}

async fn execute(
    t: &mut Txn,
    c: &Arc<Catalog>,
    mut p: Parser<'_>,
    level: Level,
    ids: &mut Vec<i64>,
) -> Result<Done<Answer>, Failure> {
    let find_table = |name: &str| c.table("s", name).cloned().ok_or(Failure::NoTable);
    let locking = ReadOptions {
        locking: true,
        lock: RowLock::Wait,
        ..ReadOptions::default()
    };
    if p.take("SELECT") {
        let wanted = match p.take("*") {
            true => vec![],
            false => p.list(Parser::expr),
        };
        p.expect("FROM");
        let table = find_table(p.next())?;
        let conditions = p.conditions();
        let mut order_by = vec![];
        if p.take("ORDER BY") {
            order_by = p.list(|p| (table.column(p.next()).unwrap(), p.take("DESC")));
        }
        let limit = if p.take("LIMIT") {
            p.next().parse().unwrap()
        } else {
            0
        };
        let mut o = ReadOptions::default();
        let share = p.take("LOCK IN SHARE MODE") || p.take("FOR SHARE");
        let update = p.take("FOR UPDATE");
        if share || update || level == Level::Serializable {
            o = locking;
            o.guard = update;
            o.lock = match (update, p.take("NOWAIT"), p.take("SKIP LOCKED")) {
                (true, false, false) => RowLock::Wait,
                (true, true, _) => RowLock::NoWait,
                (true, ..) => RowLock::Skip,
                (false, false, false) => RowLock::Share,
                (false, true, _) => RowLock::ShareNoWait,
                (false, ..) => RowLock::ShareSkip,
            };
        }
        assert_eq!(p.peek(), "");
        let rows = find(t, c, &table, &conditions, &order_by, limit, o).await?;
        let visible = |r: &Row| {
            let all = r.iter().zip(&table.def.columns);
            all.filter(|(_, c)| !c.hidden)
                .map(|(v, _)| v.clone())
                .collect()
        };
        let chosen = |r: &Row| match wanted.is_empty() {
            true => visible(r),
            false => wanted.iter().map(|e| eval(e, &table, r)).collect(),
        };
        let rows: Vec<Row> = rows.iter().map(chosen).collect();
        let mut done = Done::new(Answer::Rows(vec![]));
        let unlocked = t.settings.lock_mode == LockMode::Optimistic;
        done.doubtful = share && unlocked || rows.is_empty();
        done.value = Answer::Rows(rows);
        return Ok(done);
    }
    let mut batch = t.batch();
    let mut changed = 0;
    if p.take("UPDATE") {
        let table = find_table(p.next())?;
        p.expect("SET");
        let sets = p.sets();
        let conditions = p.conditions();
        for old in find(t, c, &table, &conditions, &[], 0, locking).await? {
            let mut new = old.clone();
            for (c, e) in &sets {
                new[table.column(c).unwrap()] = eval(e, &table, &new);
            }
            if new != old {
                batch
                    .update(t, &table, &values(&old), &values(&new))
                    .await?;
                changed += 1;
            }
        }
    } else if p.take("DELETE FROM") {
        let table = find_table(p.next())?;
        let conditions = p.conditions();
        for old in find(t, c, &table, &conditions, &[], 0, locking).await? {
            batch.delete(t, &table, &values(&old))?;
            changed += 1;
        }
    } else {
        let replace = p.take("REPLACE INTO");
        let ignore = p.take("INSERT IGNORE INTO");
        if !replace && !ignore {
            p.expect("INSERT INTO");
        }
        let table = find_table(p.next())?;
        let columns: Vec<usize> = match p.take("(") {
            true => {
                let list = p.list(|p| table.column(p.next()).unwrap());
                p.expect(")");
                list
            }
            false => (0..table.def.columns.len())
                .filter(|&c| !table.def.columns[c].hidden)
                .collect(),
        };
        p.expect("VALUES");
        let mut rows = vec![];
        let given = p.list(|p| {
            p.expect("(");
            let row = p.list(Parser::expr);
            p.expect(")");
            row
        });
        for (n, exprs) in given.iter().enumerate() {
            let mut row = vec![Value::NULL.to_owned(); table.def.columns.len()];
            for (&c, e) in columns.iter().zip(exprs) {
                row[c] = eval(e, &table, &row);
            }
            if let Some((c, _)) = &table.auto
                && row[*c].kind == Kind::Null
            {
                if ids.len() <= n {
                    let id = t
                        .database()
                        .clone()
                        .take_numbers(&table, Counter::Auto, 1)
                        .await?;
                    ids.push(id as i64);
                }
                row[*c] = match table.def.columns[*c].unsigned {
                    true => Value::uint(ids[n] as u64).to_owned(),
                    false => int(ids[n]),
                };
            }
            rows.push(row);
        }
        let on_duplicate = match p.take("ON DUPLICATE KEY UPDATE") {
            true => p.sets(),
            false => vec![],
        };
        assert_eq!(p.peek(), "");
        let flat: Vec<Value> = rows.iter().flat_map(|r| values(r)).collect();
        if !replace && !ignore && on_duplicate.is_empty() {
            batch.insert(t, &table, &flat).await?;
            changed = rows.len();
        } else {
            batch.expect(t, &table, &flat).await?;
            let every: Vec<usize> = (0..table.def.columns.len()).collect();
            let access = Access::of_rows(&table, &every, &c.packing);
            for row in &rows {
                let conflicts = batch.conflicts(t, &table, &values(row)).await?;
                let mut found: Vec<(usize, Row)> = vec![];
                for c in &conflicts {
                    let arena = Arena::new(usize::MAX);
                    let mut row = vec![Value::NULL; every.len()];
                    c.read(&access, &arena, &mut row)?;
                    found.push((c.part, row.iter().map(Value::to_owned).collect()));
                }
                if ignore && !found.is_empty() {
                    let e = duplicate_of(&table, found[0].0, &values(&found[0].1), &values(row));
                    assert!(matches!(e, Failure::Duplicate(_)));
                    continue;
                }
                if !replace && let Some((_, old)) = found.first() {
                    let mut new = old.clone();
                    for (c, e) in &on_duplicate {
                        new[table.column(c).unwrap()] = eval(e, &table, &new);
                    }
                    batch.update(t, &table, &values(old), &values(&new)).await?;
                    changed += 2;
                    continue;
                }
                for (_, old) in &found {
                    batch.delete(t, &table, &values(old))?;
                    changed += 1;
                }
                batch.insert_new(t, &table, &values(row))?;
                changed += 1;
            }
        }
    }
    let mut done = Done::written(Answer::Changed(changed), batch);
    done.doubtful = changed == 0;
    Ok(done)
}

/// Makes a definition from what follows the name in CREATE TABLE.
pub fn definition(sql: &str) -> catalog::Table {
    let mut p = Parser { rest: sql };
    let mut def = catalog::Table::default();
    let mut indexes: Vec<(bool, Vec<(String, usize)>)> = vec![];
    p.expect("(");
    let names = |p: &mut Parser| {
        p.expect("(");
        let list = p.list(|p| {
            let name = p.next().to_string();
            let mut cut = 0;
            if p.take("(") {
                cut = p.next().parse().unwrap();
                p.expect(")");
            }
            (name, cut)
        });
        p.expect(")");
        list
    };
    p.list(|p| {
        if p.take("PRIMARY KEY") {
            let list = names(p);
            def.primary_key = list.iter().map(|(n, _)| def.column(n).unwrap()).collect();
        } else if p.take("UNIQUE") {
            p.take("KEY");
            indexes.push((true, names(p)));
        } else if p.take("KEY") {
            indexes.push((false, names(p)));
        } else {
            let mut c = catalog::Column {
                id: def.columns.len() as u32 + 1,
                name: p.next().into(),
                ..Default::default()
            };
            match p.next() {
                "INT" => c.kind = ColumnType::Int,
                "BIGINT" => c.kind = ColumnType::BigInt,
                "CHAR" => c.kind = ColumnType::Char,
                "TEXT" => (c.kind, c.length) = (ColumnType::Text, 1 << 30),
                "VARCHAR" => c.kind = ColumnType::Varchar,
                w => panic!("{w}"),
            }
            if p.take("(") {
                c.length = p.next().parse().unwrap();
                p.expect(")");
            }
            loop {
                if p.take("NOT NULL") {
                    c.not_null = true;
                } else if p.take("AUTO_INCREMENT") {
                    c.auto_increment = true;
                } else if p.take("PRIMARY KEY") {
                    c.not_null = true;
                    def.primary_key = vec![def.columns.len()];
                } else {
                    break;
                }
            }
            def.columns.push(c);
        }
    });
    p.expect(")");
    if def.primary_key.is_empty() {
        def.primary_key = vec![def.columns.len()];
        def.columns.push(catalog::Column {
            id: def.columns.len() as u32 + 1,
            name: "hidden".into(),
            kind: ColumnType::BigInt,
            unsigned: true,
            not_null: true,
            auto_increment: true,
            hidden: true,
            ..Default::default()
        });
    }
    let mut used: HashMap<String, usize> = HashMap::new();
    for (unique, columns) in indexes {
        let n = used.entry(columns[0].0.clone()).or_insert(0);
        *n += 1;
        let name = match *n {
            1 => columns[0].0.clone(),
            n => format!("{}_{n}", columns[0].0),
        };
        def.indexes.push(catalog::Index {
            name,
            unique,
            columns: columns
                .iter()
                .map(|(n, _)| def.column(n).unwrap())
                .collect(),
            prefixes: columns.iter().map(|(_, cut)| *cut).collect(),
            state: catalog::IndexState::Public,
            ..Default::default()
        });
    }
    if p.take("PARTITION BY HASH (") {
        let by = p.next().to_string();
        p.expect(") PARTITIONS");
        let n: usize = p.next().parse().unwrap();
        def.partitioning = Some(catalog::Partitioning {
            by: catalog::Division {
                method: catalog::DivisionMethod::Hash,
                expr: by,
                ..Default::default()
            },
            parts: (0..n)
                .map(|i| catalog::Partition {
                    name: format!("p{i}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
    }
    def
}

pub async fn create(db: &Database, name: &str, sql: &str) -> Result<(), Failure> {
    match db.create_schema("s", &catalog::Schema::default()).await {
        Ok(()) if early() || large() => {
            db.change_long(|l| (l.on, l.large) = (true, large()))
                .await?;
            tokio::time::sleep(std::time::Duration::from_millis(5300)).await;
        }
        Ok(()) | Err(Failure::SchemaExists) => {}
        Err(e) => return Err(e),
    }
    db.create_table(("s", name), &definition(sql), 1, false)
        .await
}

/// Checks that the indexes of a table have what its rows have, and the count is right. Nobody
/// may write a large one meanwhile, as this takes several transactions on a slow machine.
pub async fn check(db: &Database, name: &str) {
    let mut t = db.begin().await.unwrap();
    let c = t.catalog().await.unwrap();
    let table = c.table("s", name).unwrap().clone();
    let every: Vec<usize> = (0..table.def.columns.len()).collect();
    let access = Access::of_rows(&table, &every, &c.packing);
    let o = ReadOptions::default();
    let (mut entries, mut rows) = (vec![], 0);
    let mut parts_of_rows = 0;
    for (part, p) in table.parts.iter().enumerate() {
        let mut scan = t
            .scan(&access, [(part, access.all(part))], &o)
            .await
            .unwrap();
        let mut last = vec![];
        loop {
            let batch = match scan.next_batch(&mut t).await {
                Ok(Some(batch)) => batch,
                Ok(None) => break,
                Err(e) if e.code().is_some() => {
                    t = db.begin().await.unwrap();
                    let mut rest = access.all(part);
                    if !last.is_empty() {
                        rest.begin = after(&last);
                    }
                    scan = t.scan(&access, [(part, rest)], &o).await.unwrap();
                    continue;
                }
                Err(e) => panic!("{e:?}"),
            };
            last = batch.key(batch.len() - 1).unwrap().to_vec();
            for row in rows_of(&batch, &access).unwrap() {
                rows += 1;
                let row: Vec<Value> = row.iter().map(OwnedValue::get).collect();
                for ix in &p.indexes {
                    let (mut key, mut value) = (vec![], vec![]);
                    ix.shape
                        .encode(&p.shape, &ix.prefix, &row, &mut key, &mut value);
                    entries.push((key, value));
                }
            }
        }
        for (_, v) in stored_below(db, &mut t, &p.rows).await {
            parts_of_rows += fundb_store::row::parts_of(&v).unwrap();
        }
    }
    let mut stored = vec![];
    for p in &table.parts {
        for ix in &p.indexes {
            stored.extend(stored_below(db, &mut t, &ix.prefix).await);
        }
        parts_of_rows -= stored_below(db, &mut t, &p.big).await.len();
    }
    entries.sort();
    stored.sort();
    assert_eq!(entries.len(), stored.len(), "entries of {name}");
    assert!(entries == stored, "entries of {name}");
    assert_eq!(parts_of_rows, 0, "parts of rows of {name}");
    let count = match t.count(&table, None).await {
        Err(e) if e.code().is_some() => {
            t = db.begin().await.unwrap();
            t.count(&table, None).await
        }
        done => done,
    };
    let count = count.unwrap();
    assert_eq!(count, Some(rows), "count of {name}");
}

/// Everything below a prefix. If the transaction is too old, a new one goes on.
pub async fn stored_below(db: &Database, t: &mut Txn, prefix: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    const STEP: usize = 5000;
    let mut r = KeyRange::below(prefix);
    let mut all = vec![];
    loop {
        let some = match t.stored(&r, STEP).await {
            Ok(some) => some,
            Err(e) if e.code().is_some() => {
                *t = db.begin().await.unwrap();
                continue;
            }
            Err(e) => panic!("{e:?}"),
        };
        let n = some.len();
        all.extend(some);
        if n < STEP {
            return all;
        }
        r.begin = after(&all[all.len() - 1].0);
    }
}

fn after(key: &[u8]) -> Vec<u8> {
    [key, &[0]].concat()
}

/// A table of locks for several servers in this process.
pub struct Together {
    pub locks: Locks,
    holders: Mutex<HashMap<u64, Holder>>,
}

impl Together {
    fn new() -> Arc<Together> {
        Arc::new(Together {
            locks: Locks::new(1 << 20),
            holders: Mutex::default(),
        })
    }

    async fn get(
        &self,
        holder: u64,
        names: &[u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &Stop,
    ) -> Result<Latest, Failure> {
        let own = self.holders.lock().unwrap().remove(&holder);
        let mut h = own.unwrap_or_else(|| Holder::new(holder));
        let (mut done, mut latest) = (Ok(()), Latest::default());
        for &name in names {
            if !self.locks.take(&mut h, name, how) {
                done = match wait {
                    Some(until) => self
                        .locks
                        .wait(&mut h, b"?", name, how, until, stop)
                        .await
                        .map(|_| ()),
                    None => Err(Failure::NoWait),
                };
                if done.is_err() {
                    break;
                }
            }
            latest.alone = latest.alone.max(self.locks.latest(name, Hold::Alone));
            latest.shared = latest.shared.max(self.locks.latest(name, Hold::Shared));
        }
        self.holders.lock().unwrap().insert(holder, h);
        done.map(|_| latest)
    }
}

impl SharedLocks for Together {
    fn acquire<'a>(
        &'a self,
        who: Who,
        names: &'a [u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &'a Stop,
    ) -> Pin<Box<dyn Future<Output = Result<Latest, Failure>> + Send + 'a>> {
        Box::pin(self.get(who.id, names, how, wait, stop))
    }

    fn release(&self, holder: u64, version: i64) {
        if let Some(mut h) = self.holders.lock().unwrap().remove(&holder) {
            self.locks.release(&mut h, version);
        }
    }
}

/// Servers of an instance that share their locks.
pub fn servers(name: &str, n: usize) -> Vec<Database> {
    servers_and_locks(name, n).0
}

pub fn servers_and_locks(name: &str, n: usize) -> (Vec<Database>, Arc<Together>) {
    let (one, shared) = (database(name), Together::new());
    let all = (0..n).map(|_| one.beside(Some(shared.clone()))).collect();
    (all, shared)
}
