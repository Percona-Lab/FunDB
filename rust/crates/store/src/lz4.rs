//! LZ4 with a dictionary whose text is looked through only once. The library `lz4_flex` does
//! that for each value. The format of a block is a series of
//!
//! ```text
//! token (length of literals, length of match - 4), more of the first length, literals,
//! offset of the match (2 bytes), more of the second length
//! ```
//!
//! where the last 5 bytes are literals and no match begins in the last 12.

/// The farthest that a match can be.
pub(crate) const WINDOW: usize = 65535;
const HASHES: usize = 1 << 14;
const SMALLEST: usize = 4;
const TAIL: usize = 5;
const LAST: usize = 12;

/// Where bytes with a hash were seen, plus 1. Places are counted from the beginning of the
/// dictionary, behind which the value is.
pub(crate) type Places = [u32; HASHES];

pub(crate) fn no_places() -> Box<Places> {
    // A box of zeros that is not made on the stack before.
    vec![0; HASHES]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| Box::new([0; HASHES]))
}

/// A dictionary that is ready for compressing.
#[derive(Debug)]
pub(crate) struct Prepared {
    places: Box<Places>,
}

/// How many of `Places` are used for a value without a dictionary, as a power of two.
fn bits_for(size: usize) -> u32 {
    (size.max(1).ilog2() + 1).clamp(8, HASHES.ilog2())
}

fn hash(b: &[u8], i: usize, bits: u32) -> usize {
    let n = b
        .get(i..i + 8)
        .map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
    ((n << 16).wrapping_mul(0x9e3779b185ebca87) >> (64 - bits)) as usize
}

impl Prepared {
    pub(crate) fn new(text: &[u8]) -> Prepared {
        let mut places = no_places();
        for i in 0..(text.len() + 1).saturating_sub(SMALLEST) {
            places[hash(text, i, HASHES.ilog2())] = i as u32 + 1;
        }
        Prepared { places }
    }

    /// Appends the block of `s` to `out`. `text` is the dictionary and `places` is scratch.
    pub(crate) fn compress(&self, text: &[u8], s: &[u8], places: &mut Places, out: &mut Vec<u8>) {
        places.copy_from_slice(&self.places[..]);
        compress(text, s, places, HASHES.ilog2(), out);
    }
}

/// The same without a dictionary.
pub(crate) fn compress_alone(s: &[u8], places: &mut Places, out: &mut Vec<u8>) {
    let bits = bits_for(s.len());
    places[..1 << bits].fill(0);
    compress(&[], s, places, bits, out);
}

fn compress(text: &[u8], s: &[u8], places: &mut Places, bits: u32, out: &mut Vec<u8>) {
    let before = text.len();
    let byte = |at: usize| {
        if at < before {
            text[at]
        } else {
            s[at - before]
        }
    };
    let (mut done, mut misses, mut i) = (0, 0, 0);
    while i + LAST < s.len() {
        let h = hash(s, i, bits);
        let mut at = places[h] as usize;
        places[h] = (before + i + 1) as u32;
        let mut n = 0;
        if at > 0 && before + i - (at - 1) <= WINDOW {
            at -= 1;
            n = matching(text, s, at, i);
            while n >= SMALLEST && i > done && at > 0 && byte(at - 1) == s[i - 1] {
                (i, at, n) = (i - 1, at - 1, n + 1); // it began before
            }
        }
        if n < SMALLEST {
            i += 1 + (misses >> 6); // what does not compress is passed over faster
            misses += 1;
            continue;
        }
        misses = 0;
        sequence(out, &s[done..i], before + i - at, n);
        i += n;
        done = i;
        if i - 2 + LAST < s.len() {
            places[hash(s, i - 2, bits)] = (before + i - 2 + 1) as u32;
        }
    }
    sequence(out, &s[done..], 0, 0);
}

/// How many bytes of `s` from `i` on are the same as those from place `at` on.
fn matching(text: &[u8], s: &[u8], at: usize, i: usize) -> usize {
    let rest = &s[i..s.len() - TAIL];
    let Some(of_text) = text.get(at..).filter(|t| !t.is_empty()) else {
        return common(&s[at - text.len()..], rest);
    };
    let n = common(of_text, rest);
    if n < of_text.len() {
        n
    } else {
        n + common(s, &rest[n..])
    } // it can go on in `s`
}

fn common(a: &[u8], b: &[u8]) -> usize {
    let mut n = 0;
    for (x, y) in a.as_chunks().0.iter().zip(b.as_chunks().0) {
        let x = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if x != 0 {
            return n + x.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + a[n..]
        .iter()
        .zip(&b[n..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// Appends literals and a match, which the last sequence does not have.
fn sequence(out: &mut Vec<u8>, literals: &[u8], offset: usize, matched: usize) {
    let token = out.len();
    out.push((literals.len().min(15) << 4) as u8);
    if literals.len() >= 15 {
        length(out, literals.len() - 15);
    }
    out.extend_from_slice(literals);
    if matched == 0 {
        return;
    }
    out.extend_from_slice(&(offset as u16).to_le_bytes());
    let more = matched - SMALLEST;
    out[token] |= more.min(15) as u8;
    if more >= 15 {
        length(out, more - 15);
    }
}

fn length(out: &mut Vec<u8>, mut n: usize) {
    while n >= 255 {
        out.push(255);
        n -= 255;
    }
    out.push(n as u8);
}
