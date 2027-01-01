//! How FunDB keeps data in FoundationDB, and how transactions use it.
//!
//! `value`, `row`, `index`, `keys`, `catalog` and `compress` tell what is stored. `database` and
//! the modules that it leads to read and write it: a `Txn` reads with `scan`, writes with a
//! `Batch`, and `run` has it behave as a statement of SQL. Nothing here knows SQL itself.

pub mod access;
pub mod address;
pub mod arena;
pub mod batch;
pub mod catalog;
pub mod compress;
mod counts;
pub mod database;
pub mod datetime;
pub mod ddl;
pub mod decimal;
pub mod failure;
pub mod ids;
pub mod index;
mod isolation;
pub mod keys;
pub mod locks;
mod log;
pub mod long;
mod lz4;
mod reliance;
pub mod row;
pub mod run;
mod savepoint;
pub mod scan;
pub mod schemas;
pub mod shape;
mod spans;
pub mod table;
pub mod tuple;
pub mod txn;
pub mod value;
mod versions;

pub use access::{Access, RowBatch};
pub use arena::Arena;
pub use batch::{Batch, Conflict, duplicate_of};
pub use database::{Database, Locate, Options};
pub use failure::{Duplicate, Failure};
pub use ids::Counter;
pub use locks::{LockMode, SharedLocks, Stop};
pub use run::{Done, Kind as StatementKind, Level, Running};
pub use scan::{Point, ReadOptions, RowLock, Scan};
pub use schemas::{Catalog, Schema};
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
