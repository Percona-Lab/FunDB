//! Weights of characters, and comparing by them.

use crate::Collation::{self, *};
use crate::{decode_char, tables, trim_spaces};
use std::cmp::Ordering;

static DATA: &[u8] = include_bytes!("weights.bin");

const fn u16_at(at: usize) -> u16 {
    DATA[at] as u16 | (DATA[at + 1] as u16) << 8
}

const fn u32_at(at: usize) -> u32 {
    u16_at(at) as u32 | (u16_at(at + 2) as u32) << 16
}

const DIRS: [usize; 3] = [tables::DIR0, tables::DIR1, tables::DIR2];
const BLOCKS: [usize; 3] = [tables::BLOCKS0, tables::BLOCKS1, tables::BLOCKS2];
/// The directory entry of characters whose weights are computed.
const COMPUTED: u16 = 0xffff;

/// The entry of a character for a level, see `rust/reference/collate`, or nothing if its weights
/// are computed.
#[inline]
pub(crate) fn entry(c: u32, level: usize) -> Option<u32> {
    let block = u16_at(DIRS[level] + 2 * (c as usize >> 8));
    if block == COMPUTED {
        return None;
    }
    Some(u32_at(
        BLOCKS[level] + 4 * (block as usize * 256 + (c as usize & 255)),
    ))
}

/// The weights of the ASCII characters for each level. They do not depend on the characters next
/// to them. 0 is for those that do not count.
pub(crate) static ASCII: [[u16; 128]; 3] = {
    let mut t = [[0; 128]; 3];
    let mut i = 0;
    while i < 3 * 128 {
        let (level, c) = (i / 128, i % 128);
        let e = u32_at(BLOCKS[level] + 4 * (u16_at(DIRS[level]) as usize * 256 + c));
        assert!(e >> 24 < 2, "an ASCII character with more than one weight");
        t[level][c] = e as u16;
        i += 1;
    }
    t
};

/// The weights of a character that has none in the tables: of its parts for a Korean syllable,
/// and else two made from its number.
#[cold]
fn computed(c: u32, level: usize) -> ([u16; 3], usize) {
    if (0xac00..=0xd7af).contains(&c) {
        let n = c - 0xac00;
        let parts = [0x1100 + n / 588, 0x1161 + n % 588 / 28, 0x11a7 + n % 28];
        let (mut out, mut len) = ([0; 3], 0);
        for &p in &parts[..if n.is_multiple_of(28) { 2 } else { 3 }] {
            // Those parts have at most one weight each.
            if let Some(e @ 1..) = entry(p, level) {
                out[len] = e as u16;
                len += 1;
            }
        }
        return (out, len);
    }
    if level > 0 {
        return ([if level == 1 { 0x20 } else { 0x02 }, 0, 0], 1);
    }
    let high = (c >> 15) as u16;
    let (a, b) = match c {
        0x17000..=0x18aff => (0xfb00, c - 0x17000),
        0x4e00..=0x9fd5 | 0xfa0e..=0xfa29 => (0xfb40 + high, c & 0x7fff),
        0x3400..=0x4db5
        | 0x20000..=0x2a6d6
        | 0x2a700..=0x2b734
        | 0x2b740..=0x2b81d
        | 0x2b820..=0x2cea1 => (0xfb80 + high, c & 0x7fff),
        _ => (0xfbc0 + high, c & 0x7fff),
    };
    ([a, b as u16 | 0x8000, 0], 2)
}

#[inline]
fn pool(e: u32) -> usize {
    tables::POOL + 2 * (e as usize & 0xffffff)
}

/// Gives the weights of a text at one level, one by one.
pub(crate) struct Weights<'a> {
    rest: &'a [u8],
    level: usize,
    place: usize, // of the next one in the pool
    pooled: usize,
    own: [u16; 3],
    owned: (usize, usize),
}

impl<'a> Weights<'a> {
    pub fn new(rest: &'a [u8], level: usize) -> Self {
        Weights {
            rest,
            level,
            place: 0,
            pooled: 0,
            own: [0; 3],
            owned: (0, 0),
        }
    }

    /// The next one, or 0 at the end.
    #[inline]
    pub fn next(&mut self) -> u16 {
        loop {
            if self.pooled > 0 {
                self.pooled -= 1;
                self.place += 2;
                return u16_at(self.place - 2);
            }
            if self.owned.0 < self.owned.1 {
                self.owned.0 += 1;
                return self.own[self.owned.0 - 1];
            }
            let Some((c, n)) = decode_char(self.rest) else {
                return 0;
            };
            self.rest = &self.rest[n..];
            match entry(c, self.level) {
                Some(e) if e >> 24 == 1 => return e as u16,
                Some(e) => (self.place, self.pooled) = (pool(e), e as usize >> 24),
                None => {
                    let (own, n) = computed(c, self.level);
                    (self.own, self.owned) = (own, (0, n));
                }
            }
        }
    }
}

/// Orders two texts.
pub fn compare(a: &[u8], b: &[u8], c: Collation) -> Ordering {
    match c {
        Binary => return a.cmp(b),
        BinaryPad => return trim_spaces(a).cmp(trim_spaces(b)),
        _ => {}
    }
    let (mut a, mut b) = (a, b);
    if c == IgnoreCasePad {
        (a, b) = (trim_spaces(a), trim_spaces(b));
    }
    if a == b {
        return Ordering::Equal;
    }
    // What both begin with makes no difference at any level.
    while let (Some((x, more_a)), Some((y, more_b))) =
        (a.split_first_chunk::<8>(), b.split_first_chunk::<8>())
    {
        if x != y || u64::from_ne_bytes(*x) & 0x8080808080808080 != 0 {
            break;
        }
        (a, b) = (more_a, more_b);
    }
    if c.levels() == 1 {
        return compare_first(a, b);
    }
    for level in 0..c.levels() {
        let (mut x, mut y) = (Weights::new(a, level), Weights::new(b, level));
        loop {
            let (v, w) = (x.next(), y.next());
            if v != w {
                return v.cmp(&w);
            }
            if v == 0 {
                break;
            }
        }
    }
    Ordering::Equal
}

/// Orders two texts by their weights of the first level.
fn compare_first(mut a: &[u8], mut b: &[u8]) -> Ordering {
    let table = &ASCII[0];
    while let (Some((&x, more_a)), Some((&y, more_b))) = (a.split_first(), b.split_first()) {
        if (x | y) >= 0x80 {
            break;
        }
        let (v, w) = (table[(x & 127) as usize], table[(y & 127) as usize]);
        if v == w {
            (a, b) = (more_a, more_b);
        } else if v == 0 {
            a = more_a;
        } else if w == 0 {
            b = more_b;
        } else {
            return v.cmp(&w);
        }
    }
    let (mut x, mut y) = (Weights::new(a, 0), Weights::new(b, 0));
    loop {
        let (v, w) = (x.next(), y.next());
        if v != w || v == 0 {
            return v.cmp(&w);
        }
    }
}

/// Whether two texts are equal.
#[inline]
pub fn equal(a: &[u8], b: &[u8], c: Collation) -> bool {
    match c {
        Binary => a == b,
        _ => compare(a, b, c) == Ordering::Equal,
    }
}

/// Appends the weights by which texts are compared, as WEIGHT_STRING() of MySQL shows them: two
/// bytes each with zeros between the levels, or three for each character of a collation by code.
pub fn append_weights(out: &mut Vec<u8>, s: &[u8], c: Collation) {
    let levels = match c {
        Collation::Binary => return out.extend_from_slice(s),
        Collation::BinaryPad => {
            let mut rest = s;
            while let Some((c, n)) = decode_char(rest) {
                out.extend_from_slice(&c.to_be_bytes()[1..]);
                rest = &rest[n..];
            }
            return;
        }
        Collation::CaseSensitive => 3,
        Collation::IgnoreCaseOnly => 2,
        Collation::IgnoreCase | Collation::IgnoreCasePad => 1,
    };
    for level in 0..levels {
        if level > 0 {
            out.extend_from_slice(&[0, 0]);
        }
        let mut weights = Weights::new(s, level);
        loop {
            match weights.next() {
                0 => break,
                w => out.extend_from_slice(&w.to_be_bytes()),
            }
        }
    }
}
