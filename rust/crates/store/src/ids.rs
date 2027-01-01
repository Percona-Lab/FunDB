//! Numbers of AUTO_INCREMENT and of sequences.
//!
//! A server reserves a block of them at a time, in a transaction of its own. So statements that
//! take numbers do not conflict, and numbers are not used again if a statement fails.

use crate::catalog::Sequence;
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::table::Table;
use crate::txn::Txn;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// How many numbers of AUTO_INCREMENT a server reserves at a time. What it has not used when it
/// stops is lost, so this is not for speed alone: a thousand inserts share the wait for one
/// commit.
const BLOCK: u64 = 1000;

/// The same for ids of tables, of which there is less need.
const OBJECTS: u64 = 10;

/// What is left of the last block for a table: from the first number to before the second.
#[derive(Default)]
struct Block {
    next: u64,
    end: u64,
}

/// The blocks that a server has, by the keys of their counters.
#[derive(Default)]
pub(crate) struct Blocks(Mutex<HashMap<Vec<u8>, Arc<tokio::sync::Mutex<Block>>>>);

/// From how many blocks on those of tables that are gone are looked for.
const MANY_BLOCKS: usize = 1000;

impl Blocks {
    fn get(&self, key: &[u8]) -> Arc<tokio::sync::Mutex<Block>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(b) = all.get(key) {
            return b.clone();
        }
        all.entry(key.to_vec()).or_default().clone()
    }

    /// Forgets blocks that no table of the catalog has, if there are very many.
    fn tidy(&self, db: &Database) {
        let Some(c) = db.cached_catalog() else { return };
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() < MANY_BLOCKS + 2 * c.tables() {
            return;
        }
        let tables = c.schemas.values().flat_map(|s| s.tables.values());
        let known: std::collections::HashSet<&[u8]> = tables
            .flat_map(|t| t.auto.iter().chain(&t.row_ids))
            .map(|(_, key)| &key[..])
            .collect();
        let objects = db.0.ks.next_id();
        all.retain(|k, b| *k == objects || known.contains(&k[..]) || Arc::strong_count(b) > 1);
    }
}

/// Which counter of a table: that of AUTO_INCREMENT, or of the hidden key if it has both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    Auto,
    Hidden,
}

fn counter_key(t: &Table, which: Counter, db: &Database) -> Vec<u8> {
    match (which, &t.auto, &t.row_ids) {
        (Counter::Auto, Some((_, key)), _) | (Counter::Hidden, _, Some((_, key))) => key.clone(),
        // A sequence has no column for it.
        _ => db.0.ks.auto_increment(t.def.id),
    }
}

fn number(b: Option<&[u8]>) -> u64 {
    b.and_then(|b| b.try_into().ok())
        .map_or(1, u64::from_be_bytes)
}

impl Database {
    fn block_of(t: &Table) -> u64 {
        t.def
            .sequence
            .as_ref()
            .map_or(BLOCK, |s| s.cache.max(1) as u64)
    }

    /// Reserves `n` numbers in a row and returns the first one. They stay reserved if the
    /// statement fails.
    pub async fn take_numbers(&self, t: &Table, which: Counter, n: u64) -> Result<u64> {
        let key = counter_key(t, which, self);
        self.take(&key, Self::block_of(t), n).await
    }

    /// Returns the first of `n` ids for new tables and their parts. No other object of the
    /// instance has had them.
    pub(crate) async fn new_ids(&self, n: u64) -> Result<i64> {
        let first = self.take(&self.0.ks.next_id(), OBJECTS, n).await?;
        Ok(first as i64)
    }

    async fn take(&self, key: &[u8], size: u64, n: u64) -> Result<u64> {
        let block = self.0.blocks.get(key);
        let mut b = block.lock().await;
        let left = b.end - b.next;
        if left < n {
            let more = (n - left).max(size);
            let (first, end) = self.reserve(key, 0, more, n).await?;
            // The rest of the old block is good only if the new one continues it.
            if first != b.end || b.end == 0 {
                b.next = first;
            }
            b.end = end;
            self.0.blocks.tidy(self);
            if b.end - b.next < n {
                return Err(Failure::NoNumbers);
            }
        }
        let first = b.next;
        b.next += n;
        Ok(first)
    }

    /// Makes later numbers larger than one that a statement has given itself.
    pub async fn note_number(&self, t: &Table, which: Counter, id: u64) -> Result<()> {
        let key = counter_key(t, which, self);
        let block = self.0.blocks.get(&key);
        let mut b = block.lock().await;
        // Nobody gets the largest one, which ends the range of the last block.
        if id < b.next || id == u64::MAX {
            return Ok(());
        }
        if id < b.end {
            b.next = id + 1;
            return Ok(());
        }
        let (next, end) = self.reserve(&key, id + 1, Self::block_of(t), 0).await?;
        *b = Block { next, end };
        Ok(())
    }

    /// Moves a counter past a block that begins at `least` or later. If the block may not adjoin
    /// what the caller has, `whole` is the smallest one that is enough by itself.
    async fn reserve(&self, key: &[u8], least: u64, size: u64, whole: u64) -> Result<(u64, u64)> {
        crate::update!(self, t, {
            let stored = number(t.tr.get(key).await?.as_deref());
            let first = stored.max(least).max(1);
            let end = first.saturating_add(size.max(whole));
            t.set(key, Some(&end.to_be_bytes()));
            Ok((first, end))
        })
    }

    /// Makes `id` the next number, on this server at once and on others when they have used what
    /// they reserved. It returns false if that one was already given away or reserved.
    pub async fn advance_numbers(&self, t: &Table, which: Counter, id: u64) -> Result<bool> {
        let key = counter_key(t, which, self);
        let block = self.0.blocks.get(&key);
        let mut b = block.lock().await;
        if b.next < b.end {
            if id < b.next {
                return Ok(false);
            }
            if id <= b.end {
                b.next = id;
                return Ok(true);
            }
        }
        let moved = crate::update!(self, t, {
            let moved = id >= number(t.tr.get(&key).await?.as_deref());
            if moved {
                t.set(&key, Some(&id.to_be_bytes()));
            }
            Ok(moved)
        })?;
        if moved {
            *b = Block::default();
        }
        Ok(moved)
    }

    /// Returns from where on numbers of a counter are free if this server does not take any more
    /// of them. `stored` is what the counter has.
    pub(crate) async fn first_free(&self, key: &[u8], stored: u64) -> u64 {
        let block = self.0.blocks.get(key);
        let b = block.lock().await;
        match b.next < b.end && b.end == stored {
            true => b.next,
            false => stored,
        }
    }

    /// Returns the number that a row of this server would get next.
    pub async fn next_number(&self, t: &mut Txn, of: &Table, which: Counter) -> Result<u64> {
        let key = counter_key(of, which, self);
        let block = self.0.blocks.get(&key);
        let b = block.lock().await;
        if b.next < b.end {
            return Ok(b.next);
        }
        Ok(number(t.tr.snapshot().get(&key).await?.as_deref()))
    }

    /// Returns the first number that no server has reserved.
    pub async fn stored_number(&self, t: &mut Txn, of: &Table, which: Counter) -> Result<u64> {
        let key = counter_key(of, which, self);
        Ok(number(t.tr.snapshot().get(&key).await?.as_deref()))
    }
}

impl Sequence {
    /// How often it can go on from a value until it reaches the end.
    pub fn steps(&self, from: i64) -> u64 {
        if self.increment > 0 {
            (self.max as u64).wrapping_sub(from as u64) / self.increment as u64
        } else {
            (from as u64).wrapping_sub(self.min as u64) / self.increment.unsigned_abs().max(1)
        }
    }

    /// Returns the value with a number, which begins at 1, or nothing if the sequence has run out
    /// by then.
    pub fn value(&self, number: u64) -> Option<i64> {
        let at = |from: i64, n: u64| from.wrapping_add((n as i64).wrapping_mul(self.increment));
        let mut n = number.checked_sub(1)?;
        // Or it had run out when it was changed.
        if (self.min..=self.max).contains(&self.origin) {
            let first = self.steps(self.origin);
            if n <= first {
                return Some(at(self.origin, n));
            }
            n -= first + 1;
        }
        if !self.cycle {
            return None;
        }
        let begin = if self.increment < 0 {
            self.max
        } else {
            self.min
        };
        if let Some(all) = self.steps(begin).checked_add(1) {
            n %= all;
        }
        Some(at(begin, n))
    }

    /// Returns the number of the first value that comes after `v`, or with `itself` that is not
    /// before it. It is nothing if `v` is outside the range.
    pub fn after(&self, v: i64, itself: bool) -> Option<u64> {
        if !(self.min..=self.max).contains(&v) {
            return None;
        }
        let distance = if self.increment > 0 && v >= self.origin {
            (v as u64).wrapping_sub(self.origin as u64)
        } else if self.increment < 0 && v <= self.origin {
            (self.origin as u64).wrapping_sub(v as u64)
        } else {
            return Some(1);
        };
        let step = self.increment.unsigned_abs();
        let more = (distance % step != 0 || !itself) as u64;
        Some(distance / step + more + 1)
    }
}

impl crate::ddl::Ddl<'_> {
    /// The next number of the counter with a key, for a table that replaces the one that has it.
    pub(crate) async fn free_number(&mut self, key: &[u8]) -> Result<u64> {
        let t = self.txn();
        match t.tr.get(key).await? {
            None => Ok(1),
            Some(b) => Ok(t.db.first_free(key, number(Some(&b))).await),
        }
    }
}
