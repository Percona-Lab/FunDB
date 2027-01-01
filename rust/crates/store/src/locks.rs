//! Locks of rows and of entries of unique indexes.
//!
//! They make transactions wait for each other instead of conflicting. They are a courtesy only:
//! whether a transaction may commit is decided by FoundationDB. So nothing is wrong if a lock is
//! lost or held twice. That is why a lock is known by a hash of its key, which takes little
//! memory, and why transactions go on without more locks once there are too many.

use crate::failure::{Failure, Result};
use foldhash::quality::FixedState;
use std::collections::{HashMap, VecDeque};
use std::future::{Future, poll_fn};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::*};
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

/// Locks that servers share. What servers tell each other for that is up to who implements it.
pub trait SharedLocks: Send + Sync {
    /// Gets the locks with these names for a transaction of this server, all at once. With `wait`
    /// it waits for their owners until then. It returns the version of the last commit that is
    /// known to have changed any of them. Locks that it got before it fails stay those of the
    /// holder.
    fn acquire<'a>(
        &'a self,
        holder: u64,
        names: &'a [u64],
        wait: Option<Instant>,
        stop: &'a Stop,
    ) -> Pin<Box<dyn Future<Output = Result<i64>> + Send + 'a>>;

    /// Gives up all locks of a transaction. `version` is that of its commit, or 0.
    fn release(&self, holder: u64, version: i64);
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

    async fn stopped(&self) {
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

struct Lock {
    owner: u64,
    session: u64,
    // In a box because most locks have none, and there can be millions of them.
    #[allow(clippy::box_collection)]
    queue: Option<Box<VecDeque<Waiter>>>,
}

struct Waiter {
    holder: u64,
    session: u64,
    since: Instant,
    key: Box<[u8]>,
    granted: oneshot::Sender<()>,
}

const SHARDS: usize = 64;
/// How many slots there are for the versions of the last changes. If two keys share one, a
/// statement may run again without need.
const SLOTS: usize = 1 << 20;

/// The locks of a server.
pub struct Locks {
    shards: [Mutex<HashMap<u64, Lock, BuildHasherDefault<Same>>>; SHARDS],
    /// Which lock a transaction waits for. Whoever changes a queue has it, and takes it before a
    /// shard.
    waits: Mutex<HashMap<u64, u64>>,
    /// The version of the last commit that held a lock on any of the keys that share a slot.
    changed: Arc<[AtomicI64]>,
    /// The most locks of a shard.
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

impl Locks {
    /// `most` is how many locks there can be. They take about 40 bytes each.
    pub fn new(most: usize) -> Locks {
        Locks {
            shards: std::array::from_fn(|_| Mutex::default()),
            waits: Mutex::default(),
            changed: (0..SLOTS).map(|_| AtomicI64::new(0)).collect(),
            most: most.div_ceil(SHARDS),
        }
    }

    /// Returns a table for other keys of the same cluster. It shares the versions, which take
    /// 8 MB, so that each of many tenants needs little.
    pub fn for_others(&self) -> Locks {
        Locks {
            shards: std::array::from_fn(|_| Mutex::default()),
            waits: Mutex::default(),
            changed: self.changed.clone(),
            most: self.most,
        }
    }

    fn shard(&self, name: u64) -> MutexGuard<'_, HashMap<u64, Lock, BuildHasherDefault<Same>>> {
        locked(&self.shards[(name >> 32) as usize % SHARDS])
    }

    /// The version of the last commit that is known to have changed what has the name.
    #[inline]
    pub fn changed(&self, name: u64) -> i64 {
        self.changed[name as usize % SLOTS].load(Acquire)
    }

    /// Gets a lock if nobody else has it.
    #[inline]
    pub fn take(&self, h: &mut Holder, name: u64) -> bool {
        let mut shard = self.shard(name);
        let full = shard.len() >= self.most;
        match shard.get(&name) {
            Some(k) => k.owner == h.id,
            None if full => true,
            None => {
                let (owner, session) = (h.id, h.session);
                shard.insert(
                    name,
                    Lock {
                        owner,
                        session,
                        queue: None,
                    },
                );
                h.locks.push(name);
                true
            }
        }
    }

    /// Gets a lock, for which it waits until then. It returns how long that took.
    pub async fn wait(
        &self,
        h: &mut Holder,
        key: &[u8],
        name: u64,
        until: Instant,
        stop: &Stop,
    ) -> Result<std::time::Duration> {
        let since = Instant::now();
        let Some(granted) = self.queue(h, key, name, since)? else {
            return Ok(since.elapsed());
        };
        let mut turn = Turn {
            locks: self,
            h,
            name,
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
        })
        .await;
        // It may have been granted in the last moment.
        match (turn.end(), why) {
            (false, Some(why)) => Err(why),
            _ => Ok(since.elapsed()),
        }
    }

    /// Joins the queue for a lock, unless it is free.
    fn queue(
        &self,
        h: &mut Holder,
        key: &[u8],
        name: u64,
        since: Instant,
    ) -> Result<Option<oneshot::Receiver<()>>> {
        let mut waits = locked(&self.waits);
        let (granted, turn) = oneshot::channel();
        let mut owner = {
            let mut shard = self.shard(name);
            let Some(k) = shard.get_mut(&name) else {
                drop(shard);
                self.take(h, name);
                return Ok(None);
            };
            if k.owner == h.id {
                return Ok(None);
            }
            k.queue.get_or_insert_default().push_back(Waiter {
                holder: h.id,
                session: h.session,
                since,
                key: key.into(),
                granted,
            });
            k.owner
        };
        waits.insert(h.id, name);
        // Each owner waits for at most one lock. Nobody can change that meanwhile.
        while let Some(&next) = waits.get(&owner) {
            owner = match self.shard(next).get(&next) {
                Some(k) => k.owner,
                None => break,
            };
            if owner == h.id {
                self.leave(&mut waits, h.id, name);
                h.victim = true;
                return Err(Failure::Deadlock);
            }
        }
        Ok(Some(turn))
    }

    /// Takes somebody out of a queue.
    fn leave(&self, waits: &mut HashMap<u64, u64>, holder: u64, name: u64) {
        waits.remove(&holder);
        if let Some(k) = self.shard(name).get_mut(&name)
            && let Some(q) = &mut k.queue
        {
            q.retain(|w| w.holder != holder);
            if q.is_empty() {
                k.queue = None;
            }
        }
    }

    /// Passes the locks of a transaction on. `version` is that of its commit, or 0.
    pub fn release(&self, h: &mut Holder, version: i64) {
        for &name in &h.locks {
            if version > 0 {
                self.changed[name as usize % SLOTS].fetch_max(version, AcqRel);
            }
            let mut shard = self.shard(name);
            if shard.get(&name).is_some_and(|k| k.queue.is_none()) {
                shard.remove(&name);
                continue;
            }
            drop(shard);
            let mut waits = locked(&self.waits);
            let mut shard = self.shard(name);
            let Some(k) = shard.get_mut(&name) else {
                continue;
            };
            let next = k.queue.as_mut().and_then(|q| q.pop_front());
            if k.queue.as_ref().is_some_and(|q| q.is_empty()) {
                k.queue = None;
            }
            let Some(next) = next else {
                shard.remove(&name);
                continue;
            };
            (k.owner, k.session) = (next.holder, next.session);
            waits.remove(&next.holder);
            // If nobody listens any more, `Turn` finds out that the lock is there.
            _ = next.granted.send(());
        }
        if h.locks.capacity() > 1024 {
            h.locks = vec![];
        }
        h.locks.clear();
    }

    /// Lists who waits for a lock.
    pub fn waits(&self) -> Vec<LockWait> {
        let waits = locked(&self.waits);
        let mut names: Vec<u64> = waits.values().copied().collect();
        names.sort_unstable();
        names.dedup();
        let mut list = vec![];
        for name in names {
            if let Some(k) = self.shard(name).get(&name) {
                list.extend(k.queue.iter().flat_map(|q| q.iter()).map(|w| LockWait {
                    waiting: w.session,
                    blocking: k.session,
                    since: w.since,
                    key: w.key.clone(),
                }));
            }
        }
        list
    }

    /// How many locks there are.
    pub fn len(&self) -> usize {
        self.shards.iter().map(|s| locked(s).len()).sum()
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
    granted: oneshot::Receiver<()>,
    over: bool,
}

impl Turn<'_> {
    /// Ends the wait and tells whether the lock is there.
    fn end(&mut self) -> bool {
        self.over = true;
        let mut waits = locked(&self.locks.waits);
        let owner = self.locks.shard(self.name).get(&self.name).map(|k| k.owner);
        if owner == Some(self.h.id) {
            self.h.locks.push(self.name);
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
