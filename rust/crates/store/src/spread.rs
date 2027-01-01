//! Numbers that many threads change and few read.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

/// Something that has a part for each thread once threads get into each other's way, and only one
/// until then. A thread nearly always finds its part free and in the cache of its processor.
#[derive(Debug, Default)]
pub struct Spread<T> {
    first: Mutex<T>,
    more: OnceLock<Box<[Line<T>]>>,
    /// How often a thread had to wait for the first part.
    waits: AtomicU32,
}

/// A part with cache lines of its own.
#[derive(Debug, Default)]
#[repr(align(128))]
struct Line<T>(Mutex<T>);

/// After so many waits there is a part for each thread.
const WAITS: u32 = 8;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many threads run at the same time.
fn threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// A number for this thread.
fn thread() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local!(static NUMBER: Cell<usize> = const { Cell::new(usize::MAX) });
    NUMBER.with(|n| {
        if n.get() == usize::MAX {
            n.set(NEXT.fetch_add(1, Relaxed));
        }
        n.get()
    })
}

impl<T: Default> Spread<T> {
    /// One with a part for each thread from the start.
    pub fn wide() -> Spread<T> {
        let s = Spread::default();
        s.parts();
        s
    }

    fn parts(&self) -> &[Line<T>] {
        let line = |_| Line::default();
        self.more.get_or_init(|| (0..threads()).map(line).collect())
    }

    /// Changes the part of this thread.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        if let Some(parts) = self.more.get() {
            return f(&mut lock(&parts[thread() % parts.len()].0));
        }
        let mut part = match self.first.try_lock() {
            Ok(p) => p,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => {
                if self.waits.fetch_add(1, Relaxed) >= WAITS {
                    self.parts();
                }
                lock(&self.first)
            }
        };
        f(&mut part)
    }

    /// Looks at all parts, one after the other.
    pub fn each(&self, mut f: impl FnMut(&mut T)) {
        f(&mut lock(&self.first));
        for p in self.more.get().into_iter().flatten() {
            f(&mut lock(&p.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_everything() {
        for s in [Spread::<u64>::default(), Spread::wide()] {
            std::thread::scope(|t| {
                for _ in 0..8 {
                    t.spawn(|| (0..100_000).for_each(|_| s.with(|n| *n += 1)));
                }
            });
            let mut sum = 0;
            s.each(|n| sum += *n);
            assert_eq!(sum, 800_000);
        }
    }
}
