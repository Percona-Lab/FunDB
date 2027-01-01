//! The number of rows of a table.
//!
//! Transactions change it by adding to it, which FoundationDB does without a conflict, so inserts
//! into one table do not wait for each other. The number is the sum over several keys, of which a
//! transaction picks one, so that no single key has to take all of it. Each part of a table has
//! its own.

use crate::Error;
use crate::catalog::Counting;
use crate::failure::Result;
use crate::keys::KeyRange;
use crate::table::Table;
use crate::txn::{Change, Txn};
use fundb_fdb as fdb;
use std::sync::Arc;

/// How many keys a number has. More of them would take longer to add up, and fewer have to take
/// more changes each.
const SLOTS: u64 = 16;

/// Adds up the numbers of a part.
pub(crate) fn sum(all: &fdb::Collected) -> Result<i64, Error> {
    let number = |v: &[u8]| v.try_into().map(i64::from_le_bytes);
    let all = all.iter().map(|kv| number(kv.value));
    all.sum::<Result<i64, _>>()
        .map_err(|_| Error::Corrupt("count"))
}

/// What a transaction adds to the number of rows of a part.
#[derive(Clone)]
pub(crate) struct Tally {
    part: i64,
    rows: i64,
}

impl Txn {
    /// Counts a row that was added or removed, or with sign -1 takes that back.
    pub(crate) fn tally(&mut self, c: &Change, sign: i64) {
        if c.added == 0 || c.table.def.counting != Counting::Counted {
            return; // counting the rows of older tables will begin here
        }
        let part = c.table.parts[c.part as usize].id;
        let rows = sign * c.added as i64;
        match self.tallies.iter_mut().rev().find(|t| t.part == part) {
            Some(t) => t.rows += rows,
            None => self.tallies.push(Tally { part, rows }),
        }
    }

    /// Writes the numbers, as part of the commit.
    pub(crate) fn add_tallies(&mut self) {
        for t in self.tallies.iter().filter(|t| t.rows != 0) {
            // It only has to be different for transactions at the same time.
            let slot = self.holder.id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
            let key = self.db.0.ks.count(t.part, (slot % SLOTS) as i64);
            self.tr.add(&key, &t.rows.to_le_bytes());
        }
    }

    /// Returns how many rows a scan would find that is not locking, for some parts of a table or
    /// all. It is nothing if only a scan can tell.
    pub async fn count(&mut self, t: &Arc<Table>, parts: Option<&[usize]>) -> Result<Option<i64>> {
        // After `refresh` there is no telling which of the transaction's changes make a
        // difference to the older snapshot.
        if t.def.counting != Counting::Counted || self.split.is_some() {
            return Ok(None);
        }
        self.depend_on(t);
        self.plain = true;
        let ids: Vec<i64> = match parts {
            Some(list) => list.iter().map(|&p| t.parts[p].id).collect(),
            None => t.parts.iter().map(|p| p.id).collect(),
        };
        let view = self.tr.snapshot();
        let mut rows = 0;
        for some in ids.chunks(100) {
            let reads: Vec<_> = some
                .iter()
                .map(|&id| {
                    let r = KeyRange::below(&crate::key!(self.db.0.ks, "c", id));
                    view.get_range(&r.begin, &r.end, fdb::RangeOptions::all())
                })
                .collect();
            self.work.requests += reads.len() as u64;
            for read in reads {
                let all = match read.collect().await {
                    // The history does not have the numbers.
                    Err(e) if self.lasts() && e.is(fdb::Error::TOO_OLD) => return Ok(None),
                    r => r?,
                };
                rows += sum(&all)?;
            }
        }
        let own = self.tallies.iter().filter(|t| ids.contains(&t.part));
        Ok(Some(rows + own.map(|t| t.rows).sum::<i64>()))
    }
}
