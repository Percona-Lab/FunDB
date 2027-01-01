//! How fast long work in the background goes.
//!
//! The work consists of many small steps, which several workers do. There are as many of them as
//! make it faster, and fewer than one worker means that it rests between its steps. Nothing here
//! knows what disks and networks can do. Small transactions like those of users tell how long
//! things take, and if others are at work, it pauses now and then to see how it is without it.

use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::key;
use crate::locks::random;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::sleep;

/// Work that is done in steps.
pub(crate) trait Steps: Send + Sync + 'static {
    /// Does one of them and returns how many bytes that was, or nothing if there is none left to
    /// begin.
    fn step(&self) -> impl Future<Output = Result<Option<usize>>> + Send;
}

/// How long a number of workers is tried.
const PHASE: Duration = Duration::from_millis(500);
/// How long others need to forget the work, and how long it pauses then.
const SETTLE: Duration = Duration::from_millis(200);
const PAUSE: Duration = Duration::from_millis(500);
/// For how many phases what was found counts.
const HOLDS: usize = 20;
/// More workers have to give that part of what they could.
const GAIN: f64 = 0.4;
/// Workers at the beginning and at least.
const FIRST: f64 = 2.0;
const LEAST: f64 = 0.05;
/// The longest rest, as others take a server that is silent for dead.
const REST: Duration = Duration::from_secs(2);
/// Fewer small transactions or steps than that tell nothing.
const FEW: u64 = 10;
const FEW_STEPS: u64 = 4;
/// How many of the last pauses count.
const PAUSES: usize = 3;

/// What the workers go by.
#[derive(Clone, Copy)]
struct Tempo {
    workers: f64,
    paused: bool,
    over: bool,
}

/// What is counted during a phase.
#[derive(Default)]
struct Gauge {
    done: AtomicU64,
    steps: AtomicU64,
    /// Small transactions, and the microseconds that they took.
    probes: AtomicU64,
    took: AtomicU64,
    /// Others can notice the work, so the small transactions are needed.
    probing: AtomicBool,
}

/// How much longer things may take for others because of work in the background, in percent. Less
/// than 0 means any.
pub(crate) struct Slowdown(AtomicI64);

impl Default for Slowdown {
    fn default() -> Slowdown {
        Slowdown(AtomicI64::new(10))
    }
}

impl Slowdown {
    fn allowed(&self) -> f64 {
        match self.0.load(Relaxed) {
            n if n < 0 => f64::INFINITY,
            n => n as f64 / 100.0,
        }
    }
}

impl Database {
    /// Sets how much longer the transactions of others may take, in percent, because of work in
    /// the background, such as adding an index. Less than 0 means that it does not matter. It
    /// counts at once.
    pub fn set_slowdown(&self, percent: i64) {
        self.0.slowdown.0.store(percent, Relaxed);
    }
}

/// Does all steps with at most so many workers, 0 for as many as can be of use. If it is
/// `urgent`, it does not matter what that does to others.
pub(crate) async fn run<S: Steps>(
    db: &Database,
    work: &Arc<S>,
    most: usize,
    urgent: bool,
) -> Result<()> {
    let most = match most {
        0 => 4 * std::thread::available_parallelism().map_or(1, |n| n.get()),
        n => n,
    };
    let (tell, tempo) = watch::channel(Tempo {
        workers: FIRST.min(most as f64),
        paused: false,
        over: false,
    });
    let gauge = Arc::new(Gauge::default());
    let mut workers = JoinSet::new();
    for i in 0..most {
        workers.spawn(labour(i, work.clone(), tempo.clone(), gauge.clone()));
    }
    let mut helpers = JoinSet::new();
    for _ in 0..2 {
        helpers.spawn(probe(db.clone(), gauge.clone()));
    }
    let mut steering = std::pin::pin!(steer(db, &tell, &gauge, most as f64, urgent));
    loop {
        let ended = tokio::select! {
            ended = workers.join_next() => ended,
            () = &mut steering => continue,
        };
        match ended {
            None => return Ok(()),
            Some(Ok(done)) => done?,
            Some(Err(_)) => return Err(Failure::Interrupted),
        }
        tell.send_modify(|t| t.over = true);
    }
}

/// A worker. It works while its number is less than that of the workers.
async fn labour<S: Steps>(
    number: usize,
    work: Arc<S>,
    mut tempo: watch::Receiver<Tempo>,
    gauge: Arc<Gauge>,
) -> Result<()> {
    loop {
        let t = *tempo.borrow_and_update();
        // At the end nobody leaves as long as there is something to begin: what one worker gives
        // back may have come too late for the others.
        let share = match t.over {
            true => 1.0,
            false => t.workers - number as f64,
        };
        if share <= 0.0 || t.paused && !t.over {
            if tempo.changed().await.is_err() {
                return Ok(());
            }
            continue;
        }
        let begin = Instant::now();
        let Some(bytes) = work.step().await? else {
            return Ok(());
        };
        gauge.done.fetch_add(bytes as u64, Relaxed);
        gauge.steps.fetch_add(1, Relaxed);
        if share < 1.0 {
            sleep(begin.elapsed().mul_f64(1.0 / share - 1.0).min(REST)).await;
        }
    }
}

/// Does small transactions as a user would.
async fn probe(db: Database, gauge: Arc<Gauge>) {
    let wrote = key!(db.0.ks, "u", "w");
    loop {
        if !gauge.probing.load(Relaxed) {
            sleep(SETTLE / 4).await;
            continue;
        }
        let begin = Instant::now();
        let small = async {
            let t = db.0.handles[db.pick()].begin()?;
            let some = key!(db.0.ks, "u", "w", (random() % 1000) as i64);
            t.get(&some).await?;
            t.set(&wrote, b"");
            t.commit().await
        };
        let done: Result<(), fundb_fdb::Error> = small.await;
        let took = begin.elapsed();
        if done.is_ok() {
            gauge.took.fetch_add(took.as_micros() as u64, Relaxed);
            gauge.probes.fetch_add(1, Relaxed);
        }
        // It is to be no load itself.
        sleep((4 * took).clamp(Duration::from_millis(1), SETTLE)).await;
    }
}

/// What a phase has shown.
struct Phase {
    /// Bytes per second.
    rate: f64,
    /// Seconds that a small transaction took, if that is known.
    took: Option<f64>,
}

impl Gauge {
    async fn watch(&self, time: Duration, steps: u64) -> Phase {
        let (done, probes, took) = (&self.done, &self.probes, &self.took);
        let before = [done, probes, took, &self.steps].map(|n| n.load(Relaxed));
        let begin = Instant::now();
        let mut left = 6;
        loop {
            sleep(time).await;
            left -= 1;
            let n = probes.load(Relaxed) - before[1];
            let some = self.steps.load(Relaxed) - before[3];
            // With slow ones it takes longer.
            if (n < FEW && self.probing.load(Relaxed) || some < steps) && left > 0 {
                continue;
            }
            let all = (took.load(Relaxed) - before[2]) as f64 / 1e6;
            return Phase {
                rate: (done.load(Relaxed) - before[0]) as f64 / begin.elapsed().as_secs_f64(),
                took: (n >= FEW).then_some(all / n as f64),
            };
        }
    }
}

/// What FoundationDB tells about the cluster.
#[derive(Default)]
struct Load {
    /// Transactions that begin per second.
    started: f64,
    /// It holds back those of low priority, which comes before it holds back others.
    limited: bool,
}

async fn load(db: &Database) -> Option<Load> {
    let t = db.0.handles[0].begin().ok()?;
    let status = t.get(b"\xff\xff/status/json").await.ok()??;
    let all: serde_json::Value = serde_json::from_slice(&status).ok()?;
    let why = all.pointer("/cluster/qos/batch_performance_limited_by/name");
    let started = all.pointer("/cluster/workload/transactions/started/hz")?;
    Some(Load {
        started: started.as_f64()?,
        limited: why
            .and_then(|w| w.as_str())
            .is_some_and(|w| w != "workload"),
    })
}

/// Changes the number of workers as long as the work goes on.
async fn steer(db: &Database, tell: &watch::Sender<Tempo>, gauge: &Gauge, most: f64, urgent: bool) {
    let mut climb = Climb::new(tell.borrow().workers);
    let mut alone = Alone::default();
    // How many transactions others have under way on average.
    let (mut others, mut limited, mut known, mut look) = (1.0, false, 0, false);
    let mut counted = (Instant::now(), 0);
    gauge.watch(PHASE, 0).await; // the first moments tell nothing
    loop {
        let allowed = match urgent {
            true => f64::INFINITY,
            false => db.0.slowdown.allowed(),
        };
        if known == 0 && allowed.is_finite() {
            known = HOLDS / 2;
            let own = gauge.steps.load(Relaxed) + gauge.probes.load(Relaxed);
            let per_second = (own - counted.1) as f64 / counted.0.elapsed().as_secs_f64();
            counted = (Instant::now(), own);
            if let Some(l) = load(db).await {
                let usual = alone.0.iter().copied().fold(0.01, f64::min);
                others = (l.started - per_second).max(0.0) * usual;
                limited = l.limited;
            }
            // With so few there is hardly anybody to notice, and the work itself is not counted
            // exactly.
            let noticed = others > 0.02;
            gauge.probing.store(noticed, Relaxed);
            look = noticed;
        }
        if std::mem::take(&mut look) {
            tell.send_modify(|t| t.paused = true);
            sleep(SETTLE).await;
            alone.add(gauge.watch(PAUSE, 0).await.took);
            tell.send_modify(|t| t.paused = false);
            sleep(SETTLE).await;
        }
        known = known.saturating_sub(1);
        let phase = gauge.watch(PHASE, FEW_STEPS).await;
        let strain = match (phase.took, alone.usual()) {
            _ if allowed.is_infinite() => 0.0,
            _ if limited => 2.0,
            // Fewer others notice less.
            (Some(now), Some(usual)) if gauge.probing.load(Relaxed) => {
                (now / usual - 1.0) / (allowed / others.clamp(0.001, 1.0)).max(0.001)
            }
            _ => 0.0,
        };
        // Perhaps it is not the work that has made things slow. That shows before it slows down further.
        look = strain > 1.0 && !limited;
        limited = false;
        let workers = climb.next(phase.rate, strain, most);
        tell.send_if_modified(|t| std::mem::replace(&mut t.workers, workers) != workers);
    }
}

/// How many seconds a small transaction took in the last pauses.
#[derive(Default)]
struct Alone(VecDeque<f64>);

impl Alone {
    fn add(&mut self, took: Option<f64>) {
        self.0.extend(took);
        if self.0.len() > PAUSES {
            self.0.pop_front();
        }
    }

    /// The middle one: the fastest was perhaps a lucky moment, which the work would pay for.
    fn usual(&self) -> Option<f64> {
        let mut sorted: Vec<f64> = self.0.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        sorted.get(sorted.len() / 2).copied()
    }
}

/// Finds the number of workers.
struct Climb {
    now: f64,
    /// The number and the speed before the last raise, if that is still being tried.
    before: Option<(f64, f64)>,
    /// Phases until the next try.
    hold: usize,
}

impl Climb {
    fn new(now: f64) -> Climb {
        Climb {
            now,
            before: None,
            hold: 0,
        }
    }

    /// Returns the number for the next phase after one with this speed. `strain` is how much
    /// others suffer, where 1 is as much as they may.
    fn next(&mut self, rate: f64, strain: f64, most: f64) -> f64 {
        let tried = self.before.take();
        if strain > 1.0 {
            self.now = (self.now * (1.0 / strain).max(0.5)).max(LEAST);
            self.hold = 2;
            return self.now;
        }
        if let Some((workers, speed)) = tried
            && rate < speed * (1.0 + GAIN * (self.now / workers - 1.0))
        {
            self.now = workers;
            self.hold = HOLDS;
            return self.now;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return self.now;
        }
        let more = match self.now {
            n if n < 1.0 => (n * 1.5).min(1.0),
            n => (n * 1.5).ceil(),
        };
        // Near the limit it stays where it is.
        if more.min(most) > self.now && strain < 0.7 {
            self.before = Some((self.now, rate));
            self.now = more.min(most);
        }
        self.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lets it find its way for a while and returns the numbers of the last phases.
    fn climb(speed: impl Fn(f64) -> f64, strain: impl Fn(f64) -> f64) -> Vec<f64> {
        let mut c = Climb::new(FIRST);
        let mut n = FIRST;
        let all = (0..200).map(|_| {
            n = c.next(speed(n), strain(n), 64.0);
            n
        });
        all.skip(150).collect()
    }

    fn mean(list: &[f64]) -> f64 {
        list.iter().sum::<f64>() / list.len() as f64
    }

    /// Steps of a few pieces, of which one worker at a time can have each.
    struct Few(std::sync::Mutex<Vec<usize>>, AtomicU64);

    impl Steps for Few {
        async fn step(&self) -> Result<Option<usize>> {
            let Some(left) = self.0.lock().unwrap().pop() else {
                return Ok(None);
            };
            tokio::task::yield_now().await;
            self.1.fetch_add(1, Relaxed);
            if left > 1 {
                self.0.lock().unwrap().push(left - 1);
            }
            Ok(Some(1))
        }
    }

    /// Also if there are fewer workers all of a sudden.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_is_left() {
        for _ in 0..2000 {
            let work = Arc::new(Few(vec![9, 2, 1].into(), AtomicU64::new(0)));
            let tempo = |workers, over| Tempo {
                workers,
                paused: false,
                over,
            };
            let (tell, tempo_of) = watch::channel(tempo(3.0, false));
            let gauge = Arc::new(Gauge::default());
            let mut all = JoinSet::new();
            for i in 0..3 {
                all.spawn(labour(i, work.clone(), tempo_of.clone(), gauge.clone()));
            }
            while let Some(done) = all.join_next().await {
                done.unwrap().unwrap();
                tell.send_replace(tempo(1.0, true));
            }
            assert_eq!(work.1.load(Relaxed), 12);
        }
    }

    #[test]
    fn as_many_as_help() {
        assert!(mean(&climb(|n| n, |_| 0.0)) > 60.0);
        let some = mean(&climb(|n| n.min(8.0), |_| 0.0));
        assert!((5.0..12.0).contains(&some), "{some}");
        assert!(mean(&climb(|_| 1.0, |_| 0.0)) < 2.5);
    }

    /// A change of a table did not end with SEED=12441, as the only pause was in a quiet moment.
    #[test]
    fn others_become_slow_by_themselves() {
        let (mut c, mut alone, mut n) = (Climb::new(FIRST), Alone::default(), FIRST);
        alone.add(Some(0.02));
        for _ in 0..30 {
            let strain = (0.2 / alone.usual().unwrap() - 1.0) / 0.1;
            n = c.next(n, strain, 64.0);
            if strain > 1.0 {
                alone.add(Some(0.2));
            }
        }
        assert!(n >= FIRST, "{n}");
    }

    #[test]
    fn fewer_if_others_suffer() {
        let some = mean(&climb(|n| n, |n| n / 5.0));
        assert!((2.0..6.0).contains(&some), "{some}");
        let few = mean(&climb(|n| n, |n| n / 0.3));
        assert!((0.1..0.35).contains(&few), "{few}");
        assert!(mean(&climb(|n| n, |_| 9.0)) <= LEAST);
    }
}
