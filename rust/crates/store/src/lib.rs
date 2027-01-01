//! How FunDB keeps data: values, rows, keys, definitions and compression. Nothing here talks to
//! a database.

pub mod address;
pub mod arena;
pub mod catalog;
pub mod compress;
pub mod datetime;
pub mod decimal;
pub mod index;
pub mod keys;
mod lz4;
pub mod row;
pub mod shape;
pub mod table;
pub mod tuple;
pub mod value;

pub use arena::Arena;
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
