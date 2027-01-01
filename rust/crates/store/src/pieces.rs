//! The pieces into which long work on rows is divided, for several workers.

use crate::database::Database;
use crate::ddl::Ddl;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::Keyspace;
use crate::parallel::Ranges;
use crate::table::Table;
use crate::txn::Txn;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// About how many bytes of rows a piece has. They only have to be small enough to keep all
/// workers busy to the end, and large enough for some steps.
pub(crate) const PIECE: i64 = 1 << 20;

/// How many pieces there are at most.
pub(crate) const PIECES: usize = 10_000;

/// The most bytes that a step reads, and the most rows.
pub(crate) const STEP: usize = 1 << 20;
const ROWS: usize = 16_384;

/// Steps that take longer become smaller, so that they can be spread in time.
const LONG: Duration = Duration::from_millis(100);

/// Bytes of changes after which a step ends. See `weigh` for what counts.
pub(crate) const FULL: usize = 3_000_000;

/// How long writers rest at first and at most if the work does not get on, in microseconds.
pub(crate) const BRAKE: u64 = 500;
pub(crate) const LONGEST_BRAKE: u64 = 1_000_000;

/// Steps do not get smaller than that because they take long, which is little work for anybody: if the machine is the
/// reason that they take long, many small ones with rests between them would never end.
const SOME: usize = 1024;

/// Nor do they get smaller than that because of writers.
const FEW: usize = 32;

/// How often a step is repeated that fails because of the state of the cluster, besides what
/// every transaction does.
pub(crate) const PERSIST: u32 = 10;

/// Rows that follow each other, of which a worker does some at a time.
pub(crate) struct Piece {
    number: usize,
    pub ranges: Ranges,
    /// How many rows the next step takes.
    pub limit: usize,
    /// A step has failed, and it is not known whether that one has done something.
    pub again: bool,
    /// The last step has failed at first.
    failed: bool,
    /// How long a step took before they became smaller because of that.
    before: Option<Duration>,
}

/// A place in a table: a part and a key.
pub(crate) type At = (usize, Vec<u8>);

/// What a step has done.
#[derive(Default)]
pub(crate) struct Progress {
    pub rows: usize,
    pub bytes: usize,
    /// What the transaction has for FoundationDB, see `weigh`.
    pub weight: usize,
    /// Where the next one begins, if there is more.
    pub next: Option<At>,
}

struct Open {
    /// Nothing while a worker has it.
    piece: Option<Piece>,
    number: usize,
    begin: Vec<u8>,
}

/// What is left to do, in order.
pub(crate) struct Pieces {
    list: Mutex<VecDeque<Open>>,
    /// How many rows a transaction can take. It can have to write far more than it reads, as rows
    /// are packed but keys of indexes are not.
    most: AtomicUsize,
}

impl Pieces {
    pub fn new(list: Vec<Ranges>) -> Pieces {
        let open = |(number, ranges): (usize, Ranges)| Open {
            number,
            begin: ranges
                .first()
                .map(|r| r.1.begin.clone())
                .unwrap_or_default(),
            piece: Some(Piece {
                number,
                ranges,
                limit: ROWS / 8,
                again: false,
                failed: false,
                before: None,
            }),
        };
        Pieces {
            list: Mutex::new(list.into_iter().enumerate().map(open).collect()),
            most: AtomicUsize::new(ROWS),
        }
    }

    fn list(&self) -> std::sync::MutexGuard<'_, VecDeque<Open>> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails if something was not done, as no change may count as complete then.
    pub fn check(&self) -> Result<()> {
        match self.list().is_empty() {
            true => Ok(()),
            false => Err(Failure::Interrupted),
        }
    }

    /// Returns a piece that nobody is at work on, and the key before which all is done.
    pub fn take(&self) -> Option<(Piece, Vec<u8>)> {
        let mut list = self.list();
        let done = list.front()?.begin.clone();
        let mut piece = list.iter_mut().find_map(|o| o.piece.take())?;
        piece.limit = piece.limit.min(self.most.load(Relaxed));
        Some((piece, done))
    }

    /// Makes the step smaller that is to follow one that has failed, perhaps because somebody
    /// has written the same rows.
    pub fn failed(&self, piece: &mut Piece, conflicted: bool) {
        let least = if conflicted { piece.limit.min(FEW) } else { 1 };
        piece.limit = (piece.limit / 2).max(least);
        (piece.again, piece.failed) = (true, true);
    }

    /// Gives a piece back after a step that has taken `time`.
    pub fn done(&self, mut piece: Piece, step: Progress, time: Duration) {
        let most = self.most.load(Relaxed);
        if step.weight > FULL {
            self.most.fetch_min((step.rows / 2).max(1), Relaxed);
        } else if piece.failed && step.weight > FULL / 4 {
            self.most.fetch_min(step.rows, Relaxed);
        } else if step.weight < FULL / 4 && step.rows >= most {
            self.most.store((2 * most).min(ROWS), Relaxed);
        }
        let first = !std::mem::take(&mut piece.failed);
        let mut list = self.list();
        let Some(i) = list.iter().position(|o| o.number == piece.number) else {
            return;
        };
        let Some(at) = step.next else {
            list.remove(i);
            return;
        };
        piece.ranges = after(std::mem::take(&mut piece.ranges), &at);
        if time > LONG {
            match piece.before.take() {
                // Where everything takes long, few rows take as long as many.
                Some(before) if time > before.mul_f64(0.75) => {
                    piece.limit = (4 * piece.limit).min(ROWS);
                }
                _ => {
                    let less = (piece.limit / 2).max(piece.limit.min(SOME));
                    piece.before = (less < piece.limit).then_some(time);
                    piece.limit = less;
                }
            }
        } else if first {
            // It grows at any speed: few rows at a time would take for ever where all is slow.
            let more = match time < LONG / 3 {
                true => piece.limit,
                false => piece.limit / 8 + 1,
            };
            piece.limit = (piece.limit + more).min(ROWS);
        }
        list[i].begin = at.1;
        list[i].piece = Some(piece);
    }
}

/// The rest of some ranges from a place on, which is in one of them.
pub(crate) fn after(ranges: Ranges, (part, key): &At) -> Ranges {
    let here = |(p, r): &(usize, crate::keys::KeyRange)| p == part && *key < r.end;
    let Some(i) = ranges.iter().position(here) else {
        return vec![];
    };
    let mut rest: Ranges = ranges.into_iter().skip(i).collect();
    if *key > rest[0].1.begin {
        rest[0].1.begin.clone_from(key);
    }
    rest
}

/// Long work on a table, of which others know by its definition.
pub(crate) struct Job {
    /// With the patience of the session that wants it.
    pub db: Database,
    pub schema: String,
    pub name: String,
    /// The id of the table.
    pub id: i64,
    /// Whoever wants it has gone away.
    pub left: Arc<AtomicBool>,
}

impl Job {
    /// Fails if nobody wants it any more.
    pub fn wanted(&self) -> Result<()> {
        if self.left.load(Relaxed) || self.db.is_stopped() {
            return Err(Failure::Interrupted);
        }
        Ok(())
    }

    /// The present definition of the table.
    pub async fn table(&self, t: &mut Txn) -> Result<Arc<Table>> {
        let c = t.catalog().await?;
        match c.table(&self.schema, &self.name) {
            Some(t) if t.def.id == self.id => Ok(t.clone()),
            _ => Err(Failure::TableChanged),
        }
    }

    /// Has whoever writes the table rest after each commit. Transactions do not conflict with that.
    pub async fn slow_writers(&self, brake: u64) -> Result<()> {
        persist_change!(self, d, {
            let old = self.own(d)?;
            if !old.def.is_busy() {
                return Err(Failure::TableChanged);
            }
            let mut def = (*old.def).clone();
            def.brake = brake;
            d.put_table_quietly((&self.schema, &self.name), &def)
        })
    }

    /// The same for a change that belongs to the work.
    pub fn own(&self, d: &mut Ddl) -> Result<Arc<Table>> {
        match d.any_table((&self.schema, &self.name)) {
            Ok(t) if t.def.id == self.id => Ok(t),
            Ok(_) | Err(Failure::NoTable) => Err(Failure::TableChanged),
            Err(e) => Err(e),
        }
    }
}

/// A value that tells others that the work goes on, with something else that they need.
pub(crate) fn sign(more: &[u8]) -> Vec<u8> {
    let mut b = [crate::locks::random(), crate::locks::random()]
        .map(u64::to_be_bytes)
        .concat();
    b.extend_from_slice(more);
    b
}

/// How many bytes of `sign` are only there to be different.
pub(crate) const SIGN: usize = 16;

/// The key after another one.
pub(crate) fn next_key(key: &[u8]) -> Vec<u8> {
    let mut next = key.to_vec();
    next.extend_from_slice(&[0]);
    next
}

/// A key of the work on a table, which has one of its rows at the end.
pub(crate) fn row_of_job(ks: &Keyspace, id: i64, what: &str, row: &[u8]) -> Vec<u8> {
    let mut key = key!(ks, "w", id, what);
    key.extend_from_slice(row);
    key
}

/// Runs a step in a transaction, also if it is not known whether the last try has succeeded
/// after all, which must not matter to the step. It ends if the job is not wanted any more.
macro_rules! persist {
    ($job:expr, $t:ident, $body:expr) => {
        async {
            let mut tries = 0;
            loop {
                $job.wanted()?;
                match $crate::update!($job.db, $t, $body) {
                    // The next step is smaller.
                    Err($crate::failure::Failure::TooLarge) if tries < $crate::pieces::PERSIST => {
                        tries += 1;
                    }
                    Err(e) if e.code().is_some() && tries < $crate::pieces::PERSIST => {
                        tries += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(100) * tries).await;
                    }
                    done => break done,
                }
            }
        }
        .await
    };
}

/// The same for a change of definitions.
macro_rules! persist_change {
    ($job:expr, $d:ident, $body:expr) => {
        async {
            let mut tries = 0;
            loop {
                $job.wanted()?;
                match $crate::change!($job.db, $d, $body) {
                    Err(e) if e.code().is_some() && tries < $crate::pieces::PERSIST => {
                        tries += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(100) * tries).await;
                    }
                    done => break done,
                }
            }
        }
        .await
    };
}

pub(crate) use {persist, persist_change};

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of the last of many steps, if one takes so many milliseconds.
    fn rows(time: impl Fn(usize) -> f64) -> usize {
        let all = crate::keys::KeyRange {
            begin: vec![],
            end: vec![9],
        };
        let pieces = Pieces::new(vec![vec![(0, all)]]);
        for _ in 0..100 {
            let (piece, _) = pieces.take().unwrap();
            let rows = piece.limit;
            let step = Progress {
                rows,
                bytes: 0,
                weight: 0,
                next: Some((0, vec![1])),
            };
            pieces.done(piece, step, Duration::from_secs_f64(time(rows) / 1e3));
        }
        pieces.take().unwrap().0.limit
    }

    #[test]
    fn steps_are_as_large_as_time_allows() {
        assert_eq!(rows(|_| 5.0), ROWS);
        assert!((100..2000).contains(&rows(|n| n as f64 / 10.0)));
        // Everything takes long.
        assert!(rows(|n| 500.0 + n as f64 / 10.0) >= 2048);
        assert_eq!(rows(|_| 500.0), ROWS);
        assert_eq!(rows(|_| 60.0), ROWS);
        // The test of random changes found that a change does not end with SEED=1032.
        let n = std::cell::Cell::new(0);
        let any = |_| {
            n.set(n.get() + 1);
            [270.0, 125.0, 3590.0, 320.0, 155.0, 765.0, 130.0][n.get() % 7]
        };
        assert!(rows(any) >= SOME);
    }
}
