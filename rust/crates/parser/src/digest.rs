//! Statements without their values, and the hash of that, to count statements of one kind together.

use std::fmt;

use sha2::{Digest as _, Sha256};

use crate::base::{Str, to_lower};
use crate::lexer::{Lexer, k};
use crate::tokens::t;
use crate::{SqlMode, charset};

/// What becomes of the values in a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redact {
    /// The statement stays as it is.
    Off,
    /// Values become question marks, lists of values three points.
    On,
    /// Values stay, in angle marks.
    Marker,
}

/// The hash of a normalized statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest(pub [u8; 32]);

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// The hash of a statement, the same for all statements that differ only in values.
pub fn digest_hash(sql: &[u8]) -> Digest {
    normalize_digest(sql).1
}

/// The hash of a statement that normalize has made.
pub fn digest_normalized(normalized: &[u8]) -> Digest {
    Digest(Sha256::digest(normalized).into())
}

pub fn normalize(sql: &[u8], redact: Redact) -> Vec<u8> {
    if redact == Redact::Off {
        return sql.to_vec();
    }
    run(sql, redact, false, false, false)
}

/// Normalizes for plan bindings: `IN (?)` becomes `IN (...)`, or the other way round for a replay.
pub fn normalize_for_binding(sql: &[u8], replay: bool) -> Vec<u8> {
    run(sql, Redact::On, false, true, replay)
}

/// Normalizes and keeps optimizer hints.
pub fn normalize_keep_hint(sql: &[u8]) -> Vec<u8> {
    run(sql, Redact::On, true, false, false)
}

pub fn normalize_digest(sql: &[u8]) -> (Vec<u8>, Digest) {
    let s = run(sql, Redact::On, false, false, false);
    let d = digest_normalized(&s);
    (s, d)
}

pub fn normalize_digest_for_binding(sql: &[u8]) -> (Vec<u8>, Digest) {
    let s = run(sql, Redact::On, false, true, false);
    let d = digest_normalized(&s);
    (s, d)
}

/// A question mark that stands for a value.
const VALUE: u16 = u16::MAX;
/// Three points that stand for a list of values.
const LIST: u16 = u16::MAX - 1;
const WORD: u16 = k::OP;

struct Token {
    tok: u16,
    lit: Str,
}

impl Token {
    fn is(&self, s: &str) -> bool {
        self.lit.as_bytes() == s.as_bytes()
    }

    fn generic(&self) -> bool {
        self.tok == VALUE || self.tok == LIST
    }
}

struct Digester<'a> {
    lexer: Lexer<'a>,
    tokens: Vec<Token>,
}

fn run(sql: &[u8], redact: Redact, keep_hint: bool, binding: bool, replay: bool) -> Vec<u8> {
    let mut lexer = Lexer::new(sql, SqlMode::default());
    lexer.window_functions = false;
    lexer.keep_hint = keep_hint;
    let mut d = Digester {
        lexer,
        tokens: Vec::with_capacity(32),
    };
    loop {
        let (tok, at, lit) = d.lexer.scan();
        if tok == k::INVALID || at == sql.len() || at + 1 == sql.len() && sql[at] == b';' {
            break;
        }
        // Long strings are not looked at, only replaced.
        let long = tok == k::STRING && lit.bytes().len() > 16 && redact != Redact::Marker;
        let mut cur = Token {
            tok,
            lit: if long {
                Str::new()
            } else {
                to_lower(lit.bytes())
            },
        };
        if !keep_hint && d.skip_hint(&mut cur) {
            continue;
        }
        d.reduce_value(&mut cur, redact, binding);
        if replay {
            d.shorten(
                5,
                |t| t[0].is("in") && t[1].is("(") && t[2..].iter().all(|x| x.is(".")),
                &cur,
                3,
                VALUE,
                "?",
            );
        } else if binding {
            d.shorten(
                3,
                |t| t[0].is("in") && t[1].is("(") && t[2].tok == VALUE,
                &cur,
                1,
                LIST,
                "...",
            );
            d.shorten(
                6,
                |t| {
                    t[0].is("in")
                        && t[1].is("(")
                        && t[2].is("row")
                        && t[3].is("(")
                        && t[4].generic()
                        && t[5].is(")")
                },
                &cur,
                4,
                LIST,
                "...",
            );
        }
        if cur.tok == k::IDENT {
            if cur
                .lit
                .as_bytes()
                .strip_prefix(b"_")
                .is_some_and(|s| charset::supported(s).is_ok())
            {
                cur.tok = k::CHARSET;
            } else if let Some(w) = d.lexer.key_word(cur.lit.as_bytes(), at)
                && w != t::BUILTIN_FTS_MATCH_WORD
            {
                cur.tok = WORD + w;
            }
        }
        d.tokens.push(cur);
    }
    let mut out = Vec::with_capacity(sql.len().min(4096));
    for (i, t) in d.tokens.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        match t.tok {
            k::AT => {
                out.push(b'@');
                out.extend_from_slice(t.lit.as_bytes());
            }
            k::CHARSET => out.extend_from_slice(b"(_charset)"),
            k::IDENT | k::QUOTED => {
                out.push(b'`');
                out.extend_from_slice(t.lit.as_bytes());
                out.push(b'`');
            }
            _ => out.extend_from_slice(t.lit.as_bytes()),
        }
    }
    out
}

fn is_number(tok: u16) -> bool {
    matches!(tok, k::INT | k::DEC | k::FLOAT | k::HEX)
}

/// A token as Str, for short constants.
fn short(tok: u16, s: &'static str) -> Token {
    Token {
        tok,
        lit: Str::from_static(s),
    }
}

impl Digester<'_> {
    /// The last n tokens, or none when there are fewer.
    fn back(&self, n: usize) -> &[Token] {
        self.tokens
            .len()
            .checked_sub(n)
            .map_or(&[], |from| &self.tokens[from..])
    }

    fn pop(&mut self, n: usize) {
        self.tokens.truncate(self.tokens.len().saturating_sub(n));
    }

    /// Replaces the last tokens before a closing parenthesis when the last n ones are as wanted.
    fn shorten(
        &mut self,
        n: usize,
        wanted: impl Fn(&[Token]) -> bool,
        cur: &Token,
        pop: usize,
        tok: u16,
        lit: &'static str,
    ) {
        let last = self.back(n);
        if cur.is(")") && !last.is_empty() && wanted(last) {
            self.pop(pop);
            self.tokens.push(short(tok, lit));
        }
    }

    /// Leaves out `USE INDEX (...)` and the like. STRAIGHT_JOIN becomes JOIN.
    fn skip_hint(&mut self, cur: &mut Token) -> bool {
        if cur.tok == k::HINT {
            return false;
        }
        if cur.is("index")
            && self
                .back(1)
                .first()
                .is_some_and(|t| t.is("force") || t.is("use") || t.is("ignore"))
        {
            loop {
                let (tok, _, lit) = self.lexer.scan();
                if tok == k::END && self.lexer.at >= self.lexer.s.len() || tok == k::INVALID {
                    return false;
                }
                if lit.bytes() == b")" {
                    self.pop(1);
                    return true;
                }
            }
        }
        if cur.is("straight_join") {
            cur.lit = Str::from_static("join");
        }
        false
    }

    fn reduce_value(&mut self, cur: &mut Token, redact: Redact, binding: bool) {
        let value = is_number(cur.tok)
            || matches!(cur.tok, k::STRING | k::BIT)
            || cur.tok == WORD + t::PARAM_MARKER
            || cur.is("*")
            || cur.tok == WORD + t::NULL
            || cur.tok == k::IDENT && cur.is("null");
        if !value {
            return;
        }
        if redact == Redact::Marker && !binding {
            if !cur.is("?") && !cur.is("*") {
                cur.lit = marked(cur.lit.as_bytes());
            }
            return;
        }
        if cur.is("*") {
            // count(*) becomes count(?).
            if self.back(1).first().is_some_and(|t| t.is("(")) {
                *cur = short(VALUE, "?");
            }
            return;
        }
        if is_number(cur.tok) && self.after_sign() {
            self.pop(1);
        }
        if let [a, b] = self.back(2)
            && a.generic()
            && b.is(",")
        {
            self.pop(2);
            *cur = short(LIST, "...");
            return;
        }
        let pop = match self.back(4) {
            // _charset ?, _charset ?
            [a, b, c, d] if d.tok == k::CHARSET && b.generic() && c.is(",") => {
                3 + usize::from(a.tok == k::CHARSET)
            }
            // (?), (?
            [a, b, c, d] if a.generic() && b.is(")") && c.is(",") && d.is("(") => 4,
            _ => 0,
        };
        if pop > 0 {
            self.pop(pop);
            *cur = short(LIST, "...");
            return;
        }
        // in (row(?), row(?
        if binding
            && let [a, b, c, d, e, f, g, h, i] = self.back(9)
            && a.is("in")
            && b.is("(")
            && c.is("row")
            && d.is("(")
            && e.generic()
            && f.is(")")
            && g.is(",")
            && h.is("row")
            && i.is("(")
        {
            self.pop(5);
            *cur = short(LIST, "...");
            return;
        }
        if cur.tok == k::INT && self.after_by() {
            return;
        }
        *cur = short(VALUE, "?");
    }

    /// A number with a sign comes, and the sign is not an operator between two values.
    fn after_sign(&self) -> bool {
        let Some(sign) = self.tokens.last() else {
            return false;
        };
        if !sign.is("-") && !sign.is("+") {
            return false;
        }
        match self.back(2).first() {
            None => true,
            Some(t) => [
                "(", ",", "+", "-", ">=", "is", "<=", "=", "<", ">", "select",
            ]
            .iter()
            .any(|s| t.is(s)),
        }
    }

    /// The number is a column in ORDER BY or GROUP BY.
    fn after_by(&self) -> bool {
        let mut n = self.tokens.len();
        while n >= 2 && self.tokens[n - 1].is(",") {
            n -= 2;
        }
        if n >= 2 && self.tokens[n - 1].is("(") {
            n -= 1;
        }
        n >= 2
            && self.tokens[n - 1].is("by")
            && (self.tokens[n - 2].is("order") || self.tokens[n - 2].is("group"))
    }
}

fn marked(s: &[u8]) -> Str {
    let mut out = String::with_capacity(s.len() + 6);
    out.push('‹');
    let mut add = |c: char| {
        if c == '‹' || c == '›' {
            out.push(c);
        }
        out.push(c);
    };
    for c in s.utf8_chunks() {
        c.valid().chars().for_each(&mut add);
        c.invalid()
            .iter()
            .for_each(|_| add(char::REPLACEMENT_CHARACTER));
    }
    out.push('›');
    Str::new_from(out.as_str())
}
