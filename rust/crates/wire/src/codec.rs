//! Reading and writing the parts of packets.

/// Reads from the beginning of a packet. Everything gives None if there is not enough.
#[derive(Clone, Copy)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (taken, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*taken)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array().map(|[b]| b)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    /// A number whose first byte tells how long it is. NULL is none.
    pub fn number(&mut self) -> Option<u64> {
        match self.u8()? {
            n @ ..=0xfa => Some(n.into()),
            0xfc => self.u16().map(u64::from),
            0xfd => {
                let [a, b, c] = self.array()?;
                Some(u32::from_le_bytes([a, b, c, 0]).into())
            }
            0xfe => self.u64(),
            _ => None,
        }
    }

    /// Bytes after their length.
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.number()?;
        self.take(usize::try_from(n).ok()?)
    }

    /// Bytes after their length, which takes one byte.
    pub fn short_bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u8()?;
        self.take(n.into())
    }

    /// Bytes before a zero.
    pub fn text(&mut self) -> Option<&'a [u8]> {
        let n = self.0.iter().position(|&b| b == 0)?;
        let text = self.take(n);
        self.0 = &self.0[1..];
        text
    }
}

/// Appends a number whose first byte tells how long it is.
#[inline]
pub fn put_number(out: &mut Vec<u8>, n: u64) {
    let b = n.to_le_bytes();
    match n {
        ..251 => out.push(b[0]),
        251..0x1_0000 => out.extend_from_slice(&[0xfc, b[0], b[1]]),
        0x1_0000..0x100_0000 => out.extend_from_slice(&[0xfd, b[0], b[1], b[2]]),
        _ => {
            out.push(0xfe);
            out.extend_from_slice(&b);
        }
    }
}

/// Appends bytes after their length.
#[inline]
pub fn put_bytes(out: &mut Vec<u8>, s: &[u8]) {
    put_number(out, s.len() as u64);
    out.extend_from_slice(s);
}

/// Appends what `write` appends, after its length.
#[inline]
pub fn put_written(out: &mut Vec<u8>, write: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.push(0);
    write(out);
    let n = out.len() - at - 1;
    if n < 251 {
        out[at] = n as u8;
        return;
    }
    let mut length = Vec::with_capacity(9);
    put_number(&mut length, n as u64);
    out.splice(at..=at, length);
}

/// The longest payload of one packet. Longer ones are continued in the next, and a payload of
/// exactly this length is followed by an empty packet.
pub const LONGEST: usize = 0xff_ffff;

/// Begins a packet and returns where.
#[inline]
pub fn begin(out: &mut Vec<u8>) -> usize {
    out.extend_from_slice(&[0; 4]);
    out.len() - 4
}

/// Ends the packet that began at `at`, and divides it if it is too long.
#[inline]
pub fn end(out: &mut Vec<u8>, at: usize, seq: &mut u8) {
    let n = out.len() - at - 4;
    if n >= LONGEST {
        divide(out, at, n);
    }
    number(&mut out[at..], seq);
    if n < LONGEST {
        let b = (n as u32).to_le_bytes();
        out[at..at + 3].copy_from_slice(&b[..3]);
    }
}

/// Makes several packets of a long one.
fn divide(out: &mut Vec<u8>, at: usize, n: usize) {
    let more = n / LONGEST;
    out.resize(out.len() + 4 * more, 0);
    for i in (0..=more).rev() {
        let from = at + 4 + i * LONGEST;
        let size = (n - i * LONGEST).min(LONGEST);
        let to = from + 4 * i;
        out.copy_within(from..from + size, to);
        let b = (size as u32).to_le_bytes();
        out[to - 4..to].copy_from_slice(&[b[0], b[1], b[2], 0]);
    }
}

/// Numbers packets that are complete but for the length of the last one, which may be 0.
fn number(mut packets: &mut [u8], seq: &mut u8) {
    while let [a, b, c, s, ..] = packets {
        let n = u32::from_le_bytes([*a, *b, *c, 0]) as usize;
        *s = *seq;
        *seq = seq.wrapping_add(1);
        if n < LONGEST {
            return;
        }
        packets = &mut packets[4 + n..];
    }
}

/// Appends complete packets and numbers them.
#[inline]
pub fn put_packets(out: &mut Vec<u8>, packets: &[u8], seq: &mut u8) {
    let mut at = out.len();
    out.extend_from_slice(packets);
    while let Some([a, b, c, s]) = out.get_mut(at..).and_then(|b| b.first_chunk_mut()) {
        *s = *seq;
        *seq = seq.wrapping_add(1);
        at += 4 + u32::from_le_bytes([*a, *b, *c, 0]) as usize;
    }
}

/// How long the packets at the beginning of `packets` are that belong together.
pub fn whole(packets: &[u8]) -> usize {
    let mut at = 0;
    while let Some([a, b, c, _]) = packets.get(at..).and_then(|b| b.first_chunk()) {
        let n = u32::from_le_bytes([*a, *b, *c, 0]) as usize;
        at += 4 + n;
        if n < LONGEST {
            break;
        }
    }
    at.min(packets.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for (n, bytes) in [
            (0u64, &[0u8][..]),
            (250, &[250]),
            (251, &[0xfc, 251, 0]),
            (65535, &[0xfc, 255, 255]),
            (65536, &[0xfd, 0, 0, 1]),
            (0x100_0000, &[0xfe, 0, 0, 0, 1, 0, 0, 0, 0]),
            (u64::MAX, &[0xfe, 255, 255, 255, 255, 255, 255, 255, 255]),
        ] {
            let mut out = vec![];
            put_number(&mut out, n);
            assert_eq!(out, bytes);
            assert_eq!(Reader(&out).number(), Some(n));
            assert_eq!(Reader(&out[..out.len() - 1]).number(), None);
        }
        assert_eq!(Reader(&[0xfb]).number(), None);
        assert_eq!(Reader(&[5, 1, 2]).bytes(), None);
        assert_eq!(Reader(b"ab\0c").text(), Some(&b"ab"[..]));
        assert_eq!(Reader(b"ab").text(), None);
    }

    #[test]
    fn written_lengths() {
        for n in [0, 250, 251, 70_000] {
            let (mut a, mut b) = (vec![9], vec![9]);
            let text = vec![b'x'; n];
            put_bytes(&mut a, &text);
            put_written(&mut b, |out| out.extend_from_slice(&text));
            assert_eq!(a, b);
        }
    }

    #[test]
    fn long_packets() {
        for n in [
            0,
            1,
            LONGEST - 1,
            LONGEST,
            LONGEST + 1,
            2 * LONGEST,
            2 * LONGEST + 7,
        ] {
            let payload: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let mut out = vec![1, 2, 3];
            let (at, mut seq) = (begin(&mut out), 254);
            out.extend_from_slice(&payload);
            end(&mut out, at, &mut seq);
            let (mut p, mut got, mut expect) = (&out[3..], vec![], 254u8);
            assert_eq!(whole(p), p.len());
            loop {
                let size = u32::from_le_bytes([p[0], p[1], p[2], 0]) as usize;
                assert_eq!(p[3], expect);
                expect = expect.wrapping_add(1);
                got.extend_from_slice(&p[4..4 + size]);
                p = &p[4 + size..];
                if size < LONGEST {
                    break;
                }
            }
            assert!(p.is_empty() && got == payload && seq == expect, "{n}");
        }
    }
}
