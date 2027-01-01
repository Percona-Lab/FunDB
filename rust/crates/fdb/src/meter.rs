//! Counts the memory that reads and transactions take, and limits it.

use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering::Relaxed},
};

use crate::error::{Error, Result};

/// Counts bytes for the transactions that it was given to. A server has one for all, and can have one
/// for each query, with that as its parent.
///
/// Two things are counted:
///
/// - *results*: answers that the caller has or that are on their way, until they are dropped. An
///   answer on its way counts as what it is likely to have.
/// - *kept*: what the C library keeps for a transaction until that ends, which is what was written and
///   what was read, unless it was read with [`Snapshot::once`](crate::Snapshot::once).
///
/// At the limit for results, reads fail with [`Error::Memory`]. Ranges stop reading ahead before that,
/// at three quarters. At the limit for what is kept, reads without conflicts go elsewhere, as with
/// `once`, and the others fail.
#[derive(Debug)]
pub struct Meter {
    results: Gauge,
    kept: Gauge,
    parent: Option<Arc<Meter>>,
}

#[derive(Debug)]
struct Gauge {
    now: AtomicI64,
    peak: AtomicI64,
    limit: AtomicI64,
}

impl Gauge {
    fn new(limit: i64) -> Gauge {
        Gauge {
            now: AtomicI64::new(0),
            peak: AtomicI64::new(0),
            limit: AtomicI64::new(limit),
        }
    }

    fn add(&self, n: i64) -> i64 {
        let now = self.now.fetch_add(n, Relaxed) + n;
        if n > 0 {
            self.note();
        }
        now
    }

    fn note(&self) {
        let now = self.now.load(Relaxed);
        if now > self.peak.load(Relaxed) {
            self.peak.fetch_max(now, Relaxed);
        }
    }
}

impl Default for Meter {
    fn default() -> Meter {
        Meter::new(i64::MAX, i64::MAX)
    }
}

impl Meter {
    /// Returns a meter with limits in bytes. `i64::MAX` is none.
    pub fn new(results: i64, kept: i64) -> Meter {
        Meter {
            results: Gauge::new(results),
            kept: Gauge::new(kept),
            parent: None,
        }
    }

    /// Returns one whose bytes count for the parent too.
    pub fn within(parent: Arc<Meter>, results: i64, kept: i64) -> Meter {
        Meter {
            parent: Some(parent),
            ..Meter::new(results, kept)
        }
    }

    pub fn set_limits(&self, results: i64, kept: i64) {
        self.results.limit.store(results, Relaxed);
        self.kept.limit.store(kept, Relaxed);
    }

    /// Bytes of results now.
    pub fn results(&self) -> i64 {
        self.results.now.load(Relaxed)
    }

    /// The most that there have been.
    pub fn most_results(&self) -> i64 {
        self.results.peak.load(Relaxed)
    }

    /// Bytes that the C library keeps now.
    pub fn kept(&self) -> i64 {
        self.kept.now.load(Relaxed)
    }

    pub fn most_kept(&self) -> i64 {
        self.kept.peak.load(Relaxed)
    }

    fn chain(&self) -> impl Iterator<Item = &Meter> {
        std::iter::successors(Some(self), |m| m.parent.as_deref())
    }

    /// Counts bytes of results if that is within the limits.
    pub(crate) fn take(&self, n: i64) -> Result<()> {
        for m in self.chain() {
            let limit = m.results.limit.load(Relaxed);
            if m.results.now.fetch_add(n, Relaxed) + n > limit {
                // Those up to here have been counted.
                for done in self.chain() {
                    done.results.add(-n);
                    if std::ptr::eq(done, m) {
                        break;
                    }
                }
                return Err(Error::Memory(limit));
            }
        }
        self.chain().for_each(|m| m.results.note());
        Ok(())
    }

    pub(crate) fn give(&self, n: i64) {
        self.chain().for_each(|m| _ = m.results.add(-n));
    }

    /// Tells whether to read ahead.
    pub(crate) fn roomy(&self) -> bool {
        self.chain().all(|m| {
            let limit = m.results.limit.load(Relaxed);
            m.results() <= limit - limit / 4
        })
    }

    pub(crate) fn keep(&self, n: i64) {
        self.chain().for_each(|m| _ = m.kept.add(n));
    }

    /// Returns the limit if the C library keeps more.
    pub(crate) fn full(&self) -> Option<i64> {
        self.chain().find_map(|m| {
            let limit = m.kept.limit.load(Relaxed);
            (m.kept() > limit).then_some(limit)
        })
    }
}

/// Bytes of a result that a meter counts for as long as this exists.
#[derive(Debug)]
pub(crate) struct Charge {
    meter: Option<Arc<Meter>>,
    bytes: i64,
}

impl Charge {
    pub(crate) const NONE: Charge = Charge {
        meter: None,
        bytes: 0,
    };

    pub(crate) fn new(meter: &Arc<Meter>, bytes: i64) -> Result<Charge> {
        meter.take(bytes)?;
        Ok(Charge {
            meter: Some(meter.clone()),
            bytes,
        })
    }

    /// Changes the number of bytes. Less than was expected stays as it is if it is not much.
    pub(crate) fn resize(&mut self, bytes: i64) -> Result<()> {
        let Some(m) = &self.meter else { return Ok(()) };
        if bytes > self.bytes {
            m.take(bytes - self.bytes)?;
        } else if self.bytes - bytes > 1024 {
            m.give(self.bytes - bytes);
        } else {
            return Ok(());
        }
        self.bytes = bytes;
        Ok(())
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        if let Some(m) = &self.meter {
            m.give(self.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        let all = Arc::new(Meter::new(100, 50));
        let one = Arc::new(Meter::within(all.clone(), 60, i64::MAX));
        let mut a = Charge::new(&one, 40).unwrap();
        assert!(matches!(Charge::new(&one, 21), Err(Error::Memory(60))));
        let b = Charge::new(&all, 50).unwrap();
        assert!(matches!(Charge::new(&one, 11), Err(Error::Memory(100))));
        assert!(!one.roomy());
        assert_eq!((one.results(), all.results()), (40, 90));
        assert!(a.resize(51).is_err());
        drop(b);
        a.resize(60).unwrap();
        assert_eq!(
            (one.results(), all.results(), all.most_results()),
            (60, 60, 90)
        );
        drop(a);
        assert_eq!((one.results(), all.results()), (0, 0));
        one.keep(51);
        assert_eq!(one.full(), Some(50));
        one.keep(-51);
        assert_eq!(one.full(), None);
    }
}
