//! What the transactions of a server were like, and why some began again.

use crate::database::Database;
use crate::failure::Failure;
use fundb_fdb as fdb;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// Numbers of things by size. The first slot has those below `first`, each other one those below
/// twice the bound of the one before, and the last all that are larger.
#[derive(Clone, Copy, Debug)]
pub struct Sizes<const N: usize> {
    pub counts: [u64; N],
    pub sum: u64,
}

impl<const N: usize> Default for Sizes<N> {
    fn default() -> Sizes<N> {
        Sizes {
            counts: [0; N],
            sum: 0,
        }
    }
}

impl<const N: usize> Sizes<N> {
    pub fn count(&mut self, size: u64, first: u64) {
        let n = u64::BITS - (size / first).leading_zeros();
        self.counts[(n as usize).min(N - 1)] += 1;
        self.sum += size;
    }

    pub fn add(&mut self, o: &Sizes<N>) {
        for (to, n) in self.counts.iter_mut().zip(o.counts) {
            *to += n;
        }
        self.sum += o.sum;
    }
}

/// Transactions that have changed something and were committed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Commits {
    /// By the bytes of keys and values, from 1 KiB to 8 MiB. FoundationDB takes 10 MB.
    pub bytes: Sizes<15>,
    /// By milliseconds since the beginning, up to 4096. FoundationDB allows 5 seconds.
    pub millis: Sizes<14>,
}

/// Why a transaction or a statement began again.
pub const REASONS: [&str; 6] = [
    "conflict",
    "deadlock",
    "too_old",
    "row_changed",
    "definition_changed",
    "other",
];

/// The places in `REASONS` of what `Txn::leave` finds.
pub(crate) const ROW_CHANGED: usize = 3;
pub(crate) const DEFINITION_CHANGED: usize = 4;

impl Database {
    /// Adds a transaction of so many bytes.
    pub(crate) fn committed(&self, bytes: usize, time: Duration) {
        self.0.commits.with(|c| {
            c.bytes.count(bytes as u64, 1 << 10);
            c.millis.count(time.as_millis() as u64, 1);
        });
    }

    pub fn commits(&self) -> Commits {
        let mut sum = Commits::default();
        self.0.commits.each(|c| {
            sum.bytes.add(&c.bytes);
            sum.millis.add(&c.millis);
        });
        sum
    }

    pub(crate) fn again(&self, reason: usize) {
        self.0.again[reason].fetch_add(1, Relaxed);
    }

    pub(crate) fn again_after(&self, why: &Failure) {
        self.again(match why {
            Failure::Deadlock => 1,
            _ => match why.code() {
                Some(fdb::Error::NOT_COMMITTED) => 0,
                Some(fdb::Error::TOO_OLD) => 2,
                _ => 5,
            },
        });
    }

    /// How often something began again, for each of `REASONS`.
    pub fn retries(&self) -> [u64; REASONS.len()] {
        std::array::from_fn(|i| self.0.again[i].load(Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let mut s = Sizes::<4>::default();
        for n in [0, 1023, 1024, 2047, 2048, 4095, 4096, 1 << 40] {
            s.count(n, 1024);
        }
        assert_eq!(s.counts, [2, 2, 2, 2]);
    }
}
