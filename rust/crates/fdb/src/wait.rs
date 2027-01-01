//! Waits for results of the C library.
//!
//! A task that waits and the callback of the C library share a [`Cell`]. Either can be done with it
//! first: the task if it is dropped, the callback otherwise. The state of the cell says who owns what:
//!
//! | State | The waker belongs to | Next |
//! |---|---|---|
//! | `SET` | whoever changes the state | |
//! | `UPDATING` | the task | the task sets `SET` or `GONE` |
//! | `TAKING` | the callback | the callback sets `DONE`, or the task sets `GONE` |
//! | `DONE` | nobody, or the task after `UPDATING` | the cell belongs to the task |
//! | `GONE` | nobody | the cell belongs to the callback, which frees it |
//!
//! The C library calls a callback exactly once, also for a result that is destroyed before it is there,
//! for which that can happen within the call that destroys it. If it never did, the cell would leak, but
//! nobody would use memory that is not there any more.

use std::{
    cell::{RefCell, UnsafeCell},
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{
        AtomicU8,
        Ordering::{AcqRel, Acquire},
    },
    task::{Context, Poll, Waker},
};

use crate::ffi::{self, FdbFuture};

const SET: u8 = 0;
const UPDATING: u8 = 1;
const TAKING: u8 = 2;
const DONE: u8 = 3;
const GONE: u8 = 4;

struct Cell {
    state: AtomicU8,
    waker: UnsafeCell<Option<Waker>>,
}

thread_local! {
    /// Cells for the next waits, so that these do not allocate. They stay where they are.
    #[allow(clippy::vec_box)]
    static CELLS: RefCell<Vec<Box<Cell>>> = const { RefCell::new(Vec::new()) };
}

/// The most cells that a thread keeps.
const MOST_CELLS: usize = 256;

/// The task's side of a cell. It is never dropped without `leave`, which [`RawFuture`] sees to.
struct Waiting(NonNull<Cell>);

impl Waiting {
    fn new(waker: Waker) -> Waiting {
        let mut cell = CELLS
            .try_with(|c| c.borrow_mut().pop())
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                Box::new(Cell {
                    state: AtomicU8::new(SET),
                    waker: UnsafeCell::new(None),
                })
            });
        *cell.state.get_mut() = SET;
        *cell.waker.get_mut() = Some(waker);
        Waiting(NonNull::from(Box::leak(cell)))
    }

    fn cell(&self) -> &Cell {
        // SAFETY: the cell exists until the state is GONE, which only `leave` sets, or until `recycle`.
        // Both consume self.
        unsafe { self.0.as_ref() }
    }

    /// Returns true once the callback was called. Otherwise, it is going to wake the task.
    fn poll(&self, cx: &mut Context<'_>) -> bool {
        let cell = self.cell();
        match cell.state.compare_exchange(SET, UPDATING, Acquire, Acquire) {
            Ok(_) => {
                // SAFETY: the waker is the task's in this state.
                let waker = unsafe { &mut *cell.waker.get() };
                let old = match waker {
                    Some(w) if w.will_wake(cx.waker()) => None,
                    _ => waker.replace(cx.waker().clone()),
                };
                let done = cell
                    .state
                    .compare_exchange(UPDATING, SET, AcqRel, Acquire)
                    .is_err();
                drop(old);
                done
            }
            // The result is there. In the state TAKING the callback is still at work, and its thread may be
            // stopped there for long, so the task does not wait for it: `leave` lets it free the cell.
            Err(_) => true,
        }
    }

    /// Ends waiting, before or after the callback was called.
    fn leave(self) {
        let cell = self.cell();
        loop {
            match cell.state.compare_exchange(SET, UPDATING, Acquire, Acquire) {
                Ok(_) => {
                    // SAFETY: the waker is the task's in this state.
                    let waker = unsafe { (*cell.waker.get()).take() };
                    let gone = cell
                        .state
                        .compare_exchange(UPDATING, GONE, AcqRel, Acquire)
                        .is_ok();
                    if !gone {
                        self.recycle();
                    }
                    drop(waker);
                    return;
                }
                Err(TAKING) => {
                    if cell
                        .state
                        .compare_exchange(TAKING, GONE, AcqRel, Acquire)
                        .is_ok()
                    {
                        return;
                    }
                }
                Err(UPDATING) => {
                    // A waker panicked when it was replaced. The task owns this state.
                    _ = cell.state.compare_exchange(UPDATING, SET, AcqRel, Acquire);
                }
                Err(_) => return self.recycle(),
            }
        }
    }

    /// Takes a cell back whose state is DONE.
    fn recycle(self) {
        // SAFETY: the callback does not touch the cell after it has set DONE, so it is the task's alone.
        let mut cell = unsafe { Box::from_raw(self.0.as_ptr()) };
        drop(cell.waker.get_mut().take());
        _ = CELLS.try_with(|c| {
            let mut c = c.borrow_mut();
            if c.len() < MOST_CELLS {
                c.push(cell);
            }
        });
    }
}

/// Is called when a result is there, mostly by a thread of the C library.
unsafe extern "C" fn fired(_: *mut FdbFuture, parameter: *mut c_void) {
    let at = parameter.cast::<Cell>();
    // SAFETY: the cell exists until this function sets DONE or has found GONE.
    let (state, waker) = unsafe { (&(*at).state, &(*at).waker) };
    let mut seen = state.load(Acquire); // as GONE comes after the task has used the cell
    loop {
        let next = match seen {
            SET => TAKING,
            UPDATING => DONE, // the task looks after that
            _ => {
                // SAFETY: the task has left the cell to us.
                drop(unsafe { Box::from_raw(at) });
                return;
            }
        };
        match state.compare_exchange(seen, next, AcqRel, Acquire) {
            Ok(SET) => break,
            Ok(_) => return,
            Err(now) => seen = now,
        }
    }
    // SAFETY: the waker is ours in this state.
    let waker = unsafe { (*waker.get()).take() };
    if state.swap(DONE, AcqRel) == GONE {
        // SAFETY: as above.
        drop(unsafe { Box::from_raw(at) });
    }
    if let Some(w) = waker {
        w.wake();
    }
}

/// A result of the C library, which is released when this is dropped. If it is not there yet, the
/// request is cancelled.
pub(crate) struct RawFuture {
    ptr: NonNull<FdbFuture>,
    waiting: Option<Waiting>,
}

// SAFETY: the C library allows the use of a result by any thread, and a cell is made for two.
unsafe impl Send for RawFuture {}
// SAFETY: all that works through a shared reference is to ask whether the result is there, and to read
// one that does not change any more.
unsafe impl Sync for RawFuture {}

impl RawFuture {
    /// Takes ownership of a result.
    ///
    /// # Safety
    ///
    /// `ptr` comes from the C library, and nobody else releases it.
    pub(crate) unsafe fn new(ptr: *mut FdbFuture) -> Option<RawFuture> {
        NonNull::new(ptr).map(|ptr| RawFuture { ptr, waiting: None })
    }

    pub(crate) fn as_ptr(&self) -> *mut FdbFuture {
        self.ptr.as_ptr()
    }

    pub(crate) fn is_ready(&self) -> bool {
        // SAFETY: the result exists.
        unsafe { ffi::fdb_future_is_ready(self.as_ptr()) != 0 }
    }

    pub(crate) fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let done = match &self.waiting {
            Some(w) => w.poll(cx),
            None => {
                if self.is_ready() {
                    return Poll::Ready(());
                }
                let w = Waiting::new(cx.waker().clone());
                // SAFETY: the result exists, and the cell until the callback was called.
                let err = unsafe {
                    ffi::fdb_future_set_callback(self.as_ptr(), fired, w.0.as_ptr().cast())
                };
                if err != 0 {
                    // The cell leaks, as nobody knows whether the callback comes. Reading the result
                    // tells what is wrong.
                    return Poll::Ready(());
                }
                let done = w.cell().state.load(Acquire) == DONE;
                self.waiting = Some(w);
                done
            }
        };
        if !done {
            return Poll::Pending;
        }
        if let Some(w) = self.waiting.take() {
            w.leave();
        }
        Poll::Ready(())
    }
}

impl Drop for RawFuture {
    fn drop(&mut self) {
        // The cell first, as the C library may call the callback while it destroys the result.
        if let Some(w) = self.waiting.take() {
            w.leave();
        }
        // SAFETY: we own the result.
        unsafe { ffi::fdb_future_destroy(self.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering::SeqCst},
        },
        task::Wake,
        thread,
    };

    struct Count(AtomicUsize, thread::Thread);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, SeqCst);
            self.1.unpark();
        }
    }

    fn counter() -> (Arc<Count>, Waker) {
        let c = Arc::new(Count(AtomicUsize::new(0), thread::current()));
        (c.clone(), c.into())
    }

    struct Sent(*mut c_void);
    // SAFETY: as for the C library.
    unsafe impl Send for Sent {}

    fn call(s: Sent) {
        // SAFETY: each test calls it once per cell.
        unsafe { fired(std::ptr::null_mut(), s.0) }
    }

    const ROUNDS: usize = if cfg!(miri) { 60 } else { 20_000 };

    #[test]
    fn woken() {
        for round in 0..ROUNDS {
            let (first, w) = counter();
            let cell = Waiting::new(w);
            let p = Sent(cell.0.as_ptr().cast());
            let t = thread::spawn(move || call(p));
            let (second, w2) = counter();
            let mut cx = Context::from_waker(&w2);
            if round % 2 == 0 {
                thread::yield_now();
            }
            while !cell.poll(&mut cx) {
                thread::park(); // hangs if a wake is lost
            }
            cell.leave();
            t.join().unwrap();
            assert!(first.0.load(SeqCst) + second.0.load(SeqCst) <= 1);
            drop(w2);
            assert_eq!(
                (Arc::strong_count(&first), Arc::strong_count(&second)),
                (1, 1),
                "a waker leaks"
            );
        }
    }

    #[test]
    fn left() {
        for round in 0..ROUNDS {
            let (c, w) = counter();
            let cell = Waiting::new(w);
            let p = Sent(cell.0.as_ptr().cast());
            let t = thread::spawn(move || call(p));
            if round % 3 == 0 {
                cell.poll(&mut Context::from_waker(Waker::noop()));
            }
            if round % 2 == 0 {
                thread::yield_now();
            }
            cell.leave();
            t.join().unwrap();
            assert_eq!(Arc::strong_count(&c), 1, "a waker leaks");
        }
    }

    /// The thread of the callback is stopped while it has the waker.
    #[test]
    fn callback_is_late() {
        let (c, w) = counter();
        let cell = Waiting::new(w);
        let at = cell.0;
        // SAFETY: the cell exists until both sides are done with it. This is what `fired` does.
        let (state, waker) = unsafe { (&(*at.as_ptr()).state, &(*at.as_ptr()).waker) };
        state.store(TAKING, SeqCst);
        assert!(cell.poll(&mut Context::from_waker(Waker::noop())));
        cell.leave();
        // SAFETY: as above.
        drop(unsafe { (*waker.get()).take() });
        assert_eq!(state.swap(DONE, SeqCst), GONE);
        // SAFETY: the task has left the cell.
        drop(unsafe { Box::from_raw(at.as_ptr()) });
        assert_eq!((c.0.load(SeqCst), Arc::strong_count(&c)), (0, 1));
    }

    #[test]
    fn called_before_and_after() {
        let (c, w) = counter();
        let cell = Waiting::new(w);
        call(Sent(cell.0.as_ptr().cast()));
        assert!(cell.poll(&mut Context::from_waker(Waker::noop())));
        cell.leave();
        assert_eq!(c.0.load(SeqCst), 1);
        let (c, w) = counter();
        let cell = Waiting::new(w);
        let p = Sent(cell.0.as_ptr().cast());
        cell.leave();
        call(p);
        assert_eq!((c.0.load(SeqCst), Arc::strong_count(&c)), (0, 1));
    }
}
