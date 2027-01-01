//! The encoding of keys: that of FoundationDB's tuple layer (Apache-2.0), in which keys sort as
//! their elements do.

use crate::Error;
use crate::decimal::Num;
use memchr::memchr;
use std::borrow::Cow;

const DAMAGED: Error = Error::Corrupt("key");

const NIL: u8 = 0x00;
const BYTES: u8 = 0x01;
const TEXT: u8 = 0x02;
const NESTED: u8 = 0x05;
const NEGATIVE: u8 = 0x0b;
const ZERO: u8 = 0x14;
const POSITIVE: u8 = 0x1d;
const FLOAT: u8 = 0x20;
const DOUBLE: u8 = 0x21;
const FALSE: u8 = 0x26;
const TRUE: u8 = 0x27;
const UUID: u8 = 0x30;
const VERSIONSTAMP: u8 = 0x33;

/// Bytes of a versionstamp with the number of the user.
const STAMP: usize = 12;

/// Appends elements to a key.
pub trait Pack {
    fn put_nil(&mut self);
    fn put_int(&mut self, i: i64);
    fn put_uint(&mut self, u: u64);
    fn put_num(&mut self, n: &Num);
    fn put_double(&mut self, f: f64);
    fn put_bytes(&mut self, s: &[u8]);
    fn put_text(&mut self, s: &str);
    /// Puts bytes that `write` appends.
    fn put_made(&mut self, write: impl FnOnce(&mut Vec<u8>));
}

impl Pack for Vec<u8> {
    #[inline]
    fn put_nil(&mut self) {
        self.push(NIL);
    }

    #[inline]
    fn put_int(&mut self, i: i64) {
        if i >= 0 {
            return self.put_uint(i as u64);
        }
        let u = i.unsigned_abs();
        let n = 8 - u.leading_zeros() as usize / 8;
        self.push(ZERO - n as u8);
        self.extend_from_slice(&(!u).to_be_bytes()[8 - n..]);
    }

    #[inline]
    fn put_uint(&mut self, u: u64) {
        let n = 8 - u.leading_zeros() as usize / 8;
        self.push(ZERO + n as u8);
        self.extend_from_slice(&u.to_be_bytes()[8 - n..]);
    }

    fn put_num(&mut self, n: &Num) {
        let mut b = n.magnitude();
        // No number here has 256 bytes, as decimals have at most some hundred digits.
        let len = b.len() as u8;
        if n.is_negative() {
            b.iter_mut().for_each(|b| *b = !*b);
            if len > 8 {
                self.extend_from_slice(&[NEGATIVE, !len])
            } else {
                self.push(ZERO - len)
            }
        } else if len > 8 {
            self.extend_from_slice(&[POSITIVE, len]);
        } else {
            self.push(ZERO + len);
        }
        self.extend_from_slice(&b);
    }

    fn put_double(&mut self, f: f64) {
        let b = f.to_bits();
        self.push(DOUBLE);
        self.extend_from_slice(&(if b >> 63 == 1 { !b } else { b | 1 << 63 }).to_be_bytes());
    }

    #[inline]
    fn put_bytes(&mut self, s: &[u8]) {
        self.push(BYTES);
        put_escaped(self, s);
    }

    #[inline]
    fn put_text(&mut self, s: &str) {
        self.push(TEXT);
        put_escaped(self, s.as_bytes());
    }

    #[inline]
    fn put_made(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        self.push(BYTES);
        let from = self.len();
        write(self);
        if let Some(i) = memchr(0, &self[from..]) {
            let rest = self.split_off(from + i);
            put_escaped(self, &rest);
        } else {
            self.push(0);
        }
    }
}

/// Appends bytes with 0xff after each 0, and a 0 at the end.
fn put_escaped(out: &mut Vec<u8>, mut s: &[u8]) {
    while let Some(i) = memchr(0, s) {
        out.extend_from_slice(&s[..=i]);
        out.push(0xff);
        s = &s[i + 1..];
    }
    out.extend_from_slice(s);
    out.push(0);
}

/// An element of a key.
#[derive(Clone, Debug)]
pub enum Element<'a> {
    Nil,
    Bytes(Cow<'a, [u8]>),
    Text(Cow<'a, [u8]>),
    Int(i64),
    /// An integer above the largest of `Int`.
    Uint(u64),
    /// An integer that does not fit 64 bits.
    Num(Num),
    Float(f32),
    Double(f64),
    Bool(bool),
    Uuid([u8; 16]),
    Versionstamp([u8; STAMP]),
    Nested(Vec<Element<'a>>),
}

impl Element<'_> {
    pub fn as_int(&self) -> Option<i64> {
        if let Element::Int(i) = self {
            Some(*i)
        } else {
            None
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        if let Element::Text(s) = self {
            std::str::from_utf8(s).ok()
        } else {
            None
        }
    }
}

/// Reads the elements of a key one by one.
pub struct Reader<'a> {
    pub rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(rest: &'a [u8]) -> Self {
        Reader { rest }
    }

    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (a, b) = self.rest.split_at_checked(n).ok_or(DAMAGED)?;
        self.rest = b;
        Ok(a)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| DAMAGED)
    }

    /// Passes over bytes up to the 0 at their end and returns them as they are stored, and
    /// whether there are escaped ones among them.
    #[inline]
    fn stored(&mut self) -> Result<(&'a [u8], bool), Error> {
        let (s, mut at, mut escaped) = (self.rest, 0, false);
        loop {
            at += memchr(0, s.get(at..).ok_or(DAMAGED)?).ok_or(DAMAGED)?;
            if s.get(at + 1) != Some(&0xff) {
                self.rest = &s[at + 1..];
                return Ok((&s[..at], escaped));
            }
            (at, escaped) = (at + 2, true);
        }
    }

    fn bytes(&mut self) -> Result<Cow<'a, [u8]>, Error> {
        let (s, escaped) = self.stored()?;
        Ok(if escaped {
            Cow::Owned(unescaped(s))
        } else {
            Cow::Borrowed(s)
        })
    }

    /// Reads bytes as they are stored, and whether there are escaped ones, if they come next.
    #[inline]
    pub fn stored_bytes(&mut self) -> Result<Option<(&'a [u8], bool)>, Error> {
        if self.rest.first() != Some(&BYTES) {
            return Ok(None);
        }
        self.rest = &self.rest[1..];
        self.stored().map(Some)
    }

    /// Whether NULL comes next, which is passed over then.
    #[inline]
    pub fn nil(&mut self) -> bool {
        let nil = self.rest.first() == Some(&NIL);
        if nil {
            self.rest = &self.rest[1..];
        }
        nil
    }

    /// Reads an integer of up to 64 bits if one comes next. The flag tells that it is negative.
    #[inline]
    pub fn integer(&mut self) -> Result<Option<(u64, bool)>, Error> {
        let Some(&code @ 0x0c..=0x1c) = self.rest.first() else {
            return Ok(None);
        };
        let size = code.abs_diff(ZERO) as usize;
        let b = self.rest.get(1..=size).ok_or(DAMAGED)?;
        let n = match *b {
            [] => 0,
            [a] => a as u64,
            [a, b] => u16::from_be_bytes([a, b]) as u64,
            [a, b, c] => u32::from_be_bytes([0, a, b, c]) as u64,
            // Two halves that can have bytes in common.
            [a, b, c, d, ..] => {
                let low = self.rest[size - 3..=size]
                    .first_chunk()
                    .map_or(0, |b| u32::from_be_bytes(*b));
                (u32::from_be_bytes([a, b, c, d]) as u64) << (8 * (size - 4)) | low as u64
            }
        };
        if code >= ZERO {
            self.rest = &self.rest[1 + size..];
            return Ok(Some((n, false)));
        }
        let n = n.wrapping_sub(u64::MAX >> (64 - 8 * size));
        if n >> 63 == 0 {
            return Ok(None); // below the smallest 64-bit integer
        }
        self.rest = &self.rest[1 + size..];
        Ok(Some((n, true)))
    }

    /// Reads the next element.
    pub fn element(&mut self) -> Result<Element<'a>, Error> {
        if let Some((n, negative)) = self.integer()? {
            return Ok(if negative || n >> 63 == 0 {
                Element::Int(n as i64)
            } else {
                Element::Uint(n)
            });
        }
        let code = self.take(1)?[0];
        Ok(match code {
            NIL => Element::Nil,
            BYTES => Element::Bytes(self.bytes()?),
            TEXT => Element::Text(self.bytes()?),
            NEGATIVE | 0x0c | POSITIVE => {
                let len = match code {
                    NEGATIVE => !self.take(1)?[0],
                    POSITIVE => self.take(1)?[0],
                    _ => 8,
                };
                let mut b = self.take(len as usize)?.to_vec();
                let negative = code != POSITIVE;
                if negative {
                    b.iter_mut().for_each(|b| *b = !*b);
                }
                Element::Num(Num::from_magnitude(negative, &b))
            }
            FLOAT => {
                let b = u32::from_be_bytes(self.array()?);
                Element::Float(f32::from_bits(if b >> 31 == 0 { !b } else { b ^ 1 << 31 }))
            }
            DOUBLE => {
                let b = u64::from_be_bytes(self.array()?);
                Element::Double(f64::from_bits(if b >> 63 == 0 { !b } else { b ^ 1 << 63 }))
            }
            FALSE | TRUE => Element::Bool(code == TRUE),
            UUID => Element::Uuid(self.array()?),
            VERSIONSTAMP => Element::Versionstamp(self.array()?),
            NESTED => self.nested()?,
            _ => return Err(DAMAGED),
        })
    }

    /// Nested tuples are not used for keys of FunDB, so those within others are an error, which
    /// also limits the depth.
    fn nested(&mut self) -> Result<Element<'a>, Error> {
        let mut list = vec![];
        loop {
            match (self.rest.first(), self.rest.get(1)) {
                (Some(&NIL), Some(0xff)) => {
                    self.rest = &self.rest[2..];
                    list.push(Element::Nil);
                }
                (Some(&NIL), _) => {
                    self.rest = &self.rest[1..];
                    return Ok(Element::Nested(list));
                }
                (Some(&NESTED), _) | (None, _) => return Err(DAMAGED),
                _ => list.push(self.element()?),
            }
        }
    }
}

/// Takes the 0xff after each 0 away.
pub fn unescaped(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = memchr(0, rest) {
        out.extend_from_slice(&rest[..=i]);
        rest = rest.get(i + 2..).unwrap_or_default();
    }
    out.extend_from_slice(rest);
    out
}

/// Reads all elements of a key.
pub fn unpack(b: &[u8]) -> Result<Vec<Element<'_>>, Error> {
    let mut r = Reader::new(b);
    let mut out = vec![];
    while !r.is_empty() {
        out.push(r.element()?);
    }
    Ok(out)
}
