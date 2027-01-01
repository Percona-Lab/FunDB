//! Sessions: how statements run, one after the other, in transactions.
//!
//! `Session::query` takes a text, `Session::execute` a prepared statement. Both end in `run`,
//! which makes a plan, runs it and answers, and does so again if the store finds that the
//! statement has worked with old definitions or has met a conflict. What is not a query or a
//! change of rows is in `commands`.

use crate::accounts::rights::Access;
use crate::answer::{Answer, Kept, Outcome, Sink};
use crate::convert::NOTE;
use crate::error::{error, sent, unsupported};
use crate::explain::{Explain, Total, Traced};
use crate::fields;
use crate::front::{Front, lock};
use crate::listing::{self, ERROR};
use crate::statement::{self, Planned, Purpose, Scratch, Shape, Statements, Task, Values};
use crate::stats::waited::Waited;
use crate::stats::{About, Counter, One, Slot, Stats, shown};
use crate::variables::{Change, Globals, Reach, Vars};
use fundb_engine::steps::Measure;
use fundb_engine::{Account, Charge, Context, Counts, Error, Numbers, Pool, Raised, Result, Run};
use fundb_parser::{HintSetVar, ShowStmtType, Stmt, deep};
use fundb_store::catalog::AccountName;
use fundb_store::ddl::Requester;
use fundb_store::usage::{Client, Meter, Meters, Use};
use fundb_store::waits::{Wait, during, waited_for};
use fundb_store::{
    Catalog, Database, Done, Failure, Level, LockMode, Mark, OwnedValue, Running, StatementKind,
    Stop, Txn, Value,
};
use fundb_wire::{Columns, Plugin, protocol::status};
use std::collections::HashMap;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, LazyLock, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

/// What the sessions of a server share.
pub struct Server {
    pub db: Database,
    pub globals: Arc<Globals>,
    pub statements: Statements,
    /// The memory of all sessions.
    pub account: Arc<Account>,
    /// The most that one session may use, 0 for no limit.
    pub session_memory: i64,
    /// How new accounts log in, if the server was told.
    plugin: Option<Plugin>,
    /// What statements took, and who is connected.
    pub stats: Arc<Stats>,
    /// What accounts use.
    pub meters: Meters<AccountName>,
    tools: Mutex<Vec<Tools>>,
    most_tools: usize,
}

/// Memory that statements use while they run. Sessions that are idle have none.
pub(crate) struct Tools {
    pool: Pool,
    pub scratch: Scratch,
}

/// Tools in the hands of a statement.
struct Borrowed<'s> {
    server: &'s Server,
    tools: Option<Tools>,
}

impl std::ops::Deref for Borrowed<'_> {
    type Target = Tools;

    fn deref(&self) -> &Tools {
        // It is there until `drop`.
        self.tools.as_ref().expect("tools")
    }
}

impl std::ops::DerefMut for Borrowed<'_> {
    fn deref_mut(&mut self) -> &mut Tools {
        self.tools.as_mut().expect("tools")
    }
}

impl Drop for Borrowed<'_> {
    fn drop(&mut self) {
        let mut all = lock(&self.server.tools);
        if all.len() < self.server.most_tools
            && let Some(t) = self.tools.take()
        {
            all.push(t);
        }
    }
}

/// The server's limits.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes for all sessions, 0 for no limit.
    pub memory: i64,
    pub session_memory: i64,
    /// Bytes for syntax trees, and for plans.
    pub trees: usize,
    pub plans: usize,
    /// How new accounts log in. None: as in MySQL or MariaDB, whatever the server is to be.
    pub plugin: Option<Plugin>,
}

impl Server {
    pub fn new(db: Database, limits: Limits) -> Server {
        let account = Account::top("server", limits.memory);
        Server {
            stats: Arc::new(Stats::new(db.clone(), account.clone())),
            meters: Meters::new(db.clone()),
            db,
            globals: Arc::default(),
            statements: Statements::new(limits.trees, limits.plans),
            account,
            session_memory: limits.session_memory,
            plugin: limits.plugin,
            tools: Mutex::default(),
            most_tools: 2 * std::thread::available_parallelism().map_or(1, |n| n.get()),
        }
    }

    /// How new accounts log in.
    pub fn usual_plugin(&self, maria: bool) -> Plugin {
        self.plugin.unwrap_or(match maria {
            true => Plugin::Native,
            false => Plugin::CachingSha2,
        })
    }

    fn tools(&self) -> Borrowed<'_> {
        let last = lock(&self.tools).pop();
        let most = match self.session_memory {
            0 => ARENA,
            n => n as usize / 2,
        };
        let new = || Tools {
            pool: Pool::new(most),
            scratch: Scratch::default(),
        };
        Borrowed {
            server: self,
            tools: Some(last.unwrap_or_else(new)),
        }
    }

    /// Stops the statement of a session, or ends the session. Returns whether it is there.
    pub fn kill(&self, id: u64, statement_only: bool) -> bool {
        let Some(s) = self.stats.session(id) else {
            return false;
        };
        s.stop.stop();
        if !statement_only {
            (s.end)();
        }
        true
    }

    /// Learns which global values there are now.
    pub async fn refresh(&self) -> Result<()> {
        let c = self.db.catalog().await?;
        // Somebody else may have seen later ones meanwhile.
        self.globals.follow(&self.db.cached_catalog().unwrap_or(c));
        Ok(())
    }

    /// The state that new sessions have, see `Session::status`.
    pub fn status(&self) -> u16 {
        Vars::new(&self.globals).map_or(status::AUTOCOMMIT, |v| v.status())
    }

    pub fn connections(&self) -> usize {
        self.stats.connections()
    }
}

/// A prepared statement.
pub struct Prepared {
    pub(crate) shape: Arc<Shape>,
    /// What the result looks like, as far as that is known without values.
    pub columns: Option<Columns>,
    limits: Vec<u32>,
}

impl Prepared {
    /// One of a statement that nobody has sent.
    pub(crate) fn new(shape: Shape) -> Prepared {
        Prepared {
            shape: Arc::new(shape),
            columns: None,
            limits: vec![],
        }
    }

    pub fn params(&self) -> usize {
        self.shape.markers.len()
    }

    /// What a client is told of the parameters.
    pub fn fields(&self) -> Columns {
        fields::of_params(self.params(), &self.limits)
    }
}

pub struct Session {
    pub server: Arc<Server>,
    pub vars: Vars,
    pub schema: Option<Arc<str>>,
    /// In use while `open`, otherwise the memory for the next one.
    pub(crate) txn: Option<Txn>,
    /// There is a transaction that the user will end.
    pub(crate) open: bool,
    pub(crate) level: Level,
    /// The open transaction only reads.
    pub(crate) reads_only: bool,
    pub(crate) savepoints: Vec<(Box<str>, Mark)>,
    pub(crate) named: HashMap<String, Arc<Prepared>>,
    /// The password has expired: nothing can be done before there is another one.
    pub(crate) expired: bool,
    account: Arc<Account>,
    pub stop: Stop,
    pub slot: Arc<Slot>,
    /// What is known so far of the statement that runs.
    pub(crate) facts: Facts,
    /// The account that pays for statements.
    pub(crate) payer: Option<Arc<Meter>>,
    pub(crate) client: Option<Client>,
    waited: Arc<Waited>,
    id: u64,
}

/// What a statement has done, for statistics.
#[derive(Default)]
pub(crate) struct Facts {
    plan: Option<Arc<Planned>>,
    /// Of its steps, for EXPLAIN.
    measures: Vec<Measure>,
    counts: Counts,
    /// For the client.
    rows: u64,
    affected: u64,
    retries: u64,
    /// It has waited for request units, and for how long.
    pub admitted: bool,
    pub throttled: Duration,
}

/// The most that one chunk can hold if sessions have no limit: the accounts of memory do not see
/// an arena before its chunk is complete.
const ARENA: usize = 1 << 30;

/// That of FoundationDB for a version that it has forgotten.
const TOO_OLD: i32 = 1007;

/// How much of a result is collected before it is sent.
const FULL: usize = 16 << 10;

const LEVELS: [Level; 4] = [
    Level::ReadUncommitted,
    Level::ReadCommitted,
    Level::RepeatableRead,
    Level::Serializable,
];

/// For statements that have nothing to do with tables.
static NOTHING: LazyLock<Arc<Catalog>> = LazyLock::new(Arc::default);

/// Warnings of a run.
#[derive(Default)]
struct Said {
    warnings: Vec<Raised>,
    count: u64,
    /// Not a warning, but it comes the same way.
    measures: Vec<Measure>,
}

/// What a run has done.
struct Ran {
    counts: Counts,
    rows: u64,
    /// For FOUND_ROWS(), unless it keeps what it was.
    found: Option<u64>,
}

/// What a run needs besides the transaction.
struct Attempt<'x> {
    plan: &'x Planned,
    front: &'x Front,
    values: &'x mut Vec<OwnedValue>,
    account: &'x Arc<Account>,
    pool: &'x mut Pool,
    stop: &'x Stop,
    numbers: &'x mut Numbers,
    said: &'x mut Said,
    catalog: &'x Arc<Catalog>,
    /// The most rows for the client.
    limit: u64,
    slot: &'x Slot,
    /// It should lock rows and does not. See `Done::doubtful`.
    unlocked: bool,
    most_warnings: usize,
    most_rounds: u64,
    /// FOUND_ROWS() is to tell about it.
    noted: bool,
}

impl Attempt<'_> {
    async fn run(
        self,
        txn: Option<&mut Txn>,
        sink: Option<&mut Sink<'_, '_>>,
    ) -> Result<Done<Ran>> {
        let given = self.values.len();
        let params = std::mem::take(self.values);
        let cx = Context::new(self.front, params);
        let (account, stop) = (self.account.clone(), self.stop.clone());
        let mut run = Run::new(cx, account, self.pool, stop, self.numbers);
        run.cx.most_warnings = self.most_warnings;
        run.most_rounds = self.most_rounds;
        run.txn = txn;
        let p = self.plan;
        let done = drive(
            p,
            &mut run,
            sink,
            self.catalog,
            (self.limit, self.slot),
            given,
        )
        .await;
        let mut params = std::mem::take(&mut run.cx.params);
        params.truncate(given);
        *self.values = params;
        self.said.count = run.cx.warned;
        self.said.warnings = std::mem::take(&mut run.cx.warnings);
        self.said.measures = std::mem::take(&mut run.measures);
        let rows = done?;
        let found = self.noted.then(|| run.passed.unwrap_or(rows));
        let counts = run.counts;
        let doubtful = match p.purpose {
            Purpose::Rows => rows == 0 || self.unlocked,
            Purpose::Insert(_) => false,
            Purpose::Update | Purpose::Delete => counts.found + counts.deleted == 0,
        };
        Ok(Done {
            value: Ran {
                counts,
                rows,
                found,
            },
            writes: run.writes.take(),
            doubtful,
        })
    }
}

/// Runs a plan and writes its rows. Returns how many there were.
async fn drive(
    p: &Planned,
    run: &mut Run<'_>,
    sink: Option<&mut Sink<'_, '_>>,
    catalog: &Arc<Catalog>,
    (limit, slot): (u64, &Slot),
    given: usize,
) -> Result<u64> {
    let params = &mut run.cx.params;
    params.resize(p.params.max(given), Value::NULL.to_owned());
    for b in &p.before {
        let v = b.compute(&mut run.cx)?;
        run.cx.params[b.param as usize] = v;
    }
    for &n in &p.numbers {
        let v = run.cx.params[n as usize].get();
        if !v.is_integer() || v.kind == fundb_store::Kind::Int && v.as_int() < 0 {
            return Err(error(1210, "Incorrect arguments to LIMIT"));
        }
    }
    let mut step = p.node.start(run)?;
    let Some(sink) = sink else {
        while let Some(mut c) = step.next(run).await? {
            c.check()?;
            c.recycle(run.pool);
        }
        run.pause().await?;
        return Ok(0);
    };
    let (mut rows, mut confirmed) = (0, run.txn.is_none());
    // If it has only the five seconds of FoundationDB, these are for reading: the client gets the
    // rows later, as long as there is room for them.
    let hurries = run.txn.as_ref().is_some_and(|t| !t.lasts());
    let mut kept = Charge::new(&run.account);
    while let Some(mut c) = step.next(run).await? {
        if let Err(e) = run.pause().await {
            if run.txn.is_some() || run.cx.cut {
                return Err(e);
            }
            // SELECT SLEEP(10) gives 1 then.
            run.cx.cut = true;
            step = p.node.start(run)?;
            continue;
        }
        let full = rows + c.selection.len() as u64 >= limit;
        let used = match full {
            true => &c.selection[..(limit - rows) as usize],
            false => &c.selection[..],
        };
        if let Some((from, to)) = p.range {
            for &i in used {
                sink.push(&c.row(i)[from..to])?;
            }
        } else {
            let mut out = Vec::with_capacity(p.out.len());
            for &i in used {
                out.clear();
                let row = c.row(i);
                out.extend(p.out.iter().map(|o| o.value(&run.cx.params, row)));
                sink.push(&out)?;
            }
        }
        rows += used.len() as u64;
        if full {
            let end = used.last().map_or(0, |i| i + 1);
            step.stop(run, end);
            break;
        }
        c.check()?;
        c.recycle(run.pool);
        if sink.waiting() >= FULL {
            if hurries && run.account.has_room() && kept.set(sink.waiting()).is_ok() {
                continue;
            }
            // What was sent cannot be taken back, so the definitions have to be right.
            if !confirmed && !Arc::ptr_eq(&run.txn()?.catalog().await?, catalog) {
                return Err(Failure::DefinitionChanged.into());
            }
            confirmed = true;
            slot.sending.store(true, Relaxed);
            let sent = during(Wait::Client, sink.flush()).await;
            slot.sending.store(false, Relaxed);
            sent?;
            kept.set(0)?;
        }
    }
    Ok(rows)
}

/// Ends a statement in its transaction. The store gets to know its own errors only.
async fn leave<T>(t: &mut Txn, r: &mut Running, done: Result<Done<T>>) -> Result<Option<T>> {
    let mut own = None;
    let done = done.map_err(|e| match e {
        Error::Store(f) => *f,
        Error::Stopped => Failure::Interrupted,
        e => {
            own = Some(e);
            Failure::NoTable // one that depends on the rows, as far as the store is concerned
        }
    });
    match (t.leave(r, done).await, own) {
        (Ok(v), _) => Ok(v),
        (Err(Failure::NoTable), Some(e)) => Err(e),
        (Err(e), _) => Err(e.into()),
    }
}

/// Whether the transaction is over after an error.
fn is_over(e: &Error) -> bool {
    matches!(e, Error::Store(f) if f.code().is_some())
}

fn needs_rows(s: &Stmt) -> bool {
    matches!(s, Stmt::Select(_) | Stmt::SetOpr(_))
}

/// Runs something and returns nothing if it panics. It adds up what it waits for. The
/// caller pins it, as a future that is given away takes its place twice.
async fn caught<T>(waited: &Waited, mut work: Pin<&mut impl Future<Output = T>>) -> Option<T> {
    let mut waits = None;
    poll_fn(|cx| {
        if let Some((what, since)) = waits.take() {
            waited.add(what, Instant::now() - since);
        }
        // What it leaves behind is put in order by who gets nothing.
        let polled = catch_unwind(AssertUnwindSafe(|| work.as_mut().poll(cx)));
        let polled = polled.map_or(Poll::Ready(None), |p| p.map(Some));
        if polled.is_pending() {
            waits = Some((waited_for(), Instant::now()));
        }
        polled
    })
    .await
}

/// The instance for the locks on names of a session.
fn names_of(server: &Server, id: u64, stop: &Stop) -> Database {
    server.db.for_session(Requester {
        session: id,
        stop: stop.clone(),
        ..Default::default()
    })
}

fn is_change(s: &Stmt) -> bool {
    matches!(s, Stmt::Insert(_) | Stmt::Update(_) | Stmt::Delete(_))
}

impl Session {
    /// A new session with the global values that the server knows. `end` is called if somebody
    /// wants it to end.
    pub fn new(
        server: &Arc<Server>,
        id: u64,
        user: &str,
        host: &str,
        end: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Session> {
        Session::at(server, id, user, host, host.into(), end)
    }

    /// The same for a client at an address, which is the host with a port.
    pub fn at(
        server: &Arc<Server>,
        id: u64,
        user: &str,
        host: &str,
        address: String,
        end: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Session> {
        let mut vars = Vars::new(&server.globals)?;
        vars.stats = Some(server.stats.clone());
        {
            let mut shared = lock(&vars.shared);
            (shared.id, shared.user, shared.host) = (id, user.into(), host.into());
        }
        vars.access = Access::everything(user, host);
        vars.tell_access();
        let stop = Stop::default();
        lock(&vars.shared).names = Some((names_of(server, id, &stop), false));
        let slot = Arc::new(Slot::new(id, user, host, address, stop.clone(), end));
        server.stats.enter(slot.clone());
        Ok(Session {
            server: server.clone(),
            vars,
            schema: None,
            txn: None,
            open: false,
            level: Level::RepeatableRead,
            reads_only: false,
            savepoints: vec![],
            named: HashMap::new(),
            expired: false,
            account: Account::below(&server.account, "session", server.session_memory),
            stop,
            slot,
            facts: Facts::default(),
            payer: None,
            client: None,
            waited: Arc::new(Waited::new(server.stats.clone())),
            id,
        })
    }

    /// Starts anew, as COM_RESET_CONNECTION wants it.
    pub async fn reset(&mut self) -> Result<()> {
        self.rollback();
        self.give_up_locks();
        Box::pin(self.server.refresh()).await?;
        let (user, host) = {
            let s = lock(&self.vars.shared);
            (s.user.clone(), s.host.clone())
        };
        let before = self.vars.schema_collation;
        self.server.stats.settle(&mut self.vars.own);
        let mut vars = Vars::new(&self.server.globals)?;
        (vars.stats, vars.cipher) = (self.vars.stats.take(), self.vars.cipher.take());
        vars.schema_collation = before;
        std::mem::swap(&mut vars.access, &mut self.vars.access);
        vars.access.reset();
        self.vars = vars;
        {
            let mut s = lock(&self.vars.shared);
            (s.id, s.user, s.host, s.schema) = (self.id, user, host, self.schema.clone());
            s.names = Some((names_of(&self.server, self.id, &self.stop), false));
        }
        self.vars.tell_access();
        self.named.clear();
        Ok(())
    }

    /// The state for clients, see `fundb_wire::protocol::status`.
    pub fn status(&self) -> u16 {
        let mut s = 0;
        let mut set = |on: bool, bit: u16| s |= if on { bit } else { 0 };
        set(self.open, status::IN_TRANS);
        set(self.open && self.reads_only, status::IN_TRANS_READONLY);
        s | self.vars.status()
    }

    /// Runs the statements of a text.
    pub async fn query(
        &mut self,
        sql: &[u8],
        several: bool,
        mut answer: Answer<'_, '_>,
    ) -> Result<()> {
        self.stop.reset();
        let begin = Instant::now();
        self.slot.begins(sql, false, begin);
        self.vars.own.count(Counter::Questions);
        let mut end = begin;
        let waited = self.waited.clone();
        let done = caught(
            &waited,
            pin!(self.texts(sql, several, &mut answer, &mut end)),
        )
        .await;
        let done = self.recovered(done);
        if end == begin {
            end = self.observe(begin, sql, None, None, &done);
        }
        self.slot.ends(end, self.open);
        done
    }

    /// Runs the statements of a text. `time` is when the last one has ended.
    async fn texts(
        &mut self,
        sql: &[u8],
        several: bool,
        answer: &mut Answer<'_, '_>,
        time: &mut Instant,
    ) -> Result<()> {
        let server = self.server.clone();
        let mut tools = server.tools();
        let read = server.statements.read(sql, &self.vars, &mut tools.scratch);
        let (shape, mut literals) = match read {
            Ok(r) => r,
            Err(e) => return self.failed(e),
        };
        let n = shape.statements.len();
        if n == 0 {
            let blank = |b: &u8| b.is_ascii_whitespace() || *b == b';';
            if sql.iter().all(blank) {
                return self.failed(error(1065, "Query was empty"));
            }
            answer.set_status(self.status()); // nothing but comments
            answer.ok(Outcome::default(), false);
            return Ok(());
        }
        if n > 1 && !several {
            let text = "You have an error in your SQL syntax; several statements need a \
                connection that allows them";
            return self.failed(error(1064, text));
        }
        for (i, s) in shape.statements.iter().enumerate() {
            let more = i + 1 < n;
            let done = self
                .statement(&shape, s, &mut literals, true, answer, more, &mut tools)
                .await;
            let text = if n > 1 { text_of(s) } else { sql };
            *time = self.observe(*time, text, Some(s), Some(&shape), &done);
            done?;
        }
        Ok(())
    }

    /// Runs a text and returns what it gives, for the server itself and for tests.
    pub async fn ask(&mut self, sql: &str) -> Result<Kept> {
        let mut kept = Kept::default();
        self.query(sql.as_bytes(), true, Answer::Kept(&mut kept))
            .await?;
        Ok(kept)
    }

    pub async fn prepare(&mut self, sql: &[u8]) -> Result<Prepared> {
        self.vars.notes.clear();
        let waited = self.waited.clone();
        let done = caught(&waited, pin!(self.prepare_now(sql))).await;
        waited.take(); // that of the statement begins later
        self.end_notes();
        self.recovered(done)
    }

    pub(crate) async fn prepare_now(&mut self, sql: &[u8]) -> Result<Prepared> {
        let server = self.server.clone();
        let shape = server
            .statements
            .shape(sql, &self.vars, &mut server.tools().scratch)?;
        match shape.statements.len() {
            0 => return Err(error(1065, "Query was empty")),
            1 => {}
            _ => {
                let text = "You have an error in your SQL syntax; a prepared statement is one \
                    statement only";
                return Err(error(1064, text));
            }
        }
        if let Some(c) = server.db.cached_catalog() {
            self.vars.follow(&c);
        }
        let describe = |vars: &Vars, schema: Option<&Arc<str>>, c: &Arc<Catalog>| {
            statement::describe(&shape, vars, schema, c)
        };
        let about = match shape.tables || matches!(shape.statements[0], Stmt::Show(_)) {
            false => describe(&self.vars, self.schema.as_ref(), &NOTHING)?,
            true => {
                // What the server knows is right nearly always, and errors deserve a second look.
                let known = server.db.cached_catalog();
                let first = known.map(|c| describe(&self.vars, self.schema.as_ref(), &c));
                match first {
                    Some(Ok(c)) => c,
                    _ => {
                        let c = server.db.catalog().await.map_err(Error::from)?;
                        self.vars.follow(&c);
                        describe(&self.vars, self.schema.as_ref(), &c)?
                    }
                }
            }
        };
        self.vars.notes.extend(about.notes);
        Ok(Prepared {
            shape,
            columns: about.columns,
            limits: about.limits,
        })
    }

    /// Runs a prepared statement with these values.
    pub async fn execute(
        &mut self,
        p: &Prepared,
        values: &mut Vec<OwnedValue>,
        mut answer: Answer<'_, '_>,
    ) -> Result<()> {
        self.stop.reset();
        let begin = Instant::now();
        let s = &p.shape.statements[0];
        self.slot.begins(text_of(s), true, begin);
        self.vars.own.count(Counter::Questions);
        self.vars.own.count(Counter::Com_stmt_execute);
        let waited = self.waited.clone();
        let done = caught(&waited, pin!(self.execute_now(p, values, &mut answer))).await;
        let done = self.recovered(done);
        let end = self.observe(begin, text_of(s), Some(s), Some(&p.shape), &done);
        self.slot.ends(end, self.open);
        done
    }

    async fn execute_now(
        &mut self,
        p: &Prepared,
        values: &mut Vec<OwnedValue>,
        answer: &mut Answer<'_, '_>,
    ) -> Result<()> {
        if values.len() != p.params() {
            return self.failed(error(1210, "Incorrect arguments to EXECUTE"));
        }
        let s = &p.shape.statements[0];
        let server = self.server.clone();
        let mut tools = server.tools();
        self.statement(&p.shape, s, values, false, answer, false, &mut tools)
            .await
    }

    /// The result of something, or an error after a panic. The transaction is over then, as nobody
    /// knows what it has done.
    fn recovered<T>(&mut self, done: Option<Result<T>>) -> Result<T> {
        if let Some(done) = done {
            return done;
        }
        if let Some(mut t) = self.txn.take() {
            t.rollback();
        }
        self.open = false;
        self.savepoints.clear();
        self.account.settle();
        eprintln!("a statement of connection {} ended with a panic", self.id);
        let e = Error::Plan("the statement has met a defect, and the transaction was rolled back");
        self.failed(e)
    }

    /// Adds a statement to the statistics and returns when it has ended.
    fn observe(
        &mut self,
        begin: Instant,
        text: &[u8],
        statement: Option<&Stmt>,
        shape: Option<&Shape>,
        done: &Result<()>,
    ) -> Instant {
        let facts = std::mem::take(&mut self.facts);
        let paid = Use {
            statements: 1,
            waited: facts.throttled.as_micros() as u64,
            ..Use::default()
        };
        let work = match &mut self.txn {
            Some(t) => t.take_work(paid),
            None => {
                let payers = self.payer.iter().chain(self.server.db.payer());
                payers.for_each(|m| m.add(&paid));
                fundb_store::Work::default()
            }
        };
        let stats = &self.server.stats;
        let own = &mut self.vars.own;
        let mut conflict = false;
        if let Err(e) = done {
            let code = sent(e).code;
            stats.failed(code);
            match code {
                1213 | 1020 => {
                    conflict = true;
                    own.count(Counter::Fundb_conflicts);
                }
                1205 => own.count(Counter::Fundb_lock_timeouts),
                _ => {}
            }
        }
        for _ in 0..facts.retries {
            own.count(Counter::Fundb_retries);
        }
        let mut one = One {
            begin,
            end: Instant::now(),
            failed: done.is_err(),
            conflict,
            retries: facts.retries,
            warnings: self.vars.warned.saturating_sub(done.is_err() as u64),
            sent: facts.rows,
            affected: facts.affected,
            throttled: facts.throttled + work.throttled,
            work,
            parts: self.waited.take(),
            received: 0,
            returned: 0,
        };
        let known = match (&facts.plan, shape) {
            (Some(p), _) => Some(&p.pattern),
            (None, Some(s)) if s.statements.len() == 1 => Some(&s.pattern),
            _ => None,
        };
        let about = About {
            known,
            schema: self.schema.as_deref(),
            text,
            reading: self.vars.modes.reading(),
            statement,
        };
        let slow = one.time() >= self.vars.slow_after;
        if slow {
            own.count(Counter::Slow_queries);
        }
        stats.add(own, about, &mut one, &facts.counts);
        if slow && self.server.globals.is_on("slow_query_log") {
            self.log_slow(&one, text, done);
        }
        one.end
    }

    /// Writes a statement to the log of the server.
    #[cold]
    fn log_slow(&self, x: &One, text: &[u8], done: &Result<()>) {
        let ms = |d: Duration| d.as_micros() as f64 / 1000.0;
        let failure = done.as_ref().err().map(|e| sent(e).message.to_string());
        let (w, slot) = (&x.work, &self.slot);
        eprintln!(
            "slow statement ms={} user={:?} host={:?} connection={} schema={:?} lock_ms={} \
             throttled_ms={} rows_examined={} rows_sent={} rows_affected={} read_requests={} \
             bytes_read={} retries={} error={:?} statement={:?}",
            ms(x.time()),
            slot.user,
            slot.host,
            self.id,
            self.schema.as_deref().unwrap_or_default(),
            ms(w.waited),
            ms(x.throttled),
            w.rows,
            x.sent,
            x.affected,
            w.requests,
            w.read,
            x.retries,
            failure.unwrap_or_default(),
            shown(text, 4096),
        );
    }

    /// The same from within another statement.
    pub(crate) async fn execute_here(
        &mut self,
        p: &Prepared,
        values: &mut Vec<OwnedValue>,
        answer: &mut Answer<'_, '_>,
    ) -> Result<()> {
        let s = &p.shape.statements[0];
        let server = self.server.clone();
        let mut tools = server.tools();
        Box::pin(self.statement(&p.shape, s, values, false, answer, false, &mut tools)).await
    }

    #[expect(clippy::too_many_arguments)]
    async fn statement(
        &mut self,
        shape: &Shape,
        s: &Stmt,
        values: &mut Vec<OwnedValue>,
        literals: bool,
        answer: &mut Answer<'_, '_>,
        more: bool,
        tools: &mut Tools,
    ) -> Result<()> {
        if !matches!(s, Stmt::Show(x) if crate::listing::is_about_warnings(x)) {
            self.vars.last = self.vars.counted();
        }
        self.vars.notes.clear();
        self.vars.own.statement(s);
        let kept = match shape.hints.is_empty() {
            true => vec![],
            false => self.follow_hints(&shape.hints)?,
        };
        let limit = match shape.time {
            Some(t) => t,
            None if needs_rows(s) => self.vars.select_time,
            None => Duration::ZERO,
        };
        let limit = match (limit, self.vars.statement_time) {
            (a, Duration::ZERO) => a,
            (Duration::ZERO, b) => b,
            (a, b) => a.min(b),
        };
        if self.expired && !self.changes_own_password(s) {
            let text = match self.vars.modes.is_maria() {
                true => "You must SET PASSWORD before executing this statement",
                false => {
                    "You must reset your password using ALTER USER statement before executing this \
                     statement."
                }
            };
            return self.failed(error(1820, text));
        }
        let stop = self.stop.clone();
        let done = {
            let work = pin!(self.perform(shape, s, values, literals, answer, more, tools));
            match limit {
                Duration::ZERO => work.await,
                limit => limited(work, limit, &stop).await,
            }
        };
        for c in kept {
            self.vars.change(c)?;
        }
        match done {
            Ok(()) => Ok(()),
            Err(e) => self.failed(e),
        }
    }

    #[expect(clippy::too_many_arguments)]
    async fn perform(
        &mut self,
        shape: &Shape,
        s: &Stmt,
        values: &mut Vec<OwnedValue>,
        literals: bool,
        answer: &mut Answer<'_, '_>,
        more: bool,
        tools: &mut Tools,
    ) -> Result<()> {
        self.wait_for_units().await?;
        let task = match s {
            _ if needs_rows(s) => Some(Task::Query(s)),
            _ if is_change(s) => Some(Task::Change(s)),
            Stmt::Show(x) => Some(Task::Show(x)),
            _ => None,
        };
        if let Some(into) = crate::into::of(s) {
            let values = (values, literals);
            let run = self.select_into(shape, (s, into), values, (answer, more), tools);
            return Box::pin(run).await;
        }
        match s {
            Stmt::Explain(x) => {
                let run = self.explain(shape, x, values, (answer, more), tools);
                return Box::pin(run).await;
            }
            Stmt::ExplainFor(x) => {
                let run = self.explain_other(x, (answer, more), tools);
                return Box::pin(run).await;
            }
            _ => {}
        }
        if let Some(task) = task {
            return self
                .run(shape, task, values, literals, answer, more, tools)
                .await;
        }
        let done = Box::pin(self.command(s, answer, more)).await;
        self.facts.plan = None; // that of a statement within this one
        if done.is_ok() && !matches!(s, Stmt::Execute(_)) {
            self.end_notes();
        }
        done
    }

    /// Sets what the hints SET_VAR want. Returns what to set again after the statement.
    fn follow_hints(&mut self, hints: &[HintSetVar]) -> Result<Vec<Change>> {
        let mut wanted: Vec<(String, &HintSetVar)> = vec![];
        for h in hints {
            let name = h.var_name.as_str();
            if self.vars.modes.is_maria() {
                let hint = format!("SET_VAR({name}={})", h.value.as_str());
                let text = format!("Optimizer hint syntax error near '{hint}' at line 1");
                self.vars.note(1064, text);
                continue;
            }
            match self.vars.find(&name.to_lowercase()) {
                Err(_) => {
                    let text = format!("Unresolved name '{name}' for SET_VAR hint");
                    self.vars.note(3128, text);
                }
                Ok(v) if !v.hint => {
                    let text = format!("Variable '{name}' cannot be set using SET_VAR hint.");
                    self.vars.note(3637, text);
                }
                Ok(v) if wanted.iter().any(|w| w.0 == v.name) => {
                    let text = format!(
                        "Hint SET_VAR({name}={})  is ignored as conflicting/duplicated",
                        h.value.as_str()
                    );
                    self.vars.note(3126, text);
                }
                Ok(v) => wanted.push((v.name.into(), h)),
            }
        }
        let mut kept = vec![];
        for (name, h) in wanted {
            let before = self.vars.keep(&name)?;
            let value = hinted(&h.value.as_str());
            let set = self.vars.set(&name, Some(&value.get()));
            match set {
                Ok(()) => kept.push(before),
                Err(e) => {
                    let e = sent(&e);
                    self.vars.note(e.code as u32, &*e.message);
                }
            }
        }
        Ok(kept)
    }

    /// Ends the connection.
    pub(crate) fn end(&self) {
        self.server.kill(self.id, false);
    }

    /// Keeps an error for SHOW WARNINGS and passes it on.
    fn failed<T>(&mut self, e: Error) -> Result<T> {
        let told = sent(&e);
        let mut all = std::mem::take(&mut self.vars.notes);
        all.push(Raised {
            code: told.code as u32 | ERROR,
            text: (&*told.message).into(),
        });
        self.vars.warned = all.len() as u64;
        self.vars.warnings = all;
        lock(&self.vars.shared).row_count = -1;
        Err(e)
    }

    /// Makes the notes of a command the warnings of the statement.
    fn end_notes(&mut self) {
        if !self.vars.with_notes {
            self.vars.notes.retain(|w| !is_note(w));
        }
        self.vars.warned = self.vars.notes.len() as u64;
        self.vars.warnings = std::mem::take(&mut self.vars.notes);
        lock(&self.vars.shared).row_count = 0;
    }

    /// The number of warnings that the client is told.
    pub(crate) fn warned(&self) -> u16 {
        self.vars.notes.len().min(u16::MAX as usize) as u16
    }

    /// The instance for statements that change definitions. They wait for a table for as long as
    /// `lock_wait_timeout` tells.
    pub(crate) fn definer(&self) -> Database {
        self.server.db.for_session(Requester {
            session: self.id,
            patience: Duration::from_secs(self.vars.number("lock_wait_timeout")),
            stop: self.stop.clone(),
        })
    }

    fn settings(&mut self) -> fundb_store::Settings {
        fundb_store::Settings {
            lock_mode: self.vars.lock_mode,
            lock_wait: self.vars.lock_wait,
            table_wait: Duration::from_secs(self.vars.number("lock_wait_timeout")),
            stop: self.stop.clone(),
            session: self.id,
            payer: self.payer.clone(),
            // Also a statement that is alone, as its client can take long to read the result.
            long: true,
            ..Default::default()
        }
    }

    /// Has a transaction that has just begun.
    async fn renewed(&mut self) -> Result<&mut Txn> {
        let settings = self.settings();
        let t = match self.txn.take() {
            Some(mut t) => {
                t.settings = settings;
                t.renew().await?;
                t
            }
            None => {
                let mut t = self.server.db.begin().await?;
                t.behave(settings);
                t
            }
        };
        Ok(self.txn.insert(t))
    }

    pub(crate) async fn begin(&mut self) -> Result<()> {
        let level = self.vars.next_level.take().unwrap_or(self.vars.level);
        let level = LEVELS[level as usize % LEVELS.len()];
        let only = self.vars.next_read_only.take();
        let pinned = level == Level::RepeatableRead && self.vars.snapshot;
        let t = self.renewed().await?;
        t.settings.pinned = pinned;
        t.several();
        (self.open, self.level) = (true, level);
        self.reads_only = only.unwrap_or(self.vars.read_only);
        self.savepoints.clear();
        Ok(())
    }

    /// Ends the open transaction, if there is one.
    pub(crate) async fn commit(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.open) {
            return Ok(());
        }
        self.savepoints.clear();
        let Some(t) = &mut self.txn else {
            return Ok(());
        };
        let done = t.commit().await;
        if done.is_err() {
            t.rollback();
        }
        Ok(done?)
    }

    pub(crate) fn rollback(&mut self) {
        self.savepoints.clear();
        if std::mem::take(&mut self.open)
            && let Some(t) = &mut self.txn
        {
            t.rollback();
        }
    }

    /// Fails if the transaction only reads.
    pub(crate) fn may_write(&self) -> Result<()> {
        let only = match self.open {
            true => self.reads_only,
            false => self.vars.next_read_only.unwrap_or(self.vars.read_only),
        };
        if only {
            return Err(error(
                1792,
                "Cannot execute statement in a READ ONLY transaction.",
            ));
        }
        Ok(())
    }

    /// Prepares for a statement that reads system variables.
    async fn read_variables(&mut self, shape: &Shape) -> Result<()> {
        let mut global = false;
        for (name, of_all) in &shape.system {
            let Ok(v) = self.vars.find(name) else {
                continue;
            };
            global |= *of_all || v.reach == Reach::Global;
            if !self.vars.modes.is_maria() {
                self.vars.notes.extend(v.note());
            }
        }
        match global {
            true => Box::pin(self.server.refresh()).await,
            false => Ok(()),
        }
    }

    /// Computes expressions, each of which gives one value.
    pub(crate) async fn compute(
        &mut self,
        shape: &Shape,
        list: &[fundb_parser::Expr],
    ) -> Result<Vec<OwnedValue>> {
        let mut kept = Kept::default();
        let mut answer = Answer::Kept(&mut kept);
        let notes = std::mem::take(&mut self.vars.notes);
        let task = Task::Values(list);
        let server = self.server.clone();
        let tools = &mut server.tools();
        self.run(shape, task, &mut vec![], false, &mut answer, false, tools)
            .await?;
        let mut all = notes;
        all.append(&mut self.vars.warnings);
        self.vars.notes = all;
        Ok(kept.rows.pop().unwrap_or_default())
    }

    /// Plans something that is to be explained, and perhaps runs it.
    pub(crate) async fn trace(
        &mut self,
        shape: &Shape,
        task: Task<'_>,
        values: &mut Vec<OwnedValue>,
        tools: &mut Tools,
    ) -> Result<Traced> {
        let begin = Instant::now();
        let account = Account::below(&self.account, "statement", 0);
        let whole = std::mem::replace(&mut self.account, account);
        let mut kept = Kept::default();
        let mut answer = Answer::Kept(&mut kept);
        let done = self
            .run(shape, task, values, false, &mut answer, false, tools)
            .await;
        let account = std::mem::replace(&mut self.account, whole);
        done?;
        let work = self.txn.as_ref().filter(|_| shape.tables).map(|t| t.work);
        let work = work.unwrap_or_default();
        Ok(Traced {
            plan: (self.facts.plan.take()).ok_or(Error::Plan("nothing to explain"))?,
            measures: std::mem::take(&mut self.facts.measures),
            total: Total {
                time: begin.elapsed(),
                requests: work.requests,
                rows: work.rows,
                read: work.read,
                memory: account.most().max(0) as u64,
                attempts: 1 + self.facts.retries,
            },
        })
    }

    /// Plans and runs something, and answers. What is rarely awaited is in boxes, as the
    /// future of each statement has the size of the largest thing that it awaits.
    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn run(
        &mut self,
        shape: &Shape,
        task: Task<'_>,
        values: &mut Vec<OwnedValue>,
        literals: bool,
        answer: &mut Answer<'_, '_>,
        more: bool,
        tools: &mut Tools,
    ) -> Result<()> {
        let explains = match task {
            Task::Explain(s, how) => Some((is_change(s), how)),
            _ => None,
        };
        let finds = explains == Some((true, Explain::Analyze));
        let change = matches!(task, Task::Change(_)) || explains == Some((true, Explain::Run));
        if change || shape.locks && explains.is_none() {
            self.may_write()?;
        }
        if !shape.system.is_empty() {
            Box::pin(self.read_variables(shape)).await?;
        } else if matches!(task, Task::Show(x) if x.tp == ShowStmtType::Variables) {
            Box::pin(self.server.refresh()).await?;
        }
        let writes = change || finds || shape.locks || shape.shares;
        let tables = shape.tables || matches!(task, Task::Show(_));
        if tables && !self.open {
            match self.vars.autocommit {
                true => self.renewed().await.map(|_| ())?,
                false => self.begin().await?,
            }
        }
        let (open, now) = (self.open, self.vars.now());
        let level = if open { self.level } else { Level::Alone };
        let serializable = level == Level::Serializable;
        // Old clients look for the next result after the definitions of the columns.
        let follows = if more { status::MORE_RESULTS } else { 0 };
        answer.set_status(self.status() | follows);
        let server = self.server.clone();
        let exact = matches!(task, Task::Change(Stmt::Insert(_)));
        // Notes about the text of a prepared statement came when it was prepared.
        let noted = literals || matches!(task, Task::Values(_));
        let mut numbers = Numbers::default();
        lock(&self.vars.shared).new_insert_id = None;
        self.vars.reports.forget();
        if let Some(t) = &mut self.txn {
            t.settings.patient = matches!(task, Task::Query(_)) && !writes;
        }

        let mut txn = if tables { self.txn.as_mut() } else { None };
        let kind = StatementKind { writes, exact };
        let mut running = match &mut txn {
            Some(t) => Some(t.enter(level, kind).await?),
            None => None,
        };
        let done = loop {
            let catalog = match &running {
                Some(r) => r.catalog().clone(),
                None => NOTHING.clone(),
            };
            if running.is_some() {
                self.vars.follow(&catalog);
            }
            let mut looked: Result<()> = Ok(());
            if let (Task::Show(x), Some(t)) = (task, txn.as_deref_mut()) {
                let schema = self.schema.as_deref().unwrap_or_default();
                let of = listing::auto_table(&catalog, schema, x);
                let next = match of {
                    Some(of) => {
                        let counter = fundb_store::Counter::Auto;
                        Box::pin(server.db.next_number(t, of, counter)).await
                    }
                    None => Ok(0),
                };
                match next {
                    Ok(n) => self.vars.next_number = n,
                    Err(e) => looked = Err(e.into()),
                }
            }
            if change && let Err(e) = self.vars.may_change(&catalog) {
                break Err(e);
            }
            let mut said = Said::default();
            let given = Values { values, literals };
            let mut plan = || {
                looked.clone()?;
                server.statements.plan(
                    &server.db,
                    shape,
                    task,
                    &self.vars,
                    self.schema.as_ref(),
                    serializable,
                    given,
                    &catalog,
                    &mut tools.scratch.key,
                )
            };
            let mut plan_made = deep(&mut plan);
            if let Ok(p) = &plan_made
                && let Err(e) = self.vars.may_change_rows(&p.tables)
            {
                plan_made = Err(e);
            }
            if plan_made.as_ref().is_ok_and(|p| p.unsafe_rows)
                && self.vars.is_on("sql_safe_updates")
            {
                plan_made = Err(error(1175, UNSAFE));
            }
            if let Ok(p) = &plan_made
                && !p.missing().is_empty()
            {
                for t in p.missing() {
                    Box::pin(server.db.statistics(t)).await;
                }
                plan_made = deep(&mut plan);
            }
            if self.vars.reports.are_wanted() {
                let read = crate::usage::read_reports(&server.db, &self.vars, &catalog);
                plan_made = match Box::pin(read).await {
                    Ok(()) => deep(&mut plan),
                    Err(e) => Err(e),
                };
            }
            let mut late = false;
            let left = match plan_made {
                Err(e) => match (&mut txn, &mut running) {
                    (Some(t), Some(r)) => leave::<Ran>(t, r, Err(e)).await.map(|_| ()),
                    _ => Err(e),
                },
                Ok(plan) => {
                    let mut front = self.vars.front(now, change && !plan.ignore);
                    front.tables = plan.tables.clone();
                    let rows = matches!(plan.purpose, Purpose::Rows) && explains.is_none();
                    let found = answer.counts_found();
                    let mut sink = rows.then(|| answer.rows(&plan.fields));
                    let attempt = Attempt {
                        plan: &plan,
                        front: &front,
                        values,
                        account: &self.account,
                        pool: &mut tools.pool,
                        stop: &self.stop,
                        numbers: &mut numbers,
                        said: &mut said,
                        catalog: &catalog,
                        limit: match plan.limited || !matches!(task, Task::Query(_)) {
                            true => u64::MAX,
                            false => self.vars.select_limit,
                        },
                        unlocked: shape.shares && self.vars.lock_mode == LockMode::Optimistic,
                        most_warnings: self.vars.most_warnings,
                        most_rounds: self.vars.most_rounds,
                        noted: !matches!(task, Task::Show(x) if crate::listing::is_about_warnings(x)),
                        slot: &self.slot,
                    };
                    let done = attempt.run(txn.as_deref_mut(), sink.as_mut()).await;
                    late = matches!(&done, Err(Error::Store(f)) if f.code() == Some(TOO_OLD));
                    let left = match (&mut txn, &mut running) {
                        (Some(t), Some(r)) => leave(t, r, done).await,
                        _ => done.map(|d| Some(d.value)),
                    };
                    let left = match left {
                        Ok(Some(ran)) => {
                            let about = (&plan.purpose, found);
                            if noted {
                                self.vars.notes.extend_from_slice(&plan.notes);
                            }
                            let before = std::mem::take(&mut self.vars.warnings);
                            let before = (before, self.vars.warned);
                            let measures = std::mem::take(&mut said.measures);
                            let o = ended(&mut self.vars, about, &ran, &numbers, said);
                            if matches!(task, Task::Show(x) if crate::listing::is_about_warnings(x))
                            {
                                (self.vars.warnings, self.vars.warned) = before;
                            }
                            self.facts.counts = ran.counts;
                            self.facts.measures = measures;
                            self.facts.rows += ran.rows;
                            self.facts.affected += o.affected;
                            match sink {
                                Some(s) => s.finish(o, more),
                                None => answer.ok(o, more),
                            }
                            self.facts.plan = Some(plan);
                            self.account.settle();
                            if tables && !open {
                                // This was the transaction that they were set for.
                                (self.vars.next_level, self.vars.next_read_only) = (None, None);
                            }
                            return Ok(());
                        }
                        Ok(None) => Ok(()),
                        Err(e) => {
                            self.vars.notes.append(&mut said.warnings);
                            Err(e)
                        }
                    };
                    self.facts.plan = Some(plan);
                    left
                }
            };
            match left {
                Ok(()) => {
                    if !answer.take_back() {
                        break Err::<(), _>(match late {
                            true => crate::error::too_late(),
                            false => Failure::DefinitionChanged.into(),
                        });
                    }
                    numbers.again();
                    self.facts.retries += 1;
                }
                Err(e) => {
                    answer.take_back();
                    break Err(e);
                }
            }
        };
        if let Err(e) = &done
            && let Some(t) = txn
            && (!open || is_over(e))
        {
            t.rollback();
            self.open = false;
            self.savepoints.clear();
        }
        self.account.settle();
        done
    }
}

/// The value in a hint: a number, perhaps with a unit, or a text.
fn hinted(t: &str) -> OwnedValue {
    let digits = t.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = ["", "k", "m", "g", "t", "p", "e"];
    let unit = unit
        .iter()
        .position(|u| t[digits.len()..].eq_ignore_ascii_case(u));
    let n = digits.parse::<i64>().ok().zip(unit);
    let n = n.and_then(|(n, u)| n.checked_mul(1 << (10 * u)));
    match n {
        Some(n) => Value::int(n).to_owned(),
        None => Value::string(t.as_bytes()).to_owned(),
    }
}

/// Ends a statement that takes longer than it may.
async fn limited(
    mut work: Pin<&mut impl Future<Output = Result<()>>>,
    limit: Duration,
    stop: &Stop,
) -> Result<()> {
    tokio::select! {
        biased;
        done = &mut work => return done,
        _ = tokio::time::sleep(limit) => stop.stop(),
    }
    match work.await {
        Err(Error::Stopped) => {}
        Err(Error::Store(f)) if matches!(*f, Failure::Interrupted) => {}
        done => return done,
    }
    let text = "Query execution was interrupted, maximum statement execution time exceeded";
    Err(error(3024, text))
}

/// The text of a statement as it was parsed.
fn text_of(s: &Stmt) -> &[u8] {
    s.text().map_or(&[], |t| t.original())
}

const UNSAFE: &str = "You are using safe update mode and you tried to update a table without a WHERE that uses a KEY column. ";

/// Notes what functions and SHOW WARNINGS tell about the last statement, and makes its answer.
fn ended(
    vars: &mut Vars,
    (purpose, found): (&Purpose, bool),
    ran: &Ran,
    numbers: &Numbers,
    mut said: Said,
) -> Outcome {
    if !vars.with_notes {
        let before = said.warnings.len();
        said.warnings.retain(|w| !is_note(w));
        said.count -= (before - said.warnings.len()) as u64;
        vars.notes.retain(|w| !is_note(w));
    }
    let c = ran.counts;
    let mut shared = lock(&vars.shared);
    let given = shared.new_insert_id.take();
    if given.is_some() {
        shared.last_insert_id = given.unwrap_or_default();
    }
    let mut o = Outcome {
        insert_id: given.unwrap_or_default(),
        ..Outcome::default()
    };
    let warned = vars.notes.len() as u64 + said.count;
    o.warnings = warned.min(u16::MAX as u64) as u16;
    match purpose {
        Purpose::Rows => {
            shared.found_rows = ran.found.unwrap_or(shared.found_rows);
            shared.row_count = -1;
            o.insert_id = 0;
        }
        Purpose::Delete => o.affected = c.deleted,
        Purpose::Update => {
            o.affected = if found { c.found } else { c.updated };
            o.info = format!(
                "Rows matched: {}  Changed: {}  Warnings: {}",
                c.found, c.updated, o.warnings
            );
        }
        Purpose::Insert(i) => {
            // The rows that the statement had.
            let (done, duplicates) = if i.update {
                (c.inserted + c.found, c.updated)
            } else if i.replace {
                (c.inserted, c.deleted)
            } else {
                (c.inserted + c.duplicates, c.duplicates)
            };
            o.affected = c.inserted + c.deleted + 2 * c.updated;
            if found && i.update {
                o.affected += c.found - c.updated;
            }
            let last = numbers.last.unwrap_or(0);
            let alone = i.update && done == 1;
            o.insert_id = match (given, numbers.used) {
                _ if !i.numbered || o.affected == 0 && !i.update => 0,
                (Some(n), _) => n,
                (_, Some(first)) if o.affected > 0 && !alone => first,
                _ => last,
            };
            if given.is_none()
                && let Some(first) = numbers.used
            {
                shared.last_insert_id = first;
            }
            if !i.single {
                o.info = format!(
                    "Records: {done}  Duplicates: {duplicates}  Warnings: {}",
                    o.warnings
                );
            }
        }
    }
    if !matches!(purpose, Purpose::Rows) {
        shared.row_count = o.affected as i64;
    }
    drop(shared);
    let mut all = std::mem::take(&mut vars.notes);
    all.extend(said.warnings);
    all.truncate(vars.most_warnings);
    vars.warnings = all;
    vars.warned = warned;
    o
}

impl Drop for Session {
    fn drop(&mut self) {
        self.give_up_locks();
        self.server.stats.settle(&mut self.vars.own);
        self.server.stats.leave(self.id);
    }
}

/// Whether a warning is only a note.
pub fn is_note(w: &Raised) -> bool {
    w.code & NOTE != 0
}

pub(crate) fn not_supported(s: &Stmt) -> Error {
    let name = format!("{s:?}");
    let name = name.split('(').next().unwrap_or_default();
    unsupported(format!("this statement ({name})"))
}
