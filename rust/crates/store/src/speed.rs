//! How fast this installation is. The server measures it by itself with a few reads of a large
//! table in use and a short computation, so that plans fit the machines, the network between them
//! and the data.

use crate::access::Access;
use crate::catalog::IndexState;
use crate::database::Database;
use crate::failure::Result;
use crate::keys::KeyRange;
use crate::scan::ReadOptions;
use crate::table::Table;
use crate::txn::Txn;
use crate::{Arena, Value};
use fundb_fdb as fdb;
use std::collections::{HashMap, VecDeque};
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What things take, in microseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    /// Reading one row by its key.
    pub trip: f64,
    /// Each further row that is read by its key, and each further short range, beside others.
    pub point: f64,
    pub range: f64,
    /// Reading a row to which an index leads, one of many.
    pub fetch: f64,
    /// Reading a row of a long range, against `ROW` and `BYTE`.
    pub scan: f64,
    /// Computing, against the machine on which the costs of the engine's steps were measured.
    pub compute: f64,
}

/// What a row of a long range and each byte of it take where `Speed::scan` is 1.
pub const ROW: f64 = 0.3;
pub const BYTE: f64 = 0.005;
/// What `compute` takes where `Speed::compute` is 1, in microseconds.
const REFERENCE: f64 = 100.0;

/// A table has to be that large, in bytes, to measure with it.
const LEAST: i64 = 1 << 22;
/// The bytes of a long range.
const LONG: i64 = 1 << 20;
/// So many rows are read by an index.
const FETCHED: usize = 500;
/// `Speed::fetch` against `Speed::point` without an index to measure it.
const FETCH: f64 = 2.0;
/// The share of the time that goes into measuring is at most one of so many, but for the first
/// measurements.
const RARELY: u32 = 10_000;
const OFTEN: Duration = Duration::from_secs(60);
/// So many measurements are kept, and the one in the middle counts.
const KEPT: usize = 5;
const FIRST: usize = 3;
/// Plans are made again if something takes so many times longer or shorter than before.
const MUCH: f64 = 2.0;

/// The speed that is in use.
#[derive(Default)]
pub(crate) struct Speeds {
    state: Mutex<State>,
    edition: AtomicU32,
}

#[derive(Default)]
struct State {
    used: Option<Speed>,
    last: VecDeque<Speed>,
    next: Option<Instant>,
}

impl Speed {
    fn parts(&self) -> [f64; 6] {
        [
            self.trip,
            self.point,
            self.range,
            self.fetch,
            self.scan,
            self.compute,
        ]
    }

    fn differs(&self, o: &Speed) -> bool {
        let mut pairs = self.parts().into_iter().zip(o.parts());
        pairs.any(|(a, b)| a > b * MUCH || b > a * MUCH)
    }

    /// What is possible of it: what is done beside others costs no more than on its own, and a row
    /// of a long range no more than one that is read by its key. More than that means that the
    /// machine was busy with something else.
    fn possible(self) -> Speed {
        let point = self.point.min(self.trip);
        Speed {
            point,
            range: self.range.min(self.trip),
            fetch: self.fetch.min(self.trip),
            scan: self.scan.min(point / ROW),
            ..self
        }
    }

    /// For each part, the one in the middle, or the faster one of two there: what disturbs makes
    /// everything slower.
    fn middle(list: &VecDeque<Speed>) -> Speed {
        let of = |i: usize| {
            let mut all: Vec<f64> = list.iter().map(|s| s.parts()[i]).collect();
            all.sort_by(f64::total_cmp);
            all[(all.len() - 1) / 2]
        };
        let [trip, point, range, fetch, scan, compute] = std::array::from_fn(of);
        Speed {
            trip,
            point,
            range,
            fetch,
            scan,
            compute,
        }
    }
}

impl Speeds {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_due(&self) -> bool {
        self.state().next.is_none_or(|n| n <= Instant::now())
    }

    /// Adds measurements, with how long each took.
    fn add(&self, all: Vec<(Option<Speed>, Duration)>) {
        let mut state = self.state();
        let took: Duration = all.iter().map(|m| m.1).sum();
        let (before, tried) = (state.last.len(), all.len());
        let new = all.into_iter().filter_map(|m| m.0);
        state.last.extend(new.map(Speed::possible));
        let came = state.last.len() - before;
        let early = came == tried && state.last.len() < KEPT;
        state.next = (!early).then(|| Instant::now() + OFTEN.max(took * RARELY));
        while state.last.len() > KEPT {
            state.last.pop_front();
        }
        if came == 0 {
            return;
        }
        let now = Speed::middle(&state.last);
        if state.used.is_none_or(|used| used.differs(&now)) {
            state.used = Some(now);
            self.edition.fetch_add(1, Relaxed);
        }
    }
}

impl Database {
    /// The speed of this installation if it is known. It changes only when `speed_edition` does.
    pub fn speed(&self) -> Option<Speed> {
        self.0.speeds.state().used
    }

    pub fn speed_edition(&self) -> u32 {
        self.0.speeds.edition.load(Relaxed)
    }

    /// Measures with a table, if it is large enough: several times if it is the first time, so
    /// that no plan depends on a single moment.
    pub(crate) async fn measure(&self, t: &Arc<Table>) {
        let mut all = vec![];
        loop {
            let begin = Instant::now();
            let new = self.measured(t).await.ok().flatten();
            all.push((new, begin.elapsed()));
            if new.is_none() || all.len() == FIRST || self.speed().is_some() {
                break;
            }
        }
        self.0.speeds.add(all);
    }

    async fn measured(&self, table: &Arc<Table>) -> Result<Option<Speed>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let chance = now.map_or(0, |d| d.subsec_nanos() as usize / 1000);
        let part = chance % table.parts.len();
        let all = KeyRange::below(&table.parts[part].rows);
        let packing = self.catalog().await?.packing.clone();
        let mut t = self.begin().await?;
        let size = t.size_of(&[(part, all.clone())]).await?;
        if size < LEAST {
            return Ok(None);
        }
        let view = t.tr.snapshot().once();
        // Other places each time.
        let step = size / (256 + chance as i64 % 256);
        let places = view.split_points(&all.begin, &all.end, step).await?;
        let places = places.get(1..places.len().saturating_sub(1)).unwrap_or(&[]);
        let (few, many) = places.split_at(places.len().min(5));
        let (points, ranges) = many.split_at(many.len() / 2);
        if ranges.len() < 16 {
            return Ok(None);
        }

        let mut trips = vec![];
        for place in few {
            let begin = Instant::now();
            view.get(place).await?;
            trips.push(micros(begin));
        }
        trips.sort_by(f64::total_cmp);
        let trip = trips[trips.len() / 2];
        let each = |took: f64, n: usize| (took - trip).max(took / 10.0) / n as f64;

        let begin = Instant::now();
        let reads: Vec<_> = points.iter().map(|p| view.get(p)).collect();
        for r in reads {
            r.await?;
        }
        let point = each(micros(begin), points.len());

        let begin = Instant::now();
        let first = || fdb::RangeOptions::first(4);
        let reads = ranges.iter().map(|p| view.get_range(p, &all.end, first()));
        for r in reads.collect::<Vec<_>>() {
            r.collect().await?;
        }
        let range = each(micros(begin), ranges.len());

        let columns: Vec<usize> = (0..table.def.columns.len()).collect();
        let indexed = (0..table.def.indexes.len()).find(|&i| {
            let ix = &table.def.indexes[i];
            let has = |c: &usize| table.parts[part].indexes[i].shape.has(*c);
            ix.is_ordinary() && ix.state == IndexState::Public && !columns.iter().all(has)
        });
        let fetch = match indexed {
            None => point * FETCH,
            Some(ix) => {
                let access = Access::of_index(table, ix, &columns, &packing);
                let all = access.all(part);
                let size = view.estimated_size(&all.begin, &all.end).await?;
                let step = size / (16 + chance as i64 % 16) + 1;
                let places = view.split_points(&all.begin, &all.end, step).await?;
                let begin = places[places.len() / 2].clone();
                let range = KeyRange { begin, ..all };
                let (took, rows, _) = read(&mut t, &access, (part, range), FETCHED).await?;
                each(took, rows.max(1))
            }
        };

        let length = (LONG / step) as usize + 1;
        let from = chance % places.len().saturating_sub(length).max(1);
        let long = KeyRange {
            begin: places[from].clone(),
            end: places.get(from + length).unwrap_or(&all.end).clone(),
        };
        let access = Access::of_rows(table, &columns[..columns.len().min(4)], &packing);
        let (took, rows, bytes) = read(&mut t, &access, (part, long), 0).await?;
        let took = each(took, 1);
        Ok((rows > 0).then(|| Speed {
            trip,
            point,
            range,
            fetch,
            scan: took / (rows as f64 * ROW + bytes as f64 * BYTE),
            compute: compute() / REFERENCE,
        }))
    }
}

/// Reads the rows of a range. Returns how long that takes, and how many rows and bytes there are.
async fn read(
    t: &mut Txn,
    access: &Access,
    range: (usize, KeyRange),
    limit: usize,
) -> Result<(f64, usize, u64)> {
    let o = ReadOptions {
        once: true,
        limit,
        ..ReadOptions::default()
    };
    let (before, begin) = (t.work, Instant::now());
    let mut scan = t.scan(access, [range], &o).await?;
    while let Some(b) = scan.next_batch(t).await? {
        let arena = Arena::new(usize::MAX);
        let mut row = vec![Value::NULL; access.columns()];
        for i in 0..b.len() {
            b.read(access, i, &arena, &mut row)?;
            black_box(&row);
        }
    }
    let (rows, bytes) = (t.work.rows - before.rows, t.work.read - before.read);
    Ok((micros(begin), rows as usize, bytes))
}

fn micros(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e6
}

/// How long it takes to hash and to sort some numbers. The fastest time counts, as others are
/// interrupted ones.
fn compute() -> f64 {
    let once = |_| {
        let begin = Instant::now();
        let numbers = (0..2048u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20);
        let mut list: Vec<u64> = numbers.collect();
        let table: HashMap<u64, u64> = list.iter().map(|n| (*n, *n)).collect();
        list.sort_unstable();
        black_box(list.iter().filter(|n| table.contains_key(n)).count());
        micros(begin)
    };
    (0..5).map(once).fold(f64::MAX, f64::min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_measurements_do_not_count() {
        let (s, fast) = (Speeds::default(), Duration::from_millis(1));
        assert!(s.is_due());
        let of = |trip| Speed {
            trip,
            point: 1.0,
            range: 1.0,
            fetch: 1.0,
            scan: 1.0,
            compute: 1.0,
        };
        let used = || s.state().used.map(|s| s.trip);
        s.add(vec![(None, fast)]);
        assert_eq!((used(), s.is_due()), (None, false));
        for (trip, now) in [
            (100.0, 100.0),
            (900.0, 100.0),
            (120.0, 100.0),
            (900.0, 100.0),
        ] {
            s.add(vec![(Some(of(trip)), fast)]);
            assert_eq!(used(), Some(now));
        }
        for _ in 0..3 {
            s.add(vec![(Some(of(300.0)), fast)]);
        }
        assert_eq!((used(), s.edition.load(Relaxed)), (Some(300.0), 2));
    }

    #[test]
    fn a_busy_moment_has_limits() {
        // Measured while the machine compiled something.
        let busy = Speed {
            trip: 9412.0,
            point: 3.48,
            range: 3.03,
            fetch: 105.0,
            scan: 14.86,
            compute: 0.91,
        };
        assert_eq!(busy.possible().scan, 3.48 / ROW);
        let other = Speed {
            trip: 200.0,
            fetch: 900.0,
            point: 10.0,
            scan: 0.8,
            ..busy
        };
        assert_eq!(
            other.possible(),
            Speed {
                fetch: 200.0,
                ..other
            }
        );
        let s = Speeds::default();
        s.add([busy, other, other].map(|s| (Some(s), OFTEN)).into());
        let used = s.state().used;
        assert_eq!(
            used,
            Some(Speed {
                fetch: 200.0,
                ..other
            })
        );
    }
}
