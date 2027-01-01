//! What accounts and tenants use, and how they are held to their limits.
//!
//! A server counts in the memory of a `Meter` for each of them, and adds that up in the database
//! every few seconds. All of it is below one key of the instance that has the list, `"k"` for
//! accounts and `"z"` for tenants:
//!
//! ```text
//! (.., "b", who)          units that may be used, see `Savings`
//! (.., "a", who)          what it has used, see `Use::bytes`
//! (.., "u", hour, who)    the same for an hour since 1970, for tenants (.., "u", who, hour)
//! (.., "s", server)       when a server last told something, and the number of that report
//! (.., "c", server, who)  how many clients it had then
//! ```
//!
//! The read version of FoundationDB serves as a clock that all servers share.

use crate::catalog::{AccountName, TenantLimits};
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::keys::{KeyRange, Keyspace, joined};
use crate::spread::Spread;
use crate::tuple::{Pack, Reader};
use crate::txn::Txn;
use fundb_fdb::{RangeOptions, Snapshot};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

/// By how much the read version grows in a second.
const SECOND: i64 = 1_000_000;

/// For how long units from the database should last. That is longer than the time between two
/// calls of `Meters::tick`.
const GRANT: Duration = Duration::from_millis(250);

/// How finely units are given to statements when there are few, in milliseconds.
const SLOT: u128 = 10;

/// How often servers add up what was used, and for how long the others go by what they have said.
const REPORT_EVERY: Duration = Duration::from_secs(5);
const VALID: i64 = 15 * SECOND;

/// What a server has left behind is removed after an hour.
const GONE: i64 = 3600 * SECOND;

/// For how many hours the use of accounts is kept.
const KEPT: i64 = 90 * 24;

/// The most hours that are listed at once, and that one transaction reads.
const MOST_HOURS: usize = 1_000_000;
const HOURS_AT_ONCE: usize = 50_000;

/// How long somebody waits before the next try to get units, if there are not many who wait.
const AGAIN: Duration = Duration::from_millis(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What statements have used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Use {
    pub statements: u64,
    /// To FoundationDB, for reads.
    pub requests: u64,
    pub rows: u64,
    pub read: u64,
    /// Transactions that have written something, and how many bytes.
    pub commits: u64,
    pub written: u64,
    /// Microseconds without units.
    pub waited: u64,
}

const KINDS: usize = 7;

impl Use {
    fn numbers(&self) -> [u64; KINDS] {
        let u = self;
        [
            u.statements,
            u.requests,
            u.rows,
            u.read,
            u.commits,
            u.written,
            u.waited,
        ]
    }

    fn of(n: [u64; KINDS]) -> Use {
        Use {
            statements: n[0],
            requests: n[1],
            rows: n[2],
            read: n[3],
            commits: n[4],
            written: n[5],
            waited: n[6],
        }
    }

    pub fn add(&mut self, o: &Use) {
        let (a, b) = (self.numbers(), o.numbers());
        *self = Use::of(std::array::from_fn(|i| a[i] + b[i]));
    }

    /// What was added since an earlier state.
    pub fn since(&self, o: &Use) -> Use {
        let (a, b) = (self.numbers(), o.numbers());
        Use::of(std::array::from_fn(|i| a[i].saturating_sub(b[i])))
    }

    /// Request units in thousandths. One is worth 8 read requests, or 64 KiB read, or 3000 rows
    /// read, which stands for the work of the processor, or a transaction that writes, or 1 KiB
    /// written with keys and indexes. CockroachDB and TiDB use these proportions too.
    pub fn units(&self) -> u64 {
        self.requests * 125
            + self.read * 1000 / (64 << 10)
            + self.rows / 3
            + self.commits * 1000
            + self.written * 1000 / 1024
    }

    /// The numbers one after the other, as FoundationDB can add them: none of them gets so large
    /// that it reaches the next one.
    fn bytes(&self) -> Vec<u8> {
        bytes(&self.numbers().map(|n| n as i64))
    }

    fn read(b: &[u8]) -> Use {
        let n = numbers::<KINDS>(b).unwrap_or_default();
        Use::of(n.map(|n| n as u64))
    }
}

fn bytes(all: &[i64]) -> Vec<u8> {
    all.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn numbers<const N: usize>(b: &[u8]) -> Option<[i64; N]> {
    let (all, _) = b.as_chunks();
    Some(<[_; N]>::try_from(all).ok()?.map(i64::from_le_bytes))
}

impl TenantLimits {
    /// The most units that can be saved. With less than those of a second not all that is earned
    /// could be used.
    fn most_saved(&self) -> i64 {
        self.units * self.burst_seconds.max(1)
    }
}

/// Units that were not used yet, in thousandths. Both numbers grow with time: what is saved by
/// what the owner earns, and the burst by what it may use at most.
struct Savings {
    saved: i64,
    burst: i64,
    /// When that was so.
    version: i64,
}

impl Savings {
    fn read(b: Option<&[u8]>, l: &TenantLimits, now: i64) -> Savings {
        let (most, peak) = (l.most_saved() * 1000, l.burst() * 1000);
        // Who is new can burst right away.
        let stored = b.and_then(numbers).unwrap_or([most, peak, now]);
        let seconds = (now - stored[2]).max(0) as f64 / SECOND as f64;
        let grown = |n: i64, by: i64, most: i64| {
            let n = n as f64 + by as f64 * seconds;
            n.min(most as f64) as i64
        };
        Savings {
            saved: grown(stored[0], l.units * 1000, most),
            burst: grown(stored[1], peak, peak),
            version: now,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        bytes(&[self.saved, self.burst, self.version])
    }
}

/// How many units a server may use, in thousandths since the meter began.
#[derive(Debug, Default)]
struct Grant {
    total: i64,
    /// There are no more.
    scarce: bool,
    /// The last part of a scarce total may be used little by little, so that statements do not
    /// wait for long and then start all at once.
    part: i64,
    begin: Option<Instant>,
    /// The present slot, and what statements that were let in during it will take.
    slot: u128,
    ahead: i64,
}

impl Grant {
    fn at(&self, now: Instant) -> i64 {
        let passed = self.begin.map_or(GRANT, |b| now.duration_since(b));
        let left = GRANT.saturating_sub(passed).as_secs_f64() / GRANT.as_secs_f64();
        self.total - (self.part as f64 * left) as i64
    }
}

/// How fast units were used lately.
#[derive(Debug, Default)]
struct Pace {
    before: i64,
    since: Option<Instant>,
    /// Thousandths of units per second.
    rate: f64,
}

/// Adds up what somebody uses on this server, and holds it to the limits.
#[derive(Debug, Default)]
pub struct Meter {
    used: Spread<Use>,
    limits: Mutex<TenantLimits>,
    /// Whether these have units.
    limited: AtomicBool,
    grant: Mutex<Grant>,
    pace: Mutex<Pace>,
    /// Somebody has waited since this was reset.
    short: AtomicBool,
    waiting: AtomicUsize,
    /// Wakes who gets new grants: units are missing only on this server.
    hungry: Arc<Notify>,
    /// Clients here and, as far as is known, of other servers.
    here: AtomicI64,
    others: AtomicI64,
    /// What the database has of this.
    told: Mutex<(Use, i64)>,
}

/// A client who is connected, as long as this exists.
#[derive(Debug)]
pub struct Client(Arc<Meter>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.here.fetch_sub(1, Relaxed);
    }
}

/// Counts somebody who waits.
struct Waiter<'a>(&'a AtomicUsize);

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

impl Meter {
    /// Counts something.
    pub fn add(&self, u: &Use) {
        self.used.with(|sum| sum.add(u));
    }

    /// All that was counted here.
    pub fn used(&self) -> Use {
        let mut sum = Use::default();
        self.used.each(|u| sum.add(u));
        sum
    }

    fn units(&self) -> i64 {
        self.used().units() as i64
    }

    pub fn limits(&self) -> TenantLimits {
        lock(&self.limits).clone()
    }

    pub fn set_limits(&self, l: &TenantLimits) {
        let mut own = lock(&self.limits);
        if *own == *l {
            return;
        }
        if own.units == 0 && l.units > 0 {
            // What was used before is free.
            let before = self.units();
            *lock(&self.pace) = Pace {
                before,
                since: Some(Instant::now()),
                rate: 0.0,
            };
            *lock(&self.grant) = Grant {
                total: before,
                ..Grant::default()
            };
        }
        self.limited.store(l.units > 0, Relaxed);
        *own = l.clone();
    }

    /// Lets a client in, or returns how many there are if that is the limit. Without a limit of its
    /// own there can be `usual` ones on this server, or any number if that is 0.
    pub fn connect(self: &Arc<Meter>, usual: i64) -> Result<Client, i64> {
        let most = lock(&self.limits).connections;
        let here = self.here.fetch_add(1, Relaxed);
        let (before, most) = match most > 0 {
            true => (here + self.others.load(Relaxed), most),
            false => (here, usual),
        };
        let client = Client(self.clone());
        match most > 0 && before >= most {
            true => Err(before),
            false => Ok(client),
        }
    }

    /// How many clients there are on this server.
    pub fn clients(&self) -> i64 {
        self.here.load(Relaxed)
    }

    /// Notes that somebody has to wait.
    fn lacks(&self, g: &Grant) -> bool {
        self.short.store(true, Relaxed);
        if !g.scarce {
            self.hungry.notify_one();
        }
        true
    }

    /// Whether a statement has to wait before it begins.
    fn refuses(&self) -> bool {
        let used = self.used();
        let (units, now) = (used.units() as i64, Instant::now());
        let mut g = lock(&self.grant);
        if !g.scarce {
            return units >= g.total && self.lacks(&g);
        }
        // What a statement takes is counted while it runs. Until then it is taken for an average
        // one, as otherwise all that wait would start together.
        let passed = g.begin.map_or(0, |b| now.duration_since(b).as_millis());
        if passed / SLOT != g.slot {
            (g.slot, g.ahead) = (passed / SLOT, 0);
        }
        if units + g.ahead >= g.at(now) {
            return self.lacks(&g);
        }
        g.ahead += units / used.statements.max(1) as i64;
        false
    }

    /// Whether a statement under way has used more than there is.
    fn is_spent(&self) -> bool {
        let units = self.units();
        let g = lock(&self.grant);
        units >= g.at(Instant::now()) && self.lacks(&g)
    }

    /// Waits until there are units for a statement that begins, or for one under way. Returns
    /// whether that was necessary.
    pub async fn wait(&self, begins: bool) -> bool {
        let short = || {
            self.limited.load(Relaxed)
                && match begins {
                    true => self.refuses(),
                    false => self.is_spent(),
                }
        };
        if !short() {
            return false;
        }
        let n = self.waiting.fetch_add(1, Relaxed);
        let _waiter = Waiter(&self.waiting);
        loop {
            tokio::time::sleep(AGAIN * (1 + n as u32 / 100)).await;
            if !short() {
                return true;
            }
        }
    }

    /// How many more units this server wants to have, or less than 1 if it has enough.
    fn wants(&self, now: Instant) -> i64 {
        let (used, burst) = (self.units(), lock(&self.limits).burst());
        let mut p = lock(&self.pace);
        let passed = p.since.map_or(1.0, |s| now.duration_since(s).as_secs_f64());
        if passed > 0.05 {
            p.rate = (p.rate + (used - p.before) as f64 / passed.min(1.0)) / 2.0;
            (p.before, p.since) = (used, Some(now));
        }
        // A server without work keeps enough for the start of a burst.
        let enough = (2.0 * p.rate * GRANT.as_secs_f64()) as i64;
        let mut g = lock(&self.grant);
        let want = used + enough.max(burst * 1000 / 8) - g.total;
        if want <= 0 && g.scarce {
            (g.scarce, g.part) = (false, 0);
        }
        want
    }

    fn get(&self, got: i64, want: i64) {
        let (used, now) = (self.units(), Instant::now());
        let mut g = lock(&self.grant);
        let open = g.at(now);
        *g = Grant {
            total: g.total + got,
            scarce: got < want,
            begin: Some(now),
            ..Grant::default()
        };
        if g.scarce {
            g.part = (g.total - open).min((g.total - used).max(0));
        }
    }
}

/// Who has a meter: accounts or tenants.
pub trait Subject: Clone + Ord + Send + Sync + 'static {
    /// The first element of the keys.
    const PART: &'static str;
    /// Hours come before subjects in the keys, so that old ones can be removed.
    const BY_HOUR: bool;

    fn put(&self, key: &mut Vec<u8>);
    fn read(key: &mut Reader<'_>) -> Option<Self>;
}

impl Subject for AccountName {
    const PART: &'static str = "k";
    const BY_HOUR: bool = true;

    fn put(&self, key: &mut Vec<u8>) {
        key.put_text(&self.user);
        key.put_text(&self.host);
    }

    fn read(key: &mut Reader<'_>) -> Option<AccountName> {
        let mut text = || Some(key.element().ok()?.as_text()?.to_string());
        Some(AccountName {
            user: text()?,
            host: text()?,
        })
    }
}

/// The number of a tenant.
impl Subject for i64 {
    const PART: &'static str = "z";
    const BY_HOUR: bool = false;

    fn put(&self, key: &mut Vec<u8>) {
        key.put_int(*self);
    }

    fn read(key: &mut Reader<'_>) -> Option<i64> {
        key.element().ok()?.as_int()
    }
}

/// What the keys of one kind begin with, and the key for a subject.
fn part<S: Subject>(ks: &Keyspace, name: &str) -> Vec<u8> {
    crate::key!(ks, S::PART, name)
}

fn of<S: Subject>(ks: &Keyspace, name: &str, who: &S) -> Vec<u8> {
    let mut key = part::<S>(ks, name);
    who.put(&mut key);
    key
}

fn of_hour<S: Subject>(ks: &Keyspace, hour: i64, who: &S) -> Vec<u8> {
    let mut key = part::<S>(ks, "u");
    if S::BY_HOUR {
        key.put_int(hour);
        who.put(&mut key);
    } else {
        who.put(&mut key);
        key.put_int(hour);
    }
    key
}

fn read_hour<S: Subject>(key: &[u8]) -> Option<(S, i64)> {
    let mut key = Reader::new(key);
    if S::BY_HOUR {
        let hour = key.element().ok()?.as_int()?;
        return Some((S::read(&mut key)?, hour));
    }
    Some((S::read(&mut key)?, key.element().ok()?.as_int()?))
}

/// Hours since 1970.
fn hour() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_secs() as i64 / 3600)
}

/// The values for one subject or for all.
async fn values<S: Subject, T>(
    view: &Snapshot,
    ks: &Keyspace,
    name: &str,
    only: Option<&S>,
    read: impl Fn(&[u8]) -> T,
) -> Result<BTreeMap<S, T>> {
    let mut out = BTreeMap::new();
    if let Some(s) = only {
        if let Some(v) = view.get(&of(ks, name, s)).await? {
            out.insert(s.clone(), read(&v));
        }
        return Ok(out);
    }
    let prefix = part::<S>(ks, name);
    let r = KeyRange::below(&prefix);
    let rows = view.get_range(&r.begin, &r.end, RangeOptions::all());
    for kv in rows.collect().await?.iter() {
        if let Some(s) = S::read(&mut Reader::new(&kv.key[prefix.len()..])) {
            out.insert(s, read(kv.value));
        }
    }
    Ok(out)
}

/// How many clients there are, and on how many servers.
type Clients<S> = BTreeMap<S, (i64, i64)>;

/// What servers have told lately, except for one of them. What others have left behind is removed
/// if `tidy` is set.
async fn clients<S: Subject>(t: &mut Txn, except: &str, tidy: bool) -> Result<Clients<S>> {
    let ks = t.database().keyspace().clone();
    let now = t.read_version().await?;
    let view = t.tr.snapshot();
    let (servers, clients) = (part::<S>(&ks, "s"), part::<S>(&ks, "c"));
    let all = |prefix| {
        let r = KeyRange::below(prefix);
        view.get_range(&r.begin, &r.end, RangeOptions::all())
    };
    let (told, had) = (all(&servers), all(&clients));
    let mut there = HashSet::new();
    for kv in told.collect().await?.iter() {
        let name = &kv.key[servers.len()..];
        let age = now - numbers::<2>(kv.value).map_or(0, |n| n[0]);
        if Reader::new(name).element()?.as_text() == Some(except) {
            continue;
        }
        if age.abs() < VALID {
            there.insert(name.to_vec());
        } else if tidy && age > GONE {
            let r = KeyRange::below(&joined(&clients, name));
            let tr = t.writes();
            tr.clear(kv.key);
            tr.clear_range(&r.begin, &r.end);
        }
    }
    let mut out = Clients::new();
    for kv in had.collect().await?.iter() {
        let rest = &kv.key[clients.len()..];
        let mut key = Reader::new(rest);
        key.element()?;
        if !there.contains(&rest[..rest.len() - key.rest.len()]) {
            continue;
        }
        if let (Some(who), Some([n])) = (S::read(&mut key), numbers(kv.value)) {
            let sum = out.entry(who).or_default();
            sum.0 += n;
            sum.1 += 1;
        }
    }
    Ok(out)
}

/// Something new for the database.
struct Change<S> {
    who: S,
    meter: Arc<Meter>,
    used: Use,
    clients: i64,
}

/// What `tick` knows.
struct Books<S> {
    last: Option<Instant>,
    /// The number of the last report that is in the database.
    number: i64,
    /// The next report. It may be there already, if the server does not know how the last try
    /// has ended.
    open: Vec<Change<S>>,
    /// The hour in which old ones were last removed.
    hour: i64,
}

/// The meters of all accounts or tenants that this server works for.
pub struct Meters<S> {
    /// The instance with the list.
    db: Database,
    /// A name that no other server has or had.
    server: String,
    pub hungry: Arc<Notify>,
    all: Mutex<BTreeMap<S, Arc<Meter>>>,
    books: tokio::sync::Mutex<Books<S>>,
}

impl<S: Subject> Meters<S> {
    pub fn new(db: Database) -> Meters<S> {
        let random = crate::locks::random;
        Meters {
            db,
            server: format!("{:016x}{:016x}", random(), random()),
            hungry: Arc::default(),
            all: Mutex::default(),
            books: tokio::sync::Mutex::new(Books {
                last: None,
                number: 0,
                open: vec![],
                hour: 0,
            }),
        }
    }

    /// Returns the meter of somebody with these limits.
    pub fn of(&self, who: &S, limits: &TenantLimits) -> Arc<Meter> {
        let mut all = lock(&self.all);
        let new = || {
            Arc::new(Meter {
                hungry: self.hungry.clone(),
                ..Meter::default()
            })
        };
        let m = all.entry(who.clone()).or_insert_with(new);
        m.set_limits(limits);
        m.clone()
    }

    /// Returns all of them in order.
    pub fn all(&self) -> Vec<(S, Arc<Meter>)> {
        let all = lock(&self.all);
        all.iter().map(|(s, m)| (s.clone(), m.clone())).collect()
    }

    /// Applies limits that may have changed. Somebody without any is gone, and is forgotten once
    /// nobody uses the meter and all of it is told.
    pub fn follow(&self, limits: impl Fn(&S) -> Option<TenantLimits>) {
        lock(&self.all).retain(|who, m| {
            let there = limits(who);
            m.set_limits(there.as_ref().unwrap_or(&TenantLimits::default()));
            there.is_some() || Arc::strong_count(m) > 1 || *lock(&m.told) != (m.used(), 0)
        });
    }

    /// Whether somebody had to wait since the last call.
    pub fn were_short(&self) -> bool {
        let all = lock(&self.all);
        // Each of them has to be reset.
        let short = all.values().filter(|m| m.short.swap(false, Relaxed));
        short.count() > 0
    }

    /// Does what is due. This is to be called at least every 200 milliseconds, and when `hungry`
    /// says so. `last` tells that the server ends.
    pub async fn tick(&self, last: bool) -> Result<()> {
        let mut books = self.books.lock().await;
        if !last {
            self.earn().await?;
            if books.last.is_some_and(|l| l.elapsed() < REPORT_EVERY) {
                return Ok(());
            }
        }
        books.last = Some(Instant::now());
        if last && !books.open.is_empty() {
            self.report(&mut books, last).await?; // that of an earlier time
        }
        self.report(&mut books, last).await
    }

    /// Takes units from the database for all who need some.
    async fn earn(&self) -> Result<()> {
        let now = Instant::now();
        let mut wants = vec![];
        for (who, m) in self.all() {
            if m.limited.load(Relaxed)
                && let n @ 1.. = m.wants(now)
            {
                wants.push((of(self.db.keyspace(), "b", &who), m.limits(), m, n));
            }
        }
        // Not too many at once, as other servers want the same.
        for wants in wants.chunks(50) {
            let got = crate::update!(self.db, t, {
                let asked: Vec<_> = wants.iter().map(|(key, ..)| t.tr.get(key)).collect();
                let now = t.read_version().await?;
                let mut got = Vec::with_capacity(wants.len());
                for ((key, limits, _, want), b) in wants.iter().zip(asked) {
                    let mut s = Savings::read(b.await?.as_deref(), limits, now);
                    let n = (*want).min(s.saved).min(s.burst).max(0);
                    s.saved -= n;
                    s.burst -= n;
                    t.writes().set(key, &s.bytes());
                    got.push(n);
                }
                Ok(got)
            })?;
            for ((_, _, m, want), got) in wants.iter().zip(got) {
                m.get(got, *want);
            }
        }
        Ok(())
    }

    /// Adds up what was used since the last time, and learns about the clients of other servers.
    async fn report(&self, books: &mut Books<S>, last: bool) -> Result<()> {
        let all = self.all();
        let (mut busy, mut limited) = (false, false);
        let again = !books.open.is_empty();
        for (who, m) in &all {
            let clients = if last { 0 } else { m.clients() };
            busy |= clients > 0;
            limited |= lock(&m.limits).connections > 0;
            let used = m.used();
            if !again && *lock(&m.told) != (used, clients) {
                books.open.push(Change {
                    who: who.clone(),
                    meter: m.clone(),
                    used,
                    clients,
                });
            }
        }
        if books.open.is_empty() && !busy {
            return Ok(()); // a server without work costs nothing
        }
        let (next, hour) = (books.number + 1, hour());
        let (changes, pruned, ks) = (&books.open, books.hour, self.db.keyspace());
        let (mut mine, mut here) = (part::<S>(ks, "s"), part::<S>(ks, "c"));
        mine.put_text(&self.server);
        here.put_text(&self.server);
        let others = crate::update!(self.db, t, {
            let others = match limited {
                true => clients::<S>(t, &self.server, true).await?,
                false => Clients::new(),
            };
            let before = t.tr.get(&mine).await?;
            let before = before.and_then(|b| numbers::<2>(&b));
            if before.is_some_and(|b| b[1] >= next) {
                return Ok(others); // the last try has succeeded after all
            }
            let now = t.read_version().await?;
            let tr = t.writes();
            for c in changes {
                let (used, clients) = *lock(&c.meter.told);
                let more = c.used.since(&used);
                if more != Use::default() {
                    tr.add(&of(ks, "a", &c.who), &more.bytes());
                    tr.add(&of_hour(ks, hour, &c.who), &more.bytes());
                }
                let mut key = here.clone();
                c.who.put(&mut key);
                match c.clients {
                    n if n == clients => {}
                    0 => tr.clear(&key),
                    n => tr.set(&key, &bytes(&[n])),
                }
            }
            if S::BY_HOUR && hour != pruned {
                let begin = part::<S>(ks, "u");
                let mut end = begin.clone();
                end.put_int(hour - KEPT);
                tr.clear_range(&begin, &end);
            }
            tr.set(&mine, &bytes(&[now, next]));
            Ok(others)
        })?;
        (books.number, books.hour) = (next, hour);
        for c in books.open.drain(..) {
            *lock(&c.meter.told) = (c.used, c.clients);
        }
        if limited {
            for (who, m) in &all {
                m.others.store(others.get(who).map_or(0, |n| n.0), Relaxed);
            }
        }
        Ok(())
    }
}

/// What there is to know about the use of somebody.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Since it was created.
    pub used: Use,
    /// Request units, if there is a limit.
    pub saved: i64,
    pub clients: i64,
    pub servers: i64,
}

/// The use in an hour since 1970.
#[derive(Clone, Debug, PartialEq)]
pub struct Hour<S> {
    pub who: S,
    pub hour: i64,
    pub used: Use,
}

impl Database {
    /// Returns reports about those with these limits, in the same order.
    pub async fn reports<S: Subject>(&self, all: &[(S, TenantLimits)]) -> Result<Vec<Report>> {
        let only = match all {
            [one] => Some(&one.0),
            _ => None,
        };
        let ks = self.keyspace();
        crate::update!(self, t, {
            let clients = clients::<S>(t, "", false).await?;
            let now = t.read_version().await?;
            let view = t.tr.snapshot();
            let used = values(&view, ks, "a", only, Use::read).await?;
            let saved = values(&view, ks, "b", only, <[u8]>::to_vec).await?;
            let of = |(who, l): &(S, TenantLimits)| {
                let (clients, servers) = clients.get(who).copied().unwrap_or_default();
                let b = saved.get(who).map(|b| &b[..]);
                Report {
                    used: used.get(who).copied().unwrap_or_default(),
                    saved: match l.units {
                        0 => 0,
                        _ => Savings::read(b, l, now).saved / 1000,
                    },
                    clients,
                    servers,
                }
            };
            Ok(all.iter().map(of).collect())
        })
    }

    /// Returns what was used in each hour, by one or all, also by those who are gone.
    pub async fn hours<S: Subject>(&self, only: Option<&S>) -> Result<Vec<Hour<S>>> {
        let ks = self.keyspace();
        let prefix = part::<S>(ks, "u").len();
        let mut r = KeyRange::below(&match only {
            Some(s) if !S::BY_HOUR => of(ks, "u", s),
            _ => part::<S>(ks, "u"),
        });
        let o = RangeOptions {
            limit: HOURS_AT_ONCE,
            ..RangeOptions::all()
        };
        let mut out = vec![];
        loop {
            let rows = crate::update!(self, t, {
                let rows = t.tr.snapshot().get_range(&r.begin, &r.end, o);
                Ok(rows.collect().await?)
            })?;
            let (mut n, mut last) = (0, vec![]);
            for kv in rows.iter() {
                n += 1;
                if n == HOURS_AT_ONCE {
                    last = joined(kv.key, &[0]);
                }
                if let Some((who, hour)) = read_hour::<S>(&kv.key[prefix..])
                    && only.is_none_or(|o| *o == who)
                {
                    let used = Use::read(kv.value);
                    out.push(Hour { who, hour, used });
                }
            }
            if out.len() > MOST_HOURS {
                return Err(Failure::Stored(crate::Error::Memory));
            }
            if last.is_empty() {
                return Ok(out);
            }
            r.begin = last;
        }
    }
}

/// Removes what somebody who is dropped has saved, so that a new one of the same name starts like
/// any other.
pub(crate) fn forget_savings<S: Subject>(t: &mut Txn, who: &S) {
    let key = of(t.database().keyspace(), "b", who);
    t.writes().clear(&key);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(units: i64) -> TenantLimits {
        TenantLimits {
            units,
            burst_seconds: 10,
            ..TenantLimits::default()
        }
    }

    #[test]
    fn savings_grow_up_to_a_limit() {
        let l = limits(100);
        let new = Savings::read(None, &l, 7);
        assert_eq!((new.saved, new.burst), (1_000_000, 400_000));
        let b = bytes(&[0, 0, 0]);
        let s = Savings::read(Some(&b), &l, SECOND / 2);
        assert_eq!((s.saved, s.burst), (50_000, 200_000));
        let s = Savings::read(Some(&b), &l, 60 * SECOND);
        assert_eq!((s.saved, s.burst), (1_000_000, 400_000));
    }

    #[test]
    fn what_was_used_before_a_limit_is_free() {
        let m = Meter::default();
        let one = Use {
            commits: 1,
            statements: 1,
            ..Use::default()
        };
        (0..50).for_each(|_| m.add(&one));
        m.set_limits(&limits(8));
        assert!(m.refuses()); // it has none yet
        let want = m.wants(Instant::now());
        assert_eq!(want, 4000);
        m.get(want, want);
        assert!(!m.refuses());
        (0..4).for_each(|_| m.add(&one));
        assert!(m.refuses() && m.is_spent());
    }

    #[test]
    fn clients_are_counted() {
        let m = Arc::new(Meter::default());
        m.set_limits(&TenantLimits {
            connections: 2,
            ..TenantLimits::default()
        });
        let (a, b) = (m.connect(1).unwrap(), m.connect(1).unwrap());
        assert_eq!(m.connect(1).unwrap_err(), 2);
        drop(a);
        assert_eq!(m.clients(), 1);
        let _c = m.connect(1).unwrap();
        m.others.store(1, Relaxed);
        drop(b);
        assert_eq!(m.connect(1).unwrap_err(), 2);

        let free = Arc::new(Meter::default());
        free.others.store(5, Relaxed);
        let _a = free.connect(1).unwrap();
        assert_eq!(free.connect(1).unwrap_err(), 1);
        assert!(free.connect(0).is_ok());
    }

    #[test]
    fn numbers_are_added_side_by_side() {
        let u = Use::of([1, 2, 3, 4, 5, 6, u64::MAX >> 1]);
        assert_eq!(Use::read(&u.bytes()), u);
        assert_eq!(Use::read(b"short"), Use::default());
    }
}
