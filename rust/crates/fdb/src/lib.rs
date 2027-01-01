//! An async client for FoundationDB on top of its C library, with what FunDB needs beyond that:
//!
//! - Requests start at once, and a result is waited for with `await`. So several can be under way for
//!   one transaction. Dropping one cancels it.
//! - [`Value`] and [`Batch`] borrow the memory of the C library and release it when they are dropped.
//! - A transaction ends with [`Transaction::cancel`], or when nobody has it any more.
//! - Reads that are not repeated go to other transactions of the C library with the same version, as that
//!   keeps all that a transaction reads until it ends, see [`Snapshot::once`].
//! - [`Layers`] let a transaction see another prefix below its own keys, [`Over`] changes that are stored
//!   aside, and [`Past`] its version for longer than FoundationDB has it.
//! - A [`Meter`] counts and limits the memory for all that.

mod error;
mod ffi;
mod layers;
mod meter;
mod network;
mod over;
mod past;
mod range;
mod transaction;
mod value;
mod wait;
pub mod waits;
mod watch;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub use error::{Error, Result};
pub use layers::{LayerRules, Layers};
pub use meter::Meter;
pub use network::{Connect, Database};
pub use over::Over;
pub use past::{
    EARLY_PAST, FRESHNESS, Has, History, PAST_BITS, PAST_LIFETIME, Past, STAGE_MILLIS, Writes,
    parse_past, past_begin, past_key, past_key_at, past_part, past_range,
};
pub use range::{Mode, RangeOptions, Rows};
pub use transaction::{MOST_KEPT, Reply, Snapshot, Transaction};
pub use value::{Batch, Collected, KeyValue, Value, from_old_value, old_value};
pub use watch::Watch;

/// Locks a mutex. What it protects is valid after each step, so a panic elsewhere does not matter.
fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns a key that consists of two parts, with room for one more byte.
fn join(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(a.len() + b.len() + 1);
    k.extend_from_slice(a);
    k.extend_from_slice(b);
    k
}

/// Makes `to` the next possible key after `k`.
fn set_after(to: &mut Vec<u8>, k: &[u8]) {
    to.clear();
    to.extend_from_slice(k);
    to.push(0);
}

/// Returns the end of a range that has another prefix instead. `put` appends what follows the prefix. An
/// end beyond all keys with the prefix stays one.
fn moved_end(end: &[u8], from: &[u8], to: &[u8], put: impl FnOnce(&mut Vec<u8>, &[u8])) -> Vec<u8> {
    let mut k = to.to_vec();
    if let Some(rest) = end.strip_prefix(from) {
        put(&mut k, rest);
    } else if end > from {
        while k.pop_if(|b| *b == 0xff).is_some() {}
        match k.last_mut() {
            Some(b) => *b += 1,
            None => k.push(0xff),
        }
    }
    k
}

/// Is `moved_end` for keys that stay as they are after the prefix.
fn moved(end: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    moved_end(end, from, to, |k, rest| k.extend_from_slice(rest))
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn ends() {
        assert_eq!(moved(b"ab1", b"ab", b"x"), b"x1");
        assert_eq!(moved(b"ab", b"ab", b"x"), b"x");
        assert_eq!(moved(b"ac", b"ab", b"x\xff"), b"y");
        assert_eq!(moved(b"b", b"ab", b"x1"), b"x2");
        assert_eq!(moved(b"aa", b"ab", b"x1"), b"x1");
        assert_eq!(moved(b"b", b"ab", b"\xff"), b"\xff");
    }
}
