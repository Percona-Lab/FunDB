//! Several tasks for one step of a plan.
//!
//! A section is a part of a plan whose rows come from one scan: the scan, and what follows it up
//! to the first step that needs all rows. Its ranges are divided into pieces. Each task runs the
//! whole section on a transaction of its own and takes one piece after the other. What all of
//! them need, such as the hash table of a join, is made before by `Node::prepare`.
//!
//! The number of tasks follows the load: one is added when a core has become free, and one ends
//! after its piece when more tasks wait than there are cores.

use super::{Measure, Scan};
use crate::chunk::Pool;
use crate::context::Context;
use crate::error::{Error, Raised, Result};
use crate::memory::Account;
use crate::run::{Built, Crew, Node, Numbers, Run};
use fundb_store::parallel::Ranges;
use fundb_store::table::Table;
use fundb_store::{OwnedValue, Stop, Txn};
use std::any::Any;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

/// What each task does.
pub(super) trait Job: Send + Sync + 'static {
    /// What it sends.
    type Part: Send + 'static;

    /// The steps that it runs.
    fn section(&self) -> &dyn Node;

    fn work<'a>(&'a self, run: &'a mut Run<'_>, out: &'a Outlet<Self::Part>) -> Work<'a>;
}

pub(super) type Work<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// The cores that tasks of all statements share.
#[derive(Debug)]
pub struct Cores {
    most: usize,
    used: AtomicUsize,
}

impl Cores {
    pub fn new(most: usize) -> Arc<Cores> {
        Arc::new(Cores {
            most,
            used: AtomicUsize::new(0),
        })
    }

    fn free(&self) -> usize {
        self.most.saturating_sub(self.used.load(Relaxed))
    }

    /// Whether more tasks wait for a core than there are cores.
    fn is_crowded(&self) -> bool {
        let metrics = tokio::runtime::Handle::current().metrics();
        metrics.global_queue_depth() > self.most
    }
}

/// The place of a task.
struct Seat(Arc<Cores>);

impl Seat {
    fn new(cores: &Arc<Cores>) -> Seat {
        cores.used.fetch_add(1, Relaxed);
        Seat(cores.clone())
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Relaxed);
    }
}

/// The pieces of work of a team.
struct Pieces {
    count: usize,
    /// What to read for each, if they are parts of a scan, and the address of that.
    ranges: Vec<Ranges>,
    scan: usize,
    next: AtomicUsize,
    /// How many tasks take pieces.
    active: AtomicUsize,
}

/// What a task has of them.
pub(crate) struct Portion {
    pieces: Arc<Pieces>,
    now: Option<usize>,
    /// Nothing if the number of tasks does not follow the load.
    cores: Option<Arc<Cores>>,
    done: Box<dyn Fn(usize) + Send + Sync>,
    /// How many warnings there were at the end of each piece.
    marks: Vec<(usize, usize)>,
}

impl Portion {
    /// Which piece is being worked on.
    pub fn now(&self) -> usize {
        self.now.unwrap_or(0)
    }

    pub fn is_of(&self, scan: &Scan) -> bool {
        self.pieces.scan == address(scan)
    }

    /// Ends a piece and takes the next one.
    pub fn take(&mut self, cx: &Context<'_>) -> Option<usize> {
        if let Some(n) = self.now.take() {
            self.marks.push((n, cx.warnings.len()));
            (self.done)(n);
            let crowded = self.cores.as_ref().is_some_and(|c| c.is_crowded());
            let others = |n: usize| (n > 1).then(|| n - 1);
            let active = &self.pieces.active;
            if crowded && active.fetch_update(Relaxed, Relaxed, others).is_ok() {
                return None;
            }
        }
        let n = self.pieces.next.fetch_add(1, Relaxed);
        self.now = (n < self.pieces.count).then_some(n);
        self.now
    }

    /// The same for what a piece of a scan has to read.
    pub fn take_ranges(&mut self, cx: &Context<'_>) -> Option<Ranges> {
        self.take(cx).map(|n| self.pieces.ranges[n].clone())
    }
}

/// Keeps tasks from getting too far ahead of who takes what they send.
struct Flow {
    /// The first piece with parts that were not taken. It is never held up.
    now: AtomicUsize,
    /// How many parts wait, and how many may.
    ahead: AtomicUsize,
    most: usize,
    changed: Notify,
}

enum Message<T> {
    Part(usize, T),
    Done(usize),
    Left(Box<(Report, Txn)>),
}

/// What comes from the tasks.
pub(super) enum Event<T> {
    /// A part, and the piece that it is of.
    Part(usize, T),
    /// All parts of this piece have come.
    Done(usize),
}

/// Where a task sends its parts.
pub(super) struct Outlet<T> {
    to: UnboundedSender<Message<T>>,
    flow: Arc<Flow>,
}

impl<T> Outlet<T> {
    pub async fn send(&self, piece: usize, part: T) -> Result<()> {
        loop {
            let mut changed = pin!(self.flow.changed.notified());
            changed.as_mut().enable();
            let first = self.flow.now.load(Relaxed) == piece;
            if first || self.flow.ahead.load(Relaxed) < self.flow.most {
                break;
            }
            changed.await;
        }
        self.flow.ahead.fetch_add(1, Relaxed);
        let sent = self.to.send(Message::Part(piece, part));
        sent.map_err(|_| Error::Stopped)
    }
}

/// What a task says at its end.
struct Report {
    done: Result<()>,
    measures: Vec<Measure>,
    warnings: Vec<Raised>,
    marks: Vec<(usize, usize)>,
    warned: u64,
}

/// What a new task gets.
struct Start {
    params: Vec<OwnedValue>,
    account: Arc<Account>,
    stop: Stop,
    arena: usize,
    most_warnings: usize,
    built: Built,
}

pub(super) struct Team<J: Job> {
    job: Arc<J>,
    crew: Crew,
    /// How many tasks there may be.
    most: usize,
    tables: Vec<Arc<Table>>,
    /// The steps that run once for all tasks.
    once: Vec<u32>,
    pieces: Arc<Pieces>,
    flow: Arc<Flow>,
    to: UnboundedSender<Message<J::Part>>,
    from: UnboundedReceiver<Message<J::Part>>,
    tasks: JoinSet<()>,
    active: usize,
    warnings: Vec<(usize, Vec<Raised>)>,
}

/// What FoundationDB's sample of keys can tell apart.
const LEAST: i64 = 32 << 10;

/// If the rows have to come in order those of later pieces stay in memory, so pieces are smaller.
const LEAST_IN_ORDER: i64 = 256 << 10;
const MOST_IN_ORDER: usize = 256;

/// How many pieces there are for each task, which evens out that some take longer.
const PIECES: usize = 4;

/// How many parts can wait for each task.
const AHEAD: usize = 8;

/// How many tasks there are for each core if they mostly wait.
const WAITING: usize = 4;

/// The address of a step, which tells it apart from others.
pub(super) fn address<T>(of: &T) -> usize {
    std::ptr::from_ref(of).addr()
}

/// Collects the tables that some steps read.
fn tables(node: &dyn Node, all: &mut Vec<Arc<Table>>) {
    if let Some(t) = node.table()
        && !all.iter().any(|o| Arc::ptr_eq(o, t))
    {
        all.push(t.clone());
    }
    node.below().into_iter().for_each(|n| tables(n, all));
}

impl<J: Job> Team<J> {
    /// Divides the scan of a section. It returns nothing if one task does as well.
    pub async fn divided(
        run: &mut Run<'_>,
        job: &Arc<J>,
        ordered: bool,
    ) -> Result<Option<Team<J>>> {
        let Some(crew) = run.crew.clone() else {
            return Ok(None);
        };
        let most = match crew.wanted {
            0 => crew.cores.free(),
            n => n,
        };
        let section = job.section();
        let Some(scan) = section.spread().filter(|_| most > 1) else {
            return Ok(None);
        };
        let Some(ranges) = scan.ranges(run)? else {
            return Ok(None);
        };
        let (least, count) = match (crew.wanted, ordered) {
            (0, false) => (LEAST, most * PIECES),
            (0, true) => (LEAST_IN_ORDER, MOST_IN_ORDER),
            _ => (1, most * PIECES),
        };
        let pieces = run.txn()?.divide(ranges, least, count).await?;
        if pieces.len() == 1 || !section.prepare(run).await? {
            return Ok(None);
        }
        let mut once = vec![];
        let mut node = Some(section);
        while let Some(n) = node {
            once.extend(n.step());
            node = n.below().into_iter().next();
        }
        if let Some(&step) = once.last() {
            run.measure(step).pieces += pieces.len() as u64;
        }
        let mut team = Team::new(crew, job, most, (pieces.len(), pieces, address(scan)));
        team.once = once;
        team.hire(run, most).await?;
        Ok(Some(team))
    }

    /// For some pieces of work that mostly wait for FoundationDB.
    pub async fn over(run: &mut Run<'_>, job: &Arc<J>, count: usize) -> Result<Option<Team<J>>> {
        let Some(crew) = run.crew.clone().filter(|_| count > 1) else {
            return Ok(None);
        };
        let most = match crew.wanted {
            0 => crew.cores.free() * WAITING,
            n => n,
        };
        if most < 2 {
            return Ok(None);
        }
        let mut team = Team::new(crew, job, most, (count, vec![], 0));
        team.hire(run, most).await?;
        Ok(Some(team))
    }

    fn new(
        crew: Crew,
        job: &Arc<J>,
        most: usize,
        (count, ranges, scan): (usize, Vec<Ranges>, usize),
    ) -> Team<J> {
        let (to, from) = unbounded_channel();
        let mut all = vec![];
        tables(job.section(), &mut all);
        Team {
            job: job.clone(),
            crew,
            most,
            tables: all,
            once: vec![],
            pieces: Arc::new(Pieces {
                count,
                ranges,
                scan,
                next: AtomicUsize::new(0),
                active: AtomicUsize::new(0),
            }),
            flow: Arc::new(Flow {
                now: AtomicUsize::new(0),
                ahead: AtomicUsize::new(0),
                most: most * AHEAD,
                changed: Notify::new(),
            }),
            to,
            from,
            tasks: JoinSet::new(),
            active: 0,
            warnings: vec![],
        }
    }

    /// Adds tasks, as many as there are pieces left at most.
    async fn hire(&mut self, run: &mut Run<'_>, n: usize) -> Result<()> {
        let taken = self.pieces.next.load(Relaxed);
        let n = n.min(self.pieces.count.saturating_sub(taken));
        if n == 0 {
            return Ok(());
        }
        let tables: Vec<&Arc<Table>> = self.tables.iter().collect();
        for txn in run.txn()?.readers(n, &tables).await? {
            let start = Start {
                params: run.cx.params.clone(),
                account: run.account.clone(),
                stop: run.stop.clone(),
                arena: run.pool.most(),
                most_warnings: run.cx.most_warnings,
                built: run.built.clone(),
            };
            let to = self.to.clone();
            let portion = Portion {
                pieces: self.pieces.clone(),
                now: None,
                cores: (self.crew.wanted == 0).then(|| self.crew.cores.clone()),
                done: Box::new(move |n| _ = to.send(Message::Done(n))),
                marks: vec![],
            };
            let out = Outlet {
                to: self.to.clone(),
                flow: self.flow.clone(),
            };
            let seat = Seat::new(&self.crew.cores);
            let (job, front) = (self.job.clone(), self.crew.front.clone());
            self.pieces.active.fetch_add(1, Relaxed);
            self.active += 1;
            self.tasks.spawn(async move {
                let report = worked(&*job, &*front, start, portion, txn, &out).await;
                drop(seat);
                _ = out.to.send(Message::Left(Box::new(report)));
            });
        }
        Ok(())
    }

    /// Returns what comes next from the tasks, or nothing once all are done.
    pub async fn next(&mut self, run: &mut Run<'_>) -> Result<Option<Event<J::Part>>> {
        while self.active > 0 {
            let message = tokio::select! {
                biased;
                m = self.from.recv() => m,
                Some(Err(e)) = self.tasks.join_next() => match e.try_into_panic() {
                    Ok(p) => std::panic::resume_unwind(p),
                    Err(_) => None,
                },
            };
            match message {
                None => return Err(Error::Stopped),
                Some(Message::Part(piece, part)) => return Ok(Some(Event::Part(piece, part))),
                Some(Message::Done(piece)) => {
                    let cores = &self.crew.cores;
                    let more = self.crew.wanted == 0 && self.active < self.most;
                    if more && cores.free() > 0 && !cores.is_crowded() {
                        self.hire(run, 1).await?;
                    }
                    return Ok(Some(Event::Done(piece)));
                }
                Some(Message::Left(l)) => {
                    let (report, txn) = *l;
                    self.active -= 1;
                    run.txn()?.take_back(txn);
                    self.add(run, report)?;
                }
            }
        }
        // Warnings come in the order of the rows.
        self.warnings.sort_by_key(|(piece, _)| *piece);
        let all = self.warnings.drain(..).flat_map(|(_, w)| w);
        let room = run.cx.most_warnings.saturating_sub(run.cx.warnings.len());
        run.cx.warnings.extend(all.take(room));
        Ok(None)
    }

    /// Notes that some parts were taken, and which piece now is the first with others.
    pub fn taken(&self, parts: usize, now: usize) {
        self.flow.ahead.fetch_sub(parts, Relaxed);
        self.flow.now.store(now, Relaxed);
        self.flow.changed.notify_waiters();
    }

    fn add(&mut self, run: &mut Run<'_>, r: Report) -> Result<()> {
        for (step, m) in (0..).zip(&r.measures) {
            let once = self.once.contains(&step);
            run.measure(step).add(m, once);
        }
        run.cx.warned += r.warned;
        let (mut warnings, mut from) = (r.warnings.into_iter(), 0);
        for (piece, end) in r.marks {
            let of: Vec<Raised> = warnings.by_ref().take(end - from).collect();
            from = end;
            if !of.is_empty() {
                self.warnings.push((piece, of));
            }
        }
        r.done
    }
}

/// What a task does.
async fn worked<J: Job>(
    job: &J,
    front: &(dyn Any + Send + Sync),
    s: Start,
    portion: Portion,
    mut txn: Txn,
    out: &Outlet<J::Part>,
) -> (Report, Txn) {
    let (mut pool, mut numbers) = (Pool::new(s.arena), Numbers::default());
    let cx = Context::new(front, s.params);
    let mut run = Run::new(cx, s.account, &mut pool, s.stop, &mut numbers);
    run.cx.most_warnings = s.most_warnings;
    run.built = s.built;
    run.portion = Some(portion);
    run.txn = Some(&mut txn);
    let done = job.work(&mut run, out).await;
    let report = Report {
        done,
        measures: std::mem::take(&mut run.measures),
        warnings: std::mem::take(&mut run.cx.warnings),
        marks: run.portion.take().map_or(vec![], |p| p.marks),
        warned: run.cx.warned,
    };
    drop(run);
    (report, txn)
}
