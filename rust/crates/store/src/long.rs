//! Transactions that last for longer than FoundationDB allows.
//!
//! FoundationDB forgets old versions after five seconds. With long transactions, which are an
//! option of the instance, every commit also stores the values that it replaces:
//!
//! ```text
//! (ks, "o", "l")                                 the setting, part of the catalog
//! (ks, "q", "h", part, key, version of commit)   value from before the commit, see `fdb::Past`
//! (ks, "q", "s")                                 since which version the history is complete
//! (ks, "q", "l", server)                         the oldest version in use there, and as of when
//! ```
//!
//! Transactions read as always for as long as FoundationDB has their version, and from the
//! present data together with the history afterwards. Before one writes, it moves to a new version
//! if the history shows that nobody has changed what it relies on.
//!
//! Nothing depends on servers doing their part in time: whether the history still has what a
//! transaction needs is read along with it, see `Story::check`.

use crate::catalog::{IndexState, Long};
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace, place_of};
use crate::large::of_large;
use crate::schemas::{Catalog, stamp};
use crate::txn::Txn;
use fundb_fdb as fdb;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

/// How long the history is kept at least, in versions, so that there is time to tell about
/// transactions that need more. Only tests change it.
pub static KEPT_PAST: AtomicI64 = AtomicI64::new(60_000_000);

/// For how many versions the word of a server counts, and how often it gives it. Several of them
/// may get lost.
const LEASE: i64 = 60_000_000;
const LEASED: Duration = Duration::from_millis(2500);

impl Keyspace {
    fn pasts(&self) -> Vec<u8> {
        key!(self, "q", "h")
    }

    pub(crate) fn past(&self, part: i64) -> Vec<u8> {
        key!(self, "q", "h", part)
    }

    fn past_since(&self) -> Vec<u8> {
        key!(self, "q", "s")
    }

    fn leases(&self) -> Vec<u8> {
        key!(self, "q", "l")
    }
}

/// Whether tests want the history to be used from the start.
pub(crate) fn early() -> bool {
    fdb::EARLY_PAST.load(Relaxed)
}

/// Whether the history has a key. Numbers of rows cannot be had of the past.
fn in_past(suffix: &[u8]) -> fdb::Result<bool> {
    if of_large(suffix) {
        return Ok(true);
    }
    match place_of(suffix).map(|p| p.kind) {
        Some(b'c') => Err(fdb::Error::Code(fdb::Error::TOO_OLD)),
        Some(b'a' | b'o') | None => Ok(false),
        Some(_) => Ok(true),
    }
}

fn big_endian(b: &[u8]) -> Option<i64> {
    Some(i64::from_be_bytes(b.get(..8)?.try_into().ok()?))
}

/// Where the history of an instance is.
struct Story {
    db: Database,
    base: Vec<u8>,
    lease: u64,
}

impl fdb::History for Story {
    fn base(&self) -> &[u8] {
        &self.base
    }

    fn covers(&self, suffix: &[u8]) -> fdb::Result<bool> {
        in_past(suffix)
    }

    fn part(&self, part: i64) -> Vec<u8> {
        self.db.0.ks.past(part)
    }

    fn check<'a>(
        &'a self,
        t: &'a fdb::Transaction,
        version: i64,
    ) -> Pin<Box<dyn Future<Output = fdb::Result<fdb::Has>> + Send + 'a>> {
        Box::pin(async move {
            check(&self.db, t, version)
                .await
                .map_err(Failure::passed_on)
        })
    }

    fn closed(&self) {
        self.db.0.leases.remove(self.lease);
    }
}

/// Fails unless `t` can read with the history what there was at a version. It returns a function
/// that tells whether a key still had its place then.
async fn check(db: &Database, t: &fdb::Transaction, version: i64) -> Result<fdb::Has> {
    let (ks, view) = (&db.0.ks, t.snapshot());
    let (since, own) = (view.get(&ks.past_since()), view.get(&ks.version()));
    let since = since.await?.as_deref().and_then(big_endian);
    if since.is_none_or(|s| version - fdb::PAST_LIFETIME < s) {
        return Err(Failure::HistoryLost);
    }
    let own = stamp(own.await?.as_deref());
    let c = match db.cached_catalog() {
        Some(c) if c.own == own => c,
        last => Arc::new(Catalog::load(ks, &view, last.as_deref()).await?),
    };
    Ok(Box::new(move |suffix| {
        let Some(p) = place_of(suffix) else {
            return Ok(());
        };
        if p.table == 0 || c.has(p.table, p.index) {
            Ok(())
        } else {
            // This includes indexes that are being built, whose history is not complete.
            Err(Failure::DefinitionChanged.passed_on())
        }
    }))
}

impl Txn {
    /// Lets the transaction last, if the instance has that option.
    pub(crate) fn lengthen(&mut self) {
        self.extend(&self.tr);
        self.keep |= self.tr.is_kept();
    }

    /// Does that for a transaction of FoundationDB that this one uses.
    pub(crate) fn extend(&self, t: &fdb::Transaction) {
        let on = || self.db.cached_catalog().is_some_and(|c| c.long.on);
        if !self.settings.long || !on() {
            return;
        }
        let lease = self.db.0.leases.next.fetch_add(1, Relaxed);
        let story = Story {
            db: self.db.clone(),
            base: self.db.0.ks.prefix().to_vec(),
            lease,
        };
        let past = Arc::new(fdb::Past::new(story, self.handle()));
        self.db.0.leases.add(&self.db, lease, &past);
        t.keep_version(Some(past));
    }

    /// Whether it can go on for longer than FoundationDB allows.
    pub fn lasts(&self) -> bool {
        self.settings.long && self.tr.is_kept()
    }

    /// Whether it is about to become too old to commit.
    pub(crate) fn aged(&self) -> bool {
        self.lasts() && (early() || self.tr.is_detached() || self.begun.elapsed() > fdb::FRESHNESS)
    }

    /// Stores the values that the transaction replaces, for long transactions. It is part of the
    /// commit. Snapshots will have theirs here too.
    pub(crate) async fn remember(&mut self) -> Result<()> {
        let c = self.catalog().await?;
        if !c.long.on {
            return Ok(());
        }
        let (ks, version) = (self.db.0.ks.clone(), self.read_version().await?);
        let old = self.handle().begin()?;
        old.set_read_version(version);
        let view = old.snapshot();
        let past = ks.past(fdb::past_part(version));
        let written = self.log.iter().map(|(k, _)| k);
        let written = written.chain(self.restored.iter().map(|k| &k[..]));
        let written = written.map(|k| (k, true));
        // Others may rely on rows that were only locked.
        let guarded = self.guarded.iter().map(|(k, ..)| (k, false));
        let mut seen = HashSet::new();
        let (mut kinds, mut reads, mut aside) = (HashMap::new(), vec![], vec![]);
        for (key, written) in written.chain(guarded) {
            let suffix = &key[ks.prefix().len()..];
            let Some(place) = place_of(suffix) else {
                continue;
            };
            if place.kind == b'c' || !in_past(suffix)? || !seen.insert(key) {
                continue;
            }
            // Nobody reads an index that is not complete. Entries of one that is not unique change
            // only together with their row, which has a conflict already.
            let (open, sure) = *kinds.entry(place).or_insert_with(|| {
                let index = self.index_of(place.table, place.index);
                (
                    index.is_none_or(|(open, _)| open),
                    index.is_some_and(|(_, unique)| !unique),
                )
            });
            if open {
                reads.push((key, view.get(key), written && sure));
                // What a large transaction has stored for it goes too.
                let stored = written.then(|| c.over.iter().find_map(|o| o.key(key)));
                aside.extend(stored.flatten().map(|at| (view.get(&at), at)));
            }
        }
        for (read, key) in aside {
            if let Some(v) = read.await? {
                let at = fdb::past_key(&past, &key[ks.prefix().len()..]);
                let value = fdb::old_value(Some(&v));
                self.written += at.len() + value.len();
                self.tr.add_read_conflict_key(&key)?;
                self.tr.set_past(&at, &value);
            }
        }
        for (key, read, sure) in reads {
            let value = fdb::old_value(read.await?.as_deref());
            if !sure {
                self.tr.add_read_conflict_key(key)?;
            }
            let at = fdb::past_key(&past, &key[ks.prefix().len()..]);
            self.written += at.len() + value.len();
            self.tr.set_past(&at, &value);
        }
        old.cancel();
        Ok(())
    }

    /// Whether an index of a table that was used is complete, and whether it is unique.
    fn index_of(&self, part: i64, index: i64) -> Option<(bool, bool)> {
        if index == 0 {
            return None;
        }
        self.used.iter().find_map(|t| {
            let p = &t.parts[t.part_with(part)?];
            let i = p.indexes.iter().position(|ix| ix.id == index)?;
            let ix = &t.def.indexes[i];
            Some((ix.state == IndexState::Public, ix.unique))
        })
    }
}

/// The transactions of a server that can become long.
#[derive(Default)]
pub(crate) struct Leases {
    next: AtomicU64,
    running: AtomicBool,
    /// It is divided, so that short transactions on many cores do not wait for each other.
    open: [Mutex<Open>; 16],
}

/// When transactions began, by their numbers.
type Open = HashMap<u64, (Instant, Weak<fdb::Past>)>;

impl Leases {
    fn part(&self, id: u64) -> std::sync::MutexGuard<'_, Open> {
        let part = &self.open[id as usize % self.open.len()];
        part.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, db: &Database, id: u64, past: &Arc<fdb::Past>) {
        self.part(id)
            .insert(id, (Instant::now(), Arc::downgrade(past)));
        if !self.running.load(SeqCst) && !self.running.swap(true, SeqCst) {
            tokio::spawn(lease(Arc::downgrade(&db.0)));
        }
    }

    fn remove(&self, id: u64) {
        self.part(id).remove(&id);
    }

    /// Returns those that began longer ago than that, and whether there are any at all.
    fn older(&self, age: Duration) -> (Vec<Arc<fdb::Past>>, bool) {
        let (mut old, mut any) = (vec![], false);
        for i in 0..self.open.len() as u64 {
            let part = self.part(i);
            any |= !part.is_empty();
            let aged = part.values().filter(|(since, _)| since.elapsed() > age);
            old.extend(aged.filter_map(|(_, p)| p.upgrade()));
        }
        (old, any)
    }
}

/// Keeps the history from going that transactions of this server may need, for as long as there
/// are any.
async fn lease(engine: Weak<crate::database::Engine>) {
    let mut key: Option<Vec<u8>> = None;
    let mut kept = false;
    loop {
        tokio::time::sleep(LEASED).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let (db, leases) = (Database(engine.clone(), None), &engine.leases);
        let (old, any) = leases.older(LEASED);
        if !any && !kept {
            leases.running.store(false, SeqCst);
            // One may have come just before that and have seen that this still runs.
            if !leases.older(Duration::ZERO).1 || leases.running.swap(true, SeqCst) {
                return;
            }
            continue;
        }
        let mut oldest: Option<i64> = None;
        for p in old {
            if let Ok(v) = p.version().await {
                oldest = Some(oldest.map_or(v, |o| o.min(v)));
            }
        }
        if oldest.is_none() && !kept {
            continue;
        }
        let key = key.get_or_insert_with(|| {
            let server = crate::locks::random();
            key!(engine.ks, "q", "l", server as i64)
        });
        let told = crate::update!(db, t, {
            let value = match oldest {
                Some(v) => {
                    let now = t.read_version().await?;
                    Some([v.to_be_bytes(), now.to_be_bytes()].concat())
                }
                None => None,
            };
            t.set(key, value.as_deref());
            Ok(())
        });
        if told.is_ok() {
            kept = oldest.is_some();
        }
    }
}

/// What there is for long transactions.
#[derive(Clone, Debug, Default)]
pub struct LongState {
    pub setting: Long,
    /// Bytes of history, estimated.
    pub history: i64,
    /// How old a transaction can be.
    pub reach: Duration,
    /// How old the oldest one is, 0 if there is none.
    pub oldest: Duration,
}

impl Database {
    /// Lets `f` change the setting. Transactions can become long that begin a few seconds after
    /// that at the earliest.
    pub async fn change_long(&self, mut f: impl FnMut(&mut Long)) -> Result<()> {
        crate::change!(self, d, {
            let before = d.catalog().long.clone();
            let mut now = before.clone();
            f(&mut now);
            if now == before {
                return Ok(());
            }
            let ks = d.keyspace().clone();
            if now.on != before.on {
                d.clear_range(&KeyRange::below(&ks.pasts()));
                if now.on {
                    // Transactions that do not know yet can commit during the next five seconds,
                    // which `check` takes into account.
                    d.set_stamp(&ks.past_since());
                } else {
                    d.txn().set(&ks.past_since(), None);
                }
            }
            d.put(&ks.long(), Some(&crate::catalog::encode(&now)?))
        })
    }

    /// Removes the history that no transaction needs any more, or that is too much. It returns
    /// whether some of it may still be needed. Somebody has to call it now and then.
    pub async fn trim_past(&self) -> Result<bool> {
        let ks = &self.0.ks;
        let all = KeyRange::below(&ks.pasts());
        crate::update!(self, t, {
            let c = t.catalog().await?;
            let view = t.tr.snapshot();
            if !c.long.on {
                // Late transactions may have left something.
                let mut some = view.get_range(&all.begin, &all.end, fdb::RangeOptions::first(1));
                if some.next().await?.is_some() {
                    t.tr.clear_range(&all.begin, &all.end);
                    t.tr.add_read_conflict_key(&ks.long())?;
                    t.dirty = true;
                }
                return Ok(false);
            }
            let now = t.read_version().await?;
            let since = t.tr.get(&ks.past_since()).await?;
            let Some(since) = since.as_deref().and_then(big_endian) else {
                return Ok(false);
            };
            let leases = KeyRange::below(&ks.leases());
            let leases = view.get_range(&leases.begin, &leases.end, fdb::RangeOptions::all());
            let mut needed = now - KEPT_PAST.load(Relaxed);
            for kv in leases.collect().await?.iter() {
                match (big_endian(kv.value), kv.value.get(8..).and_then(big_endian)) {
                    (Some(oldest), Some(told)) if told >= now - LEASE => {
                        needed = needed.min(oldest)
                    }
                    _ => t.set(kv.key, None),
                }
            }
            let from = fdb::past_part(since);
            let mut to = fdb::past_part(needed - fdb::PAST_LIFETIME);
            let mut forced = false;
            let mut size = view.estimated_size(&all.begin, &all.end).await?;
            let most = c.long.max_history;
            // The last two parts are for transactions that are not long.
            let last = fdb::past_part(now) - 1;
            let mut part = from;
            while most > 0 && size > most && part < last {
                let r = KeyRange::below(&ks.past(part));
                size -= view.estimated_size(&r.begin, &r.end).await?;
                part += 1;
                if part > to {
                    (to, forced) = (part, true);
                }
            }
            if to > from {
                t.tr.clear_range(&ks.pasts(), &ks.past(to));
                t.set(&ks.past_since(), Some(&fdb::past_begin(to).to_be_bytes()));
            }
            Ok(forced)
        })
    }

    pub async fn long_state(&self) -> Result<LongState> {
        let ks = &self.0.ks;
        crate::update!(self, t, {
            let mut s = LongState {
                setting: t.catalog().await?.long.clone(),
                ..LongState::default()
            };
            if !s.setting.on {
                return Ok(s);
            }
            let now = t.read_version().await?;
            let view = t.tr.snapshot();
            let all = KeyRange::below(&ks.pasts());
            s.history = view.estimated_size(&all.begin, &all.end).await?;
            let micros = |n: i64| Duration::from_micros(n.max(0) as u64);
            let since = view.get(&ks.past_since()).await?;
            if let Some(since) = since.as_deref().and_then(big_endian) {
                s.reach = micros(now - fdb::PAST_LIFETIME - since);
            }
            let leases = KeyRange::below(&ks.leases());
            let leases = view.get_range(&leases.begin, &leases.end, fdb::RangeOptions::all());
            for kv in leases.collect().await?.iter() {
                if let (Some(oldest), Some(told)) =
                    (big_endian(kv.value), kv.value.get(8..).and_then(big_endian))
                    && told >= now - LEASE
                {
                    s.oldest = s.oldest.max(micros(now - oldest));
                }
            }
            Ok(s)
        })
    }

    /// Counts the entries of the history, for tests.
    pub async fn past_entries(&self) -> Result<usize> {
        let all = KeyRange::below(&self.0.ks.pasts());
        crate::update!(self, t, {
            let view = t.tr.snapshot().once();
            let all = view.get_range(&all.begin, &all.end, fdb::RangeOptions::all());
            Ok(all.collect().await?.len())
        })
    }
}

/// The prefix of a part of the history, and where it has the entries for a range of keys.
pub(crate) fn past_range(
    ks: &Keyspace,
    part: i64,
    begin: &[u8],
    end: &[u8],
) -> (Vec<u8>, KeyRange) {
    let prefix = ks.past(part);
    let (begin, end) = fdb::past_range(&prefix, begin, end);
    (prefix, KeyRange { begin, end })
}

/// See `check`.
pub(crate) async fn check_past(db: &Database, t: &fdb::Transaction, version: i64) -> Result<()> {
    check(db, t, version).await.map(|_| ())
}
