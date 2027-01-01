//! What a task waits for, so that somebody who measures its time can tell where that went.

use std::cell::Cell;
use std::pin::Pin;
use std::task::{Context, Poll};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The version that a transaction reads.
    Version,
    Read,
    Commit,
    /// The lock of a row.
    Lock,
    /// A pause before it does everything again.
    Retry,
    /// The client, which is slow to take the result.
    Client,
    /// Others, which it lets run.
    Turn,
    Other,
}

thread_local!(static FOR: Cell<Wait> = const { Cell::new(Wait::Other) });

/// Is to be called by a future that is going to return `Pending`.
pub fn waits_for(w: Wait) {
    FOR.set(w);
}

/// What the future that has just returned `Pending` waits for, if it or one within it has told.
pub fn waited_for() -> Wait {
    FOR.replace(Wait::Other)
}

/// See `during`.
pub struct During<F> {
    what: Wait,
    work: F,
}

/// Does something, and tells that it is this that it waits for, whatever else is within it. An
/// `async fn` would have room for `work` twice.
pub fn during<F: Future>(what: Wait, work: F) -> During<F> {
    During { what, work }
}

impl<F: Future> Future for During<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let what = self.what;
        // SAFETY: `work` stays where it is as long as the whole does, which nobody takes apart.
        let p = unsafe { self.map_unchecked_mut(|d| &mut d.work) }.poll(cx);
        if p.is_pending() {
            waits_for(what);
        }
        p
    }
}
