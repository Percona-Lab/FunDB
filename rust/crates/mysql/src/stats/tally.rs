//! Sums of what statements took and did.

use super::waited::{PARTS, Parts, WORK};
use fundb_store::Work;
use std::time::{Duration, Instant};

/// How many slots a histogram of times has.
pub const SLOTS: usize = 96;

/// What a statement took and did.
#[derive(Clone, Copy, Debug)]
pub struct One {
    pub begin: Instant,
    pub end: Instant,
    pub failed: bool,
    pub conflict: bool,
    /// How often it ran again.
    pub retries: u64,
    pub warnings: u64,
    /// Rows for the client.
    pub sent: u64,
    /// Rows that it has changed.
    pub affected: u64,
    pub work: Work,
    /// Where its time went, without `WORK`, in nanoseconds.
    pub parts: Parts,
    /// It waited since it had no request units.
    pub throttled: Duration,
    /// Bytes from and to the client.
    pub received: u64,
    pub returned: u64,
}

impl One {
    pub fn time(&self) -> Duration {
        self.end - self.begin
    }
}

/// Adds up what statements took and did. Times are in nanoseconds.
#[derive(Clone, Debug)]
pub struct Tally {
    pub count: u64,
    pub errors: u64,
    pub warnings: u64,
    pub conflicts: u64,
    pub retries: u64,
    pub time: u64,
    pub min: u64,
    pub max: u64,
    /// Where the time went, see `PARTS`.
    pub parts: Parts,
    pub waits: u64,
    pub throttled: u64,
    pub sent: u64,
    pub affected: u64,
    pub requests: u64,
    pub examined: u64,
    pub read: u64,
    pub written: u64,
    pub received: u64,
    pub returned: u64,
    /// When the first and the last statement ended.
    pub first: Option<Instant>,
    pub last: Option<Instant>,
    /// One of the slowest statements, and when it ended.
    pub sample: String,
    pub sampled: Option<Instant>,
    /// What the sample took.
    sample_time: u64,
    /// How many statements took how long, see `bound`.
    pub times: [u64; SLOTS],
}

impl Default for Tally {
    fn default() -> Tally {
        Tally {
            count: 0,
            errors: 0,
            warnings: 0,
            conflicts: 0,
            retries: 0,
            time: 0,
            min: u64::MAX,
            max: 0,
            parts: [0; PARTS.len()],
            waits: 0,
            throttled: 0,
            sent: 0,
            affected: 0,
            requests: 0,
            examined: 0,
            read: 0,
            written: 0,
            received: 0,
            returned: 0,
            first: None,
            last: None,
            sample: String::new(),
            sampled: None,
            sample_time: 0,
            times: [0; SLOTS],
        }
    }
}

/// The slot of a time. Each power of two has four.
fn slot(ns: u64) -> usize {
    let us = ns / 1000;
    if us < 4 {
        return us as usize;
    }
    let n = u64::BITS - us.leading_zeros();
    let at = (n as usize - 2) * 4 + (us >> (n - 3) & 3) as usize;
    at.min(SLOTS - 1)
}

/// The time below which the statements in a slot were.
pub fn bound(slot: usize) -> Duration {
    let n = slot as u64 + 1;
    Duration::from_micros(if n < 4 { n } else { (4 + n % 4) << (n / 4 - 1) })
}

impl Tally {
    /// Adds a statement. `text` is asked for it if it is worth keeping as a sample.
    pub(super) fn add_one(&mut self, x: &One, text: Option<impl FnOnce() -> String>) {
        let time = x.time().as_nanos() as u64;
        // Another sample only if it is much slower, so that there are few.
        if let Some(text) = text
            && (self.sampled.is_none() || time > self.sample_time + self.sample_time / 4)
        {
            (self.sample, self.sampled) = (text(), Some(x.end));
            self.sample_time = time;
        }
        self.count += 1;
        self.errors += x.failed as u64;
        self.warnings += x.warnings;
        self.conflicts += x.conflict as u64;
        self.retries += x.retries;
        self.time += time;
        self.min = self.min.min(time);
        self.max = self.max.max(time);
        self.waits += x.work.waits;
        let mut left = time;
        for (to, n) in self.parts.iter_mut().zip(x.parts) {
            *to += n;
            left = left.saturating_sub(n);
        }
        self.parts[WORK] += left;
        if !x.throttled.is_zero() {
            self.throttled += x.throttled.as_nanos() as u64;
        }
        self.sent += x.sent;
        self.affected += x.affected;
        self.requests += x.work.requests;
        self.examined += x.work.rows;
        self.read += x.work.read;
        self.written += x.work.written;
        self.received += x.received;
        self.returned += x.returned;
        self.first.get_or_insert(x.end);
        self.last = Some(x.end);
        self.times[slot(time)] += 1;
    }

    pub fn add(&mut self, o: &Tally) {
        if o.sampled.is_some() && (self.sampled.is_none() || o.sample_time > self.sample_time) {
            (self.sample, self.sampled) = (o.sample.clone(), o.sampled);
            self.sample_time = o.sample_time;
        }
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.first = [self.first, o.first].into_iter().flatten().min();
        self.last = self.last.max(o.last);
        for (to, n) in [
            (&mut self.count, o.count),
            (&mut self.errors, o.errors),
            (&mut self.warnings, o.warnings),
            (&mut self.conflicts, o.conflicts),
            (&mut self.retries, o.retries),
            (&mut self.time, o.time),
            (&mut self.waits, o.waits),
            (&mut self.throttled, o.throttled),
            (&mut self.sent, o.sent),
            (&mut self.affected, o.affected),
            (&mut self.requests, o.requests),
            (&mut self.examined, o.examined),
            (&mut self.read, o.read),
            (&mut self.written, o.written),
            (&mut self.received, o.received),
            (&mut self.returned, o.returned),
        ] {
            *to += n;
        }
        let times = self.times.iter_mut().zip(o.times);
        for (to, n) in times.chain(self.parts.iter_mut().zip(o.parts)) {
            *to += n;
        }
    }

    /// A time in nanoseconds that this share of the statements did not exceed. It is up to a
    /// fifth too large.
    pub fn quantile(&self, share: f64) -> u64 {
        let mut left = (share * self.count as f64).ceil() as u64;
        for (i, &n) in self.times.iter().enumerate() {
            if n >= left {
                let most = bound(i).as_nanos() as u64;
                return most.min(self.max).max(self.min);
            }
            left -= n;
        }
        self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_slots() {
        let mut last = 0;
        for us in 0..3_000_000 {
            let i = slot(us * 1000);
            assert!(i == last || i == last + 1, "{us}");
            let below = i.checked_sub(1).map_or(0, |i| bound(i).as_micros() as u64);
            assert!(us < bound(i).as_micros() as u64 && us >= below, "{us}");
            last = i;
        }
        assert_eq!(slot(u64::MAX), SLOTS - 1);
    }

    #[test]
    fn adds_up() {
        let begin = Instant::now();
        let one = |us: u64| One {
            begin,
            end: begin + Duration::from_micros(us),
            failed: us == 1000,
            conflict: false,
            retries: 0,
            warnings: 0,
            sent: 1,
            affected: 0,
            work: Work::default(),
            parts: [0; PARTS.len()],
            throttled: Duration::ZERO,
            received: 0,
            returned: 0,
        };
        let (mut a, mut b) = (Tally::default(), Tally::default());
        for us in 1..=1000 {
            let t = if us % 2 == 0 { &mut a } else { &mut b };
            t.add_one(&one(us), Some(|| us.to_string()));
        }
        a.add(&b);
        assert_eq!((a.count, a.errors, a.sent), (1000, 1, 1000));
        assert_eq!((a.min, a.max, a.time), (1000, 1_000_000, 500_500_000));
        for (share, us) in [(0.5, 500), (0.95, 950), (0.99, 990)] {
            let q = a.quantile(share) / 1000;
            assert!(q >= us && q <= us * 5 / 4, "{share}: {q}");
        }
        assert!(a.sample.parse::<u64>().unwrap() >= 800, "{}", a.sample);
    }
}
