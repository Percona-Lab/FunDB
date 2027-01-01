use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    ops::Bound,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{
            AtomicBool, AtomicU32, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    time::{Duration, Instant},
};

use smallvec::SmallVec;

use crate::{
    Database, Transaction,
    error::{Error, Result},
    layers::MERGED_BYTES,
    lock, moved_end,
    range::{Mode, RangeOptions, Source, Tray},
    set_after,
    transaction::{Boxed, Direct, Inner, Manner, Read, Reply},
    value::{Batch, Builder, Value, from_old_value},
};

/// How many versions FoundationDB keeps, and so how much later than its read version a transaction can
/// commit.
pub const PAST_LIFETIME: i64 = 5_000_000;
/// For how long a transaction is certain not to be too old.
pub const FRESHNESS: Duration = Duration::from_millis(3500);

const STAMP_LENGTH: usize = 10;

/// Says how many versions a part of the history has: 2^26 are about a minute. Only tests change it, before
/// anything else happens.
pub static PAST_BITS: AtomicU32 = AtomicU32::new(26);
/// Is for how many milliseconds a stage is used. Only tests change it.
#[doc(hidden)]
pub static STAGE_MILLIS: AtomicU64 = AtomicU64::new(FRESHNESS.as_millis() as u64);
/// Has transactions read by means of the history at once, for tests.
pub static EARLY_PAST: AtomicBool = AtomicBool::new(false);

fn early() -> bool {
    EARLY_PAST.load(Relaxed)
}

/// Returns the part of the history for a transaction that reads a version.
pub fn past_part(version: i64) -> i64 {
    version >> PAST_BITS.load(Relaxed)
}

/// Returns the first version of a part.
pub fn past_begin(part: i64) -> i64 {
    part << PAST_BITS.load(Relaxed)
}

/// Appends a key such that others can follow it, in the same order as without.
fn escape(to: &mut Vec<u8>, key: &[u8]) {
    for (i, part) in key.split(|b| *b == 0).enumerate() {
        if i > 0 {
            to.extend_from_slice(&[0, 0xff]);
        }
        to.extend_from_slice(part);
    }
}

fn escaped(prefix: &[u8], key: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(prefix.len() + key.len() + 24);
    k.extend_from_slice(prefix);
    escape(&mut k, key);
    k
}

/// Returns where a commit has the old value of a key, for [`Transaction::set_past`].
pub fn past_key(prefix: &[u8], suffix: &[u8]) -> Vec<u8> {
    let mut k = past_key_at(prefix, suffix, &[0; STAMP_LENGTH]);
    let at = (k.len() - STAMP_LENGTH) as u32;
    k.extend_from_slice(&at.to_le_bytes());
    k
}

/// Is where a commit with a versionstamp has it, for an ordinary write.
pub fn past_key_at(prefix: &[u8], suffix: &[u8], stamp: &[u8; STAMP_LENGTH]) -> Vec<u8> {
    let mut k = escaped(prefix, suffix);
    k.push(0);
    k.extend_from_slice(stamp);
    k
}

/// Is the reverse of both.
pub fn parse_past(k: &[u8]) -> (Vec<u8>, i64) {
    let mut suffix = Vec::with_capacity(k.len());
    let version = unescape(k, &mut suffix);
    (suffix, version)
}

/// Appends the key of an entry and returns its version.
fn unescape(mut k: &[u8], to: &mut Vec<u8>) -> i64 {
    while let Some(i) = k.iter().position(|b| *b == 0) {
        to.extend_from_slice(&k[..i]);
        k = &k[i + 1..];
        if k.first() != Some(&0xff) {
            return k.first_chunk().map_or(0, |v| i64::from_be_bytes(*v));
        }
        to.push(0);
        k = &k[1..];
    }
    to.extend_from_slice(k);
    0
}

/// Returns where a part of the history has the entries of a range of keys.
pub fn past_range(prefix: &[u8], begin: &[u8], end: &[u8]) -> (Vec<u8>, Vec<u8>) {
    (escaped(prefix, begin), escaped(prefix, end))
}

/// Returns where a part of the history has the entries of a key after a version.
fn entries(prefix: &[u8], suffix: &[u8], version: i64) -> (Vec<u8>, Vec<u8>) {
    let mut begin = escaped(prefix, suffix);
    begin.push(0);
    let mut end = begin.clone();
    begin.extend_from_slice(&(version + 1).to_be_bytes());
    end.push(0xff);
    (begin, end)
}

/// Where the history is, and what it has.
pub trait History: Send + Sync {
    /// The prefix of the keys.
    fn base(&self) -> &[u8];
    /// Tells whether the history has a key. Others are read as they are now, unless it returns an error.
    fn covers(&self, suffix: &[u8]) -> Result<bool>;
    /// Returns the prefix of a part of the history.
    fn part(&self, part: i64) -> Vec<u8>;
    /// Tells whether `t` has what is needed for a version, and returns a function that does so for one key.
    fn check<'a>(
        &'a self,
        t: &'a Transaction,
        version: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Has>> + Send + 'a>>;
    /// Is called when the transaction ends.
    fn closed(&self) {}
}

/// Fails unless there is what is needed for a key without its prefix.
pub type Has = Box<dyn Fn(&[u8]) -> Result<()> + Send + Sync>;

/// Lets a transaction read its version for longer than the five seconds for which FoundationDB has it. It
/// needs a history, to which every commit adds the values that it replaces, at [`past_key`]: the value of
/// a key as of version v is that of the first entry after v, or the present one if there is none.
///
/// The history is divided by time, so that old parts can go at once.
pub struct Past {
    history: Box<dyn History>,
    handle: Database, // for more transactions
    of: OnceLock<Weak<Inner>>,
    version: OnceLock<i64>,
    begun: OnceLock<Instant>,
    alone: AtomicBool,            // see detach
    next: tokio::sync::Mutex<()>, // held by who begins a stage
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    stage: Option<Arc<Stage>>,
    /// The one before, from which somebody may still read.
    older: Option<Arc<Stage>>,
    steps: i32, // how many there have been
    writes: Writes,
    over: bool,
}

/// A transaction that reads for one of the past.
pub(crate) struct Stage {
    t: Transaction,
    last: i64, // part of the history
    has: Has,
    begun: Instant,
    step: i32, // 1 for the first one
}

/// What a transaction has written, for reading it again.
#[derive(Default)]
pub struct Writes {
    map: BTreeMap<Arc<[u8]>, Write>,
    bytes: usize,
    count: u64,
}

struct Write {
    value: Option<Arc<[u8]>>, // none: removed
    born: u64,                // how many keys there were before
}

impl Writes {
    pub fn insert(&mut self, key: Arc<[u8]>, value: Option<Arc<[u8]>>) {
        let size = value.as_ref().map_or(0, |v| v.len());
        if let Some(w) = self.map.get_mut(&key) {
            self.bytes = self.bytes + size - w.value.as_ref().map_or(0, |v| v.len());
            w.value = value;
            return;
        }
        self.bytes += key.len() + size;
        self.map.insert(
            key,
            Write {
                value,
                born: self.count,
            },
        );
        self.count += 1;
    }

    /// Returns what was written to a key. `Some(None)` tells that it was removed.
    pub fn get(&self, key: &[u8]) -> Option<Option<&Arc<[u8]>>> {
        self.map.get(key).map(|w| w.value.as_ref())
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&Arc<[u8]>, Option<&Arc<[u8]>>)> {
        self.map.iter().map(|(k, w)| (k, w.value.as_ref()))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Returns how many bytes the keys and values have.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Returns the first key of a range, or the last one, among those from before the count was `born`.
    fn first(&self, begin: &[u8], end: &[u8], reverse: bool, born: u64) -> Option<Arc<[u8]>> {
        if begin >= end {
            return None;
        }
        let mut range = self
            .map
            .range::<[u8], _>((Bound::Included(begin), Bound::Excluded(end)));
        let old = |x: &(&Arc<[u8]>, &Write)| x.1.born < born;
        let found = if reverse {
            range.rfind(old)
        } else {
            range.find(old)
        };
        found.map(|(k, _)| k.clone())
    }
}

impl fmt::Debug for Writes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} writes of {} bytes", self.len(), self.bytes)
    }
}

impl Past {
    /// `handle` is where the stages begin, which may have another [`Meter`](crate::Meter).
    pub fn new(history: impl History + 'static, handle: &Database) -> Past {
        Past {
            history: Box::new(history),
            handle: handle.clone(),
            of: OnceLock::new(),
            version: OnceLock::new(),
            begun: OnceLock::new(),
            alone: AtomicBool::new(false),
            next: tokio::sync::Mutex::new(()),
            state: Mutex::default(),
        }
    }

    pub(crate) fn begin(&self, t: &Arc<Inner>) {
        _ = self.of.set(Arc::downgrade(t));
        _ = self.begun.set(Instant::now());
    }

    /// Returns the version of the transaction if somebody has needed it.
    pub(crate) fn known(&self) -> Option<i64> {
        self.version.get().copied()
    }

    /// Returns the version of the transaction. It is asked for only when somebody needs it, because that
    /// takes longer than all else that short transactions do for being kept. The transaction still knows
    /// it when it has become too old.
    pub async fn version(&self) -> Result<i64> {
        if let Some(v) = self.known() {
            return Ok(v);
        }
        // Without a transaction there is nobody who could need it.
        let t = self.of.get().and_then(Weak::upgrade).ok_or(Error::ENDED)?;
        let v = t.read_version().await?;
        Ok(*self.version.get_or_init(|| v))
    }

    pub(crate) fn detached(&self) -> bool {
        self.alone.load(Acquire)
    }

    pub(crate) fn detach(&self) {
        self.alone.store(true, Release);
    }

    /// Returns what the transaction has written to a key.
    fn own(&self, key: &[u8]) -> Option<Option<Value>> {
        lock(&self.state)
            .writes
            .get(key)
            .map(|v| v.cloned().map(Value::from))
    }

    pub(crate) fn take(&self, writes: Writes) -> Result<(), Writes> {
        let mut s = lock(&self.state);
        if !s.writes.is_empty() {
            return Err(writes);
        }
        s.writes = writes;
        Ok(())
    }

    /// Keeps a write of the transaction, to see it later.
    pub(crate) fn note(&self, key: Arc<[u8]>, value: Option<Arc<[u8]>>) {
        lock(&self.state).writes.insert(key, value);
    }

    pub(crate) fn end(&self) {
        let mut s = lock(&self.state);
        let over = std::mem::replace(&mut s.over, true);
        let stages = [s.stage.take(), s.older.take()];
        drop(s);
        for s in stages.iter().flatten() {
            s.t.cancel();
        }
        if !over {
            self.history.closed();
        }
    }

    /// Tells whether the transaction has become one of the past.
    pub(crate) fn turned(&self) -> bool {
        early() || self.detached() || lock(&self.state).stage.is_some()
    }

    /// Returns a stage that is not too old if there is one. `bad` is one that was.
    fn current(&self, bad: Option<&Arc<Stage>>) -> Result<Option<Arc<Stage>>> {
        let s = lock(&self.state);
        if s.over {
            return Err(Error::ENDED);
        }
        let life = Duration::from_millis(STAGE_MILLIS.load(Relaxed));
        let good =
            |s: &&Arc<Stage>| bad.is_none_or(|b| !Arc::ptr_eq(b, s)) && s.begun.elapsed() < life;
        Ok(s.stage.as_ref().filter(good).cloned())
    }

    /// Returns a stage that is not too old, a new one if need be.
    pub(crate) async fn now(&self, bad: Option<&Arc<Stage>>) -> Result<Arc<Stage>> {
        if let Some(s) = self.current(bad)? {
            return Ok(s);
        }
        let _next = self.next.lock().await;
        if let Some(s) = self.current(bad)? {
            return Ok(s);
        }
        let from = self.version().await?;
        let mut tries = 0;
        let (t, last, has, begun) = loop {
            match self.try_stage(from).await {
                Ok(s) => break s,
                Err(e) if e.gone() && tries < 3 => tries += 1,
                Err(e) => return Err(e),
            }
        };
        let mut s = lock(&self.state);
        if s.over {
            return Err(Error::ENDED);
        }
        s.steps += 1;
        let new = Arc::new(Stage {
            t,
            last,
            has,
            begun,
            step: s.steps,
        });
        let before = s.stage.replace(new.clone());
        let older = std::mem::replace(&mut s.older, before);
        drop(s);
        if let Some(o) = older {
            o.t.cancel();
        }
        Ok(new)
    }

    async fn try_stage(&self, from: i64) -> Result<(Transaction, i64, Has, Instant)> {
        let t = self.handle.begin()?;
        t.0.note_version(None); // it is known below
        let begun = Instant::now();
        let v = t.0.read_version().await?;
        t.0.note_version(Some(v));
        let has = self.history.check(&t, from).await?;
        Ok((t, past_part(v), has, begun))
    }

    /// Returns the version as of which to read, which is known once there is a stage.
    fn from(&self) -> i64 {
        self.known().unwrap_or_default()
    }

    /// Returns the first part of the history that can have an entry after the version.
    fn first(&self) -> i64 {
        past_part(self.from() - PAST_LIFETIME)
    }

    fn covered<'a>(&self, key: &'a [u8]) -> Result<Option<&'a [u8]>> {
        match key.strip_prefix(self.history.base()) {
            Some(s) if self.history.covers(s)? => Ok(Some(s)),
            _ => Ok(None),
        }
    }

    /// Asks a stage for a value of the past.
    fn ask(&self, stage: Arc<Stage>, key: &[u8], how: Manner) -> Result<Asked> {
        let how = how.max(Manner::Loose);
        let mut history = SmallVec::new();
        if let Some(suffix) = self.covered(key)? {
            (stage.has)(suffix)?;
            for n in self.first()..=stage.last {
                let (begin, end) = entries(&self.history.part(n), suffix, self.from());
                let o = RangeOptions {
                    limit: 1,
                    mode: Mode::Exact,
                    reverse: false,
                };
                history.push(stage.t.0.request(&begin, &end, &o, how, 1));
            }
        }
        Ok(Asked {
            base: stage.t.0.read(key, how),
            history,
            stage,
        })
    }

    async fn ask_later(&self, key: &[u8], how: Manner, bad: Option<&Arc<Stage>>) -> Result<Asked> {
        let stage = self.now(bad).await?;
        self.ask(stage, key, how)
    }
}

/// A value of the past that is on its way.
struct Asked {
    stage: Arc<Stage>,
    history: SmallVec<[Read<Batch>; 2]>,
    base: Read<Option<Value>>,
}

impl Asked {
    async fn get(self) -> Result<Option<Value>> {
        for h in self.history {
            if let Some(r) = h.await?.get(0) {
                return Ok(from_old_value(r.value).map(|v| v.to_vec().into()));
            }
        }
        self.base.await
    }
}

/// A read for a transaction that keeps its version.
pub(crate) struct Ask {
    past: Arc<Past>,
    t: Arc<Inner>,
    key: SmallVec<[u8; 64]>,
    how: Manner,
    first: First,
}

enum First {
    /// The transaction itself was asked.
    Direct(Read<Option<Value>>),
    Own(Option<Value>),
    Stage(Result<Asked>),
    /// There has to be a new stage.
    Nothing,
}

/// Starts to read a key. The answer comes from FoundationDB's memory of the version, if it is not too late
/// for that.
pub(crate) fn ask(p: &Arc<Past>, t: &Arc<Inner>, key: &[u8], how: Manner) -> Ask {
    let first = if !p.turned() {
        First::Direct(t.read(key, how))
    } else if let Some(v) = p.own(key) {
        First::Own(v)
    } else if !early() && p.detached() && p.begun.get().is_some_and(|b| b.elapsed() < FRESHNESS) {
        First::Direct(t.read(key, Manner::Once))
    } else {
        match p.current(None) {
            Ok(None) => First::Nothing,
            Ok(Some(s)) => First::Stage(p.ask(s, key, how)),
            Err(e) => First::Stage(Err(e)),
        }
    };
    Ask {
        past: p.clone(),
        t: t.clone(),
        key: key.into(),
        how,
        first,
    }
}

pub(crate) fn get(p: &Arc<Past>, t: &Arc<Inner>, key: &[u8], how: Manner) -> Reply<Option<Value>> {
    let a = ask(p, t, key, how);
    match a.first {
        First::Direct(r) => Reply::direct(
            r,
            Direct {
                t: a.t,
                past: a.past,
                key: a.key,
                how,
            },
            late,
        ),
        First::Own(v) => Reply::ready(Ok(v)),
        First::Stage(Err(e)) => Reply::ready(Err(e)),
        _ => Reply::boxed(async move { Ok(a.wait(0).await?.0) }),
    }
}

/// Reads a key for which it was too late.
fn late(d: Direct) -> Boxed<Option<Value>> {
    let first = d.past.own(&d.key).map_or(First::Nothing, First::Own);
    let a = Ask {
        past: d.past,
        t: d.t,
        key: d.key,
        how: d.how,
        first,
    };
    Box::pin(async move { Ok(a.wait(0).await?.0) })
}

impl Ask {
    /// Waits for an answer of at least a stage, and tells which one has answered. 0 is the transaction
    /// itself.
    pub(crate) async fn wait(self, least: i32) -> Result<(Option<Value>, i32)> {
        let Ask {
            past: p,
            t: _t,
            key,
            how,
            first,
        } = self;
        let mut old = match first {
            First::Own(v) => return Ok((v, least)),
            First::Direct(r) => {
                let r = r.await;
                match r {
                    Err(e) if e.gone() || e.passed() && p.detached() => {}
                    Ok(_) if least > 0 => {}
                    r => return r.map(|v| (v, 0)),
                }
                if let Some(v) = p.own(&key) {
                    return Ok((v, least));
                }
                p.ask_later(&key, how, None).await?
            }
            First::Stage(r) => r?,
            First::Nothing => p.ask_later(&key, how, None).await?,
        };
        loop {
            if old.stage.step < least {
                old = p.ask_later(&key, how, None).await?; // there is a later one
                continue;
            }
            let stage = old.stage.clone();
            match old.get().await {
                Err(e) if e.passed() => old = p.ask_later(&key, how, Some(&stage)).await?,
                r => return r.map(|v| (v, stage.step)),
            }
        }
    }
}

/// What a stage has of a range: the present keys, or those of a part of the history.
struct PastSource {
    source: Source,
    history: bool,
    state: Head,
    key: Vec<u8>,   // the next one, for a history
    value: Vec<u8>, // as stored, likewise
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    /// The key was used, or there has not been one yet.
    Stale,
    /// There was no entry of the next key so far.
    Looking,
    /// There was one, and others may follow.
    Partly,
    Found,
    End,
}

impl PastSource {
    fn head(&self) -> Option<&[u8]> {
        match (self.state, self.history) {
            (Head::Found, true) => Some(&self.key),
            (Head::Found, false) => self.source.tray.head().map(|r| r.key),
            _ => None,
        }
    }

    fn value(&self) -> &[u8] {
        if self.history {
            &self.value
        } else {
            self.source.tray.head().map_or(&[], |r| r.value)
        }
    }

    /// Marks the key as used.
    fn used(&mut self) {
        self.state = Head::Stale;
        if !self.history {
            self.source.tray.at += 1;
        }
    }

    fn waits(&self) -> bool {
        self.state == Head::Stale && self.source.waits()
    }

    /// Moves to the next key. In the history, that is one with an entry after the version, of which the
    /// first counts. If it is dropped, it can be called again.
    async fn step(
        &mut self,
        t: &Arc<Inner>,
        o: &RangeOptions,
        ahead: bool,
        base: &[u8],
        from: i64,
    ) -> Result<()> {
        if self.state == Head::Stale {
            self.state = Head::Looking;
        }
        let mut entry = Vec::new();
        while matches!(self.state, Head::Looking | Head::Partly) {
            let more = self.source.fill(t, o, ahead).await?;
            if !self.history {
                self.state = if more { Head::Found } else { Head::End };
                return Ok(());
            }
            let found = self.state == Head::Partly;
            let Some(r) = self.source.tray.head() else {
                self.state = if found { Head::Found } else { Head::End };
                return Ok(());
            };
            entry.clear();
            entry.extend_from_slice(base);
            let version = unescape(&r.key[self.source.prefix..], &mut entry);
            if found && entry != self.key {
                self.state = Head::Found;
                return Ok(());
            }
            if version > from && (!found || o.reverse) {
                self.state = Head::Partly;
                std::mem::swap(&mut self.key, &mut entry);
                self.value.clear();
                self.value.extend_from_slice(r.value);
            }
            self.source.tray.at += 1;
        }
        Ok(())
    }
}

/// Reads a range of the past.
pub(crate) struct PastMerge {
    t: Arc<Inner>, // whose past it is
    p: Arc<Past>,
    how: Manner,
    stage: Option<Arc<Stage>>,
    /// The stage is over, and there has to be another one.
    over: bool,
    begin: Vec<u8>, // of what is left
    end: Vec<u8>,
    covered: bool,
    o: RangeOptions,
    left: usize,
    sources: Vec<PastSource>,       // the present keys are the first one
    born: u64,                      // only earlier writes count
    own: Option<Option<Arc<[u8]>>>, // the next one of the transaction itself, if known
    out: Builder,
    pub(crate) tray: Tray,
    /// Which stage the tray is from, or has found the end.
    pub(crate) step: i32,
    failed: Option<Error>,
}

impl PastMerge {
    pub(crate) fn new(
        t: &Arc<Inner>,
        p: Arc<Past>,
        begin: Vec<u8>,
        end: Vec<u8>,
        o: RangeOptions,
        how: Manner,
    ) -> PastMerge {
        let (covered, failed) = match p.covered(&begin) {
            Ok(c) => (c.is_some(), None),
            Err(e) => (false, Some(e)),
        };
        let born = lock(&p.state).writes.count;
        let mut m = PastMerge {
            t: t.clone(),
            how: how.max(Manner::Loose),
            stage: None,
            over: false,
            begin,
            end,
            covered,
            o: RangeOptions {
                limit: 0,
                mode: if o.limit == 0 {
                    Mode::WantAll
                } else {
                    Mode::Iterator
                },
                reverse: o.reverse,
            },
            left: if o.limit == 0 { usize::MAX } else { o.limit },
            sources: Vec::new(),
            born,
            own: None,
            out: Builder::default(),
            tray: Tray::default(),
            step: 0,
            failed,
            p,
        };
        if m.failed.is_none() {
            match m.p.current(None) {
                Ok(Some(s)) => m.failed = m.start(s).err(),
                Ok(None) => {} // `fill` starts
                Err(e) => m.failed = Some(e),
            }
        }
        m
    }

    /// Asks a stage for what is left.
    fn start(&mut self, stage: Arc<Stage>) -> Result<()> {
        let t = &stage.t.0;
        let source = |source, history| PastSource {
            source,
            history,
            state: Head::Stale,
            key: Vec::new(),
            value: Vec::new(),
        };
        self.sources.clear();
        self.sources.push(source(
            Source::new(
                t,
                0,
                self.begin.clone(),
                self.end.clone(),
                &self.o,
                self.how,
            ),
            false,
        ));
        if self.covered {
            let base = self.p.history.base();
            let from = self.begin.get(base.len()..).unwrap_or_default();
            (stage.has)(from)?;
            for i in self.p.first()..=stage.last {
                let prefix = self.p.history.part(i);
                let (begin, end) = (
                    escaped(&prefix, from),
                    moved_end(&self.end, base, &prefix, escape),
                );
                self.sources.push(source(
                    Source::new(t, prefix.len(), begin, end, &self.o, self.how),
                    true,
                ));
            }
        }
        self.stage = Some(stage);
        self.over = false;
        Ok(())
    }

    /// Adds the next row, or returns false at the end.
    async fn row(&mut self) -> Result<bool> {
        let (stage, t) = match &self.stage {
            Some(s) if !self.over => (s, s.t.0.clone()),
            bad => {
                let s = self.p.now(bad.as_ref()).await?;
                self.start(s)?;
                return Ok(true);
            }
        };
        let (base, from) = (self.p.history.base(), self.p.from());
        for s in &mut self.sources {
            if let Err(e) = s
                .step(&t, &self.o, self.left == usize::MAX, base, from)
                .await
            {
                if !e.passed() {
                    return Err(e);
                }
                self.over = true;
                return Ok(true);
            }
        }
        self.step = stage.step;
        let reverse = self.o.reverse;
        if self.own.is_none() {
            self.own = Some(lock(&self.p.state).writes.first(
                &self.begin,
                &self.end,
                reverse,
                self.born,
            ));
        }
        let own = self.own.as_ref().and_then(Option::as_deref);
        let heads = self.sources.iter().filter_map(PastSource::head).chain(own);
        let Some(key) = (if reverse { heads.max() } else { heads.min() }) else {
            return Ok(false);
        };
        let written;
        let value = if own == Some(key) {
            written = lock(&self.p.state).writes.get(key).flatten().cloned();
            written.as_deref()
        } else if let Some(s) = self.sources[1..].iter().find(|s| s.head() == Some(key)) {
            from_old_value(s.value()) // the oldest entry counts
        } else {
            Some(self.sources[0].value())
        };
        if let Some(v) = value {
            self.out.push(key, &[], v);
            self.left -= 1;
        }
        // To go on from here, if the stage ends.
        let key = key.to_vec();
        if own == Some(&key[..]) {
            self.own = None;
        }
        for s in &mut self.sources {
            if s.head() == Some(&key) {
                s.used();
            }
        }
        if reverse {
            self.end = key;
        } else {
            set_after(&mut self.begin, &key);
        }
        Ok(true)
    }

    /// Gets rows into the tray, or returns false at the end. If it is dropped, it can be called again.
    pub(crate) async fn fill(&mut self) -> Result<bool> {
        if self.tray.has() {
            return Ok(true);
        }
        self.tray = Tray::default();
        while self.failed.is_none() && self.left > 0 {
            // All rows of a tray are from the same stage.
            let waits = || self.over || self.sources.iter().any(PastSource::waits);
            if !self.out.is_empty() && (self.out.size() >= MERGED_BYTES || waits()) {
                break;
            }
            match self.row().await {
                Ok(true) => {}
                Ok(false) => self.left = 0,
                Err(e) => self.failed = Some(e),
            }
        }
        if self.out.is_empty() {
            return self.failed.clone().map_or(Ok(false), Err);
        }
        let b = self
            .out
            .finish(|n| self.t.charge(n))
            .inspect_err(|e| self.failed = Some(e.clone()))?;
        self.tray.put(b);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let all: [&[u8]; 9] = [
            b"", b"\0", b"\0\0", b"\0\x01", b"\0\xff", b"a", b"a\0", b"a\0b", b"b",
        ];
        for (i, k) in all.iter().enumerate() {
            let mut stamped = past_key(b"p", k);
            let at = stamped.split_off(stamped.len() - 4);
            assert_eq!(
                u32::from_le_bytes(at.try_into().unwrap()) as usize,
                stamped.len() - 10
            );
            let stamp = [0, 0, 0, 0, 0, 0, 1, 2, 9, 9];
            let k1 = past_key_at(b"p", k, &stamp);
            assert_eq!(parse_past(&k1[1..]), (k.to_vec(), 258));
            assert_eq!(parse_past(&stamped[1..]), (k.to_vec(), 0));
            let (begin, end) = entries(b"p", k, 257);
            assert!(begin <= k1 && k1 < end);
            assert!(entries(b"p", k, 258).0 > k1);
            for other in &all[i + 1..] {
                let k2 = past_key_at(b"p", other, &[0; 10]);
                assert!(k1 < k2 && k2 >= end, "{k:?} {other:?}");
                let (begin, end) = past_range(b"p", k, other);
                assert!(begin <= k1 && k1 < end && k2 >= end);
            }
        }
    }

    #[test]
    fn writes() {
        let mut w = Writes::default();
        let put = |w: &mut Writes, k: &str, v: Option<&str>| {
            w.insert(k.as_bytes().into(), v.map(|v| v.as_bytes().into()))
        };
        put(&mut w, "b", Some("1"));
        put(&mut w, "d", Some("22"));
        let born = w.count;
        put(&mut w, "a", Some("3"));
        put(&mut w, "c", None);
        put(&mut w, "d", None);
        assert_eq!((w.len(), w.bytes()), (4, 6));
        assert_eq!(w.first(b"a", b"z", false, born).as_deref(), Some(&b"b"[..]));
        assert_eq!(w.first(b"a", b"z", true, born).as_deref(), Some(&b"d"[..]));
        assert_eq!(w.first(b"c", b"d", false, born), None);
        assert_eq!(w.first(b"z", b"a", false, born), None);
        assert_eq!(w.get(b"d"), Some(None));
        assert_eq!(w.get(b"x"), None);
    }
}
