//! What has arrived and was not used yet.

use crate::codec::LONGEST;
use std::ops::Range;
use zeroize::Zeroize;

/// A buffer whose bytes from `at` to `end` are in use. It has no memory until something arrives.
#[derive(Default)]
pub struct Input {
    bytes: Vec<u8>,
    at: usize,
    end: usize,
    /// How much of the payload that begins at `at` + 4 is already in one piece.
    joined: usize,
}

/// What is wrong with a packet.
pub enum Fault {
    TooLarge,
    OutOfOrder,
}

impl Input {
    pub fn is_empty(&self) -> bool {
        self.at == self.end
    }

    /// Whether nothing has arrived here yet.
    pub fn is_untouched(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn unread(&self) -> &[u8] {
        &self.bytes[self.at..self.end]
    }

    pub fn unread_mut(&mut self) -> &mut [u8] {
        &mut self.bytes[self.at..self.end]
    }

    pub fn consume(&mut self, n: usize) {
        self.at = (self.at + n).min(self.end);
    }

    pub fn slice(&self, r: Range<usize>) -> &[u8] {
        &self.bytes[r]
    }

    /// Room for more, at least one byte. An empty buffer gets `first` bytes, and a full one
    /// twice as many as it had.
    pub fn space(&mut self, first: usize) -> &mut [u8] {
        if self.is_empty() {
            (self.at, self.end) = (0, 0);
        }
        if self.end == self.bytes.len() {
            if self.at > 0 {
                self.bytes.copy_within(self.at..self.end, 0);
                (self.at, self.end) = (0, self.end - self.at);
            } else {
                self.bytes.resize((2 * self.end).max(first).max(1), 0);
            }
        }
        &mut self.bytes[self.end..]
    }

    /// Room for exactly `n` bytes.
    pub fn room(&mut self, n: usize) -> &mut [u8] {
        self.space(n);
        if self.bytes.len() - self.end < n {
            self.bytes.resize(self.end + n, 0);
        }
        &mut self.bytes[self.end..self.end + n]
    }

    /// Tells that the first `n` bytes of `space` have something.
    pub fn filled(&mut self, n: usize) {
        self.end += n;
    }

    pub fn extend(&mut self, s: &[u8]) {
        self.room(s.len()).copy_from_slice(s);
        self.filled(s.len());
    }

    /// Gives the memory back if nothing is unread.
    pub fn release(&mut self) {
        if self.is_empty() {
            *self = Input::default();
        }
    }

    /// Overwrites what is already used, which had a password.
    pub fn forget(&mut self) {
        let at = self.at;
        self.bytes[..at].zeroize();
        let end = self.end;
        self.bytes[end..].zeroize();
    }

    /// The place of the next payload, which then counts as used. Returns None if it has not
    /// arrived completely, and fails if it has `limit` bytes or more. Its packets are numbered from `seq`, unless that is None.
    pub fn packet(
        &mut self,
        seq: &mut u8,
        ordered: bool,
        limit: usize,
    ) -> Result<Option<Range<usize>>, Fault> {
        loop {
            let header = match self.joined {
                0 => self.at,
                n => self.at + 4 + n,
            };
            let Some(&[a, b, c, s]) = self.bytes[header..self.end].first_chunk() else {
                return Ok(None);
            };
            let n = u32::from_le_bytes([a, b, c, 0]) as usize;
            if ordered && s != *seq {
                return Err(Fault::OutOfOrder);
            }
            if self.joined + n >= limit {
                return Err(Fault::TooLarge);
            }
            if self.end - header - 4 < n {
                return Ok(None);
            }
            *seq = seq.wrapping_add(1);
            if self.joined > 0 {
                self.bytes.copy_within(header + 4..self.end, header);
                self.end -= 4;
            }
            self.joined += n;
            if n < LONGEST {
                let from = self.at + 4;
                self.at = from + self.joined;
                self.joined = 0;
                return Ok(Some(from..self.at));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{begin, end};

    fn framed(payload: &[u8], seq: u8) -> Vec<u8> {
        let mut out = vec![];
        let at = begin(&mut out);
        out.extend_from_slice(payload);
        end(&mut out, at, &mut seq.clone());
        out
    }

    #[test]
    fn packets_in_pieces() {
        let long: Vec<u8> = (0..2 * LONGEST + 5).map(|i| (i % 253) as u8).collect();
        for (payload, piece) in [(&long[..], 1 << 20), (&long[..2 * LONGEST], 999_983)] {
            let mut all = framed(payload, 0);
            all.extend(framed(b"next", 0));
            let (mut input, mut seq, mut got) = (Input::default(), 0, vec![]);
            for s in all.chunks(piece) {
                input.extend(s);
                while let Ok(Some(r)) = input.packet(&mut seq, true, 1 << 26) {
                    got.push(input.slice(r).to_vec());
                    seq = 0;
                }
            }
            assert!(got.len() == 2 && got[0] == payload && got[1] == b"next");
            assert!(input.is_empty());
        }
    }

    #[test]
    fn faults() {
        let mut input = Input::default();
        input.extend(&framed(b"abc", 1));
        assert!(matches!(
            input.packet(&mut 0, true, 9),
            Err(Fault::OutOfOrder)
        ));
        assert!(matches!(
            input.packet(&mut 0, false, 3),
            Err(Fault::TooLarge)
        ));
        assert!(matches!(input.packet(&mut 0, false, 4), Ok(Some(_))));
    }
}
