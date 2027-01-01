//! Transactions with more changes than FoundationDB accepts at once, which are 10 MB.
//!
//! As an option of the instance, they commit in steps:
//!
//! ```text
//! (ks, "u", "p")             those under way, part of the catalog
//! (ks, "u", "d", id) + key   what the transaction writes to a key, see `fdb::Over`
//! (ks, "u", "b", id)         there as long as it may go on
//! (ks, "u", "s", id)         sign of life
//! (ks, "u", "f", table)      version of the last one that changed the table
//! ```
//!
//!  1. All changes are stored aside, where nobody looks.
//!  2. The history, see `long.rs`, tells whether others have changed what the transaction relies
//!     on. That is repeated for what has happened in the meantime until it goes fast.
//!  3. An entry in the catalog has those wait who are about to commit to the same tables, while
//!     the history is checked for the last time.
//!  4. One small transaction changes the entry so that everybody sees what is stored aside
//!     instead of the old values: this is the commit.
//!  5. In the background the changes move to where they belong. Whoever writes a key that has not
//!     moved yet removes what is stored aside for it.
//!
//! If the server ends before 4, nothing has happened, and otherwise another one goes on with 5,
//! see `house.rs`.

use crate::catalog::{Pending, PendingTable, encode};
use crate::database::Database;
use crate::ddl::{Ddl, Patience, Requester};
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace, place_of};
use crate::locks::{Stop, random};
use crate::log::{Overlay, Written};
use crate::pace;
use crate::pieces::{
    FULL, PIECE, PIECES, Pieces, Progress, next_key, persist, persist_change, sign,
};
use crate::schemas::{Catalog, Stamp, stamp};
use crate::table::Table;
use crate::txn::{Txn, conflict, largest};
use fundb_fdb as fdb;
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

/// The transactions that store changes aside have that many bytes at first and at least. Larger
/// ones cost less, but a cluster that is busy gets small ones.
const FIRST: usize = 256 << 10;
const LEAST: usize = 64 << 10;
const USUAL: Duration = Duration::from_millis(250);

/// How many of them are under way at the same time.
const AHEAD: usize = 8;

/// After a check of the history that is that fast, others can wait for another one.
const FAST: Duration = Duration::from_millis(20);

/// How often a server gives a sign of life.
const SIGNS: Duration = Duration::from_secs(1);

/// What a server has done with large transactions.
#[derive(Default)]
pub(crate) struct Counters {
    commits: AtomicU64,
    failed: AtomicU64,
    bytes: AtomicU64,
    /// Where they end as if the server had failed, for tests.
    fault: Mutex<Option<Fault>>,
}

struct Fault {
    at: String,
    /// How often they get past that place before.
    after: usize,
    reached: bool,
}

impl Counters {
    fn fault(&self) -> MutexGuard<'_, Option<Fault>> {
        self.fault.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What there is to know about large transactions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LargeState {
    /// How many this server has committed, how many have failed, and the bytes of the former.
    pub commits: u64,
    pub failed: u64,
    pub bytes: u64,
    /// How many there are in the instance, and the bytes that they had at the beginning.
    pub moving: usize,
    pub moving_bytes: u64,
}

impl Keyspace {
    pub(crate) fn pending(&self) -> Vec<u8> {
        key!(self, "u", "p")
    }

    fn staged(&self, id: i64) -> Vec<u8> {
        key!(self, "u", "d", id)
    }

    fn may_go_on(&self, id: i64) -> Vec<u8> {
        key!(self, "u", "b", id)
    }

    pub(crate) fn signs_of_large(&self) -> Vec<u8> {
        key!(self, "u", "s")
    }

    fn sign_of_large(&self, id: i64) -> Vec<u8> {
        key!(self, "u", "s", id)
    }

    pub(crate) fn flipped(&self, table: i64) -> Vec<u8> {
        key!(self, "u", "f", table)
    }
}

/// Whether a key without the prefix of its keyspace is one of large transactions.
pub(crate) fn of_large(suffix: &[u8]) -> bool {
    suffix.starts_with(&[2, b'u', 0])
}

/// The part of a table to which a key belongs, if it is that of a row or of an index.
pub(crate) fn of_rows(suffix: &[u8]) -> Option<i64> {
    let p = place_of(suffix)?;
    matches!(p.kind, b'r' | b'b' | b'i').then_some(p.table)
}

impl Pending {
    /// What everybody sees of it after the commit.
    pub(crate) fn over(&self, ks: &Keyspace) -> Arc<fdb::Over> {
        let written = self.tables.iter().filter(|t| t.written).map(|t| t.id);
        let written: BTreeSet<i64> = written.collect();
        let covers = move |suffix: &[u8]| of_rows(suffix).is_some_and(|t| written.contains(&t));
        let (base, prefix) = (ks.prefix().to_vec(), ks.staged(self.id));
        Arc::new(fdb::Over::new(base, prefix, covers))
    }
}

impl Catalog {
    /// The large transaction that a table has.
    pub(crate) fn pending_on(&self, table: i64) -> Option<&Pending> {
        let of = |p: &&Pending| p.tables.iter().any(|t| t.id == table);
        self.pending.iter().find(of)
    }

    fn pending_at(&self, id: i64) -> Option<usize> {
        self.pending.iter().position(|p| p.id == id)
    }

    /// The list of them without one.
    fn pending_without(&self, at: usize) -> Result<Option<Vec<u8>>> {
        let mut list = self.pending.to_vec();
        list.remove(at);
        Ok(match list.is_empty() {
            true => None,
            false => Some(encode(&list)?),
        })
    }
}

/// Work on a large transaction.
struct Work {
    db: Database,
    id: i64,
    stop: Stop,
}

impl Work {
    fn new(db: &Database, id: i64) -> Work {
        Work {
            db: Database(db.0.clone(), None),
            id,
            stop: Stop::default(),
        }
    }

    fn wanted(&self) -> Result<()> {
        match self.stop.is_stopped() {
            true => Err(Failure::Interrupted),
            false => Ok(()),
        }
    }

    fn ks(&self) -> &Keyspace {
        &self.db.0.ks
    }

    /// Fails if another server has taken this one for gone.
    async fn check(&self, t: &Txn) -> Result<()> {
        match t.tr.get(&self.ks().may_go_on(self.id)).await? {
            Some(_) => Ok(()),
            None => Err(Failure::TableChanged),
        }
    }

    fn fault(&self, at: &str) -> Result<()> {
        let mut fault = self.db.0.large.fault();
        match fault.as_mut().filter(|f| f.at == at) {
            Some(f) if f.after > 0 => f.after -= 1,
            Some(f) => {
                f.reached = true;
                return Err(Failure::Interrupted);
            }
            None => {}
        }
        Ok(())
    }

    fn fails(&self) -> bool {
        self.db.0.large.fault().is_some()
    }

    /// Stores changes aside, and returns how many bytes that were in a second.
    async fn stage(self: &Arc<Self>, rows: &[Written<'_>]) -> Result<f64> {
        persist!(self, t, {
            t.set(&self.ks().may_go_on(self.id), Some(&[1]));
            t.set(&self.ks().sign_of_large(self.id), Some(&sign(&[])));
            Ok(())
        })?;
        let (prefix, base) = (self.ks().staged(self.id), self.ks().prefix().len());
        let (begin, mut tasks, mut all) = (Instant::now(), JoinSet::new(), 0);
        let (mut size, mut rest) = (FIRST, rows.iter().peekable());
        loop {
            while tasks.len() < AHEAD && rest.peek().is_some() {
                let (mut some, mut n) = (Overlay::default(), 0);
                while n < size
                    && let Some((key, value)) = rest.next()
                {
                    let key = [&prefix[..], &key[base..]].concat();
                    let value = fdb::old_value(*value);
                    n += key.len() + value.len() + 100;
                    some.put(&key, Some(&value));
                }
                all += n;
                let work = self.clone();
                tasks.spawn(async move {
                    let begin = Instant::now();
                    persist!(work, t, {
                        work.check(t).await?;
                        for (key, value) in some.chunk.iter() {
                            t.tr.set_quietly(key, value.unwrap_or_default());
                        }
                        t.dirty = true;
                        Ok(())
                    })?;
                    Ok::<_, Failure>(begin.elapsed())
                });
            }
            let Some(done) = tasks.join_next().await else {
                return Ok(all as f64 / begin.elapsed().as_secs_f64());
            };
            let took = done.map_err(|_| Failure::Interrupted)??;
            if took < USUAL / 2 {
                size = (size * 5 / 4).min(largest() / 5);
            } else if took > USUAL {
                size = (size / 2).max(LEAST);
            }
        }
    }

    /// Removes what there is of a transaction that has not committed.
    async fn give_up(&self) -> Result<()> {
        persist_change!(self, d, {
            let c = d.catalog().clone();
            if let Some(at) = c.pending_at(self.id) {
                if c.pending[at].open {
                    return Ok(());
                }
                d.rely_on(&self.ks().pending())?;
                d.put(&self.ks().pending(), c.pending_without(at)?.as_deref())?;
            }
            self.forget(d);
            Ok(())
        })
    }

    fn forget(&self, d: &mut Ddl) {
        let ks = self.ks();
        d.txn().set(&ks.may_go_on(self.id), None);
        d.txn().set(&ks.sign_of_large(self.id), None);
        d.clear_range(&KeyRange::below(&ks.staged(self.id)));
    }

    /// Ends one whose changes have all been moved.
    async fn close(&self) -> Result<()> {
        persist_change!(self, d, {
            let c = d.catalog().clone();
            let Some(at) = c.pending_at(self.id) else {
                return Ok(());
            };
            // There are never more than at the beginning.
            let left = KeyRange::below(&self.ks().staged(self.id));
            let view = d.txn().tr.snapshot();
            let mut left = view.get_range(&left.begin, &left.end, fdb::RangeOptions::first(1));
            if left.next().await?.is_some() {
                return Err(Failure::Interrupted);
            }
            self.forget(d);
            d.rely_on(&self.ks().pending())?;
            d.put(&self.ks().pending(), c.pending_without(at)?.as_deref())
        })
    }
}

/// Gives signs of life until it is dropped.
fn live(db: &Database, id: i64) -> JoinSet<()> {
    let (work, mut task) = (Work::new(db, id), JoinSet::new());
    task.spawn(async move {
        loop {
            tokio::time::sleep(SIGNS).await;
            let ks = work.ks();
            let _: Result<()> = crate::update!(work.db, t, {
                if t.tr.get(&ks.may_go_on(id)).await?.is_some() {
                    t.set(&ks.sign_of_large(id), Some(&sign(&[])));
                }
                Ok(())
            });
        }
    });
    task
}

/// What happens rarely is apart, and commits use it that are themselves part of it.
pub(crate) type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// What a transaction writes.
struct Writes<'a> {
    /// Rows and entries of indexes, ordered by key.
    rows: Vec<Written<'a>>,
    /// Everything else, for the transaction that commits.
    direct: Vec<Written<'a>>,
    entry: Pending,
}

fn size_of(list: &[Written]) -> usize {
    let sizes = list.iter().map(|(k, v)| k.len() + v.map_or(0, <[u8]>::len));
    sizes.sum()
}

impl Txn {
    /// How many bytes a transaction may write, 0 if that is up to FoundationDB.
    fn most_large(&self) -> i64 {
        let c = self.catalog.clone().or_else(|| self.db.cached_catalog());
        match c.as_ref().map(|c| &c.long) {
            Some(l) if l.on && l.large && self.lasts() => match l.max_large {
                0 => i64::MAX,
                most => most,
            },
            _ => 0,
        }
    }

    /// Whether it is certain that it is too large for FoundationDB, or nearly so, and there is
    /// another way. The history gets the old values too, and nobody knows how long they are.
    pub(crate) fn is_large(&self) -> bool {
        self.tr.is_detached() || self.weight > largest() / 3 * 2 && self.most_large() > 0
    }

    /// Fails if the transaction is larger than it may be with so many bytes more.
    pub(crate) fn check_size(&self, more: usize) -> Result<()> {
        let size = self.written + more;
        let most = self.most_large();
        match size > largest() && size as i64 > most {
            true if most > 0 => Err(Failure::OverLimit),
            true => Err(Failure::TooLarge),
            false => Ok(()),
        }
    }

    /// Prepares for so many bytes more. If that is too much for FoundationDB, its client does not
    /// have to know the changes, for which it would need several times their size.
    pub(crate) async fn make_room(&mut self, more: usize) -> Result<()> {
        if self.weight + more > largest() && !self.tr.is_detached() && self.most_large() > 0 {
            self.tr.detach().await?;
        }
        Ok(())
    }

    /// Has the transaction read as the catalog tells.
    #[inline]
    pub(crate) fn look_over(&mut self, c: &Catalog) {
        if c.over.is_empty() && !self.over {
            return;
        }
        self.over = !c.over.is_empty();
        self.tr.set_over(c.over.clone());
        for (key, _) in self.log.iter() {
            self.tr.wipe(key); // after `refresh`
        }
    }

    /// The large transaction that is about to commit to a table that this one has used.
    #[inline]
    pub(crate) fn large_before(&self, c: &Catalog) -> Option<i64> {
        if c.pending.is_empty() {
            return None;
        }
        let closing = |t: &Arc<Table>| c.pending_on(t.def.id).filter(|p| !p.open);
        self.used.iter().find_map(closing).map(|p| p.id)
    }

    /// Waits for it, and fails then: it is likely to have changed what this one relies on.
    pub(crate) fn await_large(&self, id: i64) -> Later<'_, Infallible> {
        let most = Some(self.settings.table_wait);
        let mut patience = Patience::new(most, self.settings.stop.clone());
        Box::pin(async move {
            loop {
                patience.wait().await?;
                let c = self.db.catalog().await?;
                if c.pending_at(id).is_none_or(|i| c.pending[i].open) {
                    return Err(conflict());
                }
            }
        })
    }

    /// Commits in steps, and returns a version that is not before that of the commit.
    pub(crate) fn commit_large(&mut self) -> Later<'_, i64> {
        Box::pin(self.commit_it_large())
    }

    async fn commit_it_large(&mut self) -> Result<i64> {
        self.catalog().await?;
        if self.most_large() == 0 {
            return Err(Failure::TooLarge);
        }
        self.check_size(0)?;
        let version = self.read_version().await?;
        let mut work = Work::new(&self.db, (random() >> 2) as i64 + 1);
        work.stop = self.settings.stop.clone();
        let id = work.id;
        let done = self.commit_in_steps(work, version).await;
        let n = &self.db.0.large;
        if done.is_ok() {
            n.commits.fetch_add(1, Relaxed);
            n.bytes.fetch_add(self.written as u64, Relaxed);
            return done;
        }
        n.failed.fetch_add(1, Relaxed);
        let work = Work::new(&self.db, id);
        if !work.fails() {
            // If this fails, other servers do it.
            tokio::spawn(async move { work.give_up().await });
        }
        match done {
            Err(Failure::TableChanged) => Err(conflict()),
            done => done,
        }
    }

    async fn commit_in_steps(&self, work: Work, mut version: i64) -> Result<i64> {
        let mut w = self.writes(work.id)?;
        let work = Arc::new(work);
        let alive = live(&self.db, work.id);
        w.entry.speed = work.stage(&w.rows).await?;
        w.rows = vec![];
        work.fault("staged")?;
        // Each check has less to look at, as long as that is faster than others write.
        let mut last = Duration::MAX;
        loop {
            let begin = Instant::now();
            version = self.unchanged_since(&self.reads, version).await? - 1;
            let took = begin.elapsed();
            if took < FAST || took > last.mul_f64(0.7) {
                break;
            }
            last = took;
        }
        self.mark_tables(&work, &w.entry).await?;
        work.fault("marked")?;
        self.unchanged_since(&self.reads, version).await?;
        self.open(&work, &w).await?;
        let (db, id) = (work.db.clone(), work.id);
        let now = crate::update!(db, t, t.read_version().await)?;
        if work.fault("open").is_ok() {
            tokio::spawn(async move {
                let _alive = alive;
                // If this fails, a server will try again.
                let _ = db.move_large(id, false).await;
            });
        }
        Ok(now)
    }

    /// Sorts what the transaction has written.
    fn writes(&self, id: i64) -> Result<Writes<'_>> {
        let base = self.db.0.ks.prefix().len();
        let parts = self.used.iter().flat_map(|t| t.parts.iter());
        let mut parts: BTreeMap<i64, bool> = parts.map(|p| (p.id, false)).collect();
        // It has to wait for the end of a rewrite, and then the definition is another one.
        let new = (self.used.iter()).filter_map(|t| t.def.rewrite.as_ref());
        let marks: Vec<_> = new.map(|r| key!(self.db.0.ks, "w", r.id)).collect();
        let (mut rows, mut direct) = (vec![], vec![]);
        for w in self.log.latest() {
            match of_rows(&w.0[base..]).and_then(|t| parts.get_mut(&t)) {
                Some(written) => {
                    *written = true;
                    rows.push(w);
                }
                None if marks.iter().any(|m| w.0.starts_with(m)) => {}
                None => direct.push(w),
            }
        }
        if size_of(&direct) > largest() / 4 {
            return Err(Failure::TooLarge);
        }
        for (key, ..) in self.guarded.iter() {
            // Those who have read a row conflict with whoever has locked it.
            if let Some(written) = of_rows(&key[base..]).and_then(|t| parts.get_mut(&t)) {
                *written = true;
            }
        }
        let mut tables = vec![];
        for t in &self.used {
            let of = |id| PendingTable {
                id,
                schema: t.schema.clone(),
                name: t.name.clone(),
                written: parts.get(&id) == Some(&true),
            };
            tables.push(of(t.def.id));
            let others = t.parts.iter().filter(|p| p.id != t.def.id);
            tables.extend(others.map(|p| of(p.id)).filter(|t| t.written));
        }
        rows.sort_unstable_by_key(|w| w.0);
        let entry = Pending {
            id,
            open: false,
            bytes: size_of(&rows) as i64,
            speed: 0.0,
            tables,
        };
        Ok(Writes {
            rows,
            direct,
            entry,
        })
    }

    /// Has those wait who are about to commit something to the tables.
    async fn mark_tables(&self, work: &Work, entry: &Pending) -> Result<()> {
        let me = self.lock_owner();
        let job = Work {
            db: self.db.for_session(Requester {
                session: self.settings.session,
                patience: self.settings.table_wait,
                stop: self.settings.stop.clone(),
            }),
            id: work.id,
            stop: work.stop.clone(),
        };
        persist_change!(job, d, {
            let c = d.catalog().clone();
            if c.pending_at(work.id).is_some() {
                return Ok(()); // it was done
            }
            work.check(d.txn()).await?;
            for t in &self.used {
                let name = (&t.schema[..], &t.name[..]);
                let now = match d.any_table(name) {
                    Err(Failure::NoTable) => return Err(Failure::TableChanged),
                    now => now?,
                };
                if !Arc::ptr_eq(&now, t) && !now.def.is_as_before(&t.def, me) {
                    return Err(Failure::TableChanged);
                }
                if let Some(p) = c.pending_on(now.def.id) {
                    return Err(Failure::LargeBusy(p.id));
                }
                if now.def.rewrite.is_some() {
                    return Err(Failure::TableBusy);
                }
                // Those who do not know of the entry cannot commit any more.
                let key = d.keyspace().table(name.0, name.1);
                d.put(&key, Some(&encode(&*now.def)?))?;
            }
            let mut list = c.pending.to_vec();
            list.push(entry.clone());
            d.rely_on(&work.ks().pending())?;
            d.put(&work.ks().pending(), Some(&encode(&list)?))
        })
    }

    /// Commits.
    async fn open(&self, work: &Work, w: &Writes<'_>) -> Result<()> {
        persist_change!(work, d, {
            let c = d.catalog().clone();
            let at = c.pending_at(work.id).ok_or(Failure::TableChanged)?;
            if c.pending[at].open {
                return Ok(()); // it was done
            }
            work.check(d.txn()).await?;
            let ks = work.ks();
            for t in w.entry.tables.iter().filter(|t| t.written) {
                for prefix in [ks.rows(t.id), ks.parts(t.id), ks.indexes(t.id)] {
                    let r = KeyRange::below(&prefix);
                    d.txn().tr.add_write_conflict_range(&r.begin, &r.end)?;
                }
                d.set_stamp(&ks.flipped(t.id));
            }
            d.txn().tallies.clone_from(&self.tallies);
            for (key, value) in &w.direct {
                d.txn().set(key, *value);
            }
            let mut list = c.pending.to_vec();
            list[at].open = true;
            d.rely_on(&ks.pending())?;
            d.put(&ks.pending(), Some(&encode(&list)?))
        })
    }
}

/// Moves the changes of a large transaction to where they belong. Several servers may do that at
/// the same time, and everybody may read and write in the meantime.
struct Mover {
    work: Work,
    /// The version of its commit.
    version: Stamp,
    pieces: Pieces,
}

impl pace::Steps for Mover {
    async fn step(&self) -> Result<Option<usize>> {
        let Some((mut piece, _)) = self.pieces.take() else {
            return Ok(None);
        };
        self.work.fault("moving")?;
        let (begin, mut tries) = (Instant::now(), 0);
        let done = persist!(self.work, t, {
            tries += 1;
            if tries > 1 {
                self.pieces.failed(&mut piece, t.conflicted);
            }
            let Some((_, range)) = piece.ranges.first() else {
                return Ok(Progress::default());
            };
            self.some(t, range, piece.limit).await
        })?;
        let bytes = done.bytes;
        self.pieces.done(piece, done, begin.elapsed());
        Ok(Some(bytes))
    }
}

impl Mover {
    /// Moves some changes from the beginning of a range on.
    async fn some(&self, t: &mut Txn, r: &KeyRange, limit: usize) -> Result<Progress> {
        let mut done = Progress::default();
        let (ks, c) = (self.work.ks(), t.catalog().await?);
        t.tr.add_read_conflict_key(&ks.pending())?;
        if c.pending_at(self.work.id).is_none() {
            return Ok(done); // others have done it
        }
        t.tr.set_over(Arc::default());
        let (base, prefix) = (ks.prefix(), ks.staged(self.work.id).len());
        let view = t.tr.snapshot().once();
        let some = view.get_range(&r.begin, &r.end, fdb::RangeOptions::first(limit));
        let some = some.collect().await?;
        let at = self.version.first_chunk();
        let past = ks.past(fdb::past_part(at.map_or(0, |v| i64::from_be_bytes(*v))));
        let mut moved = vec![];
        for kv in some.iter() {
            let key = [base, &kv.key[prefix..]].concat();
            let old = c.long.on.then(|| view.get(&key));
            done.bytes += kv.key.len() + kv.value.len();
            moved.push((key, kv, old));
            if done.bytes > FULL / 3 || moved.len() == limit {
                done.next = Some((0, next_key(kv.key)));
                break;
            }
        }
        for (key, kv, old) in moved {
            if let Some(old) = old {
                // The old value has not counted any more since the commit.
                let old = fdb::old_value(old.await?.as_deref());
                let at = fdb::past_key_at(&past, &key[base.len()..], &self.version);
                done.weight += at.len() + old.len();
                t.tr.set_quietly(&at, &old);
            }
            match fdb::from_old_value(kv.value) {
                Some(v) => t.tr.set_quietly(&key, v),
                None => t.tr.clear_quietly(&key),
            }
            // Whoever writes the key meanwhile removes what is stored aside, and wins. This is a
            // conflict for those who still see it there, as `remember` needs that.
            t.tr.add_read_conflict_key(kv.key)?;
            t.tr.clear(kv.key);
            done.weight += 6 * kv.key.len() + kv.value.len();
            done.rows += 1;
            t.dirty = true;
        }
        t.written += done.weight;
        Ok(done)
    }
}

impl Database {
    /// Moves the changes of a large transaction, and returns when all of them have moved. If it
    /// is not `urgent`, others hardly notice. It does nothing if it has not committed.
    pub(crate) async fn move_large(&self, id: i64, urgent: bool) -> Result<()> {
        let work = Work::new(self, id);
        let all = KeyRange::below(&work.ks().staged(id));
        let found = persist!(work, t, {
            let c = t.catalog().await?;
            let Some(p) = c.pending.iter().find(|p| p.id == id && p.open) else {
                return Ok(None);
            };
            let version = match p.tables.iter().find(|t| t.written) {
                Some(w) => t.tr.snapshot().get(&work.ks().flipped(w.id)).await?,
                None => None,
            };
            let list = t.divide(vec![(0, all.clone())], PIECE, PIECES).await?;
            Ok(Some((stamp(version.as_deref()), list)))
        })?;
        let Some((version, list)) = found else {
            return Ok(());
        };
        let m = Arc::new(Mover {
            work,
            version,
            pieces: Pieces::new(list),
        });
        pace::run(&m.work.db, &m, 0, urgent).await?;
        m.pieces.check()?;
        m.work.close().await
    }

    /// Moves them as fast as possible, for somebody who waits for that.
    pub(crate) fn help_large(&self, id: i64) -> Later<'_, ()> {
        Box::pin(self.move_large(id, true))
    }

    /// Does what a server has left undone that is gone.
    pub(crate) async fn end_large(&self, id: i64) -> Result<()> {
        Work::new(self, id).give_up().await?;
        let _alive = live(self, id);
        self.move_large(id, false).await
    }

    pub fn large_state(&self) -> LargeState {
        let n = &self.0.large;
        let c = self.cached_catalog().unwrap_or_default();
        LargeState {
            commits: n.commits.load(Relaxed),
            failed: n.failed.load(Relaxed),
            bytes: n.bytes.load(Relaxed),
            moving: c.pending.len(),
            moving_bytes: c.pending.iter().map(|p| p.bytes as u64).sum(),
        }
    }

    /// Has large transactions of this server end as if it had failed, for tests: when they are
    /// "staged", "marked", "open" or "moving", and have been there `after` times.
    #[doc(hidden)]
    pub fn fail_large(&self, at: Option<&str>, after: usize) {
        *self.0.large.fault() = at.map(|at| Fault {
            at: at.into(),
            after,
            reached: false,
        });
    }

    /// Whether one has ended so.
    #[doc(hidden)]
    pub fn has_failed_large(&self) -> bool {
        self.0.large.fault().as_ref().is_some_and(|f| f.reached)
    }

    /// How many keys large transactions have stored, for tests.
    #[doc(hidden)]
    pub async fn large_keys(&self) -> Result<usize> {
        let (all, versions) = (key!(self.0.ks, "u"), key!(self.0.ks, "u", "f"));
        let (all, probes) = (KeyRange::below(&all), key!(self.0.ks, "u", "w"));
        crate::update!(self, t, {
            let view = t.tr.snapshot();
            let all = view.get_range(&all.begin, &all.end, fdb::RangeOptions::all());
            let all = all.collect().await?;
            let other = |k: &[u8]| k.starts_with(&versions) || k.starts_with(&probes);
            Ok(all.iter().filter(|kv| !other(kv.key)).count())
        })
    }
}
