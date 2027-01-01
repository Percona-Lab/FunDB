//! What several tasks need to read for one statement at the same time.
//!
//! ```text
//! let pieces = t.divide(ranges, least, most).await?;
//! let readers = t.readers(tasks, &tables).await?;
//! // Each task takes a reader and then one piece after the other.
//! for r in readers { t.take_back(r) }
//! ```

use crate::failure::Result;
use crate::keys::KeyRange;
use crate::table::Table;
use crate::txn::Txn;
use std::sync::Arc;

/// Ranges of keys, each of a part of a table, as `Txn::scan` takes them.
pub type Ranges = Vec<(usize, KeyRange)>;

impl Txn {
    /// Estimates how many bytes there are in some ranges.
    pub async fn size_of(&mut self, ranges: &[(usize, KeyRange)]) -> Result<i64> {
        let view = self.tr.snapshot();
        let ask = |(_, r): &(usize, KeyRange)| view.estimated_size(&r.begin, &r.end);
        let asked: Vec<_> = ranges.iter().map(ask).collect();
        let mut size = 0;
        for a in asked {
            size += a.await?;
        }
        Ok(size)
    }

    /// Divides ranges into pieces of about the same size, in the same order. There are at most
    /// `most` of them, and fewer if they would be smaller than `least` bytes. The sizes are
    /// estimates, so some pieces may have no rows.
    pub async fn divide(&mut self, ranges: Ranges, least: i64, most: usize) -> Result<Vec<Ranges>> {
        let size = self.size_of(&ranges).await?;
        let pieces = (size / least.max(1)).clamp(1, most.max(1) as i64);
        if pieces == 1 {
            return Ok(vec![ranges]);
        }
        // The parts are only about as large as asked for, which evens out if there are several for
        // each piece.
        let part = (size / pieces / 4).max(1);
        let view = self.tr.snapshot();
        let ask = |(_, r): &(usize, KeyRange)| view.split_points(&r.begin, &r.end, part);
        let asked: Vec<_> = ranges.iter().map(ask).collect();
        let mut small: Ranges = vec![];
        for ((table_part, r), points) in ranges.into_iter().zip(asked) {
            let mut begin = r.begin;
            for p in points.await? {
                if p > begin && p < r.end {
                    let end = p.clone();
                    small.push((table_part, KeyRange { begin, end }));
                    begin = p;
                }
            }
            small.push((table_part, KeyRange { begin, end: r.end }));
        }
        Ok(join(small, pieces as usize))
    }

    /// Returns transactions that read what the plain reads of this one see, along with its
    /// changes, so that several tasks can read at once. They are for `point` and `scan` without
    /// locks, and for these tables only. They count only as long as this transaction is not used
    /// for anything else, and they never commit. Give them to `take_back` in the end. One can also
    /// be dropped at any time, and more can be had later in the same statement.
    pub async fn readers(&mut self, n: usize, tables: &[&Arc<Table>]) -> Result<Vec<Txn>> {
        for t in tables {
            self.depend_on(t);
            self.view(t, false).await?; // it fails if the snapshot has another definition
        }
        let version = self.read_version().await?;
        let handles = self.db.0.handles.len();
        // Only this transaction of FoundationDB has the changes, or the version for long enough.
        let only = self.split.is_some() || self.dirty || self.lasts() || handles == 1;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            let home = match only {
                true => self.home,
                false => self.db.pick(),
            };
            let tr = match &self.split {
                Some(s) => s.tr.clone(),
                None if only => self.tr.clone(),
                None => self.aside_on(home, version)?,
            };
            list.push(self.reader(tr, home, version, only));
        }
        Ok(list)
    }

    /// Adds what a reader has done to what this transaction has done.
    pub fn take_back(&mut self, reader: Txn) {
        let (w, r) = (&mut self.work, &reader.work);
        w.requests += r.requests;
        w.rows += r.rows;
        w.read += r.read;
        // They wait at the same time.
        w.throttled = w.throttled.max(r.throttled);
        self.paid.add(&reader.paid);
    }
}

/// Puts ranges that follow each other together, so that as many pieces are left.
fn join(small: Ranges, pieces: usize) -> Vec<Ranges> {
    let n = small.len();
    let pieces = pieces.min(n);
    let mut list: Vec<Ranges> = vec![vec![]; pieces];
    for (i, (part, r)) in small.into_iter().enumerate() {
        let ranges = &mut list[i * pieces / n];
        match ranges.last_mut() {
            Some((p, before)) if *p == part && before.end == r.begin => before.end = r.end,
            _ => ranges.push((part, r)),
        }
    }
    list
}
