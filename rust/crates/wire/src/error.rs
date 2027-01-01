use crate::states::state_of;
use std::borrow::Cow;
use std::io;

/// An error that the client is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlError {
    pub code: u16,
    pub state: [u8; 5],
    pub message: Cow<'static, str>,
}

impl SqlError {
    /// An error with the SQLSTATE that its number has in MySQL.
    pub fn new(code: u16, message: impl Into<Cow<'static, str>>) -> SqlError {
        SqlError {
            code,
            state: *state_of(code),
            message: message.into(),
        }
    }

    pub(crate) fn malformed() -> SqlError {
        SqlError::new(1835, "Malformed communication packet.")
    }

    pub(crate) fn handshake() -> SqlError {
        SqlError::new(1043, "Bad handshake")
    }

    pub(crate) fn old_client() -> SqlError {
        SqlError::new(
            1251,
            "Client does not support authentication protocol requested by server; consider upgrading MySQL client",
        )
    }

    pub(crate) fn arguments(of: &str) -> SqlError {
        SqlError::new(1210, format!("Incorrect arguments to {of}"))
    }

    pub(crate) fn unknown_command() -> SqlError {
        SqlError::new(1047, "Unknown command")
    }

    pub(crate) fn too_large() -> SqlError {
        SqlError::new(1153, "Got a packet bigger than 'max_allowed_packet' bytes")
    }

    pub(crate) fn out_of_order() -> SqlError {
        SqlError::new(1156, "Got packets out of order")
    }
}

impl std::fmt::Display for SqlError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let state = String::from_utf8_lossy(&self.state);
        write!(f, "{} ({state}): {}", self.code, self.message)
    }
}

/// Why a command has not succeeded.
#[derive(Debug)]
pub enum Error {
    /// The client is told, and the connection goes on.
    Sql(SqlError),
    /// The connection is of no more use.
    Io(io::Error),
}

impl Error {
    pub fn sql(code: u16, message: impl Into<Cow<'static, str>>) -> Error {
        Error::Sql(SqlError::new(code, message))
    }
}

impl From<SqlError> for Error {
    fn from(e: SqlError) -> Error {
        Error::Sql(e)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Sql(e) => e.fmt(f),
            Error::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}
