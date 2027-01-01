//! Splits SQL text in tokens.

use std::borrow::Cow;

use crate::base::{
    Arg, Bytes, Error, Str, Value, concat, equal_fold, format_go, is_space, unescape, valid_utf8,
};
use crate::tokens::{self, CHARS, h, t};
use crate::{SqlMode, charset, errs};

/// Most parentheses inside each other.
pub const MAX_PARENTHESES_DEPTH: usize = 10000;

/// What the text is made of, before key words are looked up. Numbers below 128 are single characters.
pub(crate) mod k {
    pub const END: u16 = 0;
    pub const INVALID: u16 = 128;
    pub const IDENT: u16 = 129;
    /// An identifier in back quotes. It is never a key word.
    pub const QUOTED: u16 = 130;
    pub const INT: u16 = 131;
    pub const FLOAT: u16 = 132;
    pub const DEC: u16 = 133;
    pub const HEX: u16 = 134;
    pub const BIT: u16 = 135;
    pub const STRING: u16 = 136;
    pub const AT: u16 = 137;
    pub const AT_AT: u16 = 138;
    pub const HINT: u16 = 139;
    pub const CHARSET: u16 = 140;
    /// The rest are operators, with the number of the terminal.
    pub const OP: u16 = 1000;
}

/// A value that comes with a token.
#[derive(Debug, Clone)]
pub(crate) enum Lit<'a> {
    Part(&'a [u8]),
    Own(Str),
}

impl Lit<'_> {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Part(s) => s,
            Self::Own(s) => s.as_bytes(),
        }
    }

    pub fn into_str(self) -> Str {
        match self {
            Self::Part(s) => Str::new_from(s),
            Self::Own(s) => s,
        }
    }
}

/// A token for the parser: the number of the terminal, where it begins, and its value.
pub(crate) struct Token<'a> {
    pub tok: u16,
    pub offset: usize,
    pub lit: Lit<'a>,
    /// The value of a number.
    pub value: Option<Value>,
}

pub(crate) struct Lexer<'a> {
    pub s: &'a [u8],
    pub at: usize,
    pub errs: Vec<Error>,
    pub warns: Vec<Error>,
    pub stmt_start: usize,
    /// Inside `/*! ... */`, where a `*/` is skipped.
    pub in_bang_comment: bool,
    pub mode: SqlMode,
    pub window_functions: bool,
    /// Where the last token begins, for messages.
    pub last_offset: usize,
    /// The last three key words, newest first.
    last: [u16; 3],
    pub last_hint: usize,
    identifier_dot: bool,
    pub keep_hint: bool,
    depth: usize,
    pub max_depth: usize,
    /// Line and column where the text begins.
    pub origin: (usize, usize),
}

const CLASS_IDENT: u8 = 1;
const CLASS_VAR: u8 = 2;
const CLASS_DIGIT: u8 = 4;
const CLASS_SPACE: u8 = 8;

static CLASS: [u8; 256] = {
    let mut c = [0; 256];
    let mut i = 0;
    while i < 256 {
        let b = i as u8;
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            c[i] = CLASS_IDENT | CLASS_VAR;
        }
        if b == b'.' {
            c[i] |= CLASS_VAR;
        }
        if b.is_ascii_digit() {
            c[i] |= CLASS_DIGIT;
        }
        if matches!(b, b'\t'..=b'\r' | b' ' | 0x85 | 0xa0) {
            c[i] |= CLASS_SPACE;
        }
        i += 1;
    }
    c
};

pub(crate) fn is_ident_char(b: u8) -> bool {
    CLASS[b as usize] & CLASS_IDENT != 0
}

fn is_digit(b: u8) -> bool {
    b.is_ascii_digit()
}

fn is_var_char(b: u8) -> bool {
    CLASS[b as usize] & CLASS_VAR != 0
}

/// The same as wordHash in the generator.
fn word_hash(s: &[u8]) -> usize {
    let mut h = s.len() as u32;
    for &c in s {
        h = (h ^ u32::from(c)).wrapping_mul(0x0100_0193);
    }
    (h ^ (h >> 15)) as usize
}

pub(crate) fn find_word<T: Copy>(table: &[(&str, T)], s: &[u8]) -> Option<T> {
    let mask = table.len() - 1;
    let mut i = word_hash(s) & mask;
    loop {
        let (w, x) = &table[i];
        if w.is_empty() {
            return None;
        }
        if w.as_bytes() == s {
            return Some(*x);
        }
        i = (i + 1) & mask;
    }
}

/// Gives s in upper case when it is short enough to be a word.
pub(crate) fn upper_word<const N: usize>(s: &[u8]) -> Option<[u8; N]> {
    let mut b = [0; N];
    if s.len() > N {
        return None;
    }
    for (x, c) in b.iter_mut().zip(s) {
        *x = c.to_ascii_uppercase();
    }
    Some(b)
}

pub(crate) fn is_in_token_map(s: impl Bytes) -> bool {
    find_word(&tokens::WORDS, s.view()).is_some_and(|w| w[0] != NONE)
}

const NONE: u16 = u16::MAX;
/// An identifier in quotes, before it becomes an identifier.
const QUOTED: u16 = t::QUOTED_IDENTIFIER;

/// Words after which an optimizer hint can be.
fn takes_hint(tok: u16) -> bool {
    matches!(
        tok,
        t::SELECT_KWD
            | t::INSERT
            | t::REPLACE
            | t::UPDATE
            | t::DELETE_KWD
            | t::CREATE
            | t::PARTITION
    )
}

impl<'a> Lexer<'a> {
    pub fn new(s: &'a [u8], mode: SqlMode) -> Self {
        Self {
            s,
            at: 0,
            errs: Vec::new(),
            warns: Vec::new(),
            stmt_start: 0,
            in_bang_comment: false,
            mode,
            window_functions: true,
            last_offset: 0,
            last: [NONE; 3],
            last_hint: 0,
            identifier_dot: false,
            keep_hint: false,
            depth: 0,
            max_depth: MAX_PARENTHESES_DEPTH,
            origin: (1, 0),
        }
    }

    fn peek(&self) -> u8 {
        self.s.get(self.at).copied().unwrap_or(0)
    }

    fn byte(&mut self) -> u8 {
        let b = self.peek();
        if !self.eof() {
            self.at += 1;
        }
        b
    }

    fn eof(&self) -> bool {
        self.at >= self.s.len()
    }

    fn skip(&mut self, f: impl Fn(u8) -> bool) {
        self.at += self.s[self.at..]
            .iter()
            .position(|&b| !f(b))
            .unwrap_or(self.s.len() - self.at);
    }

    fn since(&self, from: usize) -> Lit<'a> {
        Lit::Part(&self.s[from..self.at])
    }

    /// Line and column of a place in the text.
    pub fn line_col(&self, at: usize) -> (usize, usize) {
        let before = &self.s[..at];
        match before.iter().rposition(|&b| b == b'\n') {
            None => (self.origin.0, self.origin.1 + at),
            Some(n) => (
                self.origin.0 + before.iter().filter(|&&b| b == b'\n').count(),
                at - n,
            ),
        }
    }

    /// An error with the place where it is.
    pub fn errorf(&self, f: impl Bytes, args: &[Arg<'_>]) -> Error {
        let what = format_go(f, args);
        let (line, col) = self.line_col(self.at);
        let rest = self.s.get(self.last_offset..).unwrap_or(&[]);
        let mut m = format!("line {line} column {col} near \"").into_bytes();
        m.extend_from_slice(&rest[..rest.len().min(2048)]);
        m.extend_from_slice(b"\"");
        m.extend_from_slice(what.as_bytes());
        m.push(b' ');
        if rest.len() > 2048 {
            m.extend_from_slice(format!("(total length {})", rest.len()).as_bytes());
        }
        Error::plain(m)
    }

    fn near(&self, from: usize) -> Error {
        let s = &self.s[from..self.at];
        Error::plain(format_go(
            "near '%-.80s' at line %d",
            &[
                Arg::S(&s[..s.len().min(80)]),
                Arg::I(self.line_col(self.at).0 as i64),
            ],
        ))
    }

    pub fn last_error_as_warn(&mut self) {
        if let Some(e) = self.errs.pop() {
            if e.is_too_deep() {
                self.errs.push(e);
            } else {
                self.warns.push(e);
            }
        }
    }

    /// Counts parentheses. Gives false when there are too many.
    pub fn count_parentheses(&mut self, tok: u16) -> bool {
        if tok == u16::from(b'(') {
            self.depth += 1;
            if self.depth > self.max_depth {
                let n = self.max_depth.to_string();
                let e = errs::ERR_PARSE.with(&[
                    Arg::S(b"parentheses nesting depth exceeds maximum"),
                    Arg::S(n.as_bytes()),
                ]);
                self.errs.push(e.too_deep());
                return false;
            }
        } else if tok == u16::from(b')') && self.depth > 0 {
            self.depth -= 1;
        }
        true
    }

    /// The next part of the text: kind, begin and text.
    pub fn scan(&mut self) -> (u16, usize, Lit<'a>) {
        loop {
            self.skip(is_space);
            let pos = self.at;
            let Some(&c) = self.s.get(pos) else {
                return (k::END, pos, Lit::Part(&[]));
            };
            let op = |this: &mut Self, n: usize, tok: u16| {
                this.at += n;
                (k::OP + tok, pos, Lit::Part(&this.s[pos..pos + n]))
            };
            let next = self.s.get(pos + 1).copied().unwrap_or(0);
            return match c {
                b'X' | b'x' | b'B' | b'b' if next == b'\'' => {
                    self.at += 2;
                    let hex = c.eq_ignore_ascii_case(&b'x');
                    self.skip(|b| {
                        if hex {
                            b.is_ascii_hexdigit()
                        } else {
                            b == b'0' || b == b'1'
                        }
                    });
                    if self.peek() == b'\'' {
                        self.at += 1;
                        (if hex { k::HEX } else { k::BIT }, pos, self.since(pos))
                    } else {
                        (k::INVALID, pos, Lit::Part(&[]))
                    }
                }
                b'N' | b'n' if next == b'\'' => {
                    self.at += 1;
                    (k::CHARSET, pos, Lit::Part(b"utf8"))
                }
                b'0'..=b'9' => self.number(),
                _ if is_ident_char(c) => {
                    self.skip(is_ident_char);
                    (k::IDENT, pos, self.since(pos))
                }
                b'\'' | b'"' => self.string(),
                b'`' => self.quoted(),
                b'@' => self.variable(),
                b'.' => self.dot(),
                b'#' => {
                    self.skip(|b| b != b'\n');
                    continue;
                }
                b'-' => {
                    if next == b'-' && self.s.get(pos + 2).is_none_or(|&b| is_space(b)) {
                        self.skip(|b| b != b'\n');
                        continue;
                    }
                    if next == b'>' {
                        if self.s.get(pos + 2) == Some(&b'>') {
                            self.at += 3;
                            return (k::OP + t::JUSS, pos, Lit::Part(&[]));
                        }
                        self.at += 2;
                        return (k::OP + t::JSS, pos, Lit::Part(&[]));
                    }
                    self.at += 1;
                    (b'-'.into(), pos, self.since(pos))
                }
                b'/' => {
                    self.at += 1;
                    if next == b'*' {
                        match self.comment(pos) {
                            Some(x) => x,
                            None => continue,
                        }
                    } else {
                        (b'/'.into(), pos, self.since(pos))
                    }
                }
                b'*' => {
                    self.at += 1;
                    if self.in_bang_comment && next == b'/' {
                        self.in_bang_comment = false;
                        self.at += 1;
                        continue;
                    }
                    self.identifier_dot = false;
                    (b'*'.into(), pos, self.since(pos))
                }
                b'?' => op(self, 1, t::PARAM_MARKER),
                b'=' => op(self, 1, t::EQ),
                b'|' if next == b'|' => op(self, 2, t::PIPES),
                b'&' if next == b'&' => op(self, 2, t::ANDAND),
                b'&' if next == b'^' => op(self, 2, t::ANDNOT),
                b':' if next == b'=' => op(self, 2, t::ASSIGNMENT_EQ),
                b'<' if next == b'=' && self.s.get(pos + 2) == Some(&b'>') => {
                    op(self, 3, t::NULLEQ)
                }
                b'<' if next == b'=' => op(self, 2, t::LE),
                b'<' if next == b'>' => op(self, 2, t::NEQ_SYNONYM),
                b'<' if next == b'<' => op(self, 2, t::LSH),
                b'>' if next == b'=' => op(self, 2, t::GE),
                b'>' if next == b'>' => op(self, 2, t::RSH),
                b'!' if next == b'=' => op(self, 2, t::NEQ),
                b'\\' if next == b'N' => op(self, 2, t::NULL),
                b'+' | b'>' | b'<' | b'(' | b')' | b'[' | b']' | b';' | b',' | b'&' | b'%'
                | b':' | b'|' | b'!' | b'^' | b'~' | b'\\' | b'{' | b'}' => {
                    self.at += 1;
                    (c.into(), pos, self.since(pos))
                }
                _ => (k::INVALID, pos, Lit::Part(&[])),
            };
        }
    }

    /// Reads a comment from behind its slash. Gives nothing when the text goes on.
    fn comment(&mut self, pos: usize) -> Option<(u16, usize, Lit<'a>)> {
        self.at += 1;
        let mut hint = false;
        let mut star = false;
        match self.byte() {
            b'!' => {
                // The version has five digits.
                if self.s.len() >= self.at + 5
                    && self.s[self.at..self.at + 5].iter().all(|&b| is_digit(b))
                {
                    self.at += 5;
                }
                self.in_bang_comment = true;
                return None;
            }
            b'T' if self.peek() == b'!' => {
                self.at += 1;
                if self.features() {
                    self.in_bang_comment = true;
                    return None;
                }
            }
            b'+' => {
                if takes_hint(self.last[0]) || self.keep_hint {
                    if self.last[1] != t::FOR_KWD || self.last[2] == t::BINDING {
                        hint = true;
                    } else {
                        let e = self.near(pos);
                        self.warns.push(e);
                    }
                } else {
                    self.warns
                        .push(errs::ERR_WARN_OPTIMIZER_HINT_WRONG_POS.plain());
                }
            }
            b'*' => star = true,
            _ => {}
        }
        loop {
            if !star {
                self.skip(|b| b != b'*');
                if self.eof() {
                    break;
                }
            }
            match self.byte() {
                b'/' if hint => {
                    self.last_hint = pos;
                    return Some((k::HINT, pos, self.since(pos)));
                }
                b'/' => return None,
                b => star = b == b'*',
            }
        }
        let e = self.near(pos);
        self.errs.push(e);
        Some((k::END, pos, Lit::Part(&[])))
    }

    /// Reads `[feature,...]` after `/*T!`. Gives whether all are known. Without features, nothing is read.
    fn features(&mut self) -> bool {
        const KNOWN: &[&[u8]] = &[
            b"auto_rand",
            b"auto_id_cache",
            b"auto_rand_base",
            b"clustered_index",
            b"force_inc",
            b"placement",
            b"ttl",
            b"global_index",
            b"pre_split",
            b"auto_presplit",
            b"affinity",
            b"affinity_policy",
            b"region_split",
            b"affinity_table_group",
        ];
        let rest = &self.s[self.at..];
        if rest.first() != Some(&b'[') {
            return true;
        }
        let Some(end) = rest.iter().position(|&b| b == b']') else {
            return true;
        };
        let list = &rest[1..end];
        if !list
            .split(|&b| b == b',')
            .all(|f| !f.is_empty() && f.iter().all(|&b| is_ident_char(b)))
        {
            return true;
        }
        self.at += end + 1;
        list.split(|&b| b == b',').all(|f| KNOWN.contains(&f))
    }

    fn string(&mut self) -> (u16, usize, Lit<'a>) {
        let pos = self.at;
        let quote = self.byte();
        let escapes = !self.mode.has_no_backslash_escapes_mode();
        let mut buf: Vec<u8> = Vec::new();
        let mut copied = self.at;
        loop {
            // Most strings have neither doubled quotes nor backslashes.
            self.skip(|b| b != quote && b != b'\\');
            if self.eof() {
                return (k::INVALID, pos, Lit::Part(&[]));
            }
            let at = self.at;
            self.at += 1;
            if self.s[at] == quote {
                if self.peek() != quote || self.eof() {
                    if copied == pos + 1 {
                        return (k::STRING, pos, Lit::Part(&self.s[copied..at]));
                    }
                    buf.extend_from_slice(&self.s[copied..at]);
                    return (k::STRING, pos, Lit::Own(Str::new_from(buf)));
                }
                buf.extend_from_slice(&self.s[copied..=at]);
                self.at += 1;
                copied = self.at;
            } else if escapes {
                if self.eof() {
                    return (k::INVALID, pos, Lit::Part(&[]));
                }
                buf.extend_from_slice(&self.s[copied..at]);
                let (b, n) = unescape(self.byte());
                buf.extend_from_slice(&b[..n]);
                copied = self.at;
            }
        }
    }

    fn quoted(&mut self) -> (u16, usize, Lit<'a>) {
        let pos = self.at;
        self.at += 1;
        let mut buf: Vec<u8> = Vec::new();
        let mut copied = self.at;
        loop {
            self.skip(|b| b != b'`');
            if self.eof() {
                return (k::INVALID, pos, Lit::Part(&[]));
            }
            let at = self.at;
            self.at += 1;
            if self.peek() != b'`' {
                if copied == pos + 1 {
                    return (k::QUOTED, pos, Lit::Part(&self.s[copied..at]));
                }
                buf.extend_from_slice(&self.s[copied..at]);
                return (k::QUOTED, pos, Lit::Own(Str::new_from(buf)));
            }
            buf.extend_from_slice(&self.s[copied..=at]);
            self.at += 1;
            copied = self.at;
        }
    }

    fn variable(&mut self) -> (u16, usize, Lit<'a>) {
        let pos = self.at;
        self.at += 1;
        let (tok, lit) = self.name_or_string();
        if tok == k::INVALID {
            return (tok, pos, lit);
        }
        if tok != u16::from(b'@') {
            // Also when nothing follows, as in `@ := 1`.
            return (k::AT, pos, lit);
        }
        self.at += 1;
        let rest = &self.s[pos + 2..];
        let prefix = ["global.", "session.", "local."]
            .into_iter()
            .find(|p| rest.len() >= p.len() && equal_fold(&rest[..p.len()], *p))
            .unwrap_or("");
        self.at += prefix.len();
        let (tok, lit) = self.name_or_string();
        match tok {
            k::STRING | k::QUOTED => (
                k::AT_AT,
                pos,
                Lit::Own(concat(&[b"@@", prefix.as_bytes(), lit.bytes()])),
            ),
            k::IDENT => (k::AT_AT, pos, self.since(pos)),
            tok => (tok, pos, lit),
        }
    }

    fn name_or_string(&mut self) -> (u16, Lit<'a>) {
        match self.peek() {
            b'\'' | b'"' => {
                let (tok, _, lit) = self.string();
                (tok, lit)
            }
            b'`' => {
                let (tok, _, lit) = self.quoted();
                (tok, lit)
            }
            c if is_var_char(c) => {
                let pos = self.at;
                self.skip(is_var_char);
                (k::IDENT, self.since(pos))
            }
            // A single character. It is not read, and has no text.
            c => (c.into(), Lit::Part(&[])),
        }
    }

    fn number(&mut self) -> (u16, usize, Lit<'a>) {
        let pos = self.at;
        if self.identifier_dot {
            self.skip(is_ident_char);
            return (k::IDENT, pos, self.since(pos));
        }
        self.at += 1;
        let mut tok = k::INT;
        if self.s[pos] == b'0' {
            let c = self.peek();
            match c {
                b'x' | b'X' | b'b' => {
                    self.at += 1;
                    let from = self.at;
                    self.skip(|b| {
                        if c == b'b' {
                            b == b'0' || b == b'1'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    });
                    // 0x and 0x7fz3 are identifiers.
                    if from == self.at || is_digit(self.peek()) {
                        self.skip(is_ident_char);
                        return (k::IDENT, pos, self.since(pos));
                    }
                    tok = if c == b'b' { k::BIT } else { k::HEX };
                }
                b'.' => return self.float(pos),
                b'B' => {
                    self.skip(is_ident_char);
                    return (k::IDENT, pos, self.since(pos));
                }
                _ => {}
            }
        }
        self.skip(is_digit);
        let c = self.peek();
        if matches!(c, b'.' | b'e' | b'E') {
            return self.float(pos);
        }
        if is_ident_char(c) && !self.eof() {
            self.skip(is_ident_char);
            return (k::IDENT, pos, self.since(pos));
        }
        (tok, pos, self.since(pos))
    }

    fn float(&mut self, pos: usize) -> (u16, usize, Lit<'a>) {
        self.at = pos;
        self.skip(is_digit);
        if self.peek() == b'.' {
            self.at += 1;
            self.skip(is_digit);
        }
        if !matches!(self.peek(), b'e' | b'E') {
            return (k::DEC, pos, self.since(pos));
        }
        self.at += 1;
        if matches!(self.peek(), b'-' | b'+') {
            self.at += 1;
        }
        if is_digit(self.peek()) {
            self.skip(is_digit);
            return (k::FLOAT, pos, self.since(pos));
        }
        // 9est is an identifier.
        self.at = pos;
        self.skip(is_ident_char);
        (k::IDENT, pos, self.since(pos))
    }

    fn dot(&mut self) -> (u16, usize, Lit<'a>) {
        let pos = self.at;
        self.at += 1;
        if !self.identifier_dot && is_digit(self.peek()) {
            let (tok, pos, lit) = self.float(pos);
            return (if tok == k::IDENT { k::INVALID } else { tok }, pos, lit);
        }
        (b'.'.into(), pos, self.since(pos))
    }

    /// The character set that an introducer as _latin1 names.
    fn introducer(lit: &Lit<'a>) -> Option<&'static str> {
        let s = lit.bytes().strip_prefix(b"_")?;
        charset::charset_info(s).map(|c| c.0)
    }

    /// The terminal of an identifier when it is a key word.
    pub fn key_word(&mut self, lit: &[u8], offset: usize) -> Option<u16> {
        // What is before or after a point is a name.
        if self.peek() == b'.' {
            return None;
        }
        let before = self.s[..offset].iter().rev().find(|&&b| b != b' ');
        if before == Some(&b'.') {
            return None;
        }
        let w = upper_word::<{ tokens::WORDS_LONGEST }>(lit)
            .and_then(|b| find_word(&tokens::WORDS, &b[..lit.len()]));
        let mut call = self.peek() == b'(';
        if !call && self.mode.has_ignore_space_mode() {
            self.skip(is_space);
            call = self.peek() == b'(';
        }
        let [plain, function, window] = w?;
        if call && function != NONE {
            return Some(function);
        }
        if plain != NONE {
            return Some(plain);
        }
        (self.window_functions && window != NONE).then_some(window)
    }

    /// The terminal of what was scanned, without its value.
    fn terminal(&mut self, tok: u16, lit: &Lit<'a>, pos: usize) -> u16 {
        match tok {
            k::IDENT => {
                if Self::introducer(lit).is_some() {
                    return t::UNDERSCORE_CS;
                }
                self.key_word(lit.bytes(), pos).unwrap_or(t::IDENTIFIER)
            }
            tok => simple(tok),
        }
    }

    /// The next terminals, without going on.
    fn ahead<const N: usize>(&mut self) -> [u16; N] {
        let at = self.at;
        let out = std::array::from_fn(|_| {
            let (tok, pos, lit) = self.scan();
            self.terminal(tok, &lit, pos)
        });
        self.at = at;
        out
    }

    /// The next token.
    pub fn lex(&mut self) -> Token<'a> {
        let (kind, mut offset, mut lit) = self.scan();
        self.last_offset = offset;
        let mut value = None;
        if (kind == u16::from(b'(') || kind == u16::from(b')')) && !self.count_parentheses(kind) {
            return Token {
                tok: t::INVALID,
                offset,
                lit,
                value,
            };
        }
        self.last = [NONE, self.last[0], self.last[1]];
        let mut tok;
        if kind == k::IDENT {
            if let Some(cs) = Self::introducer(&lit) {
                return Token {
                    tok: t::UNDERSCORE_CS,
                    offset,
                    lit: Lit::Part(cs.as_bytes()),
                    value,
                };
            }
            tok = t::IDENTIFIER;
            if let Some(w) = self.key_word(lit.bytes(), offset) {
                tok = w;
                self.last[0] = w;
            }
        } else {
            tok = simple(kind);
        }
        let two = |this: &mut Self, lit: &mut Lit<'a>, offset: &mut usize, n: usize| {
            for _ in 0..n {
                let (_, pos, l) = this.scan();
                *lit = Lit::Own(concat(&[lit.bytes(), b" ", l.bytes()]));
                *offset = pos;
            }
            this.last_offset = *offset;
        };
        match tok {
            t::FULL => {
                // FULL alone can be a name, also before JOIN.
                if self.ahead() == [t::OUTER, t::JOIN] {
                    tok = t::FULL_JOIN_TYPE;
                    self.last[0] = tok;
                }
            }
            t::STRING_LIT if self.mode.has_ansi_quotes_mode() && self.s[offset] == b'"' => {
                tok = t::IDENTIFIER
            }
            t::PIPES if !self.mode.has_pipes_as_concat_mode() => {
                return Token {
                    tok: t::PIPES_AS_OR,
                    offset,
                    lit,
                    value,
                };
            }
            t::NOT if self.mode.has_high_not_precedence_mode() => {
                return Token {
                    tok: t::NOT2,
                    offset,
                    lit,
                    value,
                };
            }
            t::AS_ | t::MEMBER if self.ahead() == [t::OF] => {
                two(self, &mut lit, &mut offset, 1);
                tok = if tok == t::AS_ { t::ASOF } else { t::MEMBEROF };
                self.last[0] = tok;
                return Token {
                    tok,
                    offset,
                    lit,
                    value,
                };
            }
            t::TO => {
                let next = match self.ahead() {
                    [t::TIMESTAMP_TYPE, t::STRING_LIT] => t::TO_TIMESTAMP,
                    [t::TSO_TYPE, t::INT_LIT] => t::TO_TSO,
                    _ => NONE,
                };
                if next != NONE {
                    two(self, &mut lit, &mut offset, 1);
                    self.last[0] = next;
                    return Token {
                        tok: next,
                        offset,
                        lit,
                        value,
                    };
                }
            }
            t::OPTIONALLY if self.ahead() == [t::ENCLOSED, t::BY] => {
                two(self, &mut lit, &mut offset, 2);
                self.last[0] = t::OPTIONALLY_ENCLOSED_BY;
                return Token {
                    tok: self.last[0],
                    offset,
                    lit,
                    value,
                };
            }
            _ => {}
        }
        match tok {
            t::INT_LIT => (tok, value) = self.int(&lit),
            t::DEC_LIT => value = Some(Value::Decimal(decimal(lit.bytes()))),
            t::FLOAT_LIT => match parse_float(lit.bytes()) {
                Some(x) => value = Some(Value::Float(x)),
                None => {
                    self.errs.push(
                        errs::ERR_ILLEGAL_VALUE_FOR_TYPE
                            .with(&[Arg::S(b"double"), Arg::S(lit.bytes())]),
                    );
                    tok = t::INVALID;
                }
            },
            t::HEX_LIT => match hex(lit.bytes()) {
                Ok(b) => value = Some(Value::Hex(b)),
                Err(e) => {
                    let e = self.errorf("hex literal: %v", &[Arg::S(e.as_bytes())]);
                    self.errs.push(e);
                    tok = t::INVALID;
                }
            },
            t::BIT_LIT => value = Some(Value::Bit(bit(lit.bytes()))),
            t::IDENTIFIER | QUOTED => {
                tok = t::IDENTIFIER;
                self.identifier_dot = self.peek() == b'.';
                if let (Cow::Owned(s), Some(first)) = valid_utf8(lit.bytes()) {
                    self.warns.push(
                        errs::ERR_INVALID_CHARACTER_STRING
                            .with(&[Arg::S(b"utf8mb4"), Arg::S(format!("{first:X}").as_bytes())]),
                    );
                    lit = Lit::Own(Str::new_from(s.as_str()));
                }
            }
            _ => {}
        }
        Token {
            tok,
            offset,
            lit,
            value,
        }
    }

    fn int(&mut self, lit: &Lit<'a>) -> (u16, Option<Value>) {
        let mut n = 0u64;
        for c in lit.bytes() {
            match n
                .checked_mul(10)
                .and_then(|n| n.checked_add(u64::from(c - b'0')))
            {
                Some(x) => n = x,
                None => return (t::DEC_LIT, Some(Value::Decimal(decimal(lit.bytes())))),
            }
        }
        (
            t::INT_LIT,
            Some(i64::try_from(n).map_or(Value::Uint(n), Value::Int)),
        )
    }

    /// Where the text of the statement is that has just ended.
    pub fn stmt_text(&mut self) -> (usize, usize) {
        let mut end = self.at;
        if end > 0 && self.s[end - 1] == b'\n' {
            end -= 1;
        }
        if self.s.get(self.stmt_start) == Some(&b'\n') {
            self.stmt_start += 1;
        }
        let start = self.stmt_start.min(end);
        self.stmt_start = end;
        (start, end)
    }
}

/// The terminal of a part of the text that is not an identifier.
pub(crate) fn simple(tok: u16) -> u16 {
    match tok {
        0..=127 => match CHARS[tok as usize] {
            NONE => t::INVALID,
            t => t,
        },
        k::IDENT => t::IDENTIFIER,
        k::QUOTED => QUOTED,
        k::INT => t::INT_LIT,
        k::FLOAT => t::FLOAT_LIT,
        k::DEC => t::DEC_LIT,
        k::HEX => t::HEX_LIT,
        k::BIT => t::BIT_LIT,
        k::STRING => t::STRING_LIT,
        k::AT => t::SINGLE_AT_IDENTIFIER,
        k::AT_AT => t::DOUBLE_AT_IDENTIFIER,
        k::HINT => t::HINT_COMMENT,
        k::CHARSET => t::UNDERSCORE_CS,
        k::OP.. => tok - k::OP,
        _ => t::INVALID,
    }
}

/// The number that TiDB has for what was scanned. It is part of one message.
pub(crate) fn token_code(tok: u16) -> u32 {
    if tok < 128 {
        tok.into()
    } else {
        tokens::CODES
            .get(simple(tok) as usize)
            .copied()
            .unwrap_or(0)
    }
}

/// A decimal number without needless zeros before the point.
fn decimal(s: &[u8]) -> Box<str> {
    let (int, frac) = match s.iter().position(|&b| b == b'.') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, &[][..]),
    };
    let zeros = int.iter().take_while(|&&b| b == b'0').count();
    let int = &int[zeros..];
    let mut out = String::with_capacity(int.len() + frac.len() + 2);
    if int.is_empty() {
        out.push('0');
    }
    out.extend(int.iter().map(|&b| char::from(b)));
    if !frac.is_empty() {
        out.push('.');
        out.extend(frac.iter().map(|&b| char::from(b)));
    }
    out.into()
}

fn parse_float(s: &[u8]) -> Option<f64> {
    let x: f64 = std::str::from_utf8(s).ok()?.parse().ok()?;
    x.is_finite().then_some(x)
}

fn hex(s: &[u8]) -> Result<Box<[u8]>, String> {
    let digits = if s[0] == b'0' {
        match s.strip_prefix(b"0x") {
            Some(d) => d,
            None => {
                return Err(format!(
                    "invalid hexadecimal format {}",
                    String::from_utf8_lossy(s)
                ));
            }
        }
    } else {
        let d = &s[2..s.len() - 1];
        if d.len() % 2 != 0 {
            return Err(format!(
                "invalid hexadecimal format, must even numbers, but {}",
                d.len()
            ));
        }
        d
    };
    let digit = |c: u8| char::from(c).to_digit(16).unwrap_or(0) as u8;
    let (first, rest) = digits.split_at(digits.len() % 2);
    Ok(first
        .iter()
        .map(|&c| digit(c))
        .chain(
            rest.as_chunks::<2>()
                .0
                .iter()
                .map(|p| digit(p[0]) << 4 | digit(p[1])),
        )
        .collect())
}

fn bit(s: &[u8]) -> Box<[u8]> {
    let digits = if s[0] == b'0' {
        &s[2..]
    } else {
        &s[2..s.len() - 1]
    };
    digits
        .rchunks(8)
        .rev()
        .map(|c| c.iter().fold(0, |n, b| n << 1 | (b - b'0')))
        .collect()
}

/// States of the value in SET_VAR(name = value), the only place where a hint can have a number with a point.
#[derive(Clone, Copy, PartialEq)]
enum SetVar {
    None,
    Word,
    Open,
    Name,
    Value,
    Sign,
}

/// The lexer of the text in `/*+ ... */`.
pub(crate) struct HintLexer<'a> {
    pub lexer: Lexer<'a>,
    state: SetVar,
}

impl<'a> HintLexer<'a> {
    pub fn new(lexer: Lexer<'a>) -> Self {
        Self {
            lexer,
            state: SetVar::None,
        }
    }

    pub fn errorf(&self, f: impl Bytes, args: &[Arg<'_>]) -> Error {
        let inner = self.lexer.errorf(f, args);
        errs::ERR_PARSE.with(&[
            Arg::S(b"Optimizer hint syntax error at"),
            Arg::S(inner.message()),
        ])
    }

    fn step(&mut self, tok: u16) {
        let c = |c: u8| tokens::HINT_CHARS[c as usize] == tok;
        self.state = match self.state {
            SetVar::None | SetVar::Word if tok == h::HINT_SET_VAR => SetVar::Word,
            SetVar::Word if c(b'(') => SetVar::Open,
            SetVar::Open if !(c(b')') || c(b',') || c(b'=') || tok == h::EOF) => SetVar::Name,
            SetVar::Name if c(b'=') => SetVar::Value,
            SetVar::Value if c(b'+') || c(b'-') => SetVar::Sign,
            _ => SetVar::None,
        };
    }

    pub fn lex(&mut self) -> (u16, Lit<'a>, u64) {
        let (kind, pos, lit) = self.lexer.scan();
        self.lexer.last_offset = pos;
        if !self.lexer.count_parentheses(kind) {
            return (h::HINT_INVALID, lit, 0);
        }
        let mut number = 0;
        let value = matches!(self.state, SetVar::Value | SetVar::Sign);
        let what = match kind {
            k::INT => match std::str::from_utf8(lit.bytes())
                .ok()
                .and_then(|s| s.parse().ok())
            {
                Some(n) => {
                    number = n;
                    Ok(h::HINT_INT_LIT)
                }
                None => {
                    self.lexer.errs.push(
                        errs::ERR_WARN_OPTIMIZER_HINT_INVALID_INTEGER.with(&[Arg::S(lit.bytes())]),
                    );
                    self.step(h::HINT_INVALID);
                    return (h::HINT_INVALID, lit, 0);
                }
            },
            k::AT => Ok(h::HINT_SINGLE_AT_IDENTIFIER),
            k::IDENT => {
                let w = upper_word::<{ tokens::HINT_WORDS_LONGEST }>(lit.bytes())
                    .and_then(|b| find_word(&tokens::HINT_WORDS, &b[..lit.bytes().len()]));
                Ok(w.unwrap_or(h::HINT_IDENTIFIER))
            }
            k::STRING if self.lexer.mode.has_ansi_quotes_mode() && self.lexer.s[pos] == b'"' => {
                Ok(h::HINT_IDENTIFIER)
            }
            k::STRING => Ok(h::HINT_STRING_LIT),
            k::BIT if lit.bytes().starts_with(b"0b") => Ok(h::HINT_IDENTIFIER),
            k::BIT => Err("bit-value literal"),
            k::HEX if lit.bytes().starts_with(b"0x") => Ok(h::HINT_IDENTIFIER),
            k::HEX => Err("hexadecimal literal"),
            k::QUOTED => Ok(h::HINT_IDENTIFIER),
            k::FLOAT | k::DEC if value => Ok(h::HINT_NUMERIC_LIT),
            k::FLOAT => Err("floating point number"),
            k::DEC => Err("decimal number"),
            0..=127 if tokens::HINT_CHARS[kind as usize] == NONE => Ok(h::HINT_INVALID),
            0..=127 => Ok(tokens::HINT_CHARS[kind as usize]),
            _ if kind == k::OP + t::EQ => Ok(tokens::HINT_CHARS[b'=' as usize]),
            _ => Err("unknown token"),
        };
        let tok = what.unwrap_or_else(|what| {
            let code = i64::from(token_code(kind));
            self.lexer
                .errs
                .push(errs::ERR_WARN_OPTIMIZER_HINT_INVALID_TOKEN.with(&[
                    Arg::S(what.as_bytes()),
                    Arg::S(lit.bytes()),
                    Arg::I(code),
                ]));
            h::HINT_INVALID
        });
        self.step(tok);
        (tok, lit, number)
    }
}
