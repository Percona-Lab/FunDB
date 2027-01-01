//! A cache with a limit in bytes, which all sessions share.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

/// How many parts there are, each with a lock of its own.
const PARTS: usize = 16;

struct Entry<V> {
    value: Arc<V>,
    size: usize,
    /// It was used since the last look at it.
    used: AtomicBool,
}

struct Part<K, V> {
    map: HashMap<Arc<K>, Entry<V>, foldhash::fast::RandomState>,
    /// The keys in the order in which they are looked at to make room.
    line: std::collections::VecDeque<Arc<K>>,
    size: usize,
}

/// Keeps what was used lately. What an entry takes is up to who adds it.
pub struct Cache<K, V> {
    parts: Vec<Mutex<Part<K, V>>>,
    hasher: foldhash::fast::RandomState,
    /// Of each part.
    limit: usize,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl<K: Hash + Eq, V> Cache<K, V> {
    pub fn new(limit: usize) -> Cache<K, V> {
        let part = || Part {
            map: HashMap::default(),
            line: Default::default(),
            size: 0,
        };
        Cache {
            parts: (0..PARTS).map(|_| Mutex::new(part())).collect(),
            hasher: Default::default(),
            limit: limit / PARTS,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    fn part<Q: Hash + ?Sized>(&self, k: &Q) -> std::sync::MutexGuard<'_, Part<K, V>> {
        let n = self.hasher.hash_one(k) >> 32;
        self.parts[n as usize % PARTS]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> Option<Arc<V>>
    where
        Arc<K>: Borrow<Q>,
    {
        let part = self.part(k);
        let Some(e) = part.map.get(k) else {
            self.misses.fetch_add(1, Relaxed);
            return None;
        };
        self.hits.fetch_add(1, Relaxed);
        e.used.store(true, Relaxed);
        Some(e.value.clone())
    }

    /// Adds or replaces an entry of some size in bytes. One that is too large is not kept.
    pub fn put(&self, k: K, value: Arc<V>, size: usize) {
        if size > self.limit {
            return;
        }
        let k = Arc::new(k);
        let mut part = self.part(&*k);
        let entry = Entry {
            value,
            size,
            // What is replaced was used.
            used: AtomicBool::new(part.map.contains_key(&k)),
        };
        part.size += size;
        match part.map.insert(k.clone(), entry) {
            Some(old) => part.size -= old.size,
            None => part.line.push_back(k),
        }
        while part.size > self.limit {
            let Some(k) = part.line.pop_front() else {
                break;
            };
            let used = part
                .map
                .get(&k)
                .is_some_and(|e| e.used.swap(false, Relaxed));
            if used {
                part.line.push_back(k);
            } else if let Some(e) = part.map.remove(&k) {
                part.size -= e.size;
            }
        }
    }

    pub fn clear(&self) {
        for p in &self.parts {
            let mut p = p.lock().unwrap_or_else(PoisonError::into_inner);
            p.map.clear();
            p.line.clear();
            p.size = 0;
        }
    }

    /// The bytes that all entries take.
    pub fn size(&self) -> usize {
        let of = |p: &Mutex<Part<K, V>>| p.lock().unwrap_or_else(PoisonError::into_inner).size;
        self.parts.iter().map(of).sum()
    }

    /// How often something was there, and how often not.
    pub fn uses(&self) -> (u64, u64) {
        (self.hits.load(Relaxed), self.misses.load(Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_is_used() {
        let c: Cache<u64, u64> = Cache::new(16 * 100);
        for i in 0..10_000 {
            c.put(i, Arc::new(i), 10);
            assert_eq!(c.get(&0).as_deref(), Some(&0), "after {i}");
        }
        assert!(c.size() <= 1600);
        c.put(0, Arc::new(7), 20);
        assert_eq!(c.get(&0).as_deref(), Some(&7));
        c.put(1, Arc::new(1), 101);
        assert!(c.size() <= 1600);
        c.clear();
        assert_eq!((c.size(), c.get(&0)), (0, None));
    }
}
