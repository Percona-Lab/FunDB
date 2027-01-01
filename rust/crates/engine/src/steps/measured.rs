//! Steps for EXPLAIN: they measure others, or keep them from running.

use crate::error::Result;
use super::Scan;
use crate::run::{Next, Node, Prepared, Run, Step};
use std::time::{Duration, Instant};

/// What a step has done in all its runs, along with the steps below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    /// How often it ran.
    pub loops: u64,
    pub rows: u64,
    /// Until the first row of each run came, or its end if there was none.
    pub first: Duration,
    pub time: Duration,
    /// To FoundationDB, and the bytes that came.
    pub requests: u64,
    pub bytes: u64,
    /// In how many pieces several tasks have read it.
    pub pieces: u64,
}

impl Measure {
    /// Adds what a task has done. `once` is for a step that all tasks have run together.
    pub(crate) fn add(&mut self, o: &Measure, once: bool) {
        self.rows += o.rows;
        self.requests += o.requests;
        self.bytes += o.bytes;
        self.pieces += o.pieces;
        if once {
            self.first = match self.loops {
                0 => o.first,
                _ => self.first.min(o.first),
            };
            self.time = self.time.max(o.time);
            self.loops = self.loops.max(o.loops);
        } else {
            self.loops += o.loops;
            self.first += o.first;
            self.time += o.time;
        }
    }
}

/// Measures the step below it. `step` is the place in `Run::measures`.
pub struct Measured {
    pub below: Box<dyn Node>,
    pub step: u32,
}

/// A plan that is shown. It returns no rows, or those from which a statement would make its
/// changes.
pub struct Shown {
    pub plan: Box<dyn Node>,
    pub finds: bool,
}

/// The time and the reads so far, to be compared with later ones.
pub(crate) struct Since {
    time: Instant,
    requests: u64,
    bytes: u64,
}

impl Since {
    pub fn now(run: &Run<'_>) -> Since {
        let work = run.txn.as_ref().map(|t| (t.work.requests, t.work.read));
        let (requests, bytes) = work.unwrap_or_default();
        Since {
            time: Instant::now(),
            requests,
            bytes,
        }
    }

    /// Adds what has happened since then to a step, and returns how long it took.
    pub fn add(self, run: &mut Run<'_>, step: u32) -> Duration {
        let now = Since::now(run);
        let time = now.time - self.time;
        let m = run.measure(step);
        m.time += time;
        m.requests += now.requests.saturating_sub(self.requests);
        m.bytes += now.bytes.saturating_sub(self.bytes);
        time
    }
}

impl Run<'_> {
    pub(crate) fn measure(&mut self, step: u32) -> &mut Measure {
        let i = step as usize;
        if self.measures.len() <= i {
            self.measures.resize(i + 1, Measure::default());
        }
        &mut self.measures[i]
    }
}

impl Node for Measured {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        let since = Since::now(run);
        let below = self.below.start(run)?;
        let time = since.add(run, self.step);
        Ok(Box::new(State {
            step: self.step,
            below,
            time,
            begun: false,
            first: true,
        }))
    }

    fn name(&self) -> &'static str {
        "measured"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.below]
    }

    fn spread(&self) -> Option<&Scan> {
        self.below.spread()
    }

    fn prepare<'s>(&'s self, run: &'s mut Run<'_>) -> Prepared<'s> {
        self.below.prepare(run)
    }

    fn step(&self) -> Option<u32> {
        Some(self.step)
    }
}

struct State<'p> {
    step: u32,
    below: Box<dyn Step + 'p>,
    /// Of this run, until the first row.
    time: Duration,
    begun: bool,
    first: bool,
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async move {
            if !std::mem::replace(&mut self.begun, true) {
                run.measure(self.step).loops += 1;
            }
            let since = Since::now(run);
            let chunk = self.below.next(run).await?;
            self.time += since.add(run, self.step);
            let rows = chunk.as_ref().map_or(0, |c| c.selection.len());
            let m = run.measure(self.step);
            m.rows += rows as u64;
            if self.first && (rows > 0 || chunk.is_none()) {
                self.first = false;
                m.first += self.time;
            }
            Ok(chunk)
        })
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        self.below.stop(run, used);
    }
}

impl Node for Shown {
    fn start<'p>(&'p self, run: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        match self.plan.below().first() {
            Some(n) if self.finds => n.start(run),
            _ => Ok(Box::new(Nothing)),
        }
    }

    fn name(&self) -> &'static str {
        "shown"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.plan]
    }
}

/// A step without rows.
pub(crate) struct Nothing;

impl Step for Nothing {
    fn next<'s>(&'s mut self, _: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(async { Ok(None) })
    }
}
