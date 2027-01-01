//! What statements take and do on this server, and who is connected.
//!
//! All of this stays in the memory of the server. Counting has to cost next to nothing:
//!
//! * A statement is looked up once for each plan, which then knows its `Pattern`.
//! * Numbers are kept for each thread and added up by whoever reads them, see `Spread`.
//! * A session collects what it counts and hands it over once for each statement.

mod counters;
mod digest;
mod secrets;
pub mod tables;
mod tally;

pub use counters::Counter;
pub use digest::Reading;
pub use secrets::shown;
pub use tally::{One, SLOTS, Tally, bound};

use crate::front::lock;
use counters::{COUNTERS, command_of};
use digest::digest_text;
use fundb_engine::{Account, Charge, Counts};
use fundb_parser::Stmt;
use fundb_store::spread::Spread;
use fundb_store::{Database, Stop};
use smallvec::SmallVec;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// What the numbers of all statements are divided by.
pub const GROUPS: [&str; 6] = ["select", "insert", "update", "delete", "commit", "other"];

/// The group of a statement.
fn group_of(s: Option<&Stmt>) -> usize {
    match s {
        Some(Stmt::Select(_) | Stmt::SetOpr(_)) => 0,
        Some(Stmt::Insert(_) | Stmt::LoadData(_)) => 1,
        Some(Stmt::Update(_)) => 2,
        Some(Stmt::Delete(_)) => 3,
        Some(Stmt::Commit(_)) => 4,
        _ => 5,
    }
}

/// What statements that differ only in values have in common.
#[derive(Debug, Default)]
pub struct Pattern {
    pub schema: Option<Box<str>>,
    /// A hash of `text`. Nothing for what stands for all others.
    pub digest: String,
    pub text: String,
    pub tally: Spread<Tally>,
}

/// How many patterns are told apart. Later ones count together.
const PATTERNS: usize = 4000;

/// The bytes that a pattern takes besides its texts, as long as threads do not meet there.
const PATTERN: usize = size_of::<Pattern>() + 200;

/// A database, a zero byte and the text of a digest.
type Key = Box<[u8]>;

/// A statement for `Stats::add`.
pub struct About<'a> {
    /// Keeps its pattern, so that it has to be looked up only once.
    pub known: Option<&'a OnceLock<Arc<Pattern>>>,
    pub schema: Option<&'a str>,
    pub text: &'a [u8],
    pub reading: Reading,
    /// Nothing if it could not be parsed.
    pub statement: Option<&'a Stmt>,
}

/// What a thread counts.
struct Worker {
    counters: [u64; COUNTERS],
    groups: [Tally; GROUPS.len()],
    rows: Counts,
}

impl Default for Worker {
    fn default() -> Worker {
        Worker {
            counters: [0; COUNTERS],
            groups: Default::default(),
            rows: Counts::default(),
        }
    }
}

/// The statistics of a server.
pub struct Stats {
    pub db: Database,
    /// The memory of all sessions.
    pub account: Arc<Account>,
    pub started: Instant,
    workers: Spread<Worker>,
    patterns: RwLock<HashMap<Key, Arc<Pattern>>>,
    rest: Arc<Pattern>,
    charge: Mutex<Charge>,
    sessions: Mutex<BTreeMap<u64, Arc<Slot>>>,
    most_sessions: AtomicUsize,
    /// Statements that needed too much memory.
    pub too_large: AtomicU64,
}

/// A session as others see it.
pub struct Slot {
    pub id: u64,
    pub user: String,
    pub host: String,
    /// Where the client comes from, with its port if it has one.
    pub address: String,
    pub stop: Stop,
    /// Ends the session.
    pub end: Arc<dyn Fn() + Send + Sync>,
    doing: Mutex<Doing>,
    /// The client is slow to take the result.
    pub sending: AtomicBool,
}

/// What a session does.
#[derive(Clone)]
pub struct Doing {
    /// The statement, or nothing while the client is waited for.
    pub text: Vec<u8>,
    pub busy: bool,
    pub prepared: bool,
    /// When this began.
    pub since: Instant,
    pub schema: Option<Arc<str>>,
}

/// How much of a statement others can see.
const SHOWN: usize = 64 << 10;
/// More than this does not stay in the memory of a session that waits.
const KEPT: usize = 1 << 10;

impl Slot {
    pub fn new(
        id: u64,
        user: &str,
        host: &str,
        address: String,
        stop: Stop,
        end: Arc<dyn Fn() + Send + Sync>,
    ) -> Slot {
        Slot {
            id,
            user: user.into(),
            host: host.into(),
            address,
            stop,
            end,
            doing: Mutex::new(Doing {
                text: vec![],
                busy: false,
                prepared: false,
                since: Instant::now(),
                schema: None,
            }),
            sending: AtomicBool::new(false),
        }
    }

    pub fn begins(&self, text: &[u8], prepared: bool, now: Instant) {
        let mut d = lock(&self.doing);
        d.text.extend_from_slice(&text[..text.len().min(SHOWN)]);
        (d.busy, d.prepared, d.since) = (true, prepared, now);
    }

    pub fn ends(&self, now: Instant) {
        let mut d = lock(&self.doing);
        d.text.clear();
        d.text.shrink_to(KEPT);
        (d.busy, d.since) = (false, now);
    }

    pub fn uses(&self, schema: Option<Arc<str>>) {
        lock(&self.doing).schema = schema;
    }

    pub fn doing(&self) -> Doing {
        lock(&self.doing).clone()
    }
}

/// What a session counts for itself. Most use few counters, so lists are small and quick.
#[derive(Clone, Debug, Default)]
pub struct Own {
    /// Counters that are not 0, and their values.
    which: SmallVec<[u8; 16]>,
    values: Vec<u64>,
    /// What was not added to those of the server yet.
    fresh: SmallVec<[Counter; 6]>,
    pub received: u64,
    pub sent: u64,
    /// The bytes that the next statement is to tell.
    unseen: (u64, u64),
}

impl Own {
    pub fn count(&mut self, c: Counter) {
        self.fresh.push(c);
        match self.which.iter().position(|x| *x == c as u8) {
            Some(i) => self.values[i] += 1,
            None => {
                self.which.push(c as u8);
                self.values.push(1);
            }
        }
    }

    /// Counts a statement by its kind.
    pub fn statement(&mut self, s: &Stmt) {
        self.count(Counter::Queries);
        if let Some(c) = command_of(s) {
            self.count(c);
        }
    }

    /// What the session has counted in the status variable with this name.
    fn named(&self, name: &str) -> u64 {
        let named = |c: &u8| Counter::NAMES[*c as usize] == name;
        let at = self.which.iter().position(named);
        at.map_or(0, |i| self.values[i])
    }

    pub fn traffic(&mut self, received: u64, sent: u64) {
        self.received += received;
        self.sent += sent;
        self.unseen.0 += received;
        self.unseen.1 += sent;
    }
}

impl Stats {
    pub fn new(db: Database, account: Arc<Account>) -> Stats {
        Stats {
            db,
            charge: Mutex::new(Charge::new(&account)),
            account,
            started: Instant::now(),
            workers: Spread::wide(),
            patterns: RwLock::default(),
            rest: Arc::default(),
            sessions: Mutex::default(),
            most_sessions: AtomicUsize::new(0),
            too_large: AtomicU64::new(0),
        }
    }

    fn find(&self, schema: Option<&str>, text: &[u8], how: Reading) -> Arc<Pattern> {
        let text = digest_text(text, how);
        let key = [schema.unwrap_or_default().as_bytes(), &[0], text.as_bytes()].concat();
        let key = key.into_boxed_slice();
        let read = self.patterns.read();
        let read = read.unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(p) = read.get(&key) {
            return p.clone();
        }
        drop(read);
        let all = self.patterns.write();
        let mut all = all.unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(p) = all.get(&key) {
            return p.clone();
        }
        let size = PATTERN + 2 * key.len() + 64;
        if all.len() >= PATTERNS || lock(&self.charge).add(size).is_err() {
            return self.rest.clone();
        }
        let p = Arc::new(Pattern {
            schema: schema.map(Into::into),
            digest: digest::hash(&text),
            text,
            tally: Spread::default(),
        });
        all.insert(key, p.clone());
        p
    }

    /// Adds a statement to what there is about its pattern, its group and the server.
    pub fn add(&self, own: &mut Own, about: About, one: &mut One, rows: &Counts) {
        (one.received, one.returned) = std::mem::take(&mut own.unseen);
        let text = || shown(about.text, tables::SAMPLE);
        let found;
        let pattern = match about.known.and_then(OnceLock::get) {
            Some(p) if p.schema.as_deref() == about.schema => p,
            _ => {
                found = self.find(about.schema, about.text, about.reading);
                // What counts with all others may get its own later.
                if let Some(known) = about.known
                    && !Arc::ptr_eq(&found, &self.rest)
                {
                    _ = known.set(found.clone());
                }
                &found
            }
        };
        pattern.tally.with(|t| t.add_one(one, Some(text)));
        self.workers.with(|w| {
            w.groups[group_of(about.statement)].add_one(one, None::<fn() -> String>);
            w.rows.inserted += rows.inserted;
            w.rows.updated += rows.updated;
            w.rows.deleted += rows.deleted;
            own.fresh
                .drain(..)
                .for_each(|c| w.counters[c as usize] += 1);
        });
    }

    /// Adds what a session has counted outside of statements.
    pub fn settle(&self, own: &mut Own) {
        let (received, sent) = std::mem::take(&mut own.unseen);
        self.workers.with(|w| {
            let t = &mut w.groups[group_of(None)];
            t.received += received;
            t.returned += sent;
            own.fresh
                .drain(..)
                .for_each(|c| w.counters[c as usize] += 1);
        });
    }

    pub fn count(&self, c: Counter) {
        self.workers.with(|w| w.counters[c as usize] += 1);
    }

    /// All counters with their names, in the order of these.
    pub fn counters(&self) -> Vec<(&'static str, u64)> {
        let mut sum = [0; COUNTERS];
        self.workers.each(|w| {
            for (s, n) in sum.iter_mut().zip(w.counters) {
                *s += n;
            }
        });
        Counter::NAMES.iter().copied().zip(sum).collect()
    }

    /// What all statements of each of `GROUPS` took.
    pub fn groups(&self) -> [Tally; GROUPS.len()] {
        let mut sums: [Tally; GROUPS.len()] = Default::default();
        self.workers.each(|w| {
            for (s, t) in sums.iter_mut().zip(&w.groups) {
                s.add(t);
            }
        });
        sums
    }

    /// Rows that statements have changed.
    pub fn rows(&self) -> Counts {
        let mut sum = Counts::default();
        self.workers.each(|w| {
            sum.inserted += w.rows.inserted;
            sum.updated += w.rows.updated;
            sum.deleted += w.rows.deleted;
        });
        sum
    }

    /// All patterns with what their statements took, those with the most time first.
    pub fn patterns(&self) -> Vec<(Arc<Pattern>, Tally)> {
        let all = self.patterns.read();
        let all = all.unwrap_or_else(std::sync::PoisonError::into_inner);
        let list = all.values().chain([&self.rest]).cloned();
        let list: Vec<_> = list.collect();
        drop(all);
        let sum = |p: Arc<Pattern>| {
            let mut t = Tally::default();
            p.tally.each(|part| t.add(part));
            (p, t)
        };
        let mut out: Vec<_> = list
            .into_iter()
            .map(sum)
            .filter(|(_, t)| t.count > 0)
            .collect();
        out.sort_by_key(|(_, t)| std::cmp::Reverse(t.time));
        out
    }

    /// Starts the numbers of the patterns anew. Plans go on using theirs.
    pub fn forget_patterns(&self) {
        let all = self.patterns.write();
        let mut all = all.unwrap_or_else(std::sync::PoisonError::into_inner);
        all.retain(|_, p| {
            p.tally.each(|t| *t = Tally::default());
            Arc::strong_count(p) > 1
        });
        self.rest.tally.each(|t| *t = Tally::default());
        let size = |(k, _): (&Key, _)| PATTERN + 2 * k.len() + 64;
        _ = lock(&self.charge).set(all.iter().map(size).sum());
    }

    pub fn enter(&self, s: Arc<Slot>) {
        let mut all = lock(&self.sessions);
        all.insert(s.id, s);
        self.most_sessions.fetch_max(all.len(), Relaxed);
    }

    pub fn leave(&self, id: u64) {
        lock(&self.sessions).remove(&id);
    }

    pub fn session(&self, id: u64) -> Option<Arc<Slot>> {
        lock(&self.sessions).get(&id).cloned()
    }

    /// All sessions in the order of their numbers.
    pub fn sessions(&self) -> Vec<Arc<Slot>> {
        lock(&self.sessions).values().cloned().collect()
    }

    pub fn connections(&self) -> usize {
        lock(&self.sessions).len()
    }

    /// How many statements run now.
    pub fn running(&self) -> usize {
        let all = lock(&self.sessions);
        all.values().filter(|s| lock(&s.doing).busy).count()
    }

    /// The most sessions at the same time.
    pub fn most_connections(&self) -> usize {
        self.most_sessions.load(Relaxed)
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }
}
