//! Reads JSON texts.

use super::*;

/// What is wrong with a text, and at which byte.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fault {
    pub text: &'static str,
    pub at: usize,
}

pub const TOO_DEEP: &str = "The JSON document exceeds the maximum depth.";

struct Parser<'s, 'b> {
    s: &'s [u8],
    at: usize,
    b: &'b mut Builder,
}

/// Reads a text, which has to be UTF-8, and adds the document to `b`.
pub fn parse(s: &[u8], b: &mut Builder) -> Result<(), Fault> {
    let mut p = Parser { s, at: 0, b };
    p.space();
    if p.at == s.len() {
        return p.fail("The document is empty.");
    }
    p.value(1)?;
    p.space();
    if p.at < s.len() {
        return p.fail("The document root must not be followed by other values.");
    }
    Ok(())
}

/// Reads a text in quotes, whose first one is at `at`, and appends it to `out`. Returns where the
/// rest begins.
pub(super) fn quoted(s: &[u8], at: usize, out: &mut Vec<u8>) -> Result<usize, Fault> {
    let mut at = at + 1;
    let fail = |text, at| Err(Fault { text, at });
    loop {
        let from = at;
        while s
            .get(at)
            .is_some_and(|c| !matches!(c, b'"' | b'\\' | 0..0x20))
        {
            at += 1;
        }
        out.extend_from_slice(&s[from..at]);
        match s.get(at) {
            Some(b'"') => return Ok(at + 1),
            Some(b'\\') => {}
            Some(_) => return fail("Invalid encoding in string.", at),
            None => return fail("Missing a closing quotation mark in string.", at),
        }
        let c = match s.get(at + 1) {
            None => return fail("Missing a closing quotation mark in string.", at + 1),
            Some(b'u') => {
                let (c, next) = escape(s, at + 2)?;
                at = next;
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            Some(b'b') => 8,
            Some(b'f') => 12,
            Some(b'n') => b'\n',
            Some(b'r') => b'\r',
            Some(b't') => b'\t',
            Some(&c @ (b'"' | b'\\' | b'/')) => c,
            Some(_) => return fail("Invalid escape character in string.", at),
        };
        out.push(c);
        at += 2;
    }
}

/// The character whose number follows \u at `at`, and where the rest begins.
fn escape(s: &[u8], at: usize) -> Result<(char, usize), Fault> {
    let hex = |at: usize| {
        let digits = s.get(at..at + 4)?;
        let digit = |n: u32, c: &u8| Some(n << 4 | (*c as char).to_digit(16)?);
        digits.iter().try_fold(0, digit)
    };
    let fail = |text, at| Err(Fault { text, at });
    let Some(n) = hex(at) else {
        let text = "Incorrect hex digit after \\u escape in string.";
        return fail(text, at + 4);
    };
    if let Some(c) = char::from_u32(n) {
        return Ok((c, at + 4));
    }
    let broken = "The surrogate pair in string is invalid.";
    if s.get(at + 4..at + 6) != Some(b"\\u") {
        return fail(broken, at + 4);
    }
    match hex(at + 6) {
        Some(low @ 0xdc00..0xe000) if n < 0xdc00 => {
            let c = 0x10000 + ((n - 0xd800) << 10) + (low - 0xdc00);
            Ok((char::from_u32(c).unwrap_or_default(), at + 10))
        }
        _ => fail(broken, at + 10),
    }
}

impl Parser<'_, '_> {
    fn fail<T>(&self, text: &'static str) -> Result<T, Fault> {
        Err(Fault { text, at: self.at })
    }

    fn space(&mut self) {
        while matches!(self.s.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn next(&mut self, c: u8) -> bool {
        self.space();
        let is = self.s.get(self.at) == Some(&c);
        self.at += is as usize;
        is
    }

    fn value(&mut self, depth: u8) -> Result<(), Fault> {
        self.space();
        let Some(&c) = self.s.get(self.at) else {
            return self.fail("Invalid value.");
        };
        match c {
            b'{' | b'[' if depth > MAX_DEPTH => self.fail(TOO_DEEP),
            b'{' | b'[' => self.list(c == b'{', depth),
            b'"' => {
                let (s, mut at, mut fault) = (self.s, self.at, None);
                self.b.text_from(|out| match quoted(s, at, out) {
                    Ok(next) => at = next,
                    Err(e) => fault = Some(e),
                });
                self.at = at;
                fault.map_or(Ok(()), Err)
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => {
                let rest = &self.s[self.at..];
                let size = if rest.starts_with(b"true") {
                    self.b.bool(true);
                    4
                } else if rest.starts_with(b"false") {
                    self.b.bool(false);
                    5
                } else if rest.starts_with(b"null") {
                    self.b.null();
                    4
                } else {
                    return self.fail("Invalid value.");
                };
                self.at += size;
                Ok(())
            }
        }
    }

    fn list(&mut self, object: bool, depth: u8) -> Result<(), Fault> {
        self.at += 1;
        let end = if object { b'}' } else { b']' };
        let m = self.b.open();
        let mut more = !self.next(end);
        while more {
            if object {
                self.space();
                if self.s.get(self.at) != Some(&b'"') {
                    return self.fail("Missing a name for object member.");
                }
                let (s, mut at, mut fault) = (self.s, self.at, None);
                self.b.key_from(|out| match quoted(s, at, out) {
                    Ok(next) => at = next,
                    Err(e) => fault = Some(e),
                });
                self.at = at;
                if let Some(e) = fault {
                    return Err(e);
                }
                if !self.next(b':') {
                    return self.fail("Missing a colon after a name of object member.");
                }
            }
            self.value(depth + 1)?;
            more = self.next(b',');
            if !more && !self.next(end) {
                return self.fail(match object {
                    true => "Missing a comma or '}' after an object member.",
                    false => "Missing a comma or ']' after an array element.",
                });
            }
        }
        match self.b.close(m, object) {
            true => Ok(()),
            false => self.fail(TOO_DEEP),
        }
    }

    fn digits(&mut self) -> bool {
        let from = self.at;
        while self.s.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        self.at > from
    }

    fn number(&mut self) -> Result<(), Fault> {
        let from = self.at;
        self.at += (self.s[from] == b'-') as usize;
        if self.s.get(self.at) == Some(&b'0') {
            self.at += 1;
        } else if !self.digits() {
            return self.fail("Invalid value.");
        }
        let whole = self.at;
        if self.s.get(self.at) == Some(&b'.') {
            self.at += 1;
            if !self.digits() {
                return self.fail("Miss fraction part in number.");
            }
        }
        if matches!(self.s.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            self.at += matches!(self.s.get(self.at), Some(b'+' | b'-')) as usize;
            if !self.digits() {
                return self.fail("Miss exponent in number.");
            }
        }
        // It only has ASCII characters.
        let text = std::str::from_utf8(&self.s[from..self.at]).unwrap_or_default();
        if whole == self.at {
            if let Ok(n) = text.parse() {
                self.b.int(n);
                return Ok(());
            }
            if let Ok(n) = text.parse() {
                self.b.uint(n);
                return Ok(());
            }
        }
        match text.parse::<f64>() {
            Ok(f) if f.is_finite() => self.b.double(f),
            _ => return self.fail("Number too big to be stored in double."),
        }
        Ok(())
    }
}
