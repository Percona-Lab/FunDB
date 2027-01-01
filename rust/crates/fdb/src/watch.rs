use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, ready},
};

use crate::{
    error::{Error, Result},
    ffi,
    meter::Charge,
    transaction::Transaction,
    value::Take,
    wait::RawFuture,
};

/// Is done when a key gets another value than the one that its transaction saw. It begins with the
/// commit, also if the transaction only reads, and goes on after that. An error tells that nobody
/// watches any more. Dropping it ends the watch.
#[must_use = "a watch ends when it is dropped"]
pub struct Watch(Option<RawFuture>);

impl Transaction {
    /// Watches a key, which is one of the transaction's own if there are layers.
    pub fn watch(&self, key: &[u8]) -> Watch {
        // SAFETY: the transaction exists during the call, which copies the key and returns a new result.
        let f = self.0.with(|t| unsafe {
            RawFuture::new(ffi::fdb_transaction_watch(
                t,
                key.as_ptr(),
                ffi::length(key),
            ))
        });
        Watch(f.flatten())
    }
}

impl Future for Watch {
    type Output = Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        let Some(f) = &mut self.0 else {
            return Poll::Ready(Err(Error::ENDED));
        };
        ready!(f.poll_ready(cx));
        Poll::Ready(match self.0.take() {
            Some(f) => <()>::take(f, Charge::NONE),
            None => Err(Error::ENDED),
        })
    }
}
