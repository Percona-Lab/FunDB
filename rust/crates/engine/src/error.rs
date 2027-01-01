//! Why a statement fails.

use fundb_store::Failure;
use std::fmt;

/// An error or a warning of a front end: a number that it gives a meaning, and the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    pub code: u32,
    pub text: Box<str>,
}

/// Why a statement fails.
#[derive(Clone, Debug)]
pub enum Error {
    /// Of the store.
    Store(Box<Failure>),
    /// Of a function of the front end.
    Raised(Box<Raised>),
    /// The account with this name has reached its limit.
    Memory(&'static str),
    /// Somebody has stopped the statement.
    Stopped,
    /// A plan that makes no sense, which is a defect of the front end.
    Plan(&'static str),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn raised(code: u32, text: impl Into<Box<str>>) -> Error {
        Error::Raised(Box::new(Raised {
            code,
            text: text.into(),
        }))
    }
}

impl From<Failure> for Error {
    fn from(e: Failure) -> Error {
        match e {
            Failure::Interrupted => Error::Stopped,
            Failure::Stored(fundb_store::Error::Memory) => Error::Memory("statement"),
            Failure::Other(ref o) => match o.downcast_ref::<Error>() {
                Some(own) => own.clone(),
                None => Error::Store(Box::new(e)),
            },
            e => Error::Store(Box::new(e)),
        }
    }
}

/// For what the store calls and hands back.
impl From<Error> for Failure {
    fn from(e: Error) -> Failure {
        match e {
            Error::Store(f) => *f,
            e => Failure::Other(std::sync::Arc::new(e)),
        }
    }
}

impl From<fundb_store::Error> for Error {
    fn from(e: fundb_store::Error) -> Error {
        Failure::Stored(e).into()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Store(e) => write!(f, "{e:?}"),
            Error::Raised(r) => write!(f, "{}: {}", r.code, r.text),
            Error::Memory(of) => write!(f, "the memory limit of the {of} is reached"),
            Error::Stopped => f.write_str("the statement was stopped"),
            Error::Plan(what) => write!(f, "bad plan: {what}"),
        }
    }
}

impl std::error::Error for Error {}
