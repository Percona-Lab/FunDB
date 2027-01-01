//! What a transaction sees, and what has to stay as it is until it commits.
//!
//! Reads for changes rely on what they find. If a row turns out to be newer than the read
//! version, the transaction moves to a newer version, provided that what it relies on is
//! unchanged, and the statement runs again. Reads that are not locking stay with the version of
//! the first one, plus the changes of the transaction.

use crate::compress::Dictionaries;
use crate::failure::{Failure, Result};
use crate::index::IndexShape;
use crate::locks::{Hold, LockMode, Who, lock_name, new_holder};
use crate::row::{NoParts, PartsFrom, Projection, is_cut, join, parts_of};
use crate::savepoint::AHEAD;
use crate::schemas::Catalog;
use crate::spans::Spans;
use crate::table::{Part, Table};
use crate::txn::Txn;
use crate::value::Value;
use crate::{Arena, catalog};
use fundb_fdb as fdb;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// From how many locked rows on it is worth a look whether one has really changed: with very many
/// of them, sharing a slot of `Locks` with one that others change is no longer rare.
const MANY_LOCKS: usize = 1000;

/// Where reads that are not locking go after `Txn::refresh`.
pub(crate) struct Split {
    pub tr: fdb::Transaction,
    version: i64,
    /// The definitions of that time, if they are known already.
    catalog: Option<Arc<Catalog>>,
    /// Rows that the transaction has changed, but not in `tr` yet.
    behind: Vec<(Arc<Table>, u32, Vec<u8>)>,
}

impl Split {
    /// Notes that it has to get a row as the transaction has it.
    pub fn note_behind(&mut self, t: &Arc<Table>, part: u32, key: &[u8]) {
        self.behind.push((t.clone(), part, key.to_vec()));
    }
}

impl Drop for Split {
    fn drop(&mut self) {
        self.tr.cancel();
    }
}

impl Txn {
    /// Locks a key that the statement is about to read or has just read, or to insert. It fails
    /// with `Stale` if the key was changed after the read version.
    pub(crate) async fn lock_key(&mut self, key: &[u8], how: Hold, wait: bool) -> Result<()> {
        self.lock_keys(std::iter::once(key), how, wait).await
    }

    /// Does the same for several keys.
    pub(crate) async fn lock_keys<'k>(
        &mut self,
        keys: impl Iterator<Item = &'k [u8]> + Clone,
        how: Hold,
        wait: bool,
    ) -> Result<()> {
        if self.settings.lock_mode == LockMode::Optimistic {
            return Ok(());
        }
        let db = self.db.clone();
        if self.settings.lock_mode == LockMode::Pessimistic
            && let Some(shared) = db.0.shared_locks.get()
        {
            let names: Vec<u64> = keys.clone().map(lock_name).collect();
            let until = wait.then(|| Instant::now() + self.settings.lock_wait);
            self.shares = true;
            let who = Who {
                id: self.holder.id,
                session: self.holder.session,
            };
            let got = shared.acquire(who, &names, how, until, &self.settings.stop);
            let latest = got.await.inspect_err(|e| {
                self.holder.victim |= matches!(e, Failure::Deadlock);
            })?;
            self.locked += names.len();
            let mut version = latest.alone;
            if self.heeds_shared(how) {
                version = version.max(latest.shared);
            }
            return self.check_stale(version, keys, false).await;
        }
        let locks = &db.0.locks;
        for key in keys {
            let name = lock_name(key);
            let mut has_waited = false;
            if !locks.take(&mut self.holder, name, how) {
                if !wait {
                    return Err(Failure::NoWait);
                }
                let until = Instant::now() + self.settings.lock_wait;
                let waited = locks
                    .wait(&mut self.holder, key, name, how, until, &self.settings.stop)
                    .await?;
                self.work.waits += 1;
                self.work.waited += waited;
                has_waited = true;
            }
            self.locked += 1;
            let mut latest = locks.latest(name, Hold::Alone);
            if self.heeds_shared(how) {
                latest = latest.max(locks.latest(name, Hold::Shared));
            }
            if latest != 0 {
                let keys = std::iter::once(key);
                self.check_stale(latest, keys, has_waited).await?;
            }
        }
        Ok(())
    }

    /// Whether somebody who gets a lock must not miss what those have committed who shared it. They
    /// have not changed what is locked, so that matters only to plain reads that come later and do
    /// not have a version of their own.
    fn heeds_shared(&self, how: Hold) -> bool {
        self.repeatable && !self.plain && how == Hold::Alone
    }

    /// Fails with `Stale` if the last owner of a lock has committed at a version that is too new.
    /// What is locked can still be the same, but the owner may have changed other rows under the
    /// protection of the lock. That is ignored only with very many locks for which nobody is known
    /// to have waited.
    async fn check_stale<'k>(
        &mut self,
        latest: i64,
        keys: impl Iterator<Item = &'k [u8]>,
        has_waited: bool,
    ) -> Result<()> {
        let version = self.read_version().await?;
        if latest <= version {
            return Ok(());
        }
        if self.locked > MANY_LOCKS && !has_waited {
            let mut spans = Spans::default();
            keys.for_each(|k| spans.add_key(k, false));
            return stale_if_conflict(self.unchanged(&spans, version).await);
        }
        Err(Failure::Stale)
    }

    pub(crate) fn has_locks(&self) -> bool {
        self.shares || self.holder.has_locks()
    }

    /// Gives up all locks. `version` is that of the commit, or 0.
    pub(crate) fn unlock(&mut self, version: i64) {
        if self.holder.has_locks() {
            self.db.0.locks.release(&mut self.holder, version);
        }
        if self.shares
            && let Some(shared) = self.db.0.shared_locks.get()
        {
            shared.release(self.holder.id, version);
            // Others may learn of that later. They must not take the next transaction for this one,
            // or they see circles that are none.
            self.holder.id = new_holder();
        }
        (self.shares, self.holder.victim) = (false, false);
    }

    /// Notes a row that a statement has read to lock it: others that rely on it conflict with
    /// this transaction, if it commits anything, although it may not write the row.
    pub(crate) fn guard(&mut self, key: &[u8]) {
        if self.keep {
            self.statement.guards.add_key(key, false);
        }
    }

    /// Drops what the statement has read so far, because it will run again.
    pub fn forget_reads(&mut self) {
        self.number += 1;
        self.batched = 0;
        self.statement.using.clear();
        self.statement.clear();
    }

    /// Makes the transaction depend on what the statement has read. This ends the statement.
    pub fn keep_reads(&mut self) -> Result<()> {
        self.number += 1;
        self.batched = 0;
        for t in self.statement.using.drain(..) {
            if !self.used.iter().any(|u| Arc::ptr_eq(u, &t)) {
                self.used.push(t);
            }
        }
        self.statement.spans.conflict(&self.tr, false)?;
        for (key, ..) in self.statement.guards.iter() {
            self.tr.add_write_conflict_key(key)?;
        }
        if self.keep {
            self.reads.append(&mut self.statement.spans);
            self.guarded.append(&mut self.statement.guards);
            self.note_memory()?;
        }
        self.statement.clear();
        Ok(())
    }

    /// Returns another transaction of FoundationDB that sees a version, without what this one has
    /// written.
    pub(crate) fn aside(&self, version: i64) -> Result<fdb::Transaction> {
        self.aside_on(self.home, version)
    }

    /// Does that on the connection with this number.
    pub(crate) fn aside_on(&self, home: usize, version: i64) -> Result<fdb::Transaction> {
        let t = self.db.0.handles[home].begin()?;
        if version > 0 {
            t.set_read_version(version);
        }
        self.extend(&t);
        Ok(t)
    }

    /// Moves the transaction to a newer read version, provided that nothing it relies on has
    /// changed. Reads that are not locking keep the old snapshot.
    pub async fn refresh(&mut self) -> Result<()> {
        self.forget_reads();
        let mut at = 0;
        if !self.reads.is_empty() {
            // If they are unchanged, they are valid just before the version of that commit.
            // Other transactions can commit at the very same version, after the check, so going
            // on at that version would miss their writes.
            let version = self.read_version().await?;
            at = self.unchanged(&self.reads, version).await? - 1;
        }
        let tr = self.aside(at)?;
        if self.over {
            // The statement goes by the same definitions until `catalog` returns others.
            tr.set_over(self.tr.over());
        }
        let old = std::mem::replace(&mut self.tr, tr);
        if self.plain && self.split.is_none() {
            let version = match self.read_at {
                0 => old.read_version().await?,
                v => v,
            };
            self.split = Some(Box::new(Split {
                tr: old,
                version,
                catalog: self.catalog.take(),
                behind: vec![],
            }));
        } else {
            old.cancel();
        }
        (self.read_at, self.begun) = (at, Instant::now());
        self.replaced = true;
        self.ask_metadata();
        self.reads.conflict(&self.tr, true)?;
        for (key, ..) in self.guarded.iter() {
            self.tr.add_write_conflict_key(key)?;
        }
        for (key, value) in self.log.iter() {
            match value {
                Some(v) => self.tr.set(key, v),
                None => self.tr.clear(key),
            }
        }
        Ok(())
    }

    /// Moves the transaction to a newer read version for a new statement, as READ COMMITTED
    /// demands. It fails if what earlier statements have locked or relied on has changed.
    pub async fn read_newly(&mut self) -> Result<()> {
        let untouched = self.catalog.is_none() && self.read_at == 0 && !self.plain;
        if untouched && self.reads.is_empty() && self.log.is_empty() {
            return Ok(()); // nothing was read yet
        }
        self.plain = false;
        self.split = None;
        self.refresh().await
    }

    /// Fails with `RecordChanged` if the transaction is pinned to its snapshot and what the
    /// statement has read for writing is not what the snapshot shows. Without a `refresh` there is
    /// only one version, and the commit checks it.
    pub async fn check_snapshot(&mut self) -> Result<()> {
        let Some(s) = &self.split else { return Ok(()) };
        if !self.settings.pinned || self.statement.spans.is_empty() {
            return Ok(());
        }
        match self.unchanged(&self.statement.spans, s.version).await {
            Err(e) if e.is_conflict() => Err(match self.statement.using.first() {
                Some(t) => Failure::RecordChanged(t.clone()),
                None => e,
            }),
            r => r.map(|_| ()),
        }
    }

    /// Fails with `Stale` if what the statement has read for writing is not up to date any more.
    /// Rows that others have changed are mostly noticed when they are locked, but not that there
    /// are more or fewer of them.
    pub async fn confirm(&mut self) -> Result<()> {
        if self.statement.spans.is_empty() && self.statement.looked.is_empty() {
            return Ok(());
        }
        let version = self.read_version().await?;
        for spans in [&self.statement.spans, &self.statement.looked] {
            if !spans.is_empty() {
                stale_if_conflict(self.unchanged(spans, version).await)?;
            }
        }
        Ok(())
    }

    /// Fails if what the spans contain has changed since a version, and returns one as of which
    /// it has not. Long transactions can look at the history for that.
    async fn unchanged(&self, spans: &Spans, version: i64) -> Result<i64> {
        let at = self.unchanged_now(spans, version).await;
        let gone =
            |e: &Failure| matches!(e.code(), Some(fdb::Error::TOO_OLD | fdb::Error::TOO_LARGE));
        if self.lasts() && (at.as_ref().is_err_and(gone) || at.is_ok() && crate::long::early()) {
            return self.unchanged_since(spans, version).await;
        }
        at
    }

    /// Lets FoundationDB check it, by committing the spans without any write. The version is that
    /// of this commit.
    async fn unchanged_now(&self, spans: &Spans, version: i64) -> Result<i64> {
        let check = self.handle().begin()?;
        check.set_read_version(version);
        spans.conflict(&check, true)?;
        check.add_write_conflict_key(&self.db.0.ks.nothing())?;
        check.commit().await?;
        let at = check.committed_version()?;
        check.cancel();
        Ok(at)
    }

    /// Returns where to read ranges. Locking reads are snapshot reads for FoundationDB too,
    /// because `keep_reads` adds what they have covered.
    pub(crate) async fn view(&mut self, t: &Arc<Table>, locking: bool) -> Result<fdb::Snapshot> {
        if locking {
            return Ok(self.tr.snapshot());
        }
        self.plain = true;
        if self.split.is_none() {
            return Ok(self.tr.snapshot());
        }
        self.catch_up().await?;
        self.check_unaltered(t).await?;
        Ok(match &self.split {
            Some(s) => s.tr.snapshot(),
            None => self.tr.snapshot(),
        })
    }

    /// Fails if a table is not what it was when the snapshot began.
    async fn check_unaltered(&mut self, t: &Arc<Table>) -> Result<()> {
        let Some(s) = &mut self.split else {
            return Ok(());
        };
        if s.catalog.is_none() {
            let before = self.db.cached_catalog();
            let c = Catalog::load(&self.db.0.ks, &s.tr.snapshot(), before.as_deref()).await?;
            s.catalog = Some(Arc::new(c));
        }
        let old = s.catalog.as_ref().and_then(|c| c.table(&t.schema, &t.name));
        if old.is_some_and(|old| Arc::ptr_eq(old, t) || same_rows(&old.def, &t.def)) {
            Ok(())
        } else {
            Err(Failure::DefinitionChanged)
        }
    }

    /// Gives the snapshot the rows that the transaction has changed. It may hold other versions
    /// of them than those that the changes were based on, so their index entries are replaced as a
    /// whole.
    async fn catch_up(&mut self) -> Result<()> {
        let Some(split) = &mut self.split else {
            return Ok(());
        };
        let mut behind = std::mem::take(&mut split.behind);
        if behind.is_empty() {
            return Ok(());
        }
        behind.sort_by(|a, b| a.2.cmp(&b.2));
        behind.dedup_by(|a, b| a.2 == b.2);
        let snap = split.tr.clone();
        let original = self.aside(self.split.as_ref().map_or(0, |s| s.version))?;
        original.set_over(snap.over());
        let packing = self.db.cached_catalog().map(|c| c.packing.clone());
        let packing = packing.unwrap_or_default();
        let (now, first) = (snap.snapshot(), original.snapshot());
        let mut reads = VecDeque::new();
        for (i, (table, part, key)) in behind.iter().enumerate() {
            if reads.is_empty() {
                let some = behind[i..].iter().take(AHEAD);
                reads.extend(some.map(|(.., key)| now.get(key)));
            }
            let Some(old) = reads.pop_front() else { break };
            let part = &table.parts[*part as usize];
            let old = Stored::of(part, key, old.await?, |k| now.get(k)).await?;
            old.entries(part, key, &packing, |k, _| snap.clear(k))?;
            snap.clear(key);
            for i in 0..old.parts.len() {
                snap.clear(&part.part_key(key, i));
            }
        }
        // Only now, because one row can have got the value of another one in a unique index.
        for (table, part, key) in &behind {
            let part = &table.parts[*part as usize];
            let new = match self.log.get(key) {
                Some(v) => {
                    let part_of = |k: &[u8]| {
                        let v = self.log.get(k).flatten();
                        std::future::ready(Ok(v.map(|v| fdb::Value::from(v.to_vec()))))
                    };
                    let v = v.map(|v| fdb::Value::from(v.to_vec()));
                    Stored::of(part, key, v, part_of).await?
                }
                None => Stored::read(part, key, |k| first.get(k)).await?,
            };
            if let Some(v) = &new.value {
                snap.set(key, v);
            }
            for (i, p) in new.parts.iter().enumerate() {
                snap.set(&part.part_key(key, i), p);
            }
            new.entries(part, key, &packing, |k, v| snap.set(k, v))?;
        }
        original.cancel();
        Ok(())
    }
}

fn stale_if_conflict(r: Result<i64>) -> Result<()> {
    match r {
        Err(e) if e.is_conflict() => Err(Failure::Stale),
        r => r.map(|_| ()),
    }
}

/// Whether two definitions are the same for those who read the table.
fn same_rows(a: &catalog::Table, b: &catalog::Table) -> bool {
    a == b
        || a.id == b.id
            && a.columns == b.columns
            && a.primary_key == b.primary_key
            && a.indexes == b.indexes
            && a.fulltext == b.fulltext
            && a.partitioning == b.partitioning
            && a.versioning == b.versioning
            && a.layouts == b.layouts
}

/// A row with its parts as they are stored.
#[derive(Default)]
struct Stored {
    value: Option<fdb::Value>,
    parts: Vec<fdb::Value>,
}

impl Stored {
    async fn read<F>(part: &Part, key: &[u8], get: impl Fn(&[u8]) -> F) -> Result<Stored>
    where
        F: Future<Output = fdb::Result<Option<fdb::Value>>>,
    {
        let value = get(key).await?;
        Self::of(part, key, value, get).await
    }

    async fn of<F>(
        part: &Part,
        key: &[u8],
        value: Option<fdb::Value>,
        get: impl Fn(&[u8]) -> F,
    ) -> Result<Stored>
    where
        F: Future<Output = fdb::Result<Option<fdb::Value>>>,
    {
        let n = value.as_deref().map_or(Ok(0), parts_of)?;
        let mut parts = Vec::with_capacity(n);
        for i in 0..n {
            let p = get(&part.part_key(key, i)).await?;
            parts.push(p.ok_or(crate::Error::Missing)?);
        }
        Ok(Stored { value, parts })
    }

    /// Calls `each` for the entries of the row in all indexes.
    fn entries(
        &self,
        part: &Part,
        key: &[u8],
        packing: &Arc<Dictionaries>,
        mut each: impl FnMut(&[u8], &[u8]),
    ) -> Result<()> {
        let Some(value) = self.value.as_deref() else {
            return Ok(());
        };
        if part.indexes.is_empty() {
            return Ok(());
        }
        let arena = Arena::new(usize::MAX);
        let parts: Vec<&[u8]> = self.parts.iter().map(|p| &p[..]).collect();
        let every: Vec<usize> = (0..part.shape.columns.len()).collect();
        let p = Projection::new(&part.shape, part.rows.len(), &every, packing);
        let mut row = vec![Value::NULL; every.len()];
        decode(&p, key, value, &parts, &arena, &mut row)?;
        let (mut k, mut v) = (vec![], vec![]);
        for ix in &part.indexes {
            let shape: &IndexShape = &ix.shape;
            shape.encode(&part.shape, &ix.prefix, &row, &mut k, &mut v);
            each(&k, &v);
        }
        Ok(())
    }
}

/// Reads a row of which all parts are there.
pub(crate) fn decode<'a>(
    p: &'a Projection,
    key: &'a [u8],
    value: &'a [u8],
    parts: &[&'a [u8]],
    arena: &'a Arena,
    out: &mut [Value<'a>],
) -> Result<(), crate::Error> {
    if is_cut(value) {
        p.read(key, join(value, parts, arena)?, &NoParts, arena, out)?;
    } else {
        let parts = PartsFrom {
            first: 0,
            list: parts,
        };
        p.read(key, value, &parts, arena, out)?;
    }
    Ok(())
}
