//! Whether what a long transaction relies on is unchanged, according to the history.

use crate::failure::{Failure, Result};
use crate::keys::place_of;
use crate::large::of_rows;
use crate::locks::Stop;
use crate::long::{check_past, past_range};
use crate::spans::Spans;
use crate::txn::{Txn, conflict};
use fundb_fdb as fdb;
use std::collections::BTreeSet;
use std::ops::Range;

/// Ranges of one table or index that are looked up together. Keys are without the prefix of the
/// keyspace.
struct Unit<'a> {
    begin: &'a [u8],
    end: Vec<u8>,
    ranges: Range<usize>,
}

/// How many requests are under way at the same time.
const AHEAD: usize = 16;

fn after(key: &[u8]) -> Vec<u8> {
    [key, &[0]].concat()
}

impl Txn {
    /// Does what `unchanged` does for a version that FoundationDB does not have any more, or for
    /// more than it can check at once.
    pub(crate) async fn unchanged_since(&self, spans: &Spans, version: i64) -> Result<i64> {
        let base = self.db.0.ks.prefix().len();
        let mut list: Vec<(&[u8], Vec<u8>)> = vec![];
        for (begin, end, _) in spans.iter() {
            let begin = &begin[base..];
            let end = end.get(base..).map_or_else(|| after(begin), <[u8]>::to_vec);
            list.push((begin, end));
        }
        list.sort_unstable();
        let mut ranges: Vec<(&[u8], Vec<u8>)> = vec![];
        for (begin, end) in list {
            match ranges.last_mut() {
                Some(last) if begin < &last.1[..] => {
                    if end > last.1 {
                        last.1 = end;
                    }
                }
                _ => ranges.push((begin, end)),
            }
        }
        // Each unit is one request for each part of the history. What lies between its ranges
        // is read too, so they are not too long.
        let most = ranges.len() / 64 + 1;
        let (mut units, mut of): (Vec<Unit>, _) = (vec![], None);
        for (i, (begin, end)) in ranges.iter().enumerate() {
            let place = place_of(begin);
            if place.is_none_or(|p| !matches!(p.kind, b'r' | b'b' | b'i')) {
                // The history does not have it.
                return Err(fdb::Error::Code(fdb::Error::TOO_OLD).into());
            }
            match units.last_mut() {
                Some(u) if of == place && u.ranges.len() < most => {
                    (u.end, u.ranges.end) = (end.clone(), i + 1);
                }
                _ => units.push(Unit {
                    begin,
                    end: end.clone(),
                    ranges: i..i + 1,
                }),
            }
            of = place;
        }
        let now = {
            let t = self.handle().begin()?;
            t.read_version().await?
        };
        // Large transactions change many rows at once.
        let parts: BTreeSet<i64> = ranges.iter().filter_map(|r| of_rows(r.0)).collect();
        let look = self.handle().begin()?;
        let view = look.snapshot();
        let flips: Vec<_> = (parts.into_iter())
            .map(|p| view.get(&self.db.0.ks.flipped(p)))
            .collect();
        for f in flips {
            let at = f.await?.and_then(|v| v.first_chunk().copied());
            if at.is_some_and(|v| i64::from_be_bytes(v) > version) {
                return Err(conflict());
            }
        }
        let has = |u: &Unit, key: &[u8]| {
            let list = &ranges[u.ranges.clone()];
            let i = list.partition_point(|(begin, _)| *begin <= key);
            i > 0 && key < &list[i - 1].1[..]
        };
        for units in units.chunks(AHEAD) {
            self.look(units, version, now, &has).await?;
        }
        // Had there been less history than needed, something might have been missed.
        let last = self.handle().begin()?;
        check_past(&self.db, &last, version).await?;
        Ok(now + 1)
    }

    /// Looks through the history of some units between two versions.
    async fn look(
        &self,
        units: &[Unit<'_>],
        version: i64,
        now: i64,
        has: &(impl Fn(&Unit, &[u8]) -> bool + Sync),
    ) -> Result<()> {
        let first = fdb::past_part(version - fdb::PAST_LIFETIME);
        for n in first..=fdb::past_part(now) {
            let mut t = self.handle().begin()?;
            let ask = |t: &fdb::Transaction, begin: &[u8], end: &[u8]| {
                t.snapshot()
                    .once()
                    .get_range(begin, end, fdb::RangeOptions::all())
            };
            let mut reads = vec![];
            for u in units {
                let (prefix, r) = past_range(&self.db.0.ks, n, u.begin, &u.end);
                let rows = ask(&t, &r.begin, &r.end);
                reads.push((u, prefix, r, rows));
            }
            for (u, prefix, mut r, mut rows) in reads {
                let mut tries = 0;
                loop {
                    stopped(&self.settings.stop)?;
                    match rows.next_batch().await {
                        Ok(None) => break,
                        Ok(Some(batch)) => {
                            for kv in batch.iter() {
                                let (key, at) = fdb::parse_past(&kv.key[prefix.len()..]);
                                if at > version && has(u, &key) {
                                    return Err(conflict());
                                }
                            }
                            if let Some(last) =
                                batch.len().checked_sub(1).and_then(|i| batch.get(i))
                            {
                                r.begin = after(last.key);
                            }
                            tries = 0;
                        }
                        // It may take longer than one transaction.
                        Err(e) if e.is_retryable() && tries < 5 => {
                            tries += 1;
                            t = self.handle().begin()?;
                            rows = ask(&t, &r.begin, &r.end);
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        }
        Ok(())
    }
}

fn stopped(s: &Stop) -> Result<()> {
    if s.is_stopped() {
        return Err(Failure::Interrupted);
    }
    Ok(())
}
