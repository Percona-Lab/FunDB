use std::{error::Error as StdError, ffi::CStr, fmt, sync::Arc};

use crate::ffi;

/// What went wrong.
#[derive(Clone)]
pub enum Error {
    /// A code of FoundationDB.
    Code(i32),
    /// A [`Meter`](crate::Meter) is at its limit, which is this many bytes.
    Memory(i64),
    /// An error of a function that the caller has given.
    Other(Arc<dyn StdError + Send + Sync>),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub const TOO_OLD: i32 = 1007;
    pub const NOT_COMMITTED: i32 = 1020;
    pub const COMMIT_UNKNOWN_RESULT: i32 = 1021;
    /// What a read returns after its transaction has ended.
    pub const CANCELLED: i32 = 1025;
    pub const TIMED_OUT: i32 = 1031;
    pub const TOO_LARGE: i32 = 2101;
    pub const KEY_TOO_LARGE: i32 = 2102;
    pub const VALUE_TOO_LARGE: i32 = 2103;

    pub(crate) const ENDED: Error = Error::Code(Error::CANCELLED);

    pub fn other(e: impl StdError + Send + Sync + 'static) -> Error {
        Error::Other(Arc::new(e))
    }

    /// The code of FoundationDB, if it is one.
    pub fn code(&self) -> Option<i32> {
        match self {
            Error::Code(c) => Some(*c),
            _ => None,
        }
    }

    pub fn is(&self, code: i32) -> bool {
        self.code() == Some(code)
    }

    fn predicate(&self, test: i32) -> bool {
        // SAFETY: the function only looks at its arguments.
        self.code()
            .is_some_and(|c| unsafe { ffi::fdb_error_predicate(test, c) } != 0)
    }

    /// Tells whether the same transaction can succeed when tried again.
    pub fn is_retryable(&self) -> bool {
        self.predicate(ffi::PREDICATE_RETRYABLE)
    }

    /// Tells whether the transaction may have been committed nevertheless.
    pub fn is_maybe_committed(&self) -> bool {
        self.predicate(ffi::PREDICATE_MAYBE_COMMITTED)
    }

    /// The version is not there any more.
    pub(crate) fn gone(&self) -> bool {
        matches!(self, Error::Code(Error::TOO_OLD | Error::TIMED_OUT))
    }

    /// A stage of a transaction of the past is over.
    pub(crate) fn passed(&self) -> bool {
        self.gone() || self.is(Error::CANCELLED)
    }
}

pub(crate) fn check(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Code(code))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Code(c) => {
                // SAFETY: the result is a constant text, whatever the code.
                let text = unsafe { CStr::from_ptr(ffi::fdb_get_error(*c)) };
                write!(
                    f,
                    "FoundationDB error code {c} ({})",
                    text.to_string_lossy()
                )
            }
            Error::Memory(limit) => {
                write!(f, "reads need more memory than the limit of {limit} bytes")
            }
            Error::Other(e) => e.fmt(f),
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Error::Other(e) => Some(&**e),
            _ => None,
        }
    }
}
