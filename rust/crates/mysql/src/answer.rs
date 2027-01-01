//! Where results go: to a client, or to somebody in the server.

use fundb_engine::{Error, Result};
use fundb_store::{OwnedValue, Value};
use fundb_wire::{Columns, Done, Reply, Rows};

/// How a statement has ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub affected: u64,
    pub insert_id: u64,
    pub info: String,
    pub warnings: u16,
}

/// The result of a statement that somebody in the server has asked for.
#[derive(Debug, Default)]
pub struct Kept {
    pub rows: Vec<Vec<OwnedValue>>,
    pub outcome: Outcome,
    /// A second row is an error.
    pub one: bool,
    /// It counts the rows that an UPDATE finds, not those that it changes.
    pub counts_found: bool,
}

pub enum Answer<'a, 'b> {
    Client(&'a mut Reply<'b>),
    Kept(&'a mut Kept),
}

/// The rows of a result on their way.
pub enum Sink<'r, 'b> {
    Client(Rows<'r, 'b>),
    Kept(&'r mut Kept),
}

/// An error of the connection. Without the client there is nobody who wants the result; whoever
/// serves the connection will find the same error.
fn lost(e: fundb_wire::Error) -> Error {
    match e {
        fundb_wire::Error::Sql(e) => crate::error::error(e.code as u32, &*e.message),
        fundb_wire::Error::Io(_) => Error::Stopped,
    }
}

impl Outcome {
    fn told(&self, more: bool) -> Done<'_> {
        Done {
            affected: self.affected,
            insert_id: self.insert_id,
            warnings: self.warnings,
            info: &self.info,
            more,
            ..Done::default()
        }
    }
}

impl<'b> Answer<'_, 'b> {
    pub fn rows<'r>(&'r mut self, columns: &'r Columns) -> Sink<'r, 'b> {
        match self {
            Answer::Client(r) => Sink::Client(r.rows(columns)),
            Answer::Kept(k) => Sink::Kept(k),
        }
    }

    pub fn set_status(&mut self, status: u16) {
        if let Answer::Client(r) = self {
            r.status = status;
        }
    }

    /// Answers without rows. `more` tells that another result follows.
    pub fn ok(&mut self, o: Outcome, more: bool) {
        match self {
            Answer::Client(r) => r.ok(&o.told(more)),
            Answer::Kept(k) => k.outcome = o,
        }
    }

    /// Begins the answer to another statement. Those before it have theirs for good.
    pub fn keep(&mut self) {
        if let Answer::Client(r) = self {
            r.keep();
        }
    }

    /// Forgets the answer to this statement so far, which fails if the client has got some of it.
    pub fn take_back(&mut self) -> bool {
        match self {
            Answer::Client(r) => r.take_back(),
            Answer::Kept(k) => {
                k.rows.clear();
                true
            }
        }
    }

    pub fn counts_found(&self) -> bool {
        match self {
            Answer::Client(r) => {
                r.capabilities() & fundb_wire::protocol::capability::FOUND_ROWS != 0
            }
            Answer::Kept(k) => k.counts_found,
        }
    }
}

impl Sink<'_, '_> {
    #[inline]
    pub fn push(&mut self, row: &[Value]) -> Result<()> {
        match self {
            Sink::Client(r) => r.push(row).map_err(lost),
            Sink::Kept(k) if k.one && !k.rows.is_empty() => {
                let text = "Result consisted of more than one row";
                Err(crate::error::error(1172, text))
            }
            Sink::Kept(k) => {
                k.rows.push(row.iter().map(Value::to_owned).collect());
                Ok(())
            }
        }
    }

    /// Bytes that are written but not sent.
    pub fn waiting(&self) -> usize {
        match self {
            Sink::Client(r) => r.waiting(),
            Sink::Kept(_) => 0,
        }
    }

    pub async fn flush(&mut self) -> Result<()> {
        match self {
            Sink::Client(r) => r.flush().await.map_err(lost),
            Sink::Kept(_) => Ok(()),
        }
    }

    pub fn finish(self, o: Outcome, more: bool) {
        match self {
            Sink::Client(r) => r.finish(&o.told(more)),
            Sink::Kept(k) => k.outcome = o,
        }
    }
}
