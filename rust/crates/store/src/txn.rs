//! Transactions.
//!
//! The life of a statement in one: it reads through `Txn::point` and `Txn::scan`, collects its
//! writes in a `Batch`, and ends with `Txn::keep_reads` and `Batch::apply`. `Txn::enter` and
//! `Txn::leave` do what belongs around that, see `run`.

use crate::Error;
use crate::compress::Packing;
use crate::counts::Tally;
use crate::database::{Database, TRIES};
use crate::failure::{Failure, Result};
use crate::isolation::Split;
use crate::locks::{Holder, LockMode, Stop, new_holder};
use crate::log::Log;
use crate::schemas::{Catalog, METADATA_VERSION, Stamp, stamp};
use crate::spans::Spans;
use crate::table::Table;
use crate::usage::{Meter, Use};
use fundb_fdb as fdb;
use fundb_fdb::waits::{Wait, during};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How a transaction behaves. It can be changed between statements.
#[derive(Clone, Debug)]
pub struct Settings {
    pub lock_mode: LockMode,
    /// How long it waits for a lock.
    pub lock_wait: Duration,
    /// How long it waits for a table, as `lock_wait_timeout` of MySQL tells.
    pub table_wait: Duration,
    /// Ends waits for locks.
    pub stop: Stop,
    /// Whose transaction it is, for `Locks::waits`.
    pub session: u64,
    /// The snapshot counts for writes too: rows that others have changed since then cannot be
    /// locked or changed.
    pub pinned: bool,
    /// It may last for longer than FoundationDB allows, if the instance has that option.
    pub long: bool,
    /// Who pays for what it does.
    pub payer: Option<Arc<Meter>>,
    /// It can be slowed down if it has used more than its payers have: nobody waits for it.
    pub patient: bool,
    /// Counts instead of what the instance has set.
    pub packing: Option<Arc<Packing>>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            lock_mode: LockMode::Local,
            lock_wait: Duration::from_secs(50),
            table_wait: Duration::from_secs(365 * 86_400),
            stop: Stop::default(),
            session: 0,
            pinned: false,
            long: false,
            payer: None,
            patient: false,
            packing: None,
        }
    }
}

/// What a transaction does, which others may want to charge for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// To FoundationDB, for reads.
    pub requests: u64,
    pub rows: u64,
    /// Bytes of keys and values.
    pub read: u64,
    /// Transactions that have written something, and how much.
    pub commits: u64,
    pub written: u64,
    /// How often and how long it waited for locks.
    pub waits: u64,
    pub waited: Duration,
    /// How long it waited for request units.
    pub throttled: Duration,
}

impl Work {
    fn to_pay(self) -> Use {
        Use {
            requests: self.requests,
            rows: self.rows,
            read: self.read,
            commits: self.commits,
            written: self.written,
            ..Use::default()
        }
    }
}

/// Something that only its owner uses, so that others can have references to what it is part of.
#[derive(Default)]
pub(crate) struct Alone<T>(Mutex<T>);

impl<T> Alone<T> {
    pub fn new(v: T) -> Alone<T> {
        Alone(Mutex::new(v))
    }

    /// Nobody ever has to wait here.
    pub fn get(&mut self) -> &mut T {
        self.0.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The metadata version of a transaction.
enum Metadata {
    /// It was not asked for yet.
    Unasked,
    Asked(Alone<fdb::Reply<Option<fdb::Value>>>),
    Known(Stamp),
}

/// A row that the transaction has written or removed.
pub(crate) struct Change {
    pub table: Arc<Table>,
    pub part: u32,
    /// The write of the key of the row in its chunk.
    pub write: u32,
    /// To the number of rows.
    pub added: i8,
}

/// What a statement has read so far.
#[derive(Default)]
pub(crate) struct Statement {
    pub spans: Spans,
    /// The tables whose definitions it depends on.
    pub using: Vec<Arc<Table>>,
    /// Rows that it has read to lock them.
    pub guards: Spans,
    /// Where it has looked for rows that it can leave out. It does not rely on that.
    pub looked: Spans,
    /// It has looked where rows can appear.
    pub open: bool,
}

impl Statement {
    pub fn clear(&mut self) {
        self.spans.clear();
        self.guards.clear();
        self.looked.clear();
        self.open = false;
    }
}

/// A point in a transaction to which it can go back.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    pub(crate) chunks: usize,
    pub(crate) written: usize,
    pub(crate) weight: usize,
}

/// A transaction of FoundationDB, or several in a row, with the definitions it goes by.
pub struct Txn {
    pub(crate) db: Database,
    /// The number of its connection.
    pub(crate) home: usize,
    pub(crate) tr: fdb::Transaction,
    /// `tr` belongs to another transaction, for which this one reads.
    lent: bool,
    metadata: Metadata,
    pub(crate) catalog: Option<Arc<Catalog>>,
    pub settings: Settings,
    pub work: Work,
    /// What of it is paid.
    pub(crate) paid: Use,
    pub(crate) holder: Holder,
    /// It has locks of other servers.
    pub(crate) shares: bool,
    /// How many rows were to be locked.
    pub(crate) locked: usize,
    /// The read version, 0 if it is not known yet.
    pub(crate) read_at: i64,
    started: Instant,
    /// How often it was started over, and whether `tr` does not know that because `refresh` has
    /// replaced it.
    again: u32,
    /// It began again because of a conflict the last time.
    pub(crate) conflicted: bool,
    pub(crate) replaced: bool,
    /// When `tr` began.
    pub(crate) begun: Instant,
    pub(crate) dirty: bool,
    /// Bytes of keys and values, and about what that is for the limit of FoundationDB.
    pub(crate) written: usize,
    pub(crate) weight: usize,

    pub(crate) statement: Statement,
    /// How many statements there were, to recognise reads of earlier ones.
    pub(crate) number: u64,
    /// What earlier statements rely on. The definitions of the tables must not change.
    pub(crate) used: Vec<Arc<Table>>,
    /// The following is complete only if the transaction can have several statements.
    pub(crate) keep: bool,
    pub(crate) reads: Spans,
    pub(crate) guarded: Spans,
    pub(crate) log: Log,
    /// For each chunk of the log.
    pub(crate) changes: Vec<Vec<Change>>,
    /// Bytes that these have taken, also those that are gone again.
    listed: usize,
    pub(crate) tallies: Vec<Tally>,

    /// Reads that are not locking stay with one version, as the level of the statement demands.
    pub(crate) repeatable: bool,
    /// There were reads that are not locking. They show the version of the first one.
    pub(crate) plain: bool,
    /// Where they go if the rest of the transaction has moved to a newer version.
    pub(crate) split: Option<Box<Split>>,
    /// Bytes that `Engine::noted` has of this transaction.
    noted: i64,
    /// Bytes that the batch of the statement has.
    pub(crate) batched: usize,
    /// What a batch had, to be used again.
    pub(crate) spare: Option<Box<crate::batch::Batch>>,
}

/// How long a transaction waits at most before it starts over, for the first time and later.
const SHORTEST_WAIT: Duration = Duration::from_millis(10);
const LONGEST_WAIT: Duration = Duration::from_secs(1);

/// The most bytes that a transaction can have, which FoundationDB decides.
pub(crate) const LARGEST: usize = 10_000_000;

impl Txn {
    /// Begins a transaction, whose version is asked for now.
    pub(crate) async fn begin(db: &Database) -> Result<Txn> {
        let home = db.pick();
        let mut t = Txn::of(db, home, db.0.handles[home].begin()?);
        t.ask().await?;
        Ok(t)
    }

    fn of(db: &Database, home: usize, tr: fdb::Transaction) -> Txn {
        let now = Instant::now();
        Txn {
            db: db.clone(),
            home,
            tr,
            lent: false,
            metadata: Metadata::Unasked,
            catalog: None,
            settings: Settings {
                session: db.1.as_ref().map_or(0, |r| r.session),
                ..Settings::default()
            },
            work: Work::default(),
            paid: Use::default(),
            holder: Holder::new(new_holder()),
            shares: false,
            locked: 0,
            read_at: 0,
            started: now,
            again: 0,
            conflicted: false,
            replaced: false,
            begun: now,
            dirty: false,
            written: 0,
            weight: 0,
            statement: Statement::default(),
            number: 0,
            used: vec![],
            keep: false,
            reads: Spans::default(),
            guarded: Spans::default(),
            log: Log::default(),
            changes: vec![],
            listed: 0,
            tallies: vec![],
            repeatable: false,
            plain: false,
            split: None,
            noted: 0,
            batched: 0,
            spare: None,
        }
    }

    /// Returns a transaction for `readers`. `lent` tells that `tr` belongs to this one.
    pub(crate) fn reader(&self, tr: fdb::Transaction, home: usize, at: i64, lent: bool) -> Txn {
        let mut r = Txn::of(&self.db, home, tr);
        r.settings = self.settings.clone();
        r.catalog = self.catalog.clone();
        (r.read_at, r.started, r.begun, r.lent) = (at, self.started, self.begun, lent);
        r
    }

    pub fn database(&self) -> &Database {
        &self.db
    }

    pub(crate) fn handle(&self) -> &fdb::Database {
        &self.db.0.handles[self.home]
    }

    /// Who pays: an account, and the tenant that the instance belongs to.
    fn payers(&self) -> impl Iterator<Item = &Arc<Meter>> {
        self.settings.payer.iter().chain(self.db.0.payer.get())
    }

    /// Has the payers pay for what was done since the last time, and for `more`.
    fn pay(&mut self, more: Use) {
        let all = self.work.to_pay();
        let mut u = all.since(&self.paid);
        self.paid = all;
        u.add(&more);
        self.payers().for_each(|m| m.add(&u));
    }

    /// Returns what was done since the last time. Its payers pay for `more` too.
    pub fn take_work(&mut self, more: Use) -> Work {
        let waited = self.work.throttled.as_micros() as u64 + more.waited;
        self.pay(Use { waited, ..more });
        self.paid = Use::default();
        std::mem::take(&mut self.work)
    }

    /// Lets a long statement wait if its payers have nothing left. That is only for one with
    /// enough time.
    pub(crate) async fn pace(&mut self) -> Result<()> {
        if self.payers().next().is_none() {
            return Ok(());
        }
        self.pay(Use::default());
        if !self.settings.patient || !self.lasts() {
            return Ok(());
        }
        let begin = Instant::now();
        let mut waited = false;
        for m in self.payers() {
            tokio::select! {
                biased;
                w = m.wait(false) => waited |= w,
                _ = self.settings.stop.stopped() => return Err(Failure::Interrupted),
            }
        }
        if waited {
            self.work.throttled += begin.elapsed();
        }
        Ok(())
    }

    /// The transaction of FoundationDB, for changes that have nothing to do with rows.
    pub(crate) fn writes(&mut self) -> &fdb::Transaction {
        self.dirty = true;
        &self.tr
    }

    /// Has the transaction behave like this from now on.
    pub fn behave(&mut self, settings: Settings) {
        self.holder.session = settings.session;
        self.settings = settings;
    }

    /// Ends the transaction, if it has not ended, and begins another one with the same settings.
    /// A session that does so needs less memory and time than with a new one each time. Its
    /// version is asked for when it is first used.
    pub async fn renew(&mut self) -> Result<()> {
        self.end();
        self.home = self.db.pick();
        self.tr = self.handle().begin()?;
        self.keep = false;
        self.again = 0;
        self.start();
        Ok(())
    }

    /// Forgets everything.
    fn start(&mut self) {
        self.forget();
        self.holder.session = self.settings.session;
        self.metadata = Metadata::Unasked;
        self.replaced = false;
        self.started = Instant::now();
    }

    /// Asks for what every transaction needs, unless that was done already. It may get a version
    /// that others get too. So this is only for one that has not read anything yet.
    pub(crate) async fn ask(&mut self) -> Result<()> {
        if !matches!(self.metadata, Metadata::Unasked) {
            return Ok(());
        }
        if self.read_at != 0 || !self.db.0.versions.crowded(&self.db) {
            self.ask_alone();
            return Ok(());
        }
        let version = self.db.0.versions.get(&self.db, self.home);
        let (version, metadata) = during(Wait::Version, version).await?;
        self.tr.set_read_version(version);
        self.read_at = version;
        self.ask_alone();
        self.metadata = Metadata::Known(metadata);
        Ok(())
    }

    /// Asks for the metadata version, which comes with the read version, unless that was done
    /// already. It is a snapshot read, so that changes of definitions do not disturb transactions
    /// on other tables, see `commit`.
    fn ask_alone(&mut self) {
        if !matches!(self.metadata, Metadata::Unasked) {
            return;
        }
        self.started = Instant::now();
        self.begun = self.started;
        if self.settings.long && !self.tr.is_kept() {
            self.lengthen();
        }
        self.ask_metadata();
    }

    /// Nothing was done in the transaction yet, except that its version may have been asked for.
    pub(crate) fn is_fresh(&self) -> bool {
        self.catalog.is_none() && !self.plain && self.reads.is_empty() && self.log.is_empty()
    }

    fn forget(&mut self) {
        self.catalog = None;
        (self.dirty, self.plain) = (false, false);
        (self.read_at, self.written, self.weight, self.locked) = (0, 0, 0, 0);
        self.forget_reads();
        self.number += 1;
        self.used.clear();
        self.reads.clear();
        self.guarded.clear();
        self.log.clear();
        self.changes.clear();
        self.listed = 0;
        self.tallies.clear();
        self.db.0.noted.fetch_sub(self.noted, Relaxed);
        self.noted = 0;
    }

    /// Has the metadata version read for another transaction of FoundationDB.
    pub(crate) fn ask_metadata(&mut self) {
        self.catalog = None;
        self.metadata = Metadata::Asked(Alone::new(self.tr.snapshot().get(METADATA_VERSION)));
    }

    /// Tells that the transaction will have more than one statement. This is to be called before
    /// the first one.
    pub fn several(&mut self) {
        self.keep = true;
        let asked = !matches!(self.metadata, Metadata::Unasked);
        if asked && self.settings.long && !self.tr.is_kept() {
            self.lengthen();
        }
    }

    /// Asks for the version of the first statement, no matter how long ago the transaction has
    /// begun: a statement has to see everything that was committed before it.
    pub(crate) async fn ask_anew(&mut self) -> Result<()> {
        if self.read_at != 0 || !matches!(self.metadata, Metadata::Unasked) {
            self.tr.cancel();
            self.tr = self.handle().begin()?;
            self.read_at = 0;
            self.metadata = Metadata::Unasked;
        }
        self.ask().await
    }

    /// Returns the definitions as of the read version.
    pub async fn catalog(&mut self) -> Result<Arc<Catalog>> {
        if let Some(c) = &self.catalog {
            return Ok(c.clone());
        }
        self.ask_alone();
        if let Metadata::Asked(r) = &mut self.metadata {
            self.metadata = Metadata::Known(stamp(r.get().await?.as_deref()));
        }
        let Metadata::Known(metadata) = self.metadata else {
            return Err(fdb::Error::Code(fdb::Error::CANCELLED).into());
        };
        let e = &self.db.0;
        let c = e.catalogs.get(&e.ks, &self.tr, metadata).await?;
        // After `refresh` it may be newer than what was used so far.
        let me = self.lock_owner();
        for t in &self.used {
            let now = c.table(&t.schema, &t.name);
            if !now.is_some_and(|now| Arc::ptr_eq(now, t) || now.def.is_as_before(&t.def, me)) {
                return Err(conflict());
            }
        }
        self.catalog = Some(c.clone());
        Ok(c)
    }

    /// Returns the last definitions that the server has seen, without waiting. What was done with
    /// them counts only if `catalog` returns the same ones afterwards.
    pub async fn assumed_catalog(&mut self) -> Result<Arc<Catalog>> {
        self.ask_alone();
        match (&self.catalog, self.db.cached_catalog()) {
            (None, Some(c)) => Ok(c),
            _ => self.catalog().await,
        }
    }

    pub(crate) async fn read_version(&mut self) -> Result<i64> {
        if self.read_at == 0 {
            self.read_at = during(Wait::Version, self.tr.read_version()).await?;
        }
        Ok(self.read_at)
    }

    /// The version that the transaction reads, for those who want to know how old it is.
    pub async fn version(&mut self) -> Result<i64> {
        self.read_version().await
    }

    /// Makes the present version that of all reads that are not locking.
    pub async fn fix_snapshot(&mut self) -> Result<()> {
        self.ask_alone();
        self.plain = true;
        self.read_version().await.map(|_| ())
    }

    /// Notes that the statement depends on the definition of a table.
    #[inline]
    pub(crate) fn depend_on(&mut self, t: &Arc<Table>) {
        let list = &mut self.statement.using;
        if !list.iter().any(|u| Arc::ptr_eq(u, t)) {
            list.push(t.clone());
        }
    }

    /// Writes a key that has nothing to do with rows.
    pub(crate) fn set(&mut self, key: &[u8], value: Option<&[u8]>) {
        let mut o = crate::log::Overlay::default();
        o.put(key, value);
        self.write(o.take(), vec![]);
    }

    /// Writes what a statement has collected.
    pub(crate) fn write(&mut self, chunk: crate::log::Chunk, changes: Vec<Change>) {
        for (key, value) in chunk.iter() {
            let size = value.map_or(0, <[u8]>::len);
            self.written += key.len() + size;
            self.weight += weigh(key.len(), size);
            match value {
                Some(v) => self.tr.set(key, v),
                None => self.tr.clear(key),
            }
        }
        self.dirty |= chunk.len() > 0;
        self.log.push(chunk, self.keep);
        self.listed += changes.capacity() * size_of::<Change>() + size_of::<Vec<Change>>();
        self.changes.push(changes);
    }

    /// Notes how much memory the transaction takes here, and fails if all together take too
    /// much.
    pub(crate) fn note_memory(&mut self) -> Result<()> {
        let now = self.batched
            + self.statement.spans.memory()
            + self.statement.guards.memory()
            + self.statement.looked.memory()
            + self.reads.memory()
            + self.guarded.memory()
            + self.listed
            + self.log.memory();
        let more = now as i64 - self.noted;
        if more == 0 {
            return Ok(());
        }
        self.noted += more;
        let all = self.db.0.noted.fetch_add(more, Relaxed) + more;
        if more > 0 && all > self.db.0.most_noted {
            return Err(Error::Memory.into());
        }
        Ok(())
    }

    /// Makes the changes permanent, if there are any. After a failure the transaction can only be
    /// tried again or given up.
    pub async fn commit(&mut self) -> Result<()> {
        let (mut version, mut rest) = (0, 0);
        if self.dirty {
            if self.aged() {
                self.refresh().await?;
            }
            self.catalog().await?;
            if self.written > LARGEST {
                return Err(Failure::TooLarge); // large transactions will begin here
            }
            // Whoever changes the definition of a table that was used wins.
            for t in &self.used {
                rest = rest.max(t.def.brake);
                let key = self.db.0.ks.table(&t.schema, &t.name);
                self.tr.add_read_conflict_key(&key)?;
            }
            self.add_tallies();
            // Here is the place for the binary log and for the history of snapshots.
            self.remember().await?;
            match during(Wait::Commit, self.tr.commit()).await {
                Err(e) if e.is(fdb::Error::TOO_LARGE) => return Err(Failure::TooLarge),
                r => r?,
            }
            self.work.commits += 1;
            self.work.written += self.written as u64;
            self.db.committed(self.written, self.started.elapsed());
            if self.has_locks() {
                version = self.tr.committed_version()?;
            }
        }
        self.unlock(version);
        self.close();
        self.forget();
        if rest > 0 {
            tokio::time::sleep(Duration::from_micros(rest)).await;
        }
        Ok(())
    }

    /// Gives the transaction up.
    pub fn rollback(&mut self) {
        self.end();
        self.forget();
    }

    /// Ends what FoundationDB's client has of it.
    fn close(&mut self) {
        self.split = None;
        if !self.lent {
            self.tr.cancel();
        }
    }

    fn end(&mut self) {
        self.close();
        self.unlock(0);
    }

    /// Waits as long as FoundationDB advises after a failure and starts the transaction over,
    /// from its first statement on. It keeps its locks, so that it is likely to succeed then. It
    /// fails with the failure itself if that is not worth it.
    pub async fn retry(&mut self, why: &Failure) -> Result<()> {
        let code = match why {
            Failure::Stale | Failure::Closing(_) => fdb::Error::NOT_COMMITTED,
            _ => match why.code() {
                // Nobody knows whether it was committed.
                Some(fdb::Error::COMMIT_UNKNOWN_RESULT) | None => return Err(why.clone()),
                Some(code) => code,
            },
        };
        if self.holder.victim {
            self.unlock(0);
        }
        self.split = None;
        // Else the first reads of the next try would be those of a past that ends.
        self.tr.keep_version(None);
        let pause = self.tr.on_error(&fdb::Error::Code(code));
        during(Wait::Retry, pause).await.map_err(|_| why.clone())?;
        self.db.again_after(why);
        if self.replaced {
            // It waits longer each time, as FoundationDB would have it.
            let most = LONGEST_WAIT.min(SHORTEST_WAIT * 2u32.pow(self.again.min(10)));
            let part = (crate::locks::random() % 1000) as u32;
            during(Wait::Retry, tokio::time::sleep(most * part / 1000)).await;
        }
        self.again += 1;
        self.conflicted = code == fdb::Error::NOT_COMMITTED;
        self.start();
        self.ask().await
    }

    /// Commits if `done` is good. It returns nothing if everything has to be done again, which it
    /// has waited for then. `tries` counts how often that was so.
    pub async fn finish<T>(&mut self, done: Result<T>, tries: &mut usize) -> Result<Option<T>> {
        let e = match done {
            Ok(v) => match self.commit().await {
                Ok(()) => {
                    self.pay(Use::default());
                    return Ok(Some(v));
                }
                Err(e) => e,
            },
            Err(e) => e,
        };
        *tries += 1;
        if *tries == TRIES {
            return Err(e);
        }
        self.retry(&e).await.map(|()| None)
    }

    /// Whether the transaction is well on its way to the limits of FoundationDB, which are 10 MB
    /// and 5 seconds.
    pub fn is_spent(&self) -> bool {
        self.written > 1 << 20 || self.started.elapsed() > Duration::from_secs(1)
    }

    /// Whether it has changed anything.
    pub fn has_changes(&self) -> bool {
        self.dirty
    }
}

impl Drop for Txn {
    fn drop(&mut self) {
        self.end();
        self.db.0.noted.fetch_sub(self.noted, Relaxed);
    }
}

/// The failure of a transaction that another one has overtaken.
pub(crate) fn conflict() -> Failure {
    fdb::Error::Code(fdb::Error::NOT_COMMITTED).into()
}

/// What a write counts for the limit of FoundationDB: each key is also in a conflict range, which
/// has it twice, and in the history.
pub(crate) fn weigh(key: usize, value: usize) -> usize {
    4 * key + value
}
