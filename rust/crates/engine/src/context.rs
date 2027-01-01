//! What functions get besides their arguments.

use crate::error::{Error, Raised, Result};
use fundb_store::{Arena, OwnedValue, Value};
use std::any::Any;
use std::fmt::Debug;
use std::time::Duration;

/// A function that is called for each row. Its arguments and its result borrow from the chunk, and
/// the arena is that of the chunk.
pub type Function =
    for<'a> fn(&mut Context<'_>, &'a Arena, &[Value<'a>]) -> Result<Value<'a>, Error>;

/// A function with what it has prepared from constant arguments when the plan was made.
pub trait Ready: Send + Sync + Debug {
    /// As `Function`, without the arguments that were prepared.
    fn call<'a>(
        &self,
        cx: &mut Context<'_>,
        arena: &'a Arena,
        args: &[Value<'a>],
    ) -> Result<Value<'a>>;

    /// What messages call it, if they do.
    fn name(&self) -> &'static str {
        ""
    }
}

/// The state of a statement as functions see it.
pub struct Context<'r> {
    /// What the front end keeps for its functions.
    front: &'r (dyn Any + Send + Sync),
    /// The parameters of the statement, and behind them places for the outer values of
    /// correlated subqueries.
    pub params: Vec<OwnedValue>,
    /// Warnings with the row that they are about, until `pass` gives them to the statement.
    fresh: Vec<(u32, Raised)>,
    pub warnings: Vec<Raised>,
    /// How many warnings there were, of which `warnings` has the first ones only.
    pub warned: u64,
    /// How long functions like SLEEP want the statement to wait. It does so between chunks.
    pub pause: Duration,
    /// Somebody has stopped the statement while it waited, and it is to end soon without an error.
    pub cut: bool,
    /// The most warnings that are kept.
    pub most_warnings: usize,
    /// The number of the row in its chunk, and how many rows came before the chunk.
    pub(crate) row: u32,
    pub(crate) before: u64,
    /// The rows of the chunk that are counted, if it is not all of them.
    counted: Option<Vec<u32>>,
    quiet: bool,
    /// Lists of rows to be used again.
    spare: Vec<Vec<u32>>,
}

impl<'r> Context<'r> {
    pub fn new(front: &'r (dyn Any + Send + Sync), params: Vec<OwnedValue>) -> Context<'r> {
        Context {
            front,
            params,
            fresh: vec![],
            warnings: vec![],
            warned: 0,
            pause: Duration::ZERO,
            cut: false,
            most_warnings: 1024,
            row: 0,
            before: 0,
            counted: None,
            quiet: false,
            spare: vec![],
        }
    }

    /// What the front end has given.
    #[inline]
    pub fn front<T: 'static>(&self) -> Result<&'r T> {
        self.front
            .downcast_ref()
            .ok_or(Error::Plan("another front end"))
    }

    /// The number of the row that is being computed, from 1. It is right only in steps that
    /// keep count, such as those that insert rows.
    pub fn row_number(&self) -> u64 {
        let row = match &self.counted {
            Some(rows) => rows.partition_point(|i| *i < self.row) as u64,
            None => self.row as u64,
        };
        self.before + row + 1
    }

    /// Runs `f` with row numbers that count only `rows`, if given, after `before` others.
    pub(crate) fn counted<T>(
        &mut self,
        before: u64,
        rows: Option<Vec<u32>>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let was = (self.before, std::mem::replace(&mut self.counted, rows));
        self.before = before;
        let t = f(self);
        (self.before, self.counted) = was;
        t
    }

    /// Notes a warning about the present row.
    pub fn warn(&mut self, code: u32, text: impl Into<Box<str>>) {
        self.warned += 1;
        if self.fresh.len() + self.warnings.len() < self.most_warnings {
            let raised = Raised {
                code,
                text: text.into(),
            };
            self.fresh.push((self.row, raised));
        }
    }

    /// Whether warnings do not matter now.
    pub fn is_quiet(&self) -> bool {
        self.quiet
    }

    /// Calls something whose warnings do not matter.
    pub fn quietly<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let (fresh, warned) = (self.fresh.len(), self.warned);
        let was = std::mem::replace(&mut self.quiet, true);
        let t = f(self);
        self.quiet = was;
        self.fresh.truncate(fresh);
        self.warned = warned;
        t
    }

    /// Takes over the warnings about the rows of a chunk in the order of the rows. Those from row
    /// `end` on never happened.
    pub(crate) fn pass(&mut self, end: u32) {
        if self.fresh.is_empty() {
            return;
        }
        self.fresh.sort_by_key(|(row, _)| *row);
        for (row, w) in self.fresh.drain(..) {
            if row <= end {
                self.warnings.push(w);
            } else {
                self.warned -= 1;
            }
        }
    }

    pub(crate) fn list(&mut self) -> Vec<u32> {
        self.spare.pop().unwrap_or_default()
    }

    pub(crate) fn give_list(&mut self, mut l: Vec<u32>) {
        if self.spare.len() < 8 {
            l.clear();
            self.spare.push(l);
        }
    }
}
