//! Runs the tables of the grammar.

use std::sync::{Arc, OnceLock};

use crate::actions;
use crate::base::{Arg, Bytes, Error, Held, Source, Str, Text, Value, ValueExpr};
use crate::extra::Extra;
use crate::lexer::{Lexer, Lit};
use crate::nodes::deeper_than;
use crate::tables::{self, GOTOS, RULES, SET_WORDS, SETS, STATES};
use crate::{
    CiStr, Expr, FieldType, NodeRef, SelectStmt, SelectStmtKind, SqlMode, Stmt, Val, errs,
};

/// A state of the parser.
pub(crate) struct State {
    /// Where the actions of the state begin in the table.
    pub base: u32,
    /// Where the next states after reductions begin.
    pub goto_base: u32,
    /// The number that marks entries of this state.
    pub mark: u16,
    /// The action for the terminals in the set.
    pub default: i16,
    pub set: u16,
}

/// A rule of the grammar.
pub(crate) struct Rule {
    pub lhs: u16,
    pub len: u8,
    /// 0: the value is that of the first symbol. 1: there is an action. 2: the result is an expression that gets a position.
    pub kind: u8,
}

/// The statement was refused. The reason is in the list of errors.
#[derive(Debug)]
pub(crate) struct Abort;

/// Something was not there that always is. It is an error in this crate, never in the text.
#[derive(Debug)]
pub(crate) struct Missing;

impl From<Missing> for Abort {
    fn from(_: Missing) -> Self {
        Self
    }
}

impl From<Missing> for Error {
    fn from(_: Missing) -> Self {
        Self::plain("internal error: a part of the syntax tree is missing")
    }
}

/// Takes a value out of an option. It is missing only when this crate has an error.
macro_rules! nn {
    ($e:expr) => {
        $e.ok_or($crate::parse::Missing)?
    };
}
pub(crate) use nn;

pub(crate) type Action<'a> = Result<Val<'a>, Abort>;

/// Types that a semantic value can hold.
pub(crate) trait FromVal<'a>: Sized {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self>;
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self>;
    fn take(v: Val<'a>) -> Option<Self>;
}

impl<'a> FromVal<'a> for Str {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        if let Val::Str(s) = v { Some(s) } else { None }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        if let Val::Str(s) = v { Some(s) } else { None }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Str(s) => Some(s),
            Val::Ident(s) => Some(Self::new_from(s)),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Val<'a> {
    fn peek(v: &Self) -> Option<&Self> {
        Some(v)
    }
    fn peek_mut(v: &mut Self) -> Option<&mut Self> {
        Some(v)
    }
    fn take(v: Self) -> Option<Self> {
        Some(v)
    }
}

/// Nodes that an enum of nodes can hold.
pub trait Pick<T> {
    fn get(&self) -> Option<&T>;
    fn get_mut(&mut self) -> Option<&mut T>;
    fn into(self) -> Option<T>;
}

/// What is set for all statements that a parser reads.
#[derive(Clone, Copy)]
pub(crate) struct Options<'a> {
    pub mode: SqlMode,
    pub charset: &'a str,
    pub collation: &'a str,
    pub window_functions: bool,
    pub strict_double_field_type: bool,
    pub enable_maria_db: bool,
    pub enable_unsupported_mysql_syntax: bool,
    pub max_parentheses: usize,
    pub max_depth: usize,
}

/// The stacks of a parser, kept between statements.
#[derive(Default)]
pub(crate) struct Stacks {
    pub values: Vec<Val<'static>>,
    pub offsets: Vec<u32>,
    pub states: Vec<u16>,
}

/// One run over a text.
pub(crate) struct Run<'a> {
    /// Semantic values of the symbols on the stack.
    pub st: Vec<Val<'a>>,
    /// Where the symbols begin. It is not cut when symbols are removed:
    /// the place of an empty symbol is what was there before, as in the parser of TiDB.
    offsets: Vec<u32>,
    states: Vec<u16>,
    pub src: &'a [u8],
    pub lexer: Lexer<'a>,
    extra: Extra<'a>,
    pub options: Options<'a>,
    /// The character set of the type that is read was given.
    pub explicit_charset: bool,
    /// Where the next token begins.
    pub look: usize,
    /// Where the symbol begins that the rule makes.
    pub begin: usize,
    pub result: Vec<Stmt>,
    /// The text of the statement that is read now.
    source: Arc<Source>,
    /// Where the last text of a node ends.
    text_end: usize,
    /// How many rules with an action were used. Each makes only some nodes.
    pub reductions: usize,
    /// When to look for the next time how deep the expressions are.
    next_check: usize,
}

impl<'a> Run<'a> {
    pub fn new(src: &'a [u8], options: Options<'a>, stacks: Stacks) -> Self {
        let mut lexer = Lexer::new(src, options.mode);
        lexer.window_functions = options.window_functions;
        lexer.max_depth = options.max_parentheses;
        Self {
            st: stacks.values,
            offsets: stacks.offsets,
            states: stacks.states,
            src,
            lexer,
            extra: Extra::default(),
            options,
            explicit_charset: false,
            look: 0,
            begin: 0,
            result: Vec::new(),
            source: source(0, options.mode),
            text_end: 0,
            reductions: 0,
            next_check: options.max_depth.saturating_mul(8),
        }
    }

    /// Gives the stacks back. Large ones are freed.
    pub fn stacks(mut self) -> Stacks {
        const KEPT: usize = 256;
        self.st.clear();
        if self.st.capacity() > KEPT {
            return Stacks::default();
        }
        // An empty list can be used again for values of another lifetime. Made in this way it keeps its memory.
        #[allow(clippy::unnecessary_filter_map)]
        let values = self.st.into_iter().filter_map(|_| None).collect();
        self.offsets.clear();
        self.states.clear();
        Stacks {
            values,
            offsets: self.offsets,
            states: self.states,
        }
    }

    pub fn run(&mut self, shared: Option<&Arc<[u8]>>) -> Result<(), Abort> {
        let mut state = 0usize;
        self.states.push(0);
        loop {
            let mut token = self
                .extra
                .lex(&mut self.lexer, self.options.enable_maria_db);
            self.look = token.offset;
            // Reductions until the token can be shifted.
            loop {
                let action = action(state, token.tok);
                if action > 0 {
                    state = action as usize;
                    break;
                }
                if action == 0 {
                    if state == 1 {
                        return Ok(());
                    }
                    let e = self.lexer.errorf("", &[]);
                    self.lexer.errs.push(e);
                    return Err(Abort);
                }
                let n = -i32::from(action) as usize;
                let rule = &RULES[n];
                // Most rules only give the value of their one symbol another name.
                if rule.kind == 0
                    && rule.len == 1
                    && let [.., below, top] = &mut self.states[..]
                {
                    *top = goto(*below, rule);
                    state = *top as usize;
                    continue;
                }
                state = self.reduce(n, shared)?;
            }
            let b = self.st.len();
            self.place(b, token.offset);
            self.states.push(state as u16);
            match (token.value.take(), token.lit) {
                (None, Lit::Part(s)) => self.st.push(Val::Ident(s)),
                (None, Lit::Own(s)) => self.st.push(Val::Str(s)),
                (Some(Value::Int(n)), _) => self.st.push(Val::Int64(n)),
                (Some(Value::Uint(n)), _) => self.st.push(Val::Uint64(n)),
                (Some(v), _) => self.st.push(Val::Lit(v)),
            }
        }
    }

    fn place(&mut self, i: usize, offset: usize) {
        match self.offsets.get_mut(i) {
            Some(x) => *x = offset as u32,
            None => self.offsets.push(offset as u32),
        }
    }

    /// Stops early at an expression that is too deep, as `1+1+1+..`: each operator takes much more memory than text.
    /// The time between two checks doubles, so that they cost little.
    fn check_depth(&mut self) -> Result<(), Abort> {
        self.next_check = self.next_check.saturating_mul(2);
        let most = self.options.max_depth;
        if self
            .st
            .iter()
            .any(|v| matches!(v, Val::Expr(e) if deeper_than(NodeRef::from(e), most)))
        {
            self.lexer.errs.push(too_deep(most));
            return Err(Abort);
        }
        Ok(())
    }

    fn reduce(&mut self, n: usize, shared: Option<&Arc<[u8]>>) -> Result<usize, Abort> {
        self.reductions += 1;
        if self.reductions > self.next_check {
            self.check_depth()?;
        }
        let rule = &RULES[n];
        let b = self.st.len() - rule.len as usize;
        self.states.truncate(self.states.len() - rule.len as usize);
        if rule.kind == 0 {
            self.st.truncate(b + 1);
        } else {
            if b == self.offsets.len() {
                self.offsets.push(0);
            }
            self.begin = self.offsets[b] as usize;
            if let Err(Abort) = actions::ACTIONS[n](self, b) {
                if self.lexer.errs.is_empty() {
                    self.lexer.errs.push(Error::plain(format!(
                        "internal error of the parser in rule {n}"
                    )));
                }
                return Err(Abort);
            }
            match &mut self.st[b] {
                Val::Expr(e) if rule.kind == 2 => e.set_pos(self.offsets[b]),
                v @ Val::Done(_) => {
                    if let Val::Done(s) = std::mem::take(v) {
                        self.finish(s, shared);
                    }
                }
                _ => {}
            }
        }
        let next = goto(self.states[self.states.len() - 1], rule);
        self.states.push(next);
        Ok(next as usize)
    }

    /// Takes a complete statement. Its texts get their bytes now.
    fn finish(&mut self, mut s: Stmt, shared: Option<&Arc<[u8]>>) {
        let (start, end) = self.lexer.stmt_text();
        if let Some(t) = s.text_mut() {
            *t = Text::new(self.source.clone(), start, end);
        }
        let to = end.max(self.text_end).min(self.src.len());
        let from = (self.source.base as usize).min(start);
        let held = match shared {
            Some(all) if to - from >= all.len() / 2 => Held::Shared(all.clone()),
            _ => Held::Own(self.src[from..to].into()),
        };
        let _ = self.source.bytes.set(held);
        self.source = source(end, self.options.mode);
        self.text_end = end;
        self.result.push(s);
    }

    /// Puts the value of a rule in the place of those of its symbols. It is written there at once:
    /// a copy of a value that was just written in parts has to wait for the processor.
    #[inline(always)]
    pub fn put(&mut self, b: usize, v: Val<'a>) {
        match self.st.get_mut(b) {
            // The actions take most values, so there is nothing to drop.
            Some(x @ Val::None) => std::mem::forget(std::mem::replace(x, v)),
            Some(x) => *x = v,
            None => return self.st.push(v),
        }
        if self.st.len() > b + 1 {
            self.st.truncate(b + 1);
        }
    }

    pub fn take(&mut self, i: usize) -> Val<'a> {
        self.st.get_mut(i).map(std::mem::take).unwrap_or_default()
    }

    pub fn raw(&self, i: usize) -> &Val<'a> {
        self.st.get(i).unwrap_or(&Val::None)
    }

    pub fn get<T: FromVal<'a>>(&mut self, i: usize) -> Result<T, Missing> {
        T::take(self.take(i)).ok_or(Missing)
    }

    pub fn get_opt<T: FromVal<'a>>(&mut self, i: usize) -> Result<Option<T>, Missing> {
        match self.take(i) {
            Val::None => Ok(None),
            v => T::take(v).ok_or(Missing).map(Some),
        }
    }

    pub fn peek<T: FromVal<'a>>(&self, i: usize) -> Result<&T, Missing> {
        T::peek(self.raw(i)).ok_or(Missing)
    }

    pub fn peek_mut<T: FromVal<'a>>(&mut self, i: usize) -> Result<&mut T, Missing> {
        self.st.get_mut(i).and_then(T::peek_mut).ok_or(Missing)
    }

    pub fn peek_opt<T: FromVal<'a>>(&self, i: usize) -> Result<Option<&T>, Missing> {
        match self.raw(i) {
            Val::None => Ok(None),
            v => T::peek(v).ok_or(Missing).map(Some),
        }
    }

    pub fn is<T: FromVal<'a>>(&self, i: usize) -> bool {
        T::peek(self.raw(i)).is_some()
    }

    pub fn is_nil(&self, i: usize) -> bool {
        matches!(self.raw(i), Val::None)
    }

    pub fn ident(&mut self, i: usize) -> Result<Str, Missing> {
        Str::take(self.take(i)).ok_or(Missing)
    }

    pub fn ident_ref(&self, i: usize) -> Result<&[u8], Missing> {
        match self.raw(i) {
            Val::Ident(s) => Ok(s),
            Val::Str(s) => Ok(s.as_bytes()),
            _ => Err(Missing),
        }
    }

    pub fn ci(&mut self, i: usize) -> Result<CiStr, Missing> {
        self.ident(i).map(CiStr::new)
    }

    pub fn start_offset(&self, i: usize) -> i64 {
        self.offsets.get(i).copied().unwrap_or(0).into()
    }

    /// Where the symbol before the one at i ends.
    pub fn end_offset(&self, i: usize) -> i64 {
        let n = self.start_offset(i) as usize;
        self.src[..n]
            .iter()
            .rposition(|&b| !is_go_space(b))
            .map_or(0, |n| n as i64 + 1)
    }

    pub fn src_at(&self, from: i64, to: i64) -> Result<&'a [u8], Missing> {
        self.src.get(from as usize..to as usize).ok_or(Missing)
    }

    /// The text of a node. s must be a part of the text that is parsed.
    pub fn text_of(&mut self, s: &[u8]) -> Text {
        let from = (s.as_ptr() as usize)
            .wrapping_sub(self.src.as_ptr() as usize)
            .min(self.src.len());
        let to = (from + s.len()).min(self.src.len());
        self.text_end = self.text_end.max(to);
        Text::new(self.source.clone(), from, to)
    }

    /// The text of the last field is known to end earlier, when more than the SELECT follows.
    pub fn set_last_select_field_text(
        &mut self,
        s: &mut SelectStmt,
        last_end: i64,
    ) -> Result<(), Missing> {
        if s.kind != SelectStmtKind::Select {
            return Ok(());
        }
        let Some(f) = s.fields.fields.last_mut() else {
            return Ok(());
        };
        if f.offset as usize + (f.text.end() - f.text.start()) + 1 >= self.src.len() {
            f.text = self.text_of(self.src_at(f.offset, last_end)?);
        }
        Ok(())
    }

    pub fn errorf(&self, f: impl Bytes, args: &[Arg<'_>]) -> Error {
        self.lexer.errorf(f, args)
    }

    pub fn append_error(&mut self, e: Error) {
        self.lexer.errs.push(e);
    }

    pub fn last_error_as_warn(&mut self) {
        self.lexer.last_error_as_warn();
    }

    pub fn sql_mode(&self) -> SqlMode {
        self.options.mode
    }

    /// A literal with the character set of the connection.
    pub fn value_expr(&self, v: Val<'a>) -> Result<ValueExpr, Missing> {
        value_expr_with(v, self.options.charset, self.options.collation)
    }
}

/// Spaces as Go's unicode.IsSpace sees them in single bytes.
fn is_go_space(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | b' ' | 0x85 | 0xa0)
}

fn source(base: usize, mode: SqlMode) -> Arc<Source> {
    Arc::new(Source {
        base: base as u32,
        bytes: OnceLock::new(),
        no_backslash: mode.has_no_backslash_escapes_mode(),
    })
}

/// The error for a syntax tree with too many nodes inside each other.
pub(crate) fn too_deep(most: usize) -> Error {
    errs::ERR_PARSE.with(&[
        Arg::S(b"AST nesting depth exceeds maximum"),
        Arg::S(most.to_string().as_bytes()),
    ])
}

/// The state after a reduction, from the one below the symbols of the rule.
fn goto(below: u16, rule: &Rule) -> u16 {
    GOTOS[STATES[below as usize].goto_base as usize + rule.lhs as usize]
}

/// What to do in a state with a terminal: positive shifts, negative reduces, 0 is an error.
fn action(state: usize, tok: u16) -> i16 {
    let s = &STATES[state];
    let (mark, to) = tables::ACTIONS[s.base as usize + tok as usize];
    if mark == s.mark {
        to
    } else if SETS[s.set as usize * SET_WORDS + (tok >> 5) as usize] >> (tok & 31) & 1 == 1 {
        s.default
    } else {
        0
    }
}

/// A literal with a character set.
pub(crate) fn value_expr_with(
    v: Val<'_>,
    charset: impl Bytes,
    collation: impl Bytes,
) -> Result<ValueExpr, Missing> {
    let v = match v {
        Val::None => Value::Null,
        Val::Bool(b) => Value::Bool(b),
        Val::Int(n) | Val::Int64(n) => Value::Int(n),
        Val::Uint64(n) => Value::Uint(n),
        Val::Lit(v) => v,
        Val::Str(s) => Value::Str(s),
        Val::Ident(s) => Value::Str(Str::new_from(s)),
        Val::Expr(Expr::Value(v)) => return Ok(v),
        _ => return Err(Missing),
    };
    let (cs, co) = (charset.view(), collation.view());
    if matches!(v, Value::Str(_)) && (cs != b"utf8mb4" || co != b"utf8mb4_bin") {
        let (cs, co) = (String::from_utf8_lossy(cs), String::from_utf8_lossy(co));
        let tp = FieldType::of_value(&v, &cs, &co);
        return Ok(ValueExpr::typed(v, tp));
    }
    Ok(ValueExpr::new(v))
}
