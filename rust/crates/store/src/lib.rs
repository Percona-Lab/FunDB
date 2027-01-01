//! How FunDB keeps data in FoundationDB, and how transactions use it.
//!
//! `value`, `row`, `index`, `keys`, `catalog` and `compress` tell what is stored. `database` and
//! the modules that it leads to read and write it: a `Txn` reads with `scan`, writes with a
//! `Batch`, and `run` has it behave as a statement of SQL. Nothing here knows SQL itself.
//!
//! # What a statement sees
//!
//! The first statement of a transaction sees everything that was committed before it began. So
//! `Txn::renew` and `Txn::several` ask for no version, but `Txn::enter` does, along with the first
//! read. `begin` asks at once, which is right inside a statement, and `enter` asks again if the
//! transaction has done nothing since. No measured time matters for that, nor do versions that
//! transactions share.
//!
//! Reads at REPEATABLE READ that are not locking show one version, that of the first statement. In
//! MySQL it is that of the first such read: if changes or locks come before it, it also shows
//! there what others have committed meanwhile. Here that would take a check that nothing has
//! changed that the transaction relies on, which is as slow as a commit.
//!
//! Reads that are locking see what is there now: a row that has changed is noticed when it is
//! locked, and for rows that have appeared in a range, `Txn::leave` asks FoundationDB. That is one
//! more small commit for a locking read of a range after the first statement, and none if the whole
//! key of a unique index was given. Changes of other servers to rows are noticed when they are
//! locked with `LockMode::Pessimistic`, and otherwise at the commit.
//!
//! # Waiting for a lock
//!
//! Applications use a row as a mutex: they lock it, change other rows, and never change the row
//! itself. So a statement that gets a lock sees everything that its last owner has committed, and
//! so do the plain reads after it, unless one came before. This holds if either of the two had the
//! lock alone, and whether or not anybody had to wait. Only if a transaction locks more than 1000
//! rows, it can miss commits of owners who did not change what they had locked. On one server that
//! does not happen to one who had to wait.
//!
//! It takes servers that know of each other's locks: one server, or several with
//! `LockMode::Pessimistic`. Otherwise, and with `LockMode::Optimistic`, nobody waits:
//!
//! - If both lock the row with FOR UPDATE and change anything, the second to commit fails.
//! - If one of them uses FOR SHARE, that one fails if it is the second to commit. If it is the
//!   first, both commit, and the other one may not have seen its changes.
//! - One that changes nothing never fails. Its plain reads show the version of its first
//!   statement.
//!
//! # Locks that are shared
//!
//! | statement | `locking` | `lock` | `guard` |
//! |---|---|---|---|
//! | FOR UPDATE | true | `Wait`, `NoWait`, `Skip` | true |
//! | FOR SHARE | true | `Share`, `ShareNoWait`, `ShareSkip` | false |
//! | a plain read at SERIALIZABLE, unless it is alone | true | `Share` | false |
//! | UPDATE, DELETE | true | `Wait` | false |
//!
//! `StatementKind::writes` is for all of them but the plain read. There are no locks for gaps
//! between rows: an INSERT into a range that somebody relies on does not wait. If it commits first,
//! the other transaction fails at its commit, if that has changed anything.

pub mod access;
pub mod accounts;
pub mod address;
pub mod alter;
pub mod arena;
pub mod batch;
mod build;
pub mod catalog;
pub mod check;
pub mod compress;
mod counts;
pub mod database;
pub mod datetime;
pub mod ddl;
pub mod decimal;
pub mod failure;
pub mod house;
pub mod ids;
pub mod index;
mod isolation;
pub mod json;
pub mod keys;
pub mod locks;
mod log;
pub mod long;
mod lz4;
pub mod measures;
pub mod namelocks;
mod pace;
pub mod parallel;
mod peering;
pub mod peers;
mod pieces;
mod reliance;
mod rewrite;
pub mod row;
pub mod run;
mod savepoint;
pub mod scan;
pub mod schemas;
pub mod shape;
mod spans;
pub mod speed;
pub mod spread;
pub mod statistics;
pub mod table;
mod tablelocks;
pub mod tenants;
pub mod tuple;
pub mod txn;
pub mod usage;
pub mod value;
mod versions;

pub use access::{Access, RowBatch};
pub use arena::Arena;
pub use batch::{Batch, Conflict, duplicate_of};
pub use compress::packing_counts;
pub use database::{Database, Locate, Options};
pub use failure::{Duplicate, Failure};
pub use fundb_fdb::waits;
pub use ids::Counter;
pub use locks::{LockMode, SharedLocks, Stop};
pub use run::{Done, Kind as StatementKind, Level, Running};
pub use scan::{Point, ReadOptions, RowLock, Scan};
pub use schemas::{Catalog, Schema};
pub use speed::Speed;
pub use statistics::Statistics;
pub use txn::{Mark, Settings, Txn, Work};
pub use value::{Kind, OwnedValue, Value};

/// What can go wrong with stored data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Stored bytes that make no sense. The text tells what they are of.
    Corrupt(&'static str),
    /// A value that its column cannot have.
    Domain,
    /// More than the memory limit allows.
    Memory,
    /// A part of a row that is stored apart was needed but not given.
    Missing,
    /// The columns have changed too often without writing the rows anew.
    Layouts,
    /// A definition that is too large to be stored.
    Definition,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Corrupt(what) => write!(f, "corrupt {what} encoding"),
            Error::Domain => f.write_str("a value does not fit its column"),
            Error::Memory => f.write_str("the memory limit is reached"),
            Error::Missing => f.write_str("a part of a row was not read"),
            Error::Layouts => f.write_str("the rows have to be written anew"),
            Error::Definition => f.write_str("the definitions of the partitions are too large"),
        }
    }
}

impl std::error::Error for Error {}
