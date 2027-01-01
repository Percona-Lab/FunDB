//! Patterns of `LIKE`. The rules are those of Vitess's wildcard matcher (Apache-2.0), which
//! compares character by character, but not the way matches are looked for: that takes at most
//! the length of the text times that of the pattern.

use crate::weights::{ASCII, entry};
use crate::{Collation, decode_char};
use memchr::{memchr, memchr2, memmem};

/// Patterns with more pieces than this after a `%` match nothing. The Go version has this limit.
const MOST_PIECES: usize = 31;

/// A compiled pattern.
pub struct Like {
    how: How,
    /// The ASCII characters that are alike, or nothing if each is only like itself.
    alike: Option<&'static [u8; 128]>,
    levels: usize,
}

enum How {
    Nothing,
    /// A text without wildcards, compared byte by byte.
    Exactly(Box<[u8]>),
    Pieces(Box<Pieces>),
}

struct Pieces {
    first: Piece,
    /// Those that each follow a `%`. They begin with a character.
    others: Vec<Piece>,
    /// Whether the pattern ends with `%`.
    open: bool,
    /// Whether the pattern has only ASCII characters.
    ascii: bool,
    /// Whether all text can be compared byte by byte.
    bytes: bool,
}

/// Characters, or places for any character, that follow each other.
struct Piece {
    chars: Box<[Char]>,
    /// The same as UTF-8 if it can be compared byte by byte.
    text: Option<Box<[u8]>>,
    finder: Option<memmem::Finder<'static>>,
}

#[derive(Clone, Copy)]
struct Char {
    /// `ANY` stands for any character.
    code: u32,
    /// What tells which characters are like it, if that is in the tables.
    entries: Option<[u32; 3]>,
}

const ANY: u32 = u32::MAX;
const MANY: u32 = u32::MAX - 1;

/// For each ASCII character the smallest one that is like it at the first levels.
static ALIKE: [[u8; 128]; 3] = {
    let mut t = [[0; 128]; 3];
    let mut i = 0;
    while i < 3 * 128 {
        let (levels, c) = (i / 128, i % 128);
        let mut o = 0;
        loop {
            let (mut level, mut same) = (0, true);
            while level <= levels {
                same &= ASCII[level][o] == ASCII[level][c];
                level += 1;
            }
            if same {
                break;
            }
            o += 1;
        }
        t[levels][c] = o as u8;
        i += 1;
    }
    t
};

fn entries(c: u32) -> Option<[u32; 3]> {
    Some([entry(c, 0)?, entry(c, 1)?, entry(c, 2)?])
}

impl Like {
    /// Compiles a pattern. `escape` is the character that takes the meaning from the next one;
    /// 0 stands for the backslash.
    pub fn new(pattern: &[u8], escape: char, c: Collation) -> Like {
        let mut escape = escape as u32;
        let changed;
        let mut p = pattern;
        if escape == '%' as u32 || escape == '_' as u32 {
            changed = with_backslash(p, escape);
            (p, escape) = (&changed, '\\' as u32);
        }
        if escape == 0 {
            escape = '\\' as u32;
        }
        let by_code = c.by_code();
        let mut like = Like {
            how: How::Nothing,
            alike: (!by_code).then(|| &ALIKE[c.levels() - 1]),
            levels: if by_code { 0 } else { c.levels() },
        };
        let mut codes = vec![];
        let (mut escaped, mut special, mut rest) = (false, false, p);
        while !rest.is_empty() {
            let Some((code, n)) = decode_char(rest) else {
                return like;
            };
            rest = &rest[n..];
            if std::mem::take(&mut escaped) {
                codes.push(code);
            } else if code == '_' as u32 {
                codes.push(ANY);
                special = true;
            } else if code == '%' as u32 {
                if codes.last() != Some(&MANY) {
                    codes.push(MANY);
                }
                special = true;
            } else if code == escape {
                (escaped, special) = (true, true);
            } else {
                codes.push(code);
            }
        }
        if escaped {
            codes.push(escape);
        }
        like.how = if by_code && !special {
            How::Exactly(p.into())
        } else {
            like.pieces(&codes)
        };
        like
    }

    fn pieces(&self, codes: &[u32]) -> How {
        let mut parts = codes.split(|&c| c == MANY);
        let mut pieces = vec![parts.next().unwrap_or_default().to_vec()];
        let (mut open, mut any) = (false, 0);
        for part in parts {
            // '%_a' is the same as '_%a', so that what is looked for begins with a character.
            let n = part.iter().take_while(|&&c| c == ANY).count();
            any += n;
            open = part.len() == n;
            if !open {
                let before = pieces.len() - 1;
                pieces[before].extend(std::iter::repeat_n(ANY, any));
                any = 0;
                pieces.push(part[n..].to_vec());
            }
        }
        let last = pieces.len() - 1;
        pieces[last].extend(std::iter::repeat_n(ANY, any));
        if last > MOST_PIECES {
            return How::Nothing;
        }
        let ascii = pieces.iter().flatten().all(|&c| c < 0x80 || c == ANY);
        let bytes = self.alike.is_none() && pieces.iter().flatten().all(|&c| c != ANY);
        let mut pieces = pieces.iter().map(|p| self.piece(p));
        let Some(first) = pieces.next() else {
            return How::Nothing;
        };
        How::Pieces(Box::new(Pieces {
            first,
            others: pieces.collect(),
            open,
            ascii,
            bytes,
        }))
    }

    fn piece(&self, codes: &[u32]) -> Piece {
        let chars = codes.iter().map(|&code| Char {
            code,
            entries: if code == ANY || self.levels == 0 {
                None
            } else {
                entries(code)
            },
        });
        let alone = |&c: &u32| match self.alike {
            None => true,
            Some(t) => c < 0x80 && t.iter().filter(|&&x| x == t[c as usize]).count() == 1,
        };
        let text: Option<String> = codes
            .iter()
            .map(|c| alone(c).then(|| char::from_u32(*c))?)
            .collect();
        let finder = text
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|s| memmem::Finder::new(s).into_owned());
        Piece {
            chars: chars.collect(),
            text: text.map(|s| s.into_bytes().into()),
            finder,
        }
    }

    /// Whether `s` is as the pattern says.
    pub fn matches(&self, s: &[u8]) -> bool {
        match &self.how {
            How::Nothing => false,
            How::Exactly(p) => **p == *s,
            How::Pieces(p) => {
                let simple = if s.is_ascii() {
                    p.ascii || p.bytes
                } else {
                    p.bytes && std::str::from_utf8(s).is_ok()
                };
                if simple {
                    p.find(s, |s, p| self.bytes_at(s, p), |s, p| self.find_bytes(s, p))
                } else {
                    p.find(s, |s, p| self.chars_at(s, p), |s, p| self.find_chars(s, p))
                }
            }
        }
    }

    fn bytes_at(&self, s: &[u8], p: &Piece) -> Option<usize> {
        if let Some(t) = &p.text {
            return s.starts_with(t).then_some(t.len());
        }
        let n = p.chars.len();
        let same = |(&b, c): (&u8, &Char)| {
            c.code == ANY
                || match self.alike {
                    Some(t) => t[(b & 127) as usize] == t[(c.code & 127) as usize],
                    None => c.code == b as u32,
                }
        };
        (s.len() >= n && s.iter().zip(&p.chars).all(same)).then_some(n)
    }

    fn find_bytes(&self, s: &[u8], p: &Piece) -> Option<(usize, usize)> {
        if let (Some(f), Some(t)) = (&p.finder, &p.text) {
            return f.find(s).map(|i| (i, i + t.len()));
        }
        let first = p.chars[0].code as u8;
        let (low, high) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
        let mut at = 0;
        while at + p.chars.len() <= s.len() {
            at += match self.alike {
                None => memchr(first, &s[at..])?,
                Some(t) if t[(first & 127) as usize] != 0 => memchr2(low, high, &s[at..])?,
                Some(_) => 0, // one of those that do not count, of which there are many
            };
            if let Some(n) = self.bytes_at(&s[at..], p) {
                return Some((at, at + n));
            }
            at += 1;
        }
        None
    }

    fn same(&self, c: u32, p: &Char) -> bool {
        c == p.code
            || p.entries
                .is_some_and(|e| (0..self.levels).all(|level| entry(c, level) == Some(e[level])))
    }

    fn chars_at(&self, s: &[u8], p: &Piece) -> Option<usize> {
        let mut at = 0;
        for c in &p.chars {
            let (x, n) = decode_char(&s[at..])?;
            if c.code != ANY && !self.same(x, c) {
                return None;
            }
            at += n;
        }
        Some(at)
    }

    fn find_chars(&self, s: &[u8], p: &Piece) -> Option<(usize, usize)> {
        let mut at = 0;
        loop {
            let (x, n) = decode_char(&s[at..])?;
            if self.same(x, &p.chars[0])
                && let Some(len) = self.chars_at(&s[at..], p)
            {
                return Some((at, at + len));
            }
            at += n;
        }
    }
}

impl Pieces {
    /// Looks for the pieces one after the other. `at` tells how long a piece is at the start of a
    /// text, and `find` where it begins and ends.
    #[inline(always)]
    fn find(
        &self,
        s: &[u8],
        at: impl Fn(&[u8], &Piece) -> Option<usize>,
        find: impl Fn(&[u8], &Piece) -> Option<(usize, usize)>,
    ) -> bool {
        let Some(n) = at(s, &self.first) else {
            return false;
        };
        let mut s = &s[n..];
        let Some((last, middle)) = self.others.split_last() else {
            return self.open || s.is_empty();
        };
        for p in middle {
            let Some((_, end)) = find(s, p) else {
                return false;
            };
            s = &s[end..];
        }
        loop {
            let Some((from, end)) = find(s, last) else {
                return false;
            };
            if self.open || end == s.len() {
                return true;
            }
            s = &s[from + decode_char(&s[from..]).map_or(1, |c| c.1)..];
        }
    }
}

/// Changes a pattern whose escape character is one of the wildcards, which then are none.
fn with_backslash(p: &[u8], escape: u32) -> Vec<u8> {
    let text = String::from_utf8_lossy(p);
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c as u32 == escape {
            out.push('\\');
            out.push(chars.next().unwrap_or(c));
        } else {
            if c == '\\' {
                out.push(c);
            }
            out.push(c);
        }
    }
    out.into_bytes()
}
