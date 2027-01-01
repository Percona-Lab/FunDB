//! Reads the clauses that the parser gives as texts, see `fundb_parser::MARK`.

use crate::ddl::rewrite::{Kind, Token, tokens};
use crate::ddl::stored::parsed;
use crate::error::error;
use fundb_engine::{Error, Result};
use fundb_parser::{Expr as Ast, MARK, Value};
use fundb_store::{Arena, Value as Constant, decimal};

/// The text of a clause, if `e` stands for one.
pub fn marked(e: &Ast) -> Option<&str> {
    match e {
        Ast::Value(v) => match v.value() {
            Value::Str(s) => std::str::from_utf8(s.as_bytes()).ok()?.strip_prefix(MARK),
            _ => None,
        },
        _ => None,
    }
}

/// How many rows a LIMIT leaves out, and how many it takes then.
pub fn limit(text: &str) -> Result<(u64, u64)> {
    let mut c = Clause::new(text);
    c.expect(&["LIMIT"])?;
    let n = c.number()?;
    let out = match () {
        _ if c.sign(b',') => (n, c.number()?),
        _ if c.accept(&["OFFSET"]) => (c.number()?, n),
        _ => (0, n),
    };
    match c.is_done() {
        true => Ok(out),
        false => Err(c.syntax()),
    }
}

pub struct Clause<'s> {
    text: &'s str,
    tokens: Vec<Token<'s>>,
    at: usize,
}

impl<'s> Clause<'s> {
    pub fn new(text: &'s str) -> Self {
        Clause {
            text,
            tokens: tokens(text.as_bytes(), false, false),
            at: 0,
        }
    }

    pub fn is_done(&self) -> bool {
        self.at == self.tokens.len()
    }

    /// Goes on if these words are next.
    pub fn accept(&mut self, words: &[&str]) -> bool {
        let next = self.tokens[self.at..].iter();
        let is =
            self.at + words.len() <= self.tokens.len() && next.zip(words).all(|(t, w)| t.is(w));
        self.at += if is { words.len() } else { 0 };
        is
    }

    pub fn expect(&mut self, words: &[&str]) -> Result<()> {
        match self.accept(words) {
            true => Ok(()),
            false => Err(self.syntax()),
        }
    }

    pub fn sign(&mut self, c: u8) -> bool {
        let is = self.tokens.get(self.at).is_some_and(|t| t.is_sign(c));
        self.at += is as usize;
        is
    }

    pub fn expect_sign(&mut self, c: u8) -> Result<()> {
        match self.sign(c) {
            true => Ok(()),
            false => Err(self.syntax()),
        }
    }

    pub fn name(&mut self) -> Result<String> {
        let Some(t) = self.tokens.get(self.at) else {
            return Err(self.syntax());
        };
        let text = String::from_utf8_lossy(t.text);
        let name = match t.kind {
            Kind::Word => text.into_owned(),
            Kind::Name => text[1..text.len().max(2) - 1].replace("``", "`"),
            _ => return Err(self.syntax()),
        };
        self.at += 1;
        Ok(name)
    }

    /// A text, a number or NULL.
    pub fn constant<'a>(&mut self, arena: &'a Arena) -> Result<Constant<'a>> {
        if self.accept(&["NULL"]) {
            return Ok(Constant::NULL);
        }
        let is_number = |t: &Token| {
            let sign = matches!(t.text, b"-" | b"+" | b".");
            sign || t.text.first().is_some_and(u8::is_ascii_digit)
        };
        let from = self.at;
        while self.tokens.get(self.at).is_some_and(is_number) {
            self.at += 1;
        }
        let text = self.since(from);
        if text.is_empty() {
            return Ok(Constant::string(arena.copy(self.string()?.as_bytes())?));
        }
        decimal::parse(text.as_bytes(), arena).ok_or_else(|| self.syntax())
    }

    pub fn number(&mut self) -> Result<u64> {
        let text = self.tokens.get(self.at).map_or(&b""[..], |t| t.text);
        let n = std::str::from_utf8(text).ok().and_then(|t| t.parse().ok());
        self.at += n.is_some() as usize;
        n.ok_or_else(|| self.syntax())
    }

    /// A text in quotes, as it is written.
    pub fn string(&mut self) -> Result<String> {
        let from = self.at;
        self.accept(&["_utf8mb4"]);
        if self
            .tokens
            .get(self.at)
            .is_none_or(|t| t.kind != Kind::Text)
        {
            self.at = from;
            return Err(self.syntax());
        }
        self.at += 1;
        match parsed(self.since(from))? {
            Ast::Value(v) => Ok(String::from_utf8_lossy(v.get_string()).into_owned()),
            _ => Err(self.syntax()),
        }
    }

    /// Where it is, for `since`.
    pub fn place(&self) -> usize {
        self.at
    }

    pub fn back(&mut self, place: usize) {
        self.at = place;
    }

    /// The text from a place to here.
    pub fn since(&self, place: usize) -> &'s str {
        let of = |i: usize| self.tokens.get(i).map_or(self.text.len(), |t| t.at);
        self.text[of(place)..of(self.at)].trim()
    }

    /// The text up to one of the words that is not in parentheses, or to a comma.
    pub fn until(&mut self, words: &[&str]) -> &'s str {
        let (from, mut depth) = (self.at, 0);
        while let Some(t) = self.tokens.get(self.at) {
            let ends = t.is_one(words) || t.is_sign(b',') || t.is_sign(b')');
            if depth == 0 && ends {
                break;
            }
            depth += t.is_sign(b'(') as i32 - t.is_sign(b')') as i32;
            self.at += 1;
        }
        self.since(from)
    }

    pub fn syntax(&self) -> Error {
        let from = self.tokens.get(self.at).map_or(self.text.len(), |t| t.at);
        syntax(&format!("{})", &self.text[from..]))
    }
}

/// The error for a text that should not be there.
pub fn syntax(near: &str) -> Error {
    let text = format!(
        "You have an error in your SQL syntax; check the manual that corresponds to your \
         MySQL server version for the right syntax to use near '{near}' at line 1"
    );
    error(1064, text)
}
