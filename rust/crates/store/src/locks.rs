//! Locks of rows and of entries of unique indexes.
//!
//! They make transactions wait for each other instead of conflicting. They are a courtesy only:
//! whether a transaction may commit is decided by FoundationDB. So nothing is wrong if a lock is
//! lost or held twice. That is why a lock is known by a hash of its key, which takes little
//! memory, and why transactions go on without more locks once there are too many.
//!
//! A lock has one owner who may change the row, or any number of them who share it. Those who wait
//! get it in the order in which they came. Nobody joins owners who share a lock while somebody
//! waits for it, so a writer does not wait for readers who come after it. An owner who shares a
//! lock and then wants it alone waits only for the other owners.
//!
//! Locks also tell their next owner at which version an earlier one has committed. Whoever had a
//! lock alone may have changed what is locked. Those who shared it have not, but like the others
//! they may have used the lock to protect other rows.

use crate::failure::{Failure, Result};
use foldhash::quality::FixedState;
use fundb_fdb::waits::{Wait, during};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::{Future, poll_fn};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Instant;
use tokio::sync::{Notify, oneshot};

/// How transactions deal with others that change the same rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LockMode {
    /// They wait for those of the same server.
    #[default]
    Local,
    /// They never wait. Of two transactions the second to commit fails.
    Optimistic,
    /// They wait for those of all servers, see `SharedLocks`.
    Pessimistic,
}

/// How a transaction wants a lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    #[default]
    Alone,
    /// Others can have it too, if they also share it.
    Shared,
}

/// The versions of the last commits of those who had a lock, 0 if none is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Latest {
    /// Of those who had it alone.
    pub alone: i64,
    /// Of those who shared it.
    pub shared: i64,
}

/// A transaction that wants locks, and its session.
#[derive(Clone, Copy, Debug)]
pub struct Who {
    /// See `Holder::id`.
    pub id: u64,
    pub session: u64,
}

/// Locks that servers share, see `peers.rs`.
pub trait SharedLocks: Send + Sync {
    /// Gets the locks with these names for a transaction of this server, all at once. With `wait`
    /// it waits for their owners until then. It returns the last commits of any of them. Locks
    /// that it got before it fails stay those of the transaction.
    fn acquire<'a>(
        &'a self,
        who: Who,
        names: &'a [u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &'a Stop,
    ) -> Pin<Box<dyn Future<Output = Result<Latest>> + Send + 'a>>;

    /// Gives up all locks of a transaction. `version` is that of its commit, or 0. It has to be
    /// known to the others before they get the locks.
    fn release(&self, holder: u64, version: i64);
}

static HOLDERS: AtomicU64 = AtomicU64::new(1);

/// A number for a `Holder` that no other one of this process has.
pub(crate) fn new_holder() -> u64 {
    HOLDERS.fetch_add(1, Relaxed)
}

/// Stops the statement of a session, from elsewhere.
#[derive(Clone, Default, Debug)]
pub struct Stop(Arc<(AtomicBool, Notify)>);

impl Stop {
    pub fn stop(&self) {
        self.0.0.store(true, SeqCst);
        self.0.1.notify_waiters();
    }

    /// Lets the next statement run.
    pub fn reset(&self) {
        self.0.0.store(false, SeqCst);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.0.load(Relaxed)
    }

    pub(crate) fn is(&self, other: &Stop) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Waits until somebody stops the statement.
    pub async fn stopped(&self) {
        let mut told = pin!(self.0.1.notified());
        told.as_mut().enable();
        if !self.0.0.load(SeqCst) {
            told.await;
        }
    }
}

/// A transaction as the locks see it.
#[derive(Debug, Default)]
pub struct Holder {
    /// From 1 on, and less than 2^63.
    pub id: u64,
    /// Whose it is, for `Locks::waits`.
    pub session: u64,
    locks: Vec<u64>,
    /// It had to give in because of a deadlock.
    pub victim: bool,
}

impl Holder {
    pub fn new(id: u64) -> Holder {
        Holder {
            id,
            ..Holder::default()
        }
    }

    pub fn has_locks(&self) -> bool {
        !self.locks.is_empty()
    }
}

/// Somebody who waits for a lock.
#[derive(Clone, Debug)]
pub struct LockWait {
    /// Sessions.
    pub waiting: u64,
    /// One of those who have the lock.
    pub blocking: u64,
    pub since: Instant,
    pub key: Box<[u8]>,
}

/// Lets hashes be their own hash.
#[derive(Default)]
struct Same(u64);

impl Hasher for Same {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, b: &[u8]) {
        for &b in b {
            self.0 = self.0 << 8 | b as u64;
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}

/// Is set in `Lock::owner` if the lock is shared.
const SHARED: u64 = 1 << 63;

struct Lock {
    owner: u64,
    session: u64,
    // In a box because most locks have none, and there can be millions of them.
    more: Option<Box<More>>,
}

// There is one for each row that is locked.
const _: () = assert!(size_of::<Lock>() == 24);

/// What few locks have.
#[derive(Default)]
struct More {
    /// Those who share the lock with `Lock::owner`, and their sessions.
    others: Vec<(u64, u64)>,
    queue: VecDeque<Waiter>,
}

struct Waiter {
    holder: u64,
    session: u64,
    how: Hold,
    since: Instant,
    key: Box<[u8]>,
    granted: oneshot::Sender<()>,
}

impl Lock {
    fn new(h: &Holder, how: Hold) -> Lock {
        let mut k = Lock {
            owner: 0,
            session: 0,
            more: None,
        };
        k.add(h.id, h.session, how);
        k
    }

    fn is_shared(&self) -> bool {
        self.owner & SHARED != 0
    }

    /// The owners and their sessions.
    fn owners(&self) -> impl Iterator<Item = (u64, u64)> {
        let first = (self.owner & !SHARED, self.session);
        let others = self.more.iter().flat_map(|m| m.others.iter().copied());
        std::iter::once(first).filter(|o| o.0 != 0).chain(others)
    }

    fn others(&self) -> usize {
        self.more.as_ref().map_or(0, |m| m.others.len())
    }

    fn is_awaited(&self) -> bool {
        self.more.as_ref().is_some_and(|m| !m.queue.is_empty())
    }

    /// Whether a transaction has the lock in this way or a stronger one.
    fn is_had(&self, holder: u64, how: Hold) -> bool {
        match (self.is_shared(), how) {
            (false, _) => self.owner == holder,
            (true, Hold::Alone) => false,
            (true, Hold::Shared) => self.owners().any(|o| o.0 == holder),
        }
    }

    /// Whether the owners allow that a transaction gets the lock.
    fn allows(&self, holder: u64, how: Hold) -> bool {
        self.owner == 0
            || how == Hold::Shared && self.is_shared()
            || self.owner == holder | SHARED && self.others() == 0
    }

    /// Makes a transaction an owner, which has to be allowed.
    fn add(&mut self, holder: u64, session: u64, how: Hold) {
        if how == Hold::Shared && self.owner != 0 {
            let more = self.more.get_or_insert_default();
            more.others.push((holder, session));
            return;
        }
        let shared = if how == Hold::Shared { SHARED } else { 0 };
        (self.owner, self.session) = (holder | shared, session);
    }

    /// Takes an owner away.
    fn remove(&mut self, holder: u64) {
        let others = self.more.as_mut().map(|m| &mut m.others);
        if self.owner & !SHARED == holder {
            (self.owner, self.session) = match others.and_then(|o| o.pop()) {
                Some((holder, session)) => (holder | SHARED, session),
                None => (0, 0),
            };
        } else if let Some(others) = others
            && let Some(i) = others.iter().position(|o| o.0 == holder)
        {
            others.swap_remove(i);
        }
    }

    /// Gives the lock to those who wait and can have it now.
    fn pass(&mut self, waits: &mut HashMap<u64, u64>) {
        while let Some(w) = self.more.as_ref().and_then(|m| m.queue.front())
            && self.allows(w.holder, w.how)
            && let Some(w) = self.more.as_mut().and_then(|m| m.queue.pop_front())
        {
            self.add(w.holder, w.session, w.how);
            waits.remove(&w.holder);
            // If nobody listens any more, `Turn` finds out that the lock is there.
            _ = w.granted.send(());
        }
        self.tidy();
    }

    fn tidy(&mut self) {
        let empty = |m: &mut Box<More>| m.others.is_empty() && m.queue.is_empty();
        self.more.take_if(empty);
    }
}

/// Some of the locks.
#[derive(Default)]
struct Shard {
    locks: HashMap<u64, Lock, BuildHasherDefault<Same>>,
    /// How many owners there are in `More::others`.
    others: usize,
}

const SHARDS: usize = 64;
/// How many slots there are for the versions of the last commits that had a lock alone. If two
/// locks use the same one, a statement may run again without need.
const SLOTS: usize = 1 << 20;
/// Those for commits that shared a lock come after them. They are apart because one transaction
/// can share very many locks, and fewer because few statements look at them.
const SHARED_SLOTS: usize = 1 << 18;

/// The locks of a server.
pub struct Locks {
    shards: [Mutex<Shard>; SHARDS],
    /// Which lock a transaction waits for. Whoever changes a queue has it, and takes it before a
    /// shard.
    waits: Mutex<HashMap<u64, u64>>,
    /// The version of the last commit for each `slot`.
    latest: Arc<[AtomicI64]>,
    /// The most owners of locks of a shard.
    most: usize,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nobody leaves anything half done.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name of the lock for a key, the same on all servers.
#[inline]
pub fn lock_name(key: &[u8]) -> u64 {
    FixedState::with_seed(0).hash_one(key)
}

/// A number that no other server has.
pub(crate) fn random() -> u64 {
    std::hash::RandomState::new().hash_one(std::process::id())
}

/// Where the version is of the last commit that had a lock in this way.
#[inline]
fn slot(name: u64, how: Hold) -> usize {
    match how {
        Hold::Alone => name as usize % SLOTS,
        Hold::Shared => SLOTS + name as usize % SHARED_SLOTS,
    }
}

impl Locks {
    /// `most` is how many locks there can be. They take about 40 bytes each, and about 120 more
    /// while several share one or somebody waits for it.
    pub fn new(most: usize) -> Locks {
        Locks {
            shards: std::array::from_fn(|_| Mutex::default()),
            waits: Mutex::default(),
            latest: (0..SLOTS + SHARED_SLOTS)
                .map(|_| AtomicI64::new(0))
                .collect(),
            most: most.div_ceil(SHARDS),
        }
    }

    /// Returns a table for other keys of the same cluster. It shares the versions, which take
    /// 10 MB, so that each of many tenants needs little.
    pub fn for_others(&self) -> Locks {
        Locks {
            shards: std::array::from_fn(|_| Mutex::default()),
            waits: Mutex::default(),
            latest: self.latest.clone(),
            most: self.most,
        }
    }

    fn shard(&self, name: u64) -> MutexGuard<'_, Shard> {
        locked(&self.shards[(name >> 32) as usize % SHARDS])
    }

    /// The version of the last commit of somebody who had a lock in this way.
    #[inline]
    pub fn latest(&self, name: u64, how: Hold) -> i64 {
        self.latest[slot(name, how)].load(Acquire)
    }

    /// Gets a lock if that is possible at once.
    #[inline]
    pub fn take(&self, h: &mut Holder, name: u64, how: Hold) -> bool {
        self.take_from(&mut self.shard(name), h, name, how)
    }

    #[inline]
    fn take_from(&self, shard: &mut Shard, h: &mut Holder, name: u64, how: Hold) -> bool {
        let full = shard.locks.len() + shard.others >= self.most;
        let Some(k) = shard.locks.get_mut(&name) else {
            if !full {
                shard.locks.insert(name, Lock::new(h, how));
                h.locks.push(name);
            }
            return true;
        };
        if k.is_had(h.id, how) {
            return true;
        }
        if k.owner == h.id | SHARED && k.allows(h.id, how) {
            k.add(h.id, h.session, how); // those who wait do so for this owner
            return true;
        }
        if !k.allows(h.id, how) || k.is_awaited() {
            return false;
        }
        if !full {
            k.add(h.id, h.session, how);
            shard.others += 1;
            h.locks.push(name);
        }
        true
    }

    /// Gets a lock, for which it waits until then. It returns how long that took.
    pub async fn wait(
        &self,
        h: &mut Holder,
        key: &[u8],
        name: u64,
        how: Hold,
        until: Instant,
        stop: &Stop,
    ) -> Result<std::time::Duration> {
        let since = Instant::now();
        let Some((granted, had)) = self.queue(h, key, name, how, since)? else {
            return Ok(since.elapsed());
        };
        let mut turn = Turn {
            locks: self,
            h,
            name,
            how,
            had,
            granted,
            over: false,
        };
        let mut stopped = pin!(stop.stopped());
        let mut late = pin!(tokio::time::sleep_until(until.into()));
        let why = poll_fn(|cx| {
            if Pin::new(&mut turn.granted).poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            if stopped.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Some(Failure::Interrupted));
            }
            late.as_mut().poll(cx).map(|()| Some(Failure::LockTimeout))
        });
        let why = during(Wait::Lock, why).await;
        // It may have been granted in the last moment.
        match (turn.end(), why) {
            (false, Some(why)) => Err(why),
            _ => Ok(since.elapsed()),
        }
    }

    /// Joins the queue for a lock, unless it can have it. It also returns whether it is an owner
    /// already.
    fn queue(
        &self,
        h: &mut Holder,
        key: &[u8],
        name: u64,
        how: Hold,
        since: Instant,
    ) -> Result<Option<(oneshot::Receiver<()>, bool)>> {
        let mut waits = locked(&self.waits);
        let (granted, turn) = oneshot::channel();
        let mut shard = self.shard(name);
        if self.take_from(&mut shard, h, name, how) {
            return Ok(None);
        }
        let Some(k) = shard.locks.get_mut(&name) else {
            return Ok(None); // it is there if it was not to be had
        };
        let had = k.is_had(h.id, Hold::Shared);
        let queue = &mut k.more.get_or_insert_default().queue;
        let waiter = Waiter {
            holder: h.id,
            session: h.session,
            how,
            since,
            key: key.into(),
            granted,
        };
        match had {
            true => queue.push_front(waiter),
            false => queue.push_back(waiter),
        }
        drop(shard);
        waits.insert(h.id, name);
        if self.is_circle(&waits, h.id, name) {
            self.leave(&mut waits, h.id, name);
            h.victim = true;
            return Err(Failure::Deadlock);
        }
        Ok(Some((turn, had)))
    }

    /// Whether a transaction that waits for a lock waits for itself. Everybody waits for the
    /// owners of at most one lock, and for those who are ahead in its queue. Those wait for the
    /// same owners, so they matter only if the transaction is one of them.
    fn is_circle(&self, waits: &HashMap<u64, u64>, holder: u64, wanted: u64) -> bool {
        let owners = |name: u64, list: &mut Vec<u64>| {
            let shard = self.shard(name);
            let owners = shard.locks.get(&name).into_iter().flat_map(Lock::owners);
            list.extend(owners.map(|o| o.0));
        };
        let (mut next, mut seen) = (vec![], HashSet::new());
        owners(wanted, &mut next);
        next.retain(|&o| o != holder);
        while let Some(o) = next.pop() {
            if o == holder {
                return true;
            }
            let Some(&name) = waits.get(&o) else {
                continue;
            };
            if name == wanted && self.is_ahead(name, holder, o) {
                return true;
            }
            if seen.insert(name) {
                owners(name, &mut next);
            }
        }
        false
    }

    /// The transactions that wait for a lock.
    pub(crate) fn waiting(&self) -> Vec<u64> {
        locked(&self.waits).keys().copied().collect()
    }

    /// Whom a transaction waits for: the owners of the lock, and those who get it before.
    pub(crate) fn blockers(&self, holder: u64) -> Vec<u64> {
        let waits = locked(&self.waits);
        let Some(&name) = waits.get(&holder) else {
            return vec![];
        };
        let shard = self.shard(name);
        let Some(k) = shard.locks.get(&name) else {
            return vec![];
        };
        let ahead = k.more.iter().flat_map(|m| m.queue.iter());
        let ahead = ahead.map(|w| w.holder).take_while(|&h| h != holder);
        let all = k.owners().map(|o| o.0).chain(ahead);
        all.filter(|&h| h != holder).collect()
    }

    /// Whether one of two who wait for a lock gets it first.
    fn is_ahead(&self, name: u64, first: u64, second: u64) -> bool {
        let shard = self.shard(name);
        let queue = shard.locks.get(&name).and_then(|k| k.more.as_ref());
        let mut queue = queue.into_iter().flat_map(|m| &m.queue);
        let next = queue.find(|w| w.holder == first || w.holder == second);
        next.is_some_and(|w| w.holder == first)
    }

    /// Takes somebody out of a queue.
    fn leave(&self, waits: &mut HashMap<u64, u64>, holder: u64, name: u64) {
        waits.remove(&holder);
        let mut shard = self.shard(name);
        let shard = &mut *shard;
        if let Some(k) = shard.locks.get_mut(&name) {
            let others = k.others();
            if let Some(m) = &mut k.more {
                m.queue.retain(|w| w.holder != holder);
            }
            k.pass(waits);
            shard.others = shard.others - others + k.others();
        }
    }

    /// Passes the locks of a transaction on. `version` is that of its commit, or 0.
    pub fn release(&self, h: &mut Holder, version: i64) {
        for &name in &h.locks {
            if !self.give_up(h.id, name, version, None) {
                self.give_up(h.id, name, version, Some(&mut locked(&self.waits)));
            }
        }
        if h.locks.capacity() > 1024 {
            h.locks = vec![];
        }
        h.locks.clear();
    }

    /// Passes a lock on. It does nothing and returns false if `waits` is needed for that.
    fn give_up(
        &self,
        holder: u64,
        name: u64,
        version: i64,
        waits: Option<&mut HashMap<u64, u64>>,
    ) -> bool {
        let mut shard = self.shard(name);
        let shard = &mut *shard;
        let Some(k) = shard.locks.get_mut(&name) else {
            return true;
        };
        if version > 0 {
            let how = match k.is_shared() {
                true => Hold::Shared,
                false => Hold::Alone,
            };
            self.latest[slot(name, how)].fetch_max(version, AcqRel);
        }
        let others = k.others();
        match waits {
            None if k.is_awaited() => return false,
            None => {
                k.remove(holder);
                k.tidy();
            }
            Some(waits) => {
                k.remove(holder);
                k.pass(waits);
            }
        }
        shard.others = shard.others - others + k.others();
        if k.owner == 0 {
            shard.locks.remove(&name);
        }
        true
    }

    /// Lists who waits for a lock.
    pub fn waits(&self) -> Vec<LockWait> {
        let waits = locked(&self.waits);
        let mut names: Vec<u64> = waits.values().copied().collect();
        names.sort_unstable();
        names.dedup();
        let mut list = vec![];
        for name in names {
            let shard = self.shard(name);
            let Some(k) = shard.locks.get(&name) else {
                continue;
            };
            let queue = k.more.iter().flat_map(|m| m.queue.iter());
            list.extend(queue.map(|w| {
                LockWait {
                    waiting: w.session,
                    blocking: k
                        .owners()
                        .find(|o| o.0 != w.holder)
                        .map_or(k.session, |o| o.1),
                    since: w.since,
                    key: w.key.clone(),
                }
            }));
        }
        list
    }

    /// How many locks there are. One that is shared counts for each owner.
    pub fn len(&self) -> usize {
        let of = |s: &Mutex<Shard>| {
            let s = locked(s);
            s.locks.len() + s.others
        };
        self.shards.iter().map(of).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The place of a transaction in a queue. Dropping it leaves the queue.
struct Turn<'a> {
    locks: &'a Locks,
    h: &'a mut Holder,
    name: u64,
    how: Hold,
    /// It is an owner already, which shares the lock.
    had: bool,
    granted: oneshot::Receiver<()>,
    over: bool,
}

impl Turn<'_> {
    /// Ends the wait and tells whether the lock is there.
    fn end(&mut self) -> bool {
        self.over = true;
        let mut waits = locked(&self.locks.waits);
        let has = |s: &Shard| {
            let k = s.locks.get(&self.name);
            k.is_some_and(|k| k.is_had(self.h.id, self.how))
        };
        if has(&self.locks.shard(self.name)) {
            if !self.had {
                self.h.locks.push(self.name);
            }
            return true;
        }
        self.locks.leave(&mut waits, self.h.id, self.name);
        false
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if !self.over {
            self.end();
        }
    }
}
