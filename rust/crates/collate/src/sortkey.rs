//! Sort keys: bytes that sort as the collation sorts text. Texts that it takes for equal have
//! equal sort keys. They are stored in the keys of rows and indexes, so they must not change.
//!
//! A weight of the first level takes one byte if an ASCII character has it, as most characters of
//! most texts do, and else two. The first bytes of those with two lie between the codes of their
//! neighbours:
//!
//! ```text
//! 0x01                     between levels
//! 0x02 and more            weights in their order, with a code of its own for those of ASCII
//!                          characters, and one for each 256 (or fewer) weights between them
//! ```
//!
//! A character whose weights are computed, such as a Chinese one, has two. The first takes one
//! byte, as there are few of them, and the second two bytes as they are.
//!
//! At the other levels nearly all weights are the smallest one that there is. Runs of it take one
//! byte, which is smaller the longer the run is if a larger weight follows, and else larger.

use crate::Collation::{self, *};
use crate::weights::{ASCII, Weights, entry};
use crate::{decode_char, trim_spaces};

/// Weights in the tables are below this.
const TABLED: usize = 0x5500;

/// The weight of U+FFFD, the only larger one in the tables. No other follows it.
const REPLACEMENT: u16 = 0xfffd;

/// The place of the first of two computed weights among all of them.
const fn computed(w: u16) -> u8 {
    match w {
        ..0xfb40 => 0,
        0xfb40..0xfb80 => 1 + (w & 1) as u8,
        0xfb80..0xfbc0 => 3 + (w & 7) as u8,
        0xfbc0..REPLACEMENT => 11 + (w & 0x3f) as u8,
        _ => 11 + 0x22,
    }
}

struct Codes {
    /// The code of each weight, in the lower byte if it has only one.
    of: [u16; TABLED],
    /// The one for the first of computed weights.
    computed: u8,
    /// The ASCII character without capital letters for each code of one byte, or 0.
    ascii: [u8; 256],
}

static CODES: Codes = {
    let mut t = Codes {
        of: [0; TABLED],
        computed: 0,
        ascii: [0; 256],
    };
    let mut is_ascii = [0u8; TABLED];
    let mut c = 0;
    while c < 128 {
        let w = ASCII[0][c] as usize;
        if w != 0 && !(c as u8).is_ascii_uppercase() {
            assert!(
                is_ascii[w] == 0,
                "two ASCII characters with the same weight"
            );
            is_ascii[w] = c as u8;
        }
        c += 1;
    }
    let (mut code, mut second, mut w) = (1, 256, 1);
    while w < TABLED {
        if is_ascii[w] != 0 {
            code += 1;
            t.of[w] = code;
            t.ascii[code as usize] = is_ascii[w];
            second = 256;
        } else {
            if second == 256 {
                code += 1;
                second = 0;
            }
            t.of[w] = code << 8 | second;
            second += 1;
        }
        w += 1;
    }
    t.computed = code as u8 + 1;
    assert!(code as usize + 1 + computed(REPLACEMENT) as usize <= 255);
    t
};

/// The codes of the ASCII characters, 0 for those that do not count.
static ASCII_CODES: [u8; 128] = {
    let mut t = [0; 128];
    let mut c = 0;
    while c < 128 {
        t[c] = CODES.of[ASCII[0][c] as usize] as u8;
        c += 1;
    }
    t
};

/// Appends the sort key of a text.
pub fn append_sort_key(out: &mut Vec<u8>, s: &[u8], c: Collation) {
    match c {
        Binary => out.extend_from_slice(s),
        BinaryPad => out.extend_from_slice(trim_spaces(s)),
        IgnoreCase => {
            first_level(out, s);
        }
        IgnoreCasePad => {
            first_level(out, trim_spaces(s));
        }
        CaseSensitive | IgnoreCaseOnly => {
            let ascii = first_level(out, s);
            out.push(1);
            if ascii {
                let mut run = Run::default();
                run.usual(out, s.len()); // as they have no accents
                run.end(out);
            } else {
                other_level(out, s, 1, 0x20);
            }
            if c == CaseSensitive {
                out.push(1);
                if ascii {
                    case_level(out, s)
                } else {
                    other_level(out, s, 2, 0x02)
                }
            }
        }
    }
}

/// Appends the sort key of the beginning of a text: of as many weights for collations without
/// case and accents, so that equal texts stay equal, and else of as many characters.
pub fn append_sort_key_prefix(out: &mut Vec<u8>, s: &[u8], c: Collation, n: usize) {
    if c.folds() {
        let s = if c == IgnoreCasePad {
            trim_spaces(s)
        } else {
            s
        };
        return push_weights(out, Weights::new(s, 0), n);
    }
    let mut at = 0;
    for _ in 0..n {
        at += decode_char(&s[at..]).map_or(usize::from(at < s.len()), |c| c.1);
    }
    append_sort_key(out, &s[..at], c);
}

/// Appends the weights of the first level. Returns whether all characters are ASCII and count.
fn first_level(out: &mut Vec<u8>, s: &[u8]) -> bool {
    let from = out.len();
    let mut all = true;
    out.extend(s.iter().map(|&c| {
        let code = ASCII_CODES[(c & 127) as usize];
        all &= (c < 0x80) & (code != 0);
        code
    }));
    if all {
        return true;
    }
    out.truncate(from);
    let mut rest = s;
    while let Some((c, n)) = decode_char(rest) {
        let (this, more) = rest.split_at(n);
        rest = more;
        match entry(c, 0) {
            Some(e) if e >> 24 == 0 => {}
            Some(e) if e >> 24 == 1 && (e as u16 as usize) < TABLED => {
                push_code(out, CODES.of[e as u16 as usize])
            }
            _ => push_weights(out, Weights::new(this, 0), usize::MAX),
        }
    }
    false
}

#[inline]
fn push_code(out: &mut Vec<u8>, code: u16) {
    if code < 256 {
        out.push(code as u8)
    } else {
        out.extend_from_slice(&code.to_be_bytes())
    }
}

/// Appends at most `n` weights.
fn push_weights(out: &mut Vec<u8>, mut weights: Weights, n: usize) {
    let mut second = false; // of a computed pair
    for _ in 0..n {
        let w = weights.next();
        if w == 0 {
            return;
        }
        if std::mem::take(&mut second) {
            out.extend_from_slice(&w.to_be_bytes());
            continue;
        }
        match CODES.of.get(w as usize) {
            Some(&code) => push_code(out, code),
            None => {
                out.push(CODES.computed + computed(w));
                second = w != REPLACEMENT;
            }
        }
    }
}

/// The longest run in one byte, plus 1.
const RUN: usize = 64;

/// The usual weights of a level that were not appended yet.
#[derive(Default)]
struct Run(usize);

impl Run {
    fn usual(&mut self, out: &mut Vec<u8>, n: usize) {
        let all = self.0 + n;
        out.resize(out.len() + all / RUN, 2 + RUN as u8);
        self.0 = all % RUN;
    }

    /// Appends a weight that is by `more` above the usual one.
    fn other(&mut self, out: &mut Vec<u8>, more: u16) {
        out.push((2 + 2 * RUN - self.0) as u8);
        self.0 = 0;
        if more < 0xf0 {
            out.push(more as u8);
        } else {
            out.extend_from_slice(&[0xf0 + (more >> 8) as u8, more as u8]);
        }
    }

    fn end(self, out: &mut Vec<u8>) {
        if self.0 > 0 {
            out.push(2 + self.0 as u8);
        }
    }
}

/// Appends the weights of the second or third level, of which `usual` is the smallest.
fn other_level(out: &mut Vec<u8>, s: &[u8], level: usize, usual: u16) {
    let (mut run, mut weights) = (Run::default(), Weights::new(s, level));
    loop {
        match weights.next() {
            0 => return run.end(out),
            w if w == usual => run.usual(out, 1),
            w => run.other(out, w.saturating_sub(usual)),
        }
    }
}

/// Appends the weights of the third level of ASCII characters that count.
fn case_level(out: &mut Vec<u8>, s: &[u8]) {
    let (mut run, mut from) = (Run::default(), 0);
    for (i, &c) in s.iter().enumerate() {
        let w = ASCII[2][(c & 127) as usize];
        if w != 0x02 {
            run.usual(out, i - from);
            run.other(out, w - 0x02);
            from = i + 1;
        }
    }
    run.usual(out, s.len() - from);
    run.end(out);
}

/// All ASCII characters that count have the usual weight of the second level, and none less
/// than the usual one of the third.
const _: () = {
    let mut c = 0;
    while c < 128 {
        assert!(ASCII[0][c] == 0 || ASCII[1][c] == 0x20 && ASCII[2][c] >= 0x02);
        c += 1;
    }
};

/// What the sort key of a text tells about it, for collations without case and accents.
pub enum Folding {
    /// `text_of_sort_key` gives back the text.
    Same,
    /// It gives back the text in small letters.
    Small,
    /// The text cannot be told from it.
    Other,
}

/// Finds out what the sort key of a text in a collation without case and accents tells. A
/// collation that pads also loses the spaces at the end.
pub fn folds_to_sort_key(s: &[u8], c: Collation) -> Folding {
    let (mut all, mut small) = (true, true);
    for &b in s {
        all &= (b < 0x80) & (ASCII_CODES[(b & 127) as usize] != 0);
        small &= !b.is_ascii_uppercase();
    }
    if !all || !c.folds() || c.pads() && s.last() == Some(&b' ') {
        Folding::Other
    } else if small {
        Folding::Same
    } else {
        Folding::Small
    }
}

/// Writes the text in small letters that has this sort key, which is as long. Returns false if
/// it has other characters than ASCII.
pub fn text_of_sort_key(out: &mut [u8], key: &[u8]) -> bool {
    let mut all = out.len() == key.len();
    for (o, &k) in out.iter_mut().zip(key) {
        *o = CODES.ascii[k as usize];
        all &= *o != 0;
    }
    all
}
