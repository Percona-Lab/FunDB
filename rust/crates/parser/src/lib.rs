//! A parser for SQL as MySQL, MariaDB and TiDB write it.
//!
//! The grammar is that of TiDB's parser (Apache-2.0). Its LALR tables, the syntax tree and most
//! actions are made from the Go source by the program in `rust/reference/parser/gen`, so both
//! parsers accept the same statements. The lexer, the values and the runtime are written by hand.
//!
//! ```
//! use fundb_parser::{Parser, Stmt};
//!
//! let s = Parser::new().parse(b"SELECT c FROM t WHERE id = 5")?;
//! assert!(matches!(&s[0], Stmt::Select(_)));
//! # Ok::<(), fundb_parser::Error>(())
//! ```

mod actions;
mod ast;
mod base;
pub mod charset;
pub mod digest;
mod errs;
mod extra;
mod help;
mod hint;
mod lexer;
mod make;
pub mod mysql;
mod nodes;
mod parse;
mod restore;
mod restore_nodes;
mod tables;
mod tokens;
mod types;
mod vals;

use std::sync::Arc;

pub use ast::*;
pub use base::{CiStr, Error, P, ParamMarkerExpr, Str, Text, Value, ValueExpr, deep};
pub use extra::MARK;
pub use help::RoleNode;
pub use hint::{HintData, LeadingItem, LeadingList};
pub use lexer::MAX_PARENTHESES_DEPTH;
pub use nodes::{NodeMut, NodeRef};
pub use parse::Pick;
pub use restore::{RestoreCtx, RestoreFlags};
pub use tokens::KEYWORDS;
pub use types::{FieldType, UNSPECIFIED_LENGTH, default_length, type_to_str};
use vals::Val;

/// Most nodes of a syntax tree inside each other.
pub const MAX_TREE_DEPTH: usize = MAX_PARENTHESES_DEPTH + 64;

/// The SQL modes, as bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SqlMode(pub u64);

impl SqlMode {
    /// What TiDB's parser uses when nothing is set.
    pub const DEFAULT: Self = Self(mysql::MODE_DEFAULT);

    /// Reads names with commas between them. An unknown name is the error.
    pub fn from_names(s: &str) -> Result<Self, &str> {
        let mut out = 0;
        for name in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            out |= mysql::SQL_MODES
                .iter()
                .find(|m| m.0.eq_ignore_ascii_case(name))
                .ok_or(name)?
                .1;
        }
        Ok(Self(out))
    }

    fn has(self, bits: u64) -> bool {
        self.0 & bits == bits
    }

    pub fn has_pipes_as_concat_mode(self) -> bool {
        self.has(mysql::MODE_PIPES_AS_CONCAT)
    }

    pub fn has_ansi_quotes_mode(self) -> bool {
        self.has(mysql::MODE_ANSI_QUOTES)
    }

    pub fn has_ignore_space_mode(self) -> bool {
        self.has(mysql::MODE_IGNORE_SPACE)
    }

    pub fn has_real_as_float_mode(self) -> bool {
        self.has(mysql::MODE_REAL_AS_FLOAT)
    }

    pub fn has_no_backslash_escapes_mode(self) -> bool {
        self.has(mysql::MODE_NO_BACKSLASH_ESCAPES)
    }

    pub fn has_high_not_precedence_mode(self) -> bool {
        self.has(mysql::MODE_HIGH_NOT_PRECEDENCE)
    }
}

/// Reads statements. One parser can be used for many texts, one after the other.
pub struct Parser {
    pub sql_mode: SqlMode,
    /// The character set and the collation of literals without one.
    pub charset: String,
    pub collation: String,
    /// The names of window functions are key words.
    pub window_functions: bool,
    /// DOUBLE(10) is an error, as in MySQL.
    pub strict_double: bool,
    /// Also reads some statements that only MariaDB has.
    pub maria_db: bool,
    /// Also reads some statements of MySQL that TiDB refuses.
    pub unsupported_syntax: bool,
    /// Most parentheses inside each other.
    pub max_parentheses: usize,
    /// Most nodes of a syntax tree inside each other.
    pub max_depth: usize,
    warnings: Vec<Error>,
    stacks: parse::Stacks,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub fn new() -> Self {
        Self {
            sql_mode: SqlMode::DEFAULT,
            charset: "utf8mb4".into(),
            collation: "utf8mb4_bin".into(),
            window_functions: true,
            strict_double: true,
            maria_db: false,
            unsupported_syntax: false,
            max_parentheses: MAX_PARENTHESES_DEPTH,
            max_depth: MAX_TREE_DEPTH,
            warnings: Vec::new(),
            stacks: parse::Stacks::default(),
        }
    }

    /// Reads all statements of a text. Each keeps a copy of its own part of the text.
    pub fn parse(&mut self, sql: &[u8]) -> Result<Vec<Stmt>, Error> {
        self.run(sql, None)
    }

    /// Like parse, but a statement that is most of the text holds the text together with the caller and has no copy.
    pub fn parse_shared(&mut self, sql: &Arc<[u8]>) -> Result<Vec<Stmt>, Error> {
        self.run(sql, Some(sql))
    }

    /// Reads a text that has exactly one statement.
    pub fn parse_one(&mut self, sql: &[u8]) -> Result<Stmt, Error> {
        let mut s = self.parse(sql)?;
        match (s.pop(), s.is_empty()) {
            (Some(one), true) => Ok(one),
            _ => Err(errs::ERR_SYNTAX.plain()),
        }
    }

    /// The warnings of the last text, also of one with an error.
    pub fn warnings(&self) -> &[Error] {
        &self.warnings
    }

    fn run(&mut self, sql: &[u8], shared: Option<&Arc<[u8]>>) -> Result<Vec<Stmt>, Error> {
        self.warnings.clear();
        if sql.len() >= u32::MAX as usize {
            return Err(Error::plain("the statement is too long"));
        }
        let options = parse::Options {
            mode: self.sql_mode,
            charset: &self.charset,
            collation: &self.collation,
            window_functions: self.window_functions,
            strict_double_field_type: self.strict_double,
            enable_maria_db: self.maria_db,
            enable_unsupported_mysql_syntax: self.unsupported_syntax,
            max_parentheses: self.max_parentheses,
            max_depth: self.max_depth,
        };
        let mut run = parse::Run::new(sql, options, std::mem::take(&mut self.stacks));
        let done = run.run(shared);
        let result = std::mem::take(&mut run.result);
        // A rule puts less than 8 nodes inside each other, so that most trees cannot be too deep.
        let may_be_deep = run.reductions.saturating_mul(8) > self.max_depth;
        self.warnings = std::mem::take(&mut run.lexer.warns);
        let errors = std::mem::take(&mut run.lexer.errs);
        self.stacks = run.stacks();
        if let Some(e) = errors.into_iter().next() {
            return Err(e);
        }
        if done.is_err() {
            return Err(Error::plain("internal error of the parser"));
        }
        if may_be_deep
            && result
                .iter()
                .any(|s| nodes::deeper_than(NodeRef::from(s), self.max_depth))
        {
            return Err(parse::too_deep(self.max_depth));
        }
        Ok(result)
    }
}
