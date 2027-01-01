//! SET PERSIST and RESET PERSIST in words that the parser knows.

use crate::error::unsupported;
use fundb_engine::Result;

/// The name of the variable whose SET means RESET PERSIST, with the name of a variable or nothing
/// for all.
pub const RESET: &str = "reset persist";
pub const RESET_IF_EXISTS: &str = "reset persist if exists";

/// A word, a quoted text or a single other character of a statement.
fn tokens(sql: &str) -> Vec<(usize, &str)> {
    let b = sql.as_bytes();
    let is_word = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || c >= 0x80;
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let begin = i;
        let until = |from: usize, end: &str| {
            let rest = sql.get(from..).unwrap_or_default();
            rest.find(end).map_or(b.len(), |n| from + n + end.len())
        };
        match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = until(i + 2, "*/");
                continue;
            }
            b'#' => {
                i = until(i, "\n");
                continue;
            }
            b'-' if sql[i..].starts_with("-- ") => {
                i = until(i, "\n");
                continue;
            }
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' && q != b'`' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
            }
            c if is_word(c) => {
                while i < b.len() && is_word(b[i]) {
                    i += 1;
                }
            }
            _ => i += 1,
        }
        out.push((begin, sql.get(begin..i).unwrap_or_default()));
    }
    out
}

/// The statement in other words, if it is one of these. The word INSTANCE stands for PERSIST.
pub fn reworded(sql: &[u8]) -> Result<Option<String>> {
    let has = |b: &[u8]| sql.windows(b.len()).any(|w| w.eq_ignore_ascii_case(b));
    if !has(b"persist") {
        return Ok(None);
    }
    let Ok(sql) = std::str::from_utf8(sql) else {
        return Ok(None);
    };
    let all = tokens(sql);
    let is = |i: usize, w: &str| all.get(i).is_some_and(|t| t.1.eq_ignore_ascii_case(w));
    if is(0, "RESET") && is(1, "PERSIST") {
        let exists = is(2, "IF") && is(3, "EXISTS");
        let name: String = all[if exists { 4 } else { 2 }..]
            .iter()
            .map(|t| t.1)
            .collect();
        let name = name.trim_end_matches(';').replace(['`', '\''], "");
        let what = if exists { RESET_IF_EXISTS } else { RESET };
        return Ok(Some(format!("SET INSTANCE `{what}` = '{name}'")));
    }
    if !is(0, "SET") {
        return Ok(None);
    }
    let (mut out, mut end, mut depth) = (String::new(), 0, 0);
    for (i, (at, word)) in all.iter().enumerate() {
        depth += match *word {
            "(" => 1,
            ")" => -1,
            _ => 0,
        };
        let first = i == 1 || i > 1 && depth == 0 && is(i - 1, ",");
        let scope = i > 1 && is(i - 1, "@") && is(i - 2, "@") && is(i + 1, ".");
        if !first && !scope {
            continue;
        }
        if word.eq_ignore_ascii_case("PERSIST_ONLY") {
            return Err(unsupported("SET PERSIST_ONLY"));
        }
        if word.eq_ignore_ascii_case("PERSIST") {
            out += &sql[end..*at];
            out += "INSTANCE";
            end = at + word.len();
        }
    }
    Ok((end > 0).then(|| out + &sql[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewords() {
        let of = |s: &str| reworded(s.as_bytes()).unwrap();
        for (from, to) in [
            ("set persist a = 1", "set INSTANCE a = 1"),
            (
                "SET @x='persist', PERSIST a=f(1, 2)",
                "SET @x='persist', INSTANCE a=f(1, 2)",
            ),
            (
                "/* persist */ SET @@persist.a=1",
                "/* persist */ SET @@INSTANCE.a=1",
            ),
            ("reset persist", "SET INSTANCE `reset persist` = ''"),
            (
                "RESET PERSIST IF EXISTS `a`;",
                "SET INSTANCE `reset persist if exists` = 'a'",
            ),
        ] {
            assert_eq!(of(from).as_deref(), Some(to));
        }
        for other in ["select persist", "set a=persist", "set a='persist'"] {
            assert_eq!(of(other), None);
        }
        assert!(reworded(b"SET PERSIST_ONLY a=1").is_err());
    }
}
