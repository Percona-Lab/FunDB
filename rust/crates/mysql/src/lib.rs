//! MySQL's SQL: from the text of a statement to its result.
//!
//! # The way of a statement
//!
//! | | |
//! |---|---|
//! | `session` | [`session::Session::ask`] takes a text, `execute` a prepared statement. It opens transactions, tries again after conflicts, and answers through [`answer::Answer`]. |
//! | `text` | Takes the literals out of a text, so that texts that differ only in them share tree and plan. |
//! | `statement` | The two caches: text to syntax tree, and tree with types to plan. |
//! | `scope`, `block`, `bind`, `grouping`, `window`, `with` | Look names up and make a [`query::Block`] of each query, with an [`expr::Expr`] for each expression. |
//! | `compare`, `cast`, `convert`, `value`, `types` | MySQL's rules for comparing, casting, storing, computing and for the types of results. |
//! | `optimize`, `path` | Choose the order of the joins and how each table is read. |
//! | `plan`, `guard`, `stage`, `emit`, `write` | Make steps of `fundb_engine` of it, and operations of expressions. |
//! | `explain` | What the planner notes for EXPLAIN, and the formats in which it is shown. |
//! | `stats` | What statements take and do, and who is connected. |
//! | `ddl`, `commands`, `listing`, `variables` | Definitions, statements without a plan, `SHOW` and `information_schema`, system variables. |
//!
//! # What to add where
//!
//! * **A function:** an entry in the `TABLE` of a file in `functions`, and its name out of `NOT_YET`. `entry` is for functions of
//!   values. They never get NULL, unless the entry says so, and return the value for one row. `special` is for those that are
//!   made of other expressions, or whose type depends on the arguments.
//! * **An aggregate:** an `Aggregate` of `fundb_engine::steps` in `aggregates`, made in `Binder::other_aggregate`.
//! * **A system variable:** a line in one of the tables of `variables`. What it does is in `Vars::change`.
//! * **A statement without rows:** an arm in `commands`. **With rows from memory:** a function in `listing`.
//! * **A kind of table in FROM:** a [`query::What`], bound in `scope` and planned in `plan`.
//! * **A step:** a file in `steps` of `fundb_engine`.
//!
//! # Rules
//!
//! * What is not supported is refused with [`error::unsupported`], while the statement is planned. Nothing is ignored
//!   that could change a result.
//! * Errors are [`error::error`] with MySQL's number and text. The SQL state comes from `error::sent`.
//! * A literal is a constant of the plan only if `Binder::parameter` made it one, which notes that the plan depends on it.
//!   All others are parameters, whose values a plan does not see.
//! * Recursion over syntax trees and expressions goes through `fundb_parser::deep`.

pub mod accounts;
pub mod aggregates;
pub mod answer;
pub mod bind;
pub mod block;
pub mod cast;
mod clause;
pub mod commands;
pub mod compare;
pub mod computed;
pub mod convert;
pub mod ddl;
pub mod describe;
pub mod document;
pub mod emit;
pub mod error;
pub mod estimate;
pub mod explain;
pub mod expr;
pub mod fields;
pub mod front;
pub mod functions;
pub mod grouping;
pub mod guard;
mod into;
mod json_table;
pub mod listing;
pub mod modes;
pub mod optimize;
pub mod origins;
pub mod path;
pub mod plan;
pub mod query;
pub mod rewrite;
pub mod rules;
pub mod scope;
pub mod session;
pub mod stage;
pub mod statement;
pub mod stats;
mod tablelocks;
pub mod text;
mod through;
pub mod types;
pub mod usage;
pub mod value;
pub mod variables;
pub mod views;
pub mod window;
mod with;
pub mod write;

/// The version that clients see: that of the server with which the results were compared, and that
/// of FunDB.
pub fn version(compat: fundb_store::catalog::Compat) -> &'static str {
    [
        concat!("9.7.4-FunDB-", env!("CARGO_PKG_VERSION")),
        concat!("8.0.46-FunDB-", env!("CARGO_PKG_VERSION")),
        concat!("12.3.4-MariaDB-FunDB-", env!("CARGO_PKG_VERSION")),
    ][compat as usize]
}
