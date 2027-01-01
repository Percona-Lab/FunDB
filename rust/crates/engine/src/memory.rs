//! Accounts for memory.
//!
//! Each statement has one, above it is that of the session, and above that the one of the server.
//! Whoever wants to keep something takes its size from the account first, which fails if one of
//! them has reached its limit.

use crate::error::{Error, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};

/// An account takes this much at a time from the one above, so that small statements do not all
/// write to the same place.
const STEP: i64 = 64 << 10;

/// Counts memory and limits it.
#[derive(Debug)]
pub struct Account {
    name: &'static str,
    used: AtomicI64,
    /// The highest value of `used` so far.
    most: AtomicI64,
    /// 0 for none.
    limit: AtomicI64,
    /// What was taken from the account above.
    taken: AtomicI64,
    above: Option<Arc<Account>>,
}

impl Account {
    /// The account that is above all others.
    pub fn top(name: &'static str, limit: i64) -> Arc<Account> {
        Arc::new(Self::of(name, limit, None))
    }

    pub fn below(above: &Arc<Account>, name: &'static str, limit: i64) -> Arc<Account> {
        Arc::new(Self::of(name, limit, Some(above.clone())))
    }

    fn of(name: &'static str, limit: i64, above: Option<Arc<Account>>) -> Account {
        Account {
            name,
            used: AtomicI64::new(0),
            most: AtomicI64::new(0),
            limit: AtomicI64::new(limit),
            taken: AtomicI64::new(0),
            above,
        }
    }

    pub fn used(&self) -> i64 {
        self.used.load(Relaxed)
    }

    pub fn most(&self) -> i64 {
        self.most.load(Relaxed)
    }

    /// The most bytes, or 0 if that is not limited.
    pub fn limit(&self) -> i64 {
        self.limit.load(Relaxed)
    }

    pub fn set_limit(&self, limit: i64) {
        self.limit.store(limit, Relaxed);
    }

    /// Takes `n` bytes, or nothing if that fails.
    pub fn take(&self, n: i64) -> Result<()> {
        let used = self.used.fetch_add(n, Relaxed) + n;
        let limit = self.limit.load(Relaxed);
        if limit > 0 && used > limit {
            self.used.fetch_sub(n, Relaxed);
            return Err(Error::Memory(self.name));
        }
        self.most.fetch_max(used, Relaxed);
        if let Some(above) = &self.above {
            let lacking = used - self.taken.load(Relaxed);
            if lacking > 0 {
                let more = (lacking + STEP - 1) / STEP * STEP;
                if let Err(e) = above.take(more) {
                    self.used.fetch_sub(n, Relaxed);
                    return Err(e);
                }
                self.taken.fetch_add(more, Relaxed);
            }
        }
        Ok(())
    }

    /// Whether less than half is in use, here and in the accounts above.
    pub fn has_room(&self) -> bool {
        let limit = self.limit();
        (limit <= 0 || self.used() < limit / 2)
            && self.above.as_ref().is_none_or(|a| a.has_room())
    }

    /// Gives `n` bytes back.
    pub fn give(&self, n: i64) {
        self.used.fetch_sub(n, Relaxed);
    }

    /// Gives what is not in use back to the account above.
    pub fn settle(&self) {
        if let Some(above) = &self.above {
            let spare = (self.taken.load(Relaxed) - self.used().max(0)) / STEP * STEP;
            if spare > 0 {
                self.taken.fetch_sub(spare, Relaxed);
                above.give(spare);
            }
        }
    }
}

impl Drop for Account {
    fn drop(&mut self) {
        if let Some(above) = &self.above {
            above.give(self.taken.load(Relaxed));
        }
    }
}

/// Bytes taken from an account, which get them back when this is dropped.
#[derive(Debug)]
pub struct Charge {
    account: Arc<Account>,
    bytes: i64,
}

impl Charge {
    pub fn new(account: &Arc<Account>) -> Charge {
        Charge {
            account: account.clone(),
            bytes: 0,
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes as usize
    }

    /// Changes the charge to `bytes`. It can always become smaller.
    pub fn set(&mut self, bytes: usize) -> Result<()> {
        let more = bytes as i64 - self.bytes;
        if more > 0 {
            self.account.take(more)?;
        } else {
            self.account.give(-more);
        }
        self.bytes = bytes as i64;
        Ok(())
    }

    pub fn add(&mut self, bytes: usize) -> Result<()> {
        self.set(self.bytes() + bytes)
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.account.give(self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_at_each_level() {
        let server = Account::top("server", 1 << 20);
        let session = Account::below(&server, "session", 900 << 10);
        let a = Account::below(&session, "statement", 800 << 10);
        let b = Account::below(&session, "statement", 800 << 10);
        let mut x = Charge::new(&a);
        x.set(700 << 10).unwrap();
        assert!(matches!(x.set(801 << 10), Err(Error::Memory("statement"))));
        assert_eq!(x.bytes(), 700 << 10);
        let mut y = Charge::new(&b);
        assert!(matches!(y.add(300 << 10), Err(Error::Memory("session"))));
        y.add(100 << 10).unwrap();
        drop((x, a));
        y.add(300 << 10).unwrap();
        assert!(server.used() >= 400 << 10);
        drop((y, b, session));
        assert_eq!(server.used(), 0);
    }
}
