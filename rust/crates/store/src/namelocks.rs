//! Locks on names, for GET_LOCK. They hold for all servers.
//!
//! Each is a key with its owner and the version until which it counts, as versions are the clock
//! that all servers have. The server that has locks renews them, so those of a server that is
//! gone end. Whoever waits notes that too. All of this is in transactions, so of those who wait
//! in a circle the last one sees it. Waiting is a watch on the key.
//!
//! ```text
//! (ks, "l", name)               server, session, until which version
//! (ks, "l", server, session)    the name that it waits for, until which version
//! ```

use crate::database::{Database, Engine};
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::KeyRange;
use crate::tablelocks::LockOwner;
use crate::tuple::{Pack, unpack};
use crate::txn::Txn;
use fundb_fdb as fdb;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// For how many versions a lock counts, which is ten seconds, and how often it is renewed.
const LEASE: i64 = 10_000_000;
const RENEWAL: Duration = Duration::from_secs(2);
/// How often the locks and notes of servers that are gone are removed.
pub(crate) const SWEEP: Duration = Duration::from_secs(60);

/// What sessions of this server have.
#[derive(Default)]
pub(crate) struct NameLocks(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// The names, whose they are, and how often they took them.
    locks: HashMap<String, (LockOwner, u64)>,
    renewing: bool,
}

impl NameLocks {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn lock_key(db: &Database, name: &str) -> Vec<u8> {
    key!(db.0.ks, "l", name)
}

fn wait_key(db: &Database, (server, session): LockOwner) -> Vec<u8> {
    key!(db.0.ks, "l", server as i64, session as i64)
}

/// The owner of a lock, if it still counts.
async fn owner_of(t: &Txn, key: &[u8]) -> Result<Option<LockOwner>> {
    let Some(v) = t.tr.get(key).await? else {
        return Ok(None);
    };
    let v = unpack(&v)?;
    let number = |i: usize| v.get(i).and_then(|e| e.as_int()).unwrap_or(0);
    let counts = number(2) >= t.tr.read_version().await?;
    Ok(counts.then(|| (number(0) as u64, number(1) as u64)))
}

async fn hold(t: &mut Txn, key: &[u8], (server, session): LockOwner) -> Result<()> {
    let until = t.tr.read_version().await? + LEASE;
    let mut v = vec![];
    v.put_int(server as i64);
    v.put_int(session as i64);
    v.put_int(until);
    t.set(key, Some(&v));
    Ok(())
}

/// Whether a session would wait for itself if it waited for a name.
async fn is_circle(db: &Database, t: &Txn, name: &str, me: LockOwner) -> Result<bool> {
    let now = t.tr.read_version().await?;
    let mut name = name.to_string();
    let mut seen = HashSet::new();
    while seen.insert(name.clone()) {
        let Some(owner) = owner_of(t, &lock_key(db, &name)).await? else {
            return Ok(false);
        };
        if owner == me {
            return Ok(true);
        }
        let Some(v) = t.tr.get(&wait_key(db, owner)).await? else {
            return Ok(false);
        };
        let v = unpack(&v)?;
        match (
            v.first().and_then(|e| e.as_text()),
            v.get(1).and_then(|e| e.as_int()),
        ) {
            (Some(next), Some(until)) if until >= now => name = next.to_string(),
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// What came of an attempt to get a lock.
enum Attempt {
    Got,
    /// The session would wait for itself.
    Circle,
    /// It is done when the lock changes.
    Taken(fdb::Watch),
}

impl Database {
    /// Gets the lock on a name for a session, see `for_session`, or once more if it has that. It
    /// waits for others for so long, without an end if there is no time. Returns whether it got
    /// the lock. `Failure::Deadlock` tells that it would wait for itself.
    pub async fn lock_name(&self, name: &str, wait: Option<Duration>) -> Result<bool> {
        let me = self.lock_owner();
        if let Some((owner, times)) = self.0.names.held().locks.get_mut(name)
            && *owner == me
        {
            *times += 1;
            return Ok(true);
        }
        let until = wait.and_then(|w| Instant::now().checked_add(w));
        let mut noted = None;
        loop {
            let left = until.map(|u| u.saturating_duration_since(Instant::now()));
            let waits = left != Some(Duration::ZERO);
            match self.try_name(name, me, waits).await? {
                Attempt::Got => {
                    // `try_name` has removed the note.
                    noted.iter_mut().for_each(|n: &mut Note| n.1 = false);
                    self.has_name(name, me);
                    return Ok(true);
                }
                Attempt::Circle => return Err(Failure::Deadlock),
                Attempt::Taken(_) if !waits => return Ok(false),
                Attempt::Taken(change) => {
                    noted.get_or_insert_with(|| Note(self.clone(), true));
                    // The lock can also end without a change, and the note has to be renewed.
                    let time = left.map_or(RENEWAL, |l| l.min(RENEWAL));
                    let stop = self.1.as_ref().map(|r| r.stop.clone()).unwrap_or_default();
                    tokio::select! {
                        () = stop.stopped() => return Err(Failure::Interrupted),
                        // If it cannot be watched, this is a pause.
                        Ok(()) = change => {}
                        () = tokio::time::sleep(time) => {}
                    }
                }
            }
        }
    }

    async fn try_name(&self, name: &str, me: LockOwner, waits: bool) -> Result<Attempt> {
        let (key, note) = (lock_key(self, name), wait_key(self, me));
        // To do it again does no harm if nobody knows whether it was done.
        loop {
            let done = crate::update!(self, t, {
                match owner_of(t, &key).await? {
                    Some(owner) if owner != me => {
                        if waits {
                            if is_circle(self, t, name, me).await? {
                                return Ok(Attempt::Circle);
                            }
                            let mut v = vec![];
                            v.put_text(name);
                            v.put_int(t.tr.read_version().await? + LEASE);
                            t.set(&note, Some(&v));
                        }
                        Ok(Attempt::Taken(t.tr.watch(&key)))
                    }
                    _ => {
                        hold(t, &key, me).await?;
                        t.set(&note, None);
                        Ok(Attempt::Got)
                    }
                }
            });
            match done {
                Err(e) if is_unknown(&e) => {}
                done => return done,
            }
        }
    }

    /// Notes a lock, which is renewed from now on.
    fn has_name(&self, name: &str, me: LockOwner) {
        let mut held = self.0.names.held();
        held.locks.insert(name.to_string(), (me, 1));
        if !std::mem::replace(&mut held.renewing, true) {
            tokio::spawn(renew(Arc::downgrade(&self.0)));
        }
    }

    /// Gives up the lock on a name once. Returns whether the session had it, or nothing if
    /// nobody has.
    pub async fn unlock_name(&self, name: &str) -> Result<Option<bool>> {
        let me = self.lock_owner();
        let left = {
            let mut held = self.0.names.held();
            match held.locks.get_mut(name) {
                Some((owner, times)) if *owner == me => {
                    *times -= 1;
                    let left = *times;
                    if left == 0 {
                        held.locks.remove(name);
                    }
                    Some(left)
                }
                _ => None,
            }
        };
        match left {
            None => return Ok(self.name_owner(name).await?.map(|_| false)),
            Some(0) => {}
            Some(_) => return Ok(Some(true)),
        }
        self.clear_names(me, &[name.to_string()]).await?;
        Ok(Some(true))
    }

    /// Gives up all locks on names of the session. Returns how often it had taken them.
    pub async fn unlock_names(&self) -> Result<u64> {
        let me = self.lock_owner();
        let (mut names, mut n) = (vec![], 0);
        self.0.names.held().locks.retain(|name, (owner, times)| {
            if *owner == me {
                names.push(name.clone());
                n += *times;
            }
            *owner != me
        });
        if !names.is_empty() {
            self.clear_names(me, &names).await?;
        }
        Ok(n)
    }

    /// The session that has the lock on a name.
    pub async fn name_owner(&self, name: &str) -> Result<Option<u64>> {
        let key = lock_key(self, name);
        let owner = crate::update!(self, t, owner_of(t, &key).await)?;
        Ok(owner.map(|o| o.1))
    }

    async fn clear_names(&self, me: LockOwner, names: &[String]) -> Result<()> {
        // The session may have been stopped, but this has to happen.
        let db = Database(self.0.clone(), None);
        loop {
            let done = crate::update!(db, t, {
                for name in names {
                    let key = lock_key(&db, name);
                    if owner_of(t, &key).await? == Some(me) {
                        t.set(&key, None);
                    }
                }
                Ok(())
            });
            match done {
                Err(e) if is_unknown(&e) => {}
                done => return done,
            }
        }
    }

    /// Removes what counts no more.
    pub async fn sweep_names(&self) -> Result<()> {
        let all = KeyRange::below(&key!(self.0.ks, "l"));
        let old = crate::update!(self, t, {
            let now = t.tr.read_version().await?;
            let found = t.stored(&all, 0).await?;
            let until = |v: &[u8]| unpack(v).ok()?.last()?.as_int();
            let old = found
                .into_iter()
                .filter(|(_, v)| until(v).is_none_or(|u| u < now));
            Ok(old.collect::<Vec<_>>())
        })?;
        for some in old.chunks(1000) {
            crate::update!(self, t, {
                for (key, value) in some {
                    if t.tr.get(key).await?.as_deref() == Some(value) {
                        t.set(key, None);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

fn is_unknown(e: &Failure) -> bool {
    e.code() == Some(fdb::Error::COMMIT_UNKNOWN_RESULT)
}

/// The note that a session waits, if it is still there. It is removed when the session stops to
/// wait.
struct Note(Database, bool);

impl Drop for Note {
    fn drop(&mut self) {
        if !self.1 {
            return;
        }
        let (me, db) = (self.0.lock_owner(), Database(self.0.0.clone(), None));
        let key = wait_key(&db, me);
        // Without that it counts for some seconds more.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _: Result<()> = crate::update!(db, t, {
                    t.set(&key, None);
                    Ok(())
                });
            });
        }
    }
}

/// Renews the locks of this server until there are none.
async fn renew(engine: Weak<Engine>) {
    loop {
        tokio::time::sleep(RENEWAL).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let db = Database(engine, None);
        let mine: Vec<(String, LockOwner)> = {
            let mut held = db.0.names.held();
            held.renewing = !held.locks.is_empty();
            if !held.renewing {
                return;
            }
            held.locks.iter().map(|(n, l)| (n.clone(), l.0)).collect()
        };
        for some in mine.chunks(1000) {
            let lost: Result<Vec<&String>> = crate::update!(db, t, {
                let mut lost = vec![];
                for (name, me) in some {
                    let key = lock_key(&db, name);
                    match owner_of(t, &key).await? == Some(*me) {
                        true => hold(t, &key, *me).await?,
                        false => lost.push(name),
                    }
                }
                Ok(lost)
            });
            // If that fails for long, others get the locks.
            for name in lost.unwrap_or_default() {
                let me = some.iter().find(|s| &s.0 == name).map(|s| s.1);
                let mut held = db.0.names.held();
                if held.locks.get(name).map(|l| l.0) == me {
                    held.locks.remove(name);
                }
            }
        }
    }
}
