//! Runs plans. This crate knows no SQL text, no names and no dialect, see `rust/ENGINE.md`.
//!
//! # What front ends and steps build on
//!
//! These are the interfaces. Each is defined once, in the module named.
//!
//! | | |
//! |---|---|
//! | [`Chunk`] (`chunk`) | Rows, each with a value for every register. It owns what the values borrow. `selection` has the rows that count. |
//! | [`Function`] (`context`) | A function of a dialect: values of a row in, a value or an error out. Texts that it makes go into the arena. |
//! | [`Ready`] (`context`) | A function that has prepared something for the plan, such as a pattern or a format. |
//! | [`Op`], [`Program`] (`program`) | An expression as a list of operations on registers. |
//! | [`Kernel`] (`kernels`) | The fast path of an operation with two arguments. It may leave any row to the function, so it cannot change a result. |
//! | [`Pipe`] (`pipe`) | Filters and computed values behind a step. |
//! | [`Node`], [`Step`] (`run`) | A step of a plan, and one that is running. A new one is a file in `steps`. |
//! | [`steps::Seek`] | Where to read, which the front end finds out from values. |
//! | [`steps::Aggregate`], [`steps::Totals`] | An aggregate. |
//! | [`Run`] (`run`) | What the steps of a statement share: transaction, parameters, memory, counts. |
//! | [`Account`] (`memory`) | Counts memory. Whoever keeps something takes its size first. |
//! | [`Cache`] (`cache`) | Plans that all sessions share. |
//!
//! # Rules for steps
//!
//! * A chunk can have no selected rows. The end is `None`.
//! * After the last selected row of a chunk comes `Chunk::failed`, if it is set. A step that uses all rows of a chunk calls
//!   `check` then, and one that passes rows on passes this on too. So an error counts only if its row is reached.
//! * `Run::turn` is called where chunks are made. Work between two calls has to be short.
//! * What grows with the data takes its size from the account.

pub mod cache;
pub mod chunk;
pub mod context;
pub mod error;
pub mod kernels;
pub mod key;
pub mod memory;
pub mod pipe;
pub mod program;
pub mod run;
pub mod steps;

pub use cache::Cache;
pub use chunk::{Chunk, Pool};
pub use context::{Context, Function, Ready};
pub use error::{Error, Raised, Result};
pub use kernels::{Cmp, Kernel};
pub use memory::{Account, Charge};
pub use pipe::{Pipe, Work};
pub use program::{Among, Arm, Op, Operand, Program, Reg};
pub use run::{Counts, Node, Numbers, Run, Step};
