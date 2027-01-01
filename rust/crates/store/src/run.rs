//! How statements of SQL run in transactions.
//!
//! A statement begins with the last definitions that the server knows. Whether they are right
//! arrives along with the first data that is read, and the statement begins again in the rare
//! case that they are not. It also begins again, at a newer version, if it meets rows that were
//! changed after the version of the transaction.
//!
//! ```text
//! let mut r = t.enter(level, kind).await?;
//! loop {
//!     let done = execute(&mut t, r.catalog()).await;
//!     if let Some(v) = t.leave(&mut r, done).await? {
//!         break v;
//!     }
//! }
//! ```

use crate::batch::Batch;
use crate::catalog;
use crate::database::TRIES;
use crate::ddl::Patience;
use crate::failure::{Failure, Result};
use crate::measures::{DEFINITION_CHANGED, ROW_CHANGED};
use crate::schemas::Catalog;
use crate::table::Table;
use crate::txn::{Mark, Txn};
use fundb_fdb as fdb;
use std::sync::Arc;

/// The isolation levels of SQL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    ReadUncommitted,
    ReadCommitted,
    #[default]
    RepeatableRead,
    /// As in MySQL: plain reads have to be locking ones that share their locks, which is up to
    /// whoever makes the plan.
    Serializable,
    /// The statement is a transaction of its own, which may read a snapshot at any level. It
    /// commits at the end.
    Alone,
}

/// What kind of statement it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kind {
    /// It changes rows or locks them.
    pub writes: bool,
    /// It needs the present definitions from the start, because it does something that cannot be
    /// taken back, such as taking numbers of AUTO_INCREMENT.
    pub exact: bool,
}

/// What a statement has done.
pub struct Done<T> {
    pub value: T,
    pub writes: Option<Box<Batch>>,
    /// It was to find rows and has found none, or it has read some that it does not lock, as in
    /// `LockMode::Optimistic`. Then it is worth a second look whether others have changed them
    /// since the transaction began. Ranges get that anyway if it is needed.
    pub doubtful: bool,
}

impl<T> Done<T> {
    pub fn new(value: T) -> Done<T> {
        Done {
            value,
            writes: None,
            doubtful: false,
        }
    }

    pub fn written(value: T, writes: Box<Batch>) -> Done<T> {
        Done {
            value,
            writes: Some(writes),
            doubtful: false,
        }
    }
}

/// A statement that is running.
pub struct Running {
    catalog: Arc<Catalog>,
    level: Level,
    kind: Kind,
    mark: Mark,
    /// The version was asked for after the statement began.
    new: bool,
    confirmed: bool,
    tries: usize,
}

impl Running {
    /// The definitions that it goes by. They can be others when it runs again.
    pub fn catalog(&self) -> &Arc<Catalog> {
        &self.catalog
    }
}

impl Txn {
    async fn definitions(&mut self, kind: Kind) -> Result<Arc<Catalog>> {
        if kind.exact {
            self.catalog().await
        } else {
            self.assumed_catalog().await
        }
    }

    /// Begins with a statement. Those of a transaction with several of them, see `several`, come
    /// one after the other. One that is alone needs a transaction that has just begun.
    pub async fn enter(&mut self, level: Level, kind: Kind) -> Result<Running> {
        self.repeatable = level == Level::RepeatableRead;
        let writes = kind.writes || level == Level::Serializable;
        let new = match level {
            Level::Alone => {
                self.ask().await?;
                true
            }
            _ if self.is_fresh() => {
                self.ask_anew().await?;
                true
            }
            Level::ReadUncommitted | Level::ReadCommitted => {
                self.read_newly().await?;
                true
            }
            // What a long transaction has read long ago is too old to commit. This fails if it
            // has changed.
            _ if writes && self.aged() => {
                self.refresh().await?;
                true
            }
            _ => false,
        };
        Ok(Running {
            catalog: self.definitions(kind).await?,
            level,
            kind,
            mark: self.mark(),
            new,
            confirmed: false,
            tries: 0,
        })
    }

    /// Ends a statement and returns what it has done, or nothing if it has to run again.
    ///
    /// After a failure that has a code of FoundationDB, or any of a statement that is alone, the
    /// transaction is over. After others it is as it was before the statement.
    pub async fn leave<T>(&mut self, r: &mut Running, done: Result<Done<T>>) -> Result<Option<T>> {
        let done = self.settle(r, done).await;
        if r.level != Level::Alone {
            return done;
        }
        let done = match done {
            Ok(None) => return Ok(None),
            Ok(Some(v)) => Ok(v),
            // The next try begins with the new one.
            Err(Failure::DefinitionChanged) => Err(crate::txn::conflict()),
            Err(e) => Err(e),
        };
        if let Err(e) = &done
            && e.code() == Some(fdb::Error::TOO_OLD)
            && (r.tries >= 2 || matches!(e, Failure::HistoryLost))
        {
            // A statement that is too slow for FoundationDB will not get faster.
            r.tries = TRIES - 1;
        }
        let v = self.finish(done, &mut r.tries).await?;
        if v.is_none() {
            r.catalog = self.definitions(r.kind).await?;
            r.mark = self.mark();
        }
        Ok(v)
    }

    /// Waits until a table can be used after the failure of a statement, if that is because its
    /// rows were converted or somebody has locked it.
    async fn await_table(&self, old: &Table, why: &Failure) -> Result<()> {
        let most = Some(self.settings.table_wait);
        let mut patience = Patience::new(most, self.settings.stop.clone());
        let me = self.lock_owner();
        let is_free = |t: &catalog::Table| match why {
            Failure::Locked(_, write) => !t.is_locked_for(me, *write),
            _ => t.rewrite.as_ref().is_none_or(|r| !r.closing),
        };
        loop {
            let c = self.db.catalog().await?;
            let now = c.table(&old.schema, &old.name);
            if now.is_none_or(|t| is_free(&t.def)) {
                return Ok(());
            }
            patience.wait().await?;
        }
    }

    async fn settle<T>(&mut self, r: &mut Running, done: Result<Done<T>>) -> Result<Option<T>> {
        let mut done = done;
        // Rows that have appeared since an earlier statement have no lock that would tell it.
        let late = self.statement.open && !r.new;
        let doubtful = match &done {
            Ok(_) if r.level == Level::Serializable => late && r.kind.writes,
            Ok(d) => d.doubtful && r.level == Level::RepeatableRead || late,
            Err(e) => e.on_data(),
        };
        if doubtful && r.level != Level::Alone && !r.confirmed {
            r.confirmed = true;
            if let Err(e) = self.confirm().await {
                done = Err(e);
            }
        }
        if done.is_ok()
            && let Err(e) = self.check_table_locks()
        {
            done = Err(e);
        }
        if let Err(why @ (Failure::Closing(t) | Failure::Locked(t, _))) = &done {
            self.rollback_to(r.mark).await?;
            self.await_table(t, why).await?;
            self.refresh().await?;
            (r.new, r.catalog) = (true, self.catalog().await?);
            return Ok(None);
        }
        if matches!(done, Err(Failure::Stale)) {
            self.rollback_to(r.mark).await?;
            self.refresh().await?;
            r.new = true;
            self.db.again(ROW_CHANGED);
            return Ok(None);
        }
        let now = self.catalog().await?;
        if !Arc::ptr_eq(&now, &r.catalog) {
            r.catalog = now;
            self.forget_reads();
            self.rollback_to(r.mark).await?;
            self.db.again(DEFINITION_CHANGED);
            return Ok(None);
        }
        self.check_snapshot().await?;
        self.keep_reads()?;
        let room = match &done {
            Ok(Done {
                writes: Some(w), ..
            }) => self.make_room(w.weight()).await,
            _ => Ok(()),
        };
        let failed = match room.and(done) {
            Ok(d) => match d.writes.map_or(Ok(()), |w| w.apply(self)) {
                Ok(()) => return Ok(Some(d.value)),
                Err(e) => e,
            },
            Err(e) => e,
        };
        if failed.code().is_none() {
            self.rollback_to(r.mark).await?;
        }
        Err(failed)
    }
}
