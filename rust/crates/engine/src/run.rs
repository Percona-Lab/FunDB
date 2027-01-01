//! Plans and how they run.

use crate::chunk::{Chunk, Pool};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::memory::Account;
use crate::steps::{Cores, Log, Measure, Portion, Scan};
use fundb_store::waits::{Wait, during};
use fundb_store::table::Table;
use fundb_store::{Batch, Stop, Txn};
use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A step of a plan. It is shared by all who run the plan, so it never changes.
pub trait Node: Send + Sync {
    /// Makes what one run of the step needs.
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>>;

    /// A name for EXPLAIN and for tests.
    fn name(&self) -> &'static str;

    /// The steps below it.
    fn below(&self) -> Vec<&dyn Node> {
        vec![]
    }

    /// Its place in `Run::measures`, if it is measured.
    fn step(&self) -> Option<u32> {
        None
    }

    /// The table that the step itself reads.
    fn table(&self) -> Option<&Arc<Table>> {
        None
    }

    /// The scan that several tasks can share when each of them runs this step: all rows come from
    /// it, and what becomes of one does not depend on others.
    fn spread(&self) -> Option<&Scan> {
        None
    }

    /// Makes what these tasks have in common, for steps with `spread`. It returns false if there
    /// are no rows anyway.
    fn prepare<'s>(&'s self, _run: &'s mut Run<'_>) -> Prepared<'s> {
        Box::pin(async { Ok(true) })
    }
}

pub type Prepared<'s> = Pin<Box<dyn Future<Output = Result<bool>> + Send + 's>>;

/// What steps have made for all tasks, by their addresses.
pub(crate) type Built = HashMap<usize, Arc<dyn Any + Send + Sync>>;

/// What a statement needs to read with several tasks.
#[derive(Clone)]
pub struct Crew {
    /// As in `Context::new`.
    pub front: Arc<dyn Any + Send + Sync>,
    pub cores: Arc<Cores>,
    /// How many tasks a step has, 0 for as many as there are cores for.
    pub wanted: usize,
}

pub type Next<'s> = Pin<Box<dyn Future<Output = Result<Option<Chunk>>> + Send + 's>>;

/// A step that is running.
pub trait Step: Send {
    /// Returns the next rows, or nothing at the end. A chunk can have no selected rows.
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s>;

    /// Ends it before the last row was taken. Of the last chunk only rows before `used` count:
    /// the transaction then does not rely on others.
    fn stop(&mut self, _run: &mut Run<'_>, _used: u32) {}
}

/// How many rows a statement has changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Rows that were to be changed, also those that had the new values before.
    pub found: u64,
    pub inserted: u64,
    pub updated: u64,
    pub deleted: u64,
    /// Rows that were left out or replaced because of a key that exists.
    pub duplicates: u64,
}

/// Numbers that a statement has taken. They stay the same when it has to run again.
#[derive(Clone, Debug, Default)]
pub struct Numbers {
    /// The first number and how many, for each portion of the rows.
    pub portions: Vec<(u64, u64)>,
    /// The next portion that this run uses.
    pub next: usize,
    /// The number of the last row, whether it was given or not, and whether the row was stored
    /// or left out.
    pub last: Option<u64>,
    /// The first of them that a stored row got.
    pub used: Option<u64>,
}

impl Numbers {
    pub fn again(&mut self) {
        self.next = 0;
        self.last = None;
        self.used = None;
    }
}

/// A plan that is running: what its steps share.
pub struct Run<'r> {
    /// Nothing for statements without tables.
    pub txn: Option<&'r mut Txn>,
    /// Collects the changes.
    pub writes: Option<Box<Batch>>,
    pub cx: Context<'r>,
    pub account: Arc<Account>,
    pub pool: &'r mut Pool,
    pub stop: Stop,
    pub counts: Counts,
    /// The rows that a `Tally` has seen, if there is one.
    pub passed: Option<u64>,
    pub numbers: &'r mut Numbers,
    /// How often a part of a recursive query may run.
    pub most_rounds: u64,
    /// What the step `Given` returns.
    pub(crate) given: Option<Chunk>,
    /// The rows of recursive queries.
    pub(crate) logs: Vec<Log>,
    /// The rows of queries that several steps read.
    pub(crate) shared: Vec<Option<Vec<Chunk>>>,
    /// What was measured, for EXPLAIN ANALYZE.
    pub measures: Vec<Measure>,
    /// Nothing if the statement has a single task, as the tasks of others have.
    pub crew: Option<Crew>,
    /// What this task does for a team.
    pub(crate) portion: Option<Portion>,
    pub(crate) built: Built,
    /// It has had a turn before.
    pub(crate) turned: bool,
}

impl<'r> Run<'r> {
    pub fn new(
        cx: Context<'r>,
        account: Arc<Account>,
        pool: &'r mut Pool,
        stop: Stop,
        numbers: &'r mut Numbers,
    ) -> Run<'r> {
        Run {
            txn: None,
            writes: None,
            cx,
            account,
            pool,
            stop,
            counts: Counts::default(),
            passed: None,
            numbers,
            most_rounds: 1000,
            given: None,
            logs: vec![],
            shared: vec![],
            measures: vec![],
            crew: None,
            portion: None,
            built: Built::default(),
            turned: false,
        }
    }

    pub fn txn(&mut self) -> Result<&mut Txn> {
        self.txn.as_deref_mut().ok_or(Error::Plan("no transaction"))
    }

    /// The transaction and the changes of the statement.
    pub fn changes(&mut self) -> Result<(&mut Txn, &mut Batch)> {
        let txn = self
            .txn
            .as_deref_mut()
            .ok_or(Error::Plan("no transaction"))?;
        if self.writes.is_none() {
            self.writes = Some(txn.batch());
        }
        let writes = self.writes.as_deref_mut();
        Ok((txn, writes.ok_or(Error::Plan("no changes"))?))
    }

    /// Is called once for each chunk. It looks whether somebody has stopped the statement, and
    /// from the second chunk on lets others run.
    pub async fn turn(&mut self) -> Result<()> {
        if self.stop.is_stopped() && !self.cx.cut {
            return Err(Error::Stopped);
        }
        self.pause().await?;
        if self.turned {
            during(Wait::Turn, tokio::task::yield_now()).await;
        }
        self.turned = true;
        Ok(())
    }

    /// Waits as long as functions have asked for.
    pub async fn pause(&mut self) -> Result<()> {
        let time = std::mem::take(&mut self.cx.pause);
        if time.is_zero() {
            return Ok(());
        }
        tokio::select! {
            _ = self.stop.stopped() => Err(Error::Stopped),
            _ = tokio::time::sleep(time) => Ok(()),
        }
    }
}
