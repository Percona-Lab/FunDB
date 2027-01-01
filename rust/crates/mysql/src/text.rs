//! Statements that differ only in their literals.
//!
//! Programs without prepared statements send the same text again and again with other numbers
//! and strings in it. `normalise` puts `?` in the place of such literals, so that one syntax tree
//! and one plan do for all of them. Where a literal can change the meaning of a statement or the
//! names of its result it stays: in lists of fields, and behind GROUP BY and ORDER BY. Whether it
//! changes the plan is for the binder to say, see `Given::fixed`.

use fundb_collate::Collation;
use fundb_store::{OwnedValue, Value};

/// A text with its literals taken out.
#[derive(Debug, Default)]
pub struct Normal {
    /// A literal is `?` in it, with a space behind it for strings: so statements with literals of
    /// different types have different texts.
    pub text: Vec<u8>,
    pub literals: Vec<OwnedValue>,
}

/// Whether literals are taken out after a word.
fn effect(word: &[u8]) -> Option<bool> {
    let is = |w: &[u8]| word.eq_ignore_ascii_case(w);
    match word.len() {
        2 if is(b"BY") => Some(false),
        3 if is(b"SET") => Some(true),
        4 if is(b"FROM") => Some(true),
        5 if is(b"WHERE") || is(b"LIMIT") => Some(true),
        6 if is(b"SELECT") => Some(false),
        6 if is(b"VALUES") => Some(true),
        _ => None,
    }
}

pub(crate) fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// The first words of the statements that are worth it.
fn is_common(word: &[u8]) -> bool {
    let common: [&[u8]; 5] = [b"SELECT", b"INSERT", b"UPDATE", b"DELETE", b"REPLACE"];
    common.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// Whether a word begins a clause of JSON_VALUE or JSON_TABLE, which the parser needs as it is.
fn is_clause(word: &[u8], before: &[u8]) -> bool {
    let is = |w: &[u8]| word.eq_ignore_ascii_case(w);
    match word.len() {
        10 => is(b"JSON_TABLE"),
        9 => is(b"RETURNING"),
        5 if is(b"EMPTY") || is(b"ERROR") => {
            let before = before.trim_ascii_end();
            before[before.len().saturating_sub(3)..].eq_ignore_ascii_case(b" ON")
        }
        _ => false,
    }
}

/// How many bytes an integer takes that always fits.
const MOST_DIGITS: usize = 18;

/// Takes the literals out of a text. Returns false if the text has something that this does not
/// know, or nothing to gain.
pub fn normalise(sql: &[u8], collation: Collation, out: &mut Normal) -> bool {
    out.text.clear();
    out.literals.clear();
    let start = sql.iter().position(|c| !c.is_ascii_whitespace());
    let start = start.unwrap_or(sql.len());
    let first = sql[start..].iter().take_while(|c| is_word(**c)).count();
    if !is_common(&sql[start..start + first]) {
        return false;
    }
    let mut on = false;
    // `on` and `query` of what is around the present parentheses.
    let mut around: Vec<(bool, bool)> = vec![];
    // How many of them are around a list of fields. Their text is the name of a field.
    let mut listed: Option<usize> = None;
    let mut fields = false;
    // Whether FROM is that of a statement or subquery, and not the one in TRIM(.. FROM ..).
    let mut query = true;
    let (mut i, mut copied) = (start, 0);
    while i < sql.len() {
        let c = sql[i];
        match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | 0x80.. | b'@' => {
                let from = i;
                i += 1;
                while i < sql.len() && (is_word(sql[i]) || sql[i] == b'.' || sql[i] == b'@') {
                    i += 1;
                }
                let word = &sql[from..i];
                query |= word.eq_ignore_ascii_case(b"SELECT");
                if let Some(to) = effect(word) {
                    on = if query { to && listed.is_none() } else { on };
                    fields = query && word.eq_ignore_ascii_case(b"SELECT");
                } else if is_clause(word, &sql[..from]) || i < sql.len() && sql[i] == b'\'' {
                    return false; // _utf8mb4'...', N'...', x'...'
                }
            }
            b'0'..=b'9' => {
                let from = i;
                while i < sql.len() && sql[i].is_ascii_digit() {
                    i += 1;
                }
                let digits = &sql[from..i];
                let next = sql.get(i).copied().unwrap_or(b' ');
                let after_point = from > 0 && sql[from - 1] == b'.';
                if is_word(next) || next == b'.' || after_point || digits.len() > MOST_DIGITS {
                    // 1.5, 1e-5, 0x1f, and what nobody writes.
                    while i < sql.len() && (is_word(sql[i]) || sql[i] == b'.') {
                        let sign = matches!(sql.get(i + 1), Some(b'-' | b'+'));
                        i += if sql[i] | 0x20 == b'e' && sign { 2 } else { 1 };
                    }
                } else if on {
                    let n = digits.iter().fold(0, |n, d| n * 10 + (d - b'0') as i64);
                    out.text.extend_from_slice(&sql[copied..from]);
                    out.text.push(b'?');
                    out.literals.push(Value::int(n).to_owned());
                    copied = i;
                }
            }
            b'\'' => {
                let from = i + 1;
                let Some(n) = sql[from..].iter().position(|c| matches!(c, b'\'' | b'\\')) else {
                    return false;
                };
                i = from + n + 1;
                // Escapes, and several strings that are one.
                let next = sql[i..].iter().find(|c| !c.is_ascii_whitespace());
                if sql[i - 1] == b'\\' || next == Some(&b'\'') {
                    return false;
                }
                let s = &sql[from..i - 1];
                if on && std::str::from_utf8(s).is_ok() {
                    out.text.extend_from_slice(&sql[copied..from - 1]);
                    out.text.extend_from_slice(b"? ");
                    let v = Value::string(s).collated(collation);
                    out.literals.push(v.to_owned());
                    copied = i;
                }
            }
            b'`' => {
                let n = sql[i + 1..].iter().position(|c| *c == b'`');
                let Some(n) = n else { return false };
                i += n + 2;
            }
            b'(' => {
                if fields && listed.is_none() {
                    listed = Some(around.len());
                }
                around.push((on, query));
                query = false;
                i += 1;
            }
            b')' => {
                (on, query) = around.pop().unwrap_or_default();
                if listed == Some(around.len()) {
                    (listed, fields) = (None, true);
                }
                i += 1;
            }
            // Comments, double quotes, parameters, several statements.
            b'#' | b'"' | b'?' | b';' | b'\\' => return false,
            b'-' if sql.get(i + 1) == Some(&b'-') => return false,
            b'/' if sql.get(i + 1) == Some(&b'*') => return false,
            _ => i += 1,
        }
    }
    if out.literals.len() > u16::MAX as usize {
        return false;
    }
    out.text.extend_from_slice(&sql[copied..]);
    !out.literals.is_empty()
}

/// A text without the spaces and comments at its end.
pub fn without_comment(s: &[u8]) -> &[u8] {
    let (mut i, mut end) = (0, 0);
    let after = |from: usize, what: &[u8]| {
        let rest = s.get(from..).unwrap_or(&[]);
        let n = rest.windows(what.len()).position(|w| w == what);
        n.map_or(s.len(), |n| from + n + what.len())
    };
    while i < s.len() {
        let next = s.get(i + 1).copied().unwrap_or(b' ');
        i = match s[i] {
            b' ' | b'\t'..=b'\r' => {
                i += 1;
                continue;
            }
            b'/' if next == b'*' && s.get(i + 2) != Some(&b'!') => {
                i = after(i + 2, b"*/");
                continue;
            }
            b'-' if next == b'-' && s.get(i + 2).is_none_or(|c| *c <= b' ') => {
                i = after(i, b"\n");
                continue;
            }
            b'#' => {
                i = after(i, b"\n");
                continue;
            }
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < s.len() && s[i] != q {
                    i += if s[i] == b'\\' && q != b'`' { 2 } else { 1 };
                }
                (i + 1).min(s.len())
            }
            _ => i + 1,
        };
        end = i;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normal(sql: &str) -> Option<(String, Vec<String>)> {
        let mut out = Normal::default();
        normalise(sql.as_bytes(), Collation::IgnoreCase, &mut out).then(|| {
            let of = |v: &OwnedValue| crate::describe::text_of(&v.get());
            let text = String::from_utf8(out.text).unwrap();
            (text, out.literals.iter().map(of).collect())
        })
    }

    #[test]
    fn takes_literals_out() {
        for (sql, text, literals) in [
            (
                "SELECT c FROM t WHERE id=5",
                "SELECT c FROM t WHERE id=?",
                "5",
            ),
            (
                "select 1, a from t1 where a = 'x' and b in (1,2) order by 2 limit 3",
                "select 1, a from t1 where a = ?  and b in (?,?) order by 2 limit ?",
                "x 1 2 3",
            ),
            (
                "INSERT INTO t (a, b) VALUES (1, 'z'), (-2, 1.5)",
                "INSERT INTO t (a, b) VALUES (?, ? ), (-?, 1.5)",
                "1 z 2",
            ),
            (
                "SELECT (SELECT a FROM t WHERE b = 1), 5 FROM t WHERE c = 2",
                "SELECT (SELECT a FROM t WHERE b = 1), 5 FROM t WHERE c = ?",
                "2",
            ),
            (
                "SELECT EXTRACT(DAY FROM '2026-01-02') FROM t WHERE TRIM('x' FROM a) = 2",
                "SELECT EXTRACT(DAY FROM '2026-01-02') FROM t WHERE TRIM(?  FROM a) = ?",
                "x 2",
            ),
            (
                "UPDATE `t5` SET a = a + 1 WHERE d.5x = 1e-3 AND t2.a5 = 7",
                "UPDATE `t5` SET a = a + ? WHERE d.5x = 1e-3 AND t2.a5 = ?",
                "1 7",
            ),
        ] {
            let (t, l) = normal(sql).unwrap();
            assert_eq!((t.as_str(), l.join(" ").as_str()), (text, literals));
        }
    }

    #[test]
    fn leaves_the_rest() {
        for sql in [
            "SELECT 1",
            "BEGIN",
            "SELECT a FROM t WHERE b = 'it''s'",
            "SELECT a FROM t WHERE b = 'a\\'b' AND c = 1",
            "SELECT a FROM t WHERE b = _utf8mb4'x' AND c = 1",
            "SELECT a FROM t WHERE b = 'x' 'y'",
            "SELECT a FROM t WHERE b = ? AND c = 1",
            "SELECT a FROM t WHERE b = 1; SELECT 2",
            "SELECT a FROM t WHERE b = 1 -- x",
            "SELECT a FROM t /* 1 */ WHERE b = 1",
            "SELECT a FROM t WHERE b = 'x",
            "",
        ] {
            assert_eq!(normal(sql), None, "{sql}");
        }
    }
}
