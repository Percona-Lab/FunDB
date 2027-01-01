//! Texts of statements without their values, by which statistics tell statements apart.

use crate::text::is_word;
use fundb_parser::KEYWORDS;
use std::collections::HashSet;
use std::sync::LazyLock;

/// Where such a text ends.
const LONGEST: usize = 4096;

/// Words that are not reserved but rarely are names.
const MORE: &str = "ANY AVG BEGIN CALL CAST COALESCE COMMIT CONCAT COUNT DEALLOCATE DUPLICATE END \
    EXECUTE IFNULL MAX MIN NAMES NOW OFFSET ONLY PREPARE RETURNING ROLLBACK SAVEPOINT SESSION \
    SHARE SOME START SUBSTRING SUM TABLES TRANSACTION TRUNCATE VIEW";

/// The words that are written in capital letters.
static CAPITALS: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    let reserved = KEYWORDS.iter().filter(|k| k.1).map(|k| k.0);
    reserved.chain(MORE.split_whitespace()).collect()
});

/// Those of them that are functions, so that no space follows.
static CALLS: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    let all = "AVG CAST COALESCE CONCAT CONVERT COUNT CURRENT_DATE CURRENT_TIMESTAMP DATABASE \
        DENSE_RANK FIRST_VALUE IF IFNULL LAG LAST_VALUE LEAD LEFT MAX MIN MOD NOW NTH_VALUE NTILE \
        PERCENT_RANK RANK REPEAT REPLACE RIGHT ROW_NUMBER SUBSTRING SUM USER UTC_TIMESTAMP";
    all.split_whitespace().collect()
});

/// A piece of the text and where it begins. Its kind is the character itself, or
///
/// * `w` a name, `k` a word in capital letters, `f` the same of a function, `i` IN,
/// * `?` a literal, `V` several of them: `...`,
/// * `1` a literal in parentheses, `2` several in parentheses, `3` and `4` several of these.
type Piece = (u8, usize);

#[derive(Default)]
struct Digest {
    text: Vec<u8>,
    pieces: Vec<Piece>,
}

fn is_sign(c: u8) -> bool {
    b"<>=!|&:".contains(&c)
}

/// Where a text in quotes ends that begins at `at`.
pub fn quoted(s: &[u8], at: usize, escapes: bool) -> usize {
    let quote = s[at];
    let mut i = at + 1;
    while i < s.len() {
        if s[i] == quote {
            if s.get(i + 1) != Some(&quote) {
                return i + 1;
            }
            i += 1;
        } else if s[i] == b'\\' && escapes && quote != b'`' {
            i += 1;
        }
        i += 1;
    }
    s.len()
}

impl Digest {
    /// The kind of a piece, counted from the end.
    fn top(&self, n: usize) -> u8 {
        let at = self.pieces.len().checked_sub(n + 1);
        at.map_or(0, |i| self.pieces[i].0)
    }

    /// Removes the last pieces.
    fn drop(&mut self, n: usize) {
        let at = self.pieces.len() - n;
        self.text.truncate(self.pieces[at].1);
        self.pieces.truncate(at);
    }

    fn add(&mut self, kind: u8, word: &[u8]) {
        let before = self.top(0);
        self.pieces.push((kind, self.text.len()));
        let close = matches!(before, 0 | b'(' | b'.' | b'@')
            || matches!(kind, b',' | b')' | b'.' | b';')
            || kind == b'(' && matches!(before, b'w' | b'f');
        if !close {
            self.text.push(b' ');
        }
        self.text.extend_from_slice(word);
    }

    fn literal(&mut self) {
        let signed = matches!(self.top(0), b'-' | b'+')
            && (self.top(1) == 0 || b"(,=<>+-*/%ki".contains(&self.top(1)));
        if signed {
            self.drop(1);
        }
        if self.top(0) == b',' {
            // Not part of an expression.
            let alone = self.top(1) == b'?' && matches!(self.top(2), 0 | b'(' | b',' | b'k');
            if alone || self.top(1) == b'V' {
                self.drop(2);
                return self.add(b'V', b"...");
            }
        }
        self.add(b'?', b"?");
    }

    /// Adds a parenthesis. A row of literals like the one before it is told only once.
    fn closing(&mut self) {
        let t = self.top(0);
        if self.top(1) != b'(' || !matches!(t, b'?' | b'V') {
            return self.add(b')', b")");
        }
        let many = t == b'V' || self.top(2) == b'i';
        let (kind, word) = if many { (b'2', "(...)") } else { (b'1', "(?)") };
        self.drop(2);
        if self.top(0) == b',' && (self.top(1) == kind || self.top(1) == kind + 2) {
            self.drop(2);
            return self.add(kind + 2, format!("{word}, ...").as_bytes());
        }
        self.add(kind, word.as_bytes());
    }

    fn word(&mut self, word: &[u8]) {
        let upper = word.to_ascii_uppercase();
        let upper = std::str::from_utf8(&upper).unwrap_or_default();
        match upper {
            // A member of a table, or a variable.
            _ if matches!(self.top(0), b'.' | b'@') => self.add(b'w', word),
            "TRUE" | "FALSE" => self.literal(),
            "NULL" if matches!(self.top(0), b',' | b'(' | b'=') => self.literal(),
            "IN" => self.add(b'i', b"IN"),
            _ if !CAPITALS.contains(upper) => self.add(b'w', word),
            _ if CALLS.contains(upper) => self.add(b'f', upper.as_bytes()),
            _ => self.add(b'k', upper.as_bytes()),
        }
    }
}

/// A name without its quotes, if it can be written so.
fn bare(name: &[u8]) -> &[u8] {
    let inner = name.get(1..name.len().max(2) - 1).unwrap_or_default();
    let plain = inner.iter().all(|&c| is_word(c));
    match inner.first() {
        Some(c) if plain && !c.is_ascii_digit() => inner,
        _ => name,
    }
}

/// The hash of such a text, as 64 digits.
pub fn hash(text: &str) -> String {
    fundb_parser::digest::digest_normalized(text.as_bytes()).to_string()
}

/// How modes change the way a text is read.
#[derive(Clone, Copy, Default)]
pub struct Reading {
    pub ansi_quotes: bool,
    pub no_escapes: bool,
}

/// The text of a statement with `?` for each literal, `...` for several in a row, and without
/// comments and needless space, so that statements that differ only in values have the same.
pub fn digest_text(s: &[u8], how: Reading) -> String {
    let mut d = Digest::default();
    let find = |from: usize, what: &[u8]| {
        let rest = s.get(from..).unwrap_or_default();
        let at = rest.windows(what.len()).position(|w| w == what);
        at.map(|i| from + i)
    };
    let mut i = 0;
    while i < s.len() && d.text.len() < LONGEST {
        let (c, after) = (s[i], s.get(i + 1).copied().unwrap_or(0));
        let digit = |c: Option<&u8>| c.is_some_and(u8::is_ascii_digit);
        let member = matches!(d.top(0), b'.' | b'@');
        let from = i;
        match c {
            b' ' | b'\t'..=b'\r' => i += 1,
            b'#' => i = find(i, b"\n").unwrap_or(s.len()),
            b'-' if after == b'-' && s.get(i + 2).is_none_or(|&c| c <= b' ') => {
                i = find(i, b"\n").unwrap_or(s.len());
            }
            b'/' if after == b'*' && s.get(i + 2) == Some(&b'!') => {
                i += 3;
                while digit(s.get(i)) {
                    i += 1;
                }
            }
            b'/' if after == b'*' => i = find(i + 2, b"*/").map_or(s.len(), |n| n + 2),
            b'*' if after == b'/' => i += 2,
            b'\'' | b'"' | b'`' => {
                i = quoted(s, i, !how.no_escapes);
                if c == b'\'' || c == b'"' && !how.ansi_quotes {
                    d.literal();
                } else {
                    d.add(b'w', bare(&s[from..i]));
                }
            }
            _ if c.is_ascii_digit() && !member
                || c == b'.' && after.is_ascii_digit() && d.top(0) != b'w' =>
            {
                let hex = after == b'x' && c == b'0';
                let more = |i: usize| {
                    let sign = matches!(s[i], b'-' | b'+');
                    let e = i > from && s[i - 1] | 0x20 == b'e' && !hex;
                    is_word(s[i]) || s[i] == b'.' || sign && e
                };
                while i < s.len() && more(i) {
                    i += 1;
                }
                d.literal();
            }
            b'?' => {
                i += 1;
                d.literal();
            }
            _ if is_word(c) => {
                while i < s.len() && is_word(s[i]) {
                    i += 1;
                }
                let word = &s[from..i];
                let prefix = word.len() == 1 && b"xXbBnN".contains(&c) || c == b'_';
                // Otherwise it belongs to the literal that follows.
                if !(prefix && s.get(i) == Some(&b'\'')) {
                    d.word(word);
                }
            }
            b')' => {
                i += 1;
                d.closing();
            }
            _ if is_sign(c) => {
                while i < s.len() && is_sign(s[i]) {
                    i += 1;
                }
                d.add(s[i - 1], &s[from..i]);
            }
            b';' if s[i..].iter().all(|c| b"; \t\r\n".contains(c)) => i = s.len(),
            _ => {
                i += 1;
                d.add(c, &[c]);
            }
        }
    }
    d.text.truncate(LONGEST);
    String::from_utf8_lossy(&d.text).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_values_out() {
        for (text, want) in [
            (
                "SELECT c FROM sbtest1 WHERE id=5",
                "SELECT c FROM sbtest1 WHERE id = ?",
            ),
            (
                "select  `c` from\n `sbtest1` -- why\n where id = ? ;",
                "SELECT c FROM sbtest1 WHERE id = ?",
            ),
            (
                "select count( * ), sum(k) from t where a in (1) and b in(1,'x', -3)",
                "SELECT COUNT(*), SUM(k) FROM t WHERE a IN (...) AND b IN (...)",
            ),
            (
                "insert into t(a,b) values (1,'a''b'),(2,null) , (3,\"c\\\"d\")",
                "INSERT INTO t(a, b) VALUES (...), ...",
            ),
            (
                "insert into t values (1),(2)",
                "INSERT INTO t VALUES (?), ...",
            ),
            (
                "insert into t values (now(),1),(now(),2)",
                "INSERT INTO t VALUES (NOW(), ?), (NOW(), ?)",
            ),
            (
                "select a-1, a - -1, -1, 1.5e-3+.5, x'41', _utf8mb4'x', t1.2a",
                "SELECT a - ?, a - ?, ... + ?, ..., t1.2a",
            ),
            (
                "update `a b`.t set x=x+1,y=NULL where z is null or z<=>null",
                "UPDATE `a b`.t SET x = x + ?, y = ? WHERE z IS NULL OR z <=> NULL",
            ),
            ("select /*+ hint */ 1 /*!80000 , 2 */ # end", "SELECT ..."),
            (
                "select @@global.sql_mode, @a:=3, a.`select` from x a limit 5,10",
                "SELECT @@global.sql_mode, @a := ?, a.select FROM x a LIMIT ...",
            ),
            (
                "select * from t where (a,b) in ((1,2),(3,4)) and c = true",
                "SELECT * FROM t WHERE (a, b) IN ((...), ...) AND c = ?",
            ),
            (
                "select if(a>1,2,3), left(b,2) from a left join b using(x)",
                "SELECT IF(a > ?, ...), LEFT(b, ?) FROM a LEFT JOIN b USING (x)",
            ),
            ("", ""),
            ("'", "?"),
            ("/*", ""),
            ("select '\\", "SELECT ?"),
            ("((", "(("),
            (")", ")"),
            ("`", "`"),
            ("@", "@"),
            ("0", "?"),
            ("1e", "?"),
            (".", "."),
        ] {
            assert_eq!(
                digest_text(text.as_bytes(), Reading::default()),
                want,
                "{text}"
            );
        }
        let rows = "(1,'abc'),".repeat(1000);
        let same = digest_text(
            format!("insert into t values {rows}(1,2)").as_bytes(),
            Reading::default(),
        );
        assert_eq!(same, "INSERT INTO t VALUES (...), ...");
        let rows = "(1,now()),".repeat(1000);
        let long = digest_text(rows.as_bytes(), Reading::default());
        assert_eq!(long.len(), LONGEST);
    }
}
