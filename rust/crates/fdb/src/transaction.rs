use std::{
    fmt,
    future::Future,
    pin::Pin,
    ptr::NonNull,
    sync::{
        Arc, Mutex, PoisonError, RwLock, Weak,
        atomic::{
            AtomicBool, AtomicI64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    task::{Context, Poll, Waker, ready},
};

use crate::{
    Database,
    error::{Error, Result, check},
    ffi::{self, FdbFuture, FdbTransaction},
    join,
    layers::{self, Under},
    lock,
    meter::Charge,
    moved,
    over::{self, Over},
    past::{self, Past},
    range::{self, RangeOptions, Rows},
    value::{Batch, Take, Value},
    wait::RawFuture,
    waits::{Wait, waits_for},
};

/// About what the C library needs for an answer besides the data.
const ANSWER_SIZE: i64 = 1 << 10;

/// About what it needs for a write besides the key and the value.
const WRITE_SIZE: i64 = 1 << 7;

/// The C library has all answers that a transaction got in memory until the transaction ends, and
/// copies most of them on top of that. So large reads go to other transactions with the same version,
/// one after the other. This many bytes are read by each of them.
const MOST_HELD: i64 = 4 << 20;

/// How many bytes a transaction reads itself, from where it gets them faster if it reads them again.
pub static MOST_KEPT: AtomicI64 = AtomicI64::new(64 << 20);

/// A transaction. Its clones are the same one, which several tasks may use. It ends with `cancel`, also
/// after the commit, or when neither a clone nor a read is left.
#[derive(Clone)]
pub struct Transaction(pub(crate) Arc<Inner>);

/// A view for reads without conflicts with others who change what was read.
#[derive(Clone)]
pub struct Snapshot {
    t: Arc<Inner>,
    how: Manner,
}

/// How a transaction reads.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Manner {
    /// With conflicts.
    Strict,
    /// Without them.
    Loose,
    /// And without keeping what was read.
    Once,
}

pub(crate) struct Inner {
    db: Database,
    raw: RwLock<Option<Raw>>, // none after `end`
    ended: AtomicBool,
    /// Whether something was written.
    changed: AtomicBool,
    /// Bytes that the C library keeps, as far as the meter knows.
    kept: AtomicI64,
    /// It only reads for another one.
    lone: bool,
    /// Whether `view` has anything.
    special: AtomicBool,
    view: RwLock<View>,
    side: Mutex<Side>,
}

/// What a transaction sees besides its own keys.
#[derive(Clone, Default)]
pub(crate) struct View {
    pub(crate) under: Option<Arc<Under>>,
    /// None if the transaction ends after five seconds.
    pub(crate) past: Option<Arc<Past>>,
    pub(crate) over: Arc<[Arc<Over>]>,
}

/// The transactions that read for another one, see `reader`.
#[derive(Default)]
struct Side {
    /// The version is known, or will be before anything else is.
    versioned: bool,
    version: Option<i64>,
    asked: Option<RawFuture>, // for the version
    apart: Option<Arc<Inner>>,
    retired: Vec<Weak<Inner>>,
}

struct Raw(NonNull<FdbTransaction>);

// SAFETY: the C library allows the use of a transaction by any thread.
unsafe impl Send for Raw {}
// SAFETY: likewise.
unsafe impl Sync for Raw {}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: nobody else has it. Requests under way then fail with CANCELLED.
        unsafe { ffi::fdb_transaction_destroy(self.0.as_ptr()) }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.end();
        let view = self.view.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = view.past.take() {
            p.end();
        }
    }
}

impl Inner {
    fn new(db: &Database, lone: bool) -> Result<Arc<Inner>> {
        Ok(Arc::new(Inner {
            raw: RwLock::new(Some(Raw(db.create()?))),
            db: db.clone(),
            ended: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            kept: AtomicI64::new(0),
            lone,
            special: AtomicBool::new(false),
            view: RwLock::default(),
            side: Mutex::default(),
        }))
    }

    /// Calls f with the transaction of the C library unless it has ended.
    pub(crate) fn with<R>(&self, f: impl FnOnce(*mut FdbTransaction) -> R) -> Option<R> {
        let raw = self.raw.read().unwrap_or_else(PoisonError::into_inner);
        raw.as_ref().map(|t| f(t.0.as_ptr()))
    }

    /// Ends the transaction of the C library and releases its memory.
    fn end(&self) {
        self.ended.store(true, Release);
        let raw = self
            .raw
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(raw); // without the lock, as this can wake tasks
        self.release();
    }

    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Acquire)
    }

    fn keep(&self, n: i64) {
        self.kept.fetch_add(n, Relaxed);
        self.db.meter().keep(n);
    }

    fn release(&self) {
        let n = self.kept.swap(0, Relaxed);
        if n != 0 {
            self.db.meter().keep(-n);
        }
    }

    pub(crate) fn charge(&self, bytes: i64) -> Result<Charge> {
        Charge::new(self.db.meter(), bytes)
    }

    /// Tells whether there is room to read ahead.
    pub(crate) fn roomy(&self) -> bool {
        self.db.meter().roomy()
    }

    pub(crate) fn view(&self) -> View {
        if !self.special.load(Acquire) {
            return View::default();
        }
        self.view
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn change_view<R>(&self, f: impl FnOnce(&mut View) -> R) -> R {
        let mut v = self.view.write().unwrap_or_else(PoisonError::into_inner);
        let r = f(&mut v);
        self.special.store(
            v.under.is_some() || v.past.is_some() || !v.over.is_empty(),
            Release,
        );
        r
    }

    fn past(&self) -> Option<Arc<Past>> {
        if !self.special.load(Acquire) {
            return None;
        }
        self.view
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .past
            .clone()
    }

    pub(crate) fn detached(&self) -> bool {
        self.past().is_some_and(|p| p.detached())
    }

    /// Starts a request. `expected` is how many bytes the answer may have.
    fn ask<T: Take>(
        self: &Arc<Self>,
        expected: i64,
        start: impl FnOnce(*mut FdbTransaction) -> *mut FdbFuture,
    ) -> Read<T> {
        let charge = match self.charge(expected.max(ANSWER_SIZE)) {
            Ok(c) => c,
            Err(e) => return Read::failed(e),
        };
        // SAFETY: each function that is called here returns a new result.
        match self.with(|t| unsafe { RawFuture::new(start(t)) }).flatten() {
            Some(f) => Read(State::Waiting {
                f,
                charge,
                of: self.clone(),
                claimed: false,
            }),
            None => Read::failed(Error::ENDED),
        }
    }

    /// Returns the transaction to ask for a read, which has to follow. Another one needs the version, and
    /// as long as that is on its way, this one reads. `further` tells that a read continues one.
    fn reader(self: &Arc<Self>, how: Manner, further: bool) -> Result<Arc<Inner>> {
        if self.lone {
            return Ok(self.clone());
        }
        let detached = self.detached();
        let full = self.db.meter().full();
        if !detached {
            if how == Manner::Strict || self.changed.load(Acquire) || self.ended() {
                return match full {
                    Some(limit) => Err(Error::Memory(limit)),
                    None => Ok(self.clone()),
                };
            }
            if how == Manner::Loose
                && full.is_none()
                && self.kept.load(Relaxed) < MOST_KEPT.load(Relaxed)
            {
                return Ok(self.clone());
            }
        }
        let mut side = lock(&self.side);
        if !side.versioned
            && !further
            && how == Manner::Once
            && side.apart.is_none()
            && full.is_none()
        {
            return Ok(self.clone());
        }
        if let Some(a) = side.apart.take_if(|a| a.kept.load(Relaxed) >= MOST_HELD) {
            // It ends with the last of its reads.
            side.retired.retain(|r| r.strong_count() > 0);
            side.retired.push(Arc::downgrade(&a));
        }
        if let Some(a) = &side.apart {
            return Ok(a.clone());
        }
        let Some(version) = self.known_version(&mut side)? else {
            return Ok(self.clone());
        };
        let a = Inner::new(&self.db, true)?;
        a.option(ffi::TR_READ_YOUR_WRITES_DISABLE);
        a.set_read_version(version);
        side.apart = Some(a.clone());
        Ok(a)
    }

    /// Returns the version if it is known, and has it asked for otherwise.
    fn known_version(&self, side: &mut Side) -> Result<Option<i64>> {
        if side.version.is_some() {
            return Ok(side.version);
        }
        let f = match side.asked.take() {
            Some(f) => f,
            // SAFETY: the function returns a new result.
            None => match self
                .with(|t| unsafe { RawFuture::new(ffi::fdb_transaction_get_read_version(t)) })
                .flatten()
            {
                Some(f) => f,
                None => return Err(Error::ENDED),
            },
        };
        if !f.is_ready() {
            side.asked = Some(f);
            return Ok(None);
        }
        // If that fails, so does the read.
        side.version = i64::take(f, Charge::NONE).ok();
        Ok(side.version)
    }

    /// Tells the transaction its version, or that it gets to know it before anything else.
    pub(crate) fn note_version(&self, version: Option<i64>) {
        let mut side = lock(&self.side);
        side.versioned = true;
        side.version = version;
    }

    /// Ends the transactions that read for this one.
    fn drop_side(&self) {
        let side = std::mem::take(&mut *lock(&self.side));
        for t in side
            .apart
            .into_iter()
            .chain(side.retired.iter().filter_map(Weak::upgrade))
        {
            t.end();
        }
    }

    /// Returns the transaction to ask for what does not depend on it.
    fn helper(self: &Arc<Self>) -> Result<Arc<Inner>> {
        if self.detached() {
            self.reader(Manner::Once, false)
        } else {
            Ok(self.clone())
        }
    }

    pub(crate) fn read(self: &Arc<Self>, key: &[u8], how: Manner) -> Read<Option<Value>> {
        match self.reader(how, false) {
            // SAFETY: the transaction exists during the call, which copies the key.
            Ok(t) => t.ask(0, |t| unsafe {
                ffi::fdb_transaction_get(
                    t,
                    key.as_ptr(),
                    ffi::length(key),
                    (how != Manner::Strict).into(),
                )
            }),
            Err(e) => Read::failed(e),
        }
    }

    /// Asks for the keys from begin to end. `iteration` counts the requests of a read from 1, with which
    /// the answers of `Mode::Iterator` grow.
    pub(crate) fn request(
        self: &Arc<Self>,
        begin: &[u8],
        end: &[u8],
        o: &RangeOptions,
        how: Manner,
        iteration: i32,
    ) -> Read<Batch> {
        let t = match self.reader(how, iteration > 1) {
            Ok(t) => t,
            Err(e) => return Read::failed(e),
        };
        // Both ends are what the C library calls "first greater or equal".
        // SAFETY: the transaction exists during the call, which copies the keys.
        t.ask(o.expected(iteration), |t| unsafe {
            ffi::fdb_transaction_get_range(
                t,
                begin.as_ptr(),
                ffi::length(begin),
                0,
                1,
                end.as_ptr(),
                ffi::length(end),
                0,
                1,
                i32::try_from(o.limit).unwrap_or(i32::MAX),
                o.target(),
                o.mode as i32,
                iteration,
                (how != Manner::Strict).into(),
                o.reverse.into(),
            )
        })
    }

    pub(crate) fn get(self: &Arc<Self>, key: &[u8], how: Manner) -> Reply<Option<Value>> {
        if !self.special.load(Acquire) {
            return self.read(key, how).into();
        }
        let v = self.view();
        if let Some(u) = &v.under
            && let Some((suffix, sums)) = u.suffix(key)
        {
            return layers::get(self, u, suffix, sums, how);
        }
        if let Some((_, at)) = over::find(&v.over, key) {
            return over::get(self, &v, key, &at, how);
        }
        self.single(&v, key, how)
    }

    pub(crate) fn single(
        self: &Arc<Self>,
        v: &View,
        key: &[u8],
        how: Manner,
    ) -> Reply<Option<Value>> {
        match &v.past {
            Some(p) => past::get(p, self, key, how),
            None => self.read(key, how).into(),
        }
    }

    pub(crate) fn read_version(self: &Arc<Self>) -> Read<i64> {
        // SAFETY: the transaction exists during the call.
        self.ask(0, |t| unsafe { ffi::fdb_transaction_get_read_version(t) })
    }

    fn set_read_version(&self, version: i64) {
        self.note_version(Some(version));
        // SAFETY: the transaction exists during the call.
        self.with(|t| unsafe { ffi::fdb_transaction_set_read_version(t, version) });
    }

    fn option(&self, option: i32) {
        // SAFETY: the transaction exists during the call. Options without a value cannot fail.
        self.with(|t| unsafe { ffi::fdb_transaction_set_option(t, option, std::ptr::null(), 0) });
    }

    /// Writes something of n bytes.
    fn change(&self, n: usize, f: impl FnOnce(*mut FdbTransaction)) {
        self.changed.store(true, Release);
        if self.with(f).is_some() {
            self.keep(n as i64 + WRITE_SIZE);
        }
    }

    pub(crate) fn set(&self, key: &[u8], value: &[u8]) {
        // SAFETY: the transaction exists during the call, which copies both.
        self.change(key.len() + value.len(), |t| unsafe {
            ffi::fdb_transaction_set(
                t,
                key.as_ptr(),
                ffi::length(key),
                value.as_ptr(),
                ffi::length(value),
            );
        });
    }

    pub(crate) fn clear(&self, key: &[u8]) {
        // SAFETY: as in set.
        self.change(key.len(), |t| unsafe {
            ffi::fdb_transaction_clear(t, key.as_ptr(), ffi::length(key))
        });
    }

    fn clear_range(&self, begin: &[u8], end: &[u8]) {
        // SAFETY: as in set.
        self.change(begin.len() + end.len(), |t| unsafe {
            ffi::fdb_transaction_clear_range(
                t,
                begin.as_ptr(),
                ffi::length(begin),
                end.as_ptr(),
                ffi::length(end),
            );
        });
    }

    /// Does one write that is no conflict for those who have read the key. A value of `None` removes it.
    pub(crate) fn quietly(&self, key: &[u8], value: Option<&[u8]>, operation: Option<i32>) {
        let (k, kn) = (key.as_ptr(), ffi::length(key));
        // SAFETY: as in set.
        self.change(key.len() + value.map_or(0, <[u8]>::len), |t| unsafe {
            _ = ffi::fdb_transaction_set_option(
                t,
                ffi::TR_NEXT_WRITE_NO_WRITE_CONFLICT_RANGE,
                std::ptr::null(),
                0,
            );
            match (value, operation) {
                (Some(v), Some(o)) => {
                    ffi::fdb_transaction_atomic_op(t, k, kn, v.as_ptr(), ffi::length(v), o)
                }
                (Some(v), None) => ffi::fdb_transaction_set(t, k, kn, v.as_ptr(), ffi::length(v)),
                (None, _) => ffi::fdb_transaction_clear(t, k, kn),
            }
        });
    }

    fn atomic(&self, operation: i32, key: &[u8], value: &[u8]) {
        if let Some(u) = &self.view().under
            && let Some((_, sums)) = u.suffix(key)
        {
            assert!(
                sums && operation == ffi::MUTATION_ADD,
                "this atomic operation does not know about layers"
            );
        }
        // SAFETY: as in set.
        self.change(key.len() + value.len(), |t| unsafe {
            ffi::fdb_transaction_atomic_op(
                t,
                key.as_ptr(),
                ffi::length(key),
                value.as_ptr(),
                ffi::length(value),
                operation,
            );
        });
    }

    fn conflict(&self, kind: i32, begin: &[u8], end: &[u8]) -> Result<()> {
        // SAFETY: as in set.
        let err = self.with(|t| unsafe {
            ffi::fdb_transaction_add_conflict_range(
                t,
                begin.as_ptr(),
                ffi::length(begin),
                end.as_ptr(),
                ffi::length(end),
                kind,
            )
        });
        match err {
            None if self.detached() => Ok(()), // whoever commits it looks at that
            None => Err(Error::ENDED),
            Some(code) => {
                self.keep((begin.len() + end.len()) as i64);
                match check(code) {
                    Err(e) if e.gone() && self.past().is_some() => Ok(()), // it cannot commit any more
                    r => r,
                }
            }
        }
    }

    /// Keeps the marks of removed keys right, removes what counts instead of the present value, and
    /// notes the write for the time when the C library does not know it any more.
    fn before_write(
        &self,
        key: &[u8],
        value: impl FnOnce() -> (Arc<[u8]>, Option<Arc<[u8]>>),
        clears: bool,
    ) {
        if !self.special.load(Acquire) {
            return;
        }
        let v = self.view();
        if let Some(u) = &v.under {
            u.note(self, key, clears);
        }
        self.wipe(&v, key);
        if let Some(p) = &v.past {
            let (k, v) = value();
            p.note(k, v);
        }
    }

    /// Removes what counts instead of the present value of a key.
    fn wipe(&self, v: &View, key: &[u8]) {
        if let Some((_, at)) = over::find(&v.over, key) {
            self.clear(&at);
            if let Some(p) = &v.past {
                p.note(at.into(), None);
            }
        }
    }
}

/// A request whose answer may not be there yet.
pub(crate) struct Read<T>(State<T>);

enum State<T> {
    Waiting {
        f: RawFuture,
        charge: Charge,
        of: Arc<Inner>,
        claimed: bool,
    },
    Failed(Error, std::marker::PhantomData<fn() -> T>),
}

impl<T> Read<T> {
    fn failed(e: Error) -> Read<T> {
        Read(State::Failed(e, std::marker::PhantomData))
    }
}

impl<T: Take> Future for Read<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        match &mut self.0 {
            State::Failed(e, _) => return Poll::Ready(Err(e.clone())),
            State::Waiting { f, of, claimed, .. } => {
                // An answer that nobody has asked for before the end does not count, others do.
                if *claimed || !of.ended() {
                    *claimed = true;
                    if f.poll_ready(cx).is_pending() {
                        waits_for(Wait::Read);
                        return Poll::Pending;
                    }
                }
            }
        }
        // After that, the same request has nothing any more.
        let Read(State::Waiting {
            f,
            charge,
            of,
            claimed,
        }) = std::mem::replace(&mut *self, Read::failed(Error::ENDED))
        else {
            return Poll::Ready(Err(Error::ENDED));
        };
        if !claimed {
            return Poll::Ready(Err(Error::ENDED));
        }
        let r = T::take(f, charge);
        of.keep(r.as_ref().map_or(0, T::size) as i64 + ANSWER_SIZE);
        Poll::Ready(r)
    }
}

pub(crate) type Boxed<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

/// An answer that may not be there yet. The request is under way, and is cancelled when this is dropped.
///
/// There are two exceptions, in which it is made by the first `poll`: with layers or a past if
/// something has to be read first, see [`Transaction::settle`].
#[must_use = "the request is cancelled when this is dropped"]
pub struct Reply<T>(Kind<T>);

enum Kind<T> {
    Read(Read<T>),
    /// One that is answered in another way if the transaction is too old.
    Direct(Read<T>, Direct, fn(Direct) -> Boxed<T>),
    Ready(Option<Result<T>>),
    Boxed(Boxed<T>),
}

pub(crate) struct Direct {
    pub(crate) t: Arc<Inner>,
    pub(crate) past: Arc<Past>,
    pub(crate) key: smallvec::SmallVec<[u8; 64]>,
    pub(crate) how: Manner,
}

impl<T> From<Read<T>> for Reply<T> {
    fn from(r: Read<T>) -> Reply<T> {
        Reply(Kind::Read(r))
    }
}

impl<T> Reply<T> {
    pub(crate) fn ready(r: Result<T>) -> Reply<T> {
        Reply(Kind::Ready(Some(r)))
    }

    pub(crate) fn boxed(f: impl Future<Output = Result<T>> + Send + 'static) -> Reply<T> {
        Reply(Kind::Boxed(Box::pin(f)))
    }

    pub(crate) fn direct(r: Read<T>, d: Direct, late: fn(Direct) -> Boxed<T>) -> Reply<T> {
        Reply(Kind::Direct(r, d, late))
    }
}

// No part of it is pinned in place.
impl<T> Unpin for Reply<T> {}

impl<T: Take> Future for Reply<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        loop {
            match &mut self.0 {
                Kind::Read(r) => return Pin::new(r).poll(cx),
                Kind::Boxed(f) => return f.as_mut().poll(cx),
                Kind::Ready(r) => return Poll::Ready(r.take().unwrap_or(Err(Error::ENDED))),
                Kind::Direct(r, d, _) => {
                    let r = ready!(Pin::new(r).poll(cx));
                    match &r {
                        Err(e) if e.gone() || e.passed() && d.past.detached() => {}
                        _ => return Poll::Ready(r),
                    }
                }
            }
            if let Kind::Direct(_, d, late) = std::mem::replace(&mut self.0, Kind::Ready(None)) {
                self.0 = Kind::Boxed(late(d));
            }
        }
    }
}

/// Returns what f has if it is done.
pub(crate) fn now<F: Future + Unpin>(f: &mut F) -> Option<F::Output> {
    match Pin::new(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    }
}

impl Transaction {
    pub(crate) fn begin(db: &Database, lone: bool) -> Result<Transaction> {
        Inner::new(db, lone).map(Transaction)
    }

    pub fn database(&self) -> &Database {
        &self.0.db
    }

    /// Ends the transaction and releases its memory. Reads under way fail, and so do those that were
    /// finished but not looked at. It may be called again. Watches go on if it was committed.
    pub fn cancel(&self) {
        self.0.end();
        self.0.drop_side();
        if let Some(p) = self.0.past() {
            p.end();
        }
    }

    /// Returns about how many bytes the C library keeps for the transaction: what it has written, and
    /// read.
    pub fn kept(&self) -> i64 {
        self.0.kept.load(Relaxed)
    }

    /// Has the reads that follow start at once. With layers, and for a transaction of the past, something
    /// else may have to be read first. Without this, such a read waits for that when it is polled, so that
    /// several are not under way together unless they are polled together.
    pub async fn settle(&self) -> Result<()> {
        let v = self.0.view();
        if let Some(u) = &v.under {
            u.below().await?;
        }
        if let Some(p) = &v.past
            && p.turned()
        {
            p.now(None).await?;
        }
        Ok(())
    }

    /// Reads the value of a key.
    pub fn get(&self, key: &[u8]) -> Reply<Option<Value>> {
        self.0.get(key, Manner::Strict)
    }

    /// Reads the keys from begin up to but without end, with their values.
    pub fn get_range(&self, begin: &[u8], end: &[u8], o: RangeOptions) -> Rows {
        range::rows(&self.0, begin, end, o, Manner::Strict)
    }

    /// Returns a view for reads without conflicts.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            t: self.0.clone(),
            how: Manner::Loose,
        }
    }

    /// Returns the version that the transaction reads.
    pub fn read_version(&self) -> Reply<i64> {
        match self.0.past().and_then(|p| p.known()) {
            Some(v) => Reply::ready(Ok(v)),
            None => self.0.read_version().into(),
        }
    }

    /// Has it read a version that is known already.
    pub fn set_read_version(&self, version: i64) {
        self.0.set_read_version(version);
    }

    /// Makes the changes permanent. If the reply is dropped, nobody knows whether that has happened.
    pub fn commit(&self) -> Reply<()> {
        // SAFETY: the transaction exists during the call.
        self.0
            .ask(0, |t| unsafe { ffi::fdb_transaction_commit(t) })
            .into()
    }

    /// Returns the version of the changes after the commit.
    pub fn committed_version(&self) -> Result<i64> {
        let mut v = 0;
        // SAFETY: the transaction exists during the call.
        check(
            self.0
                .with(|t| unsafe { ffi::fdb_transaction_get_committed_version(t, &mut v) })
                .ok_or(Error::ENDED)?,
        )?;
        Ok(v)
    }

    /// Waits as long as FoundationDB advises and starts the transaction over. It fails with the error
    /// itself if that is not worth a retry.
    pub fn on_error(&self, e: &Error) -> Reply<()> {
        self.0.drop_side();
        let Some(code) = e.code() else {
            return Reply::ready(Err(e.clone()));
        };
        // SAFETY: the transaction exists during the call.
        let f: Read<()> = self
            .0
            .ask(0, |t| unsafe { ffi::fdb_transaction_on_error(t, code) });
        let t = self.0.clone();
        Reply::boxed(async move {
            f.await?;
            t.changed.store(false, Release);
            t.release();
            Ok(())
        })
    }

    /// Writes a key.
    pub fn set(&self, key: &[u8], value: &[u8]) {
        self.0
            .before_write(key, || (key.into(), Some(value.into())), false);
        self.0.set(key, value);
    }

    /// Writes a key, or removes it if value is `None`. It copies less than `set` for a transaction that
    /// keeps its version.
    pub fn put(&self, key: &Arc<[u8]>, value: Option<&Arc<[u8]>>) {
        self.0
            .before_write(key, || (key.clone(), value.cloned()), value.is_none());
        match value {
            Some(v) => self.0.set(key, v),
            None => self.0.clear(key),
        }
    }

    /// Removes a key.
    pub fn clear(&self, key: &[u8]) {
        self.0.before_write(key, || (key.into(), None), true);
        self.0.clear(key);
    }

    /// Removes all keys of a range. With layers it removes only the own ones, and what keeps its version
    /// does not notice, so it is for ranges that nobody reads any more.
    pub fn clear_range(&self, begin: &[u8], end: &[u8]) {
        if let Some(u) = &self.0.view().under
            && let Some((from, _)) = u.suffix(begin)
        {
            self.0.clear_range(
                &join(&u.layers.gone, from),
                &moved(end, &u.layers.own, &u.layers.gone),
            );
        }
        self.0.clear_range(begin, end);
    }

    /// Adds a little-endian number to the stored one.
    ///
    /// # Panics
    ///
    /// This and the other atomic operations panic for keys that layers cover, except for this one where
    /// the value is a sum.
    pub fn add(&self, key: &[u8], value: &[u8]) {
        self.0.atomic(ffi::MUTATION_ADD, key, value);
    }

    /// Stores the larger of two little-endian numbers.
    pub fn max(&self, key: &[u8], value: &[u8]) {
        self.0.atomic(ffi::MUTATION_MAX, key, value);
    }

    /// Removes a key if it has this value.
    pub fn compare_and_clear(&self, key: &[u8], value: &[u8]) {
        self.0.atomic(ffi::MUTATION_COMPARE_AND_CLEAR, key, value);
    }

    /// Puts the version of the commit into the key, whose last 4 bytes say where, in little-endian order.
    pub fn set_versionstamped_key(&self, key: &[u8], value: &[u8]) {
        self.0
            .atomic(ffi::MUTATION_SET_VERSIONSTAMPED_KEY, key, value);
    }

    /// Puts the version of the commit into the value, likewise.
    pub fn set_versionstamped_value(&self, key: &[u8], value: &[u8]) {
        self.0
            .atomic(ffi::MUTATION_SET_VERSIONSTAMPED_VALUE, key, value);
    }

    /// Does the same as `set_versionstamped_key` for a key from [`past_key`](crate::past_key). As no
    /// transaction relies on one, it is no conflict, which would count for the size of the transaction.
    pub fn set_past(&self, key: &[u8], value: &[u8]) {
        self.0
            .quietly(key, Some(value), Some(ffi::MUTATION_SET_VERSIONSTAMPED_KEY));
    }

    /// Writes a key without a conflict for those who have read it. It does not look at what `Over` has.
    pub fn set_quietly(&self, key: &[u8], value: &[u8]) {
        self.0.quietly(key, Some(value), None);
    }

    /// Removes a key in the same way.
    pub fn clear_quietly(&self, key: &[u8]) {
        self.0.quietly(key, None, None);
    }

    /// Has the commit fail if somebody changes the range.
    pub fn add_read_conflict_range(&self, begin: &[u8], end: &[u8]) -> Result<()> {
        self.0.conflict(ffi::CONFLICT_READ, begin, end)
    }

    /// Does the same for one key.
    pub fn add_read_conflict_key(&self, key: &[u8]) -> Result<()> {
        self.0.conflict(ffi::CONFLICT_READ, key, &join(key, &[0]))
    }

    /// Has others fail that read the range, as if it was changed.
    pub fn add_write_conflict_range(&self, begin: &[u8], end: &[u8]) -> Result<()> {
        self.0.conflict(ffi::CONFLICT_WRITE, begin, end)
    }

    /// Does the same for one key.
    pub fn add_write_conflict_key(&self, key: &[u8]) -> Result<()> {
        self.0.conflict(ffi::CONFLICT_WRITE, key, &join(key, &[0]))
    }

    /// Has the transaction wait when the cluster is busy. It is to be called before the first read and
    /// again after `on_error`.
    pub fn set_batch_priority(&self) {
        self.0.option(ffi::TR_PRIORITY_BATCH);
    }

    /// Has the transaction use layers. It is to be called before the first read and again after
    /// `on_error`. `None` leaves it as it is.
    pub fn set_layers(&self, layers: Option<&Arc<crate::Layers>>) {
        let Some(l) = layers else { return };
        self.0.change_view(|v| v.under = None);
        let record = self.0.get(&l.record, Manner::Loose);
        self.0
            .change_view(|v| v.under = Some(Arc::new(Under::new(l.clone(), record))));
    }

    /// Has the transaction see the changes in list, of which no two cover the same key. What it has
    /// written already has to be written again.
    pub fn set_over(&self, list: Arc<[Arc<Over>]>) {
        self.0.change_view(|v| v.over = list);
    }

    /// Returns what `set_over` has set.
    pub fn over(&self) -> Arc<[Arc<Over>]> {
        self.0.view().over
    }

    /// Removes what counts instead of the present value of a key, if there is any.
    pub fn wipe(&self, key: &[u8]) {
        self.0.wipe(&self.0.view(), key);
    }

    /// Makes the transaction read its version for as long as it lasts, or not any more if p is `None`.
    /// A past is for one transaction and is not used again.
    pub fn keep_version(&self, p: Option<Arc<Past>>) {
        if let Some(p) = &p {
            p.begin(&self.0);
        }
        if let Some(old) = self.0.change_view(|v| std::mem::replace(&mut v.past, p)) {
            old.end();
        }
    }

    /// Tells whether it is one that can last.
    pub fn is_kept(&self) -> bool {
        self.0.past().is_some()
    }

    /// Tells whether it reads by means of the history by now.
    pub fn is_turned(&self) -> bool {
        self.0.past().is_some_and(|p| p.turned())
    }

    /// Tells whether `detach` has happened.
    pub fn is_detached(&self) -> bool {
        self.0.detached()
    }

    /// Has a transaction that can last know its writes by itself. The C library, which would need several
    /// times their size, has nothing to do with it any more, so it can neither commit nor notice conflicts.
    /// It goes on to read its version.
    pub async fn detach(&self) -> Result<()> {
        let Some(p) = self.0.past() else {
            return Err(Error::ENDED);
        };
        if p.detached() {
            return Ok(());
        }
        let v = p.version().await?;
        self.0.note_version(Some(v));
        p.detach();
        self.0.end();
        Ok(())
    }

    /// Makes writes those of a detached transaction. It gives them back if the transaction has some
    /// already.
    pub fn take_writes(&self, writes: past::Writes) -> Result<(), past::Writes> {
        let v = self.0.view();
        match &v.past {
            Some(p) if v.over.is_empty() => p.take(writes),
            _ => Err(writes),
        }
    }
}

impl fmt::Debug for Transaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transaction")
            .field("ended", &self.0.ended())
            .field("kept", &self.kept())
            .finish()
    }
}

impl Snapshot {
    /// Returns a view for reads of what the transaction will hardly read again. The C library keeps all
    /// else that a transaction reads in memory until it ends.
    pub fn once(&self) -> Snapshot {
        Snapshot {
            t: self.t.clone(),
            how: Manner::Once,
        }
    }

    pub fn transaction(&self) -> Transaction {
        Transaction(self.t.clone())
    }

    /// Reads the value of a key.
    pub fn get(&self, key: &[u8]) -> Reply<Option<Value>> {
        self.t.get(key, self.how)
    }

    /// Reads the keys from begin up to but without end, with their values.
    pub fn get_range(&self, begin: &[u8], end: &[u8], o: RangeOptions) -> Rows {
        range::rows(&self.t, begin, end, o, self.how)
    }

    /// Estimates how many bytes there are in a range.
    pub fn estimated_size(&self, begin: &[u8], end: &[u8]) -> Reply<i64> {
        let ask = |begin: &[u8], end: &[u8]| match self.t.helper() {
            // SAFETY: the transaction exists during the call, which copies the keys.
            Ok(t) => t.ask(0, |t| unsafe {
                ffi::fdb_transaction_get_estimated_range_size_bytes(
                    t,
                    begin.as_ptr(),
                    ffi::length(begin),
                    end.as_ptr(),
                    ffi::length(end),
                )
            }),
            Err(e) => Read::failed(e),
        };
        let own: Read<i64> = ask(begin, end);
        match self.t.view().under.and_then(|u| u.base_range(begin, end)) {
            None => own.into(),
            Some((begin, end)) => {
                let base = ask(&begin, &end);
                Reply::boxed(async move { Ok(own.await? + base.await?) })
            }
        }
    }

    /// Returns keys that divide a range into parts of about `size` bytes, with its begin and end.
    pub fn split_points(&self, begin: &[u8], end: &[u8], size: i64) -> Reply<Vec<Vec<u8>>> {
        let ask = |begin: &[u8], end: &[u8]| match self.t.helper() {
            // SAFETY: the transaction exists during the call, which copies the keys.
            Ok(t) => t.ask(0, |t| unsafe {
                ffi::fdb_transaction_get_range_split_points(
                    t,
                    begin.as_ptr(),
                    ffi::length(begin),
                    end.as_ptr(),
                    ffi::length(end),
                    size,
                )
            }),
            Err(e) => Read::failed(e),
        };
        let own: Read<Vec<Vec<u8>>> = ask(begin, end);
        let Some(u) = self.t.view().under else {
            return own.into();
        };
        let Some((begin, end)) = u.base_range(begin, end) else {
            return own.into();
        };
        let base: Read<Vec<Vec<u8>>> = ask(&begin, &end);
        Reply::boxed(async move {
            let mut list = own.await?;
            let l = &u.layers;
            list.extend(base.await?.iter().map(|k| moved(k, &l.base, &l.own)));
            list.sort_unstable();
            list.dedup();
            Ok(list)
        })
    }
}
