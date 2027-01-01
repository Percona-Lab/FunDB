//! Locks of whole tables, for LOCK TABLES.
//!
//! They are in the definition of the table, so that the statements of all servers see them
//! without another read, and transactions that have used the table before cannot commit what goes
//! against a new one: LOCK TABLES does not wait for them, they fail. Statements that are not
//! allowed wait for the definition without the lock, and so do changes of the definition. These
//! are next when the table is free: they note in the definition that they wait, so that nobody
//! writes the table before they have changed it. Tools that replace a table by a copy need that.
//!
//! A server whose sessions have locks gives signs of life. Once there are none, another one
//! removes the locks, see `house.rs`.
//!
//! ```text
//! (ks, "k")            read and written by everybody who changes locks
//! (ks, "k", server)    sign of life
//! ```

use crate::catalog::{self, TableLock};
use crate::database::{Database, Engine};
use crate::ddl::{Ddl, Patience, TableName};
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::Keyspace;
use crate::pieces::sign;
use crate::schemas::Catalog;
use crate::table::Table;
use crate::txn::Txn;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Weak};
use std::time::Duration;

/// How often a server gives a sign.
const SIGNS: Duration = Duration::from_secs(3);

/// Who has locks: a server and one of its sessions.
pub type LockOwner = (u64, u64);

/// Where a server has its sign.
pub(crate) fn sign_key(ks: &Keyspace, server: u64) -> Vec<u8> {
    key!(ks, "k", server as i64)
}

impl TableLock {
    pub(crate) fn owner(&self) -> LockOwner {
        (self.server, self.session)
    }
}

impl catalog::Table {
    /// The lock that a session has, and whether it may write then.
    pub fn lock_of(&self, me: LockOwner) -> Option<bool> {
        let own = self.locks.iter().find(|l| l.owner() == me && !l.waits);
        own.map(|l| l.write)
    }

    /// Whether others keep a session from reading or writing the table.
    pub fn is_locked_for(&self, me: LockOwner, write: bool) -> bool {
        let others = self.locks.iter().filter(|l| l.owner() != me);
        let mut others = others.peekable();
        others.peek().is_some() && {
            let mine = self.lock_of(me).is_some();
            others.any(|l| match l.waits {
                true => !mine,
                false => write || l.write,
            })
        }
    }

    /// Whether others keep a session from changing the definition.
    pub(crate) fn is_kept_from(&self, me: LockOwner) -> bool {
        self.locks.iter().any(|l| l.owner() != me && !l.waits)
    }

    /// Whether it is the same as before for a session that may have written it: who has locked it
    /// does not matter if that is not in its way.
    pub(crate) fn is_as_before(&self, before: &catalog::Table, me: LockOwner) -> bool {
        let bare = |t: &catalog::Table| {
            let mut t = t.clone();
            t.locks.clear();
            t.brake = 0;
            t
        };
        self == before || !self.is_locked_for(me, true) && bare(self) == bare(before)
    }
}

impl Txn {
    pub(crate) fn lock_owner(&self) -> LockOwner {
        (self.db.0.id, self.settings.session)
    }

    /// Fails if somebody else has locked a table that the statement has read.
    pub(crate) fn check_table_locks(&self) -> Result<()> {
        let me = self.lock_owner();
        let of = self.statement.using.iter();
        let mut locked = of.filter(|t| t.def.is_locked_for(me, false));
        match locked.next() {
            Some(t) => Err(Failure::Locked(t.clone(), false)),
            None => Ok(()),
        }
    }
}

impl Ddl<'_> {
    /// Changes the locks of a table without a conflict with transactions that use it. Those who
    /// change locks conflict with each other.
    fn put_locks(&mut self, t: &Table, locks: Vec<TableLock>, announce: bool) -> Result<()> {
        let all = key!(self.keyspace(), "k");
        self.rely_on(&all)?;
        self.txn().tr.add_write_conflict_key(&all)?;
        let name = (&t.schema[..], &t.name[..]);
        // The definition is still the one that is changed here.
        self.any_table(name)?;
        let def = catalog::Table {
            locks,
            ..(*t.def).clone()
        };
        match announce {
            true => self.put_table(name, &def),
            false => self.put_table_quietly(name, &def),
        }
    }

    fn give_sign(&mut self, server: u64) {
        let key = sign_key(self.keyspace(), server);
        self.txn().set(&key, Some(&sign(&[])));
    }

    /// Removes the locks that `gone` tells.
    pub(crate) fn unlock_tables(&mut self, gone: impl Fn(&TableLock) -> bool) -> Result<()> {
        let c = self.catalog().clone();
        for t in c.schemas.values().flat_map(|s| s.tables.values()) {
            if t.def.locks.iter().any(&gone) {
                let mut left = t.def.locks.clone();
                left.retain(|l| !gone(l));
                self.put_locks(t, left, false)?;
            }
        }
        Ok(())
    }
}

impl Database {
    /// The owner of the locks that this one takes, see `for_session`.
    pub fn lock_owner(&self) -> LockOwner {
        (self.0.id, self.1.as_ref().map_or(0, |r| r.session))
    }

    /// Locks tables for a session, all at once, for reading only or for writing too. It waits
    /// for others who have them. Tables that the session had before are free then.
    pub async fn lock_tables(&self, tables: &[(TableName<'_>, bool)]) -> Result<()> {
        let me = self.lock_owner();
        self.give_signs();
        crate::change!(self, d, {
            d.unlock_tables(|l| l.owner() == me)?;
            let mut done = BTreeSet::new();
            for &(name, _) in tables {
                if !done.insert(name) {
                    continue;
                }
                let write = tables.iter().any(|t| t.0 == name && t.1);
                let t = d.any_table(name)?;
                let mut def = (*t.def).clone();
                def.locks.retain(|l| l.owner() != me);
                if def.is_busy() || def.is_locked_for(me, write) {
                    return Err(Failure::TableBusy);
                }
                def.locks.push(TableLock {
                    server: me.0,
                    session: me.1,
                    write,
                    waits: false,
                });
                d.put_locks(&t, def.locks, true)?;
            }
            d.give_sign(me.0);
            Ok(())
        })
    }

    /// Notes that a session waits to change a table that others have locked.
    async fn wait_in_line(&self, t: &Table) -> Result<()> {
        let me = self.lock_owner();
        self.give_signs();
        crate::update!(self, txn, {
            let mut d = Ddl::new(txn).await?;
            let now = match d.any_table((&t.schema, &t.name)) {
                Ok(now) if now.def.is_kept_from(me) => now,
                Ok(_) | Err(Failure::NoTable) => return Ok(()),
                Err(e) => return Err(e),
            };
            if !now.def.locks.iter().any(|l| l.owner() == me) {
                let mut locks = now.def.locks.clone();
                locks.push(TableLock {
                    server: me.0,
                    session: me.1,
                    write: true,
                    waits: true,
                });
                d.put_locks(&now, locks, false)?;
                d.give_sign(me.0);
                d.announce()?;
            }
            Ok(())
        })
    }

    fn give_signs(&self) {
        if !self.0.signs.swap(true, Relaxed) {
            tokio::spawn(signs(Arc::downgrade(&self.0)));
        }
    }

    /// Gives up all tables of a session.
    pub async fn unlock_tables(&self) -> Result<()> {
        let me = self.lock_owner();
        // The session may have been stopped, but this has to happen.
        let db = Database(self.0.clone(), None);
        crate::change!(db, d, {
            let before = d.catalog().clone();
            d.unlock_tables(|l| l.owner() == me && !l.waits)?;
            let others = |l: &TableLock| l.server == me.0 && l.owner() != me;
            let all = before.schemas.values().flat_map(|s| s.tables.values());
            let all: Vec<_> = all.flat_map(|t| &t.def.locks).collect();
            if !all.is_empty() && !all.into_iter().any(others) {
                let key = sign_key(d.keyspace(), me.0);
                d.txn().set(&key, None);
            }
            Ok(())
        })
    }
}

/// The place in the line of somebody who changes definitions, see the `change` macro.
#[doc(hidden)]
pub struct Line {
    db: Database,
    patience: Patience,
    /// It is noted somewhere that it waits.
    noted: bool,
}

impl Database {
    #[doc(hidden)]
    pub fn line(&self) -> Line {
        Line {
            db: self.clone(),
            patience: self.patience(),
            noted: false,
        }
    }
}

impl Line {
    /// Waits a little for others who keep it from a change.
    pub async fn wait(&mut self, why: &Failure) -> Result<()> {
        if let Failure::Locked(t, _) = why {
            self.noted = true;
            self.db.wait_in_line(t).await?;
        }
        if let Failure::LargeBusy(id) = why {
            // Somebody waits for it, so it may be noticed.
            self.db.help_large(*id).await?;
        }
        self.patience.wait().await
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if !self.noted {
            return;
        }
        let (me, db) = (self.db.lock_owner(), Database(self.db.0.clone(), None));
        let gone = move |l: &TableLock| l.owner() == me && l.waits;
        // If the server ends first, others do it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _: Result<()> = crate::update!(db, t, {
                    let mut d = Ddl::new(t).await?;
                    d.unlock_tables(gone)?;
                    d.announce()
                });
            });
        }
    }
}

fn has_locks(c: &Catalog, server: u64) -> bool {
    let mut all = c.schemas.values().flat_map(|s| s.tables.values());
    all.any(|t| t.def.locks.iter().any(|l| l.server == server))
}

/// Gives signs of life while sessions of the server have locks.
async fn signs(engine: Weak<Engine>) {
    loop {
        tokio::time::sleep(SIGNS).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let db = Database(engine, None);
        // If that fails for long, others take the locks away.
        let _: Result<()> = crate::update!(db, t, {
            if has_locks(&*t.catalog().await?, db.0.id) {
                t.set(&sign_key(db.keyspace(), db.0.id), Some(&sign(&[])));
            }
            Ok(())
        });
    }
}
