//! What MySQL and MariaDB have and the grammar does not: the parser gets other terminals for it,
//! with its text in strings that begin with `MARK`.
//!
//! | In the statement | For the parser |
//! |---|---|
//! | `JSON_VALUE(d, p RETURNING ...)` | `JSON_VALUE(d, p, 'RETURNING ...')` |
//! | `JSON_TABLE(d, p COLUMNS (...)) t` | `LATERAL (SELECT JSON_TABLE(d, 'p COLUMNS (...)')) t` |
//! | `a IS NOT JSON ARRAY` | `a <> 'JSON ARRAY'` |
//! | `a SOUNDS LIKE b` | `a = 'SOUNDS' = b` |

use crate::base::Str;
use crate::lexer::{Lexer, Lit, Token};
use crate::tokens::t;
use std::collections::VecDeque;

/// The first character of a text that nobody wrote.
pub const MARK: char = '\u{1}';

/// Terminals that take the place of a part of the text.
struct Cut {
    from: usize,
    to: usize,
    tokens: Vec<(u16, String)>,
}

#[derive(Default)]
pub(crate) struct Extra<'a> {
    /// From left to right.
    cuts: VecDeque<Cut>,
    /// What comes before the rest of the text.
    next: VecDeque<Token<'a>>,
}

fn sign(c: u8) -> (u16, String) {
    (crate::lexer::simple(c.into()), (c as char).to_string())
}

fn marked(s: &[u8]) -> (u16, String) {
    (
        t::STRING_LIT,
        format!("{MARK}{}", String::from_utf8_lossy(s).trim()),
    )
}

impl<'a> Extra<'a> {
    pub fn lex(&mut self, lexer: &mut Lexer<'a>) -> Token<'a> {
        if let Some(t) = self.next.pop_front() {
            return t;
        }
        let token = lexer.lex();
        let word = |w: &str| token.lit.bytes().eq_ignore_ascii_case(w.as_bytes());
        match token.tok {
            t::IDENTIFIER if token.lit.bytes().len() == 10 => {
                if word("json_value") {
                    self.value(lexer);
                } else if word("json_table") {
                    self.table(lexer, token.offset);
                }
            }
            t::IS => self.is_json(lexer, token.offset),
            t::IDENTIFIER if word("sounds") => {
                let (words, end) = words::<1>(lexer);
                if words[0].eq_ignore_ascii_case(b"LIKE") {
                    let is = |tok, s: &str| (tok, s.to_string());
                    let tokens = vec![is(t::EQ, "="), marked(b"SOUNDS"), is(t::EQ, "=")];
                    self.cut(token.offset, end, tokens);
                }
            }
            _ => {}
        }
        match self.cuts.front() {
            Some(c) if token.offset >= c.from => {}
            _ => return token,
        }
        let Some(c) = self.cuts.pop_front() else {
            return token;
        };
        lexer.at = c.to;
        self.next.extend(c.tokens.into_iter().map(|(tok, s)| Token {
            tok,
            offset: token.offset,
            lit: Lit::Own(Str::from(&*s)),
            value: None,
        }));
        self.next.pop_front().unwrap_or(token)
    }

    /// Cuts inside each other are made from the outside, so a new one comes before the others.
    fn cut(&mut self, from: usize, to: usize, tokens: Vec<(u16, String)>) {
        let at = self.cuts.iter().take_while(|c| c.from <= from).count();
        self.cuts.insert(at, Cut { from, to, tokens });
    }

    fn value(&mut self, lexer: &mut Lexer<'a>) {
        let Some(call) = Call::read(lexer) else {
            return;
        };
        if let Some(from) = call.options {
            let clause = marked(&lexer.s[from..call.end]);
            self.cut(from, call.end, vec![sign(b','), clause]);
        }
    }

    fn table(&mut self, lexer: &mut Lexer<'a>, at: usize) {
        let Some(Call {
            comma: Some(comma),
            end,
            ..
        }) = Call::read(lexer)
        else {
            return;
        };
        let word = |tok, s: &str| (tok, s.to_string());
        let begin = vec![
            word(t::LATERAL, "LATERAL"),
            sign(b'('),
            word(t::SELECT_KWD, "SELECT"),
            word(t::IDENTIFIER, "json_table"),
        ];
        let behind = lexer.at;
        self.cut(at, behind, begin);
        let spec = marked(&lexer.s[comma + 1..end]);
        self.cut(
            comma,
            end + 1,
            vec![sign(b','), spec, sign(b')'), sign(b')')],
        );
    }

    fn is_json(&mut self, lexer: &mut Lexer<'a>, at: usize) {
        let from = lexer.at;
        let (words, mut end) = words::<2>(lexer);
        let is = |s: &[u8], w: &str| s.eq_ignore_ascii_case(w.as_bytes());
        let not = is(words[0], "NOT");
        if !is(words[not as usize], "JSON") {
            return;
        }
        lexer.at = if not { end } else { from };
        if !not {
            end = self::words::<1>(lexer).1;
            lexer.at = end;
        }
        let begin = end;
        let (kind, after) = self::words::<1>(lexer);
        if ["VALUE", "SCALAR", "ARRAY", "OBJECT"]
            .iter()
            .any(|w| is(kind[0], w))
        {
            (lexer.at, end) = (after, after);
        }
        let (with, after) = self::words::<2>(lexer);
        if (is(with[0], "WITH") || is(with[0], "WITHOUT")) && is(with[1], "UNIQUE") {
            (lexer.at, end) = (after, after);
            let (keys, after) = self::words::<1>(lexer);
            if is(keys[0], "KEYS") {
                end = after;
            }
        }
        lexer.at = from;
        let text = [b"JSON", &lexer.s[begin..end]].concat();
        let op = if not { (t::NEQ, "<>") } else { (t::EQ, "=") };
        self.cut(at, end, vec![(op.0, op.1.into()), marked(&text)]);
    }
}

/// The texts of the next parts, without going on, and where the last one ends.
fn words<'a, const N: usize>(lexer: &mut Lexer<'a>) -> ([&'a [u8]; N], usize) {
    let from = lexer.at;
    let out = std::array::from_fn(|_| {
        let (_, at, _) = lexer.scan();
        &lexer.s[at..lexer.at]
    });
    let end = lexer.at;
    lexer.at = from;
    (out, end)
}

/// The parentheses behind the name of a function.
struct Call {
    /// The first comma between its arguments.
    comma: Option<usize>,
    /// Where something follows the second argument without a comma.
    options: Option<usize>,
    /// The closing parenthesis.
    end: usize,
}

impl Call {
    /// Looks for its parts, without going on.
    fn read(lexer: &mut Lexer) -> Option<Call> {
        let from = lexer.at;
        let errors = lexer.errs.len();
        let mut call = Call {
            comma: None,
            options: None,
            end: 0,
        };
        let (mut depth, mut commas, mut after_comma) = (0usize, 0, false);
        let found = loop {
            let (_, at, _) = lexer.scan();
            let part = &lexer.s[at..lexer.at];
            if part.is_empty() || depth == 0 && part != b"(" {
                break false;
            }
            match part {
                b"(" => depth += 1,
                b")" if depth == 1 => {
                    call.end = at;
                    break true;
                }
                b")" => depth -= 1,
                b"," if depth == 1 => {
                    commas += 1;
                    call.comma.get_or_insert(at);
                }
                _ if depth == 1 && commas == 1 && !after_comma && call.options.is_none() => {
                    let begins = ["RETURNING", "NULL", "ERROR", "DEFAULT"];
                    let is = |w: &&str| part.eq_ignore_ascii_case(w.as_bytes());
                    if begins.iter().any(is) {
                        call.options = Some(at);
                    }
                }
                _ => {}
            }
            after_comma = part == b",";
        };
        lexer.at = from;
        lexer.errs.truncate(errors);
        found.then_some(call)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Parser, RestoreCtx, RestoreFlags};

    #[test]
    fn other_terminals_stand_for_it() {
        for (from, want) in [
            (
                "SELECT JSON_VALUE(a, '$.x' RETURNING DECIMAL(4,2) DEFAULT 1 ON EMPTY) x",
                "SELECT JSON_VALUE(`a`, '$.x', '~RETURNING DECIMAL(4,2) DEFAULT 1 ON EMPTY') AS `x`",
            ),
            (
                "SELECT json_value(json_value(a,'$' returning json), (select null), b)",
                "SELECT JSON_VALUE(JSON_VALUE(`a`, '$', '~returning json'), (SELECT NULL), `b`)",
            ),
            (
                "SELECT * FROM t, JSON_TABLE(f(t.a, 1), '$[*]' COLUMNS (x INT PATH '$')) AS j, u",
                "SELECT * FROM ((`t`) JOIN LATERAL (SELECT JSON_TABLE(F(`t`.`a`, 1), \
                 '~''$[*]'' COLUMNS (x INT PATH ''$'')')) AS `j`) JOIN `u`",
            ),
            (
                "SELECT a IS JSON, a IS NOT JSON ARRAY WITH UNIQUE KEYS b, a IS NULL, a IS NOT TRUE",
                "SELECT `a`='~JSON', `a`!='~JSON ARRAY WITH UNIQUE KEYS' AS `b`, `a` IS NULL, `a` IS NOT TRUE",
            ),
            (
                "SELECT a SOUNDS LIKE 'b' AND c, sounds FROM t sounds",
                "SELECT `a`='~SOUNDS'='b' AND `c`, `sounds` FROM `t` AS `sounds`",
            ),
        ] {
            let s = Parser::new().parse(from.as_bytes()).expect(from);
            let mut ctx = RestoreCtx::new(RestoreFlags::DEFAULT);
            s[0].restore(&mut ctx).unwrap();
            let shown = ctx.into_string().replace(super::MARK, "~");
            assert_eq!(shown.replace("_UTF8MB4", ""), want);
        }
    }
}
