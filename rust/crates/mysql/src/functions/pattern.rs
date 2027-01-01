//! Regular expressions of MySQL, which are those of ICU, as patterns of the crate `fancy-regex`.

use crate::error::error;
use fancy_regex::{Regex, RegexBuilder};
use fundb_engine::{Error, Result};
use std::fmt::Write;
use std::sync::OnceLock;

/// What ends a line, as a set and as a sequence.
const ENDS: &str = r"[\n\x0b\x0c\r\x{85}\x{2028}\x{2029}]";
const END: &str = r"(?:\r\n|[\n\x0b\x0c\r\x{85}\x{2028}\x{2029}])";

/// The longest pattern: what it compiles to takes much more memory.
const LONGEST: usize = 64 << 10;

/// How many steps a match may take that has to try several ways.
const MOST_STEPS: usize = 1 << 20;

/// Which characters match and where lines begin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub ignore_case: bool,
    /// `^` and `$` match at each line.
    pub lines: bool,
    /// `.` matches the end of a line.
    pub all: bool,
    /// Only \n ends a line.
    pub unix: bool,
    /// Spaces and comments in the pattern do not count.
    pub spaced: bool,
}

impl Flags {
    /// Takes the letters of a match type. Nothing if there is another one.
    pub fn with(mut self, letters: &[u8]) -> Option<Flags> {
        for l in letters {
            match l {
                b'c' => self.ignore_case = false,
                b'i' => self.ignore_case = true,
                b'm' => self.lines = true,
                b'n' => self.all = true,
                b'u' => self.unix = true,
                _ => return None,
            }
        }
        Some(self)
    }
}

/// A compiled pattern.
#[derive(Debug)]
pub struct Pattern {
    /// For texts that do not end with the end of a line, before which `$` matches too.
    open: Regex,
    /// For the others, if it is different.
    ended: Option<(String, OnceLock<Option<Regex>>)>,
    pub groups: usize,
    pub names: Vec<String>,
}

fn illegal() -> Error {
    error(3685, "Illegal argument to a regular expression.")
}

fn too_large() -> Error {
    error(
        3700,
        "The regular expression pattern exceeds limits on size or complexity.",
    )
}

fn compiled(text: &str) -> Result<Regex> {
    RegexBuilder::new(text)
        .backtrack_limit(MOST_STEPS)
        .delegate_size_limit(8 << 20)
        .delegate_dfa_size_limit(8 << 20)
        .build()
        .map_err(|e| match e {
            fancy_regex::Error::CompileError(e) if e.to_string().contains("size limit") => {
                too_large()
            }
            _ => crate::error::unsupported("this regular expression"),
        })
}

impl Pattern {
    /// Compiles a pattern of MySQL.
    pub fn new(text: &str, flags: Flags) -> Result<Pattern> {
        if text.is_empty() {
            return Err(illegal());
        }
        if text.len() > LONGEST {
            return Err(too_large());
        }
        let open = translated(text, flags, false)?;
        let ended = match open.has_end {
            true => Some((translated(text, flags, true)?.out, OnceLock::new())),
            false => None,
        };
        Ok(Pattern {
            open: compiled(&open.out)?,
            ended,
            groups: open.groups,
            names: open.names,
        })
    }

    /// Compiles a pattern whose syntax is that of the crate, which is close to that of Perl.
    pub fn perl(text: &str, flags: Flags) -> Option<Pattern> {
        if text.len() > LONGEST {
            return None;
        }
        let prefix = if flags.ignore_case { "(?i)" } else { "" };
        let open = compiled(&format!("{prefix}{text}")).ok()?;
        Some(Pattern {
            groups: open.captures_len() - 1,
            names: vec![],
            open,
            ended: None,
        })
    }

    fn regex(&self, text: &str) -> Result<&Regex> {
        let last = text.chars().next_back();
        let Some((other, regex)) = self.ended.as_ref().filter(|_| last.is_some_and(ends_line))
        else {
            return Ok(&self.open);
        };
        let regex = regex.get_or_init(|| compiled(other).ok());
        regex.as_ref().ok_or_else(too_large)
    }

    pub fn matches(&self, text: &str) -> Result<bool> {
        self.regex(text)?.is_match(text).map_err(timeout)
    }

    /// The place of the first match from `at` on.
    pub fn find(&self, text: &str, at: usize) -> Result<Option<(usize, usize)>> {
        let m = self.regex(text)?.find_from_pos(text, at).map_err(timeout)?;
        Ok(m.map(|m| (m.start(), m.end())))
    }

    /// The first match from `at` on with its groups.
    pub fn captures<'t>(
        &self,
        text: &'t str,
        at: usize,
    ) -> Result<Option<fancy_regex::Captures<'t, str>>> {
        self.regex(text)?
            .captures_from_pos(text, at)
            .map_err(timeout)
    }
}

fn timeout(_: fancy_regex::Error) -> Error {
    error(3699, "Timeout exceeded in regular expression match.")
}

fn ends_line(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// What can be repeated.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    /// The start, a repetition or an assertion.
    Nothing,
    Item,
}

struct Group {
    flags: Flags,
    /// It looks behind, so it must have a longest match.
    behind: bool,
    assertion: bool,
}

struct Translator {
    text: Vec<char>,
    at: usize,
    out: String,
    flags: Flags,
    /// The text ends with the end of a line.
    ended: bool,
    has_end: bool,
    open: Vec<Group>,
    groups: usize,
    names: Vec<String>,
    /// The largest number of a group that is mentioned.
    mentioned: usize,
    last: Last,
}

fn translated(text: &str, flags: Flags, ended: bool) -> Result<Translator> {
    let mut t = Translator {
        text: text.chars().collect(),
        at: 0,
        out: String::with_capacity(text.len() + 8),
        flags,
        ended,
        has_end: false,
        open: vec![],
        groups: 0,
        names: vec![],
        mentioned: 0,
        last: Last::Nothing,
    };
    if flags.ignore_case {
        t.out.push_str("(?i)");
    }
    while let Some(c) = t.next() {
        t.item(c)?;
    }
    if !t.open.is_empty() {
        return Err(parentheses());
    }
    if t.mentioned > t.groups {
        return Err(back_reference());
    }
    Ok(t)
}

fn parentheses() -> Error {
    error(3691, "Mismatched parenthesis in regular expression.")
}

fn back_reference() -> Error {
    error(3694, "Invalid back-reference in regular expression.")
}

fn bracket() -> Error {
    error(
        3696,
        "The regular expression contains an unclosed bracket expression.",
    )
}

fn range() -> Error {
    error(
        3697,
        "The regular expression contains an [x-y] character range where x comes after y.",
    )
}

fn escape() -> Error {
    error(3689, "Unrecognized escape sequence in regular expression.")
}

pub fn bad_name() -> Error {
    error(3887, "A capture group has an invalid name.")
}

fn interval() -> Error {
    error(3692, "Incorrect description of a {min,max} interval.")
}

impl Translator {
    fn next(&mut self) -> Option<char> {
        let c = self.text.get(self.at).copied();
        self.at += c.is_some() as usize;
        c
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let is = self.peek() == Some(c);
        self.at += is as usize;
        is
    }

    fn eat_all(&mut self, what: &str) -> bool {
        let is = what
            .chars()
            .enumerate()
            .all(|(i, c)| self.text.get(self.at + i) == Some(&c));
        if is {
            self.at += what.chars().count();
        }
        is
    }

    /// The error at the last character that was read.
    fn syntax(&self) -> Error {
        let before = &self.text[..self.at.saturating_sub(1).min(self.text.len())];
        let line = before.iter().filter(|&&c| c == '\n').count() + 1;
        let column = before.iter().rev().take_while(|&&c| c != '\n').count() + 1;
        error(
            3688,
            format!("Syntax error in regular expression on line {line}, character {column}."),
        )
    }

    fn literal(&mut self, c: char) {
        let mut b = [0; 4];
        self.out
            .push_str(&fancy_regex::escape(c.encode_utf8(&mut b)));
        self.last = Last::Item;
    }

    fn put(&mut self, s: &str) {
        self.out.push_str(s);
        self.last = Last::Item;
    }

    fn item(&mut self, c: char) -> Result<()> {
        match c {
            '\\' => return self.escaped(),
            '[' => {
                let set = self.set()?;
                self.put(&set);
            }
            '(' => return self.group(),
            ')' => {
                let g = self.open.pop().ok_or_else(parentheses)?;
                self.flags = g.flags;
                self.out.push(')');
                self.last = match g.assertion {
                    true => Last::Nothing,
                    false => Last::Item,
                };
            }
            '|' => {
                self.out.push('|');
                self.last = Last::Nothing;
            }
            '*' | '+' | '?' | '{' => return self.repetition(c),
            '}' => return Err(self.syntax()),
            '.' => {
                let any = match (self.flags.all, self.flags.unix) {
                    (true, _) => "(?s:.)",
                    (_, true) => r"[^\n]",
                    _ => r"[^\n\x0b\x0c\r\x{85}\x{2028}\x{2029}]",
                };
                self.put(any);
            }
            '^' => {
                let start = match (self.flags.lines, self.flags.unix) {
                    (false, _) => r"\A",
                    (_, true) => r"(?:\A|(?<=\n)(?!\z))",
                    _ => r"(?:\A|(?<=[\n\x0b\x0c\x{85}\x{2028}\x{2029}])(?!\z)|(?<=\r)(?!\n|\z))",
                };
                self.put(&format!("(?:{start})"));
            }
            '$' => self.end(),
            '#' if self.flags.spaced => while self.next().is_some_and(|c| !ends_line(c)) {},
            c if self.flags.spaced && c.is_whitespace() => {}
            c => self.literal(c),
        }
        Ok(())
    }

    /// `$`
    fn end(&mut self) {
        let end = match (self.flags.lines, self.flags.unix) {
            (true, true) => r"(?=\n|\z)".into(),
            (true, _) => format!(r"(?:(?={ENDS}|\z)(?<!\r(?=\n)))"),
            (_, unix) => {
                self.has_end = true;
                match (self.ended, unix) {
                    (false, _) => r"(?:\z)".into(),
                    (_, true) => r"(?=\n?\z)".into(),
                    _ => format!(r"(?:(?={END}?\z)(?<!\r(?=\n)))"),
                }
            }
        };
        self.put(&end);
    }

    fn repetition(&mut self, c: char) -> Result<()> {
        if self.last == Last::Nothing {
            return Err(self.syntax());
        }
        let mut endless = c != '?';
        if c == '{' {
            let (low, high);
            (low, high, endless) = self.interval()?;
            let _ = match (high, endless) {
                (_, true) => write!(self.out, "{{{low},}}"),
                (Some(high), _) => write!(self.out, "{{{low},{high}}}"),
                _ => write!(self.out, "{{{low}}}"),
            };
        } else {
            self.out.push(c);
        }
        if endless && self.open.iter().any(|g| g.behind) {
            return Err(behind());
        }
        for mark in ['?', '+'] {
            if self.eat(mark) {
                self.out.push(mark);
                break;
            }
        }
        self.last = Last::Nothing;
        Ok(())
    }

    /// The numbers of `{n,m}`, and whether the second one is missing.
    fn interval(&mut self) -> Result<(u32, Option<u32>, bool)> {
        let number = |t: &mut Self| -> Result<Option<u32>> {
            let mut n = None;
            while let Some(d) = t.peek().and_then(|c| c.to_digit(10)) {
                t.at += 1;
                let more = n.unwrap_or(0u32).checked_mul(10);
                let more = more.and_then(|n| n.checked_add(d));
                n = Some(more.filter(|&n| n <= i32::MAX as u32).ok_or_else(|| {
                    error(4007, "Decimal number in regular expression is too large.")
                })?);
            }
            Ok(n)
        };
        let low = number(self)?.ok_or_else(interval)?;
        let (mut high, mut endless) = (None, false);
        if self.eat(',') {
            high = number(self)?;
            endless = high.is_none();
        }
        if !self.eat('}') {
            return Err(interval());
        }
        if high.is_some_and(|h| h < low) {
            return Err(error(
                3693,
                "The maximum is less than the minumum in a {min,max} interval.",
            ));
        }
        Ok((low, high, endless))
    }

    fn group(&mut self) -> Result<()> {
        let mut g = Group {
            flags: self.flags,
            behind: false,
            assertion: false,
        };
        if !self.eat('?') {
            self.groups += 1;
            self.out.push('(');
        } else if self.eat('#') {
            while let Some(c) = self.next() {
                if c == ')' {
                    return Ok(());
                }
            }
            return Err(parentheses());
        } else if let Some(s) = [":", ">", "=", "!", "<=", "<!"]
            .into_iter()
            .find(|s| self.eat_all(s))
        {
            g.behind = s.starts_with('<');
            g.assertion = !matches!(s, ":" | ">");
            self.out.push_str("(?");
            self.out.push_str(s);
        } else if self.eat('<') {
            if !self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                self.at += 1;
                return Err(self.syntax());
            }
            let name = self.name('>')?;
            if self.names.contains(&name) {
                return Err(bad_name());
            }
            let _ = write!(self.out, "(?<{name}>");
            self.names.push(name);
            self.groups += 1;
        } else {
            return self.switches(g);
        }
        self.open.push(g);
        self.last = Last::Nothing;
        Ok(())
    }

    fn name(&mut self, end: char) -> Result<String> {
        let mut name = String::new();
        loop {
            match self.next() {
                Some(c) if c == end && !name.is_empty() => return Ok(name),
                Some(c) if c.is_ascii_alphanumeric() => name.push(c),
                _ => return Err(bad_name()),
            }
        }
    }

    /// `(?i)`, `(?i-m:...)` and their like.
    fn switches(&mut self, g: Group) -> Result<()> {
        let mut on = true;
        let start = self.at;
        let end = loop {
            let Some(c) = self.next() else {
                return Err(if self.at == start {
                    self.syntax()
                } else {
                    error(3900, "Invalid match mode flag in regular expression.")
                });
            };
            match c {
                '-' if on => on = false,
                'i' => self.flags.ignore_case = on,
                'm' => self.flags.lines = on,
                's' => self.flags.all = on,
                'd' => self.flags.unix = on,
                'x' => self.flags.spaced = on,
                'w' => return Err(crate::error::unsupported("the flag (?w)")),
                ':' | ')' => break c,
                _ => return Err(self.syntax()),
            }
        };
        let case = if self.flags.ignore_case { "i" } else { "-i" };
        let _ = write!(self.out, "(?{case}{end}");
        if end == ':' {
            self.open.push(g);
        }
        self.last = Last::Nothing;
        Ok(())
    }

    fn escaped(&mut self) -> Result<()> {
        let c = self.next().ok_or_else(escape)?;
        match c {
            'b' | 'B' | 'A' | 'z' => {
                self.out.push('\\');
                self.out.push(c);
                self.last = Last::Nothing;
            }
            'G' => {
                self.out.push_str(r"\A");
                self.last = Last::Nothing;
            }
            'Z' => {
                let lines = std::mem::take(&mut self.flags.lines);
                self.end();
                self.flags.lines = lines;
            }
            'Q' => {
                while let Some(c) = self.next() {
                    if c == '\\' && self.eat('E') {
                        break;
                    }
                    self.literal(c);
                }
            }
            'E' => {}
            'R' => self.put(END),
            'X' => self.put(r"(?>\r\n|\P{M}\p{M}*|\p{M}+)"),
            'k' => {
                if !self.eat('<') {
                    return Err(escape());
                }
                let name = self.name('>')?;
                if !self.names.contains(&name) {
                    return Err(bad_name());
                }
                self.refers(&format!(r"(?:\k<{name}>)"))?;
            }
            '1'..='9' => {
                let mut n = c as usize - '0' as usize;
                let all = self.text.iter().filter(|&&c| c == '(').count();
                while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
                    if n * 10 + d as usize > all {
                        break;
                    }
                    n = n * 10 + d as usize;
                    self.at += 1;
                }
                self.mentioned = self.mentioned.max(n);
                if n > all {
                    return Err(back_reference());
                }
                self.refers(&format!(r"(?:\{n})"))?;
            }
            c => match self.class(c)? {
                Class::One(c) => self.literal(c),
                Class::Set(s) => self.put(&s),
            },
        }
        Ok(())
    }

    fn refers(&mut self, to: &str) -> Result<()> {
        if self.open.iter().any(|g| g.behind) {
            return Err(behind());
        }
        self.put(to);
        Ok(())
    }

    /// The character or the set after a backslash, outside and inside of brackets.
    fn class(&mut self, c: char) -> Result<Class> {
        Ok(Class::Set(
            match c {
                'd' | 'D' | 's' | 'S' | 'w' | 'W' => return Ok(Class::Set(format!("\\{c}"))),
                'h' => r"[\t\p{Zs}]",
                'H' => r"[^\t\p{Zs}]",
                'v' => ENDS,
                'V' => r"[^\n\x0b\x0c\r\x{85}\x{2028}\x{2029}]",
                'p' | 'P' => return self.property(c == 'P'),
                _ => return self.character(c).map(Class::One),
            }
            .into(),
        ))
    }

    fn character(&mut self, c: char) -> Result<char> {
        Ok(match c {
            'a' => '\x07',
            'e' => '\x1b',
            'f' => '\x0c',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'c' => match self.next() {
                Some(c) => char::from((c as u32 & 31) as u8),
                None => '\0',
            },
            'u' => self.code(16, 4, 4)?,
            'U' => self.code(16, 8, 8)?,
            'x' if self.eat('{') => {
                let c = self.code(16, 1, 6)?;
                if !self.eat('}') {
                    return Err(escape());
                }
                c
            }
            'x' => self.code(16, 1, 2)?,
            '0' => self.code(8, 1, 3)?,
            'N' => return Err(crate::error::unsupported("names of characters")),
            c => c,
        })
    }

    /// The character with a code that has so many digits.
    fn code(&mut self, base: u32, low: usize, high: usize) -> Result<char> {
        let (mut n, mut count) = (0, 0);
        while count < high
            && let Some(d) = self.peek().and_then(|c| c.to_digit(base))
        {
            (n, count) = (n * base + d, count + 1);
            self.at += 1;
        }
        char::from_u32(n)
            .filter(|_| count >= low)
            .ok_or_else(escape)
    }

    /// `\p{...}`
    fn property(&mut self, not: bool) -> Result<Class> {
        if !self.eat('{') {
            return Err(illegal());
        }
        let mut name = String::new();
        loop {
            match self.next() {
                Some('}') => break,
                Some(c) => name.push(c),
                None => return Err(illegal()),
            }
        }
        self.known(&name, not).map(Class::Set)
    }

    /// The set with this name.
    fn known(&self, name: &str, not: bool) -> Result<String> {
        let (not, name) = match name.strip_prefix('^') {
            Some(n) => (!not, n),
            None => (not, name),
        };
        let text = match &name.to_ascii_lowercase()[..] {
            "alnum" => r"[\p{Alphabetic}\p{Nd}]",
            "alpha" => r"\p{Alphabetic}",
            "ascii" => r"[\x00-\x7f]",
            "blank" => r"[\t\p{Zs}]",
            "cntrl" => r"\p{Cc}",
            "digit" => r"\p{Nd}",
            "graph" => r"[^\p{White_Space}\p{Cc}\p{Cs}\p{Cn}]",
            "lower" => r"\p{Lowercase}",
            "print" => r"[^\p{Zl}\p{Zp}\p{Cc}\p{Cs}\p{Cn}]",
            "punct" => r"\p{P}",
            "space" => r"\p{White_Space}",
            "upper" => r"\p{Uppercase}",
            "word" => r"\w",
            "xdigit" => r"[\p{Nd}a-fA-F\x{ff21}-\x{ff26}\x{ff41}-\x{ff46}]",
            _ => {
                let set = format!(r"\p{{{name}}}");
                if compiled(&set).is_err() {
                    return Err(illegal());
                }
                return Ok(if not { format!("[^{set}]") } else { set });
            }
        };
        Ok(if not {
            format!("[^{text}]")
        } else {
            text.into()
        })
    }

    /// A set in brackets, whose first one was read.
    fn set(&mut self) -> Result<String> {
        let mut out = String::from(if self.eat('^') { "[^" } else { "[" });
        let mut first = true;
        // The last single character, which can begin a range.
        let mut low = None;
        loop {
            let c = self.next().ok_or_else(bracket)?;
            let begins = std::mem::take(&mut first);
            let one = match c {
                ']' if !begins => break,
                '[' => {
                    let s = match self.eat(':') {
                        true => self.posix()?,
                        false => self.set()?,
                    };
                    out.push_str(&s);
                    low = None;
                    continue;
                }
                '&' | '-' if !begins && self.peek() == Some(c) => {
                    self.at += 1;
                    if self.peek().is_none_or(|n| n == ']' || n == c) {
                        self.at += 1;
                        return Err(self.syntax());
                    }
                    out.extend([c, c]);
                    low = None;
                    continue;
                }
                '&' | '-' if !begins && self.peek() == Some('[') => {
                    out.extend([c, c]);
                    low = None;
                    continue;
                }
                '-' if low.is_some() && self.peek() != Some(']') => {
                    let to = self.next().ok_or_else(range)?;
                    let to = match to {
                        '\\' => {
                            let c = self.next().ok_or_else(escape)?;
                            match self.class(c)? {
                                Class::One(c) => c,
                                Class::Set(_) => return Err(self.syntax()),
                            }
                        }
                        c => c,
                    };
                    if low.take().is_some_and(|l| l > to) {
                        return Err(range());
                    }
                    out.push('-');
                    push_in_set(&mut out, to);
                    continue;
                }
                '\\' => {
                    let c = self.next().ok_or_else(bracket)?;
                    match self.class(c)? {
                        Class::One(c) => c,
                        Class::Set(s) => {
                            out.push_str(&s);
                            low = None;
                            continue;
                        }
                    }
                }
                c if self.flags.spaced && c.is_whitespace() => {
                    continue;
                }
                c => c,
            };
            push_in_set(&mut out, one);
            low = Some(one);
        }
        out.push(']');
        Ok(out)
    }

    /// `[:name:]` after the colon.
    fn posix(&mut self) -> Result<String> {
        let rest = &self.text[self.at..];
        let Some(end) = rest.windows(2).position(|w| w == [':', ']']) else {
            return match rest.contains(&']') {
                // It is a set in which there is a colon.
                true => {
                    self.at -= 1;
                    self.set()
                }
                false => Err(bracket()),
            };
        };
        let name: String = rest[..end].iter().collect();
        self.at += end + 2;
        self.known(&name, false)
    }
}

fn behind() -> Error {
    error(
        3695,
        "The look-behind assertion exceeds the limit in regular expression.",
    )
}

enum Class {
    One(char),
    Set(String),
}

fn push_in_set(out: &mut String, c: char) {
    if c.is_ascii() && !c.is_ascii_alphanumeric() {
        let _ = write!(out, "\\x{{{:x}}}", c as u32);
    } else {
        out.push(c);
    }
}
