//! GET_LOCK and the functions that belong to it.

use super::number::as_real;
use super::{Entry, Returns, entry};
use crate::error::error;
use crate::front::{Cx, Front};
use crate::types::Type;
use fundb_engine::{Error, Result};
use fundb_store::{Arena, Database, Failure, Kind, Value};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

const NUMBER: Returns = Returns::Session(Type::of(Kind::Int));
const ID: Returns = Returns::Session(Type::of(Kind::Uint));

pub const TABLE: &[Entry] = &[
    entry("get_lock", 2, 2, NUMBER, get),
    entry("release_lock", 1, 1, NUMBER, |cx, arena, a| {
        let (name, db) = (name_of(&a[0], arena)?, names(cx)?);
        let done = now(db.unlock_name(&name))?;
        Ok(done.map_or(Value::NULL, |had| Value::int(had as i64)))
    }),
    entry(
        "release_all_locks",
        0,
        0,
        Returns::Session(Type::of(Kind::Uint).always()),
        |cx, _, _| Ok(Value::uint(now(names(cx)?.unlock_names())?)),
    ),
    entry("is_free_lock", 1, 1, NUMBER, |cx, arena, a| {
        let (name, db) = (name_of(&a[0], arena)?, names(cx)?);
        Ok(Value::int(now(db.name_owner(&name))?.is_none() as i64))
    }),
    entry("is_used_lock", 1, 1, ID, |cx, arena, a| {
        let (name, db) = (name_of(&a[0], arena)?, names(cx)?);
        Ok(now(db.name_owner(&name))?.map_or(Value::NULL, Value::uint))
    }),
];

/// The instance with the locks on names of the session.
fn names(cx: &Cx) -> Result<Database> {
    let mut s = cx.front::<Front>()?.shared();
    let Some((db, used)) = &mut s.names else {
        return Err(Error::Plan("no session for locks"));
    };
    *used = true;
    Ok(db.clone())
}

fn name_of(v: &Value, arena: &Arena) -> Result<String> {
    let text = match v.is_null() {
        true => b"NULL",
        false => v.text(arena),
    };
    let name = String::from_utf8_lossy(text);
    if v.is_null() || text.is_empty() || std::str::from_utf8(text).is_err() {
        return Err(error(
            3057,
            format!(
                "Incorrect user-level lock name '{name}'. The name is empty, NULL, or can not be \
                 expressed in the current character-set."
            ),
        ));
    }
    if name.chars().count() > 64 {
        return Err(error(
            4163,
            format!("User-level lock name '{name}' should not exceed 64 characters."),
        ));
    }
    Ok(name.to_lowercase())
}

fn get<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (name, db) = (name_of(&a[0], arena)?, names(cx)?);
    let seconds = match a[1].is_null() {
        true => 0.0,
        false => as_real(&a[1], arena).round(),
    };
    // `-0.4` is no time, and less than that is for ever.
    let wait = (0.0..1e9).contains(&seconds);
    let wait = wait.then(|| Duration::from_secs(seconds as u64));
    match now(db.lock_name(&name, wait)) {
        Ok(got) => Ok(Value::int(got as i64)),
        Err(Error::Store(e)) if matches!(*e, Failure::Deadlock) => Err(error(
            3058,
            "Deadlock found when trying to get user-level lock; try rolling back \
             transaction/releasing locks and restarting lock acquisition.",
        )),
        Err(e) => Err(e),
    }
}

/// How many sessions can wait at a time. Each has a thread for itself, see `max_blocking_threads`
/// of the server.
const MOST: usize = 4000;
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Waits for a result in the middle of an expression. The runtime gives the other work of this
/// thread to another one.
fn now<T>(f: impl Future<Output = Result<T, Failure>>) -> Result<T> {
    struct Waits;
    impl Drop for Waits {
        fn drop(&mut self) {
            WAITING.fetch_sub(1, Relaxed);
        }
    }
    let before = WAITING.fetch_add(1, Relaxed);
    let _waits = Waits;
    if before >= MOST {
        return Err(error(1040, "Too many sessions wait for locks of GET_LOCK"));
    }
    let run = || tokio::runtime::Handle::current().block_on(f);
    Ok(tokio::task::block_in_place(run)?)
}
