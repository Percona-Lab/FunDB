//! What MySQL allows in definitions and the grammar does not know, written as something that it
//! does know: VISIBLE, INVISIBLE and DEFAULT (expression) of a column become constraints with names
//! that nobody else gives.

/// The name of the constraint that stands for DEFAULT (expression).
pub const DEFAULT: &str = "\u{1}default";
/// The same for what is said of the visibility of a column.
pub const VISIBLE: &str = "\u{1}visible";
pub const INVISIBLE: &str = "\u{1}invisible";
/// What the name of a foreign key begins with if it is only that of its index.
pub const INDEX_ONLY: char = '\u{1}';

/// What ALTER VIEW begins with instead.
const ALTERED: &[u8] = b"CREATE /*ALTER*/ OR REPLACE";

/// What CREATE VIEW IF NOT EXISTS begins with instead.
const MAYBE: &[u8] = b"CREATE /*IF NOT EXISTS*/";

pub fn is_maybe(sql: &[u8]) -> bool {
    sql.trim_ascii_start().starts_with(MAYBE)
}

/// Whether CREATE VIEW was ALTER VIEW.
pub fn is_altered(sql: &[u8]) -> bool {
    sql.trim_ascii_start().starts_with(ALTERED)
}

/// Whether CREATE VIEW ends with CHECK OPTION.
pub fn is_checked(sql: &[u8]) -> bool {
    let all = tokens(sql, false, false);
    let words = all.iter().rev().skip_while(|t| t.is_sign(b';')).take(2);
    words
        .map(|t| t.is_one(&["CHECK", "OPTION"]))
        .eq([true, true])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Word,
    /// A name in quotes.
    Name,
    Text,
    /// A single character.
    Sign,
}

#[derive(Clone, Copy, Debug)]
pub struct Token<'s> {
    pub kind: Kind,
    pub text: &'s [u8],
    pub at: usize,
}

impl Token<'_> {
    pub fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word.as_bytes())
    }

    pub fn is_one(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    pub fn is_sign(&self, c: u8) -> bool {
        self.kind == Kind::Sign && self.text[0] == c
    }
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// The end of what begins with a quote at `from`.
fn quoted(s: &[u8], from: usize, escapes: bool) -> usize {
    let q = s[from];
    let mut i = from + 1;
    while i < s.len() {
        if s[i] == b'\\' && escapes {
            i += 2;
        } else if s[i] != q {
            i += 1;
        } else if s.get(i + 1) == Some(&q) {
            i += 2;
        } else {
            return i + 1;
        }
    }
    s.len()
}

/// The tokens of a text, with what is in comments for certain versions.
pub fn tokens(s: &[u8], ansi_quotes: bool, no_escapes: bool) -> Vec<Token<'_>> {
    let mut out = vec![];
    let mut i = 0;
    let end_of = |i: usize, what: &[u8]| {
        let at = s[i..].windows(what.len()).position(|w| w == what);
        at.map_or(s.len(), |n| i + n + what.len())
    };
    while i < s.len() {
        let (c, from) = (s[i], i);
        let next = s.get(i + 1).copied().unwrap_or(b' ');
        let kind = match c {
            _ if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'#' => {
                i = end_of(i, b"\n");
                continue;
            }
            b'-' if next == b'-' && s.get(i + 2).is_none_or(|c| *c <= b' ') => {
                i = end_of(i, b"\n");
                continue;
            }
            b'/' if next == b'*' && s.get(i + 2) == Some(&b'!') => {
                i += 3;
                while s.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                continue;
            }
            b'/' if next == b'*' => {
                i = end_of(i + 2, b"*/");
                continue;
            }
            b'*' if next == b'/' => {
                i += 2;
                continue;
            }
            b'`' => {
                i = quoted(s, i, false);
                Kind::Name
            }
            b'\'' | b'"' => {
                let name = c == b'"' && ansi_quotes;
                i = quoted(s, i, !no_escapes && !name);
                if name { Kind::Name } else { Kind::Text }
            }
            _ if is_word(c) => {
                while i < s.len() && is_word(s[i]) {
                    i += 1;
                }
                Kind::Word
            }
            _ => {
                i += 1;
                Kind::Sign
            }
        };
        let text = &s[from..i.min(s.len())];
        out.push(Token {
            kind,
            text,
            at: from,
        });
    }
    out
}

/// What an item of a definition begins with if it is no column.
const NO_COLUMN: [&str; 9] = [
    "INDEX",
    "KEY",
    "UNIQUE",
    "PRIMARY",
    "FULLTEXT",
    "SPATIAL",
    "CONSTRAINT",
    "FOREIGN",
    "CHECK",
];

/// The text with other words for what the grammar does not know, or nothing if it has none of it.
pub fn rewritten(sql: &[u8], ansi_quotes: bool, no_escapes: bool) -> Option<Vec<u8>> {
    let first = sql.iter().position(|c| is_word(*c))?;
    let begins = |w: &[u8]| {
        sql.get(first..first + w.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(w))
    };
    let alter = begins(b"ALTER");
    if !alter && !begins(b"CREATE") {
        return None;
    }
    let all = tokens(sql, ansi_quotes, no_escapes);
    let kind = |t: &Token| t.is_one(&["VIEW", "TABLE", "AS", "TRIGGER", "EVENT"]);
    if let Some(v) = all.iter().position(kind).filter(|&i| all[i].is("VIEW")) {
        if alter {
            let rest = &sql[first + b"ALTER".len()..];
            return Some([ALTERED, rest].concat());
        }
        let names = all.get(v + 1..v + 5)?;
        let maybe = ["IF", "NOT", "EXISTS"];
        if !names.iter().zip(maybe).all(|(t, w)| t.is(w)) {
            return None;
        }
        let to = first + b"CREATE".len();
        return Some([MAYBE, &sql[to..names[0].at], &sql[names[3].at..]].concat());
    }
    let table = all.iter().take(5).position(|t| t.is("TABLE"))?;
    let mut out = vec![];
    let mut done = 0;
    let mut put = |from: usize, to: usize, text: &str| {
        out.extend_from_slice(&sql[done..from]);
        out.extend_from_slice(text.as_bytes());
        done = to;
    };
    let constraint = |name: &str| format!("CONSTRAINT `{name}` CHECK ");
    let mut depth = 0;
    let mut list = false; // in the parentheses around definitions
    let mut item = table + 1; // where the present one begins
    let (mut column, mut changed) = (false, false);
    for (i, t) in all.iter().enumerate().skip(table + 1) {
        let next = all.get(i + 1);
        if depth == 0 && !alter && t.is_one(&["SELECT", "WITH", "VALUES", "AS"]) {
            break;
        }
        if t.is_sign(b'(') {
            depth += 1;
            if depth == 1 && (!alter || all[i - 1].is_one(&["ADD", "COLUMN"])) {
                (item, list) = (i + 1, true);
                let query = |t: &Token| t.is_one(&["SELECT", "WITH", "VALUES"]);
                if !alter && next.is_some_and(query) {
                    put(t.at, t.at, "AS ");
                    changed = true;
                    break;
                }
            }
        } else if t.is_sign(b')') {
            depth -= 1;
            if depth == 0 {
                list = false;
                if !alter {
                    break; // what follows are options
                }
            }
        } else if t.is_sign(b',') && depth == list as i32 {
            item = i + 1;
        }
        if i == item {
            column = t.kind == Kind::Name || !t.is_one(&NO_COLUMN);
        } else if alter && depth == 0 {
            let before = &all[i - 1];
            if before.is_one(&["ADD", "ALTER"]) {
                column = !t.is_one(&NO_COLUMN);
            }
        }
        let here = depth == list as i32 && (alter || list);
        if here
            && t.is("FOREIGN")
            && (i == item || all[i - 1].is_one(&["ADD", "CONSTRAINT"]))
            && let Some(n) = index_of_foreign(&all[i + 1..])
        {
            let name = String::from_utf8_lossy(n.text);
            let name = match n.kind {
                Kind::Name => name[1..name.len() - 1].replace("\"\"", "\""),
                _ => name.into_owned(),
            };
            put(n.at, n.at + n.text.len(), &format!("`{INDEX_ONLY}{name}`"));
            changed = true;
        }
        if !here || !column || i == item {
            continue;
        }
        let set = all[i - 1].is("SET");
        let visible = [("VISIBLE", VISIBLE), ("INVISIBLE", INVISIBLE)];
        if t.is("DEFAULT") && next.is_some_and(|n| n.is_sign(b'(')) && !set {
            put(t.at, t.at + t.text.len(), &constraint(DEFAULT));
            changed = true;
        } else if let Some((_, name)) = visible.iter().find(|v| t.is(v.0)) {
            let text = match set {
                true => format!("DEFAULT '{name}'"),
                false => constraint(name) + "(1)",
            };
            put(t.at, t.at + t.text.len(), &text);
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    out.extend_from_slice(&sql[done..]);
    Some(out)
}

/// The name of the index in what follows FOREIGN, if there is one.
fn index_of_foreign<'s>(all: &[Token<'s>]) -> Option<Token<'s>> {
    let words = ["KEY", "IF", "NOT", "EXISTS"];
    let n = all.iter().find(|t| !t.is_one(&words))?;
    (n.kind == Kind::Word || n.kind == Kind::Name).then_some(*n)
}

/// The number behind the last option of a name in a statement, if it has one.
pub fn number_after(sql: &str, name: &str) -> Option<String> {
    let all = tokens(sql.as_bytes(), false, false);
    let at = all.iter().rposition(|t| t.is(name))?;
    let value = all[at + 1..].iter().find(|t| !t.is_sign(b'='))?;
    let digits = value.text.iter().all(u8::is_ascii_digit);
    digits.then(|| String::from_utf8_lossy(value.text).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_columns_only() {
        let to = |s: &str| {
            let out = rewritten(s.as_bytes(), false, false)?;
            Some(String::from_utf8(out).unwrap().replace('\u{1}', "~"))
        };
        for (from, want) in [
            (
                "CREATE TABLE t (a int INVISIBLE DEFAULT (1+(2)), `index` int visible, key k (a) invisible) comment 'x'",
                "CREATE TABLE t (a int CONSTRAINT `~invisible` CHECK (1) CONSTRAINT `~default` CHECK  (1+(2)), \
                 `index` int CONSTRAINT `~visible` CHECK (1), key k (a) invisible) comment 'x'",
            ),
            (
                "create table t (select 1 a)",
                "create table t AS (select 1 a)",
            ),
            (
                "ALTER TABLE t ADD (b int /*!80023 INVISIBLE */, index (b)), alter index x invisible, add index(a) invisible",
                "ALTER TABLE t ADD (b int /*!80023 CONSTRAINT `~invisible` CHECK (1) */, index (b)), \
                 alter index x invisible, add index(a) invisible",
            ),
            (
                "alter table t add index (a, b) invisible, add c enum('x','y') check (default(c)) invisible",
                "alter table t add index (a, b) invisible, add c enum('x','y') check (default(c)) \
                 CONSTRAINT `~invisible` CHECK (1)",
            ),
            (
                "alter table t alter a set invisible, alter b set default (1), modify c int default (2)",
                "alter table t alter a set DEFAULT '~invisible', alter b set default (1), \
                 modify c int CONSTRAINT `~default` CHECK  (2)",
            ),
            (
                "create table t (a int, foreign key k (a) references p (a), constraint c foreign key `x` (a) references p (a))",
                "create table t (a int, foreign key `~k` (a) references p (a), \
                 constraint c foreign key `x` (a) references p (a))",
            ),
        ] {
            assert_eq!(to(from).as_deref(), Some(want));
        }
        for same in [
            "create table t (a int default 5, check (default(a) > 1))",
            "select 1",
            "create view v as select default(a) from t",
            "create table t as select default(a) from t",
            "create table visible (visible int)",
            "create table t select a, (select 1) b from c",
        ] {
            assert_eq!(to(same), None, "{same}");
        }
    }
}
