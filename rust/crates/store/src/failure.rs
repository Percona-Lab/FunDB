//! What can go wrong when a database is used.

use crate::Error;
use crate::table::Table;
use crate::value::OwnedValue;
use fundb_fdb as fdb;
use std::fmt;
use std::sync::Arc;

pub type Result<T, E = Failure> = std::result::Result<T, E>;

/// Why an operation of a transaction, or a change of definitions, has failed.
#[derive(Clone, Debug)]
pub enum Failure {
    /// Of FoundationDB. The transaction cannot go on, but may be tried again, see `Txn::retry`.
    Fdb(fdb::Error),
    /// Of stored data.
    Stored(Error),
    /// A row was changed after the read version of the transaction. The statement has to run
    /// again after `Txn::refresh`.
    Stale,
    /// A wait for a lock took too long.
    LockTimeout,
    /// Somebody else has the lock, and the statement does not wait.
    NoWait,
    /// Somebody has stopped the statement.
    Interrupted,
    /// Transactions wait for each other, and this one has to give in.
    Deadlock,
    Duplicate(Box<Duplicate>),
    /// Somebody has changed a row since the snapshot of the transaction, see `Settings::pinned`.
    RecordChanged(Arc<Table>),
    /// A table was changed after the snapshot of the transaction.
    DefinitionChanged,
    /// The history that the transaction needs is gone.
    HistoryLost,
    /// No part of the table can have the row.
    NoPartition,
    /// An entry of an index refers to a row that is not there. It has the id of the index.
    MissingRow(Arc<Table>, i64),
    /// The transaction has more changes than it may have.
    TooLarge,
    /// The same for the limit that `Long::max_large` sets.
    OverLimit,
    /// All numbers of a counter are used up.
    NoNumbers,
    SchemaExists,
    NoSchema,
    TableExists,
    NoTable,
    IndexExists,
    NoIndex,
    /// Another statement has replaced the table meanwhile.
    TableChanged,
    /// More than one transaction can change at once.
    TableTooBig,
    /// It is a view or a sequence.
    NotATable,
    /// A definition that cannot be read.
    Definition(Arc<str>),
    /// Somebody is at work on the table, and its definition cannot change meanwhile.
    TableBusy,
    /// So is a large transaction, whose id this is.
    LargeBusy(i64),
    /// The rows of a table were converted, and writers have to wait for its new definition.
    Closing(Arc<Table>),
    /// Another session has locked the table with LOCK TABLES. It tells whether the statement has
    /// written it.
    Locked(Arc<Table>, bool),
    /// What a front end has against a change of definitions.
    Other(Arc<dyn std::error::Error + Send + Sync>),
}

/// A row that cannot be stored because another one has the same key.
#[derive(Clone, Debug)]
pub struct Duplicate {
    pub table: Arc<Table>,
    /// The position of the index in the definition, nothing for the primary key.
    pub index: Option<usize>,
    /// The values of the columns of the key.
    pub values: Vec<OwnedValue>,
}

impl Failure {
    /// The code of FoundationDB for it, if the transaction is over because of it.
    pub fn code(&self) -> Option<i32> {
        match self {
            Failure::Fdb(e) => e.code(),
            Failure::Deadlock | Failure::RecordChanged(_) => Some(fdb::Error::NOT_COMMITTED),
            Failure::HistoryLost => Some(fdb::Error::TOO_OLD),
            _ => None,
        }
    }

    /// Whether it is about another transaction that was faster.
    pub fn is_conflict(&self) -> bool {
        self.code() == Some(fdb::Error::NOT_COMMITTED)
    }

    /// Whether it can be because of the rows that are there, and not because of what else goes on.
    pub(crate) fn on_data(&self) -> bool {
        self.code().is_none()
            && !matches!(
                self,
                Failure::Fdb(_)
                    | Failure::Stale
                    | Failure::NoWait
                    | Failure::LockTimeout
                    | Failure::Interrupted
                    | Failure::Closing(_)
                    | Failure::Locked(..)
            )
    }

    /// The failure as an error of FoundationDB's client, for what it calls.
    pub(crate) fn passed_on(self) -> fdb::Error {
        match self {
            Failure::Fdb(e) => e,
            e => fdb::Error::other(e),
        }
    }
}

impl From<fdb::Error> for Failure {
    fn from(e: fdb::Error) -> Failure {
        match &e {
            fdb::Error::Memory(_) => Failure::Stored(Error::Memory),
            fdb::Error::Other(o) => match o.downcast_ref::<Failure>() {
                Some(f) => f.clone(),
                None => Failure::Fdb(e),
            },
            _ => Failure::Fdb(e),
        }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Failure {
        Failure::Stored(e)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let text = match self {
            Failure::Fdb(e) => return e.fmt(f),
            Failure::Stored(e) => return e.fmt(f),
            Failure::Duplicate(d) => {
                let index = d.index.map_or("PRIMARY", |i| &d.table.def.indexes[i].name);
                return write!(f, "duplicate key in {}.{index}", d.table.name);
            }
            Failure::RecordChanged(t) => {
                return write!(f, "a row of {} has changed since the snapshot", t.name);
            }
            Failure::MissingRow(t, index) => {
                return write!(f, "index {index} of {} refers to a missing row", t.name);
            }
            Failure::Definition(e) => return write!(f, "bad definition: {e}"),
            Failure::Other(e) => return e.fmt(f),
            Failure::Closing(t) => return write!(f, "the definition of {} changes", t.name),
            Failure::Locked(t, _) => return write!(f, "{} is locked", t.name),
            Failure::TableBusy | Failure::LargeBusy(_) => "somebody is at work on the table",
            Failure::Stale => "a row has changed after the read version",
            Failure::LockTimeout => "lock wait timeout",
            Failure::NoWait => "the row is locked",
            Failure::Interrupted => "interrupted",
            Failure::Deadlock => "deadlock",
            Failure::DefinitionChanged => "a table was changed after the snapshot",
            Failure::HistoryLost => "the history that the transaction needs is gone",
            Failure::NoPartition => "no partition can have the row",
            Failure::TooLarge | Failure::OverLimit => "the transaction is too large",
            Failure::NoNumbers => "all numbers are used up",
            Failure::SchemaExists => "the schema exists",
            Failure::NoSchema => "no such schema",
            Failure::TableExists => "the table exists",
            Failure::NoTable => "no such table",
            Failure::IndexExists => "the index exists",
            Failure::NoIndex => "no such index",
            Failure::TableChanged => "another statement has replaced the table",
            Failure::TableTooBig => "the table is too large for one transaction",
            Failure::NotATable => "it is not a base table",
        };
        f.write_str(text)
    }
}

impl std::error::Error for Failure {}
